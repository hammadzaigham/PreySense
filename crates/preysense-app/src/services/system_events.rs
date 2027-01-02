//! Event-driven system notifications (AC/DC power source, suspend/resume, display changes,
//! and Explorer's `TaskbarCreated` restart broadcast).
//!
//! Message-only windows (`HWND_MESSAGE`) never receive broadcast messages, so this
//! module owns a hidden top-level window on the tray host thread. Every notification
//! is decoded on that thread and queued without blocking or polling.

use std::cell::RefCell;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::{Arc, Mutex, Once, Weak};
use std::sync::mpsc::{SyncSender, TrySendError};

use preysense_config::logger::BoundedFileLogger;
use preysense_contracts::PowerSourceKind;
use preysense_platform::power::{OwnedPowerSettingNotification, read_system_power_source};
use preysense_platform::windows::Win32::Devices::Display::{
    GUID_DEVINTERFACE_DISPLAY_ADAPTER, GUID_DEVINTERFACE_MONITOR,
};
use preysense_platform::windows::Win32::Foundation::{FreeLibrary, HANDLE, HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use preysense_platform::windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use preysense_platform::windows::Win32::System::Power::{
    HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterSuspendResumeNotification,
    UnregisterSuspendResumeNotification,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, ChangeWindowMessageFilterEx, CreateWindowExW, DBT_DEVICEARRIVAL,
    DBT_DEVICEREMOVECOMPLETE, DBT_DEVTYP_DEVICEINTERFACE, DEV_BROADCAST_DEVICEINTERFACE_W,
    DEV_BROADCAST_HDR, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetWindowLongPtrW, HDEVNOTIFY, MSGFLT_ALLOW, PBT_APMPOWERSTATUSCHANGE, PBT_POWERSETTINGCHANGE,
    RegisterClassExW, RegisterDeviceNotificationW, RegisterWindowMessageW, SendMessageW,
    SetWindowLongPtrW, UnregisterDeviceNotification, WM_CLOSE, WM_DEVICECHANGE, WM_DISPLAYCHANGE,
    WM_ENDSESSION, WM_NCCREATE, WM_NCDESTROY, WM_POWERBROADCAST, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use preysense_platform::windows_core::{GUID, HSTRING, PCWSTR};

use crate::tray_host::{GUID_SESSION_DISPLAY_STATUS, SessionPowerEvent, TrayEvent, post_tray_wake};

/// `GUID_ACDC_POWER_SOURCE` (`5D3E9A59-E9D5-4B00-A6BD-FF34FF516548`).
pub const GUID_ACDC_POWER_SOURCE: GUID = GUID::from_u128(0x5d3e9a59_e9d5_4b00_a6bd_ff34ff516548);
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WTS_SESSION_UNLOCK: usize = 0x8;
const NOTIFY_FOR_THIS_SESSION: u32 = 0;

const SYSTEM_EVENTS_CLASS_NAME: &str = "PreySense.SystemEventsWindow";
/// Upper bound for notifications held back while the tray channel is full.
const OVERFLOW_CAPACITY: usize = 16;

static REGISTER_SYSTEM_EVENTS_CLASS: Once = Once::new();
static SYSTEM_EVENTS_LOGGER: Mutex<Option<Weak<BoundedFileLogger>>> = Mutex::new(None);

/// Installs a weak reference to the active app logger for notification registration warnings.
pub(crate) fn install_logger(logger: Arc<BoundedFileLogger>) {
    if let Ok(mut slot) = SYSTEM_EVENTS_LOGGER.lock() {
        *slot = Some(Arc::downgrade(&logger));
    }
}

fn log_warn(msg: &str) {
    let logger = SYSTEM_EVENTS_LOGGER
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().and_then(Weak::upgrade));
    if let Some(logger) = logger {
        logger.warn(msg);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PowerCycle {
    Initial,
    Suspended,
    /// An automatic resume arrived with the display off. The consumer stays suspended
    /// until the display turns on or an interactive resume arrives.
    BackgroundWake,
    Resumed,
}

#[derive(Debug)]
struct EventState {
    cycle: PowerCycle,
    /// Last power source reported to the consumer.
    power_source: PowerSourceKind,
    display_session: Option<i32>,
    display_off: bool,
    power_status_pending: bool,
    display_pending: bool,
    taskbar_pending: bool,
    session_unlock_pending: bool,
    quit_requested: bool,
    overflow: Vec<TrayEvent>,
    window_alive: bool,
}

impl EventState {
    fn holds_resume(&self) -> bool {
        matches!(
            self.cycle,
            PowerCycle::Suspended | PowerCycle::BackgroundWake
        )
    }
}

/// Deduplicating, non-blocking producer of system [`TrayEvent`]s for one tray host.
pub(crate) struct SystemEventSink {
    tx: SyncSender<TrayEvent>,
    wake_hwnd: isize,
    taskbar_created_msg: u32,
    read_source: Box<dyn Fn() -> PowerSourceKind>,
    state: RefCell<EventState>,
}

impl core::fmt::Debug for SystemEventSink {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SystemEventSink")
            .field("wake_hwnd", &self.wake_hwnd)
            .field("taskbar_created_msg", &self.taskbar_created_msg)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl SystemEventSink {
    fn new(
        tx: SyncSender<TrayEvent>,
        wake_hwnd: isize,
        read_source: Box<dyn Fn() -> PowerSourceKind>,
    ) -> Self {
        let power_source = read_source();
        let name = HSTRING::from("TaskbarCreated");
        // SAFETY: Registers/retrieves the shell's dynamic `TaskbarCreated` message ID.
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(&name) };
        Self {
            tx,
            wake_hwnd,
            taskbar_created_msg,
            read_source,
            state: RefCell::new(EventState {
                cycle: PowerCycle::Initial,
                power_source,
                display_session: None,
                display_off: false,
                power_status_pending: false,
                display_pending: false,
                taskbar_pending: false,
                session_unlock_pending: false,
                quit_requested: false,
                overflow: Vec::new(),
                window_alive: false,
            }),
        }
    }

    /// Decodes one `WM_POWERBROADCAST` message.
    ///
    /// # Safety
    /// When `wparam` is `PBT_POWERSETTINGCHANGE`, a non-null `lparam` must point to a
    /// valid `POWERBROADCAST_SETTING` followed by `DataLength` payload bytes.
    pub(crate) unsafe fn handle_power_broadcast(&self, wparam: WPARAM, lparam: LPARAM) {
        if let Some(event) = SessionPowerEvent::from_wparam(wparam.0) {
            self.on_session_power(event);
            return;
        }
        match wparam.0 as u32 {
            PBT_APMPOWERSTATUSCHANGE => self.on_power_status(),
            PBT_POWERSETTINGCHANGE => {
                // SAFETY: Guaranteed by the caller for `PBT_POWERSETTINGCHANGE`.
                if let Some((setting, value)) = unsafe { read_power_setting(lparam) } {
                    self.on_power_setting(setting, value);
                }
            }
            _ => {}
        }
    }

    fn on_session_power(&self, event: SessionPowerEvent) {
        {
            let mut state = self.state.borrow_mut();
            // Windows pairs automatic and interactive resumes within one cycle, and the
            // Modern Standby registration can repeat a broadcast. Deliver one transition
            // per direction; the opposite transition rearms the cycle.
            if event == SessionPowerEvent::Suspend {
                let consumer_suspended = state.holds_resume();
                state.cycle = PowerCycle::Suspended;
                if !consumer_suspended {
                    self.enqueue(&mut state, TrayEvent::PowerEvent(event));
                }
                return;
            }
            let deliver = match state.cycle {
                PowerCycle::Resumed => false,
                PowerCycle::BackgroundWake => event != SessionPowerEvent::ResumeAutomatic,
                // Unattended maintenance wakes must not wake the GPU or light the keyboard.
                PowerCycle::Initial | PowerCycle::Suspended => {
                    if event == SessionPowerEvent::ResumeAutomatic && state.display_off {
                        state.cycle = PowerCycle::BackgroundWake;
                    }
                    state.cycle != PowerCycle::BackgroundWake
                }
            };
            if !deliver {
                return;
            }
            state.cycle = PowerCycle::Resumed;
            self.enqueue(&mut state, TrayEvent::PowerEvent(event));
        }
        // The power source may have changed while the system slept.
        self.on_power_status();
    }

    /// Handles `WM_ENDSESSION`. Shutdown work runs on the consumer, never in the
    /// window procedure.
    pub(crate) fn on_end_session(&self, ending: bool) {
        let mut state = self.state.borrow_mut();
        if !ending || state.quit_requested {
            return;
        }
        state.quit_requested = true;
        self.enqueue(&mut state, TrayEvent::QuitRequested);
    }

    fn on_power_status(&self) {
        // Sample the same source the consumer reads. `PBT_APMPOWERSTATUSCHANGE` also
        // fires on battery-level changes, so only AC/battery transitions are reported.
        let mut state = self.state.borrow_mut();
        // A suspended consumer must not reconcile power modes. The last reported
        // source is kept, so the resume sample reports any change made meanwhile.
        if state.holds_resume() {
            return;
        }
        let source = (self.read_source)();
        if source == PowerSourceKind::Unknown || source == state.power_source {
            return;
        }
        state.power_source = source;
        if !state.power_status_pending {
            state.power_status_pending = true;
            self.enqueue(&mut state, TrayEvent::PowerStatusChanged);
        }
    }

    fn on_power_setting(&self, setting: GUID, value: u32) {
        if setting == GUID_SESSION_DISPLAY_STATUS {
            let status = value as i32;
            {
                let mut state = self.state.borrow_mut();
                if state.display_session == Some(status) {
                    return;
                }
                state.display_session = Some(status);
                // Dimmed (2) leaves the off/on state unchanged.
                match status {
                    0 => state.display_off = true,
                    1 => state.display_off = false,
                    _ => {}
                }
                self.enqueue(&mut state, TrayEvent::DisplaySessionStatus(status));
                if status != 1 || state.cycle != PowerCycle::BackgroundWake {
                    return;
                }
                state.cycle = PowerCycle::Resumed;
                self.enqueue(
                    &mut state,
                    TrayEvent::PowerEvent(SessionPowerEvent::ResumeAutomatic),
                );
            }
            self.on_power_status();
        } else if setting == GUID_ACDC_POWER_SOURCE {
            self.on_power_status();
        }
    }

    /// Handles `WM_WTSSESSION_CHANGE`. Delivers `SessionUnlocked` once per unlock
    /// transition so lighting idle state and EC keyboard effects recover after sign-in.
    pub(crate) fn on_session_change(&self, event: usize) {
        if event != WTS_SESSION_UNLOCK {
            return;
        }
        let mut state = self.state.borrow_mut();
        if state.holds_resume() || state.session_unlock_pending {
            return;
        }
        state.session_unlock_pending = true;
        self.enqueue(&mut state, TrayEvent::SessionUnlocked);
    }

    fn on_display_change(&self) {
        let mut state = self.state.borrow_mut();
        if state.display_pending {
            return;
        }
        state.display_pending = true;
        self.enqueue(&mut state, TrayEvent::DisplayChanged);
    }

    /// Reports that the tray icon was re-registered after a `TaskbarCreated` broadcast.
    /// Repeated broadcasts before the next drain coalesce into one event.
    pub(crate) fn on_taskbar_created(&self) {
        let mut state = self.state.borrow_mut();
        if state.taskbar_pending {
            return;
        }
        state.taskbar_pending = true;
        self.enqueue(&mut state, TrayEvent::TaskbarCreated);
    }

    /// Hands `TaskbarCreated` to the tray window, which owns the shell icon and
    /// reports back through [`Self::on_taskbar_created`].
    fn forward_taskbar_created(&self, wparam: WPARAM, lparam: LPARAM) {
        if self.wake_hwnd == 0 {
            self.on_taskbar_created();
            return;
        }
        let tray = HWND(self.wake_hwnd as *mut c_void);
        // SAFETY: The tray window lives on this thread, so the call runs synchronously.
        unsafe {
            SendMessageW(tray, self.taskbar_created_msg, Some(wparam), Some(lparam));
        }
    }

    fn enqueue(&self, state: &mut EventState, event: TrayEvent) {
        if state.overflow.is_empty() {
            match self.tx.try_send(event) {
                Ok(()) => {}
                Err(TrySendError::Full(event)) => state.overflow.push(event),
                Err(TrySendError::Disconnected(_)) => return,
            }
        } else {
            // Display status is the only repeatable level-triggered event, so the oldest
            // one is superseded when the consumer has stalled. Lifecycle, power source,
            // display change, and quit events are coalesced upstream and never dropped.
            if state.overflow.len() >= OVERFLOW_CAPACITY {
                if let Some(index) = state
                    .overflow
                    .iter()
                    .position(|evt| matches!(evt, TrayEvent::DisplaySessionStatus(_)))
                {
                    state.overflow.remove(index);
                } else if matches!(event, TrayEvent::PowerEvent(_))
                    && let Some(index) = state
                        .overflow
                        .iter()
                        .position(|evt| matches!(evt, TrayEvent::PowerEvent(_)))
                {
                    state.overflow.remove(index);
                } else {
                    return;
                }
            }
            state.overflow.push(event);
        }
        // Broadcasts are sent messages, which `GetMessageW` can dispatch without
        // returning. A posted wake guarantees the tray loop drains this event.
        post_tray_wake(self.wake_hwnd);
    }

    /// Appends notifications held back by a full channel and rearms coalescing.
    pub(crate) fn finish_drain(&self, out: &mut Vec<TrayEvent>) {
        let mut state = self.state.borrow_mut();
        out.append(&mut state.overflow);
        state.power_status_pending = false;
        state.display_pending = false;
        state.taskbar_pending = false;
        state.session_unlock_pending = false;
    }
}

/// # Safety
/// A non-null `lparam` must point to a valid `POWERBROADCAST_SETTING` with
/// `DataLength` readable payload bytes.
unsafe fn read_power_setting(lparam: LPARAM) -> Option<(GUID, u32)> {
    if lparam.0 == 0 {
        return None;
    }
    let base = lparam.0 as *const u8;
    // SAFETY: The caller guarantees the fixed header is readable.
    let (setting, len) = unsafe {
        (
            base.add(core::mem::offset_of!(POWERBROADCAST_SETTING, PowerSetting))
                .cast::<GUID>()
                .read_unaligned(),
            base.add(core::mem::offset_of!(POWERBROADCAST_SETTING, DataLength))
                .cast::<u32>()
                .read_unaligned(),
        )
    };
    if len < 4 {
        return None;
    }
    // SAFETY: `DataLength >= 4` guarantees a readable 32-bit payload.
    let value = unsafe {
        base.add(core::mem::offset_of!(POWERBROADCAST_SETTING, Data))
            .cast::<u32>()
            .read_unaligned()
    };
    Some((setting, value))
}

/// # Safety
/// A non-null `lparam` must point to a valid `DEV_BROADCAST_HDR` of `dbch_size` bytes.
unsafe fn is_display_device_change(wparam: WPARAM, lparam: LPARAM) -> bool {
    let code = wparam.0 as u32;
    if (code != DBT_DEVICEARRIVAL && code != DBT_DEVICEREMOVECOMPLETE) || lparam.0 == 0 {
        return false;
    }
    let base = lparam.0 as *const u8;
    // SAFETY: The caller guarantees a readable header.
    let hdr = unsafe { base.cast::<DEV_BROADCAST_HDR>().read_unaligned() };
    let guid_offset = core::mem::offset_of!(DEV_BROADCAST_DEVICEINTERFACE_W, dbcc_classguid);
    if hdr.dbch_devicetype != DBT_DEVTYP_DEVICEINTERFACE
        || (hdr.dbch_size as usize) < guid_offset + core::mem::size_of::<GUID>()
    {
        return false;
    }
    // SAFETY: `dbch_size` covers the interface class GUID.
    let class = unsafe { base.add(guid_offset).cast::<GUID>().read_unaligned() };
    class == GUID_DEVINTERFACE_MONITOR || class == GUID_DEVINTERFACE_DISPLAY_ADAPTER
}

#[derive(Debug)]
struct SuspendResumeNotification(HPOWERNOTIFY);

impl SuspendResumeNotification {
    fn register(hwnd: HWND) -> Option<Self> {
        // SAFETY: `hwnd` is a live window owned by the caller.
        match unsafe {
            RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE)
        } {
            Ok(handle) => Some(Self(handle)),
            Err(err) => {
                log_warn(&format!(
                    "RegisterSuspendResumeNotification failed; Modern Standby wake events may be missed: {err}"
                ));
                None
            }
        }
    }
}

impl Drop for SuspendResumeNotification {
    fn drop(&mut self) {
        // SAFETY: Balances the successful registration that created this handle.
        unsafe {
            let _ = UnregisterSuspendResumeNotification(self.0);
        }
    }
}

#[derive(Debug)]
struct DeviceInterfaceNotification(HDEVNOTIFY);

impl DeviceInterfaceNotification {
    fn register(hwnd: HWND, class: GUID) -> Option<Self> {
        let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
            dbcc_size: core::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
            dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
            dbcc_reserved: 0,
            dbcc_classguid: class,
            dbcc_name: [0],
        };
        // SAFETY: `filter` is a fully initialized interface filter and `hwnd` is live.
        match unsafe {
            RegisterDeviceNotificationW(
                HANDLE(hwnd.0),
                (&filter as *const DEV_BROADCAST_DEVICEINTERFACE_W).cast(),
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
        } {
            Ok(handle) => Some(Self(handle)),
            Err(err) => {
                log_warn(&format!("RegisterDeviceNotificationW failed: {err}"));
                None
            }
        }
    }
}

impl Drop for DeviceInterfaceNotification {
    fn drop(&mut self) {
        // SAFETY: Balances the successful registration that created this handle.
        unsafe {
            let _ = UnregisterDeviceNotification(self.0);
        }
    }
}

#[derive(Debug)]
struct WtsSessionNotification {
    hwnd: HWND,
    module: HMODULE,
    unregister: unsafe extern "system" fn(HWND) -> i32,
}

impl WtsSessionNotification {
    fn register(hwnd: HWND) -> Option<Self> {
        type RegisterFn = unsafe extern "system" fn(HWND, u32) -> i32;
        type UnregisterFn = unsafe extern "system" fn(HWND) -> i32;

        let dll = HSTRING::from("wtsapi32.dll");
        // SAFETY: Loads `wtsapi32.dll` strictly from System32.
        let module = match unsafe { LoadLibraryExW(&dll, None, LOAD_LIBRARY_SEARCH_SYSTEM32) } {
            Ok(m) if !m.is_invalid() => m,
            Ok(_) => return None,
            Err(err) => {
                log_warn(&format!(
                    "LoadLibraryExW(wtsapi32.dll) failed; session unlock events unavailable: {err}"
                ));
                return None;
            }
        };
        // SAFETY: Resolves documented `wtsapi32.dll` exports with matching system ABI signatures.
        let (register_fn, unregister_fn) = unsafe {
            let p_reg = GetProcAddress(
                module,
                preysense_platform::windows_core::PCSTR(c"WTSRegisterSessionNotification".as_ptr().cast()),
            );
            let p_unreg = GetProcAddress(
                module,
                preysense_platform::windows_core::PCSTR(c"WTSUnRegisterSessionNotification".as_ptr().cast()),
            );
            match (p_reg, p_unreg) {
                (Some(r), Some(u)) => (
                    core::mem::transmute::<unsafe extern "system" fn() -> isize, RegisterFn>(r),
                    core::mem::transmute::<unsafe extern "system" fn() -> isize, UnregisterFn>(u),
                ),
                _ => {
                    let _ = FreeLibrary(module);
                    return None;
                }
            }
        };
        // SAFETY: `hwnd` is a live window owned by the caller.
        let ok = unsafe { register_fn(hwnd, NOTIFY_FOR_THIS_SESSION) != 0 };
        if !ok {
            log_warn("WTSRegisterSessionNotification failed; session unlock events unavailable.");
            // SAFETY: Balances the successful `LoadLibraryExW` above.
            unsafe {
                let _ = FreeLibrary(module);
            }
            return None;
        }
        Some(Self {
            hwnd,
            module,
            unregister: unregister_fn,
        })
    }
}

impl Drop for WtsSessionNotification {
    fn drop(&mut self) {
        // SAFETY: Balances the successful registration and library load created in `register`.
        unsafe {
            let _ = (self.unregister)(self.hwnd);
            let _ = FreeLibrary(self.module);
        }
    }
}

#[derive(Debug)]
struct Registrations {
    _suspend_resume: Option<SuspendResumeNotification>,
    _power_source: Option<OwnedPowerSettingNotification>,
    _display_session: Option<OwnedPowerSettingNotification>,
    _session: Option<WtsSessionNotification>,
    _monitor: Option<DeviceInterfaceNotification>,
    _display_adapter: Option<DeviceInterfaceNotification>,
}

impl Registrations {
    fn attach(hwnd: HWND, include_devices: bool) -> Self {
        let device = |class| {
            include_devices
                .then(|| DeviceInterfaceNotification::register(hwnd, class))
                .flatten()
        };
        let power_setting = |guid: &GUID, label: &str| {
            match OwnedPowerSettingNotification::register(hwnd, guid) {
                Ok(n) => Some(n),
                Err(err) => {
                    log_warn(&format!(
                        "RegisterPowerSettingNotification({label}) failed: {err}"
                    ));
                    None
                }
            }
        };
        Self {
            // Required for suspend/resume delivery on Modern Standby systems.
            _suspend_resume: SuspendResumeNotification::register(hwnd),
            _power_source: power_setting(&GUID_ACDC_POWER_SOURCE, "GUID_ACDC_POWER_SOURCE"),
            _display_session: power_setting(
                &GUID_SESSION_DISPLAY_STATUS,
                "GUID_SESSION_DISPLAY_STATUS",
            ),
            _session: WtsSessionNotification::register(hwnd),
            _monitor: device(GUID_DEVINTERFACE_MONITOR),
            _display_adapter: device(GUID_DEVINTERFACE_DISPLAY_ADAPTER),
        }
    }
}

/// Hidden top-level window that receives system broadcasts. The sink outlives the
/// window because `Drop` destroys the window before the `Rc` is released.
#[derive(Debug)]
struct BroadcastWindow {
    hwnd: HWND,
    sink: Rc<SystemEventSink>,
}

impl BroadcastWindow {
    fn create(sink: Rc<SystemEventSink>) -> Option<Self> {
        ensure_class_registered();
        let class_name = HSTRING::from(SYSTEM_EVENTS_CLASS_NAME);
        let params = Rc::as_ptr(&sink).cast::<c_void>();
        // SAFETY: Creates an invisible, unowned top-level window. `sink` stays alive
        // until `Drop` has destroyed the window.
        let hwnd = unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                &class_name,
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                Some(params),
            )
        }
        .ok()
        .filter(|hwnd| !hwnd.is_invalid())?;
        if sink.taskbar_created_msg != 0 {
            // SAFETY: `hwnd` is live. Lets a non-elevated Explorer reach an elevated process.
            unsafe {
                let _ =
                    ChangeWindowMessageFilterEx(hwnd, sink.taskbar_created_msg, MSGFLT_ALLOW, None);
            }
        }
        Some(Self { hwnd, sink })
    }
}

impl Drop for BroadcastWindow {
    fn drop(&mut self) {
        if self.sink.state.borrow().window_alive {
            // SAFETY: The window is still live and owned by this thread.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn ensure_class_registered() {
    REGISTER_SYSTEM_EVENTS_CLASS.call_once(|| {
        let class_name = HSTRING::from(SYSTEM_EVENTS_CLASS_NAME);
        // SAFETY: Registers the process-wide notification window class once.
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSEXW {
                cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(system_events_wndproc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
    });
}

unsafe extern "system" fn system_events_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Invoked only by Win32 for a notification window.
        unsafe { dispatch_system_message(hwnd, msg, wparam, lparam) }
    }));
    outcome.unwrap_or(LRESULT(0))
}

/// # Safety
/// Must only be invoked by the notification window procedure.
unsafe fn dispatch_system_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        // SAFETY: `lparam` points to `CREATESTRUCTW` during `WM_NCCREATE`.
        let params = unsafe { (*(lparam.0 as *const CREATESTRUCTW)).lpCreateParams };
        let sink = params.cast::<SystemEventSink>().cast_const();
        if !sink.is_null() {
            // SAFETY: `BroadcastWindow::create` keeps the sink alive for the window's lifetime.
            unsafe {
                (*sink).state.borrow_mut().window_alive = true;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, sink as isize);
            }
        }
        // SAFETY: Allow window creation to proceed.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: Reads the sink pointer installed during `WM_NCCREATE`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const SystemEventSink;
    // SAFETY: A non-null pointer refers to the sink kept alive by `BroadcastWindow`.
    let Some(sink) = (unsafe { raw.as_ref() }) else {
        // SAFETY: Forward messages that arrive outside the sink's attachment.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };

    if sink.taskbar_created_msg != 0 && msg == sink.taskbar_created_msg {
        sink.forward_taskbar_created(wparam, lparam);
        return LRESULT(0);
    }

    match msg {
        WM_POWERBROADCAST => {
            // SAFETY: Win32 supplies a valid `POWERBROADCAST_SETTING` for setting changes.
            unsafe { sink.handle_power_broadcast(wparam, lparam) };
            LRESULT(1)
        }
        WM_DISPLAYCHANGE => {
            sink.on_display_change();
            LRESULT(0)
        }
        WM_WTSSESSION_CHANGE => {
            sink.on_session_change(wparam.0);
            LRESULT(0)
        }
        WM_ENDSESSION => {
            sink.on_end_session(wparam.0 != 0);
            LRESULT(0)
        }
        WM_DEVICECHANGE => {
            // SAFETY: Win32 supplies a valid broadcast header for arrival and removal.
            if unsafe { is_display_device_change(wparam, lparam) } {
                sink.on_display_change();
            }
            LRESULT(1)
        }
        // Only the owner may tear down the notification window.
        WM_CLOSE => LRESULT(0),
        WM_NCDESTROY => {
            sink.state.borrow_mut().window_alive = false;
            // SAFETY: Detach the sink before the final default handling.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        // SAFETY: Delegates unhandled messages to the default window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Owns the system notification window and its registrations for one tray host.
/// Must be created and dropped on the thread that pumps the tray host's messages.
#[derive(Debug)]
pub(crate) struct SystemEventWatcher {
    // Field order matters: registrations are released before the window is destroyed.
    _registrations: Registrations,
    _window: Option<BroadcastWindow>,
    sink: Rc<SystemEventSink>,
}

impl SystemEventWatcher {
    /// Starts delivering system notifications into `tx`. `tray_hwnd` receives wake
    /// messages and serves as the fallback registration target.
    pub(crate) fn attach(tray_hwnd: HWND, tx: SyncSender<TrayEvent>) -> Self {
        Self::attach_with_reader(tray_hwnd, tx, Box::new(read_system_power_source))
    }

    fn attach_with_reader(
        tray_hwnd: HWND,
        tx: SyncSender<TrayEvent>,
        read_source: Box<dyn Fn() -> PowerSourceKind>,
    ) -> Self {
        let sink = Rc::new(SystemEventSink::new(tx, tray_hwnd.0 as isize, read_source));
        let window = BroadcastWindow::create(Rc::clone(&sink));
        let registrations = match &window {
            Some(window) => Registrations::attach(window.hwnd, true),
            // The tray window treats every interface change as HID, so the fallback
            // registers power notifications only.
            None => Registrations::attach(tray_hwnd, false),
        };
        Self {
            _registrations: registrations,
            _window: window,
            sink,
        }
    }

    pub(crate) fn sink(&self) -> &Rc<SystemEventSink> {
        &self.sink
    }

    #[cfg(test)]
    pub(crate) fn window_hwnd(&self) -> Option<HWND> {
        self._window.as_ref().map(|window| window.hwnd)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::mpsc::{self, Receiver};

    use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GA_PARENT, GetAncestor, GetDesktopWindow, IsWindow, IsWindowVisible, MSG,
        PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMECRITICAL, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
        PM_REMOVE, PeekMessageW, SendMessageW,
    };

    use super::*;
    use crate::tray_host::{GUID_DEVINTERFACE_HID, WM_TRAY_WAKE};

    struct Fixture {
        sink: SystemEventSink,
        rx: Receiver<TrayEvent>,
        source: Rc<Cell<PowerSourceKind>>,
    }

    impl Fixture {
        fn new(capacity: usize) -> Self {
            let (tx, rx) = mpsc::sync_channel(capacity);
            let source = Rc::new(Cell::new(PowerSourceKind::Ac));
            let reader = Rc::clone(&source);
            let sink = SystemEventSink::new(tx, 0, Box::new(move || reader.get()));
            Self { sink, rx, source }
        }

        fn drain(&self) -> Vec<TrayEvent> {
            let mut out: Vec<_> = self.rx.try_iter().collect();
            self.sink.finish_drain(&mut out);
            out
        }

        fn power(&self, code: u32) {
            // SAFETY: Non-setting codes carry no payload.
            unsafe {
                self.sink
                    .handle_power_broadcast(WPARAM(code as usize), LPARAM(0))
            };
        }
    }

    #[repr(C)]
    struct Setting {
        guid: GUID,
        len: u32,
        value: u32,
    }

    impl Setting {
        fn new(guid: GUID, value: u32) -> Self {
            Self {
                guid,
                len: 4,
                value,
            }
        }

        fn lparam(&self) -> LPARAM {
            LPARAM((self as *const Self) as isize)
        }
    }

    fn send(hwnd: HWND, msg: u32, wparam: usize, lparam: LPARAM) -> LRESULT {
        // SAFETY: Test windows live on this thread and payloads outlive the call.
        unsafe { SendMessageW(hwnd, msg, Some(WPARAM(wparam)), Some(lparam)) }
    }

    fn device(class: GUID) -> DEV_BROADCAST_DEVICEINTERFACE_W {
        DEV_BROADCAST_DEVICEINTERFACE_W {
            dbcc_size: core::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
            dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
            dbcc_reserved: 0,
            dbcc_classguid: class,
            dbcc_name: [0],
        }
    }

    fn device_lparam(device: &DEV_BROADCAST_DEVICEINTERFACE_W) -> LPARAM {
        LPARAM((device as *const DEV_BROADCAST_DEVICEINTERFACE_W) as isize)
    }

    fn take_wake(hwnd: HWND) -> bool {
        let mut msg = MSG::default();
        // SAFETY: Removes only a queued wake message for a window on this thread.
        unsafe {
            PeekMessageW(&mut msg, Some(hwnd), WM_TRAY_WAKE, WM_TRAY_WAKE, PM_REMOVE).as_bool()
        }
    }

    #[test]
    fn power_source_changes_are_reported_once_per_transition() {
        let f = Fixture::new(8);
        f.sink.on_power_setting(GUID_ACDC_POWER_SOURCE, 0);
        f.power(PBT_APMPOWERSTATUSCHANGE);
        assert!(
            f.drain().is_empty(),
            "initial and battery-level updates are ignored"
        );

        f.source.set(PowerSourceKind::Battery);
        f.sink.on_power_setting(GUID_ACDC_POWER_SOURCE, 1);
        f.power(PBT_APMPOWERSTATUSCHANGE);
        assert_eq!(f.drain(), vec![TrayEvent::PowerStatusChanged]);
        f.power(PBT_APMPOWERSTATUSCHANGE);
        assert!(f.drain().is_empty());

        f.source.set(PowerSourceKind::Unknown);
        f.power(PBT_APMPOWERSTATUSCHANGE);
        assert!(f.drain().is_empty(), "unknown readings are not transitions");

        f.source.set(PowerSourceKind::Ac);
        f.power(PBT_APMPOWERSTATUSCHANGE);
        f.sink.on_power_setting(GUID_ACDC_POWER_SOURCE, 0);
        assert_eq!(f.drain(), vec![TrayEvent::PowerStatusChanged]);
    }

    #[test]
    fn suspend_and_resume_are_delivered_once_per_cycle() {
        let f = Fixture::new(8);
        f.power(PBT_APMSUSPEND);
        f.power(PBT_APMSUSPEND);
        f.power(PBT_APMRESUMEAUTOMATIC);
        f.power(PBT_APMRESUMEAUTOMATIC);
        f.power(PBT_APMRESUMESUSPEND);
        assert_eq!(
            f.drain(),
            vec![
                TrayEvent::PowerEvent(SessionPowerEvent::Suspend),
                TrayEvent::PowerEvent(SessionPowerEvent::ResumeAutomatic),
            ]
        );

        f.power(PBT_APMSUSPEND);
        f.source.set(PowerSourceKind::Battery);
        f.power(PBT_APMRESUMESUSPEND);
        assert_eq!(
            f.drain(),
            vec![
                TrayEvent::PowerEvent(SessionPowerEvent::Suspend),
                TrayEvent::PowerEvent(SessionPowerEvent::ResumeInteractive),
                TrayEvent::PowerStatusChanged,
            ]
        );

        let fresh = Fixture::new(8);
        fresh.power(PBT_APMRESUMECRITICAL);
        assert_eq!(
            fresh.drain(),
            vec![TrayEvent::PowerEvent(SessionPowerEvent::ResumeCritical)]
        );
    }

    #[test]
    fn automatic_resume_with_display_off_waits_for_display_on() {
        let f = Fixture::new(8);
        f.sink.on_power_setting(GUID_SESSION_DISPLAY_STATUS, 0);
        f.power(PBT_APMSUSPEND);
        f.source.set(PowerSourceKind::Battery);
        f.power(PBT_APMPOWERSTATUSCHANGE);
        f.power(PBT_APMRESUMEAUTOMATIC);
        f.power(PBT_APMRESUMEAUTOMATIC);
        f.power(PBT_APMPOWERSTATUSCHANGE);
        f.sink.on_power_setting(GUID_SESSION_DISPLAY_STATUS, 2);
        assert_eq!(
            f.drain(),
            vec![
                TrayEvent::DisplaySessionStatus(0),
                TrayEvent::PowerEvent(SessionPowerEvent::Suspend),
                TrayEvent::DisplaySessionStatus(2),
            ],
            "background wakes keep the consumer suspended and defer power changes"
        );

        f.sink.on_power_setting(GUID_SESSION_DISPLAY_STATUS, 1);
        f.power(PBT_APMRESUMESUSPEND);
        f.sink.on_power_setting(GUID_SESSION_DISPLAY_STATUS, 0);
        f.sink.on_power_setting(GUID_SESSION_DISPLAY_STATUS, 1);
        assert_eq!(
            f.drain(),
            vec![
                TrayEvent::DisplaySessionStatus(1),
                TrayEvent::PowerEvent(SessionPowerEvent::ResumeAutomatic),
                TrayEvent::PowerStatusChanged,
                TrayEvent::DisplaySessionStatus(0),
                TrayEvent::DisplaySessionStatus(1),
            ]
        );
    }

    #[test]
    fn interactive_resume_ends_background_wake_once() {
        let f = Fixture::new(8);
        f.sink.on_power_setting(GUID_SESSION_DISPLAY_STATUS, 0);
        f.power(PBT_APMSUSPEND);
        f.power(PBT_APMRESUMEAUTOMATIC);
        // A maintenance wake can sleep again before anyone returns.
        f.power(PBT_APMSUSPEND);
        f.power(PBT_APMRESUMEAUTOMATIC);
        f.source.set(PowerSourceKind::Battery);
        f.power(PBT_APMRESUMESUSPEND);
        f.power(PBT_APMRESUMESUSPEND);
        f.sink.on_power_setting(GUID_SESSION_DISPLAY_STATUS, 1);
        assert_eq!(
            f.drain(),
            vec![
                TrayEvent::DisplaySessionStatus(0),
                TrayEvent::PowerEvent(SessionPowerEvent::Suspend),
                TrayEvent::PowerEvent(SessionPowerEvent::ResumeInteractive),
                TrayEvent::PowerStatusChanged,
                TrayEvent::DisplaySessionStatus(1),
            ]
        );

        let critical = Fixture::new(8);
        critical
            .sink
            .on_power_setting(GUID_SESSION_DISPLAY_STATUS, 0);
        critical.power(PBT_APMSUSPEND);
        critical.power(PBT_APMRESUMEAUTOMATIC);
        critical.power(PBT_APMRESUMECRITICAL);
        assert_eq!(
            critical.drain(),
            vec![
                TrayEvent::DisplaySessionStatus(0),
                TrayEvent::PowerEvent(SessionPowerEvent::Suspend),
                TrayEvent::PowerEvent(SessionPowerEvent::ResumeCritical),
            ]
        );
    }

    #[test]
    fn end_session_requests_quit_once_and_survives_a_full_channel() {
        let f = Fixture::new(1);
        f.sink.tx.try_send(TrayEvent::ShowDashboard).unwrap();
        f.sink.on_end_session(false);
        for status in 0..OVERFLOW_CAPACITY as u32 {
            f.sink
                .on_power_setting(GUID_SESSION_DISPLAY_STATUS, status % 2);
        }
        f.sink.on_end_session(true);
        f.sink.on_end_session(true);
        f.sink
            .on_power_setting(GUID_SESSION_DISPLAY_STATUS, OVERFLOW_CAPACITY as u32 % 2);
        let events = f.drain();
        assert_eq!(events.first(), Some(&TrayEvent::ShowDashboard));
        assert_eq!(
            events
                .iter()
                .filter(|evt| **evt == TrayEvent::QuitRequested)
                .count(),
            1
        );
        assert_eq!(events.len(), OVERFLOW_CAPACITY + 1);
        assert_eq!(
            events.last(),
            Some(&TrayEvent::DisplaySessionStatus(
                (OVERFLOW_CAPACITY % 2) as i32
            ))
        );
        f.sink.on_end_session(true);
        assert!(f.drain().is_empty());
    }

    #[test]
    fn display_changes_coalesce_until_drained() {
        let f = Fixture::new(8);
        f.sink.on_display_change();
        f.sink.on_display_change();
        assert_eq!(f.drain(), vec![TrayEvent::DisplayChanged]);
        f.sink.on_display_change();
        assert_eq!(f.drain(), vec![TrayEvent::DisplayChanged]);

        f.sink.on_power_setting(GUID_SESSION_DISPLAY_STATUS, 1);
        f.sink.on_power_setting(GUID_SESSION_DISPLAY_STATUS, 1);
        f.sink.on_power_setting(GUID_SESSION_DISPLAY_STATUS, 0);
        assert_eq!(
            f.drain(),
            vec![
                TrayEvent::DisplaySessionStatus(1),
                TrayEvent::DisplaySessionStatus(0),
            ]
        );
    }

    #[test]
    fn taskbar_created_coalesces_until_drained_and_survives_a_full_channel() {
        let f = Fixture::new(1);
        assert_ne!(f.sink.taskbar_created_msg, 0);
        f.sink.on_taskbar_created();
        f.sink.on_taskbar_created();
        assert_eq!(f.drain(), vec![TrayEvent::TaskbarCreated]);

        f.sink.tx.try_send(TrayEvent::ShowDashboard).unwrap();
        f.sink.on_taskbar_created();
        f.sink.on_taskbar_created();
        assert_eq!(
            f.drain(),
            vec![TrayEvent::ShowDashboard, TrayEvent::TaskbarCreated]
        );
    }

    #[test]
    fn full_channel_retains_system_events_in_order() {
        let f = Fixture::new(1);
        f.sink.tx.try_send(TrayEvent::ShowDashboard).unwrap();
        f.power(PBT_APMSUSPEND);
        f.sink.on_display_change();
        f.power(PBT_APMRESUMEAUTOMATIC);
        assert_eq!(
            f.drain(),
            vec![
                TrayEvent::ShowDashboard,
                TrayEvent::PowerEvent(SessionPowerEvent::Suspend),
                TrayEvent::DisplayChanged,
                TrayEvent::PowerEvent(SessionPowerEvent::ResumeAutomatic),
            ]
        );
        assert!(f.drain().is_empty());
    }

    #[test]
    fn malformed_payloads_are_ignored() {
        let f = Fixture::new(8);
        let mut short = Setting::new(GUID_SESSION_DISPLAY_STATUS, 1);
        short.len = 2;
        // SAFETY: `short` is a valid setting buffer for the duration of the call.
        unsafe {
            f.sink
                .handle_power_broadcast(WPARAM(PBT_POWERSETTINGCHANGE as usize), short.lparam());
            f.sink
                .handle_power_broadcast(WPARAM(PBT_POWERSETTINGCHANGE as usize), LPARAM(0));
        }
        assert!(f.drain().is_empty());

        let mut truncated = device(GUID_DEVINTERFACE_MONITOR);
        truncated.dbcc_size = core::mem::size_of::<DEV_BROADCAST_HDR>() as u32;
        let hid = device(GUID_DEVINTERFACE_HID);
        // SAFETY: Both buffers are valid device interface structures.
        unsafe {
            let arrival = WPARAM(DBT_DEVICEARRIVAL as usize);
            assert!(!is_display_device_change(
                arrival,
                device_lparam(&truncated)
            ));
            assert!(!is_display_device_change(arrival, device_lparam(&hid)));
        }
    }

    #[test]
    fn broadcast_window_is_hidden_top_level_and_cleans_up() {
        let (tx, rx) = mpsc::sync_channel(16);
        let source = Rc::new(Cell::new(PowerSourceKind::Ac));
        let reader = Rc::clone(&source);

        // A second notification window stands in for the tray wake target.
        let wake_sink = Rc::new(SystemEventSink::new(
            tx.clone(),
            0,
            Box::new(|| PowerSourceKind::Ac),
        ));
        let wake_window = BroadcastWindow::create(wake_sink).expect("wake window");

        let watcher = SystemEventWatcher::attach_with_reader(
            wake_window.hwnd,
            tx,
            Box::new(move || reader.get()),
        );
        let hwnd = watcher.window_hwnd().expect("broadcast window");
        // SAFETY: `hwnd` is live on this thread.
        unsafe {
            assert_eq!(GetAncestor(hwnd, GA_PARENT), GetDesktopWindow());
            assert!(!IsWindowVisible(hwnd).as_bool());
        }
        assert!(watcher._registrations._suspend_resume.is_some());
        assert!(watcher._registrations._power_source.is_some());
        assert!(watcher._registrations._display_session.is_some());
        assert!(watcher._registrations._monitor.is_some());
        assert!(watcher._registrations._display_adapter.is_some());

        let drain = |watcher: &SystemEventWatcher| {
            let mut out: Vec<_> = rx.try_iter().collect();
            watcher.sink().finish_drain(&mut out);
            out
        };
        // Windows reports the current session display status after registration.
        let mut msg = MSG::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut initial = Vec::new();
        loop {
            // SAFETY: Drains this thread's pending messages.
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                // SAFETY: `msg` was filled by `PeekMessageW`.
                unsafe { DispatchMessageW(&msg) };
            }
            initial.extend(drain(&watcher));
            if initial
                .iter()
                .any(|evt| matches!(evt, TrayEvent::DisplaySessionStatus(_)))
                || std::time::Instant::now() >= deadline
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            initial
                .iter()
                .any(|evt| matches!(evt, TrayEvent::DisplaySessionStatus(_))),
            "Windows did not deliver the registered power setting: {initial:?}"
        );
        assert!(!initial.contains(&TrayEvent::PowerStatusChanged));
        // Normalize to display-on so a screen-off test machine still treats the
        // automatic resume below as attended.
        let display_on = Setting::new(GUID_SESSION_DISPLAY_STATUS, 1);
        send(
            hwnd,
            WM_POWERBROADCAST,
            PBT_POWERSETTINGCHANGE as usize,
            display_on.lparam(),
        );
        assert!(
            drain(&watcher)
                .iter()
                .all(|evt| *evt == TrayEvent::DisplaySessionStatus(1))
        );
        while take_wake(wake_window.hwnd) {}

        send(hwnd, WM_DISPLAYCHANGE, 32, LPARAM(0));
        let monitor = device(GUID_DEVINTERFACE_MONITOR);
        send(
            hwnd,
            WM_DEVICECHANGE,
            DBT_DEVICEARRIVAL as usize,
            device_lparam(&monitor),
        );
        assert!(take_wake(wake_window.hwnd));
        assert_eq!(drain(&watcher), vec![TrayEvent::DisplayChanged]);

        let adapter = device(GUID_DEVINTERFACE_DISPLAY_ADAPTER);
        send(
            hwnd,
            WM_DEVICECHANGE,
            DBT_DEVICEREMOVECOMPLETE as usize,
            device_lparam(&adapter),
        );
        assert_eq!(drain(&watcher), vec![TrayEvent::DisplayChanged]);

        source.set(PowerSourceKind::Battery);
        let setting = Setting::new(GUID_ACDC_POWER_SOURCE, 1);
        send(
            hwnd,
            WM_POWERBROADCAST,
            PBT_POWERSETTINGCHANGE as usize,
            setting.lparam(),
        );
        send(
            hwnd,
            WM_POWERBROADCAST,
            PBT_APMPOWERSTATUSCHANGE as usize,
            LPARAM(0),
        );
        assert_eq!(drain(&watcher), vec![TrayEvent::PowerStatusChanged]);

        send(hwnd, WM_POWERBROADCAST, PBT_APMSUSPEND as usize, LPARAM(0));
        send(
            hwnd,
            WM_POWERBROADCAST,
            PBT_APMRESUMEAUTOMATIC as usize,
            LPARAM(0),
        );
        assert_eq!(
            drain(&watcher),
            vec![
                TrayEvent::PowerEvent(SessionPowerEvent::Suspend),
                TrayEvent::PowerEvent(SessionPowerEvent::ResumeAutomatic),
            ]
        );

        while take_wake(wake_window.hwnd) {}
        send(hwnd, WM_ENDSESSION, 0, LPARAM(0));
        assert!(drain(&watcher).is_empty());
        send(hwnd, WM_ENDSESSION, 1, LPARAM(0));
        assert!(take_wake(wake_window.hwnd));
        assert_eq!(drain(&watcher), vec![TrayEvent::QuitRequested]);

        send(hwnd, WM_CLOSE, 0, LPARAM(0));
        // SAFETY: Querying window liveness has no preconditions.
        assert!(unsafe { IsWindow(Some(hwnd)) }.as_bool());

        let sink = Rc::downgrade(watcher.sink());
        drop(watcher);
        // SAFETY: Querying window liveness has no preconditions.
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
        assert!(sink.upgrade().is_none());
    }

    #[test]
    fn session_unlock_emits_once_per_drain_and_ignores_other_codes_or_suspend() {
        let fixture = Fixture::new(8);
        fixture.sink.on_session_change(0x7); // WTS_SESSION_LOCK
        fixture.sink.on_session_change(0x5); // WTS_SESSION_LOGON
        assert!(fixture.drain().is_empty());

        fixture.sink.on_session_change(WTS_SESSION_UNLOCK);
        fixture.sink.on_session_change(WTS_SESSION_UNLOCK);
        assert_eq!(fixture.drain(), vec![TrayEvent::SessionUnlocked]);

        fixture.power(PBT_APMSUSPEND);
        fixture.sink.on_session_change(WTS_SESSION_UNLOCK);
        assert_eq!(
            fixture.drain(),
            vec![TrayEvent::PowerEvent(SessionPowerEvent::Suspend)]
        );
    }
}
