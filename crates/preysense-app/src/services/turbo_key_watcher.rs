//! Demand-driven ACPI/WMI + HID Mode/Turbo key watcher and state machine matching
//! `PreySense.Core/Hardware/TurboKeyWatcher.cs`.
//!
//! Reuses `preysense_platform::hid` (`HidFilter`, `classify_report`),
//! `preysense_platform::wmi::try_parse_acer_power_event`,
//! `preysense_core::battery::try_parse_calibration_event`, and `crate::hotkey_codes`.
//!
//! Safety invariants:
//! - Brightness/RGB events never trigger a mode switch.
//! - Edge detection suppresses duplicate held HID mode-key reports (with 5 s stuck-key recovery).
//! - Cross-transport cooldown delegates to `HotkeyCoordinator`.
//! - Demand-driven start/stop with idempotent `Drop` cleanup and zero busy polling.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use preysense_contracts::PowerSourceKind;
use preysense_core::battery::{BatteryCalibrationEventOutcome, try_parse_calibration_event};
use preysense_platform::com::{ComGuard, OwnedVariant};
use preysense_platform::hid::{
    ACER_EC_HARDWARE_ID, CHICONY_SPECIAL_KEY_USAGE_PAGE, CHICONY_VENDOR_ID, HidDeviceInfo,
    HidFilter, HidReportSource, HotkeyKind, classify_report, is_chicony_special_key_caps,
    is_chicony_special_key_path, is_nitro_special_key_caps, is_nitro_special_key_path,
    is_windows_exclusive_hid_path,
};
use preysense_platform::windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};
use preysense_platform::windows::Win32::System::Variant::{
    VT_ARRAY, VT_BOOL, VT_BSTR, VT_I4, VT_I8, VT_NULL, VT_UI1, VT_UI4, VT_UI8,
};
use preysense_platform::windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
    WbemLocator,
};
use preysense_platform::windows_core::{BSTR, PCWSTR};
use preysense_platform::wmi::{WmiValue, try_parse_acer_power_event};

use crate::hotkey_codes::{
    ACPI_MODE_KEY_CATEGORY, ACPI_MODE_KEY_ID, DEFAULT_MODE_COOLDOWN_MS, HotkeyCoordinator,
    HotkeyTransportSource, is_acpi_brightness_event, is_acpi_mode_key_event,
};

pub const MODE_KEY_CATEGORY: u8 = ACPI_MODE_KEY_CATEGORY;
pub const MODE_KEY_ID: u8 = ACPI_MODE_KEY_ID;

const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;
const WMI_EVENT_POLL_TIMEOUT_MS: i32 = 500;
const ACPI_POWER_EVENT_CATEGORY: u8 = 0x08;

/// Event payload decoded from an ACPI/WMI hotkey event (`APGeEvent` / `AcerGenericEvent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotKeyEvent {
    pub category: u8,
    pub sub_event_id: u8,
    pub parameter: u16,
}

/// Reason a candidate mode-key input was suppressed by the watcher state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuppressionReason {
    BrightnessEvent,
    DuplicateHeldEdge,
    DebounceOrCooldown,
}

/// Structured result of running one ACPI/WMI or HID event through `TurboKeyWatcher`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessedHotKeyEvent {
    pub event: Option<HotKeyEvent>,
    pub source: HotkeyTransportSource,
    pub power_source: Option<PowerSourceKind>,
    pub calibration_outcome: Option<BatteryCalibrationEventOutcome>,
    pub mode_key_triggered: bool,
    pub suppressed: Option<SuppressionReason>,
}

/// Parses a raw `EventDetail` byte slice matching `TurboKeyWatcher.TryParseEventDetail(byte[])`.
pub fn try_parse_event_detail_bytes(bytes: &[u8]) -> Option<HotKeyEvent> {
    let &category = bytes.first()?;
    let sub_event_id = bytes.get(1).copied().unwrap_or(0);
    let parameter = if bytes.len() >= 4 {
        u16::from_le_bytes([bytes[2], bytes[3]])
    } else if bytes.len() >= 3 {
        bytes[2] as u16
    } else {
        0
    };
    Some(HotKeyEvent {
        category,
        sub_event_id,
        parameter,
    })
}

fn parse_u32_event_detail(value: u32) -> HotKeyEvent {
    HotKeyEvent {
        category: (value & 0xFF) as u8,
        sub_event_id: ((value >> 8) & 0xFF) as u8,
        parameter: ((value >> 16) & 0xFFFF) as u16,
    }
}

/// Parses an owned `WmiValue` matching `TurboKeyWatcher.TryParseEventDetail`.
pub fn try_parse_event_detail(raw: &WmiValue) -> Option<HotKeyEvent> {
    match raw {
        WmiValue::String(text) => text
            .trim()
            .parse::<i32>()
            .ok()
            .map(|parsed| parse_u32_event_detail(parsed as u32)),
        WmiValue::ByteArray(bytes) => try_parse_event_detail_bytes(bytes),
        WmiValue::U8(b) => Some(HotKeyEvent {
            category: *b,
            sub_event_id: 0,
            parameter: 0,
        }),
        WmiValue::I32(i) => Some(parse_u32_event_detail(*i as u32)),
        WmiValue::U32(u) => Some(parse_u32_event_detail(*u)),
        WmiValue::I64(l) => Some(parse_u32_event_detail(*l as u32)),
        WmiValue::U64(ul) => Some(parse_u32_event_detail(*ul as u32)),
        WmiValue::Null | WmiValue::Bool(_) => None,
    }
}

/// Checks whether an ACPI/WMI hotkey event represents keyboard brightness/lighting control.
pub const fn is_brightness_event(category: u8, sub_event_id: u8, param: u16) -> bool {
    is_acpi_brightness_event(category, sub_event_id, param)
}

/// Checks whether an ACPI/WMI hotkey event represents the physical Mode/Turbo key.
pub const fn is_physical_mode_key(category: u8, sub_event_id: u8, param: u16) -> bool {
    is_acpi_mode_key_event(category, sub_event_id, param)
}

/// Returns the default `HidFilter` for Chicony special-key HID collections.
pub fn chicony_mode_key_filter() -> HidFilter {
    HidFilter {
        vendor_id: Some(CHICONY_VENDOR_ID),
        product_id: None,
        usage_page: Some(CHICONY_SPECIAL_KEY_USAGE_PAGE),
        usage: None,
        exclude_windows_exclusive: true,
    }
}

/// Returns whether `info` matches `filter` and represents a recognized special-key source.
pub fn matches_turbo_hid_device(
    filter: &HidFilter,
    info: &HidDeviceInfo,
) -> Option<HidReportSource> {
    if !filter.matches(info) {
        return None;
    }
    classify_hid_source(info)
}

/// Classifies an enumerated HID collection into its special-key transport source.
pub fn classify_hid_source(info: &HidDeviceInfo) -> Option<HidReportSource> {
    classify_hid_source_inner(info, false)
}

/// Strict HID source classification for the dedicated input loop (skips Windows-exclusive
/// collections and `COL08`, and treats Acer EC collections with Nitro caps as `NitroSpecialKey`).
pub fn classify_hid_source_for_input_loop(info: &HidDeviceInfo) -> Option<HidReportSource> {
    classify_hid_source_inner(info, true)
}

fn classify_hid_source_inner(
    info: &HidDeviceInfo,
    skip_exclusive_and_col08: bool,
) -> Option<HidReportSource> {
    if skip_exclusive_and_col08
        && (info.is_windows_exclusive || is_windows_exclusive_hid_path(&info.path))
    {
        return None;
    }
    let nitro = is_nitro_special_key_caps(info.usage_page, info.usage, info.input_report_len);
    let has_acer_ec = preysense_defs::contains_ignore_ascii_case(&info.path, ACER_EC_HARDWARE_ID);
    if skip_exclusive_and_col08 && has_acer_ec {
        // COL08 is wireless radio. Some EC collections have Nitro caps.
        if preysense_defs::contains_ignore_ascii_case(&info.path, "COL08")
            || info.input_report_len < 2
        {
            return None;
        }
        return Some(if nitro {
            HidReportSource::NitroSpecialKey
        } else {
            HidReportSource::AcerEc
        });
    }
    if is_chicony_special_key_path(&info.path)
        && is_chicony_special_key_caps(info.usage_page, info.input_report_len)
    {
        return Some(HidReportSource::ChiconyModeKey);
    }
    if has_acer_ec && !is_windows_exclusive_hid_path(&info.path) && info.input_report_len >= 2 {
        return Some(HidReportSource::AcerEc);
    }
    (nitro && is_nitro_special_key_path(&info.path)).then_some(HidReportSource::NitroSpecialKey)
}

/// Subscription handle returned by a `TurboKeyEventBackend` when watching starts.
pub trait TurboKeySubscription: Send {
    /// Stops listening cleanly (must be idempotent).
    fn stop(&mut self);
}

/// Callback signature invoked for each decoded ACPI/WMI event.
pub type RawHotKeyCallback = Arc<dyn Fn(HotKeyEvent) + Send + Sync>;

/// Abstraction over ACPI/WMI event subscriptions (`APGeEvent` / `AcerGenericEvent`).
pub trait TurboKeyEventBackend: Send + Sync {
    fn start(
        &self,
        stop_flag: Arc<AtomicBool>,
        on_event: RawHotKeyCallback,
    ) -> Result<Box<dyn TurboKeySubscription>, String>;
}

/// Listener callbacks invoked outside internal locks with `catch_unwind` isolation.
#[derive(Default)]
struct WatcherListeners {
    on_hotkey: Option<Arc<dyn Fn(HotKeyEvent) + Send + Sync>>,
    on_turbo_key: Option<Arc<dyn Fn(HotKeyEvent) + Send + Sync>>,
    on_power_source: Option<Arc<dyn Fn(PowerSourceKind) + Send + Sync>>,
    on_battery_calibration: Option<Arc<dyn Fn(BatteryCalibrationEventOutcome) + Send + Sync>>,
}

struct LifecycleState {
    disposed: bool,
    stop_flag: Option<Arc<AtomicBool>>,
    subscription: Option<Box<dyn TurboKeySubscription>>,
    hid_last_mode_report_ms: Option<i64>,
}

/// Demand-driven Acer ACPI/WMI + HID Mode/Turbo key watcher and state machine.
pub struct TurboKeyWatcher {
    backend: Arc<dyn TurboKeyEventBackend>,
    coordinator: Arc<HotkeyCoordinator>,
    listeners: Mutex<WatcherListeners>,
    state: Mutex<LifecycleState>,
}

impl core::fmt::Debug for TurboKeyWatcher {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TurboKeyWatcher")
            .field("is_running", &self.is_running())
            .finish_non_exhaustive()
    }
}

impl TurboKeyWatcher {
    /// Creates a watcher using the production WMI event backend (`APGeEvent` / `AcerGenericEvent`).
    pub fn new(coordinator: Arc<HotkeyCoordinator>) -> Self {
        Self::with_backend(Arc::new(WmiTurboKeyBackend), coordinator)
    }

    /// Creates a watcher with a custom backend for deterministic unit testing.
    pub fn with_backend(
        backend: Arc<dyn TurboKeyEventBackend>,
        coordinator: Arc<HotkeyCoordinator>,
    ) -> Self {
        Self {
            backend,
            coordinator,
            listeners: Mutex::new(WatcherListeners::default()),
            state: Mutex::new(LifecycleState {
                disposed: false,
                stop_flag: None,
                subscription: None,
                hid_last_mode_report_ms: None,
            }),
        }
    }

    pub fn set_on_hotkey<F>(&self, cb: F)
    where
        F: Fn(HotKeyEvent) + Send + Sync + 'static,
    {
        self.listeners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_hotkey = Some(Arc::new(cb));
    }

    pub fn set_on_turbo_key<F>(&self, cb: F)
    where
        F: Fn(HotKeyEvent) + Send + Sync + 'static,
    {
        self.listeners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_turbo_key = Some(Arc::new(cb));
    }

    pub fn set_on_power_source<F>(&self, cb: F)
    where
        F: Fn(PowerSourceKind) + Send + Sync + 'static,
    {
        self.listeners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_power_source = Some(Arc::new(cb));
    }

    pub fn set_on_battery_calibration<F>(&self, cb: F)
    where
        F: Fn(BatteryCalibrationEventOutcome) + Send + Sync + 'static,
    {
        self.listeners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_battery_calibration = Some(Arc::new(cb));
    }

    pub fn is_running(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .subscription
            .is_some()
    }

    /// Starts the underlying backend subscription on demand. Calling while running or
    /// after drop is an idempotent no-op.
    pub fn start(self: &Arc<Self>) -> Result<(), String> {
        let stop_flag = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.disposed || st.subscription.is_some() || st.stop_flag.is_some() {
                return Ok(());
            }
            let flag = Arc::new(AtomicBool::new(false));
            st.stop_flag = Some(Arc::clone(&flag));
            flag
        };

        let weak = Arc::downgrade(self);
        let on_event: RawHotKeyCallback = Arc::new(move |event| {
            if let Some(watcher) = weak.upgrade() {
                let now_ms = current_tick_ms();
                let _ = watcher.process_acpi_event(event, now_ms);
            }
        });

        match self.backend.start(Arc::clone(&stop_flag), on_event) {
            Ok(mut sub) => {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let still_active = !st.disposed
                    && st
                        .stop_flag
                        .as_ref()
                        .is_some_and(|f| Arc::ptr_eq(f, &stop_flag));
                if !still_active {
                    stop_flag.store(true, Ordering::Release);
                    drop(st);
                    sub.stop();
                    return Ok(());
                }
                st.subscription = Some(sub);
                Ok(())
            }
            Err(err) => {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if st
                    .stop_flag
                    .as_ref()
                    .is_some_and(|f| Arc::ptr_eq(f, &stop_flag))
                {
                    st.stop_flag = None;
                }
                Err(err)
            }
        }
    }

    /// Stops the active subscription cleanly without marking the watcher permanently disposed.
    pub fn stop(&self) {
        let (flag, mut sub) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.hid_last_mode_report_ms = None;
            (st.stop_flag.take(), st.subscription.take())
        };
        if let Some(f) = flag {
            f.store(true, Ordering::Release);
        }
        if let Some(s) = sub.as_mut() {
            s.stop();
        }
    }

    /// Evaluates one decoded ACPI/WMI event against power-source, calibration, brightness,
    /// and Mode/Turbo cooldown rules, then dispatches registered callbacks outside locks.
    pub fn process_acpi_event(&self, event: HotKeyEvent, now_ms: i64) -> ProcessedHotKeyEvent {
        let mut out = ProcessedHotKeyEvent {
            event: Some(event),
            source: HotkeyTransportSource::AcpiWmi,
            power_source: None,
            calibration_outcome: None,
            mode_key_triggered: false,
            suppressed: None,
        };

        if event.category == ACPI_POWER_EVENT_CATEGORY {
            if let Some(src) = try_parse_acer_power_event(&[event.category, event.sub_event_id]) {
                out.power_source = Some(src);
            }
        } else if let Some(outcome) =
            try_parse_calibration_event(event.category, event.sub_event_id)
        {
            out.calibration_outcome = Some(outcome);
        } else if is_brightness_event(event.category, event.sub_event_id, event.parameter) {
            out.suppressed = Some(SuppressionReason::BrightnessEvent);
        } else if is_physical_mode_key(event.category, event.sub_event_id, event.parameter) {
            if self
                .coordinator
                .try_accept_mode_key(HotkeyTransportSource::AcpiWmi, now_ms)
            {
                out.mode_key_triggered = true;
            } else {
                out.suppressed = Some(SuppressionReason::DebounceOrCooldown);
            }
        }

        self.dispatch(&out);
        out
    }

    /// Evaluates one raw HID special-key report with edge detection, held-key recovery,
    /// brightness suppression, and shared Mode/Turbo cooldown.
    pub fn process_hid_report(
        &self,
        report: &[u8],
        source: HidReportSource,
        now_ms: i64,
    ) -> ProcessedHotKeyEvent {
        let mut out = ProcessedHotKeyEvent {
            event: None,
            source: HotkeyTransportSource::Hid,
            power_source: None,
            calibration_outcome: None,
            mode_key_triggered: false,
            suppressed: None,
        };

        match classify_report(report, source) {
            HotkeyKind::Mode => {
                // Match C# HidModeKeyWatcher: press-only / non-zero-release Mode keys must never
                // lock out for 5 s. Suppress rapid auto-repeats within a sliding cooldown gap
                // while refreshing the timestamp so a sustained hold still fires once.
                let duplicate_hold = {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    let is_repeat = st.hid_last_mode_report_ms.is_some_and(|last| {
                        now_ms
                            .checked_sub(last)
                            .is_some_and(|d| (0..DEFAULT_MODE_COOLDOWN_MS).contains(&d))
                    });
                    st.hid_last_mode_report_ms = Some(now_ms);
                    is_repeat
                };
                if duplicate_hold {
                    out.suppressed = Some(SuppressionReason::DuplicateHeldEdge);
                } else if self
                    .coordinator
                    .try_accept_mode_key(HotkeyTransportSource::Hid, now_ms)
                {
                    out.mode_key_triggered = true;
                } else {
                    out.suppressed = Some(SuppressionReason::DebounceOrCooldown);
                }
            }
            HotkeyKind::BrightnessDown | HotkeyKind::BrightnessUp => {
                out.suppressed = Some(SuppressionReason::BrightnessEvent);
            }
            HotkeyKind::None | HotkeyKind::DashboardRelease => {
                self.state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .hid_last_mode_report_ms = None;
            }
            HotkeyKind::Dashboard => {}
        }

        if out.mode_key_triggered {
            let synthetic = HotKeyEvent {
                category: MODE_KEY_CATEGORY,
                sub_event_id: MODE_KEY_ID,
                parameter: 1,
            };
            out.event = Some(synthetic);
            self.dispatch(&out);
        }
        out
    }

    fn dispatch(&self, processed: &ProcessedHotKeyEvent) {
        let (on_hotkey, on_power, on_calib, on_turbo) = {
            let listeners = self.listeners.lock().unwrap_or_else(|e| e.into_inner());
            (
                listeners.on_hotkey.clone(),
                listeners.on_power_source.clone(),
                listeners.on_battery_calibration.clone(),
                listeners.on_turbo_key.clone(),
            )
        };

        if let (Some(event), Some(cb)) = (processed.event, on_hotkey) {
            let _ = catch_unwind(AssertUnwindSafe(|| cb(event)));
        }
        if let (Some(src), Some(cb)) = (processed.power_source, on_power) {
            let _ = catch_unwind(AssertUnwindSafe(|| cb(src)));
        }
        if let (Some(outcome), Some(cb)) = (processed.calibration_outcome, on_calib) {
            let _ = catch_unwind(AssertUnwindSafe(|| cb(outcome)));
        }
        if processed.mode_key_triggered
            && let (Some(event), Some(cb)) = (processed.event, on_turbo)
        {
            let _ = catch_unwind(AssertUnwindSafe(|| cb(event)));
        }
    }
}

impl Drop for TurboKeyWatcher {
    fn drop(&mut self) {
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.disposed = true;
        }
        self.stop();
    }
}

fn current_tick_ms() -> i64 {
    // SAFETY: `GetTickCount64` has no preconditions and never fails.
    let ms =
        unsafe { preysense_platform::windows::Win32::System::SystemInformation::GetTickCount64() };
    ms.min(i64::MAX as u64) as i64
}

/// Production Windows WMI event backend subscribing to `APGeEvent` with fallback to
/// `AcerGenericEvent` on a dedicated MTA thread (zero busy polling via timed `Next`).
#[derive(Debug, Default, Clone, Copy)]
pub struct WmiTurboKeyBackend;

struct WmiThreadSubscription {
    stop_flag: Arc<AtomicBool>,
    done: std::sync::mpsc::Receiver<()>,
    join: Option<JoinHandle<()>>,
}

impl TurboKeySubscription for WmiThreadSubscription {
    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(join) = self.join.take()
            && join.thread().id() != thread::current().id()
        {
            // Wait slightly past the WMI Next(500 ms) poll timeout so the MTA thread exits cleanly.
            if matches!(
                self.done.recv_timeout(std::time::Duration::from_millis(600)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                self.join = Some(join);
            } else {
                let _ = join.join();
            }
        }
    }
}

impl Drop for WmiThreadSubscription {
    fn drop(&mut self) {
        self.stop();
    }
}

impl TurboKeyEventBackend for WmiTurboKeyBackend {
    fn start(
        &self,
        stop_flag: Arc<AtomicBool>,
        on_event: RawHotKeyCallback,
    ) -> Result<Box<dyn TurboKeySubscription>, String> {
        let flag_bg = Arc::clone(&stop_flag);
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let join = thread::Builder::new()
            .name("PreySense.TurboKey".to_owned())
            .spawn(move || {
                run_wmi_event_loop(&flag_bg, &on_event);
                let _ = done_tx.send(());
            })
            .map_err(|e| format!("Failed to spawn TurboKey WMI thread: {e}"))?;
        Ok(Box::new(WmiThreadSubscription {
            stop_flag,
            done: done_rx,
            join: Some(join),
        }))
    }
}

fn run_wmi_event_loop(stop_flag: &AtomicBool, on_event: &RawHotKeyCallback) {
    let Ok(_com) = ComGuard::init_mta() else {
        return;
    };
    // SAFETY: `WbemLocator` is the documented in-proc CLSID for WMI connections.
    let Ok(locator): Result<IWbemLocator, _> =
        (unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) })
    else {
        return;
    };
    let ns = BSTR::from(preysense_defs::wmi::NAMESPACE);
    // SAFETY: Valid `IWbemLocator` and namespace string on this MTA thread.
    let Ok(services) = (unsafe {
        locator.ConnectServer(
            &ns,
            &BSTR::new(),
            &BSTR::new(),
            &BSTR::new(),
            0,
            &BSTR::new(),
            None,
        )
    }) else {
        return;
    };
    // SAFETY: Configures standard NTLM impersonation blanket for WMI event reads.
    if unsafe {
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
    .is_err()
    {
        return;
    }

    let lang = BSTR::from("WQL");
    let apge_query = BSTR::from("SELECT * FROM APGeEvent");
    // SAFETY: Forward-only semi-sync event query; bounded `Next` wait avoids busy loops.
    let enumerator = unsafe {
        services.ExecNotificationQuery(
            &lang,
            &apge_query,
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
    }
    .or_else(|_| {
        let generic_query = BSTR::from("SELECT * FROM AcerGenericEvent");
        // SAFETY: Fallback event query matching `TurboKeyWatcher.cs`.
        unsafe {
            services.ExecNotificationQuery(
                &lang,
                &generic_query,
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
        }
    });
    let Ok(enumerator) = enumerator else {
        return;
    };

    while !stop_flag.load(Ordering::Acquire) {
        let mut batch: [Option<IWbemClassObject>; 1] = [None];
        let mut returned = 0u32;
        // SAFETY: Server-side blocking wait capped at 500 ms so shutdown exits promptly.
        let hr = unsafe { enumerator.Next(WMI_EVENT_POLL_TIMEOUT_MS, &mut batch, &mut returned) };
        if hr.is_err() {
            break;
        }
        if returned == 0 {
            continue;
        }
        if let Some(obj) = batch[0].take()
            && let Some(event) = extract_event_detail(&obj)
        {
            let _ = catch_unwind(AssertUnwindSafe(|| on_event(event)));
        }
    }
}

fn extract_event_detail(obj: &IWbemClassObject) -> Option<HotKeyEvent> {
    let prop_name = BSTR::from("EventDetail");
    let mut raw = preysense_platform::windows::Win32::System::Variant::VARIANT::default();
    let mut cim_type = 0i32;
    let mut flavor = 0i32;
    // SAFETY: Reads `EventDetail` from a valid `IWbemClassObject`; `OwnedVariant` clears it on drop.
    let hr = unsafe {
        obj.Get(
            PCWSTR(prop_name.as_ptr()),
            0,
            &mut raw,
            Some(&mut cim_type),
            Some(&mut flavor),
        )
    };
    if hr.is_err() {
        return None;
    }
    let variant = OwnedVariant::from_raw(raw);
    let value = variant_to_wmi_value(&variant);
    try_parse_event_detail(&value)
}

fn variant_to_wmi_value(variant: &OwnedVariant) -> WmiValue {
    let vt = variant.vt();
    if vt == 0 || vt == VT_NULL.0 {
        WmiValue::Null
    } else if vt == VT_BOOL.0 {
        variant.to_bool().map_or(WmiValue::Null, WmiValue::Bool)
    } else if vt == VT_I4.0 {
        variant.to_i32().map_or(WmiValue::Null, WmiValue::I32)
    } else if vt == VT_I8.0 {
        variant.to_i64().map_or(WmiValue::Null, WmiValue::I64)
    } else if vt == VT_UI4.0 {
        variant.to_u32().map_or(WmiValue::Null, WmiValue::U32)
    } else if vt == VT_UI8.0 {
        variant.to_u64().map_or(WmiValue::Null, WmiValue::U64)
    } else if vt == VT_BSTR.0 {
        variant
            .to_string_value()
            .map_or(WmiValue::Null, WmiValue::String)
    } else if vt == (VT_ARRAY | VT_UI1).0 {
        variant
            .to_bytes()
            .map_or(WmiValue::Null, WmiValue::ByteArray)
    } else if let Some(v) = variant.to_u64() {
        WmiValue::U64(v)
    } else {
        WmiValue::Null
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[derive(Default)]
    struct FakeBackendState {
        starts: AtomicUsize,
        stops: AtomicUsize,
        callback: Mutex<Option<RawHotKeyCallback>>,
    }

    struct FakeSubscription {
        state: Arc<FakeBackendState>,
        stopped: bool,
    }

    impl TurboKeySubscription for FakeSubscription {
        fn stop(&mut self) {
            if !self.stopped {
                self.stopped = true;
                self.state.stops.fetch_add(1, Ordering::AcqRel);
                *self.state.callback.lock().unwrap() = None;
            }
        }
    }

    struct FakeBackend {
        state: Arc<FakeBackendState>,
    }

    impl TurboKeyEventBackend for FakeBackend {
        fn start(
            &self,
            _stop_flag: Arc<AtomicBool>,
            on_event: RawHotKeyCallback,
        ) -> Result<Box<dyn TurboKeySubscription>, String> {
            self.state.starts.fetch_add(1, Ordering::AcqRel);
            *self.state.callback.lock().unwrap() = Some(on_event);
            Ok(Box::new(FakeSubscription {
                state: Arc::clone(&self.state),
                stopped: false,
            }))
        }
    }

    #[test]
    fn parses_wmi_event_detail_variants_matching_cs() {
        assert_eq!(
            try_parse_event_detail(&WmiValue::ByteArray(vec![0x07, 0x05, 0x01, 0x00])),
            Some(HotKeyEvent {
                category: 0x07,
                sub_event_id: 0x05,
                parameter: 1
            })
        );
        assert_eq!(
            try_parse_event_detail(&WmiValue::ByteArray(vec![0x07, 0x04, 0x02])),
            Some(HotKeyEvent {
                category: 0x07,
                sub_event_id: 0x04,
                parameter: 2
            })
        );
        assert_eq!(
            try_parse_event_detail(&WmiValue::U32(0x0001_0507)),
            Some(HotKeyEvent {
                category: 0x07,
                sub_event_id: 0x05,
                parameter: 1
            })
        );
        assert_eq!(
            try_parse_event_detail(&WmiValue::String("1287".into())), // 0x0507
            Some(HotKeyEvent {
                category: 0x07,
                sub_event_id: 0x05,
                parameter: 0
            })
        );
        assert_eq!(try_parse_event_detail(&WmiValue::Null), None);
        assert_eq!(try_parse_event_detail(&WmiValue::Bool(true)), None);
        assert_eq!(try_parse_event_detail(&WmiValue::ByteArray(vec![])), None);
    }

    #[test]
    fn acpi_routing_and_cooldown_match_turbo_key_watcher() {
        let coord = Arc::new(HotkeyCoordinator::default());
        let watcher = TurboKeyWatcher::with_backend(
            Arc::new(FakeBackend {
                state: Arc::new(FakeBackendState::default()),
            }),
            coord,
        );

        let ac_events = Arc::new(Mutex::new(Vec::new()));
        let cal_events = Arc::new(Mutex::new(Vec::new()));
        let turbo_count = Arc::new(AtomicUsize::new(0));
        let ac_c = Arc::clone(&ac_events);
        let cal_c = Arc::clone(&cal_events);
        let turbo_c = Arc::clone(&turbo_count);

        watcher.set_on_power_source(move |s| ac_c.lock().unwrap().push(s));
        watcher.set_on_battery_calibration(move |o| cal_c.lock().unwrap().push(o));
        watcher.set_on_turbo_key(move |_| {
            turbo_c.fetch_add(1, Ordering::Relaxed);
        });

        let pwr = watcher.process_acpi_event(
            HotKeyEvent {
                category: 0x08,
                sub_event_id: 0x01,
                parameter: 0,
            },
            1000,
        );
        assert_eq!(pwr.power_source, Some(PowerSourceKind::Ac));
        assert!(!pwr.mode_key_triggered);

        let cal = watcher.process_acpi_event(
            HotKeyEvent {
                category: 0x0B,
                sub_event_id: 0x01,
                parameter: 0,
            },
            1050,
        );
        assert_eq!(
            cal.calibration_outcome,
            Some(BatteryCalibrationEventOutcome::Succeeded)
        );
        assert!(!cal.mode_key_triggered);

        // Brightness event must NEVER trigger mode switch.
        let bright = watcher.process_acpi_event(
            HotKeyEvent {
                category: 0x01,
                sub_event_id: 0x11,
                parameter: 0,
            },
            1100,
        );
        assert_eq!(bright.suppressed, Some(SuppressionReason::BrightnessEvent));
        assert!(!bright.mode_key_triggered);

        // First mode key fires, duplicate inside 350 ms cooldown is suppressed, after cooldown fires.
        let first = watcher.process_acpi_event(
            HotKeyEvent {
                category: 0x07,
                sub_event_id: 0x05,
                parameter: 1,
            },
            2000,
        );
        assert!(first.mode_key_triggered);
        let bounce = watcher.process_acpi_event(
            HotKeyEvent {
                category: 0x07,
                sub_event_id: 0x05,
                parameter: 1,
            },
            2200,
        );
        assert_eq!(
            bounce.suppressed,
            Some(SuppressionReason::DebounceOrCooldown)
        );
        let second = watcher.process_acpi_event(
            HotKeyEvent {
                category: 0x07,
                sub_event_id: 0x05,
                parameter: 1,
            },
            2400,
        );
        assert!(second.mode_key_triggered);

        assert_eq!(*ac_events.lock().unwrap(), vec![PowerSourceKind::Ac]);
        assert_eq!(
            *cal_events.lock().unwrap(),
            vec![BatteryCalibrationEventOutcome::Succeeded]
        );
        assert_eq!(turbo_count.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn hid_filter_matching_and_edge_detection_prevent_duplicate_fires() {
        let filter = chicony_mode_key_filter();
        let chicony = HidDeviceInfo {
            path: r"\\?\hid#vid_04f2&pid_0117&mi_01#7".into(),
            vendor_id: CHICONY_VENDOR_ID,
            product_id: 0x0117,
            version_number: 1,
            usage_page: CHICONY_SPECIAL_KEY_USAGE_PAGE,
            usage: 1,
            input_report_len: 4,
            output_report_len: 0,
            feature_report_len: 0,
            is_windows_exclusive: false,
        };
        assert_eq!(
            matches_turbo_hid_device(&filter, &chicony),
            Some(HidReportSource::ChiconyModeKey)
        );

        let mut excluded = chicony.clone();
        excluded.is_windows_exclusive = true;
        assert_eq!(matches_turbo_hid_device(&filter, &excluded), None);

        let watcher = TurboKeyWatcher::with_backend(
            Arc::new(FakeBackend {
                state: Arc::new(FakeBackendState::default()),
            }),
            Arc::new(HotkeyCoordinator::default()),
        );

        // Press -> fires once.
        let r1 = watcher.process_hid_report(&[0x04, 0x85, 0xFF], HidReportSource::AcerEc, 1000);
        assert!(r1.mode_key_triggered);
        // Rapid held auto-repeat within sliding cooldown gap stays suppressed and slides window.
        let r2 = watcher.process_hid_report(&[0x04, 0x85, 0xFF], HidReportSource::AcerEc, 1200);
        assert_eq!(r2.suppressed, Some(SuppressionReason::DuplicateHeldEdge));
        let r2b = watcher.process_hid_report(&[0x04, 0x85, 0xFF], HidReportSource::AcerEc, 1450);
        assert_eq!(r2b.suppressed, Some(SuppressionReason::DuplicateHeldEdge));
        // Second distinct press WITHOUT any neutral release report fires once gap elapses.
        let r3 = watcher.process_hid_report(
            &[0x04, 0x85, 0xFF],
            HidReportSource::AcerEc,
            1450 + DEFAULT_MODE_COOLDOWN_MS,
        );
        assert!(r3.mode_key_triggered);
        // Release resets edge; re-press within 350 ms coordinator cooldown stays suppressed.
        let base = 1450 + DEFAULT_MODE_COOLDOWN_MS;
        let _ = watcher.process_hid_report(
            &[0x04, 0x00, 0x00],
            HidReportSource::ChiconyModeKey,
            base + 50,
        );
        let r4 =
            watcher.process_hid_report(&[0x04, 0x85, 0xFF], HidReportSource::AcerEc, base + 100);
        assert_eq!(r4.suppressed, Some(SuppressionReason::DebounceOrCooldown));
        // Re-press after coordinator cooldown fires immediately (never locked out for 5 s).
        let r5 = watcher.process_hid_report(
            &[0x04, 0x85, 0xFF],
            HidReportSource::AcerEc,
            base + 100 + DEFAULT_MODE_COOLDOWN_MS,
        );
        assert!(r5.mode_key_triggered);
    }

    #[test]
    fn demand_driven_lifecycle_starts_stops_and_drops_cleanly() {
        let state = Arc::new(FakeBackendState::default());
        let watcher = Arc::new(TurboKeyWatcher::with_backend(
            Arc::new(FakeBackend {
                state: Arc::clone(&state),
            }),
            Arc::new(HotkeyCoordinator::default()),
        ));

        let received = Arc::new(AtomicUsize::new(0));
        let r = Arc::clone(&received);
        watcher.set_on_hotkey(move |_| {
            r.fetch_add(1, Ordering::Relaxed);
        });

        assert!(!watcher.is_running());
        watcher.start().expect("start");
        watcher.start().expect("idempotent start");
        assert!(watcher.is_running());
        assert_eq!(state.starts.load(Ordering::Acquire), 1);

        let cb = state.callback.lock().unwrap().clone().expect("callback");
        cb(HotKeyEvent {
            category: 0x07,
            sub_event_id: 0x05,
            parameter: 1,
        });
        assert_eq!(received.load(Ordering::Relaxed), 1);

        watcher.stop();
        assert!(!watcher.is_running());
        assert_eq!(state.stops.load(Ordering::Acquire), 1);
        watcher.stop();
        assert_eq!(state.stops.load(Ordering::Acquire), 1);

        // Restart works before drop; drop invokes stop cleanly.
        watcher.start().expect("restart");
        assert_eq!(state.starts.load(Ordering::Acquire), 2);
        drop(watcher);
        assert_eq!(state.stops.load(Ordering::Acquire), 2);
    }

    #[test]
    fn concurrent_stop_and_restart_during_start_never_leak_or_leave_zombie() {
        use std::sync::mpsc;

        struct GatedBackend {
            state: Arc<FakeBackendState>,
            entered_tx: Mutex<Option<mpsc::Sender<()>>>,
            release_rx: Mutex<Option<mpsc::Receiver<()>>>,
        }

        impl TurboKeyEventBackend for GatedBackend {
            fn start(
                &self,
                _stop_flag: Arc<AtomicBool>,
                on_event: RawHotKeyCallback,
            ) -> Result<Box<dyn TurboKeySubscription>, String> {
                let call = self.state.starts.fetch_add(1, Ordering::AcqRel);
                if call == 0 {
                    if let Some(tx) = self.entered_tx.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    if let Some(rx) = self.release_rx.lock().unwrap().take() {
                        let _ = rx.recv();
                    }
                } else {
                    *self.state.callback.lock().unwrap() = Some(on_event);
                }
                Ok(Box::new(FakeSubscription {
                    state: Arc::clone(&self.state),
                    stopped: false,
                }))
            }
        }

        let state = Arc::new(FakeBackendState::default());
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let watcher = Arc::new(TurboKeyWatcher::with_backend(
            Arc::new(GatedBackend {
                state: Arc::clone(&state),
                entered_tx: Mutex::new(Some(entered_tx)),
                release_rx: Mutex::new(Some(release_rx)),
            }),
            Arc::new(HotkeyCoordinator::default()),
        ));

        let w_bg = Arc::clone(&watcher);
        let starter = thread::spawn(move || w_bg.start());
        entered_rx.recv().expect("first start entered backend");

        // Concurrent duplicate start while first is in flight is a no-op.
        watcher.start().expect("concurrent duplicate start");
        assert_eq!(state.starts.load(Ordering::Acquire), 1);

        // Stop while first start is in flight, then immediately start a fresh session.
        watcher.stop();
        assert!(!watcher.is_running());
        watcher.start().expect("restart while first in flight");
        assert!(watcher.is_running());
        assert_eq!(state.starts.load(Ordering::Acquire), 2);

        // Unblock the stale first start: it must stop its own subscription and keep #2 running.
        release_tx.send(()).expect("release first start");
        starter.join().expect("join starter").expect("start ok");
        assert!(watcher.is_running());
        assert_eq!(state.stops.load(Ordering::Acquire), 1);

        drop(watcher);
        assert_eq!(state.stops.load(Ordering::Acquire), 2);
    }

    #[test]
    fn wmi_thread_subscription_stop_skips_self_join_on_worker_thread() {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let slot: Arc<Mutex<Option<WmiThreadSubscription>>> = Arc::new(Mutex::new(None));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();

        let flag_bg = Arc::clone(&stop_flag);
        let slot_bg = Arc::clone(&slot);
        let join = thread::spawn(move || {
            ready_rx.recv().expect("subscription installed");
            if let Some(mut sub) = slot_bg.lock().unwrap().take() {
                sub.stop();
                assert!(flag_bg.load(Ordering::Acquire));
            } else {
                panic!("subscription missing on worker thread");
            }
            let _ = done_tx.send(());
        });

        let (_sub_done_tx, sub_done_rx) = std::sync::mpsc::channel();
        *slot.lock().unwrap() = Some(WmiThreadSubscription {
            stop_flag,
            done: sub_done_rx,
            join: Some(join),
        });
        ready_tx.send(()).expect("signal worker");
        done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("self-stop on worker thread must return cleanly");
    }
}
