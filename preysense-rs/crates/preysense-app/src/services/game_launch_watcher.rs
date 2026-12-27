//! Native Win32 foreground `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` watcher
//! driving `crate::game_session_guard::GameWatcherState` with `catch_unwind`
//! safety, zero background polling, and automatic unhooking during active sessions.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Mutex, OnceLock};

use preysense_platform::windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use preysense_platform::windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use preysense_platform::windows::Win32::UI::Accessibility::{
    HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    EVENT_SYSTEM_FOREGROUND, GetWindowThreadProcessId, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS,
};
use preysense_platform::windows_core::PWSTR;

const FOREGROUND_QUEUE_CAPACITY: usize = 64;

/// Foreground window activation event delivered from the WinEvent hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundActivation {
    pub process_id: u32,
    pub executable_path: PathBuf,
}

static HOOK_SENDER: OnceLock<Mutex<Option<SyncSender<ForegroundActivation>>>> = OnceLock::new();

fn hook_sender_slot() -> &'static Mutex<Option<SyncSender<ForegroundActivation>>> {
    HOOK_SENDER.get_or_init(|| Mutex::new(None))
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
        if let Some(tx) = slot.as_ref() {
            match tx.try_send(ForegroundActivation {
                process_id: pid,
                executable_path,
            }) {
                Ok(()) | Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
            }
        }
    }));
}

/// RAII handle owning the out-of-context foreground `SetWinEventHook` registration.
pub struct ForegroundWinEventHook {
    hook: HWINEVENTHOOK,
    rx: Receiver<ForegroundActivation>,
}

impl std::fmt::Debug for ForegroundWinEventHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForegroundWinEventHook")
            .field("active", &!self.hook.is_invalid())
            .finish()
    }
}

impl ForegroundWinEventHook {
    /// Installs an out-of-context foreground window hook on the calling message-loop thread.
    pub fn install() -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel(FOREGROUND_QUEUE_CAPACITY);
        {
            let mut slot = hook_sender_slot().lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_some() {
                return Err("ForegroundWinEventHook is already installed.".to_owned());
            }
            *slot = Some(tx);
        }

        // SAFETY: `WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS` runs the callback
        // on the installing thread's message loop without injecting DLLs.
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
            let mut slot = hook_sender_slot().lock().unwrap_or_else(|e| e.into_inner());
            *slot = None;
            return Err("SetWinEventHook(EVENT_SYSTEM_FOREGROUND) failed.".to_owned());
        }
        Ok(Self { hook, rx })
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
        {
            let mut slot = hook_sender_slot().lock().unwrap_or_else(|e| e.into_inner());
            *slot = None;
        }
        if !self.hook.is_invalid() {
            // SAFETY: `self.hook` was created by `SetWinEventHook` and is unhooked once.
            let _ = unsafe { UnhookWinEvent(self.hook) };
            self.hook = HWINEVENTHOOK::default();
        }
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
}
