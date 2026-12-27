//! Native Win32 tray host, single-instance guard, global hotkeys, optional
//! low-level keyboard hook thread, session/power watcher, HID arrival watcher,
//! and optional `d3d11.dll` module retain (zero D3D11/Direct2D devices created).
//!
//! Safety invariants:
//! - Tray-only residency allocates zero graphics devices, renderers, font atlases,
//!   hidden feature windows, or polling timers.
//! - Every Win32 callback (`tray_wndproc`, `keyboard_hook_proc`) is guarded with
//!   `std::panic::catch_unwind`.
//! - Bounded `mpsc::sync_channel` prevents hook/wndproc threads from ever blocking.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use preysense_i18n::{Locale, StringKey};
use preysense_platform::windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, FreeLibrary, GetLastError, HANDLE, HMODULE, HWND, LPARAM, LRESULT, POINT,
    WPARAM,
};
use preysense_platform::windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GetDIBits, HBITMAP,
};
use preysense_platform::windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use preysense_platform::windows::Win32::System::Power::{
    HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
    RegisterSuspendResumeNotification, UnregisterPowerSettingNotification,
    UnregisterSuspendResumeNotification,
};
use preysense_platform::windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentThreadId, INFINITE, OpenEventW,
    SYNCHRONIZATION_ACCESS_RIGHTS, SetEvent, WaitForSingleObject,
};
use preysense_platform::windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    RegisterHotKey, UnregisterHotKey,
};
use preysense_platform::windows::Win32::UI::Shell::{
    ExtractIconExW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_SETVERSION, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CREATESTRUCTW, CallNextHookEx, ChangeWindowMessageFilterEx, CreatePopupMenu,
    CreateWindowExW, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE, DBT_DEVTYP_DEVICEINTERFACE,
    DEV_BROADCAST_DEVICEINTERFACE_W, DEV_BROADCAST_HDR, DEVICE_NOTIFY_WINDOW_HANDLE,
    DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
    GetCursorPos, GetIconInfo, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, HDEVNOTIFY, HHOOK,
    HICON, HWND_MESSAGE, ICONINFO, IDI_APPLICATION, IMAGE_ICON, KBDLLHOOKSTRUCT, LR_DEFAULTCOLOR,
    LR_LOADFROMFILE, LoadIconW, LoadImageW, MENUITEMINFOW, MF_SEPARATOR, MF_STRING, MIIM_BITMAP,
    MSG, MSGFLT_ALLOW, PBT_APMPOWERSTATUSCHANGE, PBT_APMRESUMEAUTOMATIC,
    PBT_APMRESUMECRITICAL, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE,
    PeekMessageW, PostMessageW, PostThreadMessageW, RegisterClassExW, RegisterDeviceNotificationW,
    RegisterWindowMessageW, SetForegroundWindow, SetMenuItemInfoW, SetWindowLongPtrW,
    SetWindowsHookExW, SM_CXSMICON, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
    TranslateMessage, UnhookWindowsHookEx, UnregisterDeviceNotification, WH_KEYBOARD_LL,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_DEVICECHANGE,
    WM_KEYDOWN, WM_KEYUP, WM_NCCREATE, WM_NCDESTROY, WM_NULL, WM_POWERBROADCAST, WM_QUIT,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSEXW,
};
use preysense_platform::windows_core::{GUID, HSTRING, PCWSTR};

use crate::hotkey_capture::{
    KeyboardShortcut, MOD_ALT as CAP_ALT, MOD_CONTROL as CAP_CTRL, MOD_SHIFT as CAP_SHIFT,
    MOD_WIN as CAP_WIN,
};
use crate::hotkey_codes::{
    DashboardActivationDeduplicator, HotkeyAction, HotkeyCoordinator, HotkeyTransportSource,
    PredatorShortcutBindings, PredatorShortcutState, is_chassis_mode_scan_code,
    is_known_brightness_scan_code, try_get_brightness_delta,
};
use crate::tray_model::{
    CMD_OPEN_DASHBOARD, CMD_QUIT, NOTIFYICON_VERSION_4, TRAY_ICON_ID, TRAY_MENU_ITEMS,
    TrayCallbackAction, WM_TRAY_CALLBACK, classify_tray_event, preferred_menu_app_mode,
};

/// Canonical single-instance mutex matching `App.xaml.cs`.
pub const SINGLE_INSTANCE_MUTEX_NAME: &str = "PreySenseApp_Unique_System_Mutex_999";
/// Canonical wake event signaled by a second launch matching `App.xaml.cs`.
pub const SHOW_APP_EVENT_NAME: &str = "PreySense_Show_App_Event";
/// Bounded event channel capacity so callbacks never block.
pub const TRAY_EVENT_CHANNEL_CAPACITY: usize = 64;

const TRAY_HOST_CLASS_NAME: &str = "PreySense.TrayHostWindow";
const HOTKEY_ID_BASE: i32 = 0x5053;
const EVENT_MODIFY_STATE_MASK: u32 = 0x0002;
const KBD_FLAG_EXTENDED: u32 = 0x01;
const KBD_FLAG_INJECTED: u32 = 0x10;
const KEY_HOLD_TIMEOUT_MS: i64 = 5000;

/// `GUID_DEVINTERFACE_HID` (`4D1E55B2-F16F-11CF-88CB-001111000030`).
pub const GUID_DEVINTERFACE_HID: GUID = GUID::from_u128(0x4d1e55b2_f16f_11cf_88cb_001111000030);
/// `GUID_SESSION_DISPLAY_STATUS` (`2B84C20E-AD23-4DDF-93DB-05FFBD7EFCA5`).
pub const GUID_SESSION_DISPLAY_STATUS: GUID =
    GUID::from_u128(0x2b84c20e_ad23_4ddf_93db_05ffbd7efca5);

static REGISTER_TRAY_CLASS: Once = Once::new();
static HOOK_STATE_SLOT: OnceLock<Mutex<Option<Arc<HookSharedState>>>> = OnceLock::new();
static SHARED_DASHBOARD_DEDUP: OnceLock<DashboardActivationDeduplicator> = OnceLock::new();
static PROCESS_BOOT_INSTANT: OnceLock<Instant> = OnceLock::new();

/// Returns the process-wide cross-transport Predator dashboard-tap deduplicator
/// shared between the low-level keyboard hook and any HID watcher caller.
pub fn shared_dashboard_deduplicator() -> &'static DashboardActivationDeduplicator {
    SHARED_DASHBOARD_DEDUP.get_or_init(DashboardActivationDeduplicator::default)
}

fn monotonic_ms() -> i64 {
    PROCESS_BOOT_INSTANT
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis() as i64
}

/// Power lifecycle notifications delivered by `WM_POWERBROADCAST`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPowerEvent {
    Suspend,
    ResumeCritical,
    ResumeInteractive,
    ResumeAutomatic,
}

impl SessionPowerEvent {
    pub const fn from_wparam(wparam: usize) -> Option<Self> {
        match wparam as u32 {
            PBT_APMSUSPEND => Some(Self::Suspend),
            PBT_APMRESUMECRITICAL => Some(Self::ResumeCritical),
            PBT_APMRESUMESUSPEND => Some(Self::ResumeInteractive),
            PBT_APMRESUMEAUTOMATIC => Some(Self::ResumeAutomatic),
            _ => None,
        }
    }
}

/// Events emitted by the tray host, watchers, hotkeys, and optional keyboard hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayEvent {
    ShowDashboard,
    QuitRequested,
    WakeEventSignaled,
    TaskbarCreated,
    GlobalHotkey(HotkeyAction),
    PredatorChord(HotkeyAction),
    ModeKeyPressed,
    BrightnessDelta(i32),
    ShortcutCaptured(KeyboardShortcut),
    PowerEvent(SessionPowerEvent),
    PowerStatusChanged,
    DisplaySessionStatus(i32),
    HidDeviceChanged { arrived: bool },
}

/// Localized descriptor for one native tray context menu entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuEntry {
    pub command_id: u32,
    pub label: String,
}

/// Builds the exact two-item tray menu contract (`PreySense` and localized `Quit`).
pub fn build_tray_menu_entries(locale: Locale) -> [TrayMenuEntry; 2] {
    let open = TRAY_MENU_ITEMS[0];
    let quit = TRAY_MENU_ITEMS[1];
    [
        TrayMenuEntry {
            command_id: open.command_id,
            label: open.label.to_string(),
        },
        TrayMenuEntry {
            command_id: quit.command_id,
            label: preysense_i18n::get(locale, StringKey::Quit).to_string(),
        },
    ]
}

/// Applies dark/light mode to native Win32 popup menus via `uxtheme.dll`
/// ordinals `#135` (`SetPreferredAppMode`) and `#136` (`FlushMenuThemes`).
/// Resolves ordinals safely via `GetProcAddress` with `catch_unwind` and fallback.
pub fn apply_uxtheme_menu_mode(is_light: bool) -> bool {
    type SetPreferredAppModeFn = unsafe extern "system" fn(i32) -> i32;
    type FlushMenuThemesFn = unsafe extern "system" fn();

    let result = catch_unwind(AssertUnwindSafe(|| {
        let dll = HSTRING::from("uxtheme.dll");
        // SAFETY: Attempts to obtain existing `uxtheme.dll` module handle or load it passively.
        let mut hmod = unsafe { GetModuleHandleW(&dll) }.unwrap_or_default();
        let mut loaded = false;
        if hmod.is_invalid() {
            // SAFETY: Loads `uxtheme.dll` strictly from System32 to avoid DLL search-order hijacking.
            hmod = match unsafe { LoadLibraryExW(&dll, None, LOAD_LIBRARY_SEARCH_SYSTEM32) } {
                Ok(m) if !m.is_invalid() => {
                    loaded = true;
                    m
                }
                _ => return false,
            };
        }

        // SAFETY: Ordinal `#135` (`SetPreferredAppMode`) and `#136` (`FlushMenuThemes`) are
        // integer resource ordinals passed in the low 16 bits of `PCSTR`.
        let applied = unsafe {
            let p_set = GetProcAddress(
                hmod,
                preysense_platform::windows_core::PCSTR(135 as *const u8),
            );
            let p_flush = GetProcAddress(
                hmod,
                preysense_platform::windows_core::PCSTR(136 as *const u8),
            );
            if let (Some(set_fn), Some(flush_fn)) = (p_set, p_flush) {
                let set_mode: SetPreferredAppModeFn = core::mem::transmute(set_fn);
                let flush: FlushMenuThemesFn = core::mem::transmute(flush_fn);
                let _ = set_mode(preferred_menu_app_mode(is_light));
                flush();
                true
            } else {
                false
            }
        };

        if loaded {
            // SAFETY: Balances `LoadLibraryExW` only if this function incremented the ref count.
            unsafe {
                let _ = FreeLibrary(hmod);
            }
        }
        applied
    }));
    result.unwrap_or(false)
}

/// RAII handle wrapper closing Win32 kernel `HANDLE`s on drop.
#[derive(Debug)]
struct OwnedKernelHandle(HANDLE);

impl OwnedKernelHandle {
    fn is_valid(&self) -> bool {
        !self.0.is_invalid()
    }
}

impl Drop for OwnedKernelHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes a valid owned kernel handle exactly once.
            unsafe {
                let _ = preysense_platform::windows::Win32::Foundation::CloseHandle(self.0);
            }
            self.0 = HANDLE::default();
        }
    }
}

// SAFETY: Win32 mutex/event kernel handles are safe to transfer across threads for signaling/closing.
unsafe impl Send for OwnedKernelHandle {}
// SAFETY: Concurrent `SetEvent`/`CloseHandle` requires `&mut` for close; `raw` read for wait is safe.
unsafe impl Sync for OwnedKernelHandle {}

/// Single-instance named mutex + cross-process wake event (`PreySense_Show_App_Event`).
#[derive(Debug)]
pub struct SingleInstanceGuard {
    _mutex: OwnedKernelHandle,
    wake_event: Option<Arc<OwnedKernelHandle>>,
    is_primary: bool,
}

impl SingleInstanceGuard {
    /// Acquires the canonical single-instance mutex and wake event.
    pub fn acquire() -> Result<Self, String> {
        Self::acquire_named(SINGLE_INSTANCE_MUTEX_NAME, SHOW_APP_EVENT_NAME)
    }

    /// Acquires a named single-instance mutex + wake event pair (also usable in isolated tests).
    pub fn acquire_named(mutex_name: &str, event_name: &str) -> Result<Self, String> {
        let m_name = HSTRING::from(mutex_name);
        // SAFETY: Creates/opens a named kernel mutex with no custom security descriptor.
        let mutex = unsafe { CreateMutexW(None, false, &m_name) }
            .map_err(|e| format!("CreateMutexW failed: {e}"))?;
        // SAFETY: Queries thread-local last error immediately after `CreateMutexW`.
        let is_primary = unsafe { GetLastError() } != ERROR_ALREADY_EXISTS;

        let wake_event = if is_primary {
            let e_name = HSTRING::from(event_name);
            // SAFETY: Creates an auto-reset named event for second-instance wake signaling.
            unsafe { CreateEventW(None, false, false, &e_name) }
                .ok()
                .map(|h| Arc::new(OwnedKernelHandle(h)))
        } else {
            None
        };

        Ok(Self {
            _mutex: OwnedKernelHandle(mutex),
            wake_event,
            is_primary,
        })
    }

    pub const fn is_primary(&self) -> bool {
        self.is_primary
    }

    /// Signals an already-running primary instance to show its Dashboard.
    pub fn signal_existing_instance(event_name: &str) -> bool {
        let e_name = HSTRING::from(event_name);
        // SAFETY: Opens an existing named wake event with modify-state rights only.
        let Ok(handle) = (unsafe {
            OpenEventW(
                SYNCHRONIZATION_ACCESS_RIGHTS(EVENT_MODIFY_STATE_MASK),
                false,
                &e_name,
            )
        }) else {
            return false;
        };
        let owned = OwnedKernelHandle(handle);
        // SAFETY: Signals the valid owned event handle.
        unsafe { SetEvent(owned.0).is_ok() }
    }

    /// Returns the raw auto-reset wake event handle so the UI message loop can wait
    /// on it directly via `MsgWaitForMultipleObjectsEx` without spawning a dedicated thread.
    pub fn wake_event_handle(&self) -> Option<HANDLE> {
        self.wake_event.as_ref().map(|h| h.0)
    }

    /// Starts a lightweight wait thread that forwards wake signals into `tx`.
    /// Uses blocking `WaitForSingleObject(INFINITE)` — zero polling!
    pub fn spawn_wake_listener(&self, tx: SyncSender<TrayEvent>) -> Option<WakeListenerHandle> {
        let event = Arc::clone(self.wake_event.as_ref()?);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let event_bg = Arc::clone(&event);
        let join = thread::Builder::new()
            .name("PreySenseWakeEvent".to_string())
            .spawn(move || {
                while !stop_bg.load(Ordering::Acquire) {
                    // SAFETY: Blocks indefinitely on valid auto-reset event handle.
                    let wait = unsafe { WaitForSingleObject(event_bg.0, INFINITE) };
                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }
                    if wait.0 == 0 {
                        let _ = tx.try_send(TrayEvent::WakeEventSignaled);
                    } else {
                        break;
                    }
                }
            })
            .ok()?;
        Some(WakeListenerHandle {
            stop,
            event,
            join: Some(join),
        })
    }
}

/// Stops and joins the wake-event listener thread cleanly without polling.
#[derive(Debug)]
pub struct WakeListenerHandle {
    stop: Arc<AtomicBool>,
    event: Arc<OwnedKernelHandle>,
    join: Option<JoinHandle<()>>,
}

impl Drop for WakeListenerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if self.event.is_valid() {
            // SAFETY: Wakes the blocked `WaitForSingleObject` thread so it exits promptly.
            unsafe {
                let _ = SetEvent(self.event.0);
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Optional `d3d11.dll` module retain WITHOUT creating any D3D11 device
/// (preserves Advanced Optimus #154 behavior only when explicitly requested).
#[derive(Debug)]
pub struct D3d11ModuleRetain {
    module: HMODULE,
}

impl D3d11ModuleRetain {
    pub fn try_load() -> Option<Self> {
        let name = HSTRING::from("d3d11.dll");
        // SAFETY: Loads `d3d11.dll` strictly from System32; creates zero D3D11/DXGI devices.
        let module = unsafe { LoadLibraryExW(&name, None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()? };
        if module.is_invalid() {
            None
        } else {
            Some(Self { module })
        }
    }

    pub fn is_loaded(&self) -> bool {
        !self.module.is_invalid()
    }
}

impl Drop for D3d11ModuleRetain {
    fn drop(&mut self) {
        if !self.module.is_invalid() {
            // SAFETY: Balances the `LoadLibraryExW` call made in `try_load`.
            unsafe {
                let _ = FreeLibrary(self.module);
            }
            self.module = HMODULE::default();
        }
    }
}

/// Owned or shared Win32 tray icon handle.
#[derive(Debug)]
struct TrayIconHandle {
    icon: HICON,
    owned: bool,
}

impl TrayIconHandle {
    fn load(icon_path: Option<&Path>) -> Self {
        if let Some(path) = icon_path
            && path.exists()
        {
            let h_path = HSTRING::from(path.to_string_lossy().as_ref());
            if let Ok(handle) =
                // SAFETY: Loads 16x16 icon from an existing filesystem path.
                unsafe { LoadImageW(None, &h_path, IMAGE_ICON, 16, 16, LR_LOADFROMFILE) }
                && !handle.is_invalid()
            {
                return Self {
                    icon: HICON(handle.0),
                    owned: true,
                };
            }
        }

        if let Ok(exe) = std::env::current_exe() {
            let h_exe = HSTRING::from(exe.to_string_lossy().as_ref());
            let mut small = HICON::default();
            // SAFETY: Extracts first small icon from the running executable into stack `small`.
            let count = unsafe { ExtractIconExW(&h_exe, 0, None, Some(&mut small), 1) };
            if count > 0 && !small.is_invalid() {
                return Self {
                    icon: small,
                    owned: true,
                };
            }
        }

        // SAFETY: Loads shared system default application icon (must not be destroyed).
        let fallback = unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() };
        Self {
            icon: fallback,
            owned: false,
        }
    }
}

impl Drop for TrayIconHandle {
    fn drop(&mut self) {
        if self.owned && !self.icon.is_invalid() {
            // SAFETY: Destroys only icons allocated by `LoadImageW` / `ExtractIconExW`.
            unsafe {
                let _ = DestroyIcon(self.icon);
            }
        }
        self.icon = HICON::default();
        self.owned = false;
    }
}

/// Manages `RegisterHotKey` entries with rollback-on-conflict.
#[derive(Debug)]
pub struct GlobalHotkeyRegistry {
    hwnd_raw: isize,
    entries: Vec<(HotkeyAction, i32, KeyboardShortcut)>,
}

impl GlobalHotkeyRegistry {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd_raw: hwnd.0 as isize,
            entries: Vec::new(),
        }
    }

    pub fn is_registered(&self, action: HotkeyAction) -> bool {
        self.entries.iter().any(|(a, _, _)| *a == action)
    }

    pub fn shortcut_for(&self, action: HotkeyAction) -> Option<KeyboardShortcut> {
        self.entries
            .iter()
            .find(|(a, _, _)| *a == action)
            .map(|(_, _, s)| *s)
    }

    pub fn action_for_id(&self, hotkey_id: i32) -> Option<HotkeyAction> {
        self.entries
            .iter()
            .find(|(_, id, _)| *id == hotkey_id)
            .map(|(a, _, _)| *a)
    }

    fn hotkey_id(action: HotkeyAction) -> i32 {
        let offset = match action {
            HotkeyAction::Dashboard => 0,
            HotkeyAction::Games => 1,
            HotkeyAction::Overlay => 2,
            HotkeyAction::Eco => 3,
            HotkeyAction::Quiet => 4,
            HotkeyAction::Balanced => 5,
            HotkeyAction::Performance => 6,
            HotkeyAction::Turbo => 7,
            HotkeyAction::ModeKey => 8,
        };
        HOTKEY_ID_BASE + offset
    }

    fn to_win32_mods(modifiers: u32) -> HOT_KEY_MODIFIERS {
        let mut flags = MOD_NOREPEAT.0;
        if (modifiers & CAP_ALT) != 0 {
            flags |= MOD_ALT.0;
        }
        if (modifiers & CAP_CTRL) != 0 {
            flags |= MOD_CONTROL.0;
        }
        if (modifiers & CAP_SHIFT) != 0 {
            flags |= MOD_SHIFT.0;
        }
        if (modifiers & CAP_WIN) != 0 {
            flags |= MOD_WIN.0;
        }
        HOT_KEY_MODIFIERS(flags)
    }

    fn hwnd(&self) -> HWND {
        HWND(self.hwnd_raw as *mut c_void)
    }

    /// Registers or clears a global hotkey with full rollback of the previous binding
    /// (and optional displaced `conflict_owner`) if `RegisterHotKey` rejects the new combo.
    pub fn try_set(
        &mut self,
        action: HotkeyAction,
        shortcut: Option<KeyboardShortcut>,
        conflict_owner: Option<HotkeyAction>,
    ) -> bool {
        let hwnd = self.hwnd();
        if hwnd.is_invalid() {
            return false;
        }

        let prev_target = self.shortcut_for(action);
        let prev_owner = conflict_owner.and_then(|o| self.shortcut_for(o));

        let Some(next) = shortcut else {
            self.unregister_action(action);
            return true;
        };
        if !next.is_valid() {
            return false;
        }

        // Unregister previous bindings temporarily to avoid self-conflict.
        self.unregister_action(action);
        if let Some(owner) = conflict_owner
            && owner != action
        {
            self.unregister_action(owner);
        }

        let id = Self::hotkey_id(action);
        // SAFETY: Valid HWND and hotkey ID; `RegisterHotKey` binds system-wide shortcut.
        let ok = unsafe {
            RegisterHotKey(
                Some(hwnd),
                id,
                Self::to_win32_mods(next.modifiers),
                next.virtual_key,
            )
            .is_ok()
        };
        if ok {
            self.entries.push((action, id, next));
            return true;
        }

        // Rollback both previous bindings on failure.
        if let Some(prev) = prev_target {
            let pid = Self::hotkey_id(action);
            // SAFETY: Restores previous target shortcut after conflict failure.
            if unsafe {
                RegisterHotKey(
                    Some(hwnd),
                    pid,
                    Self::to_win32_mods(prev.modifiers),
                    prev.virtual_key,
                )
                .is_ok()
            } {
                self.entries.push((action, pid, prev));
            }
        }
        if let Some(owner) = conflict_owner
            && owner != action
            && let Some(prev) = prev_owner
        {
            let oid = Self::hotkey_id(owner);
            // SAFETY: Restores displaced owner's shortcut after conflict failure.
            if unsafe {
                RegisterHotKey(
                    Some(hwnd),
                    oid,
                    Self::to_win32_mods(prev.modifiers),
                    prev.virtual_key,
                )
                .is_ok()
            } {
                self.entries.push((owner, oid, prev));
            }
        }
        false
    }

    pub fn unregister_action(&mut self, action: HotkeyAction) {
        let hwnd = self.hwnd();
        if let Some(pos) = self.entries.iter().position(|(a, _, _)| *a == action) {
            let (_, id, _) = self.entries.remove(pos);
            if !hwnd.is_invalid() {
                // SAFETY: Unregisters hotkey ID owned by this HWND.
                unsafe {
                    let _ = UnregisterHotKey(Some(hwnd), id);
                }
            }
        }
    }

    pub fn unregister_all(&mut self) {
        let hwnd = self.hwnd();
        for (_, id, _) in self.entries.drain(..) {
            if !hwnd.is_invalid() {
                // SAFETY: Unregisters every owned hotkey ID on teardown.
                unsafe {
                    let _ = UnregisterHotKey(Some(hwnd), id);
                }
            }
        }
    }
}

impl Drop for GlobalHotkeyRegistry {
    fn drop(&mut self) {
        self.unregister_all();
    }
}

/// Shared state read by the low-level `WH_KEYBOARD_LL` hook callback.
struct HookSharedState {
    hook_id: AtomicIsize,
    tx: SyncSender<TrayEvent>,
    coordinator: HotkeyCoordinator,
    bindings: Mutex<PredatorShortcutBindings>,
    shortcuts: PredatorShortcutState<'static>,
    capture_active: AtomicBool,
    capture_predator: AtomicBool,
    mode_key_down: AtomicBool,
    mode_down_ms: AtomicIsize,
    brightness_key_down: AtomicBool,
    brightness_down_ms: AtomicIsize,
}

impl HookSharedState {
    fn new_with_deduplicator(
        tx: SyncSender<TrayEvent>,
        initial_bindings: PredatorShortcutBindings,
        dashboard: Option<&'static DashboardActivationDeduplicator>,
    ) -> Self {
        Self {
            hook_id: AtomicIsize::new(0),
            tx,
            coordinator: HotkeyCoordinator::default(),
            bindings: Mutex::new(initial_bindings),
            shortcuts: PredatorShortcutState::new(dashboard),
            capture_active: AtomicBool::new(false),
            capture_predator: AtomicBool::new(false),
            mode_key_down: AtomicBool::new(false),
            mode_down_ms: AtomicIsize::new(0),
            brightness_key_down: AtomicBool::new(false),
            brightness_down_ms: AtomicIsize::new(0),
        }
    }

    fn process_key(&self, vk: u32, scan: u32, flags: u32, down: bool) -> bool {
        if (flags & KBD_FLAG_INJECTED) != 0 {
            return false;
        }
        let now = monotonic_ms();
        let extended = (flags & KBD_FLAG_EXTENDED) != 0;

        if self.capture_active.load(Ordering::Acquire) && down {
            if vk == 0 || vk == 0xFF {
                return false;
            }
            let predator = self.capture_predator.load(Ordering::Acquire);
            self.capture_active.store(false, Ordering::Release);
            let modifiers = if predator {
                0
            } else {
                // SAFETY: Queries current modifier key state without mutating input queues.
                unsafe {
                    let alt = if (GetAsyncKeyState(0x12) as u16 & 0x8000) != 0 {
                        CAP_ALT
                    } else {
                        0
                    };
                    let ctrl = if (GetAsyncKeyState(0x11) as u16 & 0x8000) != 0 {
                        CAP_CTRL
                    } else {
                        0
                    };
                    let shift = if (GetAsyncKeyState(0x10) as u16 & 0x8000) != 0 {
                        CAP_SHIFT
                    } else {
                        0
                    };
                    let win = if ((GetAsyncKeyState(0x5B) as u16 & 0x8000) != 0)
                        || ((GetAsyncKeyState(0x5C) as u16 & 0x8000) != 0)
                    {
                        CAP_WIN
                    } else {
                        0
                    };
                    alt | ctrl | shift | win
                }
            };
            let _ = self
                .tx
                .try_send(TrayEvent::ShortcutCaptured(KeyboardShortcut {
                    modifiers,
                    virtual_key: vk,
                }));
            return true;
        }

        // Guard stale held flags across sleep/resume.
        if self.mode_key_down.load(Ordering::Relaxed)
            && now - self.mode_down_ms.load(Ordering::Relaxed) as i64 > KEY_HOLD_TIMEOUT_MS
        {
            self.mode_key_down.store(false, Ordering::Relaxed);
        }
        if self.brightness_key_down.load(Ordering::Relaxed)
            && now - self.brightness_down_ms.load(Ordering::Relaxed) as i64 > KEY_HOLD_TIMEOUT_MS
        {
            self.brightness_key_down.store(false, Ordering::Relaxed);
        }

        if matches!(vk, 0xFF | 0x00 | 0x08) {
            if is_known_brightness_scan_code(scan)
                && let Some(delta) = try_get_brightness_delta(scan)
            {
                if down && !self.brightness_key_down.swap(true, Ordering::Relaxed) {
                    self.brightness_down_ms
                        .store(now as isize, Ordering::Relaxed);
                    if self.coordinator.try_accept_brightness(
                        HotkeyTransportSource::KeyboardHook,
                        delta,
                        now,
                    ) {
                        let _ = self.tx.try_send(TrayEvent::BrightnessDelta(delta));
                    }
                } else if !down {
                    self.brightness_key_down.store(false, Ordering::Relaxed);
                }
                return true;
            }
            if is_chassis_mode_scan_code(scan) {
                if down && !self.mode_key_down.swap(true, Ordering::Relaxed) {
                    self.mode_down_ms.store(now as isize, Ordering::Relaxed);
                    if self
                        .coordinator
                        .try_accept_mode_key(HotkeyTransportSource::KeyboardHook, now)
                    {
                        let _ = self.tx.try_send(TrayEvent::ModeKeyPressed);
                    }
                } else if !down {
                    self.mode_key_down.store(false, Ordering::Relaxed);
                }
                return true;
            }
        }

        let bindings = self.bindings.lock().ok().map(|g| *g).unwrap_or_default();
        let decision = self
            .shortcuts
            .transition(0, vk, scan, extended, down, now, Some(&bindings));
        if let Some(action) = decision.action {
            let evt = if action == HotkeyAction::Dashboard {
                TrayEvent::ShowDashboard
            } else {
                TrayEvent::PredatorChord(action)
            };
            let _ = self.tx.try_send(evt);
        }
        decision.consumed
    }
}

unsafe extern "system" fn keyboard_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let state_opt = HOOK_STATE_SLOT
            .get()
            .and_then(|m| m.lock().ok())
            .and_then(|g| g.clone());
        let hhk = state_opt
            .as_ref()
            .map(|s| HHOOK(s.hook_id.load(Ordering::Acquire) as *mut c_void));

        if code >= 0
            && lparam.0 != 0
            && let Some(state) = state_opt.as_ref()
        {
            let msg = wparam.0 as u32;
            let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
            if is_down || is_up {
                // SAFETY: `lparam` points to a valid `KBDLLHOOKSTRUCT` when `code >= 0`.
                let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
                if state.process_key(kb.vkCode, kb.scanCode, kb.flags.0, is_down) {
                    return LRESULT(1);
                }
            }
        }

        // SAFETY: Forwards unconsumed hook events cleanly to the next hook in chain.
        unsafe { CallNextHookEx(hhk, code, wparam, lparam) }
    }));
    result.unwrap_or(LRESULT(0))
}

/// Optional `WH_KEYBOARD_LL` background thread with `catch_unwind` and bounded channel dispatch.
pub struct KeyboardHookThread {
    state: Arc<HookSharedState>,
    thread_id: Arc<AtomicU32>,
    join: Option<JoinHandle<()>>,
}

impl core::fmt::Debug for KeyboardHookThread {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("KeyboardHookThread")
            .field("active", &self.is_active())
            .field("thread_id", &self.thread_id.load(Ordering::Acquire))
            .finish()
    }
}

impl KeyboardHookThread {
    pub fn start(
        tx: SyncSender<TrayEvent>,
        initial_bindings: PredatorShortcutBindings,
    ) -> Option<Self> {
        Self::start_with_deduplicator(tx, initial_bindings, Some(shared_dashboard_deduplicator()))
    }

    pub fn start_with_deduplicator(
        tx: SyncSender<TrayEvent>,
        initial_bindings: PredatorShortcutBindings,
        dashboard: Option<&'static DashboardActivationDeduplicator>,
    ) -> Option<Self> {
        let state = Arc::new(HookSharedState::new_with_deduplicator(
            tx,
            initial_bindings,
            dashboard,
        ));
        {
            let slot = HOOK_STATE_SLOT.get_or_init(|| Mutex::new(None));
            let mut guard = slot.lock().ok()?;
            *guard = Some(Arc::clone(&state));
        }

        let clear_slot_if_current = |target: &Arc<HookSharedState>| {
            if let Some(slot) = HOOK_STATE_SLOT.get()
                && let Ok(mut guard) = slot.lock()
                && guard.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, target))
            {
                *guard = None;
            }
        };

        let thread_id = Arc::new(AtomicU32::new(0));
        let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(1);
        let tid_bg = Arc::clone(&thread_id);
        let state_bg = Arc::clone(&state);

        let spawn_res = thread::Builder::new()
            .name("PreySenseKeyboardHook".to_string())
            .spawn(move || {
                // SAFETY: Retrieves OS thread ID for clean `PostThreadMessageW(WM_QUIT)`.
                let tid = unsafe { GetCurrentThreadId() };
                tid_bg.store(tid, Ordering::Release);

                // Ensure message queue exists before signaling readiness.
                let mut peek = MSG::default();
                // SAFETY: Standard queue initialization call.
                unsafe {
                    let _ = PeekMessageW(&mut peek, None, 0, 0, Default::default());
                }

                // SAFETY: Installs global `WH_KEYBOARD_LL` hook pointing at `keyboard_hook_proc`.
                let hook = unsafe {
                    let hmod = GetModuleHandleW(None).unwrap_or_default();
                    SetWindowsHookExW(
                        WH_KEYBOARD_LL,
                        Some(keyboard_hook_proc),
                        Some(hmod.into()),
                        0,
                    )
                    .ok()
                };
                if let Some(h) = hook
                    && !h.is_invalid()
                {
                    state_bg.hook_id.store(h.0 as isize, Ordering::Release);
                    let _ = ready_tx.try_send(true);
                } else {
                    let _ = ready_tx.try_send(false);
                    return;
                }

                let mut msg = MSG::default();
                loop {
                    // SAFETY: Blocking message pump on dedicated hook thread.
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

                let raw = state_bg.hook_id.swap(0, Ordering::AcqRel);
                if raw != 0 {
                    // SAFETY: Unhooks the hook handle previously installed on this exact thread.
                    unsafe {
                        let _ = UnhookWindowsHookEx(HHOOK(raw as *mut c_void));
                    }
                }
            });

        let join = match spawn_res {
            Ok(j) => j,
            Err(_) => {
                clear_slot_if_current(&state);
                return None;
            }
        };

        if !ready_rx.recv().unwrap_or(false) {
            let _ = join.join();
            clear_slot_if_current(&state);
            return None;
        }
        Some(Self {
            state,
            thread_id,
            join: Some(join),
        })
    }

    pub fn is_active(&self) -> bool {
        self.state.hook_id.load(Ordering::Acquire) != 0
    }

    pub fn update_bindings(&self, bindings: PredatorShortcutBindings) {
        if let Ok(mut guard) = self.state.bindings.lock() {
            *guard = bindings;
        }
    }

    pub fn begin_capture(&self, predator_chord: bool) -> bool {
        if !self.is_active() {
            return false;
        }
        self.state
            .capture_predator
            .store(predator_chord, Ordering::Release);
        self.state.capture_active.store(true, Ordering::Release);
        true
    }

    pub fn end_capture(&self) {
        self.state.capture_active.store(false, Ordering::Release);
    }

    pub fn reset_input(&self, focus_changed: bool) {
        self.state.shortcuts.reset_input(focus_changed);
    }
}

impl Drop for KeyboardHookThread {
    fn drop(&mut self) {
        self.end_capture();
        self.state.shortcuts.reset_input(false);
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            // SAFETY: Posts `WM_QUIT` to terminate the hook thread's `GetMessageW` loop.
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
        if let Some(slot) = HOOK_STATE_SLOT.get()
            && let Ok(mut guard) = slot.lock()
            && guard
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, &self.state))
        {
            *guard = None;
        }
    }
}

/// Configuration for `TrayHost` startup.
#[derive(Debug, Clone)]
pub struct TrayHostConfig {
    pub tooltip: String,
    pub locale: Locale,
    pub is_light_theme: bool,
    pub icon_path: Option<std::path::PathBuf>,
    pub install_keyboard_hook: bool,
    pub retain_d3d11_module: bool,
    pub predator_bindings: PredatorShortcutBindings,
}

impl Default for TrayHostConfig {
    fn default() -> Self {
        Self {
            tooltip: format!("PreySense {}", preysense_defs::APP_VERSION),
            locale: Locale::EnUs,
            is_light_theme: false,
            icon_path: None,
            install_keyboard_hook: false,
            retain_d3d11_module: false,
            predator_bindings: PredatorShortcutBindings::default(),
        }
    }
}

struct TrayThunk {
    tx: SyncSender<TrayEvent>,
    taskbar_created_msg: u32,
    locale: Locale,
    is_light_theme: bool,
    nid: NOTIFYICONDATAW,
    icon_added: bool,
}

impl TrayThunk {
    fn add_tray_icon(&mut self) {
        // SAFETY: `self.nid` is fully populated with valid `cbSize` and live HWND/HICON.
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &self.nid).as_bool() };
        if added {
            self.nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            // SAFETY: Requests `NOTIFYICON_VERSION_4` callbacks on the added icon.
            let _ = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &self.nid) };
        }
        self.icon_added = added;
    }

    fn remove_tray_icon(&mut self) {
        if self.icon_added {
            // SAFETY: Removes previously added tray notification icon.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.nid);
            }
            self.icon_added = false;
        }
    }
}

/// Loads PE resource ID `1` (`appicon.ico`) into a 32-bit premultiplied BGRA `HBITMAP`
/// suitable for `MENUITEMINFOW::hbmpItem` (zero GPU/D2D allocations).
fn load_tray_menu_icon_bitmap() -> Option<HBITMAP> {
    // SAFETY: Queries the system small-icon metric (16 DIP scaled by system DPI).
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
    let mut info = ICONINFO::default();
    // SAFETY: Loads embedded resource ID `1` from the current executable module.
    let hicon = unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        let handle = LoadImageW(
            Some(hinst.into()),
            PCWSTR(core::ptr::without_provenance::<u16>(1)),
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
        .ok()?;
        if handle.is_invalid() {
            return None;
        }
        HICON(handle.0)
    };
    // SAFETY: Extracts color/mask bitmaps into a premultiplied top-down 32-bit DIB section,
    // releasing all temporary handles before returning.
    unsafe {
        let ok = GetIconInfo(hicon, &mut info).is_ok();
        let out = if ok && !info.hbmColor.is_invalid() {
            let hdc = CreateCompatibleDC(None);
            if hdc.is_invalid() {
                None
            } else {
                let mut bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: size,
                        biHeight: -size,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let byte_len = (size * size * 4) as usize;
                let mut bgra = vec![0u8; byte_len];
                let rows = GetDIBits(
                    hdc,
                    info.hbmColor,
                    0,
                    size as u32,
                    Some(bgra.as_mut_ptr().cast()),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                let res = if rows != 0 {
                    let has_alpha = bgra.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
                    if !has_alpha && !info.hbmMask.is_invalid() {
                        let mut mask = vec![0u8; byte_len];
                        if GetDIBits(
                            hdc,
                            info.hbmMask,
                            0,
                            size as u32,
                            Some(mask.as_mut_ptr().cast()),
                            &mut bmi,
                            DIB_RGB_COLORS,
                        ) != 0
                        {
                            for (px, m) in bgra
                                .as_chunks_mut::<4>()
                                .0
                                .iter_mut()
                                .zip(mask.as_chunks::<4>().0.iter())
                            {
                                px[3] = if m[0] == 0 { 255 } else { 0 };
                            }
                        }
                    }
                    for px in bgra.as_chunks_mut::<4>().0.iter_mut() {
                        let a = u16::from(px[3]);
                        px[0] = ((u16::from(px[0]) * a + 127) / 255) as u8;
                        px[1] = ((u16::from(px[1]) * a + 127) / 255) as u8;
                        px[2] = ((u16::from(px[2]) * a + 127) / 255) as u8;
                    }
                    let mut bits: *mut c_void = std::ptr::null_mut();
                    match CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                        Ok(hbmp) if !hbmp.is_invalid() && !bits.is_null() => {
                            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), byte_len);
                            Some(hbmp)
                        }
                        Ok(hbmp) => {
                            if !hbmp.is_invalid() {
                                let _ = DeleteObject(hbmp.into());
                            }
                            None
                        }
                        Err(_) => None,
                    }
                } else {
                    None
                };
                let _ = DeleteDC(hdc);
                res
            }
        } else {
            None
        };
        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(info.hbmColor.into());
        }
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(info.hbmMask.into());
        }
        let _ = DestroyIcon(hicon);
        out
    }
}

fn show_tray_context_menu(
    hwnd: HWND,
    tx: &SyncSender<TrayEvent>,
    locale: Locale,
    is_light_theme: bool,
) {
    apply_uxtheme_menu_mode(is_light_theme);
    let mut pt = POINT::default();
    // SAFETY: Populates cursor screen coordinates into stack `pt`.
    unsafe {
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
    }

    // SAFETY: Creates a temporary native popup menu destroyed before returning.
    let Ok(hmenu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };
    let entries = build_tray_menu_entries(locale);
    let open_text = HSTRING::from(entries[0].label.as_str());
    let quit_text = HSTRING::from(entries[1].label.as_str());
    let empty = HSTRING::from("");

    let menu_bmp = load_tray_menu_icon_bitmap();
    // SAFETY: Appends the exact 2 items (`PreySense`, separator, `Quit`), optionally attaches
    // the owned small icon bitmap, tracks command synchronously, and releases both handles.
    let cmd = unsafe {
        let ok = AppendMenuW(hmenu, MF_STRING, entries[0].command_id as usize, &open_text).is_ok()
            && AppendMenuW(hmenu, MF_SEPARATOR, 0, &empty).is_ok()
            && AppendMenuW(hmenu, MF_STRING, entries[1].command_id as usize, &quit_text).is_ok();
        if ok && let Some(hbmp) = menu_bmp {
            let mii = MENUITEMINFOW {
                cbSize: core::mem::size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP,
                hbmpItem: hbmp,
                ..Default::default()
            };
            let _ = SetMenuItemInfoW(hmenu, entries[0].command_id, false, &mii);
        }
        let chosen = if ok {
            TrackPopupMenuEx(
                hmenu,
                (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                pt.x,
                pt.y,
                hwnd,
                None,
            )
            .0 as u32
        } else {
            0
        };
        let _ = DestroyMenu(hmenu);
        if let Some(hbmp) = menu_bmp {
            let _ = DeleteObject(hbmp.into());
        }
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        chosen
    };

    if cmd == CMD_OPEN_DASHBOARD {
        let _ = tx.try_send(TrayEvent::ShowDashboard);
    } else if cmd == CMD_QUIT {
        let _ = tx.try_send(TrayEvent::QuitRequested);
    }
}

fn ensure_tray_class_registered() {
    REGISTER_TRAY_CLASS.call_once(|| {
        let class_name = HSTRING::from(TRAY_HOST_CLASS_NAME);
        // SAFETY: Registers process-wide tray message window class once.
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSEXW {
                cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(tray_wndproc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
    });
}

unsafe extern "system" fn tray_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Handles tray host messages and owns `TrayThunk` from `WM_NCCREATE` to `WM_NCDESTROY`.
        unsafe { dispatch_tray_message(hwnd, msg, wparam, lparam) }
    }));
    outcome.unwrap_or(LRESULT(0))
}

/// # Safety
/// Must only be invoked by the Win32 window procedure for the tray host window.
unsafe fn dispatch_tray_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        // SAFETY: `lparam` points to `CREATESTRUCTW` during `WM_NCCREATE`.
        let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        let ptr = cs.lpCreateParams as *mut TrayThunk;
        if !ptr.is_null() {
            // SAFETY: Stores thunk pointer in `GWLP_USERDATA` for reclamation in `WM_NCDESTROY`.
            unsafe {
                (*ptr).nid.hWnd = hwnd;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            }
        }
        // SAFETY: Allow window creation to proceed.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: Reads our owned `TrayThunk` pointer installed in `WM_NCCREATE`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut TrayThunk;
    if raw.is_null() {
        // SAFETY: No thunk attached; forward to default window proc.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `raw` remains live until `WM_NCDESTROY` zeroes `GWLP_USERDATA` and drops it.
    let thunk = unsafe { &mut *raw };

    if msg == WM_NCDESTROY {
        thunk.remove_tray_icon();
        // SAFETY: Zeroes pointer before dropping to prevent re-entrant double-free.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(raw));
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
    }

    if thunk.taskbar_created_msg != 0 && msg == thunk.taskbar_created_msg {
        thunk.add_tray_icon();
        let _ = thunk.tx.try_send(TrayEvent::TaskbarCreated);
        return LRESULT(0);
    }

    match msg {
        WM_TRAY_CALLBACK => {
            let low = (lparam.0 & 0xFFFF) as u32;
            match classify_tray_event(low) {
                TrayCallbackAction::ShowDashboard => {
                    let _ = thunk.tx.try_send(TrayEvent::ShowDashboard);
                }
                TrayCallbackAction::ShowContextMenu => {
                    // Snapshot owned values and end the `&mut TrayThunk` borrow before
                    // `TrackPopupMenuEx` enters a nested modal message loop where re-entrant
                    // messages (including `WM_NCDESTROY`) may access or free `GWLP_USERDATA`.
                    let tx = thunk.tx.clone();
                    let locale = thunk.locale;
                    let is_light = thunk.is_light_theme;
                    let _ = thunk;
                    show_tray_context_menu(hwnd, &tx, locale, is_light);
                }
                TrayCallbackAction::None => {}
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            if let Some(pe) = SessionPowerEvent::from_wparam(wparam.0) {
                let _ = thunk.tx.try_send(TrayEvent::PowerEvent(pe));
            } else if wparam.0 as u32 == PBT_APMPOWERSTATUSCHANGE {
                let _ = thunk.tx.try_send(TrayEvent::PowerStatusChanged);
            } else if wparam.0 as u32 == PBT_POWERSETTINGCHANGE && lparam.0 != 0 {
                // SAFETY: `lparam` points to `POWERBROADCAST_SETTING` during `PBT_POWERSETTINGCHANGE`.
                let setting = unsafe { &*(lparam.0 as *const POWERBROADCAST_SETTING) };
                if setting.PowerSetting == GUID_SESSION_DISPLAY_STATUS && setting.DataLength >= 4 {
                    // SAFETY: `DataLength >= 4` verifies the trailing flexible payload contains a 32-bit DWORD.
                    let status =
                        unsafe { core::ptr::read_unaligned(setting.Data.as_ptr().cast::<i32>()) };
                    let _ = thunk.tx.try_send(TrayEvent::DisplaySessionStatus(status));
                }
            }
            LRESULT(1)
        }
        WM_DEVICECHANGE => {
            let code = wparam.0 as u32;
            if (code == DBT_DEVICEARRIVAL || code == DBT_DEVICEREMOVECOMPLETE) && lparam.0 != 0 {
                // SAFETY: `lparam` points to `DEV_BROADCAST_HDR` for arrival/removal events.
                let hdr = unsafe { &*(lparam.0 as *const DEV_BROADCAST_HDR) };
                if hdr.dbch_devicetype == DBT_DEVTYP_DEVICEINTERFACE {
                    let _ = thunk.tx.try_send(TrayEvent::HidDeviceChanged {
                        arrived: code == DBT_DEVICEARRIVAL,
                    });
                }
            }
            LRESULT(1)
        }
        preysense_platform::windows::Win32::UI::WindowsAndMessaging::WM_HOTKEY => {
            let id = wparam.0 as i32;
            let action = match id - HOTKEY_ID_BASE {
                0 => Some(HotkeyAction::Dashboard),
                1 => Some(HotkeyAction::Games),
                2 => Some(HotkeyAction::Overlay),
                3 => Some(HotkeyAction::Eco),
                4 => Some(HotkeyAction::Quiet),
                5 => Some(HotkeyAction::Balanced),
                6 => Some(HotkeyAction::Performance),
                7 => Some(HotkeyAction::Turbo),
                8 => Some(HotkeyAction::ModeKey),
                _ => None,
            };
            if let Some(a) = action {
                let _ = thunk.tx.try_send(TrayEvent::GlobalHotkey(a));
            }
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages cleanly to `DefWindowProcW`.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn fill_tip_utf16(dest: &mut [u16; 128], tip: &str) {
    dest.fill(0);
    for (dst, code_unit) in dest.iter_mut().take(127).zip(tip.encode_utf16()) {
        *dst = code_unit;
    }
}

/// Complete tray-only Win32 message host with zero graphics devices allocated.
pub struct TrayHost {
    hwnd: HWND,
    rx: Receiver<TrayEvent>,
    tx: SyncSender<TrayEvent>,
    _icon: TrayIconHandle,
    hotkeys: GlobalHotkeyRegistry,
    keyboard_hook: Option<KeyboardHookThread>,
    _d3d11_retain: Option<D3d11ModuleRetain>,
    hid_notify: Option<HDEVNOTIFY>,
    power_notify: Option<HPOWERNOTIFY>,
    display_notify: Option<HPOWERNOTIFY>,
    taskbar_created_msg: u32,
}

impl core::fmt::Debug for TrayHost {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TrayHost")
            .field("hwnd", &self.hwnd.0)
            .field("taskbar_created_msg", &self.taskbar_created_msg)
            .field("has_keyboard_hook", &self.keyboard_hook.is_some())
            .field("has_d3d11_retain", &self._d3d11_retain.is_some())
            .field("has_graphics_resources", &self.has_graphics_resources())
            .finish()
    }
}

impl TrayHost {
    /// Creates the hidden `HWND_MESSAGE` tray host and registers shell icon,
    /// `TaskbarCreated` recovery, power/session watcher, HID arrival watcher,
    /// optional `d3d11.dll` retain, and optional `WH_KEYBOARD_LL` hook thread.
    pub fn create(config: TrayHostConfig) -> Option<Self> {
        ensure_tray_class_registered();
        let (tx, rx) = mpsc::sync_channel(TRAY_EVENT_CHANNEL_CAPACITY);
        let icon = TrayIconHandle::load(config.icon_path.as_deref());
        let tb_msg_name = HSTRING::from("TaskbarCreated");
        // SAFETY: Registers/retrieves standard dynamic `TaskbarCreated` window message ID.
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(&tb_msg_name) };

        apply_uxtheme_menu_mode(config.is_light_theme);

        let mut nid = NOTIFYICONDATAW {
            cbSize: core::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND::default(),
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: icon.icon,
            ..Default::default()
        };
        fill_tip_utf16(&mut nid.szTip, &config.tooltip);

        let thunk = Box::new(TrayThunk {
            tx: tx.clone(),
            taskbar_created_msg,
            locale: config.locale,
            is_light_theme: config.is_light_theme,
            nid,
            icon_added: false,
        });
        let raw_thunk = Box::into_raw(thunk);

        let class_name = HSTRING::from(TRAY_HOST_CLASS_NAME);
        let title = HSTRING::from("PreySense.TrayHost");
        // SAFETY: Creates hidden `HWND_MESSAGE` window; `raw_thunk` reclaimed in `WM_NCDESTROY`.
        let hwnd = unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                &class_name,
                &title,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinst.into()),
                Some(raw_thunk.cast()),
            )
        };
        let hwnd = match hwnd {
            Ok(h) if !h.is_invalid() => h,
            _ => {
                // SAFETY: Window creation failed before `WM_NCDESTROY`; reclaim `raw_thunk`.
                unsafe { drop(Box::from_raw(raw_thunk)) };
                return None;
            }
        };

        // SAFETY: Allow elevated/unelevated tray callbacks and register initial shell icon.
        unsafe {
            let _ = ChangeWindowMessageFilterEx(hwnd, WM_TRAY_CALLBACK, MSGFLT_ALLOW, None);
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayThunk;
            if !ptr.is_null() {
                (*ptr).add_tray_icon();
            }
        }

        // Register HID interface arrival/removal notification (zero SetupDi polling).
        let hid_filter = DEV_BROADCAST_DEVICEINTERFACE_W {
            dbcc_size: core::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
            dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
            dbcc_reserved: 0,
            dbcc_classguid: GUID_DEVINTERFACE_HID,
            dbcc_name: [0],
        };
        // SAFETY: `hid_filter` is initialized with exact struct size on live `hwnd`.
        let hid_notify = unsafe {
            RegisterDeviceNotificationW(
                HANDLE(hwnd.0),
                (&hid_filter as *const DEV_BROADCAST_DEVICEINTERFACE_W).cast(),
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
            .ok()
        };

        // Modern Standby suspend/resume + display session status notifications.
        // SAFETY: Registers suspend/resume broadcasts on live `hwnd`.
        let power_notify = unsafe {
            RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE).ok()
        };
        // SAFETY: Registers display session status notifications on live `hwnd`.
        let display_notify = unsafe {
            RegisterPowerSettingNotification(
                HANDLE(hwnd.0),
                &GUID_SESSION_DISPLAY_STATUS,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
            .ok()
        };

        let d3d11_retain = if config.retain_d3d11_module {
            D3d11ModuleRetain::try_load()
        } else {
            None
        };
        let keyboard_hook = if config.install_keyboard_hook {
            KeyboardHookThread::start(tx.clone(), config.predator_bindings)
        } else {
            None
        };

        Some(Self {
            hwnd,
            rx,
            tx,
            _icon: icon,
            hotkeys: GlobalHotkeyRegistry::new(hwnd),
            keyboard_hook,
            _d3d11_retain: d3d11_retain,
            hid_notify,
            power_notify,
            display_notify,
            taskbar_created_msg,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Always returns `false`: `TrayHost` never creates any D3D11, DXGI, Direct2D,
    /// DirectWrite, font-atlas, or hidden feature window graphics resources.
    pub const fn has_graphics_resources(&self) -> bool {
        false
    }

    pub fn taskbar_created_msg(&self) -> u32 {
        self.taskbar_created_msg
    }

    pub fn event_sender(&self) -> SyncSender<TrayEvent> {
        self.tx.clone()
    }

    pub fn drain_events(&self) -> Vec<TrayEvent> {
        let mut out = Vec::new();
        while let Ok(evt) = self.rx.try_recv() {
            out.push(evt);
        }
        out
    }

    pub fn hotkeys_mut(&mut self) -> &mut GlobalHotkeyRegistry {
        &mut self.hotkeys
    }

    pub fn keyboard_hook(&self) -> Option<&KeyboardHookThread> {
        self.keyboard_hook.as_ref()
    }

    pub fn update_theme_and_locale(&mut self, locale: Locale, is_light_theme: bool) {
        apply_uxtheme_menu_mode(is_light_theme);
        if !self.hwnd.is_invalid() {
            // SAFETY: Single-threaded UI owner updates live `TrayThunk` metadata.
            unsafe {
                let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut TrayThunk;
                if !ptr.is_null() {
                    (*ptr).locale = locale;
                    (*ptr).is_light_theme = is_light_theme;
                }
            }
        }
    }

    pub fn is_d3d11_retained(&self) -> bool {
        self._d3d11_retain
            .as_ref()
            .is_some_and(D3d11ModuleRetain::is_loaded)
    }

    pub fn is_tray_icon_active(&self) -> bool {
        if self.hwnd.is_invalid() {
            return false;
        }
        // SAFETY: Single-threaded UI owner reads icon state from live `TrayThunk`.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const TrayThunk;
            !ptr.is_null() && (*ptr).icon_added
        }
    }
}

impl Drop for TrayHost {
    fn drop(&mut self) {
        self.keyboard_hook = None;
        self.hotkeys.unregister_all();
        if let Some(h) = self.display_notify.take()
            && !h.is_invalid()
        {
            // SAFETY: Unregisters previously acquired power-setting notification handle.
            unsafe {
                let _ = UnregisterPowerSettingNotification(h);
            }
        }
        if let Some(h) = self.power_notify.take()
            && !h.is_invalid()
        {
            // SAFETY: Unregisters previously acquired suspend/resume notification handle.
            unsafe {
                let _ = UnregisterSuspendResumeNotification(h);
            }
        }
        if let Some(h) = self.hid_notify.take()
            && !h.is_invalid()
        {
            // SAFETY: Unregisters previously acquired device interface notification handle.
            unsafe {
                let _ = UnregisterDeviceNotification(h);
            }
        }
        if !self.hwnd.is_invalid() {
            // SAFETY: Destroys owned tray message window; `WM_NCDESTROY` removes icon and frees thunk.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_menu_contract_has_exact_two_items_across_all_locales() {
        for locale in Locale::ALL {
            let entries = build_tray_menu_entries(locale);
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[0].command_id, CMD_OPEN_DASHBOARD);
            assert_eq!(entries[0].label, "PreySense");
            assert_eq!(entries[1].command_id, CMD_QUIT);
            assert!(!entries[1].label.is_empty());
        }
        assert_eq!(build_tray_menu_entries(Locale::EnUs)[1].label, "Quit");
        assert_eq!(build_tray_menu_entries(Locale::ZhCn)[1].label, "退出");
    }

    #[test]
    fn tray_host_initializes_with_zero_graphics_resources() {
        let host = TrayHost::create(TrayHostConfig {
            tooltip: "PreySense Test".to_string(),
            install_keyboard_hook: false,
            retain_d3d11_module: false,
            ..Default::default()
        });
        let host = host.expect("TrayHost must create hidden message-only window");
        assert!(!host.hwnd().is_invalid());
        assert!(!host.has_graphics_resources());
        assert!(!host.is_d3d11_retained());
        assert!(host.keyboard_hook().is_none());
        drop(host);
    }

    #[test]
    fn single_instance_guard_detects_second_instance_and_signals_wake() {
        let suffix = std::process::id();
        let mutex = format!("Local\\PreySense_UnitTest_Mutex_{suffix}");
        let event = format!("Local\\PreySense_UnitTest_Event_{suffix}");
        let first = SingleInstanceGuard::acquire_named(&mutex, &event).expect("first acquire");
        assert!(first.is_primary());
        let second = SingleInstanceGuard::acquire_named(&mutex, &event).expect("second acquire");
        assert!(!second.is_primary());

        let (tx, rx) = mpsc::sync_channel(4);
        let _listener = first.spawn_wake_listener(tx).expect("listener starts");
        assert!(SingleInstanceGuard::signal_existing_instance(&event));
        let received = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("wake signal delivered");
        assert_eq!(received, TrayEvent::WakeEventSignaled);
    }

    #[test]
    fn power_broadcast_decoding_covers_suspend_and_resumes() {
        assert_eq!(
            SessionPowerEvent::from_wparam(PBT_APMSUSPEND as usize),
            Some(SessionPowerEvent::Suspend)
        );
        assert_eq!(
            SessionPowerEvent::from_wparam(PBT_APMRESUMECRITICAL as usize),
            Some(SessionPowerEvent::ResumeCritical)
        );
        assert_eq!(
            SessionPowerEvent::from_wparam(PBT_APMRESUMESUSPEND as usize),
            Some(SessionPowerEvent::ResumeInteractive)
        );
        assert_eq!(
            SessionPowerEvent::from_wparam(PBT_APMRESUMEAUTOMATIC as usize),
            Some(SessionPowerEvent::ResumeAutomatic)
        );
        assert_eq!(SessionPowerEvent::from_wparam(0x9999), None);
    }

    #[test]
    fn hook_shared_state_wires_dashboard_deduplicator_across_keyboard_and_hid() {
        static TEST_DEDUP: OnceLock<DashboardActivationDeduplicator> = OnceLock::new();
        let dedup = TEST_DEDUP.get_or_init(DashboardActivationDeduplicator::default);
        let (tx, rx) = mpsc::sync_channel(8);
        let state = HookSharedState::new_with_deduplicator(
            tx,
            PredatorShortcutBindings::default(),
            Some(dedup),
        );

        let now = monotonic_ms();
        // Unpaired HID tap suppresses a duplicate keyboard Predator tap within the dedup window.
        assert!(dedup.try_activate_hid(now));
        assert!(state.process_key(
            0xFF,
            crate::hotkey_codes::PREDATOR_SCAN_CODE,
            KBD_FLAG_EXTENDED,
            true
        ));
        assert!(state.process_key(
            0xFF,
            crate::hotkey_codes::PREDATOR_SCAN_CODE,
            KBD_FLAG_EXTENDED,
            false
        ));
        assert!(rx.try_recv().is_err());

        // Reset and verify Predator + G chord dispatches PredatorChord(Games) cleanly.
        state.shortcuts.reset_input(false);
        assert!(state.process_key(
            0xFF,
            crate::hotkey_codes::PREDATOR_SCAN_CODE,
            KBD_FLAG_EXTENDED,
            true
        ));
        assert!(state.process_key(b'G' as u32, 0x22, 0, true));
        assert_eq!(
            rx.try_recv().ok(),
            Some(TrayEvent::PredatorChord(HotkeyAction::Games))
        );
        assert!(state.process_key(b'G' as u32, 0x22, 0, false));
        assert!(state.process_key(
            0xFF,
            crate::hotkey_codes::PREDATOR_SCAN_CODE,
            KBD_FLAG_EXTENDED,
            false
        ));
        assert!(rx.try_recv().is_err());

        // Verify a standalone keyboard Predator tap emits ShowDashboard and suppresses trailing HID.
        assert!(state.process_key(
            0xFF,
            crate::hotkey_codes::PREDATOR_SCAN_CODE,
            KBD_FLAG_EXTENDED,
            true
        ));
        assert!(state.process_key(
            0xFF,
            crate::hotkey_codes::PREDATOR_SCAN_CODE,
            KBD_FLAG_EXTENDED,
            false
        ));
        assert_eq!(rx.try_recv().ok(), Some(TrayEvent::ShowDashboard));
        assert!(!dedup.try_activate_hid(monotonic_ms()));
    }

    #[test]
    fn shared_dashboard_deduplicator_returns_stable_singleton() {
        let a = shared_dashboard_deduplicator();
        let b = shared_dashboard_deduplicator();
        assert!(core::ptr::eq(a, b));
    }
}
