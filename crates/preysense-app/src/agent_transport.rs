//! Local, single-flight agent IPC. Only the CLI and the pipe worker wait for I/O.
//! Each connection carries one length-prefixed UTF-8 request and response.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle as Event};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use preysense_platform::win32::{OwnedHandle, to_wide_null};
use preysense_platform::windows::Win32::{
    Foundation::{
        E_ACCESSDENIED, E_FAIL, E_INVALIDARG, ERROR_IO_PENDING, ERROR_PIPE_BUSY,
        ERROR_PIPE_CONNECTED, ERROR_TIMEOUT, HANDLE, HLOCAL, LocalFree, WAIT_OBJECT_0,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, PSECURITY_DESCRIPTOR, RevertToSelf, SECURITY_ATTRIBUTES,
        SECURITY_MAX_SID_SIZE, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation,
        TokenSessionId, TokenUser,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_READ_ATTRIBUTES,
        FILE_READ_DATA, FILE_WRITE_DATA, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile,
        SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, SYNCHRONIZE, WriteFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
            ImpersonateNamedPipeClient, PIPE_REJECT_REMOTE_CLIENTS, WaitNamedPipeW,
        },
        Threading::{
            CreateEventW, GetCurrentProcess, GetCurrentThread, INFINITE, OpenProcess,
            OpenProcessToken, OpenThreadToken, PROCESS_QUERY_LIMITED_INFORMATION, SetEvent,
            WaitForMultipleObjects, WaitForSingleObject,
        },
    },
};
use preysense_platform::windows_core::{Error, PCWSTR, PWSTR, Result as WinResult};

const MAX_REQUEST: usize = 64 * 1024;
const MAX_RESPONSE: usize = 4 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(3);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
// FILE_GENERIC_WRITE would also grant FILE_CREATE_PIPE_INSTANCE.
const CLIENT_ACCESS: u32 =
    FILE_READ_DATA.0 | FILE_WRITE_DATA.0 | FILE_READ_ATTRIBUTES.0 | SYNCHRONIZE.0;

#[derive(Debug)]
pub(crate) struct Server {
    requests: mpsc::Receiver<Request>,
    stop: Arc<Event>,
}

#[derive(Debug)]
pub(crate) struct Request {
    input: String,
    expires: Instant,
    reply: mpsc::SyncSender<String>,
}

impl Server {
    pub(crate) fn try_recv(&self) -> Option<Request> {
        self.requests
            .try_recv()
            .ok()
            .filter(|r| Instant::now() < r.expires)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // SAFETY: Shared ownership keeps the event valid until the worker exits.
        let _ = unsafe { SetEvent(HANDLE(self.stop.as_raw_handle())) };
    }
}

impl Request {
    pub(crate) fn input(&self) -> &str {
        &self.input
    }

    pub(crate) fn respond(self, response: String) {
        let _ = self.reply.try_send(response);
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Identity {
    sid: String,
    session: u32,
    elevated: bool,
}

impl Identity {
    fn current() -> WinResult<Self> {
        // SAFETY: The pseudo-handle remains valid for this process.
        Self::process(unsafe { GetCurrentProcess() })
    }

    fn process(process: HANDLE) -> WinResult<Self> {
        let mut token = HANDLE::default();
        // SAFETY: The caller holds the process handle, and token is writable.
        unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token)? };
        Self::token(token)
    }

    fn client(pipe: HANDLE) -> WinResult<Self> {
        let mut token = HANDLE::default();
        // SAFETY: The worker just read this message. Capture its actual security
        // context, reverting before any error return, allocation or dispatch.
        unsafe {
            ImpersonateNamedPipeClient(pipe)?;
            let result = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token);
            if RevertToSelf().is_err() {
                // Never continue the worker under a client's identity.
                std::process::abort();
            }
            result?;
        }
        Self::token(token)
    }

    fn token(token: HANDLE) -> WinResult<Self> {
        #[repr(C)]
        struct User {
            info: TOKEN_USER,
            sid: [u8; SECURITY_MAX_SID_SIZE as usize],
        }
        let _owner = OwnedHandle::new(token).ok_or(E_FAIL)?;
        let mut user = User {
            info: TOKEN_USER::default(),
            sid: [0; SECURITY_MAX_SID_SIZE as usize],
        };
        let mut session = 0u32;
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0;
        let mut sid = PWSTR::null();
        // SAFETY: Each buffer is sized and aligned for its information class.
        // The variable length SID lives in user until converted to owned text.
        unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some((&raw mut user).cast()),
                size_of::<User>() as u32,
                &mut len,
            )?;
            GetTokenInformation(
                token,
                TokenSessionId,
                Some((&raw mut session).cast()),
                size_of::<u32>() as u32,
                &mut len,
            )?;
            GetTokenInformation(
                token,
                TokenElevation,
                Some((&raw mut elevation).cast()),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            )?;
            ConvertSidToStringSidW(user.info.User.Sid, &mut sid)?;
            let text = sid.to_string();
            LocalFree(Some(HLOCAL(sid.0.cast())));
            Ok(Self {
                sid: text.map_err(|_| E_FAIL)?,
                session,
                elevated: elevation.TokenIsElevated != 0,
            })
        }
    }

    fn name(&self) -> Vec<u16> {
        to_wide_null(&format!(
            r"\\.\pipe\PreySense.agent.v1.{}.{}.{}",
            self.session, self.elevated, self.sid
        ))
    }

    fn listen(&self, name: &[u16]) -> WinResult<OwnedHandle> {
        let integrity = if self.elevated { "HI" } else { "ME" };
        let sddl = to_wide_null(&format!(
            "D:P(A;;0x{CLIENT_ACCESS:x};;;{})S:(ML;;NWNR;;;{integrity})",
            self.sid
        ));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: Both strings are NUL-terminated. The descriptor is copied by
        // the kernel at creation and freed here on both success and failure.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )?;
            let attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0,
                ..Default::default()
            };
            let pipe = CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_REJECT_REMOTE_CLIENTS,
                1,
                65536,
                65536,
                0,
                Some(&attributes),
            );
            let result = OwnedHandle::new(pipe).ok_or_else(Error::from_thread);
            LocalFree(Some(HLOCAL(descriptor.0)));
            result
        }
    }

    fn connect(&self, name: &[u16]) -> WinResult<OwnedHandle> {
        let name = PCWSTR(name.as_ptr());
        // SAFETY: Local, NUL-terminated name. Identification allows inspection
        // of our token but denies a squatting server permission to act as us.
        let open = || unsafe {
            CreateFileW(
                name,
                CLIENT_ACCESS,
                Default::default(),
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            )
        };
        let raw = match open() {
            Err(e) if e.code() == ERROR_PIPE_BUSY.to_hresult() => {
                // SAFETY: Same live string; only the CLI waits for a busy pipe.
                unsafe { WaitNamedPipeW(name, IO_TIMEOUT.as_millis() as u32).ok()? };
                open()?
            }
            other => other?,
        };
        let pipe = OwnedHandle::new(raw).ok_or(E_FAIL)?;
        let mut pid = 0;
        // SAFETY: The connected handle lives through the peer check. We only
        // query the hosting process; no request bytes have been sent yet.
        let process = unsafe {
            GetNamedPipeServerProcessId(raw, &mut pid)?;
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?
        };
        let process = OwnedHandle::new(process).ok_or(E_FAIL)?;
        if Self::process(process.as_raw())? != *self {
            return Err(E_ACCESSDENIED.into());
        }
        Ok(pipe)
    }
}

// All operations use a fresh event and one absolute deadline per frame. A
// stalled sender cannot extend that deadline by sending one byte at a time.
fn transfer(
    pipe: HANDLE,
    deadline: Option<Instant>,
    stop: Option<HANDLE>,
    start: impl FnOnce(*mut OVERLAPPED) -> WinResult<()>,
) -> WinResult<usize> {
    // SAFETY: Unnamed manual-reset event with a single operation as producer.
    let event =
        OwnedHandle::new(unsafe { CreateEventW(None, true, false, None)? }).ok_or(E_FAIL)?;
    let mut ov = OVERLAPPED {
        hEvent: event.as_raw(),
        ..Default::default()
    };
    let ptr = &raw mut ov;
    let mut count = 0;
    let ms = match deadline {
        Some(deadline) => deadline
            .checked_duration_since(Instant::now())
            .ok_or(ERROR_TIMEOUT.to_hresult())?
            .as_millis() as u32,
        None => INFINITE,
    };
    if let Err(e) = start(ptr) {
        if e.code() != ERROR_IO_PENDING.to_hresult() {
            return Err(e);
        }
        let events = [event.as_raw(), stop.unwrap_or_default()];
        let n = if stop.is_some() { 2 } else { 1 };
        // SAFETY: Both owners live throughout the wait. Cancellation is only
        // a request, so drain completion before releasing any borrowed storage.
        unsafe {
            if WaitForMultipleObjects(&events[..n], false, ms) != WAIT_OBJECT_0 {
                let _ = CancelIoEx(pipe, Some(ptr));
                let _ = GetOverlappedResult(pipe, ptr, &mut count, true);
                return Err(ERROR_TIMEOUT.to_hresult().into());
            }
        }
    }
    // SAFETY: The operation completed inline or signaled its event.
    unsafe { GetOverlappedResult(pipe, ptr, &mut count, false)? };
    Ok(count as usize)
}

fn read_exact(pipe: HANDLE, mut bytes: &mut [u8], deadline: Instant) -> WinResult<()> {
    while !bytes.is_empty() {
        let n = transfer(pipe, Some(deadline), None, |ov| {
            // SAFETY: transfer drains the operation before bytes can be reused.
            unsafe { ReadFile(pipe, Some(bytes), None, Some(ov)) }
        })?;
        if n == 0 {
            return Err(E_FAIL.into());
        }
        bytes = &mut bytes[n..];
    }
    Ok(())
}

fn write_all(pipe: HANDLE, mut bytes: &[u8], deadline: Instant) -> WinResult<()> {
    while !bytes.is_empty() {
        let n = transfer(pipe, Some(deadline), None, |ov| {
            // SAFETY: transfer drains the operation before bytes can be reused.
            unsafe { WriteFile(pipe, Some(bytes), None, Some(ov)) }
        })?;
        if n == 0 {
            return Err(E_FAIL.into());
        }
        bytes = &bytes[n..];
    }
    Ok(())
}

fn receive(pipe: HANDLE, limit: usize, deadline: Instant) -> WinResult<String> {
    let mut header = [0; 4];
    read_exact(pipe, &mut header, deadline)?;
    let size = u32::from_le_bytes(header) as usize;
    if size > limit {
        return Err(E_INVALIDARG.into());
    }
    let mut bytes = vec![0; size];
    read_exact(pipe, &mut bytes, deadline)?;
    String::from_utf8(bytes).map_err(|_| E_INVALIDARG.into())
}

fn send(pipe: HANDLE, text: &str, limit: usize) -> WinResult<()> {
    if text.len() > limit {
        return Err(E_INVALIDARG.into());
    }
    let deadline = Instant::now() + IO_TIMEOUT;
    write_all(pipe, &(text.len() as u32).to_le_bytes(), deadline)?;
    write_all(pipe, text.as_bytes(), deadline)
}

/// CLI only. An ambiguous failure after writing must never retry the command.
pub(crate) fn request(input: &str) -> Result<String, String> {
    if input.len() > MAX_REQUEST {
        return Err(format!("Agent request exceeds {MAX_REQUEST} bytes"));
    }
    let identity = Identity::current().map_err(|e| e.to_string())?;
    exchange(&identity, &identity.name(), input)
}

fn exchange(identity: &Identity, name: &[u16], input: &str) -> Result<String, String> {
    let pipe = identity.connect(name).map_err(|e| format!(
        "Cannot connect to PreySense. Run it as the same user, in the same session and at the same elevation level. {e}"
    ))?;
    let pipe = pipe.as_raw();
    send(pipe, input, MAX_REQUEST).map_err(|e| format!("Cannot send agent request. {e}"))?;
    let response = receive(
        pipe,
        MAX_RESPONSE,
        Instant::now() + RESPONSE_TIMEOUT + IO_TIMEOUT,
    )
    .map_err(|e| format!("No valid agent response. The command may have run. {e}"))?;
    // Acknowledge consumption before the server discards unread bytes on
    // disconnect. This avoids an unbounded FlushFileBuffers on the server.
    let _ = write_all(pipe, &[1], Instant::now() + IO_TIMEOUT);
    Ok(response)
}

pub(crate) fn serve(wake: impl Fn() + Send + 'static) -> Result<Server, String> {
    let identity = Identity::current().map_err(|e| e.to_string())?;
    start(&identity.name(), identity, wake)
}

fn start(
    name: &[u16],
    identity: Identity,
    wake: impl Fn() + Send + 'static,
) -> Result<Server, String> {
    let pipe = identity
        .listen(name)
        .map_err(|e| format!("Cannot create agent pipe. {e}"))?;
    // SAFETY: CreateEventW returns a newly owned non-inheritable kernel handle.
    let stop = Arc::new(unsafe {
        Event::from_raw_handle(
            CreateEventW(None, true, false, None)
                .map_err(|e| e.to_string())?
                .0,
        )
    });
    let shutdown = stop.clone();
    let (tx, requests) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("agent-pipe".into())
        .spawn(move || {
            let pipe = pipe.as_raw();
            let stop = HANDLE(shutdown.as_raw_handle());
            // SAFETY: The worker retains both handle owners until it returns.
            while unsafe { WaitForSingleObject(stop, 0) } != WAIT_OBJECT_0 {
                let connection = transfer(pipe, None, Some(stop), |ov| {
                    // SAFETY: transfer waits for completion or drains cancellation.
                    unsafe { ConnectNamedPipe(pipe, Some(ov)) }
                });
                match connection {
                    Ok(_) => {}
                    Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => {}
                    Err(e) if e.code() == ERROR_TIMEOUT.to_hresult() => break,
                    Err(_) => {
                        // A client may close before ConnectNamedPipe starts.
                        // SAFETY: No pending I/O, and the worker owns the server.
                        if unsafe { DisconnectNamedPipe(pipe) }.is_err() {
                            break;
                        }
                        continue;
                    }
                }
                let _ = dispatch(pipe, &identity, &tx, &wake);
                // SAFETY: All pending I/O has been drained. Keep the same instance
                // alive between clients so the name cannot be taken over.
                let _ = unsafe { DisconnectNamedPipe(pipe) };
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(Server { requests, stop })
}

fn dispatch(
    pipe: HANDLE,
    identity: &Identity,
    tx: &mpsc::SyncSender<Request>,
    wake: &impl Fn(),
) -> WinResult<()> {
    let input = receive(pipe, MAX_REQUEST, Instant::now() + IO_TIMEOUT)?;
    if Identity::client(pipe)? != *identity {
        return Err(E_ACCESSDENIED.into());
    }
    let (reply, rx) = mpsc::sync_channel(1);
    let expires = Instant::now() + RESPONSE_TIMEOUT;
    tx.try_send(Request {
        input,
        expires,
        reply,
    })
    .map_err(|_| E_FAIL)?;
    wake();
    let response = rx
        .recv_timeout(expires.saturating_duration_since(Instant::now()))
        .map_err(|_| E_FAIL)?;
    send(pipe, &response, MAX_RESPONSE)?;
    read_exact(pipe, &mut [0], Instant::now() + IO_TIMEOUT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(label: &str) -> Vec<u16> {
        to_wide_null(&format!(
            r"\\.\pipe\PreySense.test.{}.{label}",
            std::process::id()
        ))
    }

    #[test]
    fn separate_process_can_request_and_idle_worker_releases_pipe_on_drop() {
        const CHILD: &str = "PREYSENSE_TEST_PIPE_PARENT";
        let user = Identity::current().unwrap();
        if let Ok(parent) = std::env::var(CHILD) {
            let pid = parent.parse::<u32>().unwrap();
            let name = to_wide_null(&format!(r"\\.\pipe\PreySense.test.{pid}.child"));
            assert_eq!(exchange(&user, &name, "status").unwrap(), "ready");
            return;
        }
        let name = endpoint("child");
        let (tx, rx) = mpsc::channel();
        let server = start(&name, user.clone(), move || tx.send(()).unwrap()).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("tests::separate_process_can_request_and_idle_worker_releases_pipe_on_drop")
            .env(CHILD, std::process::id().to_string())
            .spawn()
            .unwrap();
        rx.recv_timeout(IO_TIMEOUT).unwrap();
        let request = server.try_recv().unwrap();
        assert_eq!(request.input(), "status");
        request.respond("ready".into());
        assert!(child.wait().unwrap().success());
        drop(server);
        assert_eq!(
            rx.recv_timeout(IO_TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn round_trip_reuses_exclusive_instance_and_preserves_large_responses() {
        let name = endpoint("roundtrip");
        let user = Identity::current().unwrap();
        let (tx, rx) = mpsc::channel();
        let server = start(&name, user.clone(), move || tx.send(()).unwrap()).unwrap();
        assert!(user.listen(&name).is_err());
        assert!(server.try_recv().is_none());
        std::thread::scope(|scope| {
            for size in [1, 128 * 1024, 2] {
                let client = scope.spawn(|| exchange(&user, &name, "λ\ncommand"));
                rx.recv_timeout(IO_TIMEOUT).unwrap();
                let req = server.try_recv().unwrap();
                assert_eq!(req.input(), "λ\ncommand");
                let response = "✓".repeat(size);
                req.respond(response.clone());
                assert_eq!(client.join().unwrap().unwrap(), response);
            }
        });
    }

    #[test]
    fn rejects_untrusted_peers_before_dispatch() {
        let name = endpoint("identity");
        let user = Identity::current().unwrap();
        let mut other = user.clone();
        other.session ^= 1;
        let server = start(&name, other.clone(), || {}).unwrap();
        // Client checks the actual server token before writing.
        assert_eq!(other.connect(&name).unwrap_err().code(), E_ACCESSDENIED);
        other = user.clone();
        other.elevated = !user.elevated;
        assert_eq!(other.connect(&name).unwrap_err().code(), E_ACCESSDENIED);
        other = user.clone();
        other.sid.push_str("-0");
        assert_eq!(other.connect(&name).unwrap_err().code(), E_ACCESSDENIED);
        // The server independently checks the last writer's token.
        assert!(exchange(&user, &name, "reject").is_err());
        assert!(server.try_recv().is_none());
    }

    #[test]
    fn rejects_oversized_and_invalid_utf8_frames_and_cancels_stalled_reads() {
        assert!(request(&"x".repeat(MAX_REQUEST + 1)).is_err());
        let name = endpoint("invalid");
        let user = Identity::current().unwrap();
        let server = start(&name, user.clone(), || {}).unwrap();
        for frame in [&[255u8; 4][..], &[1, 0, 0, 0, 255]] {
            let client = user.connect(&name).unwrap();
            let deadline = Instant::now() + IO_TIMEOUT;
            write_all(client.as_raw(), frame, deadline).unwrap();
            let error = read_exact(client.as_raw(), &mut [0], deadline).unwrap_err();
            assert_ne!(error.code(), ERROR_TIMEOUT.to_hresult());
            assert!(server.try_recv().is_none());
        }
        let client = user.connect(&name).unwrap();
        let deadline = Instant::now() + Duration::from_millis(50);
        let error = read_exact(client.as_raw(), &mut [0], deadline).unwrap_err();
        assert_eq!(error.code(), ERROR_TIMEOUT.to_hresult());
        assert!(server.try_recv().is_none());
    }
}
