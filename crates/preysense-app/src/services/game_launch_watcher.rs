//! Native Win32 foreground `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` watcher
//! driving `crate::game_session_guard::GameWatcherState` with `catch_unwind`
//! safety, zero background polling, and automatic unhooking during active sessions.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

use preysense_core::games::GameProfileMatcher;
use preysense_platform::windows::Win32::Foundation::{
    FILETIME, HANDLE, HWND, LPARAM, STILL_ACTIVE, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use preysense_platform::windows::Win32::System::ProcessStatus::K32EnumProcesses;
use preysense_platform::windows::Win32::System::Threading::{
    CreateEventW, GetCurrentThreadId, GetExitCodeProcess, GetProcessTimes, INFINITE, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};
use preysense_platform::windows::Win32::UI::Accessibility::{
    HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EVENT_SYSTEM_FOREGROUND, EnumChildWindows, GetClassNameW,
    GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, MSG, PM_NOREMOVE, PeekMessageW,
    PostThreadMessageW, TranslateMessage, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_QUIT,
};
use preysense_platform::windows_core::BOOL;

const FOREGROUND_QUEUE_CAPACITY: usize = 64;

/// Foreground window activation event delivered from the WinEvent hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundActivation {
    pub process_id: u32,
    pub start_time_unix_ms: i64,
    pub executable_path: PathBuf,
}

type HookSenderEntry = (u64, SyncSender<ForegroundActivation>);

static HOOK_SENDER: OnceLock<Mutex<Option<HookSenderEntry>>> = OnceLock::new();
static NEXT_HOOK_TOKEN: AtomicU64 = AtomicU64::new(1);
static HOOK_WAKE_HWND: AtomicIsize = AtomicIsize::new(0);

fn queue_activation(tx: &SyncSender<ForegroundActivation>, activation: ForegroundActivation) {
    if tx.try_send(activation).is_ok() {
        crate::tray_host::post_tray_wake(HOOK_WAKE_HWND.load(Ordering::Acquire));
    }
}

/// Blocks on one process handle and wakes the UI loop when that process exits.
struct ProcessExitWatcher {
    pid: u32,
    started: i64,
    stop: Arc<OwnedHandle>,
    exited: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl ProcessExitWatcher {
    fn start(pid: u32, started: i64, wake_hwnd: Arc<AtomicIsize>) -> Option<Self> {
        let process = open_process(pid, true)?;
        if creation_time_ms(HANDLE(process.as_raw_handle()))? != started {
            return None;
        }
        // SAFETY: Unnamed, initially nonsignaled manual-reset event with default security.
        let stop = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        // SAFETY: `CreateEventW` transferred sole ownership on success.
        let stop = Arc::new(unsafe { OwnedHandle::from_raw_handle(stop.0) });
        let exited = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let exited_bg = Arc::clone(&exited);
        let join = thread::Builder::new()
            .name("PreySenseGameExit".to_owned())
            .spawn(move || {
                let handles = [
                    HANDLE(process.as_raw_handle()),
                    HANDLE(stop_bg.as_raw_handle()),
                ];
                // SAFETY: Both handles stay alive for the duration of the wait.
                let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                if wait == WAIT_OBJECT_0 {
                    exited_bg.store(true, Ordering::Release);
                    crate::tray_host::post_tray_wake(wake_hwnd.load(Ordering::Acquire));
                }
            })
            .ok()?;
        Some(Self {
            pid,
            started,
            stop,
            exited,
            join: Some(join),
        })
    }
}

impl Drop for ProcessExitWatcher {
    fn drop(&mut self) {
        // SAFETY: The stop event remains owned until the watcher thread is joined.
        let _ = unsafe { SetEvent(HANDLE(self.stop.as_raw_handle())) };
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn hook_sender_slot() -> &'static Mutex<Option<HookSenderEntry>> {
    HOOK_SENDER.get_or_init(|| Mutex::new(None))
}

fn clear_sender_slot_if_token(slot: &mut Option<HookSenderEntry>, token: u64) {
    if slot.as_ref().is_some_and(|(id, _)| *id == token) {
        *slot = None;
    }
}

fn clear_sender_if_token(token: u64) {
    let mut slot = hook_sender_slot().lock().unwrap_or_else(|e| e.into_inner());
    clear_sender_slot_if_token(&mut slot, token);
}

const fn should_skip_process_id(pid: u32, self_pid: u32) -> bool {
    pid == 0 || pid == 4 || pid == self_pid
}

fn has_active_sender() -> bool {
    hook_sender_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some()
}

fn open_process(pid: u32, waitable: bool) -> Option<OwnedHandle> {
    if matches!(pid, 0 | 4) {
        return None;
    }
    let mut rights = PROCESS_QUERY_LIMITED_INFORMATION;
    if waitable {
        rights |= PROCESS_SYNCHRONIZE;
    }
    // SAFETY: Read-only access. Transfer ownership of the successful handle once.
    let handle = unsafe { OpenProcess(rights, false, pid) }.ok()?;
    // SAFETY: `OpenProcess` succeeded and returned a newly owned handle.
    Some(unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

fn creation_time_ms(handle: HANDLE) -> Option<i64> {
    let [mut created, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: All outputs are valid and distinct for the duration of the call.
    unsafe { GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) }.ok()?;
    let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    Some((ticks / 10_000) as i64 - 11_644_473_600_000)
}

pub fn query_process_image_path(process_id: u32) -> Option<PathBuf> {
    let process = open_process(process_id, false)?;
    image_path(HANDLE(process.as_raw_handle()))
}

fn image_path(handle: HANDLE) -> Option<PathBuf> {
    preysense_platform::win32::query_process_image_path_for_handle(handle)
}

pub fn query_process_activation(process_id: u32) -> Option<ForegroundActivation> {
    if should_skip_process_id(process_id, std::process::id()) {
        return None;
    }
    let (process, waitable) = match open_process(process_id, true) {
        Some(process) => (process, true),
        None => (open_process(process_id, false)?, false),
    };
    let handle = HANDLE(process.as_raw_handle());
    let executable_path = image_path(handle)?;
    let start_time_unix_ms = creation_time_ms(handle)?;
    process_alive(handle, waitable).then_some(ForegroundActivation {
        process_id,
        start_time_unix_ms,
        executable_path,
    })
}

fn process_alive(handle: HANDLE, waitable: bool) -> bool {
    if waitable {
        // SAFETY: The caller holds a synchronized process handle throughout the check.
        return unsafe { WaitForSingleObject(handle, 0) } == WAIT_TIMEOUT;
    }
    // Some games grant limited query rights but deny SYNCHRONIZE.
    let mut code = 0;
    // SAFETY: The caller holds the query handle and the output is writable.
    unsafe { GetExitCodeProcess(handle, &mut code) }.is_ok() && code == STILL_ACTIVE.0 as u32
}

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: Windows validates the HWND. Invalidated windows leave a skipped PID.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

unsafe extern "system" fn core_window(hwnd: HWND, data: LPARAM) -> BOOL {
    let mut name = [0u16; 64];
    // SAFETY: GetClassNameW bounds the result by the supplied buffer.
    let len = unsafe { GetClassNameW(hwnd, &mut name) };
    if name.get(..len as usize).is_some_and(|s| {
        s.iter()
            .copied()
            .eq("Windows.UI.Core.CoreWindow".encode_utf16())
    }) {
        // SAFETY: EnumChildWindows invokes this synchronously with the live PID pair below.
        let pids = unsafe { &mut *(data.0 as *mut [u32; 2]) };
        let pid = window_pid(hwnd);
        if pid != pids[0] && !should_skip_process_id(pid, std::process::id()) {
            pids[1] = pid;
            return BOOL(0);
        }
    }
    BOOL(1)
}

fn window_activation(hwnd: HWND) -> Option<ForegroundActivation> {
    let host = query_process_activation(window_pid(hwnd))?;
    if host
        .executable_path
        .file_name()?
        .eq_ignore_ascii_case("ApplicationFrameHost.exe")
    {
        let mut pids = [host.process_id, 0];
        // SAFETY: No pointer escapes this synchronous child enumeration.
        let _ = unsafe {
            EnumChildWindows(
                Some(hwnd),
                Some(core_window),
                LPARAM(&mut pids as *mut _ as isize),
            )
        };
        return query_process_activation(pids[1]);
    }
    Some(host)
}

pub fn foreground_activation() -> Option<ForegroundActivation> {
    // SAFETY: A null foreground window simply has no matching process.
    window_activation(unsafe { GetForegroundWindow() })
}

/// Only called off the UI thread when the watched process has exited.
pub fn find_replacement(
    exited: u32,
    matcher: &GameProfileMatcher,
    id: &str,
) -> Option<ForegroundActivation> {
    let eligible = |event: &ForegroundActivation| {
        event.process_id != exited
            && matcher
                .match_executable(event.executable_path.to_str())
                .is_some_and(|p| p.id == id)
    };
    if let Some(event) = foreground_activation().filter(eligible) {
        return Some(event);
    }
    let mut pids = vec![0u32; 1024];
    loop {
        let mut bytes = 0;
        let capacity = std::mem::size_of_val(pids.as_slice()) as u32;
        // SAFETY: The PID array holds exactly capacity bytes and remains live throughout.
        if !unsafe { K32EnumProcesses(pids.as_mut_ptr(), capacity, &mut bytes) }.as_bool() {
            return None;
        }
        if bytes < capacity || pids.len() >= 65536 {
            pids.truncate(bytes as usize / size_of::<u32>());
            break;
        }
        pids.resize(pids.len() * 2, 0);
    }
    pids.into_iter()
        .filter(|&pid| pid != exited)
        .filter_map(query_process_activation)
        .find(eligible)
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
        if !has_active_sender() {
            return;
        }
        let Some(event) = window_activation(hwnd) else {
            return;
        };
        let slot = hook_sender_slot().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, tx)) = slot.as_ref() {
            queue_activation(tx, event);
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
    wake_hwnd: Arc<AtomicIsize>,
    exit_watcher: Option<ProcessExitWatcher>,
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
            HOOK_WAKE_HWND.store(0, Ordering::Release);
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
                wake_hwnd: Arc::new(AtomicIsize::new(0)),
                exit_watcher: None,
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

    /// Registers the tray window woken whenever a game event is ready.
    pub fn set_wake_handle(&self, hwnd_raw: isize) {
        self.wake_hwnd.store(hwnd_raw, Ordering::Release);
        HOOK_WAKE_HWND.store(hwnd_raw, Ordering::Release);
    }

    /// Only a successfully registered wait can suppress another attempt.
    pub fn watch_process_exit(&mut self, identity: Option<(u32, i64)>) -> bool {
        if self.exit_watcher.as_ref().map(|w| (w.pid, w.started)) == identity {
            return true;
        }
        self.exit_watcher = None;
        let Some((pid, started)) = identity else {
            return true;
        };
        self.exit_watcher = ProcessExitWatcher::start(pid, started, Arc::clone(&self.wake_hwnd));
        self.exit_watcher.is_some()
    }

    pub fn take_exited_process(&mut self) -> Option<(u32, i64)> {
        let watcher = self.exit_watcher.as_ref()?;
        if !watcher.exited.load(Ordering::Acquire) {
            return None;
        }
        let identity = (watcher.pid, watcher.started);
        self.exit_watcher = None;
        Some(identity)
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
        self.exit_watcher = None;
        HOOK_WAKE_HWND.store(0, Ordering::Release);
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
pub(crate) struct WakeProbe(HWND);

#[cfg(test)]
impl WakeProbe {
    pub(crate) fn new() -> Self {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
        };
        let class = preysense_platform::windows_core::HSTRING::from("STATIC");
        // SAFETY: Creates a message-only window of a built-in system class.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                &class,
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .expect("create wake probe");
        Self(hwnd)
    }

    pub(crate) fn raw(&self) -> isize {
        self.0.0 as isize
    }

    pub(crate) fn take_wake(&self) -> bool {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::PM_REMOVE;
        let mut msg = MSG::default();
        let id = crate::tray_host::WM_TRAY_WAKE;
        // SAFETY: Drains only the wake message queued for this thread's probe window.
        unsafe { PeekMessageW(&mut msg, Some(self.0), id, id, PM_REMOVE).as_bool() }
    }
}

#[cfg(test)]
impl Drop for WakeProbe {
    fn drop(&mut self) {
        // SAFETY: The probe window is owned by this thread.
        let _ = unsafe {
            preysense_platform::windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_system_and_self_pids_and_resolves_current_process_path() {
        let self_pid = std::process::id();
        assert!(should_skip_process_id(0, self_pid));
        assert!(should_skip_process_id(4, self_pid));
        assert!(should_skip_process_id(self_pid, self_pid));
        assert!(!should_skip_process_id(
            self_pid.wrapping_add(1).max(5),
            self_pid
        ));
        assert!(query_process_image_path(0).is_none());
        assert!(query_process_image_path(4).is_none());
        let self_path = query_process_image_path(self_pid).expect("resolve current test exe");
        assert!(self_path.exists());
    }

    #[test]
    fn token_guard_only_clears_matching_sender_slot() {
        let (tx, _rx) = mpsc::sync_channel(1);
        let mut slot = Some((999_001, tx));
        clear_sender_slot_if_token(&mut slot, 999_002);
        assert!(slot.is_some());
        clear_sender_slot_if_token(&mut slot, 999_001);
        assert!(slot.is_none());
    }

    #[test]
    fn process_exit_watcher_reports_exit_and_cancels_cleanly() {
        let query = open_process(std::process::id(), false).unwrap();
        assert!(process_alive(HANDLE(query.as_raw_handle()), false));
        let wake = Arc::new(AtomicIsize::new(0));
        let current_process = open_process(std::process::id(), true).unwrap();
        let started = creation_time_ms(HANDLE(current_process.as_raw_handle())).unwrap();
        assert!(
            ProcessExitWatcher::start(std::process::id(), started + 1, Arc::clone(&wake)).is_none()
        );
        let current = ProcessExitWatcher::start(std::process::id(), started, Arc::clone(&wake))
            .expect("watch current process");
        assert!(!current.exited.load(Ordering::Acquire));
        drop(current);

        let mut child = std::process::Command::new("cmd.exe")
            .args(["/c", "exit 0"])
            .spawn()
            .expect("spawn child");
        let watcher = ProcessExitWatcher::start(
            child.id(),
            creation_time_ms(HANDLE(child.as_raw_handle())).unwrap(),
            wake,
        )
        .expect("watch child");
        child.wait().expect("child exits");
        assert!(!process_alive(HANDLE(child.as_raw_handle()), false));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !watcher.exited.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(watcher.exited.load(Ordering::Acquire));
    }

    #[test]
    fn hook_install_is_send_and_tears_down_cleanly_from_another_thread() {
        let mut hook = ForegroundWinEventHook::install().expect("install foreground hook");
        let process = open_process(std::process::id(), true).unwrap();
        let started = creation_time_ms(HANDLE(process.as_raw_handle())).unwrap();
        assert!(!hook.watch_process_exit(Some((std::process::id(), started + 1))));
        assert!(hook.exit_watcher.is_none());
        assert!(hook.watch_process_exit(Some((std::process::id(), started))));
        assert!(hook.exit_watcher.is_some());
        assert!(hook.watch_process_exit(None));
        assert!(hook.is_active());
        assert!(ForegroundWinEventHook::install().is_err());
        let _ = hook.drain();
        let probe = WakeProbe::new();
        hook.set_wake_handle(probe.raw());
        let (tx, rx) = mpsc::sync_channel(1);
        queue_activation(
            &tx,
            ForegroundActivation {
                process_id: 42,
                start_time_unix_ms: 100,
                executable_path: PathBuf::from("game.exe"),
            },
        );
        assert_eq!(rx.try_recv().expect("queued").process_id, 42);
        assert!(probe.take_wake());
        hook.set_wake_handle(0);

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
