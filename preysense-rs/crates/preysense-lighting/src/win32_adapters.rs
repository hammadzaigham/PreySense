// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Production Win32 lighting adapters for `preysense-lighting`:
//!
//! - [`Win32NamedPipeTransport`] / [`Win32NamedPipeSession`] — bounded-timeout,
//!   overlapped Win32 named-pipe client implementing [`PipeTransport`] and
//!   [`PipeSession`] for `\\.\pipe\AcerLightingService_NamedPipe` (and local
//!   pipe paths) with RAII handle cleanup, `CancelIoEx` + deferred threadpool
//!   request reclamation (zero stack UAF and zero infinite blocking per #188
//!   stall-containment), and `PIPE_READMODE_MESSAGE` / `ERROR_MORE_DATA`
//!   framing parity with `PreySense.Core/Rgb/AcerLightingPipeClient.cs`.
//! - [`WmiEcDiscoverySource`] — strictly lazy [`EcDiscoverySource`] probing
//!   `MSSmBios_RawSMBiosTables`, `AcerGamingFunction` / `AcerGamingLighting`
//!   WMI method schemas, read-only lightbar capabilities (`GetGamingLED`), and
//!   read-only EC logo presence (`GetGamingLEDBehavior` / `GetGamingLEDColor`)
//!   with zero hardware I/O in `new()`.
//! - [`FnPhysicalMemoryAccess`] — closure-backed [`PhysicalMemoryByteAccess`]
//!   adapter for bridging `preysense-driver` PSEE register byte access
//!   (`0xFE0B0803`) without a crate dependency cycle.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, TryLockError};
use std::time::Duration;

use preysense_platform::wmi::{WmiError, WmiObject, WmiSession, WmiValue};

use crate::devices::{
    AcerEcLightingDevice, EcDiscoverySnapshot, EcDiscoverySource, EcWmiCimType,
    EcWmiMethodSignature, EcWmiTransport, LightingDeviceError, PhysicalMemoryByteAccess,
    PipeSession, PipeTransport, WmiSessionEcTransport,
};
use crate::transports::{
    AcerEcLightingCapabilities, AcerEcLightingProtocol, AcerLightingPipeProtocol,
};

/// Canonical local named-pipe path for the OEM Acer lighting service.
pub const DEFAULT_ACER_LIGHTING_PIPE_PATH: &str = r"\\.\pipe\AcerLightingService_NamedPipe";

/// Primary Acer WMI class providing EC lighting methods (`root\WMI`).
pub const WMI_CLASS_GAMING_FUNCTION: &str = preysense_defs::wmi::CLASS_GAMING_FUNCTION;

/// Alternate Acer WMI class probed if [`WMI_CLASS_GAMING_FUNCTION`] is absent or lacks a usable schema.
pub const WMI_CLASS_GAMING_LIGHTING: &str = "AcerGamingLighting";

/// Read-only WQL query fetching raw SMBIOS tables from `root\WMI`.
pub const WMI_SMBIOS_QUERY: &str = "SELECT SMBiosData FROM MSSmBios_RawSMBiosTables";

const LOCAL_PIPE_PREFIX: &str = r"\\.\pipe\";
const MAX_WIN32_WAIT_MS: u32 = i32::MAX as u32;

const METHOD_SIG_PROP_PREFIX: &str = "__method_sig:";
const METHOD_SIG_PRESENT_MARKER: &str = "__method_signatures_present";

// ── Pipe Path Normalization & Timeout Clamping ───────────────────────────────

/// Validates and normalizes a local Windows named-pipe identifier into
/// `\\.\pipe\<name>`.
///
/// Accepts either a bare pipe name (e.g. `"AcerLightingService_NamedPipe"` or
/// `"AcerLightingService"`) or an already-prefixed local path
/// (`\\.\pipe\<name>`). Rejects empty names, embedded NULs, remote hosts
/// (`\\host\pipe\...`), path traversal (`..`), and extra separators.
pub fn normalize_local_pipe_path(pipe_name: &str) -> Result<String, LightingDeviceError> {
    if pipe_name.is_empty() || pipe_name.contains('\0') {
        return Err(LightingDeviceError::InvalidArgument(
            "Named pipe path must be non-empty and contain no NUL bytes.".into(),
        ));
    }

    let bare = if pipe_name.len() >= LOCAL_PIPE_PREFIX.len()
        && pipe_name[..LOCAL_PIPE_PREFIX.len()].eq_ignore_ascii_case(LOCAL_PIPE_PREFIX)
    {
        &pipe_name[LOCAL_PIPE_PREFIX.len()..]
    } else if pipe_name.starts_with(r"\\") {
        return Err(LightingDeviceError::InvalidArgument(format!(
            "Only local named pipes (\\\\.\\pipe\\...) are permitted: {pipe_name}"
        )));
    } else {
        pipe_name
    };

    if bare.is_empty()
        || bare.trim().is_empty()
        || bare.contains('\\')
        || bare.contains('/')
        || bare.contains(':')
        || bare.contains("..")
    {
        return Err(LightingDeviceError::InvalidArgument(format!(
            "Invalid local named pipe identifier: {pipe_name}"
        )));
    }

    Ok(format!("{LOCAL_PIPE_PREFIX}{bare}"))
}

/// Validates a pipe timeout duration matching `AcerLightingPipeClient` rules
/// (strictly positive, finite, and representable as a signed 32-bit ms count).
pub fn validate_pipe_timeout(timeout: Duration) -> Result<u32, LightingDeviceError> {
    let millis = timeout.as_millis();
    if millis == 0 || millis > i32::MAX as u128 {
        return Err(LightingDeviceError::InvalidArgument(
            "Pipe timeout must be positive and fit in i32 milliseconds.".into(),
        ));
    }
    Ok(millis as u32)
}

/// Clamps a positive remaining duration to a bounded `WaitNamedPipeW` timeout.
///
/// Win32 `WaitNamedPipeW` treats `0` as `NMPWAIT_USE_DEFAULT_WAIT`, `1` as
/// `NMPWAIT_NOWAIT`, and `0xFFFF_FFFF` as `NMPWAIT_WAIT_FOREVER`. This helper
/// never returns `0` or `u32::MAX`.
pub fn clamp_wait_named_pipe_ms(remaining: Duration) -> u32 {
    let ms = remaining.as_millis();
    if ms <= 1 {
        1 // NMPWAIT_NOWAIT
    } else {
        ms.min(MAX_WIN32_WAIT_MS as u128) as u32
    }
}

/// Clamps a positive remaining duration to a bounded `WaitForSingleObject`
/// millisecond budget, never returning `INFINITE` (`0xFFFF_FFFF`).
pub fn clamp_wait_object_ms(remaining: Duration) -> u32 {
    let ms = remaining.as_millis();
    if ms == 0 {
        1
    } else {
        ms.min(MAX_WIN32_WAIT_MS as u128) as u32
    }
}

// ── Win32 Named Pipe Transport & Overlapped Message Session ──────────────────

type ServiceRunningProbe = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Production Win32 named-pipe connector implementing [`PipeTransport`].
///
/// Performs zero I/O, zero SCM queries, and zero handle allocations in `new()`.
/// Never starts any Windows service.
#[derive(Clone, Default)]
pub struct Win32NamedPipeTransport {
    service_probe: Option<ServiceRunningProbe>,
}

impl fmt::Debug for Win32NamedPipeTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Win32NamedPipeTransport")
            .field("custom_service_probe", &self.service_probe.is_some())
            .finish()
    }
}

impl Win32NamedPipeTransport {
    /// Creates a stateless Win32 named-pipe transport without performing any I/O.
    pub fn new() -> Self {
        Self {
            service_probe: None,
        }
    }

    /// Creates a transport with a custom read-only service-status probe (useful
    /// in tests to avoid querying live Windows SCM).
    pub fn with_service_probe<F>(probe: F) -> Self
    where
        F: Fn(&str) -> bool + Send + Sync + 'static,
    {
        Self {
            service_probe: Some(Arc::new(probe)),
        }
    }

    /// Connects directly to a local named pipe and returns the concrete
    /// [`Win32NamedPipeSession`] with bounded connect/read/write deadline.
    pub fn connect_session(
        &self,
        pipe_name: &str,
        timeout: Duration,
    ) -> Result<Win32NamedPipeSession, LightingDeviceError> {
        let _ = validate_pipe_timeout(timeout)?;
        let full_path = normalize_local_pipe_path(pipe_name)?;

        #[cfg(windows)]
        {
            win32_pipe::connect_named_pipe(&full_path, timeout)
        }
        #[cfg(not(windows))]
        {
            let _ = full_path;
            Err(LightingDeviceError::Unsupported(
                "Win32 named pipes are only supported on Windows.".into(),
            ))
        }
    }
}

impl PipeTransport for Win32NamedPipeTransport {
    fn connect(
        &self,
        pipe_name: &str,
        timeout: Duration,
    ) -> Result<Box<dyn PipeSession>, LightingDeviceError> {
        self.connect_session(pipe_name, timeout)
            .map(|session| Box::new(session) as Box<dyn PipeSession>)
    }

    fn is_service_running(&self, service_name: &str) -> bool {
        if let Some(probe) = &self.service_probe {
            return probe(service_name);
        }
        #[cfg(windows)]
        {
            crate::devices::is_windows_service_running(service_name)
        }
        #[cfg(not(windows))]
        {
            let _ = service_name;
            false
        }
    }
}

/// Connected Win32 message-mode (`PIPE_READMODE_MESSAGE`) overlapped named-pipe
/// session implementing [`PipeSession`].
///
/// All reads and writes enforce the session's monotonic deadline using Win32
/// overlapped I/O (`FILE_FLAG_OVERLAPPED`) + `WaitForSingleObject` +
/// `CancelIoEx`. If a timeout occurs while an IRP is still in flight, heap
/// ownership of the `OVERLAPPED` struct and I/O buffer is safely transferred to
/// a preallocated Win32 threadpool wait (`SetThreadpoolWait`) on drop so the
/// kernel can never write into freed memory and the caller never blocks
/// indefinitely.
pub struct Win32NamedPipeSession {
    pipe_path: String,
    #[cfg(windows)]
    io: Mutex<win32_pipe::OverlappedPipeIo>,
}

impl fmt::Debug for Win32NamedPipeSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Win32NamedPipeSession")
            .field("pipe_path", &self.pipe_path)
            .finish_non_exhaustive()
    }
}

impl Win32NamedPipeSession {
    /// Returns the normalized `\\.\pipe\...` path opened by this session.
    pub fn pipe_path(&self) -> &str {
        &self.pipe_path
    }
}

impl PipeSession for Win32NamedPipeSession {
    fn write_all(&mut self, data: &[u8]) -> Result<(), LightingDeviceError> {
        if data.is_empty() {
            return Err(LightingDeviceError::InvalidArgument(
                "Acer lighting pipe request cannot be empty.".into(),
            ));
        }
        if data.len() > AcerLightingPipeProtocol::MAXIMUM_MESSAGE_BYTES {
            return Err(LightingDeviceError::Protocol(
                "Acer lighting request exceeds the message limit.".into(),
            ));
        }

        #[cfg(windows)]
        {
            let mut io = lock_pipe_io(&self.io)?;
            io.write_message(data)
        }
        #[cfg(not(windows))]
        {
            let _ = data;
            Err(LightingDeviceError::Unsupported(
                "Win32 named pipes are only supported on Windows.".into(),
            ))
        }
    }

    fn read_chunk(&mut self, buf: &mut [u8]) -> Result<(usize, bool), LightingDeviceError> {
        if buf.is_empty() {
            return Err(LightingDeviceError::InvalidArgument(
                "Acer lighting pipe read buffer cannot be empty.".into(),
            ));
        }

        #[cfg(windows)]
        {
            let mut io = lock_pipe_io(&self.io)?;
            io.read_message_chunk(buf)
        }
        #[cfg(not(windows))]
        {
            let _ = buf;
            Err(LightingDeviceError::Unsupported(
                "Win32 named pipes are only supported on Windows.".into(),
            ))
        }
    }
}

#[cfg(windows)]
fn lock_pipe_io(
    mutex: &Mutex<win32_pipe::OverlappedPipeIo>,
) -> Result<std::sync::MutexGuard<'_, win32_pipe::OverlappedPipeIo>, LightingDeviceError> {
    mutex.try_lock().map_err(|err| match err {
        TryLockError::WouldBlock => {
            LightingDeviceError::Busy("Named pipe session is busy with another I/O request.".into())
        }
        TryLockError::Poisoned(_) => LightingDeviceError::Io(
            "Named pipe session was interrupted; reconnect required.".into(),
        ),
    })
}

#[cfg(windows)]
mod win32_pipe {
    use std::ffi::c_void;
    use std::ptr::NonNull;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use preysense_platform::win32::{OwnedHandle, to_wide_null};
    use preysense_platform::windows::Win32::Foundation::{
        ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_MORE_DATA,
        ERROR_PATH_NOT_FOUND, ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED, ERROR_SEM_TIMEOUT,
        GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use preysense_platform::windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, ReadFile,
        SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    };
    use preysense_platform::windows::Win32::System::IO::{
        CancelIoEx, GetOverlappedResult, OVERLAPPED,
    };
    use preysense_platform::windows::Win32::System::Pipes::{
        NMPWAIT_NOWAIT, PIPE_READMODE_MESSAGE, SetNamedPipeHandleState, WaitNamedPipeW,
    };
    use preysense_platform::windows::Win32::System::Threading::{
        CloseThreadpoolWait, CreateEventW, CreateThreadpoolWait, PTP_CALLBACK_INSTANCE, PTP_WAIT,
        ResetEvent, SetThreadpoolWait, WaitForSingleObject,
    };
    use preysense_platform::windows_core::PCWSTR;

    use crate::devices::LightingDeviceError;

    use super::{Win32NamedPipeSession, clamp_wait_named_pipe_ms, clamp_wait_object_ms};

    /// Heap-owned request storage whose address remains pinned for the entire
    /// lifetime of a submitted overlapped Win32 IRP.
    struct PipeIoRequest {
        overlapped: OVERLAPPED,
        buffer: Vec<u8>,
        _event: OwnedHandle,
    }

    pub(super) struct OverlappedPipeIo {
        file: OwnedHandle,
        event: HANDLE,
        request: NonNull<PipeIoRequest>,
        cleanup: PTP_WAIT,
        deadline: Instant,
        pending: bool,
        tainted: bool,
    }

    // SAFETY: `OverlappedPipeIo` has unique ownership of its kernel file handle,
    // event handle, heap-pinned `PipeIoRequest`, and preallocated `PTP_WAIT`.
    // I/O is serialized through `&mut self` (guarded by `Mutex` in
    // `Win32NamedPipeSession`), and the threadpool cleanup callback is armed
    // exclusively during `Drop`.
    unsafe impl Send for OverlappedPipeIo {}

    impl OverlappedPipeIo {
        fn new(file: OwnedHandle, deadline: Instant) -> Result<Self, LightingDeviceError> {
            // SAFETY: Creates an unnamed, initially unsignaled manual-reset event.
            let event = unsafe { CreateEventW(None, true, false, None) }
                .map_err(|e| LightingDeviceError::Io(format!("CreateEventW(pipe) failed: {e}")))?;
            let owner = OwnedHandle::new(event).ok_or_else(|| {
                LightingDeviceError::Io("CreateEventW(pipe) returned an invalid handle.".into())
            })?;
            let request = NonNull::from(Box::leak(Box::new(PipeIoRequest {
                overlapped: OVERLAPPED::default(),
                buffer: Vec::new(),
                _event: owner,
            })));
            // SAFETY: Preallocates an unarmed threadpool wait before any I/O is
            // ever submitted so `Drop` cannot fail to schedule deferred cleanup.
            let cleanup = unsafe {
                CreateThreadpoolWait(
                    Some(reclaim_pipe_request),
                    Some(request.as_ptr().cast()),
                    None,
                )
            }
            .map_err(|e| {
                // SAFETY: No wait was armed and no overlapped I/O was submitted.
                unsafe { drop(Box::from_raw(request.as_ptr())) };
                LightingDeviceError::Io(format!("CreateThreadpoolWait(pipe) failed: {e}"))
            })?;

            Ok(Self {
                file,
                event,
                request,
                cleanup,
                deadline,
                pending: false,
                tainted: false,
            })
        }

        fn remaining_wait_ms(&self, context: &str) -> Result<u32, LightingDeviceError> {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(LightingDeviceError::Busy(format!(
                    "Acer lighting pipe {context} timed out."
                )));
            }
            Ok(clamp_wait_object_ms(remaining))
        }

        fn prepare_slot(&mut self, context: &str) -> Result<u32, LightingDeviceError> {
            if self.tainted {
                return Err(LightingDeviceError::Busy(
                    "Acer lighting pipe session timed out and cannot be reused.".into(),
                ));
            }
            if self.pending {
                // SAFETY: `self.event` remains owned by `PipeIoRequest` until drop/reclaim.
                if unsafe { WaitForSingleObject(self.event, 0) } != WAIT_OBJECT_0 {
                    return Err(LightingDeviceError::Busy(
                        "Previous pipe I/O cancellation is still pending.".into(),
                    ));
                }
                self.pending = false;
            }
            let wait_ms = self.remaining_wait_ms(context)?;
            // SAFETY: No IRP is pending, so resetting the manual-reset event is exclusive.
            unsafe { ResetEvent(self.event) }
                .map_err(|e| LightingDeviceError::Io(format!("ResetEvent(pipe) failed: {e}")))?;
            Ok(wait_ms)
        }

        fn wait_pending(
            &mut self,
            overlapped: *mut OVERLAPPED,
            wait_ms: u32,
            context: &str,
        ) -> Result<(), LightingDeviceError> {
            self.pending = true;
            // SAFETY: `self.event` is owned by the in-flight request and `wait_ms < INFINITE`.
            let wait = unsafe { WaitForSingleObject(self.event, wait_ms) };
            if wait != WAIT_OBJECT_0 {
                self.tainted = true;
                // SAFETY: Request asynchronous cancellation of only this in-flight IRP;
                // keep `self.pending = true` so `Drop` defers freeing `PipeIoRequest`
                // until the kernel signals `self.event`.
                let _ = unsafe { CancelIoEx(self.file.as_raw(), Some(overlapped)) };
                if wait == WAIT_TIMEOUT {
                    return Err(LightingDeviceError::Busy(format!(
                        "Acer lighting pipe {context} timed out; cancellation requested."
                    )));
                }
                return Err(LightingDeviceError::Io(format!(
                    "WaitForSingleObject(pipe {context}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            self.pending = false;
            Ok(())
        }

        pub(super) fn write_message(&mut self, data: &[u8]) -> Result<(), LightingDeviceError> {
            let _ = u32::try_from(data.len()).map_err(|_| {
                LightingDeviceError::InvalidArgument(
                    "Acer lighting pipe write exceeds u32::MAX.".into(),
                )
            })?;
            let wait_ms = self.prepare_slot("write")?;

            // SAFETY: No IRP is pending and cleanup wait is unarmed; exclusive access.
            let request = unsafe { self.request.as_mut() };
            request.buffer.clear();
            request.buffer.extend_from_slice(data);
            request.overlapped = OVERLAPPED {
                hEvent: self.event,
                ..Default::default()
            };
            let overlapped = &raw mut request.overlapped;
            let file = self.file.as_raw();

            // SAFETY: `request.buffer` and `request.overlapped` live inside the
            // heap-pinned `PipeIoRequest` until completion or deferred reclaim.
            let submit = unsafe { WriteFile(file, Some(&request.buffer), None, Some(overlapped)) };
            if let Err(err) = submit {
                if err.code() == ERROR_IO_PENDING.to_hresult() {
                    self.wait_pending(overlapped, wait_ms, "write")?;
                } else {
                    return Err(LightingDeviceError::Io(format!(
                        "WriteFile(pipe) failed: {err}"
                    )));
                }
            }

            let mut written = 0u32;
            // SAFETY: Operation completed synchronously or signaled `self.event`.
            // `bWait = false` guarantees zero blocking here.
            unsafe { GetOverlappedResult(file, overlapped, &mut written, false) }.map_err(|e| {
                LightingDeviceError::Io(format!("GetOverlappedResult(pipe write) failed: {e}"))
            })?;
            if written as usize != data.len() {
                return Err(LightingDeviceError::Io(format!(
                    "Short write to Acer lighting named pipe ({written} of {} bytes).",
                    data.len()
                )));
            }
            Ok(())
        }

        pub(super) fn read_message_chunk(
            &mut self,
            buf: &mut [u8],
        ) -> Result<(usize, bool), LightingDeviceError> {
            let _ = u32::try_from(buf.len()).map_err(|_| {
                LightingDeviceError::InvalidArgument(
                    "Acer lighting pipe read buffer exceeds u32::MAX.".into(),
                )
            })?;
            let wait_ms = self.prepare_slot("read")?;

            // SAFETY: No IRP is pending and cleanup wait is unarmed; exclusive access.
            let request = unsafe { self.request.as_mut() };
            request.buffer.resize(buf.len(), 0);
            request.overlapped = OVERLAPPED {
                hEvent: self.event,
                ..Default::default()
            };
            let overlapped = &raw mut request.overlapped;
            let file = self.file.as_raw();

            // SAFETY: `request.buffer` and `request.overlapped` live inside the
            // heap-pinned `PipeIoRequest` until completion or deferred reclaim.
            let submit =
                unsafe { ReadFile(file, Some(&mut request.buffer), None, Some(overlapped)) };
            if let Err(err) = submit {
                let code = err.code();
                if code == ERROR_IO_PENDING.to_hresult() {
                    self.wait_pending(overlapped, wait_ms, "read")?;
                } else if code == ERROR_MORE_DATA.to_hresult() {
                    // Synchronous partial message read; retrieve transferred count below.
                } else if code == ERROR_BROKEN_PIPE.to_hresult()
                    || code == ERROR_PIPE_NOT_CONNECTED.to_hresult()
                {
                    return Ok((0, true));
                } else {
                    return Err(LightingDeviceError::Io(format!(
                        "ReadFile(pipe) failed: {err}"
                    )));
                }
            }

            let mut transferred = 0u32;
            // SAFETY: Operation completed synchronously or signaled `self.event`.
            // `bWait = false` guarantees zero blocking here.
            let is_complete =
                match unsafe { GetOverlappedResult(file, overlapped, &mut transferred, false) } {
                    Ok(()) => true,
                    Err(err) if err.code() == ERROR_MORE_DATA.to_hresult() => false,
                    Err(err)
                        if err.code() == ERROR_BROKEN_PIPE.to_hresult()
                            || err.code() == ERROR_PIPE_NOT_CONNECTED.to_hresult() =>
                    {
                        return Ok((0, true));
                    }
                    Err(err) => {
                        return Err(LightingDeviceError::Io(format!(
                            "GetOverlappedResult(pipe read) failed: {err}"
                        )));
                    }
                };

            let count = transferred as usize;
            if count > buf.len() {
                return Err(LightingDeviceError::Io(format!(
                    "Invalid pipe read completion length ({count} > {}).",
                    buf.len()
                )));
            }
            // SAFETY: Operation is no longer pending; reading `request.buffer` is exclusive.
            let request = unsafe { self.request.as_ref() };
            buf[..count].copy_from_slice(&request.buffer[..count]);
            Ok((count, is_complete))
        }
    }

    impl Drop for OverlappedPipeIo {
        fn drop(&mut self) {
            // SAFETY: If an IRP could still be pending in the kernel, check
            // non-blockingly whether it already completed. If still pending,
            // issue best-effort `CancelIoEx` and transfer sole ownership of
            // `self.request` to the preallocated one-shot threadpool wait BEFORE
            // `self.file` (`OwnedHandle`) drops and calls `CloseHandle`.
            unsafe {
                if self.pending && WaitForSingleObject(self.event, 0) != WAIT_OBJECT_0 {
                    let overlapped = &raw mut (*self.request.as_ptr()).overlapped;
                    let _ = CancelIoEx(self.file.as_raw(), Some(overlapped));
                    SetThreadpoolWait(self.cleanup, Some(self.event), None);
                } else {
                    CloseThreadpoolWait(self.cleanup);
                    drop(Box::from_raw(self.request.as_ptr()));
                }
            }
        }
    }

    unsafe extern "system" fn reclaim_pipe_request(
        _: PTP_CALLBACK_INSTANCE,
        context: *mut c_void,
        wait: PTP_WAIT,
        _: u32,
    ) {
        // SAFETY: One-shot threadpool wait armed exclusively from `Drop`. The
        // kernel has signaled the request event and released all pointers into
        // `PipeIoRequest`. `CloseThreadpoolWait` defers freeing `wait` until
        // this callback returns.
        unsafe {
            CloseThreadpoolWait(wait);
            drop(Box::from_raw(context.cast::<PipeIoRequest>()));
        }
    }

    pub(super) fn connect_named_pipe(
        full_path: &str,
        timeout: Duration,
    ) -> Result<Win32NamedPipeSession, LightingDeviceError> {
        let deadline = Instant::now() + timeout;
        let wide = to_wide_null(full_path);

        loop {
            if Instant::now() >= deadline {
                return Err(LightingDeviceError::Busy(format!(
                    "Timed out connecting to named pipe '{full_path}'."
                )));
            }

            // SAFETY: `wide` is NUL-terminated. `SECURITY_SQOS_PRESENT |
            // SECURITY_IDENTIFICATION` prevents an untrusted pipe server from
            // impersonating an elevated PreySense client token.
            let opened = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    GENERIC_READ.0 | GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    None,
                )
            };

            match opened {
                Ok(raw) => {
                    let handle = OwnedHandle::new(raw).ok_or_else(|| {
                        LightingDeviceError::Io(format!(
                            "CreateFileW returned an invalid handle for '{full_path}'."
                        ))
                    })?;
                    let mode = PIPE_READMODE_MESSAGE;
                    // SAFETY: `handle` is a valid opened named-pipe handle;
                    // `mode` points to a valid `NAMED_PIPE_MODE`.
                    unsafe { SetNamedPipeHandleState(handle.as_raw(), Some(&mode), None, None) }
                        .map_err(|e| {
                            LightingDeviceError::Io(format!(
                                "SetNamedPipeHandleState(PIPE_READMODE_MESSAGE) failed for '{full_path}': {e}"
                            ))
                        })?;
                    let io = OverlappedPipeIo::new(handle, deadline)?;
                    return Ok(Win32NamedPipeSession {
                        pipe_path: full_path.to_string(),
                        io: Mutex::new(io),
                    });
                }
                Err(err) => {
                    let code = err.code();
                    if code == ERROR_FILE_NOT_FOUND.to_hresult()
                        || code == ERROR_PATH_NOT_FOUND.to_hresult()
                    {
                        return Err(LightingDeviceError::NotFound(format!(
                            "Named pipe '{full_path}' was not found."
                        )));
                    }
                    if code != ERROR_PIPE_BUSY.to_hresult() {
                        return Err(LightingDeviceError::Io(format!(
                            "CreateFileW failed for named pipe '{full_path}': {err}"
                        )));
                    }

                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(LightingDeviceError::Busy(format!(
                            "Timed out waiting for busy named pipe '{full_path}'."
                        )));
                    }
                    let wait_ms = clamp_wait_named_pipe_ms(remaining);
                    // SAFETY: `wide` is NUL-terminated and `wait_ms` is strictly
                    // bounded (`1..=i32::MAX`, never `0` or `NMPWAIT_WAIT_FOREVER`).
                    let available = unsafe { WaitNamedPipeW(PCWSTR(wide.as_ptr()), wait_ms) };
                    if available.as_bool() {
                        continue;
                    }
                    // SAFETY: Reads thread-local Win32 error immediately after `WaitNamedPipeW`.
                    let wait_err = unsafe { GetLastError() };
                    if wait_err == ERROR_SEM_TIMEOUT || wait_ms == NMPWAIT_NOWAIT {
                        return Err(LightingDeviceError::Busy(format!(
                            "Timed out waiting for named pipe '{full_path}'."
                        )));
                    }
                    if wait_err == ERROR_FILE_NOT_FOUND || wait_err == ERROR_PATH_NOT_FOUND {
                        return Err(LightingDeviceError::NotFound(format!(
                            "Named pipe '{full_path}' disappeared while waiting."
                        )));
                    }
                    if wait_err == ERROR_PIPE_BUSY {
                        if Instant::now() >= deadline {
                            return Err(LightingDeviceError::Busy(format!(
                                "Timed out waiting for busy named pipe '{full_path}'."
                            )));
                        }
                        std::thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    return Err(LightingDeviceError::Io(format!(
                        "WaitNamedPipeW failed for '{full_path}' (win32 error {}).",
                        wait_err.0
                    )));
                }
            }
        }
    }
}

// ── FnPhysicalMemoryAccess ───────────────────────────────────────────────────

/// Closure-backed [`PhysicalMemoryByteAccess`] adapter so callers in sibling
/// crates (such as `preysense-app` bridging `preysense-driver`) can expose
/// PSEE register byte access (`0xFE0B0803`) without a crate dependency cycle.
///
/// Performs zero hardware I/O in `new()`.
pub struct FnPhysicalMemoryAccess {
    read: Box<dyn Fn(u64) -> Option<u8> + Send + Sync>,
    write: Box<dyn Fn(u64, u8) -> bool + Send + Sync>,
}

impl fmt::Debug for FnPhysicalMemoryAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FnPhysicalMemoryAccess")
            .finish_non_exhaustive()
    }
}

impl FnPhysicalMemoryAccess {
    pub fn new<R, W>(read: R, write: W) -> Self
    where
        R: Fn(u64) -> Option<u8> + Send + Sync + 'static,
        W: Fn(u64, u8) -> bool + Send + Sync + 'static,
    {
        Self {
            read: Box::new(read),
            write: Box::new(write),
        }
    }
}

impl PhysicalMemoryByteAccess for FnPhysicalMemoryAccess {
    fn read_physical_byte(&self, physical_address: u64) -> Option<u8> {
        (self.read)(physical_address)
    }

    fn write_physical_byte(&self, physical_address: u64, value: u8) -> bool {
        (self.write)(physical_address, value)
    }
}

// ── Object-Safe WMI Session Wrappers ─────────────────────────────────────────

/// Object-safe wrapper bridging `Box<dyn WmiSession + Send>` into
/// [`WmiSessionEcTransport`].
pub struct BoxedWmiSession(Box<dyn WmiSession + Send>);

impl fmt::Debug for BoxedWmiSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoxedWmiSession")
            .field("namespace", &self.0.namespace())
            .finish()
    }
}

impl BoxedWmiSession {
    pub fn new(inner: Box<dyn WmiSession + Send>) -> Self {
        Self(inner)
    }
}

impl WmiSession for BoxedWmiSession {
    fn namespace(&self) -> &str {
        self.0.namespace()
    }

    fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError> {
        self.0.get_object(object_path)
    }

    fn exec_query(&mut self, wql: &str) -> Result<Vec<WmiObject>, WmiError> {
        self.0.exec_query(wql)
    }

    fn exec_method(
        &mut self,
        object_path: &str,
        method_name: &str,
        inputs: &[(&str, WmiValue)],
    ) -> Result<WmiObject, WmiError> {
        self.0.exec_method(object_path, method_name, inputs)
    }
}

/// Shareable, non-blocking-lock wrapper around `Arc<Mutex<dyn WmiSession + Send>>`
/// implementing [`WmiSession`]. Uses `try_lock` so callers never queue behind a
/// stalled WMI call (matching #188 stall containment).
#[derive(Clone)]
pub struct SharedWmiSession {
    namespace: String,
    inner: Arc<Mutex<dyn WmiSession + Send>>,
}

impl fmt::Debug for SharedWmiSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedWmiSession")
            .field("namespace", &self.namespace)
            .finish_non_exhaustive()
    }
}

impl SharedWmiSession {
    /// Creates a shareable `WmiSession` handle without performing any WMI I/O.
    pub fn new(namespace: impl Into<String>, inner: Arc<Mutex<dyn WmiSession + Send>>) -> Self {
        Self {
            namespace: namespace.into(),
            inner,
        }
    }

    fn try_guard(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, dyn WmiSession + Send + 'static>, WmiError> {
        self.inner.try_lock().map_err(|err| match err {
            TryLockError::WouldBlock => WmiError::Operation {
                operation: "SharedWmiSession::try_lock",
                message: "WMI session is busy with an in-flight call.".into(),
            },
            TryLockError::Poisoned(_) => WmiError::Operation {
                operation: "SharedWmiSession::try_lock",
                message: "WMI session lock was poisoned.".into(),
            },
        })
    }
}

impl WmiSession for SharedWmiSession {
    fn namespace(&self) -> &str {
        &self.namespace
    }

    fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError> {
        self.try_guard()?.get_object(object_path)
    }

    fn exec_query(&mut self, wql: &str) -> Result<Vec<WmiObject>, WmiError> {
        self.try_guard()?.exec_query(wql)
    }

    fn exec_method(
        &mut self,
        object_path: &str,
        method_name: &str,
        inputs: &[(&str, WmiValue)],
    ) -> Result<WmiObject, WmiError> {
        self.try_guard()?
            .exec_method(object_path, method_name, inputs)
    }
}

// ── WMI Method Schema & SMBIOS Helpers ───────────────────────────────────────

/// Decodes a raw Win32 WMI `CIMTYPE` bitmask (`CIM_UINT*` + `CIM_FLAG_ARRAY`)
/// into `(EcWmiCimType, is_array)`.
pub const fn decode_cim_type(cim_type: i32) -> (EcWmiCimType, bool) {
    const CIM_FLAG_ARRAY: i32 = 0x2000;
    const CIM_UINT8: i32 = 17;
    const CIM_UINT32: i32 = 19;
    const CIM_UINT64: i32 = 21;

    let is_array = (cim_type & CIM_FLAG_ARRAY) != 0;
    let base = match cim_type & !CIM_FLAG_ARRAY {
        CIM_UINT8 => EcWmiCimType::UInt8,
        CIM_UINT32 => EcWmiCimType::UInt32,
        CIM_UINT64 => EcWmiCimType::UInt64,
        _ => EcWmiCimType::Other,
    };
    (base, is_array)
}

/// Formats a WMI instance path `ClassName.InstanceName="..."` matching Windows
/// `__RELPATH` syntax (double quotes with backslash and quote escaping).
pub fn format_wmi_instance_path(class_name: &str, instance_name: &str) -> String {
    let escaped = instance_name.replace('\\', "\\\\").replace('"', "\\\"");
    format!("{class_name}.InstanceName=\"{escaped}\"")
}

/// Extracts non-PII `(product_name, board_product)` from a raw SMBIOS structure
/// stream (Type 1 offset `0x05` and Type 2 offset `0x05`). Serial numbers,
/// UUIDs, and asset tags are never read.
pub fn parse_smbios_system_identity(tables: &[u8]) -> (Option<String>, Option<String>) {
    const SMBIOS_TYPE_SYSTEM: u8 = 1;
    const SMBIOS_TYPE_BASEBOARD: u8 = 2;
    const SMBIOS_TYPE_END_OF_TABLE: u8 = 127;

    let mut product_name = None;
    let mut board_product = None;
    let mut pos = 0usize;

    while pos + 4 <= tables.len() {
        let entry_type = tables[pos];
        let length = tables[pos + 1] as usize;
        if length < 4 {
            break;
        }
        let Some(strings_start) = pos.checked_add(length) else {
            break;
        };
        if strings_start > tables.len() {
            break;
        }
        let Some(strings_end) = find_smbios_strings_end(tables, strings_start) else {
            break;
        };

        let formatted = &tables[pos..strings_start];
        let strings = &tables[strings_start..strings_end];

        match entry_type {
            SMBIOS_TYPE_SYSTEM if product_name.is_none() && formatted.len() > 0x05 => {
                product_name = smbios_string(strings, formatted[0x05]);
            }
            SMBIOS_TYPE_BASEBOARD if board_product.is_none() && formatted.len() > 0x05 => {
                board_product = smbios_string(strings, formatted[0x05]);
            }
            SMBIOS_TYPE_END_OF_TABLE => break,
            _ => {}
        }

        let Some(next_pos) = strings_end.checked_add(2) else {
            break;
        };
        pos = next_pos;
    }

    (product_name, board_product)
}

fn find_smbios_strings_end(tables: &[u8], strings_start: usize) -> Option<usize> {
    if strings_start + 2 > tables.len() {
        return None;
    }
    let mut cursor = strings_start;
    while cursor + 1 < tables.len() {
        if tables[cursor] == 0 && tables[cursor + 1] == 0 {
            return Some(cursor);
        }
        cursor += 1;
    }
    None
}

fn smbios_string(strings: &[u8], index: u8) -> Option<String> {
    if index == 0 || strings.is_empty() {
        return None;
    }
    let raw = strings.split(|&b| b == 0).nth((index - 1) as usize)?;
    if raw.is_empty() {
        return None;
    }
    let text: String = String::from_utf8_lossy(raw)
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Encodes method signatures onto a synthetic [`WmiObject`] (for deterministic
/// `MockWmiSession` tests without invoking live Windows COM metadata queries).
pub fn attach_wmi_method_signatures(
    class_object: &mut WmiObject,
    signatures: &BTreeMap<String, EcWmiMethodSignature>,
) {
    class_object
        .properties
        .insert(METHOD_SIG_PRESENT_MARKER.to_string(), WmiValue::Bool(true));
    for (name, sig) in signatures {
        class_object.properties.insert(
            format!("{METHOD_SIG_PROP_PREFIX}{name}"),
            WmiValue::String(encode_method_signature(*sig)),
        );
    }
}

/// Extracts method signatures attached to a [`WmiObject`] via
/// [`attach_wmi_method_signatures`]. Returns `None` if the object does not carry
/// synthetic signature metadata.
pub fn extract_wmi_method_signatures_from_object(
    class_object: &WmiObject,
) -> Option<BTreeMap<String, EcWmiMethodSignature>> {
    let has_marker = class_object
        .get(METHOD_SIG_PRESENT_MARKER)
        .and_then(WmiValue::as_bool)
        == Some(true);
    let mut signatures = BTreeMap::new();
    let mut found_any = false;
    for (key, value) in &class_object.properties {
        if let Some(method_name) = key.strip_prefix(METHOD_SIG_PROP_PREFIX)
            && let Some(spec) = value.as_str()
            && let Some(sig) = decode_method_signature(spec)
        {
            found_any = true;
            signatures.insert(method_name.to_string(), sig);
        }
    }
    (has_marker || found_any).then_some(signatures)
}

fn encode_cim_slot(ty: Option<EcWmiCimType>, is_array: bool) -> &'static str {
    match (ty, is_array) {
        (None, _) => "none",
        (Some(EcWmiCimType::UInt8), false) => "uint8",
        (Some(EcWmiCimType::UInt8), true) => "uint8[]",
        (Some(EcWmiCimType::UInt32), false) => "uint32",
        (Some(EcWmiCimType::UInt32), true) => "uint32[]",
        (Some(EcWmiCimType::UInt64), false) => "uint64",
        (Some(EcWmiCimType::UInt64), true) => "uint64[]",
        (Some(EcWmiCimType::Other), false) => "other",
        (Some(EcWmiCimType::Other), true) => "other[]",
    }
}

fn decode_cim_slot(token: &str) -> Option<(Option<EcWmiCimType>, bool)> {
    Some(match token.trim() {
        "none" => (None, false),
        "uint8" => (Some(EcWmiCimType::UInt8), false),
        "uint8[]" => (Some(EcWmiCimType::UInt8), true),
        "uint32" => (Some(EcWmiCimType::UInt32), false),
        "uint32[]" => (Some(EcWmiCimType::UInt32), true),
        "uint64" => (Some(EcWmiCimType::UInt64), false),
        "uint64[]" => (Some(EcWmiCimType::UInt64), true),
        "other" => (Some(EcWmiCimType::Other), false),
        "other[]" => (Some(EcWmiCimType::Other), true),
        _ => return None,
    })
}

fn encode_method_signature(sig: EcWmiMethodSignature) -> String {
    format!(
        "in={};out={};ret={}",
        encode_cim_slot(sig.input_type, sig.input_is_array),
        encode_cim_slot(sig.output_type, sig.output_is_array),
        if sig.has_return_status { 1 } else { 0 }
    )
}

fn decode_method_signature(spec: &str) -> Option<EcWmiMethodSignature> {
    let mut sig = EcWmiMethodSignature::default();
    let mut seen_in = false;
    let mut seen_out = false;
    for part in spec.split(';') {
        let (k, v) = part.split_once('=')?;
        match k.trim() {
            "in" => {
                let (ty, arr) = decode_cim_slot(v)?;
                sig.input_type = ty;
                sig.input_is_array = arr;
                seen_in = true;
            }
            "out" => {
                let (ty, arr) = decode_cim_slot(v)?;
                sig.output_type = ty;
                sig.output_is_array = arr;
                seen_out = true;
            }
            "ret" => {
                sig.has_return_status = matches!(v.trim(), "1" | "true");
            }
            _ => return None,
        }
    }
    (seen_in && seen_out).then_some(sig)
}

#[cfg(windows)]
mod win32_wmi_metadata {
    use std::collections::BTreeMap;

    use preysense_platform::com::{ComGuard, OwnedVariant};
    use preysense_platform::windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE,
        RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
    };
    use preysense_platform::windows::Win32::System::Variant::VARIANT;
    use preysense_platform::windows::Win32::System::Wmi::{
        IWbemCallResult, IWbemClassObject, IWbemLocator, IWbemServices,
        WBEM_FLAG_CONNECT_USE_MAX_WAIT, WBEM_FLAG_NONSYSTEM_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
        WBEM_S_TIMEDOUT, WbemLocator,
    };
    use preysense_platform::windows_core::{BSTR, HRESULT, Interface, PCWSTR};

    use crate::devices::{EcWmiCimType, EcWmiMethodSignature, LightingDeviceError};

    use super::decode_cim_type;

    const RPC_C_AUTHN_WINNT: u32 = 10;
    const RPC_C_AUTHZ_NONE: u32 = 0;
    const WMI_METADATA_TIMEOUT_MS: i32 = 5_000;
    const WBEM_E_NOT_FOUND_CODE: i32 = -2147217406; // 0x80041002

    struct MethodEnumGuard<'a>(&'a IWbemClassObject);
    impl Drop for MethodEnumGuard<'_> {
        fn drop(&mut self) {
            // SAFETY: Balances a succeeding `BeginMethodEnumeration`.
            unsafe {
                let _ = self.0.EndMethodEnumeration();
            }
        }
    }

    struct PropEnumGuard<'a>(&'a IWbemClassObject);
    impl Drop for PropEnumGuard<'_> {
        fn drop(&mut self) {
            // SAFETY: Balances a succeeding `BeginEnumeration`.
            unsafe {
                let _ = self.0.EndEnumeration();
            }
        }
    }

    /// Reads read-only WMI method parameter CIM metadata for `class_name` in
    /// `namespace` via native COM (`IWbemClassObject::BeginMethodEnumeration` /
    /// `NextMethod`), matching `AcerEcLightingDevice.ReadWmiSignatures`.
    pub fn read_win32_wmi_method_signatures(
        namespace: &str,
        class_name: &str,
    ) -> Result<BTreeMap<String, EcWmiMethodSignature>, LightingDeviceError> {
        let _com = ComGuard::init_mta().map_err(|e| {
            LightingDeviceError::Io(format!("COM init for WMI metadata failed: {e}"))
        })?;

        let ns = if namespace.trim().is_empty() {
            preysense_defs::wmi::NAMESPACE
        } else {
            namespace
        };

        // Scope all COM interfaces strictly inside `_com` so they are released
        // before `ComGuard::drop` runs `CoUninitialize`.
        read_signatures_with_com(ns, class_name)
    }

    fn read_signatures_with_com(
        namespace: &str,
        class_name: &str,
    ) -> Result<BTreeMap<String, EcWmiMethodSignature>, LightingDeviceError> {
        // SAFETY: `WbemLocator` is the documented in-proc CLSID for WMI client connections.
        let locator: IWbemLocator =
            unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }.map_err(|e| {
                LightingDeviceError::Io(format!("CoCreateInstance(WbemLocator) failed: {e}"))
            })?;

        let ns_bstr = BSTR::from(namespace);
        // SAFETY: Valid `IWbemLocator` and `BSTR` namespace; max-wait flag bounds connection stall.
        let services: IWbemServices = unsafe {
            locator.ConnectServer(
                &ns_bstr,
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                &BSTR::new(),
                None,
            )
        }
        .map_err(|e| {
            LightingDeviceError::Io(format!("WMI ConnectServer('{namespace}') failed: {e}"))
        })?;

        // SAFETY: Configures standard NTLM impersonation blanket on the returned proxy.
        unsafe {
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
        }
        .map_err(|e| LightingDeviceError::Io(format!("CoSetProxyBlanket(WMI) failed: {e}")))?;

        let class_bstr = BSTR::from(class_name);
        let mut pending: Option<IWbemCallResult> = None;
        // SAFETY: Semisynchronous `GetObject` writes a completion proxy into `pending`.
        unsafe {
            services.GetObject(
                &class_bstr,
                WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
                None,
                Some(&mut pending),
            )
        }
        .map_err(|e| {
            LightingDeviceError::Io(format!("WMI GetObject('{class_name}') submit failed: {e}"))
        })?;

        let call = pending.ok_or_else(|| {
            LightingDeviceError::Io(format!(
                "WMI GetObject('{class_name}') returned no completion object."
            ))
        })?;
        let mut class_obj: Option<IWbemClassObject> = None;
        // SAFETY: Preserves the positive `WBEM_S_TIMEDOUT` status while bounding
        // the wait to `WMI_METADATA_TIMEOUT_MS`; out-pointer owns one COM ref on success.
        let hr: HRESULT = unsafe {
            (call.vtable().GetResultObject)(
                call.as_raw(),
                WMI_METADATA_TIMEOUT_MS,
                (&raw mut class_obj).cast(),
            )
        };
        if hr.0 == WBEM_S_TIMEDOUT.0 {
            return Err(LightingDeviceError::Busy(format!(
                "WMI metadata lookup for '{class_name}' timed out."
            )));
        }
        if hr.0 == WBEM_E_NOT_FOUND_CODE {
            return Err(LightingDeviceError::NotFound(format!(
                "WMI class '{class_name}' was not found in '{namespace}'."
            )));
        }
        hr.ok().map_err(|e| {
            LightingDeviceError::Io(format!("WMI GetObject('{class_name}') failed: {e}"))
        })?;

        let class_obj = class_obj.ok_or_else(|| {
            LightingDeviceError::NotFound(format!(
                "WMI class '{class_name}' returned an empty object."
            ))
        })?;

        extract_methods(&class_obj)
    }

    fn extract_methods(
        class_obj: &IWbemClassObject,
    ) -> Result<BTreeMap<String, EcWmiMethodSignature>, LightingDeviceError> {
        // SAFETY: Begins method enumeration on a valid WMI class definition object.
        unsafe { class_obj.BeginMethodEnumeration(0) }.map_err(|e| {
            LightingDeviceError::Io(format!("IWbemClassObject::BeginMethodEnumeration: {e}"))
        })?;
        let _guard = MethodEnumGuard(class_obj);

        let mut signatures = BTreeMap::new();
        loop {
            let mut method_name = BSTR::new();
            let mut in_sig: Option<IWbemClassObject> = None;
            let mut out_sig: Option<IWbemClassObject> = None;
            // SAFETY: Out-parameters are freshly initialized and owned on return.
            unsafe { class_obj.NextMethod(0, &mut method_name, &mut in_sig, &mut out_sig) }
                .map_err(|e| {
                    LightingDeviceError::Io(format!("IWbemClassObject::NextMethod: {e}"))
                })?;
            if method_name.is_empty() {
                break;
            }
            let name = String::from_utf16_lossy(&method_name);
            let (input_type, input_is_array) = match in_sig.as_ref() {
                Some(obj) => find_parameter_type(obj, "gmInput")?.unwrap_or((None, false)),
                None => (None, false),
            };
            let (output_type, output_is_array, has_return_status) = match out_sig.as_ref() {
                Some(obj) => inspect_out_parameters(obj)?,
                None => (None, false, false),
            };
            signatures.insert(
                name,
                EcWmiMethodSignature {
                    input_type,
                    input_is_array,
                    output_type,
                    output_is_array,
                    has_return_status,
                },
            );
        }
        Ok(signatures)
    }

    fn find_parameter_type(
        sig_obj: &IWbemClassObject,
        target_name: &str,
    ) -> Result<Option<(Option<EcWmiCimType>, bool)>, LightingDeviceError> {
        // SAFETY: Enumerates non-system parameter properties on a valid signature object.
        unsafe { sig_obj.BeginEnumeration(WBEM_FLAG_NONSYSTEM_ONLY.0) }.map_err(|e| {
            LightingDeviceError::Io(format!("IWbemClassObject::BeginEnumeration: {e}"))
        })?;
        let _guard = PropEnumGuard(sig_obj);

        loop {
            let mut prop_name = BSTR::new();
            let mut val = VARIANT::default();
            let mut cim_type = 0i32;
            let mut flavor = 0i32;
            // SAFETY: Valid output storage for property enumeration.
            unsafe { sig_obj.Next(0, &mut prop_name, &mut val, &mut cim_type, &mut flavor) }
                .map_err(|e| LightingDeviceError::Io(format!("IWbemClassObject::Next: {e}")))?;
            // Own `val` immediately so `VariantClear` runs even on early exit.
            let _owned_val = OwnedVariant::from_raw(val);
            if prop_name.is_empty() {
                break;
            }
            let name = String::from_utf16_lossy(&prop_name);
            if name.eq_ignore_ascii_case(target_name) {
                let (ty, is_array) = decode_cim_type(cim_type);
                return Ok(Some((Some(ty), is_array)));
            }
        }
        Ok(None)
    }

    fn inspect_out_parameters(
        sig_obj: &IWbemClassObject,
    ) -> Result<(Option<EcWmiCimType>, bool, bool), LightingDeviceError> {
        // SAFETY: Enumerates non-system parameter properties on a valid signature object.
        unsafe { sig_obj.BeginEnumeration(WBEM_FLAG_NONSYSTEM_ONLY.0) }.map_err(|e| {
            LightingDeviceError::Io(format!("IWbemClassObject::BeginEnumeration: {e}"))
        })?;
        let _guard = PropEnumGuard(sig_obj);

        let mut output_type = None;
        let mut output_is_array = false;
        let mut has_return_status = false;

        loop {
            let mut prop_name = BSTR::new();
            let mut val = VARIANT::default();
            let mut cim_type = 0i32;
            let mut flavor = 0i32;
            // SAFETY: Valid output storage for property enumeration.
            unsafe { sig_obj.Next(0, &mut prop_name, &mut val, &mut cim_type, &mut flavor) }
                .map_err(|e| LightingDeviceError::Io(format!("IWbemClassObject::Next: {e}")))?;
            let _owned_val = OwnedVariant::from_raw(val);
            if prop_name.is_empty() {
                break;
            }
            let name = String::from_utf16_lossy(&prop_name);
            if name.eq_ignore_ascii_case("gmOutput") {
                let (ty, is_array) = decode_cim_type(cim_type);
                output_type = Some(ty);
                output_is_array = is_array;
            } else if name.eq_ignore_ascii_case("gmReturn") {
                let (ty, is_array) = decode_cim_type(cim_type);
                has_return_status = ty == EcWmiCimType::UInt8 && !is_array;
            }
        }
        Ok((output_type, output_is_array, has_return_status))
    }
}

#[cfg(windows)]
pub use win32_wmi_metadata::read_win32_wmi_method_signatures;

// ── WmiEcDiscoverySource ─────────────────────────────────────────────────────

/// Lazy factory creating a `Send` [`WmiSession`] only when [`EcDiscoverySource::probe`] runs.
pub type WmiSessionFactory =
    Arc<dyn Fn() -> Result<Box<dyn WmiSession + Send>, String> + Send + Sync>;

/// Lazy factory returning a shared `Arc<Mutex<dyn WmiSession + Send>>` only when
/// [`EcDiscoverySource::probe`] runs.
pub type SharedWmiSessionFactory =
    Arc<dyn Fn() -> Result<Arc<Mutex<dyn WmiSession + Send>>, String> + Send + Sync>;

/// Lazy factory returning an optional [`PhysicalMemoryByteAccess`] backend only
/// when the discovered Acer model requires PSEE enablement (`PT314-51s` / `PHN16-72`).
pub type PhysicalMemoryFactory =
    Arc<dyn Fn() -> Option<Arc<dyn PhysicalMemoryByteAccess>> + Send + Sync>;

/// Pluggable read-only WMI class method signature provider (`(namespace, class_name)`).
pub type EcWmiSignatureProvider = Arc<
    dyn Fn(&str, &str) -> Result<BTreeMap<String, EcWmiMethodSignature>, LightingDeviceError>
        + Send
        + Sync,
>;

/// Production read-only [`EcDiscoverySource`] backed by a lazily constructed
/// [`WmiSession`] and optional [`PhysicalMemoryByteAccess`] factory.
///
/// Performs **zero** hardware I/O, WMI queries, COM initialization, or thread
/// spawning in [`Self::new`]. When [`EcDiscoverySource::probe`] is invoked:
/// 1. Reads raw SMBIOS tables via `MSSmBios_RawSMBiosTables` (never writes).
/// 2. Extracts non-PII system/board identity (Type 1 & Type 2) unless supplied
///    explicitly via [`Self::with_system_identity`].
/// 3. Probes `AcerGamingFunction` (and `AcerGamingLighting` as fallback) for an
///    active instance and method parameter CIM signatures.
/// 4. Performs read-only `GetGamingLED(0x10)` lightbar capability queries and
///    read-only `GetGamingLEDBehavior(1)` / `GetGamingLEDColor(1)` logo probes
///    only when declared and schema-qualified.
/// 5. Invokes the optional physical-memory factory lazily only when the model
///    requires PSEE enablement (`0xFE0B0803` bit 4).
pub struct WmiEcDiscoverySource {
    wmi_factory: WmiSessionFactory,
    physical_memory_factory: Option<PhysicalMemoryFactory>,
    signature_provider: Option<EcWmiSignatureProvider>,
    product_name: Option<String>,
    board_product: Option<String>,
}

impl fmt::Debug for WmiEcDiscoverySource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WmiEcDiscoverySource")
            .field(
                "has_physical_memory_factory",
                &self.physical_memory_factory.is_some(),
            )
            .field(
                "has_custom_signature_provider",
                &self.signature_provider.is_some(),
            )
            .field("product_name", &self.product_name)
            .field("board_product", &self.board_product)
            .finish_non_exhaustive()
    }
}

impl WmiEcDiscoverySource {
    /// Constructs a strictly lazy EC WMI discovery source. Zero hardware or WMI
    /// calls happen until [`EcDiscoverySource::probe`] is called.
    pub fn new(
        wmi_factory: WmiSessionFactory,
        physical_memory_factory: Option<PhysicalMemoryFactory>,
    ) -> Self {
        Self {
            wmi_factory,
            physical_memory_factory,
            signature_provider: None,
            product_name: None,
            board_product: None,
        }
    }

    /// Convenience constructor accepting a lazy factory that returns a shared
    /// `Arc<Mutex<dyn WmiSession + Send>>` for `namespace` (defaults to `root\WMI`).
    pub fn from_shared_factory(
        namespace: impl Into<String>,
        shared_factory: SharedWmiSessionFactory,
        physical_memory_factory: Option<PhysicalMemoryFactory>,
    ) -> Self {
        let ns = namespace.into();
        let adapted: WmiSessionFactory = Arc::new(move || {
            let shared = shared_factory()?;
            Ok(Box::new(SharedWmiSession::new(ns.clone(), shared)))
        });
        Self::new(adapted, physical_memory_factory)
    }

    /// Overrides WMI class method signature inspection (useful for deterministic
    /// unit tests without live COM/WMI access).
    pub fn with_signature_provider(mut self, provider: EcWmiSignatureProvider) -> Self {
        self.signature_provider = Some(provider);
        self
    }

    /// Supplies pre-resolved non-PII `(product_name, board_product)` identity
    /// instead of relying solely on SMBIOS Type 1 / Type 2 parsing.
    pub fn with_system_identity(
        mut self,
        product_name: Option<String>,
        board_product: Option<String>,
    ) -> Self {
        self.product_name = product_name.and_then(trim_non_empty);
        self.board_product = board_product.and_then(trim_non_empty);
        self
    }

    fn resolve_signatures(
        &self,
        session: &mut dyn WmiSession,
        class_name: &str,
    ) -> Result<BTreeMap<String, EcWmiMethodSignature>, LightingDeviceError> {
        if let Some(provider) = &self.signature_provider {
            return provider(session.namespace(), class_name);
        }

        if let Ok(class_obj) = session.get_object(class_name)
            && let Some(synthetic) = extract_wmi_method_signatures_from_object(&class_obj)
        {
            return Ok(synthetic);
        }

        #[cfg(windows)]
        {
            match read_win32_wmi_method_signatures(session.namespace(), class_name) {
                Ok(sigs) => Ok(sigs),
                Err(LightingDeviceError::NotFound(_)) => Ok(BTreeMap::new()),
                Err(err) => Err(err),
            }
        }
        #[cfg(not(windows))]
        {
            Ok(BTreeMap::new())
        }
    }
}

struct ProbedClassCandidate {
    object_path: String,
    signatures: BTreeMap<String, EcWmiMethodSignature>,
    schema: Option<crate::devices::EcWmiSchema>,
    supports_logo: bool,
}

impl EcDiscoverySource for WmiEcDiscoverySource {
    fn probe(&self) -> Result<Option<EcDiscoverySnapshot>, LightingDeviceError> {
        let mut session = (self.wmi_factory)().map_err(|err| {
            LightingDeviceError::Io(format!("Failed to open Acer EC WMI session: {err}"))
        })?;

        let smbios_tables = read_smbios_tables(session.as_mut());
        let (parsed_product, parsed_board) = parse_smbios_system_identity(&smbios_tables);
        let product_name = self.product_name.clone().or(parsed_product);
        let board_product = self.board_product.clone().or(parsed_board);
        let caps = AcerEcLightingCapabilities::from_smbios(&smbios_tables);

        let mut selected: Option<ProbedClassCandidate> = None;
        let mut fallback: Option<ProbedClassCandidate> = None;

        for class_name in [WMI_CLASS_GAMING_FUNCTION, WMI_CLASS_GAMING_LIGHTING] {
            let query = format!("SELECT * FROM {class_name}");
            let Ok(rows) = session.exec_query(&query) else {
                continue;
            };
            let Some(object_path) = rows
                .iter()
                .find_map(|row| resolve_instance_object_path(class_name, row))
            else {
                continue;
            };

            let signatures = self.resolve_signatures(session.as_mut(), class_name)?;
            let schema = caps.and_then(|c| {
                if c.keyboard || c.lightbars {
                    AcerEcLightingDevice::try_resolve_wmi_schema(&signatures, &c)
                } else {
                    None
                }
            });
            let supports_logo = AcerEcLightingDevice::supports_ec_logo_wmi(&signatures);

            let candidate = ProbedClassCandidate {
                object_path,
                signatures,
                schema,
                supports_logo,
            };
            if candidate.schema.is_some() || candidate.supports_logo {
                selected = Some(candidate);
                break;
            }
            if fallback.is_none() {
                fallback = Some(candidate);
            }
        }

        let Some(chosen) = selected.or(fallback) else {
            if caps.is_some_and(|c| c.keyboard || c.lightbars) {
                return Err(LightingDeviceError::NotFound(
                    "Acer gaming WMI instance is unavailable.".into(),
                ));
            }
            return Ok(None);
        };

        let lightbar_capability_reply = probe_lightbar_capabilities(
            session.as_mut(),
            &chosen.object_path,
            caps,
            chosen.schema,
            &chosen.signatures,
        );

        let (logo_behavior_present, logo_color_present) = probe_ec_logo_presence(
            session.as_mut(),
            &chosen.object_path,
            chosen.supports_logo,
            &chosen.signatures,
        );

        let requires_psee = AcerEcLightingProtocol::requires_psee_ec_enable(
            product_name.as_deref(),
            board_product.as_deref(),
        );
        let logo_requires_psee = chosen.supports_logo
            && AcerEcLightingProtocol::requires_logo_psee(
                product_name.as_deref(),
                board_product.as_deref(),
            );
        let physical_memory = if requires_psee || logo_requires_psee {
            self.physical_memory_factory
                .as_ref()
                .and_then(|factory| factory())
        } else {
            None
        };

        let transport: Arc<dyn EcWmiTransport> = Arc::new(WmiSessionEcTransport::new(
            chosen.object_path,
            BoxedWmiSession::new(session),
        ));

        Ok(Some(EcDiscoverySnapshot {
            smbios_tables,
            product_name,
            board_product,
            signatures: chosen.signatures,
            lightbar_capability_reply,
            logo_behavior_present,
            logo_color_present,
            transport,
            physical_memory,
        }))
    }
}

fn trim_non_empty(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn read_prop_ci<'a>(obj: &'a WmiObject, name: &str) -> Option<&'a WmiValue> {
    obj.properties
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

fn read_smbios_tables(session: &mut dyn WmiSession) -> Vec<u8> {
    let Ok(rows) = session.exec_query(WMI_SMBIOS_QUERY) else {
        return Vec::new();
    };
    let mut first_non_empty: Option<Vec<u8>> = None;
    for row in &rows {
        let Some(bytes) = read_prop_ci(row, "SMBiosData").and_then(WmiValue::as_bytes) else {
            continue;
        };
        if bytes.is_empty() {
            continue;
        }
        if AcerEcLightingCapabilities::from_smbios(bytes).is_some() {
            return bytes.to_vec();
        }
        if first_non_empty.is_none() {
            first_non_empty = Some(bytes.to_vec());
        }
    }
    first_non_empty.unwrap_or_default()
}

fn resolve_instance_object_path(class_name: &str, row: &WmiObject) -> Option<String> {
    if let Some(path) = row.path.as_deref().map(str::trim)
        && !path.is_empty()
    {
        return Some(path.to_owned());
    }
    for key in ["__RELPATH", "__PATH"] {
        if let Some(path) = read_prop_ci(row, key)
            .and_then(WmiValue::as_str)
            .map(str::trim)
            && !path.is_empty()
        {
            return Some(path.to_owned());
        }
    }
    read_prop_ci(row, "InstanceName")
        .and_then(WmiValue::as_str)
        .map(str::trim)
        .filter(|inst| !inst.is_empty())
        .map(|inst| format_wmi_instance_path(class_name, inst))
}

fn get_sig_ci(
    signatures: &BTreeMap<String, EcWmiMethodSignature>,
    name: &str,
) -> Option<EcWmiMethodSignature> {
    signatures
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| *v)
}

fn probe_lightbar_capabilities(
    session: &mut dyn WmiSession,
    object_path: &str,
    caps: Option<AcerEcLightingCapabilities>,
    schema: Option<crate::devices::EcWmiSchema>,
    signatures: &BTreeMap<String, EcWmiMethodSignature>,
) -> Option<(u8, Vec<u8>)> {
    let (Some(c), Some(sc)) = (caps, schema) else {
        return None;
    };
    if !c.lightbars
        || sc.led_mask_as_u64
        || sc.zone_color_as_u32
        || !AcerEcLightingProtocol::get_led_command_length(c.major, c.minor)
            .is_ok_and(|len| len >= 12)
    {
        return None;
    }
    let get_led_sig = get_sig_ci(signatures, "GetGamingLED")?;
    if get_led_sig.input_type != Some(EcWmiCimType::UInt32)
        || get_led_sig.input_is_array
        || get_led_sig.output_type != Some(EcWmiCimType::UInt8)
        || !get_led_sig.output_is_array
        || !get_led_sig.has_return_status
    {
        return None;
    }
    let out = session
        .exec_method(
            object_path,
            "GetGamingLED",
            &[(
                "gmInput",
                WmiValue::U32(AcerEcLightingProtocol::LIGHTBAR_CAPABILITY_QUERY),
            )],
        )
        .ok()?;
    let status = read_prop_ci(&out, "gmReturn")
        .and_then(WmiValue::as_u64)
        .and_then(|v| u8::try_from(v).ok())?;
    let bytes = read_prop_ci(&out, "gmOutput")
        .and_then(WmiValue::as_bytes)?
        .to_vec();
    Some((status, bytes))
}

fn probe_ec_logo_presence(
    session: &mut dyn WmiSession,
    object_path: &str,
    supports_logo: bool,
    signatures: &BTreeMap<String, EcWmiMethodSignature>,
) -> (bool, bool) {
    if !supports_logo {
        return (false, false);
    }
    let behavior_ok = read_ec_logo_register(session, object_path, "GetGamingLEDBehavior").is_some();
    if !behavior_ok {
        return (false, false);
    }
    let can_read_color = get_sig_ci(signatures, "GetGamingLEDColor").is_some_and(|s| {
        s.input_type == Some(EcWmiCimType::UInt32)
            && !s.input_is_array
            && s.output_type == Some(EcWmiCimType::UInt64)
            && !s.output_is_array
    });
    let color_ok = can_read_color
        && read_ec_logo_register(session, object_path, "GetGamingLEDColor").is_some();
    (true, color_ok)
}

fn read_ec_logo_register(
    session: &mut dyn WmiSession,
    object_path: &str,
    method: &str,
) -> Option<u64> {
    let out = session
        .exec_method(object_path, method, &[("gmInput", WmiValue::U32(1))])
        .ok()?;
    let value = read_prop_ci(&out, "gmOutput").and_then(WmiValue::as_u64)?;
    ((value & 0xFF) == 0).then_some(value >> 8)
}

// ── Unit Tests (Deterministic, Hardware-Free, Zero Live OEM/WMI Access) ──────

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Instant;

    use preysense_platform::wmi::MockWmiSession;

    use crate::devices::{AcerLightingPipeClient, EcWmiPayload, EcWmiSchema};

    fn assert_send_sync<T: Send + Sync>() {}

    fn build_smbios_type_172(major: u8, minor: u8, zones: u16, rgb: bool, bars: bool) -> Vec<u8> {
        let mut entry = vec![
            preysense_defs::smbios_and_lighting::SMBIOS_TYPE,
            0, // length patched below
            0x01,
            0x00,
            major,
            minor,
        ];
        if zones > 0 {
            entry.push(8);
            entry.extend_from_slice(&zones.to_le_bytes());
        }
        if rgb {
            entry.push(10);
            entry.extend_from_slice(&2u16.to_le_bytes());
        }
        if bars {
            entry.push(23);
            entry.extend_from_slice(&1u16.to_le_bytes());
        }
        entry[1] = entry.len() as u8;
        entry.extend_from_slice(&[0, 0]); // double-NUL string terminator
        entry
    }

    fn build_smbios_with_identity(
        product_name: Option<&str>,
        board_product: Option<&str>,
        type_172: &[u8],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(prod) = product_name {
            // Type 1: System Information, formatted len 8, Product Name index at 0x05 = 1
            out.extend_from_slice(&[1, 8, 0x01, 0x00, 0, 1, 0, 0]);
            out.extend_from_slice(prod.as_bytes());
            out.extend_from_slice(&[0, 0]);
        }
        if let Some(board) = board_product {
            // Type 2: Baseboard Information, formatted len 8, Product index at 0x05 = 1
            out.extend_from_slice(&[2, 8, 0x02, 0x00, 0, 1, 0, 0]);
            out.extend_from_slice(board.as_bytes());
            out.extend_from_slice(&[0, 0]);
        }
        out.extend_from_slice(type_172);
        // End-of-table Type 127
        out.extend_from_slice(&[127, 4, 0x7F, 0x00, 0, 0]);
        out
    }

    fn modern_ec_signatures() -> BTreeMap<String, EcWmiMethodSignature> {
        let mut sigs = BTreeMap::new();
        sigs.insert(
            "SetGamingKBBacklight".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt8),
                input_is_array: true,
                output_type: Some(EcWmiCimType::UInt32),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs.insert(
            "SetGamingRgbKb".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt64),
                input_is_array: false,
                output_type: Some(EcWmiCimType::UInt32),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs.insert(
            "SetGamingLED".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt8),
                input_is_array: true,
                output_type: Some(EcWmiCimType::UInt32),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs.insert(
            "GetGamingLED".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt32),
                input_is_array: false,
                output_type: Some(EcWmiCimType::UInt8),
                output_is_array: true,
                has_return_status: true,
            },
        );
        sigs.insert(
            "GetGamingKBBacklight".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt32),
                input_is_array: false,
                output_type: Some(EcWmiCimType::UInt8),
                output_is_array: true,
                has_return_status: true,
            },
        );
        sigs
    }

    fn legacy_clubman_signatures() -> BTreeMap<String, EcWmiMethodSignature> {
        let mut sigs = BTreeMap::new();
        sigs.insert(
            "SetGamingKBBacklight".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt8),
                input_is_array: true,
                output_type: Some(EcWmiCimType::UInt32),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs.insert(
            "SetGamingRgbKb".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt32),
                input_is_array: false,
                output_type: Some(EcWmiCimType::UInt64),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs.insert(
            "SetGamingLED".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt64),
                input_is_array: false,
                output_type: Some(EcWmiCimType::UInt32),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs.insert(
            "GetGamingKBBacklight".into(),
            EcWmiMethodSignature {
                input_type: None,
                input_is_array: false,
                output_type: Some(EcWmiCimType::UInt8),
                output_is_array: true,
                has_return_status: true,
            },
        );
        sigs.insert(
            "GetGamingSysInfo".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt32),
                input_is_array: false,
                output_type: Some(EcWmiCimType::UInt64),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs
    }

    fn ec_logo_signatures() -> BTreeMap<String, EcWmiMethodSignature> {
        let mut sigs = BTreeMap::new();
        sigs.insert(
            "GetGamingLEDBehavior".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt32),
                input_is_array: false,
                output_type: Some(EcWmiCimType::UInt64),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs.insert(
            "SetGamingLEDBehavior".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt64),
                input_is_array: false,
                output_type: Some(EcWmiCimType::UInt32),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs.insert(
            "SetGamingLEDColor".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt64),
                input_is_array: false,
                output_type: Some(EcWmiCimType::UInt32),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs.insert(
            "GetGamingLEDColor".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt32),
                input_is_array: false,
                output_type: Some(EcWmiCimType::UInt64),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs
    }

    #[test]
    fn public_adapters_are_send_and_sync() {
        assert_send_sync::<Win32NamedPipeTransport>();
        assert_send_sync::<Win32NamedPipeSession>();
        assert_send_sync::<WmiEcDiscoverySource>();
        assert_send_sync::<FnPhysicalMemoryAccess>();
        assert_send_sync::<SharedWmiSession>();
    }

    #[test]
    fn pipe_path_normalization_and_timeout_clamping() {
        assert_eq!(
            normalize_local_pipe_path("AcerLightingService_NamedPipe").unwrap(),
            r"\\.\pipe\AcerLightingService_NamedPipe"
        );
        assert_eq!(
            normalize_local_pipe_path("AcerLightingService").unwrap(),
            r"\\.\pipe\AcerLightingService"
        );
        assert_eq!(
            normalize_local_pipe_path(r"\\.\pipe\AcerLightingService").unwrap(),
            r"\\.\pipe\AcerLightingService"
        );
        assert_eq!(
            normalize_local_pipe_path(r"\\.\PIPE\TestPipe_1").unwrap(),
            r"\\.\pipe\TestPipe_1"
        );

        for invalid in [
            "",
            "   ",
            "bad\0pipe",
            r"\\remote-host\pipe\AcerLightingService",
            r"\\.\pipe\",
            r"\\.\pipe\sub\nested",
            "../escape",
            "a/b",
            "C:pipe",
        ] {
            assert!(
                matches!(
                    normalize_local_pipe_path(invalid),
                    Err(LightingDeviceError::InvalidArgument(_))
                ),
                "expected InvalidArgument for {invalid:?}"
            );
        }

        assert!(matches!(
            validate_pipe_timeout(Duration::ZERO),
            Err(LightingDeviceError::InvalidArgument(_))
        ));
        assert!(matches!(
            validate_pipe_timeout(Duration::from_millis(i32::MAX as u64 + 1)),
            Err(LightingDeviceError::InvalidArgument(_))
        ));
        assert_eq!(
            validate_pipe_timeout(Duration::from_millis(50)).unwrap(),
            50
        );

        // WaitNamedPipeW must never receive 0 (default) or u32::MAX (infinite).
        assert_eq!(clamp_wait_named_pipe_ms(Duration::ZERO), 1);
        assert_eq!(clamp_wait_named_pipe_ms(Duration::from_millis(1)), 1);
        assert_eq!(clamp_wait_named_pipe_ms(Duration::from_millis(2)), 2);
        assert_eq!(
            clamp_wait_named_pipe_ms(Duration::from_secs(u64::MAX / 2)),
            MAX_WIN32_WAIT_MS
        );
        assert_ne!(clamp_wait_named_pipe_ms(Duration::from_secs(10)), 0);
        assert_ne!(clamp_wait_named_pipe_ms(Duration::from_secs(10)), u32::MAX);

        // WaitForSingleObject must never receive INFINITE (u32::MAX).
        assert_eq!(clamp_wait_object_ms(Duration::ZERO), 1);
        assert_eq!(clamp_wait_object_ms(Duration::from_millis(25)), 25);
        assert_eq!(
            clamp_wait_object_ms(Duration::from_secs(u64::MAX / 2)),
            MAX_WIN32_WAIT_MS
        );
    }

    #[test]
    fn cim_type_and_signature_codec_cover_all_ec_variants() {
        assert_eq!(decode_cim_type(17), (EcWmiCimType::UInt8, false));
        assert_eq!(decode_cim_type(17 | 0x2000), (EcWmiCimType::UInt8, true));
        assert_eq!(decode_cim_type(19), (EcWmiCimType::UInt32, false));
        assert_eq!(decode_cim_type(21), (EcWmiCimType::UInt64, false));
        assert_eq!(decode_cim_type(8), (EcWmiCimType::Other, false));
        assert_eq!(decode_cim_type(8 | 0x2000), (EcWmiCimType::Other, true));

        let mut obj = WmiObject::default();
        let expected = modern_ec_signatures();
        attach_wmi_method_signatures(&mut obj, &expected);
        let decoded = extract_wmi_method_signatures_from_object(&obj).expect("synthetic sigs");
        assert_eq!(decoded, expected);

        assert_eq!(
            format_wmi_instance_path("AcerGamingFunction", r"ACPI\PNP0C14\0_0"),
            r#"AcerGamingFunction.InstanceName="ACPI\\PNP0C14\\0_0""#
        );
    }

    #[test]
    fn constructors_perform_zero_io_or_factory_invocations() {
        let pipe = Win32NamedPipeTransport::new();
        assert!(format!("{pipe:?}").contains("Win32NamedPipeTransport"));

        let service_probe_called = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&service_probe_called);
        let custom_pipe = Win32NamedPipeTransport::with_service_probe(move |_| {
            flag.store(true, Ordering::SeqCst);
            false
        });
        assert!(!service_probe_called.load(Ordering::SeqCst));
        assert!(!custom_pipe.is_service_running("NonexistentService"));
        assert!(service_probe_called.load(Ordering::SeqCst));

        let wmi_calls = Arc::new(AtomicUsize::new(0));
        let mem_calls = Arc::new(AtomicUsize::new(0));
        let sig_calls = Arc::new(AtomicUsize::new(0));
        let wc = Arc::clone(&wmi_calls);
        let mc = Arc::clone(&mem_calls);
        let sc = Arc::clone(&sig_calls);

        let source = WmiEcDiscoverySource::new(
            Arc::new(move || {
                wc.fetch_add(1, Ordering::SeqCst);
                Err("should not run in new()".into())
            }),
            Some(Arc::new(move || {
                mc.fetch_add(1, Ordering::SeqCst);
                None
            })),
        )
        .with_signature_provider(Arc::new(move |_, _| {
            sc.fetch_add(1, Ordering::SeqCst);
            Ok(BTreeMap::new())
        }));

        assert!(format!("{source:?}").contains("WmiEcDiscoverySource"));
        assert_eq!(wmi_calls.load(Ordering::SeqCst), 0);
        assert_eq!(mem_calls.load(Ordering::SeqCst), 0);
        assert_eq!(sig_calls.load(Ordering::SeqCst), 0);

        let read_called = Arc::new(AtomicBool::new(false));
        let write_called = Arc::new(AtomicBool::new(false));
        let rc = Arc::clone(&read_called);
        let wc2 = Arc::clone(&write_called);
        let phys = FnPhysicalMemoryAccess::new(
            move |addr| {
                rc.store(true, Ordering::SeqCst);
                Some((addr & 0xFF) as u8)
            },
            move |_, _| {
                wc2.store(true, Ordering::SeqCst);
                true
            },
        );
        assert!(!read_called.load(Ordering::SeqCst));
        assert!(!write_called.load(Ordering::SeqCst));
        assert_eq!(phys.read_physical_byte(0xFE0B_0803), Some(0x03));
        assert!(phys.write_physical_byte(0xFE0B_0803, 0x10));
        assert!(read_called.load(Ordering::SeqCst));
        assert!(write_called.load(Ordering::SeqCst));
    }

    #[test]
    fn missing_and_invalid_pipe_paths_fast_fail_immediately() {
        let transport = Win32NamedPipeTransport::with_service_probe(|_| false);

        // Invalid paths reject before touching Win32.
        assert!(matches!(
            transport.connect("", Duration::from_secs(3)),
            Err(LightingDeviceError::InvalidArgument(_))
        ));
        assert!(matches!(
            transport.connect(r"\\other\pipe\AcerLightingService", Duration::from_secs(3)),
            Err(LightingDeviceError::InvalidArgument(_))
        ));
        assert!(matches!(
            transport.connect("ValidPipeName", Duration::ZERO),
            Err(LightingDeviceError::InvalidArgument(_))
        ));

        // Nonexistent local pipe must fast-fail with NotFound well under the 3 s timeout.
        let nonexistent = format!(
            "PreySense_NonExistent_TestPipe_{}_{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        );
        let started = Instant::now();
        let err = transport
            .connect(&nonexistent, Duration::from_secs(3))
            .unwrap_err();
        let elapsed = started.elapsed();
        assert!(
            matches!(err, LightingDeviceError::NotFound(_)),
            "expected NotFound, got {err:?}"
        );
        assert!(
            elapsed < Duration::from_millis(500),
            "missing pipe took too long ({elapsed:?}), violated fast-fail"
        );
    }

    #[test]
    fn wmi_discovery_resolves_modern_keyboard_and_lightbars_from_fake_session() {
        let smbios = build_smbios_with_identity(
            Some("Predator PH16-71"),
            Some("Raptor_RPL"),
            &build_smbios_type_172(2, 91, 4, true, true),
        );
        let inst_path = r#"AcerGamingFunction.InstanceName="ACPI\\PNP0C14\\0_0""#;

        let mut mock = MockWmiSession::new(r"root\WMI");
        let mut smbios_row = WmiObject::default();
        smbios_row
            .properties
            .insert("SMBiosData".into(), WmiValue::ByteArray(smbios));
        mock.query_results
            .insert(WMI_SMBIOS_QUERY.into(), vec![smbios_row]);

        let mut inst_row = WmiObject::default();
        inst_row.properties.insert(
            "InstanceName".into(),
            WmiValue::String(r"ACPI\PNP0C14\0_0".into()),
        );
        mock.query_results.insert(
            format!("SELECT * FROM {WMI_CLASS_GAMING_FUNCTION}"),
            vec![inst_row],
        );

        let mut class_obj = WmiObject::default();
        attach_wmi_method_signatures(&mut class_obj, &modern_ec_signatures());
        mock.objects
            .insert(WMI_CLASS_GAMING_FUNCTION.into(), class_obj);

        // Front side (offset 5..7) has 2 LEDs active (mask bits 0..4 = 0, rest 0b11 = 0xFFF0),
        // other sides inactive (0xFFFF).
        let mut led_reply = vec![0u8; 16];
        led_reply[5..7].copy_from_slice(&0xFFF0u16.to_le_bytes());
        led_reply[7..13].fill(0xFF);
        let mut get_led_out = WmiObject::default();
        get_led_out
            .properties
            .insert("gmReturn".into(), WmiValue::U8(0));
        get_led_out
            .properties
            .insert("gmOutput".into(), WmiValue::ByteArray(led_reply));
        mock.method_responses
            .insert((inst_path.into(), "GetGamingLED".into()), get_led_out);

        let mut set_ok = WmiObject::default();
        set_ok
            .properties
            .insert("gmOutput".into(), WmiValue::U32(0));
        mock.method_responses
            .insert((inst_path.into(), "SetGamingLED".into()), set_ok.clone());

        let shared_mock = Arc::new(Mutex::new(mock));
        let mem_factory_calls = Arc::new(AtomicUsize::new(0));
        let mc = Arc::clone(&mem_factory_calls);
        let shared_for_factory = Arc::clone(&shared_mock);

        let source = WmiEcDiscoverySource::from_shared_factory(
            r"root\WMI",
            Arc::new(move || {
                Ok(Arc::clone(&shared_for_factory) as Arc<Mutex<dyn WmiSession + Send>>)
            }),
            Some(Arc::new(move || {
                mc.fetch_add(1, Ordering::SeqCst);
                None
            })),
        );

        let (devices, diag) =
            AcerEcLightingDevice::discover_with_source(&source, false, false, None);
        assert_eq!(
            devices.len(),
            2,
            "expected keyboard + front lightbar: {diag}"
        );
        assert!(devices[0].is_keyboard());
        assert_eq!(devices[0].led_count, 4);
        assert_eq!(devices[1].side_selector, 1);
        assert_eq!(devices[1].led_count, 2);
        // Non-PSEE model must NOT invoke physical memory factory.
        assert_eq!(mem_factory_calls.load(Ordering::SeqCst), 0);

        // Verify read-only discovery issued zero Set* methods.
        {
            let mock = shared_mock.lock().unwrap();
            assert_eq!(mock.recorded_calls.len(), 1);
            assert_eq!(mock.recorded_calls[0].method_name, "GetGamingLED");
            assert_eq!(mock.recorded_calls[0].object_path, inst_path);
        }

        // Transport inside the snapshot works for subsequent WMI calls.
        let snap = source.probe().unwrap().unwrap();
        assert_eq!(snap.product_name.as_deref(), Some("Predator PH16-71"));
        assert_eq!(snap.board_product.as_deref(), Some("Raptor_RPL"));
        assert_eq!(
            snap.transport
                .invoke("SetGamingLED", EcWmiPayload::Bytes(vec![8; 16]))
                .unwrap(),
            0
        );
    }

    #[test]
    fn wmi_discovery_falls_back_to_acer_gaming_lighting_and_lazily_activates_psee_for_clubman() {
        let smbios = build_smbios_with_identity(
            Some("Predator PT314-51s"),
            Some("Clubman_TLM"),
            &build_smbios_type_172(2, 85, 3, true, false),
        );
        let mut mock = MockWmiSession::new(r"root\WMI");
        let mut smbios_row = WmiObject::default();
        smbios_row
            .properties
            .insert("SMBiosData".into(), WmiValue::ByteArray(smbios));
        mock.query_results
            .insert(WMI_SMBIOS_QUERY.into(), vec![smbios_row]);

        // AcerGamingFunction absent; AcerGamingLighting present.
        let mut lighting_row = WmiObject::default();
        lighting_row.properties.insert(
            "InstanceName".into(),
            WmiValue::String(r"ACPI\PNP0C14\1".into()),
        );
        mock.query_results.insert(
            format!("SELECT * FROM {WMI_CLASS_GAMING_LIGHTING}"),
            vec![lighting_row],
        );

        let mem_factory_calls = Arc::new(AtomicUsize::new(0));
        let mc = Arc::clone(&mem_factory_calls);
        let shared_mock = Arc::new(Mutex::new(mock));
        let shared_for_factory = Arc::clone(&shared_mock);

        let source = WmiEcDiscoverySource::from_shared_factory(
            r"root\WMI",
            Arc::new(move || {
                Ok(Arc::clone(&shared_for_factory) as Arc<Mutex<dyn WmiSession + Send>>)
            }),
            Some(Arc::new(move || {
                mc.fetch_add(1, Ordering::SeqCst);
                Some(Arc::new(FnPhysicalMemoryAccess::new(
                    |_| Some(0x10),
                    |_, _| true,
                )))
            })),
        )
        .with_signature_provider(Arc::new(|_ns, class_name| {
            if class_name == WMI_CLASS_GAMING_LIGHTING {
                Ok(legacy_clubman_signatures())
            } else {
                Ok(BTreeMap::new())
            }
        }));

        let snap = source
            .probe()
            .unwrap()
            .expect("snapshot from AcerGamingLighting");
        assert!(snap.physical_memory.is_some());
        assert_eq!(mem_factory_calls.load(Ordering::SeqCst), 1);

        let schema = AcerEcLightingDevice::try_resolve_wmi_schema(
            &snap.signatures,
            &AcerEcLightingCapabilities::from_smbios(&snap.smbios_tables).unwrap(),
        )
        .expect("legacy Clubman schema");
        assert_eq!(
            schema,
            EcWmiSchema {
                led_mask_as_u64: true,
                zone_color_as_u32: true,
                get_backlight_takes_input: false,
                supports_get_gaming_sys_info: true,
            }
        );

        let (devices, diag) =
            AcerEcLightingDevice::discover_with_source(&source, false, false, None);
        assert_eq!(devices.len(), 1, "expected 3-zone Clubman keyboard: {diag}");
        assert_eq!(devices[0].led_count, 3);
    }

    #[test]
    fn wmi_discovery_probes_ec_logo_and_maps_missing_or_failing_sessions_cleanly() {
        // 1. Factory error propagates as LightingDeviceError::Io (never panics).
        let failing = WmiEcDiscoverySource::new(Arc::new(|| Err("COM unavailable".into())), None);
        assert!(matches!(failing.probe(), Err(LightingDeviceError::Io(_))));

        // 2. Empty session with no SMBIOS / WMI classes returns Ok(None).
        let empty = WmiEcDiscoverySource::new(
            Arc::new(|| Ok(Box::new(MockWmiSession::new(r"root\WMI")))),
            None,
        );
        assert!(empty.probe().unwrap().is_none());

        // 3. SMBIOS declares EC lighting but AcerGamingFunction instance is missing -> NotFound.
        let mut missing_inst_mock = MockWmiSession::new(r"root\WMI");
        let mut smbios_row = WmiObject::default();
        smbios_row.properties.insert(
            "SMBiosData".into(),
            WmiValue::ByteArray(build_smbios_type_172(2, 91, 4, true, false)),
        );
        missing_inst_mock
            .query_results
            .insert(WMI_SMBIOS_QUERY.into(), vec![smbios_row]);
        let missing_inst_shared = Arc::new(Mutex::new(missing_inst_mock));
        let missing_source = WmiEcDiscoverySource::from_shared_factory(
            r"root\WMI",
            Arc::new(move || {
                Ok(Arc::clone(&missing_inst_shared) as Arc<Mutex<dyn WmiSession + Send>>)
            }),
            None,
        );
        assert!(matches!(
            missing_source.probe(),
            Err(LightingDeviceError::NotFound(_))
        ));

        // 4. EC logo-only discovery on PHN16-72 / EQE_RTX activates logo PSEE + readback flags.
        let inst_path = r#"AcerGamingFunction.InstanceName="ACPI\\PNP0C14\\0""#;
        let mut logo_mock = MockWmiSession::new(r"root\WMI");
        let inst_row = WmiObject {
            path: Some(inst_path.into()),
            ..Default::default()
        };
        logo_mock.query_results.insert(
            format!("SELECT * FROM {WMI_CLASS_GAMING_FUNCTION}"),
            vec![inst_row],
        );
        let mut beh_out = WmiObject::default();
        beh_out
            .properties
            .insert("gmOutput".into(), WmiValue::U64(0x0100)); // low status byte == 0
        logo_mock
            .method_responses
            .insert((inst_path.into(), "GetGamingLEDBehavior".into()), beh_out);
        let mut col_out = WmiObject::default();
        col_out
            .properties
            .insert("gmOutput".into(), WmiValue::U64(0x64FF_0000_0000)); // low status byte == 0
        logo_mock
            .method_responses
            .insert((inst_path.into(), "GetGamingLEDColor".into()), col_out);

        let logo_shared = Arc::new(Mutex::new(logo_mock));
        let psee_activated = Arc::new(AtomicBool::new(false));
        let pa = Arc::clone(&psee_activated);
        let logo_source = WmiEcDiscoverySource::from_shared_factory(
            r"root\WMI",
            Arc::new(move || Ok(Arc::clone(&logo_shared) as Arc<Mutex<dyn WmiSession + Send>>)),
            Some(Arc::new(move || {
                pa.store(true, Ordering::SeqCst);
                Some(Arc::new(FnPhysicalMemoryAccess::new(
                    |_| Some(0x10),
                    |_, _| true,
                )))
            })),
        )
        .with_system_identity(Some("Predator PHN16-72".into()), Some("EQE_RTX".into()))
        .with_signature_provider(Arc::new(|_, _| Ok(ec_logo_signatures())));

        let snap = logo_source.probe().unwrap().expect("logo snapshot");
        assert!(snap.logo_behavior_present);
        assert!(snap.logo_color_present);
        assert!(snap.physical_memory.is_some());
        assert!(psee_activated.load(Ordering::SeqCst));

        let (devices, _) =
            AcerEcLightingDevice::discover_with_source(&logo_source, false, false, None);
        assert_eq!(devices.len(), 1);
        assert!(devices[0].is_logo());
    }

    #[test]
    fn wmi_discovery_handles_unsupported_schema_partial_lightbar_failure_and_shared_lock_contention()
     {
        // 1. Unsupported schema on AcerGamingFunction with absent AcerGamingLighting
        //    yields the exact unsupported-schema diagnostic (no panic, no fallback to live COM).
        let smbios = build_smbios_with_identity(
            Some("Predator PH16-71"),
            Some("Raptor_RPL"),
            &build_smbios_type_172(2, 91, 4, true, true),
        );
        let mut unsupported_mock = MockWmiSession::new(r"root\WMI");
        let mut smbios_row = WmiObject::default();
        smbios_row
            .properties
            .insert("SMBiosData".into(), WmiValue::ByteArray(smbios));
        unsupported_mock
            .query_results
            .insert(WMI_SMBIOS_QUERY.into(), vec![smbios_row.clone()]);
        let mut inst_row = WmiObject::default();
        inst_row.properties.insert(
            "InstanceName".into(),
            WmiValue::String(r"ACPI\PNP0C14\0".into()),
        );
        unsupported_mock.query_results.insert(
            format!("SELECT * FROM {WMI_CLASS_GAMING_FUNCTION}"),
            vec![inst_row.clone()],
        );
        let mut empty_class = WmiObject::default();
        attach_wmi_method_signatures(&mut empty_class, &BTreeMap::new());
        unsupported_mock
            .objects
            .insert(WMI_CLASS_GAMING_FUNCTION.into(), empty_class);

        let unsupported_shared = Arc::new(Mutex::new(unsupported_mock));
        let u_ref = Arc::clone(&unsupported_shared);
        let unsupported_source = WmiEcDiscoverySource::from_shared_factory(
            r"root\WMI",
            Arc::new(move || Ok(Arc::clone(&u_ref) as Arc<Mutex<dyn WmiSession + Send>>)),
            None,
        );
        let (devices, diag) =
            AcerEcLightingDevice::discover_with_source(&unsupported_source, false, false, None);
        assert!(devices.is_empty());
        assert_eq!(diag, "Acer EC lighting method schema is unsupported.");

        // 2. When GetGamingLED fails on a keyboard+lightbar laptop, the keyboard still discovers cleanly.
        let mut partial_mock = MockWmiSession::new(r"root\WMI");
        partial_mock
            .query_results
            .insert(WMI_SMBIOS_QUERY.into(), vec![smbios_row]);
        partial_mock.query_results.insert(
            format!("SELECT * FROM {WMI_CLASS_GAMING_FUNCTION}"),
            vec![inst_row],
        );
        let mut modern_class = WmiObject::default();
        attach_wmi_method_signatures(&mut modern_class, &modern_ec_signatures());
        partial_mock
            .objects
            .insert(WMI_CLASS_GAMING_FUNCTION.into(), modern_class);
        let partial_shared = Arc::new(Mutex::new(partial_mock));
        let p_ref = Arc::clone(&partial_shared);
        let partial_source = WmiEcDiscoverySource::from_shared_factory(
            r"root\WMI",
            Arc::new(move || Ok(Arc::clone(&p_ref) as Arc<Mutex<dyn WmiSession + Send>>)),
            None,
        );
        let (devices, _) =
            AcerEcLightingDevice::discover_with_source(&partial_source, false, false, None);
        assert_eq!(devices.len(), 1);
        assert!(devices[0].is_keyboard());
        assert_eq!(devices[0].led_count, 4);

        // 3. SharedWmiSession never blocks when the inner mutex is already held (stall containment).
        let busy_inner: Arc<Mutex<dyn WmiSession + Send>> =
            Arc::new(Mutex::new(MockWmiSession::new(r"root\WMI")));
        let _held = busy_inner.lock().unwrap();
        let mut shared = SharedWmiSession::new(r"root\WMI", Arc::clone(&busy_inner));
        assert!(matches!(
            shared.exec_query(WMI_SMBIOS_QUERY),
            Err(WmiError::Operation { .. })
        ));
    }

    #[cfg(windows)]
    mod win32_loopback_pipe_tests {
        use super::*;

        use std::sync::mpsc;
        use std::thread;

        use preysense_platform::win32::{OwnedHandle, to_wide_null};
        use preysense_platform::windows::Win32::Foundation::ERROR_PIPE_CONNECTED;
        use preysense_platform::windows::Win32::Storage::FileSystem::{
            FlushFileBuffers, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
        };
        use preysense_platform::windows::Win32::System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE,
            PIPE_TYPE_MESSAGE, PIPE_WAIT,
        };
        use preysense_platform::windows_core::PCWSTR;

        static PIPE_SEQ: AtomicUsize = AtomicUsize::new(1);

        fn unique_test_pipe_name(tag: &str) -> String {
            let seq = PIPE_SEQ.fetch_add(1, Ordering::Relaxed);
            format!("PreySense_TestPipe_{tag}_{}_{}", std::process::id(), seq)
        }

        fn create_message_pipe_server(bare_name: &str) -> OwnedHandle {
            let full = normalize_local_pipe_path(bare_name).unwrap();
            let wide = to_wide_null(&full);
            // SAFETY: Creates a local message-mode named pipe solely for this unit test.
            let raw = unsafe {
                CreateNamedPipeW(
                    PCWSTR(wide.as_ptr()),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT,
                    1,
                    65_536,
                    65_536,
                    1_000,
                    None,
                )
            };
            OwnedHandle::new(raw).expect("CreateNamedPipeW must succeed for unique test pipe")
        }

        fn accept_one_client(server: &OwnedHandle) {
            // SAFETY: Blocking accept on the unit-test server thread before client connects.
            let res = unsafe { ConnectNamedPipe(server.as_raw(), None) };
            if let Err(err) = res {
                assert_eq!(
                    err.code(),
                    ERROR_PIPE_CONNECTED.to_hresult(),
                    "unexpected ConnectNamedPipe error: {err}"
                );
            }
        }

        fn encode_pipe_response(blocks: &[&[u8]]) -> Vec<u8> {
            let mut msg = Vec::new();
            msg.push(blocks.len() as u8);
            for b in blocks {
                msg.extend_from_slice(&(b.len() as u32).to_le_bytes());
                msg.extend_from_slice(b);
            }
            msg
        }

        #[test]
        fn win32_named_pipe_round_trip_single_and_multi_chunk_error_more_data() {
            let pipe_name = unique_test_pipe_name("framing");
            let server = create_message_pipe_server(&pipe_name);

            // Build a multi-chunk response larger than AcerLightingPipeClient's 4096-byte
            // chunk buffer: 1500 LEDs = 6000 bytes + framing header.
            let led_count: i32 = 1500;
            let mut led_bytes = Vec::with_capacity((led_count as usize) * 4);
            for i in 0..led_count as u32 {
                led_bytes.extend_from_slice(&(0x0010_0000 | i).to_le_bytes());
            }
            let expected_response = encode_pipe_response(&[&led_count.to_le_bytes(), &led_bytes]);
            assert!(expected_response.len() > 4096);

            let (ready_tx, ready_rx) = mpsc::channel();
            let resp_for_server = expected_response.clone();
            let server_thread = thread::spawn(move || {
                ready_tx.send(()).unwrap();
                accept_one_client(&server);

                let mut req_buf = vec![0u8; 256];
                let mut read = 0u32;
                // SAFETY: Valid test server pipe handle and mutable buffer.
                unsafe { ReadFile(server.as_raw(), Some(&mut req_buf), Some(&mut read), None) }
                    .expect("server ReadFile");
                req_buf.truncate(read as usize);

                let mut written = 0u32;
                // SAFETY: Valid test server pipe handle and response slice.
                unsafe {
                    WriteFile(
                        server.as_raw(),
                        Some(&resp_for_server),
                        Some(&mut written),
                        None,
                    )
                }
                .expect("server WriteFile");
                assert_eq!(written as usize, resp_for_server.len());

                // SAFETY: Wait for the client to drain all chunks before disconnecting.
                unsafe {
                    let _ = FlushFileBuffers(server.as_raw());
                    let _ = DisconnectNamedPipe(server.as_raw());
                }
                req_buf
            });

            ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();

            let transport = Win32NamedPipeTransport::with_service_probe(|_| true);
            let mut session = transport
                .connect_session(&pipe_name, Duration::from_secs(2))
                .expect("connect to test pipe");

            let req = AcerLightingPipeProtocol::encode_request(6, &[&0i32.to_le_bytes()]).unwrap();
            session.write_all(&req).expect("write request");

            // Read in small 512-byte chunks to guarantee multiple ERROR_MORE_DATA frames.
            let mut received = Vec::new();
            let mut chunk = [0u8; 512];
            let mut chunk_count = 0usize;
            loop {
                let (n, complete) = session.read_chunk(&mut chunk).expect("read chunk");
                assert!(n > 0);
                chunk_count += 1;
                received.extend_from_slice(&chunk[..n]);
                if complete {
                    break;
                }
            }
            assert!(
                chunk_count > 10,
                "expected multi-chunk ERROR_MORE_DATA reads"
            );
            assert_eq!(received, expected_response);

            let blocks = AcerLightingPipeProtocol::decode_response(&received).unwrap();
            assert_eq!(blocks.len(), 2);
            assert_eq!(
                i32::from_le_bytes(blocks[0].as_slice().try_into().unwrap()),
                led_count
            );
            assert_eq!(blocks[1], led_bytes);

            let server_received = server_thread.join().unwrap();
            assert_eq!(server_received, req);
        }

        #[test]
        fn win32_named_pipe_client_handles_peer_close_as_eof_and_rejects_oversized_writes() {
            let pipe_name = unique_test_pipe_name("eof");
            let server = create_message_pipe_server(&pipe_name);
            let (ready_tx, ready_rx) = mpsc::channel();
            let (close_tx, close_rx) = mpsc::channel();

            let server_thread = thread::spawn(move || {
                ready_tx.send(()).unwrap();
                accept_one_client(&server);
                // Wait until client finishes SetNamedPipeHandleState before closing.
                close_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                // SAFETY: Valid test server pipe handle.
                unsafe {
                    let _ = DisconnectNamedPipe(server.as_raw());
                }
                drop(server);
            });

            ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();

            let transport = Win32NamedPipeTransport::with_service_probe(|_| true);
            let mut session = transport
                .connect_session(&pipe_name, Duration::from_secs(2))
                .expect("connect");

            // Oversized message rejected strictly before I/O.
            let oversized = vec![0u8; AcerLightingPipeProtocol::MAXIMUM_MESSAGE_BYTES + 1];
            assert!(matches!(
                session.write_all(&oversized),
                Err(LightingDeviceError::Protocol(_))
            ));
            assert!(matches!(
                session.write_all(&[]),
                Err(LightingDeviceError::InvalidArgument(_))
            ));

            close_tx.send(()).unwrap();
            server_thread.join().unwrap();

            let mut buf = [0u8; 64];
            let res = session.read_chunk(&mut buf);
            assert_eq!(res, Ok((0, true)));
        }

        #[test]
        fn win32_named_pipe_stalled_server_times_out_and_cancels_without_blocking_drop() {
            let pipe_name = unique_test_pipe_name("timeout");
            let server = create_message_pipe_server(&pipe_name);
            let (ready_tx, ready_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();

            let server_thread = thread::spawn(move || {
                ready_tx.send(()).unwrap();
                accept_one_client(&server);
                // Hold the pipe open without writing anything until test releases us.
                let _ = release_rx.recv_timeout(Duration::from_secs(5));
                // SAFETY: Valid test server pipe handle.
                unsafe {
                    let _ = DisconnectNamedPipe(server.as_raw());
                }
            });

            ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();

            let transport = Win32NamedPipeTransport::with_service_probe(|_| true);
            let mut session = transport
                .connect_session(&pipe_name, Duration::from_millis(80))
                .expect("connect");

            let started = Instant::now();
            let mut buf = [0u8; 64];
            let err = session.read_chunk(&mut buf).unwrap_err();
            let elapsed = started.elapsed();

            assert!(
                matches!(err, LightingDeviceError::Busy(_)),
                "expected Busy timeout, got {err:?}"
            );
            assert!(
                elapsed < Duration::from_secs(1),
                "read timeout stalled too long: {elapsed:?}"
            );

            // Timed-out session is tainted and rejects subsequent reads immediately.
            assert!(matches!(
                session.read_chunk(&mut buf),
                Err(LightingDeviceError::Busy(_))
            ));

            // Dropping the session while the server still holds the pipe open must
            // return promptly without blocking and safely defer reclamation.
            let drop_start = Instant::now();
            drop(session);
            assert!(drop_start.elapsed() < Duration::from_millis(500));

            let _ = release_tx.send(());
            server_thread.join().unwrap();
        }

        #[test]
        fn win32_named_pipe_busy_server_times_out_during_connect_without_infinite_block() {
            let pipe_name = unique_test_pipe_name("busy");
            // Single-instance pipe already occupied by client 1 -> client 2 sees ERROR_PIPE_BUSY.
            let server = create_message_pipe_server(&pipe_name);
            let (ready_tx, ready_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();

            let server_thread = thread::spawn(move || {
                ready_tx.send(()).unwrap();
                accept_one_client(&server);
                let _ = release_rx.recv_timeout(Duration::from_secs(5));
                // SAFETY: Valid test server pipe handle.
                unsafe {
                    let _ = DisconnectNamedPipe(server.as_raw());
                }
            });

            ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();

            let transport = Win32NamedPipeTransport::with_service_probe(|_| true);
            let _holder = transport
                .connect_session(&pipe_name, Duration::from_secs(2))
                .expect("first client connects");

            let started = Instant::now();
            let err = transport
                .connect_session(&pipe_name, Duration::from_millis(80))
                .unwrap_err();
            let elapsed = started.elapsed();

            assert!(
                matches!(err, LightingDeviceError::Busy(_)),
                "expected Busy on single-instance pipe, got {err:?}"
            );
            assert!(
                elapsed < Duration::from_secs(1),
                "busy connect wait stalled too long: {elapsed:?}"
            );

            drop(_holder);
            let _ = release_tx.send(());
            server_thread.join().unwrap();
        }

        #[test]
        fn acer_lighting_pipe_client_integrates_with_win32_transport_on_test_pipe() {
            // Exercises AcerLightingPipeClient -> Win32NamedPipeTransport end-to-end
            // using a dedicated wrapper that redirects PIPE_NAME to an isolated
            // unit-test pipe (never touching the live AcerLightingService pipe).
            #[derive(Debug)]
            struct RedirectedPipeTransport {
                inner: Win32NamedPipeTransport,
                target_pipe: String,
            }

            impl PipeTransport for RedirectedPipeTransport {
                fn connect(
                    &self,
                    pipe_name: &str,
                    timeout: Duration,
                ) -> Result<Box<dyn PipeSession>, LightingDeviceError> {
                    assert_eq!(pipe_name, AcerLightingPipeProtocol::PIPE_NAME);
                    self.inner.connect(&self.target_pipe, timeout)
                }

                fn is_service_running(&self, service_name: &str) -> bool {
                    self.inner.is_service_running(service_name)
                }
            }

            let pipe_name = unique_test_pipe_name("client");
            let server = create_message_pipe_server(&pipe_name);
            let (ready_tx, ready_rx) = mpsc::channel();

            let server_thread = thread::spawn(move || {
                ready_tx.send(()).unwrap();
                accept_one_client(&server);
                let mut req = [0u8; 64];
                let mut read = 0u32;
                // SAFETY: Valid test pipe handle and mutable buffer.
                unsafe { ReadFile(server.as_raw(), Some(&mut req), Some(&mut read), None) }
                    .expect("server read");
                assert_eq!(&req[..read as usize], &[0, 0, 0]); // GetDeviceCount (cmd=0, argc=0)

                let reply = encode_pipe_response(&[&2i32.to_le_bytes()]);
                let mut written = 0u32;
                // SAFETY: Valid test pipe handle and response bytes.
                unsafe { WriteFile(server.as_raw(), Some(&reply), Some(&mut written), None) }
                    .expect("server write");
                // SAFETY: Flush response before disconnecting single-request server.
                unsafe {
                    let _ = FlushFileBuffers(server.as_raw());
                    let _ = DisconnectNamedPipe(server.as_raw());
                }
            });

            ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();

            let transport = Arc::new(RedirectedPipeTransport {
                inner: Win32NamedPipeTransport::with_service_probe(|name| {
                    name == crate::devices::ACER_LIGHTING_SERVICE_NAME
                }),
                target_pipe: pipe_name,
            });
            let client =
                AcerLightingPipeClient::new(transport, Some(Duration::from_secs(2))).unwrap();
            assert!(client.is_service_running());
            assert_eq!(client.get_device_count().unwrap(), 2);

            server_thread.join().unwrap();
        }

        #[test]
        fn acer_lighting_pipe_client_handles_async_multi_chunk_leds_and_framing_errors() {
            #[derive(Debug)]
            struct RedirectedPipeTransport {
                inner: Win32NamedPipeTransport,
                target_pipe: String,
            }

            impl PipeTransport for RedirectedPipeTransport {
                fn connect(
                    &self,
                    _pipe_name: &str,
                    timeout: Duration,
                ) -> Result<Box<dyn PipeSession>, LightingDeviceError> {
                    self.inner.connect(&self.target_pipe, timeout)
                }

                fn is_service_running(&self, service_name: &str) -> bool {
                    self.inner.is_service_running(service_name)
                }
            }

            // Serve 3 sequential requests on one test pipe:
            //   1. Delayed >4096-byte GetDeviceLeds reply (exercises async ERROR_IO_PENDING + ERROR_MORE_DATA).
            //   2. Truncated argument payload -> LightingDeviceError::Protocol.
            //   3. Trailing-bytes payload -> LightingDeviceError::Protocol.
            let pipe_name = unique_test_pipe_name("framing_parity");
            let server = create_message_pipe_server(&pipe_name);
            let led_count = 1_200usize;
            let expected_leds: Vec<u32> = (0..led_count as u32).map(|i| 0x0022_0000 | i).collect();
            let mut led_bytes = Vec::with_capacity(led_count * 4);
            for &c in &expected_leds {
                led_bytes.extend_from_slice(&c.to_le_bytes());
            }
            let replies = vec![
                encode_pipe_response(&[&(led_count as i32).to_le_bytes(), &led_bytes]),
                vec![1, 4, 0, 0, 0, 0xAA, 0xBB], // truncated: declares 4 bytes, sends 2
                vec![1, 4, 0, 0, 0, 2, 0, 0, 0, 0xFF], // trailing byte after valid 4-byte block
            ];

            let (ready_tx, ready_rx) = mpsc::channel();
            let server_thread = thread::spawn(move || {
                ready_tx.send(()).unwrap();
                for (round, reply) in replies.into_iter().enumerate() {
                    accept_one_client(&server);
                    let mut req = [0u8; 64];
                    let mut read = 0u32;
                    // SAFETY: Valid test pipe handle and mutable buffer.
                    unsafe { ReadFile(server.as_raw(), Some(&mut req), Some(&mut read), None) }
                        .expect("server read");
                    if round == 0 {
                        // Delay reply so client ReadFile enters ERROR_IO_PENDING first.
                        thread::sleep(Duration::from_millis(25));
                    }
                    let mut written = 0u32;
                    // SAFETY: Valid test pipe handle and reply slice.
                    unsafe { WriteFile(server.as_raw(), Some(&reply), Some(&mut written), None) }
                        .expect("server write");
                    // SAFETY: Wait for client to drain full message before disconnecting.
                    unsafe {
                        let _ = FlushFileBuffers(server.as_raw());
                        let _ = DisconnectNamedPipe(server.as_raw());
                    }
                }
            });

            ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();

            let transport = Arc::new(RedirectedPipeTransport {
                inner: Win32NamedPipeTransport::with_service_probe(|_| true),
                target_pipe: pipe_name,
            });
            let client =
                AcerLightingPipeClient::new(transport, Some(Duration::from_secs(2))).unwrap();

            // 1. Multi-chunk async LED response matches byte-for-byte.
            let leds = client.get_device_leds(0).expect("async multi-chunk LEDs");
            assert_eq!(leds, expected_leds);

            // 2. Truncated response maps to Protocol error.
            assert!(matches!(
                client.get_device_count(),
                Err(LightingDeviceError::Protocol(_))
            ));

            // 3. Trailing data maps to Protocol error.
            assert!(matches!(
                client.get_device_count(),
                Err(LightingDeviceError::Protocol(_))
            ));

            server_thread.join().unwrap();
        }

        #[test]
        fn win32_named_pipe_wait_retries_when_busy_instance_becomes_free() {
            let pipe_name = unique_test_pipe_name("busy_retry");
            let server = create_message_pipe_server(&pipe_name);
            let (ready_tx, ready_rx) = mpsc::channel();
            let (client1_connected_tx, client1_connected_rx) = mpsc::channel();

            let server_thread = thread::spawn(move || {
                ready_tx.send(()).unwrap();
                // Serve client 1 briefly, then recycle the single pipe instance for client 2.
                accept_one_client(&server);
                let _ = client1_connected_rx.recv_timeout(Duration::from_secs(2));
                thread::sleep(Duration::from_millis(40));
                // SAFETY: Valid test pipe handle.
                unsafe {
                    let _ = DisconnectNamedPipe(server.as_raw());
                }

                accept_one_client(&server);
                let mut req = [0u8; 32];
                let mut read = 0u32;
                // SAFETY: Valid test pipe handle and mutable buffer.
                unsafe { ReadFile(server.as_raw(), Some(&mut req), Some(&mut read), None) }
                    .expect("server read client 2");
                let reply = encode_pipe_response(&[&7i32.to_le_bytes()]);
                let mut written = 0u32;
                // SAFETY: Valid test pipe handle and response bytes.
                unsafe { WriteFile(server.as_raw(), Some(&reply), Some(&mut written), None) }
                    .expect("server write client 2");
                // SAFETY: Flush response before disconnecting client 2.
                unsafe {
                    let _ = FlushFileBuffers(server.as_raw());
                    let _ = DisconnectNamedPipe(server.as_raw());
                }
            });

            ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();

            let transport = Win32NamedPipeTransport::with_service_probe(|_| true);
            let holder = transport
                .connect_session(&pipe_name, Duration::from_secs(2))
                .expect("client 1 connects");
            client1_connected_tx.send(()).unwrap();

            // Client 2 connects while pipe is busy, waits via WaitNamedPipeW, and succeeds once recycled.
            let mut client2 = transport
                .connect_session(&pipe_name, Duration::from_secs(2))
                .expect("client 2 connects after WaitNamedPipeW");
            drop(holder);

            let req = AcerLightingPipeProtocol::encode_request(0, &[]).unwrap();
            client2.write_all(&req).expect("client 2 write");
            let mut buf = [0u8; 64];
            let (n, complete) = client2.read_chunk(&mut buf).expect("client 2 read");
            assert!(complete);
            let decoded = AcerLightingPipeProtocol::decode_response(&buf[..n]).unwrap();
            assert_eq!(
                i32::from_le_bytes(decoded[0].as_slice().try_into().unwrap()),
                7
            );

            server_thread.join().unwrap();
        }
    }
}
