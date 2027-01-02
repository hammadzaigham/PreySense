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

use preysense_i18n::{Locale, StringKey};
use preysense_lighting::key_hook::SharedKeyPressFeed;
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
use preysense_platform::windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentThreadId, INFINITE, OpenEventW,
    SYNCHRONIZATION_ACCESS_RIGHTS, SetEvent, WaitForSingleObject,
};
use preysense_platform::windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    RegisterHotKey, UnregisterHotKey,
};
use preysense_platform::windows::Win32::UI::Shell::{
    ExtractIconExW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CREATESTRUCTW, CallNextHookEx, ChangeWindowMessageFilterEx, CreatePopupMenu,
    CreateWindowExW, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE, DBT_DEVTYP_DEVICEINTERFACE,
    DEV_BROADCAST_DEVICEINTERFACE_W, DEV_BROADCAST_HDR, DEVICE_NOTIFY_WINDOW_HANDLE,
    DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
    GetCursorPos, GetIconInfo, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, HDEVNOTIFY, HHOOK,
    HICON, HWND_MESSAGE, ICONINFO, IDI_APPLICATION, IMAGE_ICON, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN,
    LLKHF_EXTENDED, LR_DEFAULTCOLOR, LR_LOADFROMFILE, LoadIconW, LoadImageW, MENUITEMINFOW,
    MF_SEPARATOR,
    MF_STRING, MIIM_BITMAP, MSG, MSGFLT_ALLOW, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMECRITICAL,
    PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PeekMessageW, PostMessageW, PostThreadMessageW,
    RegisterClassExW, RegisterDeviceNotificationW, RegisterWindowMessageW, SM_CXSMICON,
    SetForegroundWindow, SetMenuItemInfoW, SetWindowLongPtrW, SetWindowsHookExW, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage, UnhookWindowsHookEx,
    UnregisterDeviceNotification, WH_KEYBOARD_LL, WINDOW_EX_STYLE, WINDOW_STYLE, WM_DEVICECHANGE,
    WM_INPUT, WM_INPUT_DEVICE_CHANGE, WM_KEYDOWN, WM_KEYUP, WM_NCCREATE, WM_NCDESTROY, WM_NULL,
    WM_POWERBROADCAST, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSEXW,
};
use preysense_platform::windows_core::{GUID, HSTRING, PCWSTR};

use crate::hotkey_capture::{
    KeyboardShortcut, MOD_ALT as CAP_ALT, MOD_CONTROL as CAP_CTRL, MOD_SHIFT as CAP_SHIFT,
    MOD_WIN as CAP_WIN,
};
use crate::hotkey_codes::{
    DEFAULT_MODE_COOLDOWN_MS, DashboardActivationDeduplicator, HotkeyAction, HotkeyCoordinator,
    HotkeyTransportSource, PredatorShortcutBindings, PredatorShortcutState,
    is_chassis_mode_scan_code, is_known_brightness_scan_code, try_get_brightness_delta,
};
use crate::services::system_events::{SystemEventSink, SystemEventWatcher};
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
/// Private window message posted by background input threads to wake the UI
/// `MsgWaitForMultipleObjectsEx` / `GetMessageW` loop immediately with zero polling.
pub const WM_TRAY_WAKE: u32 = 0x8000 + 0x0055;

const TRAY_HOST_CLASS_NAME: &str = "PreySense.TrayHostWindow";
const HOTKEY_ID_BASE: i32 = 0x5053;
// Reserve a second ID per action so a replacement can be registered before releasing the old key.
const HOTKEY_ALTERNATE: i32 = 0x20;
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
static SHARED_HOTKEY_COORD: OnceLock<Arc<HotkeyCoordinator>> = OnceLock::new();

/// Returns the process-wide hotkey coordinator shared across `WH_KEYBOARD_LL`,
/// `HidModeKeyLoop`, and `TurboKeyWatcher`.
pub fn shared_hotkey_coordinator() -> &'static Arc<HotkeyCoordinator> {
    SHARED_HOTKEY_COORD.get_or_init(|| Arc::new(HotkeyCoordinator::default()))
}

/// Returns the process-wide cross-transport Predator dashboard-tap deduplicator
/// shared between the low-level keyboard hook and any HID watcher caller.
pub fn shared_dashboard_deduplicator() -> &'static DashboardActivationDeduplicator {
    &shared_hotkey_coordinator().dashboard
}

/// Posts a no-op wakeup message to the hidden tray message window so background
/// input threads break an `INFINITE` UI wait immediately without polling.
pub fn post_tray_wake(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    // SAFETY: `PostMessageW` is thread-safe; a destroyed HWND simply returns an error ignored here.
    unsafe {
        let _ = PostMessageW(
            Some(HWND(hwnd_raw as *mut c_void)),
            WM_TRAY_WAKE,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

fn monotonic_ms() -> i64 {
    // Share `GetTickCount64` with `HidModeKeyLoop` and `TurboKeyWatcher` so
    // `HotkeyCoordinator` compares timestamps from the exact same clock.
    // SAFETY: `GetTickCount64` has no preconditions and never fails.
    let ms =
        unsafe { preysense_platform::windows::Win32::System::SystemInformation::GetTickCount64() };
    ms.min(i64::MAX as u64) as i64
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
    // The AC/battery power source changed.
    PowerStatusChanged,
    DisplaySessionStatus(i32),
    // The interactive Windows session was unlocked (`WTS_SESSION_UNLOCK`).
    SessionUnlocked,
    // The display configuration, a monitor, or a display adapter changed.
    DisplayChanged,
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

        // Prefer embedded PE resource ID 1 (zero filesystem/shell extraction).
        // SAFETY: Loads the embedded small application icon from the current module.
        let res_icon = unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let size = GetSystemMetrics(SM_CXSMICON).clamp(16, 64);
            LoadImageW(
                Some(hinst.into()),
                PCWSTR(core::ptr::without_provenance::<u16>(1)),
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            )
            .ok()
        };
        if let Some(handle) = res_icon
            && !handle.is_invalid()
        {
            return Self {
                icon: HICON(handle.0),
                owned: true,
            };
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

    fn next_id(&self, action: HotkeyAction) -> i32 {
        let base = HOTKEY_ID_BASE + action.hotkey_id_offset();
        if self.action_for_id(base).is_some() {
            base + HOTKEY_ALTERNATE
        } else {
            base
        }
    }

    fn decode_id(id: i32) -> Option<HotkeyAction> {
        let offset = id.checked_sub(HOTKEY_ID_BASE)?;
        HotkeyAction::from_hotkey_id_offset(offset & !HOTKEY_ALTERNATE)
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

        let Some(next) = shortcut else {
            self.unregister_action(action);
            return true;
        };
        if !next.is_valid() {
            return false;
        }

        if self.shortcut_for(action) == Some(next) {
            return true;
        }
        let displaced = conflict_owner.filter(|&owner| {
            owner != action && self.shortcut_for(owner) == Some(next)
        });
        if let Some(owner) = displaced {
            self.unregister_action(owner);
        }

        let id = self.next_id(action);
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
            self.unregister_action(action);
            self.entries.push((action, id, next));
            return true;
        }

        // Only explicit swaps temporarily displace another action.
        if let Some(owner) = displaced {
            let oid = self.next_id(owner);
            // SAFETY: Restores displaced owner's shortcut after conflict failure.
            if unsafe {
                RegisterHotKey(
                    Some(hwnd),
                    oid,
                    Self::to_win32_mods(next.modifiers),
                    next.virtual_key,
                )
                .is_ok()
            } {
                self.entries.push((owner, oid, next));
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

/// Returns the process-wide lock-free key press feed populated by `KeyboardHookThread`
/// so typing-reactive lighting reuses the existing `WH_KEYBOARD_LL` hook without installing a second one.
pub fn shared_key_press_feed() -> &'static Arc<SharedKeyPressFeed> {
    static FEED: OnceLock<Arc<SharedKeyPressFeed>> = OnceLock::new();
    FEED.get_or_init(|| Arc::new(SharedKeyPressFeed::new()))
}

struct BacklightWake {
    monitor: Arc<crate::services::keyboard_activity::KeyboardActivityMonitor>,
    dimmed: Arc<AtomicBool>,
    pending: Arc<AtomicBool>,
}

/// Shared state read by the low-level `WH_KEYBOARD_LL` hook callback.
struct HookSharedState {
    backlight: OnceLock<BacklightWake>,
    track_idle: AtomicBool,
    hook_id: AtomicIsize,
    wake_hwnd: AtomicIsize,
    tx: SyncSender<TrayEvent>,
    coordinator: Arc<HotkeyCoordinator>,
    bindings: Mutex<PredatorShortcutBindings>,
    shortcuts: PredatorShortcutState<'static>,
    mode_key_down: AtomicBool,
    mode_down_ms: AtomicIsize,
    brightness_key_down: AtomicBool,
    brightness_down_ms: AtomicIsize,
}

impl HookSharedState {
    #[cfg(test)]
    fn new_with_deduplicator(
        tx: SyncSender<TrayEvent>,
        initial_bindings: PredatorShortcutBindings,
        dashboard: Option<&'static DashboardActivationDeduplicator>,
    ) -> Self {
        Self::new_with_coordinator(
            tx,
            initial_bindings,
            Arc::clone(shared_hotkey_coordinator()),
            dashboard,
            0,
        )
    }

    fn new_with_coordinator(
        tx: SyncSender<TrayEvent>,
        initial_bindings: PredatorShortcutBindings,
        coordinator: Arc<HotkeyCoordinator>,
        dashboard: Option<&'static DashboardActivationDeduplicator>,
        wake_hwnd: isize,
    ) -> Self {
        Self {
            hook_id: AtomicIsize::new(0),
            backlight: OnceLock::new(),
            track_idle: AtomicBool::new(false),
            wake_hwnd: AtomicIsize::new(wake_hwnd),
            tx,
            coordinator,
            bindings: Mutex::new(initial_bindings),
            shortcuts: PredatorShortcutState::new(dashboard),
            mode_key_down: AtomicBool::new(false),
            mode_down_ms: AtomicIsize::new(0),
            brightness_key_down: AtomicBool::new(false),
            brightness_down_ms: AtomicIsize::new(0),
        }
    }

    fn send_and_wake(&self, evt: TrayEvent) {
        if let Err(mpsc::TrySendError::Full(TrayEvent::ShortcutCaptured(_))) = self.tx.try_send(evt)
        {
            // A busy UI must not leave the recorder waiting for an event it never received.
            self.shortcuts.retry_capture();
        }
        post_tray_wake(self.wake_hwnd.load(Ordering::Acquire));
    }

    fn suppress_during_capture(&self, evt: &TrayEvent) -> bool {
        matches!(
            evt,
            TrayEvent::GlobalHotkey(_)
                | TrayEvent::PredatorChord(_)
                | TrayEvent::ModeKeyPressed
                | TrayEvent::BrightnessDelta(_)
        ) && self.shortcuts.is_capturing()
    }

    fn process_key_with_lighting(
        &self,
        feed: &SharedKeyPressFeed,
        vk: u32,
        scan: u32,
        flags: u32,
        down: bool,
    ) -> bool {
        let consumed = self.process_key(vk, scan, flags, down);
        let extended = flags & KBD_FLAG_EXTENDED != 0;
        // process_key rejects injected events. Consumed shortcuts have no Raw Input copy.
        if consumed {
            feed.push_consumed_hook_key(scan, extended, vk, !down);
        } else {
            feed.push_hook_key(scan, extended, vk, !down, flags & KBD_FLAG_INJECTED != 0);
        }
        consumed
    }

    fn process_key(&self, vk: u32, scan: u32, flags: u32, down: bool) -> bool {
        if (flags & KBD_FLAG_INJECTED) != 0 {
            return false;
        }
        let now = monotonic_ms();
        let extended = (flags & KBD_FLAG_EXTENDED) != 0;

        // Guard stale held flags across sleep/resume or missed key-up on chassis keys.
        if self.mode_key_down.load(Ordering::Relaxed)
            && now
                .checked_sub(self.mode_down_ms.load(Ordering::Relaxed) as i64)
                .is_none_or(|d| !(0..DEFAULT_MODE_COOLDOWN_MS).contains(&d))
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
                        self.send_and_wake(TrayEvent::BrightnessDelta(delta));
                    }
                } else if !down {
                    self.brightness_key_down.store(false, Ordering::Relaxed);
                }
                return true;
            }
            if is_chassis_mode_scan_code(scan) {
                if down {
                    let prev_down = self.mode_key_down.swap(true, Ordering::Relaxed);
                    self.mode_down_ms.store(now as isize, Ordering::Relaxed);
                    if !prev_down
                        && self
                            .coordinator
                            .try_accept_mode_key(HotkeyTransportSource::KeyboardHook, now)
                    {
                        self.send_and_wake(TrayEvent::ModeKeyPressed);
                    }
                } else {
                    self.mode_key_down.store(false, Ordering::Relaxed);
                }
                return true;
            }
        }

        let bindings = self.bindings.lock().ok().map(|g| *g).unwrap_or_default();
        let decision = self
            .shortcuts
            .transition(0, vk, scan, extended, down, now, Some(&bindings));
        if let Some(predator_chord) = decision.capture_predator {
            let alt = flags & LLKHF_ALTDOWN.0 != 0;
            let shortcut = KeyboardShortcut::captured(vk, predator_chord, alt, |key| {
                // SAFETY: Read-only query of modifier state on the hook thread.
                unsafe { GetAsyncKeyState(key) < 0 }
            });
            self.send_and_wake(TrayEvent::ShortcutCaptured(shortcut));
        }
        if let Some(action) = decision.action {
            self.send_and_wake(TrayEvent::PredatorChord(action));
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
                let extended = (kb.flags.0 & LLKHF_EXTENDED.0) != 0;
                let consumed = state.process_key_with_lighting(
                    shared_key_press_feed(),
                    kb.vkCode,
                    kb.scanCode,
                    kb.flags.0,
                    is_down,
                );
                if state.track_idle.load(Ordering::Acquire)
                    && let Some(wake) = state.backlight.get()
                    && wake
                        .monitor
                        .note_global_hook_transition(
                            kb.scanCode,
                            is_down,
                            kb.vkCode,
                            kb.flags.0,
                            consumed,
                            PredatorShortcutState::is_modifier(kb.vkCode, kb.scanCode, extended),
                        )
                        .published_built_in
                    && wake.dimmed.load(Ordering::Acquire)
                    && !wake.pending.swap(true, Ordering::AcqRel)
                {
                    post_tray_wake(state.wake_hwnd.load(Ordering::Acquire));
                }
                if consumed {
                    return LRESULT(1);
                }
            }
        }

        // SAFETY: Forwards unconsumed hook events cleanly to the next hook in chain.
        unsafe { CallNextHookEx(hhk, code, wparam, lparam) }
    }));
    // SAFETY: On caught panic, pass the event down the hook chain instead of dropping it.
    result.unwrap_or_else(|_| unsafe { CallNextHookEx(None, code, wparam, lparam) })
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
        Self::start_with_wake(tx, initial_bindings, 0)
    }

    pub fn start_with_wake(
        tx: SyncSender<TrayEvent>,
        initial_bindings: PredatorShortcutBindings,
        wake_hwnd: isize,
    ) -> Option<Self> {
        Self::start_inner(
            tx,
            initial_bindings,
            Arc::clone(shared_hotkey_coordinator()),
            Some(shared_dashboard_deduplicator()),
            wake_hwnd,
        )
    }

    pub fn start_with_deduplicator(
        tx: SyncSender<TrayEvent>,
        initial_bindings: PredatorShortcutBindings,
        dashboard: Option<&'static DashboardActivationDeduplicator>,
    ) -> Option<Self> {
        Self::start_inner(
            tx,
            initial_bindings,
            Arc::clone(shared_hotkey_coordinator()),
            dashboard,
            0,
        )
    }

    fn start_inner(
        tx: SyncSender<TrayEvent>,
        initial_bindings: PredatorShortcutBindings,
        coordinator: Arc<HotkeyCoordinator>,
        dashboard: Option<&'static DashboardActivationDeduplicator>,
        wake_hwnd: isize,
    ) -> Option<Self> {
        let state = Arc::new(HookSharedState::new_with_coordinator(
            tx,
            initial_bindings,
            coordinator,
            dashboard,
            wake_hwnd,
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
                    shared_key_press_feed().set_producer_present(true);
                    state_bg.hook_id.store(h.0 as isize, Ordering::Release);
                    shared_key_press_feed().set_active(true);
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
                shared_key_press_feed().set_active(false);
                if let Some(wake) = state_bg.backlight.get() {
                    wake.monitor.unregister_scan_hook();
                }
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

    pub fn bind_backlight(
        &self,
        monitor: Arc<crate::services::keyboard_activity::KeyboardActivityMonitor>,
        dimmed: Arc<AtomicBool>,
        pending: Arc<AtomicBool>,
    ) {
        self.state.backlight.get_or_init(|| {
            monitor.register_scan_hook();
            BacklightWake {
                monitor,
                dimmed,
                pending,
            }
        });
    }

    pub fn track_backlight_idle(&self, enabled: bool) {
        self.state.track_idle.store(enabled, Ordering::Release);
    }

    /// Returns a thread-safe callback that forwards built-in keyboard `WM_INPUT`
    /// transitions into `PredatorShortcutState` so Predator chords (e.g.
    /// `Predator + R` / `Predator + G`) continue working when PreySense is
    /// foreground and Windows skips `WH_KEYBOARD_LL`.
    pub fn built_in_transition_handler(&self) -> Arc<dyn Fn(isize, u32, u32, bool, bool) + Send + Sync> {
        let state = Arc::clone(&self.state);
        Arc::new(move |device, vk, scan, extended, down| {
            if device == 0 || state.hook_id.load(Ordering::Acquire) == 0 {
                return;
            }
            let bindings = state.bindings.lock().ok().map(|g| *g).unwrap_or_default();
            let decision = state.shortcuts.transition(
                device,
                vk,
                scan,
                extended,
                down,
                monotonic_ms(),
                Some(&bindings),
            );
            if let Some(action) = decision.action {
                state.send_and_wake(TrayEvent::PredatorChord(action));
            }
        })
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
        self.state.shortcuts.set_capture(Some(predator_chord));
        true
    }

    pub fn end_capture(&self) {
        self.state.shortcuts.set_capture(None);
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

/// Thread-safe callback receiving Raw Input messages forwarded from the tray message window.
pub type RawInputMessageHandler = Arc<dyn Fn(u32, isize) -> bool + Send + Sync>;

struct TrayThunk {
    tx: SyncSender<TrayEvent>,
    taskbar_created_msg: u32,
    locale: Locale,
    is_light_theme: bool,
    nid: NOTIFYICONDATAW,
    icon_added: bool,
    raw_input_handler: Option<RawInputMessageHandler>,
    system_events: Option<std::rc::Rc<SystemEventSink>>,
}

/// Adds the shell icon, or adopts it when the shell still holds it. Explorer also
/// rebroadcasts `TaskbarCreated` on DPI and taskbar changes without dropping icons.
fn register_tray_icon(nid: &mut NOTIFYICONDATAW) -> bool {
    nid.Anonymous.uVersion = 0;
    // SAFETY: `nid` is fully populated with valid `cbSize` and live HWND/HICON.
    let registered = unsafe {
        Shell_NotifyIconW(NIM_ADD, nid).as_bool() || Shell_NotifyIconW(NIM_MODIFY, nid).as_bool()
    };
    if registered {
        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: Requests `NOTIFYICON_VERSION_4` callbacks on the registered icon.
        let _ = unsafe { Shell_NotifyIconW(NIM_SETVERSION, nid) };
    }
    registered
}

impl TrayThunk {
    fn add_tray_icon(&mut self) {
        self.icon_added = register_tray_icon(&mut self.nid);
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
                            std::ptr::copy_nonoverlapping(
                                bgra.as_ptr(),
                                bits.cast::<u8>(),
                                byte_len,
                            );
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
        // End the `&mut TrayThunk` borrow, zero `GWLP_USERDATA`, and reclaim ownership
        // before `Shell_NotifyIconW` can re-enter this window procedure.
        let _ = thunk;
        // SAFETY: Zeroes pointer before `Box::from_raw` and IPC to prevent re-entrant aliasing or double-free.
        let mut owned = unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            Box::from_raw(raw)
        };
        owned.remove_tray_icon();
        drop(owned);
        // SAFETY: Forward final destroy message after releasing owned thunk.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // `HWND_MESSAGE` windows never receive the broadcast; the system notification
    // window forwards it here so the icon is re-added on the thunk that owns it.
    if thunk.taskbar_created_msg != 0 && msg == thunk.taskbar_created_msg {
        // Snapshot fields and end `&mut TrayThunk` before `Shell_NotifyIconW` IPC.
        let mut nid = thunk.nid;
        let tx = thunk.tx.clone();
        let sink = thunk.system_events.clone();
        let _ = thunk;
        let added = register_tray_icon(&mut nid);
        // SAFETY: Re-read `GWLP_USERDATA` in case re-entrant `WM_NCDESTROY` freed it during IPC.
        let current = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut TrayThunk;
        if !current.is_null() {
            // SAFETY: `current` is still live and no other reference exists in this frame.
            let thunk = unsafe { &mut *current };
            thunk.icon_added = added;
            if added {
                thunk.nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            }
        }
        match sink {
            Some(sink) => sink.on_taskbar_created(),
            None => {
                let _ = tx.try_send(TrayEvent::TaskbarCreated);
            }
        }
        return LRESULT(0);
    }

    match msg {
        WM_TRAY_WAKE => LRESULT(0),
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
        WM_INPUT | WM_INPUT_DEVICE_CHANGE => {
            // Clone Arc and drop `&mut TrayThunk` borrow before invoking callback so
            // any re-entrant window message cannot violate aliasing rules.
            let handler = thunk.raw_input_handler.clone();
            let _ = thunk;
            if let Some(cb) = handler {
                let _ = catch_unwind(AssertUnwindSafe(|| cb(msg, lparam.0)));
            }
            // SAFETY: Forward Raw Input messages to default window procedure as required by Win32.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_POWERBROADCAST => {
            // Shares deduplication with the top-level notification window.
            if let Some(sink) = thunk.system_events.as_ref() {
                // SAFETY: Win32 supplies a valid `POWERBROADCAST_SETTING` for setting changes.
                unsafe { sink.handle_power_broadcast(wparam, lparam) };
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
            if let Some(a) = GlobalHotkeyRegistry::decode_id(id) {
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
    system_events: Option<SystemEventWatcher>,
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
            raw_input_handler: None,
            system_events: None,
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
            if taskbar_created_msg != 0 {
                let _ = ChangeWindowMessageFilterEx(hwnd, taskbar_created_msg, MSGFLT_ALLOW, None);
            }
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

        // Power source, suspend/resume, display, and `TaskbarCreated` notifications arrive
        // on a hidden top-level window, because `HWND_MESSAGE` windows miss broadcasts.
        let system_events = SystemEventWatcher::attach(hwnd, tx.clone());
        // SAFETY: `hwnd` is live and its `TrayThunk` is owned by this thread.
        unsafe {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayThunk;
            if !ptr.is_null() {
                (*ptr).system_events = Some(std::rc::Rc::clone(system_events.sink()));
            }
        }

        let d3d11_retain = if config.retain_d3d11_module {
            D3d11ModuleRetain::try_load()
        } else {
            None
        };
        let keyboard_hook = if config.install_keyboard_hook {
            KeyboardHookThread::start_with_wake(
                tx.clone(),
                config.predator_bindings,
                hwnd.0 as isize,
            )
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
            system_events: Some(system_events),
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

    pub fn is_icon_added(&self) -> bool {
        // SAFETY: `self.hwnd` owns its `TrayThunk` while `self` is alive.
        let ptr = unsafe { GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) } as *const TrayThunk;
        if ptr.is_null() {
            return false;
        }
        // SAFETY: Non-null `GWLP_USERDATA` points to the live `TrayThunk`.
        unsafe { (*ptr).icon_added }
    }

    /// Retries `Shell_NotifyIconW` registration when the initial shell call
    /// failed (e.g. Explorer busy during logon or update restart).
    pub fn retry_add_icon(&self) -> bool {
        let mut nid = {
            // SAFETY: Reads `TrayThunk` pointer owned by `self.hwnd`.
            let ptr = unsafe { GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) } as *const TrayThunk;
            if ptr.is_null() {
                return false;
            }
            // SAFETY: Non-null `GWLP_USERDATA` points to the live `TrayThunk`.
            unsafe { (*ptr).nid }
        };
        let added = register_tray_icon(&mut nid);
        // SAFETY: Re-reads `GWLP_USERDATA` after IPC in case `WM_NCDESTROY` freed it.
        let current = unsafe { GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) } as *mut TrayThunk;
        if !current.is_null() {
            // SAFETY: `current` is live and unaliased in this scope.
            unsafe {
                (*current).icon_added = added;
                if added {
                    (*current).nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                }
            }
        }
        added
    }

    pub fn event_sender(&self) -> SyncSender<TrayEvent> {
        self.tx.clone()
    }

    pub fn wake_handle_raw(&self) -> isize {
        self.hwnd.0 as isize
    }

    pub fn drain_events(&self) -> Vec<TrayEvent> {
        let mut out = Vec::new();
        while let Ok(evt) = self.rx.try_recv() {
            // Include actions from HID, WMI and WM_HOTKEY in the hook's capture window.
            if self
                .keyboard_hook
                .as_ref()
                .is_some_and(|hook| hook.state.suppress_during_capture(&evt))
            {
                continue;
            }
            out.push(evt);
        }
        if let Some(watcher) = self.system_events.as_ref() {
            watcher.sink().finish_drain(&mut out);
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

    /// Installs or clears the Raw Input message callback (`WM_INPUT` / `WM_INPUT_DEVICE_CHANGE`)
    /// on the hidden tray message window.
    pub fn set_raw_input_handler(&mut self, handler: Option<RawInputMessageHandler>) {
        if !self.hwnd.is_invalid() {
            // SAFETY: Single-threaded UI owner updates live `TrayThunk` handler slot.
            unsafe {
                let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut TrayThunk;
                if !ptr.is_null() {
                    (*ptr).raw_input_handler = handler;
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
        // Release system notifications while the tray wake target is still live.
        self.system_events = None;
        if let Some(h) = self.hid_notify.take()
            && !h.is_invalid()
        {
            // SAFETY: Unregisters previously acquired device interface notification handle.
            unsafe {
                let _ = UnregisterDeviceNotification(h);
            }
        }
        if !self.hwnd.is_invalid() {
            // SAFETY: Clear callback before destroying owned tray window.
            unsafe {
                let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut TrayThunk;
                if !ptr.is_null() {
                    (*ptr).raw_input_handler = None;
                }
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
    #[ignore = "temporarily registers Ctrl+P and Alt+P on the interactive desktop"]
    fn hotkey_win32_alt_p_replacement_preserves_ctrl_p_on_conflict_and_dispatches() {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_HOTKEY};

        let mut host = TrayHost::create(TrayHostConfig::default()).unwrap();
        let mut other = GlobalHotkeyRegistry::new(
            host.system_events.as_ref().unwrap().window_hwnd().unwrap(),
        );
        let action = HotkeyAction::Dashboard;
        let ctrl = KeyboardShortcut::parse("Ctrl+P").unwrap();
        let alt = KeyboardShortcut::parse("Alt+P").unwrap();
        assert!(host.hotkeys.try_set(action, Some(ctrl), None));
        assert!(other.try_set(HotkeyAction::Games, Some(alt), None));
        assert!(!host.hotkeys.try_set(action, Some(alt), None));
        assert_eq!(host.hotkeys.shortcut_for(action), Some(ctrl));
        assert!(!other.try_set(HotkeyAction::Overlay, Some(ctrl), None));
        other.unregister_all();
        for key in [alt, ctrl] {
            assert!(host.hotkeys.try_set(action, Some(key), None));
            let &[(owner, id, registered)] = host.hotkeys.entries.as_slice() else {
                panic!("expected a single registration");
            };
            assert_eq!((owner, registered), (action, key));
            let payload = (key.virtual_key << 16) | key.modifiers;
            // SAFETY: Dispatch to our own tray window without injecting physical input.
            unsafe {
                SendMessageW(
                    host.hwnd(),
                    WM_HOTKEY,
                    Some(WPARAM(id as usize)),
                    Some(LPARAM(payload as isize)),
                )
            };
            assert!(host.drain_events().contains(&TrayEvent::GlobalHotkey(action)));
        }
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
    fn tray_host_delivers_system_events_from_broadcast_window() {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
            IsWindow, PBT_POWERSETTINGCHANGE, SendMessageW, WM_DISPLAYCHANGE,
        };

        let host = TrayHost::create(TrayHostConfig {
            tooltip: "PreySense Test".to_string(),
            ..Default::default()
        })
        .expect("TrayHost must be created");
        let events_hwnd = host
            .system_events
            .as_ref()
            .and_then(SystemEventWatcher::window_hwnd)
            .expect("system notification window");
        assert_ne!(events_hwnd, host.hwnd());
        host.drain_events();

        let send = |hwnd: HWND, msg: u32, wparam: u32| {
            // SAFETY: Both windows live on this thread and no payload is passed.
            unsafe { SendMessageW(hwnd, msg, Some(WPARAM(wparam as usize)), Some(LPARAM(0))) };
        };
        // Normalize to display-on so a screen-off test machine still treats the
        // automatic resume below as attended.
        #[repr(C)]
        struct DisplayStatus {
            guid: GUID,
            len: u32,
            value: u32,
        }
        let display_on = DisplayStatus {
            guid: GUID_SESSION_DISPLAY_STATUS,
            len: 4,
            value: 1,
        };
        // SAFETY: `display_on` matches `POWERBROADCAST_SETTING` and outlives the call.
        unsafe {
            SendMessageW(
                events_hwnd,
                WM_POWERBROADCAST,
                Some(WPARAM(PBT_POWERSETTINGCHANGE as usize)),
                Some(LPARAM((&display_on as *const DisplayStatus) as isize)),
            )
        };
        host.drain_events();
        send(events_hwnd, WM_DISPLAYCHANGE, 32);
        send(events_hwnd, WM_DISPLAYCHANGE, 32);
        send(events_hwnd, WM_POWERBROADCAST, PBT_APMSUSPEND);
        send(host.hwnd(), WM_POWERBROADCAST, PBT_APMSUSPEND);
        send(events_hwnd, WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC);
        send(events_hwnd, WM_POWERBROADCAST, PBT_APMRESUMESUSPEND);
        let events: Vec<_> = host
            .drain_events()
            .into_iter()
            .filter(|evt| !matches!(evt, TrayEvent::DisplaySessionStatus(_)))
            .collect();
        assert_eq!(
            events,
            vec![
                TrayEvent::DisplayChanged,
                TrayEvent::PowerEvent(SessionPowerEvent::Suspend),
                TrayEvent::PowerEvent(SessionPowerEvent::ResumeAutomatic),
            ]
        );

        send(events_hwnd, WM_DISPLAYCHANGE, 32);
        assert!(host.drain_events().contains(&TrayEvent::DisplayChanged));

        drop(host);
        // SAFETY: Querying window liveness has no preconditions.
        assert!(!unsafe { IsWindow(Some(events_hwnd)) }.as_bool());
    }

    #[test]
    fn taskbar_created_broadcast_re_adds_tray_icon_once() {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::SendMessageW;

        let host = TrayHost::create(TrayHostConfig {
            tooltip: "PreySense Test".to_string(),
            ..Default::default()
        })
        .expect("TrayHost must be created");
        let events_hwnd = host
            .system_events
            .as_ref()
            .and_then(SystemEventWatcher::window_hwnd)
            .expect("system notification window");
        let msg = host.taskbar_created_msg();
        assert_ne!(msg, 0);
        let send = |hwnd: HWND| {
            // SAFETY: Both windows live on this thread and no payload is passed.
            unsafe { SendMessageW(hwnd, msg, Some(WPARAM(0)), Some(LPARAM(0))) };
        };
        let taskbar_events = |host: &TrayHost| {
            host.drain_events()
                .into_iter()
                .filter(|evt| *evt == TrayEvent::TaskbarCreated)
                .count()
        };
        let shell_available = host.is_tray_icon_active();
        host.drain_events();

        // Explorer restarts without our icon. Each broadcast reaches both the system
        // window and, if ever top-level, the tray window; one event must result.
        if shell_available {
            // SAFETY: Reads the live thunk's icon data on its owning thread.
            let nid = unsafe {
                (*(GetWindowLongPtrW(host.hwnd(), GWLP_USERDATA) as *const TrayThunk)).nid
            };
            // SAFETY: `nid` identifies the icon this host registered.
            assert!(unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) }.as_bool());
        }
        send(events_hwnd);
        send(host.hwnd());
        send(events_hwnd);
        assert_eq!(taskbar_events(&host), 1);
        assert_eq!(host.is_tray_icon_active(), shell_available);

        // DPI and taskbar changes rebroadcast while the icon still exists.
        send(events_hwnd);
        assert_eq!(taskbar_events(&host), 1);
        assert_eq!(host.is_tray_icon_active(), shell_available);
        drop(host);
    }

    #[test]
    fn predator_chord_lights_both_cells_in_reactive_frame() {
        use preysense_lighting::{
            EffectRegistry, KeyMap, PreySenseKeyPressSource, UnifiedLightingEngine,
        };

        let (tx, _rx) = mpsc::sync_channel(4);
        let hook =
            HookSharedState::new_with_deduplicator(tx, PredatorShortcutBindings::default(), None);
        let feed = Arc::new(SharedKeyPressFeed::new());
        feed.set_active(true);
        feed.set_raw_input_registered(true);
        let mut engine = UnifiedLightingEngine::new();
        engine.set_key_source_factory(PreySenseKeyPressSource::lazy_factory(Some(Arc::clone(
            &feed,
        ))));
        engine.set_effect(EffectRegistry::create("reactive").unwrap());
        engine.settings_mut().auto_color = true;
        engine.start();
        engine.step_once(0.01);
        let cells = ["Predator", "G"].map(|label| KeyMap::find(label).unwrap().cell);
        let resting = cells.map(|cell| engine.latest_frame().get(cell));
        for down in [true, false] {
            hook.process_key_with_lighting(&feed, 0xff, 0x75, KBD_FLAG_EXTENDED, down);
            hook.process_key_with_lighting(&feed, 0x47, 0x22, 0, down);
        }
        engine.step_once(0.01);
        for (cell, before) in cells.into_iter().zip(resting) {
            assert_ne!(engine.latest_frame().get(cell), before, "cell {cell}");
        }
    }

    #[test]
    fn consumed_predator_shortcuts_reach_typing_effects_once_with_raw_input() {
        use preysense_lighting::{key_hook::KeyPressDecoder, layouts::KeyMap};
        let (tx, rx) = mpsc::sync_channel(16);
        let hook =
            HookSharedState::new_with_deduplicator(tx, PredatorShortcutBindings::default(), None);
        let feed = SharedKeyPressFeed::new();
        feed.set_active(true);
        feed.set_raw_input_registered(true);
        feed.begin_consumer();
        let key =
            |vk, scan, flags, down| hook.process_key_with_lighting(&feed, vk, scan, flags, down);
        let mut decoder = KeyPressDecoder::new();
        let mut cells = Vec::new();
        let predator = KeyMap::find("Predator").unwrap().cell;
        assert!(key(0, 0x75, KBD_FLAG_EXTENDED, true));
        feed.drain_into(&mut decoder, &mut cells);
        assert_eq!(cells, [predator]);
        cells.clear();
        assert!(key(0, 0x75, KBD_FLAG_EXTENDED, false));
        assert_eq!(
            rx.try_recv().unwrap(),
            TrayEvent::PredatorChord(HotkeyAction::Dashboard)
        );
        for (vk, scan, label, action) in [
            (b'G', 0x22, "G", HotkeyAction::Games),
            (b'R', 0x13, "R", HotkeyAction::Overlay),
            (b'1', 0x02, "1", HotkeyAction::Eco),
            (b'2', 0x03, "2", HotkeyAction::Quiet),
            (b'3', 0x04, "3", HotkeyAction::Balanced),
            (b'4', 0x05, "4", HotkeyAction::Performance),
            (b'5', 0x06, "5", HotkeyAction::Turbo),
            (b'X', 0x2d, "X", HotkeyAction::Games),
        ] {
            if vk == b'X' {
                hook.bindings.lock().unwrap().games = vk.into();
            }
            assert!(key(0xff, 0x75, KBD_FLAG_EXTENDED, true));
            for down in [true, true, false] {
                assert!(key(vk.into(), scan, 0, down));
            }
            assert!(key(0xff, 0x75, KBD_FLAG_EXTENDED, false));
            assert_eq!(rx.try_recv().unwrap(), TrayEvent::PredatorChord(action));
            assert!(rx.try_recv().is_err());
            feed.drain_into(&mut decoder, &mut cells);
            assert_eq!(cells, [predator, KeyMap::find(label).unwrap().cell]);
            cells.clear();
        }
        assert!(!key(
            0xff,
            0x75,
            KBD_FLAG_EXTENDED | KBD_FLAG_INJECTED,
            true
        ));
        assert!(!key(0x47, 0x22, 0, true));
        assert!(!key(0x47, 0x22, 0, false));
        feed.drain_into(&mut decoder, &mut cells);
        assert!(cells.is_empty());
        assert!(feed.push_raw_key(0x22, false, 0x47, false));
        feed.drain_into(&mut decoder, &mut cells);
        assert_eq!(cells, [KeyMap::find("G").unwrap().cell]);
    }

    #[test]
    fn hotkey_capture_mutes_actions_until_acknowledged_and_retries_a_full_queue() {
        let (tx, rx) = mpsc::sync_channel(1);
        tx.try_send(TrayEvent::ShowDashboard).unwrap();
        let hook =
            HookSharedState::new_with_deduplicator(tx, PredatorShortcutBindings::default(), None);
        hook.shortcuts.set_capture(Some(true));
        assert!(hook.process_key(0xff, 0x75, KBD_FLAG_EXTENDED, true));
        assert!(hook.process_key(0x47, 0x22, 0, true));
        assert!(hook.process_key(0x47, 0x22, 0, false));
        assert_eq!(rx.try_recv().unwrap(), TrayEvent::ShowDashboard);
        assert!(hook.process_key(0x47, 0x22, 0, true));
        let capture = rx.try_recv().unwrap();
        assert!(matches!(capture, TrayEvent::ShortcutCaptured(_)));
        assert!(!hook.suppress_during_capture(&capture));
        assert!(!hook.suppress_during_capture(&TrayEvent::QuitRequested));
        assert!(hook.process_key(0x52, 0x13, 0, true));
        assert!(rx.try_recv().is_err());
        let actions = [
            TrayEvent::GlobalHotkey(HotkeyAction::Games),
            TrayEvent::PredatorChord(HotkeyAction::Dashboard),
            TrayEvent::ModeKeyPressed,
            TrayEvent::BrightnessDelta(1),
        ];
        assert!(actions.iter().all(|evt| hook.suppress_during_capture(evt)));
        hook.shortcuts.set_capture(None);
        assert!(actions.iter().all(|evt| !hook.suppress_during_capture(evt)));
    }

    #[test]
    fn hotkey_alt_p_uses_the_alt_context_of_the_recorded_press() {
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        let hook =
            HookSharedState::new_with_deduplicator(tx, PredatorShortcutBindings::default(), None);
        hook.shortcuts.set_capture(Some(false));
        assert!(!hook.process_key(0xa4, 0x38, 0, true));
        assert!(hook.process_key(0x50, 0x19, 0x20, true));
        assert!(matches!(
            rx.try_recv(),
            Ok(TrayEvent::ShortcutCaptured(key))
                if key.virtual_key == 0x50 && key.modifiers & CAP_ALT != 0
        ));
    }

    #[test]
    fn hotkey_capture_passes_modifiers_and_owns_the_recorded_press() {
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        let hook =
            HookSharedState::new_with_deduplicator(tx, PredatorShortcutBindings::default(), None);
        hook.shortcuts.set_capture(Some(false));
        // Suppressing Ctrl here prevents Windows from reporting it on the next key.
        assert!(!hook.process_key(0xa2, 0x1d, 0, true));
        assert!(!hook.process_key(0xa2, 0x1d, 0, false));
        hook.shortcuts.set_capture(Some(true));
        assert!(hook.process_key(0xff, 0x75, KBD_FLAG_EXTENDED, true));
        assert!(hook.process_key(0x47, 0x22, 0, true));
        assert_eq!(
            rx.try_recv().unwrap(),
            TrayEvent::ShortcutCaptured(KeyboardShortcut {
                modifiers: 0,
                virtual_key: 0x47,
            })
        );
        assert!(hook.process_key(0x47, 0x22, 0, true));
        assert!(hook.process_key(0x47, 0x22, 0, false));
        assert!(hook.process_key(0xff, 0x75, KBD_FLAG_EXTENDED, false));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn hook_predator_tap_and_chord_with_vk_ff_and_00_work_and_ignore_injected() {
        static TEST_DEDUP_PRED: OnceLock<DashboardActivationDeduplicator> = OnceLock::new();
        let dedup = TEST_DEDUP_PRED.get_or_init(DashboardActivationDeduplicator::default);
        let (tx, rx) = mpsc::sync_channel(8);
        let hook = HookSharedState::new_with_deduplicator(
            tx,
            PredatorShortcutBindings::default(),
            Some(dedup),
        );
        // Physical Predator key tap (E0 75, vk=0xFF) emits PredatorChord(Dashboard) on release.
        assert!(hook.process_key(0xFF, 0x75, KBD_FLAG_EXTENDED, true));
        assert!(rx.try_recv().is_err());
        assert!(hook.process_key(0xFF, 0x75, KBD_FLAG_EXTENDED, false));
        assert_eq!(
            rx.try_recv().ok(),
            Some(TrayEvent::PredatorChord(HotkeyAction::Dashboard))
        );

        // Predator + G chord emits Games and suppresses tap ShowDashboard.
        assert!(hook.process_key(0x00, 0x75, KBD_FLAG_EXTENDED, true));
        assert!(hook.process_key(b'G' as u32, 0x22, 0, true));
        assert_eq!(
            rx.try_recv().ok(),
            Some(TrayEvent::PredatorChord(HotkeyAction::Games))
        );
        assert!(hook.process_key(b'G' as u32, 0x22, 0, false));
        assert!(hook.process_key(0x00, 0x75, KBD_FLAG_EXTENDED, false));
        assert!(rx.try_recv().is_err());

        // Injected E0 75 must be ignored.
        assert!(!hook.process_key(0xFF, 0x75, KBD_FLAG_EXTENDED | KBD_FLAG_INJECTED, true));
        assert!(rx.try_recv().is_err());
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

        // Verify a standalone keyboard Predator tap emits PredatorChord(Dashboard) and suppresses trailing HID.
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
        assert_eq!(
            rx.try_recv().ok(),
            Some(TrayEvent::PredatorChord(HotkeyAction::Dashboard))
        );
        assert!(!dedup.try_activate_hid(monotonic_ms()));
    }

    #[test]
    fn shared_dashboard_deduplicator_returns_stable_singleton() {
        let a = shared_dashboard_deduplicator();
        let b = shared_dashboard_deduplicator();
        assert!(core::ptr::eq(a, b));
    }
}
