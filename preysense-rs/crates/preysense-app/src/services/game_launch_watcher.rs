//! Native Win32 foreground `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` watcher
//! driving `crate::game_session_guard::GameWatcherState` with `catch_unwind`
//! safety, zero background polling, and automatic unhooking during active sessions.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

use preysense_platform::windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use preysense_platform::windows::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use preysense_platform::windows::Win32::UI::Accessibility::{
    HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EVENT_SYSTEM_FOREGROUND, GetMessageW, GetWindowThreadProcessId, MSG,
    PM_NOREMOVE, PeekMessageW, PostThreadMessageW, TranslateMessage, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_QUIT,
};
use preysense_platform::windows_core::PWSTR;

const FOREGROUND_QUEUE_CAPACITY: usize = 64;

/// Foreground window activation event delivered from the WinEvent hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundActivation {
    pub process_id: u32,
    pub executable_path: PathBuf,
}

type HookSenderEntry = (u64, SyncSender<ForegroundActivation>);

static HOOK_SENDER: OnceLock<Mutex<Option<HookSenderEntry>>> = OnceLock::new();
static NEXT_HOOK_TOKEN: AtomicU64 = AtomicU64::new(1);

fn hook_sender_slot() -> &'static Mutex<Option<HookSenderEntry>> {
    HOOK_SENDER.get_or_init(|| Mutex::new(None))
}

fn clear_sender_if_token(token: u64) {
    let mut slot = hook_sender_slot().lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|(id, _)| *id == token) {
        *slot = None;
    }
}

/// Resolves a process's Win32 full executable image path without elevated VM access.
pub fn query_process_image_path(process_id: u32) -> Option<PathBuf> {
    if process_id == 0 || process_id == 4 {
        return None;
    }
    // SAFETY: `PROCESS_QUERY_LIMITED_INFORMATION` is read-only and does not modify the target.
    let handle: HANDLE =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }.ok()?;
    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            // SAFETY: `self.0` was opened successfully by `OpenProcess` and is closed once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
    let _guard = HandleGuard(handle);

    let mut buffer = vec![0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: `buffer` is valid writable UTF-16 storage for `len` code units.
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    if len == 0 {
        return None;
    }
    let text = String::from_utf16_lossy(&buffer[..len as usize]);
    Some(PathBuf::from(text))
}

unsafe extern "system" fn foreground_win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _event_time: u32,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if event != EVENT_SYSTEM_FOREGROUND || hwnd.is_invalid() {
            return;
        }
        let mut pid: u32 = 0;
        // SAFETY: `hwnd` is a window handle provided by WinEvent; `pid` is a valid out pointer.
        let _thread_id = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 || pid == 4 {
            return;
        }
        let Some(executable_path) = query_process_image_path(pid) else {
            return;
        };
        let slot = hook_sender_slot().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, tx)) = slot.as_ref() {
            match tx.try_send(ForegroundActivation {
                process_id: pid,
                executable_path,
            }) {
                Ok(()) | Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
            }
        }
    }));
}

/// RAII handle owning the dedicated message-loop thread that installs and unhooks
/// the out-of-context foreground `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` on the
/// exact same OS thread (satisfying Win32 `UnhookWinEvent` thread affinity safely
/// with no raw pointers stored on `ForegroundWinEventHook`).
pub struct ForegroundWinEventHook {
    token: u64,
    thread_id: Arc<AtomicU32>,
    active: Arc<AtomicBool>,
    rx: Receiver<ForegroundActivation>,
    join: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for ForegroundWinEventHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForegroundWinEventHook")
            .field("active", &self.is_active())
            .field("thread_id", &self.thread_id.load(Ordering::Acquire))
            .finish()
    }
}

impl ForegroundWinEventHook {
    /// Installs an out-of-context foreground window hook on a dedicated message-loop thread
    /// so `SetWinEventHook`, message dispatch, and `UnhookWinEvent` always share one thread.
    pub fn install() -> Result<Self, String> {
        let token = NEXT_HOOK_TOKEN.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::sync_channel(FOREGROUND_QUEUE_CAPACITY);
        {
            let mut slot = hook_sender_slot().lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_some() {
                return Err("ForegroundWinEventHook is already installed.".to_owned());
            }
            *slot = Some((token, tx));
        }

        let thread_id = Arc::new(AtomicU32::new(0));
        let active = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), String>>(1);

        let tid_bg = Arc::clone(&thread_id);
        let active_bg = Arc::clone(&active);

        let spawn_res = thread::Builder::new()
            .name("PreySenseForegroundHook".to_owned())
            .spawn(move || {
                // SAFETY: Retrieves OS thread ID for clean `PostThreadMessageW(WM_QUIT)`.
                let tid = unsafe { GetCurrentThreadId() };
                tid_bg.store(tid, Ordering::Release);

                // Ensure this thread's Win32 message queue exists before signaling readiness.
                let mut peek = MSG::default();
                // SAFETY: Standard queue initialization call on the owning thread.
                unsafe {
                    let _ = PeekMessageW(&mut peek, None, 0, 0, PM_NOREMOVE);
                }

                // SAFETY: `WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS` delivers callbacks
                // through this dedicated thread's message loop without injecting DLLs.
                let hook = unsafe {
                    SetWinEventHook(
                        EVENT_SYSTEM_FOREGROUND,
                        EVENT_SYSTEM_FOREGROUND,
                        None,
                        Some(foreground_win_event_proc),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    )
                };
                if hook.is_invalid() || hook.0.is_null() {
                    clear_sender_if_token(token);
                    let _ = ready_tx.try_send(Err(
                        "SetWinEventHook(EVENT_SYSTEM_FOREGROUND) failed.".to_owned(),
                    ));
                    return;
                }

                active_bg.store(true, Ordering::Release);
                let _ = ready_tx.try_send(Ok(()));

                let mut msg = MSG::default();
                loop {
                    // SAFETY: Blocking message pump on the dedicated hook-owning thread.
                    let status = unsafe { GetMessageW(&mut msg, None, 0, 0).0 };
                    if status <= 0 {
                        break;
                    }
                    // SAFETY: Dispatches hook thread messages.
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }

                active_bg.store(false, Ordering::Release);
                clear_sender_if_token(token);
                // SAFETY: `hook` was installed by `SetWinEventHook` on this exact OS thread
                // and is unhooked exactly once before the thread exits.
                let _ = unsafe { UnhookWinEvent(hook) };
            });

        let join = match spawn_res {
            Ok(j) => j,
            Err(err) => {
                clear_sender_if_token(token);
                return Err(format!("Failed to spawn foreground hook thread: {err}"));
            }
        };

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                token,
                thread_id,
                active,
                rx,
                join: Some(join),
            }),
            Ok(Err(err)) => {
                let _ = join.join();
                clear_sender_if_token(token);
                Err(err)
            }
            Err(_) => {
                let _ = join.join();
                clear_sender_if_token(token);
                Err("Foreground hook thread exited before initialization.".to_owned())
            }
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    /// Drains queued foreground activations without blocking the UI thread.
    pub fn drain(&self) -> Vec<ForegroundActivation> {
        let mut items = Vec::new();
        while let Ok(item) = self.rx.try_recv() {
            items.push(item);
        }
        items
    }
}

impl Drop for ForegroundWinEventHook {
    fn drop(&mut self) {
        clear_sender_if_token(self.token);
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            // SAFETY: Posts `WM_QUIT` to terminate the owning thread's `GetMessageW` loop
            // so it executes `UnhookWinEvent` on the installing thread.
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
        self.active.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_system_pids_and_resolves_current_process_path() {
        assert!(query_process_image_path(0).is_none());
        assert!(query_process_image_path(4).is_none());
        let self_path =
            query_process_image_path(std::process::id()).expect("resolve current test exe");
        assert!(self_path.exists());
    }

    #[test]
    fn hook_install_is_send_and_tears_down_cleanly_from_another_thread() {
        let hook = ForegroundWinEventHook::install().expect("install foreground hook");
        assert!(hook.is_active());
        assert!(ForegroundWinEventHook::install().is_err());
        let _ = hook.drain();

        // Moving and dropping across threads must still unhook on the installing thread.
        thread::spawn(move || {
            drop(hook);
        })
        .join()
        .expect("drop thread joins cleanly");

        // Slot and thread must be fully released so re-install succeeds.
        let hook2 = ForegroundWinEventHook::install().expect("re-install after cross-thread drop");
        assert!(hook2.is_active());
        drop(hook2);
    }
}
