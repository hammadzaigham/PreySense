//! Battery charge-limit control, firmware calibration lifecycle, battery details,
//! and signed battery power telemetry.
//!
//! Safety invariants:
//! - Calibration uses exact `SetBatteryHealthControl(1, 2, 1/0, [0, 0, 0, 0, 0])`.
//! - Calibration requires `GetBatteryHealthControlStatus.uFunctionList & 0x02`,
//!   caller write qualification, readable firmware state, and AC power.
//! - Calibration and charge-limit operations share a single serialization mutex.
//! - Calibration NEVER mutates `Battery.ChargeLimitEnabled`.
//! - `can_apply_charge_limit` preserves the firmware-state and persisted
//!   `CalibrationInProgress` guard (including present-WMI-class `Unsupported`).
//! - Missing/relative/unknown battery power rates produce `None` (never `0.0`).
//!
//! Platform wiring hooks for `preysense-platform`:
//! - `BatteryWmiTransport`: `root\WMI:BatteryControl`
//!   (`GetBatteryHealthControlStatus`, `SetBatteryHealthControl`).
//! - `BatteryTelemetrySource`: `GetSystemPowerStatus`, `SetupDi*` battery
//!   interface enumeration (`GUID_DEVINTERFACE_BATTERY`), and
//!   `IOCTL_BATTERY_QUERY_TAG` / `INFORMATION` / `STATUS`.
//! - `BatterySleepGuard`: `PowerCreateRequest` / `PowerSetRequest(SystemRequired)`
//!   / `PowerClearRequest`.

use std::sync::{Arc, Mutex, MutexGuard};

use preysense_contracts::{
    BatteryCalibrationCapability as ContractCalibrationCapability, BatteryCalibrationState,
    BatteryTelemetry, PowerSourceKind, RuntimeCapabilityDescriptor, RuntimeCapabilityState,
    TelemetrySample,
};

/// Sentinel returned by `BATTERY_STATUS.Rate` when firmware cannot report charge rate.
pub const BATTERY_UNKNOWN_RATE: i32 = i32::MIN; // 0x8000_0000
/// `BATTERY_INFORMATION.Capabilities` bit indicating relative (non-mWh) units.
pub const BATTERY_CAPACITY_RELATIVE: u32 = 0x4000_0000;
/// `BATTERY_INFORMATION.Capabilities` bit indicating a primary system battery.
pub const BATTERY_SYSTEM_BATTERY: u32 = 0x8000_0000;
/// `BATTERY_STATUS.PowerState` bit indicating AC line online.
pub const BATTERY_POWER_ON_LINE: u32 = 0x0000_0001;

/// `uFunctionList` bit 1 (`0x02`) advertising Acer Battery Calibration support.
pub const BATTERY_CALIBRATION_FUNCTION_BIT: u8 = 0x02;
/// `uFunctionMask` for charge-limit mode (`SetBatteryHealthControl(1, 1, 0/1, [0;5])`).
pub const BATTERY_CHARGE_LIMIT_FUNCTION_MASK: u8 = 0x01;
/// `uFunctionMask` for Battery Calibration (`SetBatteryHealthControl(1, 2, 0/1, [0;5])`).
pub const BATTERY_CALIBRATION_FUNCTION_MASK: u8 = 0x02;
/// Acer WMI event category for Battery Calibration completion/interruption.
pub const BATTERY_CALIBRATION_EVENT_CATEGORY: u8 = 0x0B;

/// `APGeAction` response bit indicating USB Power-Off Charging is disabled.
pub const USB_CHARGING_DISABLE_BIT: u64 = 0x1000;

/// Encodes a validated USB Power-Off Charging cutoff percentage (`0`, `10`, `20`, or `30`)
/// into the `APGeAction.SetFunction` (`0x04`) payload matching `WmiController.cs`:
/// - `0`  -> `663_300`   (`0x0A_1F04`)
/// - `10` -> `659_204`   (`0x0A_0F04`)
/// - `20` -> `1_314_564` (`0x14_0F04`)
/// - `30` -> `1_969_924` (`0x1E_0F04`)
///
/// Returns `None` for any unsupported percentage.
pub const fn encode_usb_charging_level(percent: u8) -> Option<u64> {
    match percent {
        0 => Some(663_300),
        10 => Some(659_204),
        20 => Some(1_314_564),
        30 => Some(1_969_924),
        _ => None,
    }
}

/// Strictly decodes an `APGeAction.GetFunction(0x04)` USB Power-Off Charging status word,
/// matching `WmiController.DecodeUsbChargingLevel`.
///
/// Requires `(status & !0x1000)` to match a recognized cutoff payload (`659_200`, `1_314_560`,
/// or `1_969_920`) so errors, non-zero status bytes, or unknown packets never decode as `0` (Off).
pub const fn decode_usb_charging_level(status: u64) -> Option<u8> {
    let cutoff = match status & !USB_CHARGING_DISABLE_BIT {
        659_200 => 10,
        1_314_560 => 20,
        1_969_920 => 30,
        _ => return None,
    };
    if (status & USB_CHARGING_DISABLE_BIT) != 0 {
        Some(0)
    } else {
        Some(cutoff)
    }
}

const MILLIWATTS_PER_WATT: f64 = 1000.0;
const ZERO_DISPLAY_EPSILON_WATTS: f64 = 0.05;

// ---------------------------------------------------------------------------
// Power telemetry
// ---------------------------------------------------------------------------

/// High-level battery charge/discharge state derived from signed rate and AC state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BatteryPowerState {
    #[default]
    Unavailable = 0,
    Charging,
    Discharging,
    DischargingOnAc,
    Idle,
}

/// Interpreted battery power reading. `power_watts` is signed (positive = charging,
/// negative = discharging, `0.0` = truly idle, `None` = unavailable).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BatteryPowerReading {
    pub power_watts: Option<f64>,
    pub rate_milliwatts: Option<i32>,
    pub is_ac_connected: bool,
    pub battery_percent: Option<f32>,
    pub state: BatteryPowerState,
    pub is_relative_units: bool,
    pub is_unsupported: bool,
    pub has_battery: bool,
    pub remaining_mwh: Option<u32>,
    pub voltage_mv: Option<u32>,
    pub runtime_seconds: Option<i32>,
}

impl BatteryPowerReading {
    /// Returns an explicitly unavailable reading without fabricating zero watts.
    pub const fn unavailable() -> Self {
        Self {
            power_watts: None,
            rate_milliwatts: None,
            is_ac_connected: false,
            battery_percent: None,
            state: BatteryPowerState::Unavailable,
            is_relative_units: false,
            is_unsupported: false,
            has_battery: false,
            remaining_mwh: None,
            voltage_mv: None,
            runtime_seconds: None,
        }
    }

    /// Formats the signed battery rate for UI display (`"—"` when unavailable).
    pub fn formatted_watts(&self) -> String {
        format_signed_watts(self.power_watts)
    }

    /// Converts this reading into the shared `preysense-contracts` telemetry struct.
    /// Unavailable fields remain `TelemetrySample::unavailable` (never fabricated zero).
    pub fn to_telemetry(&self, timestamp_ns: u64) -> BatteryTelemetry {
        let percent = match self.battery_percent {
            Some(p) if p.is_finite() => TelemetrySample::fresh(p, timestamp_ns),
            _ => TelemetrySample::unavailable(timestamp_ns),
        };
        let power_watts = match self.power_watts {
            Some(w) if w.is_finite() => TelemetrySample::fresh(w as f32, timestamp_ns),
            _ => TelemetrySample::unavailable(timestamp_ns),
        };
        let power_source = if self.is_ac_connected {
            PowerSourceKind::Ac
        } else if self.has_battery {
            PowerSourceKind::Battery
        } else {
            PowerSourceKind::Unknown
        };
        BatteryTelemetry {
            percent,
            power_source,
            power_watts,
        }
    }
}

/// Raw snapshot for one enumerated system battery device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryDeviceStatus {
    pub capabilities: u32,
    pub power_state: u32,
    pub rate_milliwatts: i32,
    pub is_system_battery: bool,
    pub remaining_mwh: Option<u32>,
    pub voltage_mv: Option<u32>,
}

/// System-wide power summary (from `GetSystemPowerStatus` or fake test source).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SystemPowerInfo {
    pub is_valid: bool,
    pub is_ac_connected: bool,
    pub battery_percent: Option<f32>,
    pub runtime_seconds: Option<i32>,
}

/// Formats signed battery power in watts using Unicode minus (`U+2212`).
pub fn format_signed_watts(power_watts: Option<f64>) -> String {
    let Some(watts) = power_watts else {
        return "—".to_string();
    };
    if !watts.is_finite() {
        return "—".to_string();
    }
    if watts.abs() < ZERO_DISPLAY_EPSILON_WATTS {
        return "0.0 W".to_string();
    }
    let magnitude = watts.abs();
    if watts > 0.0 {
        format!("+{magnitude:.1} W")
    } else {
        format!("−{magnitude:.1} W")
    }
}

/// Interprets a single raw battery milliwatt rate and capability bitmask.
pub fn interpret_battery_rate(
    raw_rate_mw: i32,
    capabilities: u32,
    is_ac_connected: bool,
    battery_percent: Option<f32>,
    has_battery: bool,
) -> BatteryPowerReading {
    if !has_battery {
        return BatteryPowerReading {
            is_ac_connected,
            battery_percent,
            is_unsupported: true,
            has_battery: false,
            ..BatteryPowerReading::unavailable()
        };
    }

    if (capabilities & BATTERY_CAPACITY_RELATIVE) != 0 {
        return BatteryPowerReading {
            is_ac_connected,
            battery_percent,
            is_relative_units: true,
            is_unsupported: true,
            has_battery: true,
            ..BatteryPowerReading::unavailable()
        };
    }

    if raw_rate_mw == BATTERY_UNKNOWN_RATE {
        return BatteryPowerReading {
            is_ac_connected,
            battery_percent,
            has_battery: true,
            ..BatteryPowerReading::unavailable()
        };
    }

    let state = if raw_rate_mw > 0 {
        BatteryPowerState::Charging
    } else if raw_rate_mw < 0 {
        if is_ac_connected {
            BatteryPowerState::DischargingOnAc
        } else {
            BatteryPowerState::Discharging
        }
    } else {
        BatteryPowerState::Idle
    };

    BatteryPowerReading {
        power_watts: Some(f64::from(raw_rate_mw) / MILLIWATTS_PER_WATT),
        rate_milliwatts: Some(raw_rate_mw),
        is_ac_connected,
        battery_percent,
        state,
        is_relative_units: false,
        is_unsupported: false,
        has_battery: true,
        remaining_mwh: None,
        voltage_mv: None,
        runtime_seconds: None,
    }
}

/// Aggregates one or more battery device statuses with system power status.
pub fn aggregate_battery_power(
    devices: &[BatteryDeviceStatus],
    system_power: SystemPowerInfo,
) -> BatteryPowerReading {
    let mut ac_connected = system_power.is_valid && system_power.is_ac_connected;
    let percent = if system_power.is_valid {
        system_power.battery_percent
    } else {
        None
    };

    if devices.is_empty() {
        return interpret_battery_rate(BATTERY_UNKNOWN_RATE, 0, ac_connected, percent, false);
    }

    let mut any_battery = false;
    let mut any_relative = false;
    let mut any_valid_rate = false;
    let mut total_rate_mw: i64 = 0;

    for dev in devices {
        if !dev.is_system_battery {
            continue;
        }
        any_battery = true;
        if !system_power.is_valid && (dev.power_state & BATTERY_POWER_ON_LINE) != 0 {
            ac_connected = true;
        }
        if (dev.capabilities & BATTERY_CAPACITY_RELATIVE) != 0 {
            any_relative = true;
            continue;
        }
        if dev.rate_milliwatts == BATTERY_UNKNOWN_RATE {
            continue;
        }
        any_valid_rate = true;
        total_rate_mw += i64::from(dev.rate_milliwatts);
    }

    if !any_battery {
        return interpret_battery_rate(BATTERY_UNKNOWN_RATE, 0, ac_connected, percent, false);
    }

    let single_system_device = if devices.len() == 1 && devices[0].is_system_battery {
        Some(devices[0])
    } else {
        None
    };

    if !any_valid_rate {
        return BatteryPowerReading {
            power_watts: None,
            rate_milliwatts: None,
            is_ac_connected: ac_connected,
            battery_percent: percent,
            state: BatteryPowerState::Unavailable,
            is_relative_units: any_relative,
            is_unsupported: any_relative,
            has_battery: true,
            remaining_mwh: single_system_device
                .map(|d| d.remaining_mwh)
                .unwrap_or(None),
            voltage_mv: single_system_device.map(|d| d.voltage_mv).unwrap_or(None),
            runtime_seconds: system_power.runtime_seconds,
        };
    }

    let clamped_rate = total_rate_mw.clamp(i64::from(i32::MIN) + 1, i64::from(i32::MAX)) as i32;
    let mut reading = interpret_battery_rate(clamped_rate, 0, ac_connected, percent, true);
    if let Some(dev) = single_system_device {
        reading.remaining_mwh = dev.remaining_mwh;
        reading.voltage_mv = dev.voltage_mv;
    }
    reading.runtime_seconds = system_power.runtime_seconds;
    reading
}

/// Raw status tuple returned by `BatteryDeviceHandle::try_query_status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawBatteryStatus {
    pub power_state: u32,
    pub rate_milliwatts: i32,
    pub remaining_mwh: Option<u32>,
    pub voltage_mv: Option<u32>,
}

/// Handle to one opened battery device (`IOCTL_BATTERY_QUERY_*` seam).
pub trait BatteryDeviceHandle: Send {
    fn try_query_tag(&mut self) -> Option<u32>;
    fn try_query_information(&mut self, tag: u32) -> Option<u32>;
    fn try_query_status(&mut self, tag: u32) -> Option<RawBatteryStatus>;
}

/// Abstract battery telemetry provider (`GetSystemPowerStatus` + `SetupDi*` seam).
pub trait BatteryTelemetrySource: Send {
    fn system_power_info(&mut self) -> SystemPowerInfo;
    fn enumerate_device_paths(&mut self) -> Vec<String>;
    fn open_device(&mut self, device_path: &str) -> Option<Box<dyn BatteryDeviceHandle>>;
}

struct CachedBatteryDevice {
    handle: Box<dyn BatteryDeviceHandle>,
    tag: u32,
    capabilities: u32,
    has_info: bool,
}

/// Stateful battery power reader that caches device handles/tags and retries once
/// on tag change (battery swap or sleep/resume) or full re-enumeration.
pub struct BatteryPowerReader<T: BatteryTelemetrySource> {
    source: T,
    cached_devices: Vec<CachedBatteryDevice>,
    enumerated: bool,
}

impl<T: BatteryTelemetrySource + std::fmt::Debug> std::fmt::Debug for BatteryPowerReader<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BatteryPowerReader")
            .field("source", &self.source)
            .field("cached_device_count", &self.cached_devices.len())
            .field("enumerated", &self.enumerated)
            .finish()
    }
}

impl<T: BatteryTelemetrySource> BatteryPowerReader<T> {
    pub fn new(source: T) -> Self {
        Self {
            source,
            cached_devices: Vec::new(),
            enumerated: false,
        }
    }

    /// Reads the latest aggregated battery power snapshot.
    pub fn read(&mut self) -> BatteryPowerReading {
        let system_power = self.source.system_power_info();
        let statuses = match self.try_read_cached() {
            Some(list) => list,
            None => {
                self.invalidate_cache();
                self.try_read_cached().unwrap_or_default()
            }
        };
        aggregate_battery_power(&statuses, system_power)
    }

    /// Drops cached device handles and tags so the next read re-enumerates.
    pub fn invalidate_cache(&mut self) {
        self.cached_devices.clear();
        self.enumerated = false;
    }

    pub fn source(&self) -> &T {
        &self.source
    }

    pub fn source_mut(&mut self) -> &mut T {
        &mut self.source
    }

    fn try_read_cached(&mut self) -> Option<Vec<BatteryDeviceStatus>> {
        if !self.enumerated {
            self.enumerated = true;
            for path in self.source.enumerate_device_paths() {
                if let Some(handle) = self.source.open_device(&path) {
                    self.cached_devices.push(CachedBatteryDevice {
                        handle,
                        tag: 0,
                        capabilities: 0,
                        has_info: false,
                    });
                }
            }
        }

        if self.cached_devices.is_empty() {
            return Some(Vec::new());
        }

        let mut statuses = Vec::with_capacity(self.cached_devices.len());
        for dev in &mut self.cached_devices {
            if dev.tag == 0 {
                let tag = dev.handle.try_query_tag()?;
                if tag == 0 {
                    return None;
                }
                dev.tag = tag;
                dev.has_info = false;
            }

            if !dev.has_info {
                dev.capabilities = dev.handle.try_query_information(dev.tag)?;
                dev.has_info = true;
            }

            let raw = match dev.handle.try_query_status(dev.tag) {
                Some(status) => status,
                None => {
                    // Tag may have changed across sleep/resume or battery swap; refresh once.
                    dev.tag = 0;
                    dev.has_info = false;
                    let new_tag = dev.handle.try_query_tag()?;
                    if new_tag == 0 {
                        return None;
                    }
                    dev.tag = new_tag;
                    dev.capabilities = dev.handle.try_query_information(dev.tag)?;
                    dev.has_info = true;
                    dev.handle.try_query_status(dev.tag)?
                }
            };

            let is_system_battery = (dev.capabilities & BATTERY_SYSTEM_BATTERY) != 0;
            let remaining_mwh = if (dev.capabilities & BATTERY_CAPACITY_RELATIVE) == 0 {
                raw.remaining_mwh
            } else {
                None
            };
            statuses.push(BatteryDeviceStatus {
                capabilities: dev.capabilities,
                power_state: raw.power_state,
                rate_milliwatts: raw.rate_milliwatts,
                is_system_battery,
                remaining_mwh,
                voltage_mv: raw.voltage_mv,
            });
        }

        Some(statuses)
    }
}

// ---------------------------------------------------------------------------
// Battery details
// ---------------------------------------------------------------------------

/// Static capacity and cycle count snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BatteryHealthInfo {
    pub design_mwh: Option<u32>,
    pub full_charge_mwh: Option<u32>,
    pub cycles: Option<u32>,
}

/// Static battery details (WMI `BatteryStaticData`, `Win32_Battery`, and health probe).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BatteryDetails {
    pub design_mwh: Option<u32>,
    pub full_charge_mwh: Option<u32>,
    pub cycles: Option<u32>,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub chemistry: Option<String>,
}

impl BatteryDetails {
    /// Returns full-charge capacity as a percentage of design capacity when both are positive.
    pub fn health_percent(&self) -> Option<f64> {
        match (self.design_mwh, self.full_charge_mwh) {
            (Some(design), Some(full)) if design > 0 && full > 0 => {
                Some(f64::from(full) * 100.0 / f64::from(design))
            }
            _ => None,
        }
    }
}

/// Maps `Win32_Battery.Chemistry` SMBIOS code to display label.
pub const fn decode_battery_chemistry(code: u16) -> Option<&'static str> {
    match code {
        3 => Some("Pb-acid"),
        4 => Some("NiCd"),
        5 => Some("NiMH"),
        6 => Some("Li-ion"),
        7 => Some("Zn-air"),
        8 => Some("Li-poly"),
        _ => None,
    }
}

/// Abstract provider for static battery metadata (`BatteryStaticData` / `Win32_Battery`).
pub trait BatteryDetailsSource: Send {
    fn read_health_info(&self) -> BatteryHealthInfo;
    fn read_static_identity(&self) -> (Option<String>, Option<String>);
    fn read_chemistry_code(&self) -> Option<u16>;
}

/// Collects static battery details from the supplied source, trimming whitespace strings.
pub fn read_battery_details(source: &dyn BatteryDetailsSource) -> BatteryDetails {
    let health = source.read_health_info();
    let (manufacturer, model) = source.read_static_identity();
    let chemistry = source
        .read_chemistry_code()
        .and_then(decode_battery_chemistry)
        .map(str::to_string);

    let trim_non_empty = |s: Option<String>| -> Option<String> {
        s.and_then(|v| {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        })
    };

    BatteryDetails {
        design_mwh: health.design_mwh,
        full_charge_mwh: health.full_charge_mwh,
        cycles: health.cycles,
        manufacturer: trim_non_empty(manufacturer),
        model: trim_non_empty(model),
        chemistry,
    }
}

// ---------------------------------------------------------------------------
// Charge limit & calibration contract
// ---------------------------------------------------------------------------

/// Charge limit mode persisted in `Battery.ChargeLimitEnabled`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum BatteryChargeLimitMode {
    #[default]
    Full = 0,
    Optimized = 1,
}

impl BatteryChargeLimitMode {
    pub const fn normalize(raw: i32) -> Self {
        if raw == 1 {
            Self::Optimized
        } else {
            Self::Full
        }
    }

    pub const fn from_enabled(enabled: bool) -> Self {
        if enabled { Self::Optimized } else { Self::Full }
    }

    pub const fn is_enabled(self) -> bool {
        matches!(self, Self::Optimized)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Full => "100%",
            Self::Optimized => "80%",
        }
    }
}

/// Exact arguments sent to `root\WMI:BatteryControl.SetBatteryHealthControl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SetBatteryHealthControlArgs {
    pub battery_no: u8,
    pub function_mask: u8,
    pub function_status: u8,
    pub reserved_in: [u8; 5],
}

/// Builds the verified `SetBatteryHealthControl` argument tuple (`uBatteryNo = 1`, `uReservedIn = [0; 5]`).
pub const fn build_set_battery_health_control_args(
    function_mask: u8,
    function_status: u8,
) -> SetBatteryHealthControlArgs {
    SetBatteryHealthControlArgs {
        battery_no: 1,
        function_mask,
        function_status,
        reserved_in: [0; 5],
    }
}

/// Builds the charge-limit command (`SetBatteryHealthControl(1, 1, 1/0, [0; 5])`).
pub const fn build_battery_mode_args(mode: BatteryChargeLimitMode) -> SetBatteryHealthControlArgs {
    build_set_battery_health_control_args(BATTERY_CHARGE_LIMIT_FUNCTION_MASK, mode as u8)
}

/// Builds the exact Battery Calibration command (`SetBatteryHealthControl(1, 2, 1/0, [0; 5])`).
pub const fn build_battery_calibration_args(enable: bool) -> SetBatteryHealthControlArgs {
    build_set_battery_health_control_args(
        BATTERY_CALIBRATION_FUNCTION_MASK,
        if enable { 1 } else { 0 },
    )
}

/// Outcome reported by Acer WMI event `0x0B` (`byte1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BatteryCalibrationEventOutcome {
    FailedOrInterrupted = 0,
    Succeeded = 1,
}

/// Parses an Acer WMI Battery Calibration event (`category == 0x0B`, `sub_event_id` 0 or 1).
pub const fn try_parse_calibration_event(
    category: u8,
    sub_event_id: u8,
) -> Option<BatteryCalibrationEventOutcome> {
    if category != BATTERY_CALIBRATION_EVENT_CATEGORY {
        return None;
    }
    match sub_event_id {
        0 => Some(BatteryCalibrationEventOutcome::FailedOrInterrupted),
        1 => Some(BatteryCalibrationEventOutcome::Succeeded),
        _ => None,
    }
}

/// Firmware-reported state from `root\WMI:BatteryControl.GetBatteryHealthControlStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum BatteryHealthControlState {
    Full = 0,
    Optimized = 1,
    Calibration = 2,
    Unsupported = 3,
    #[default]
    Unknown = 4,
    TemporarilyInaccessible = 5,
}

/// Read-only firmware battery-control status snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryHealthControlReading {
    pub state: BatteryHealthControlState,
    pub raw_status_byte: Option<u8>,
    pub return_code: Option<u16>,
    pub is_wmi_class_present: bool,
    pub detail: String,
    pub function_list_mask: Option<u8>,
}

impl BatteryHealthControlReading {
    /// True when `GetBatteryHealthControlStatus.uFunctionList` advertises bit 1 (`0x02`),
    /// matching Acer `AcerCCAgent`'s Battery Calibration capability check.
    pub const fn is_calibration_supported(&self) -> bool {
        match self.function_list_mask {
            Some(mask) => (mask & BATTERY_CALIBRATION_FUNCTION_BIT) != 0,
            None => false,
        }
    }

    pub fn unsupported(is_wmi_class_present: bool, detail: impl Into<String>) -> Self {
        Self {
            state: BatteryHealthControlState::Unsupported,
            raw_status_byte: None,
            return_code: None,
            is_wmi_class_present,
            detail: detail.into(),
            function_list_mask: None,
        }
    }

    pub fn temporarily_inaccessible(detail: impl Into<String>) -> Self {
        Self {
            state: BatteryHealthControlState::TemporarilyInaccessible,
            raw_status_byte: None,
            return_code: None,
            is_wmi_class_present: true,
            detail: detail.into(),
            function_list_mask: None,
        }
    }
}

/// Variant-typed WMI property value passed to `decode_health_control_status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatteryWmiValue {
    Null,
    Bool(bool),
    U8(u8),
    U16(u16),
    I32(i32),
    U32(u32),
    Bytes(Vec<u8>),
    U16s(Vec<u16>),
}

/// Decodes raw `GetBatteryHealthControlStatus` outputs into a typed reading.
pub fn decode_health_control_status(
    u_function_status: &BatteryWmiValue,
    u_return: &BatteryWmiValue,
    return_value: &BatteryWmiValue,
    is_wmi_class_present: bool,
    u_function_list: &BatteryWmiValue,
) -> BatteryHealthControlReading {
    let firmware_return: Option<u16> = match u_return {
        BatteryWmiValue::U16(us) => Some(*us),
        BatteryWmiValue::U8(b) => Some(u16::from(*b)),
        BatteryWmiValue::Bytes(bytes) if bytes.len() >= 2 => {
            Some(u16::from(bytes[0]) | (u16::from(bytes[1]) << 8))
        }
        BatteryWmiValue::Bytes(bytes) if bytes.len() == 1 => Some(u16::from(bytes[0])),
        BatteryWmiValue::I32(i) if (0..=i32::from(u16::MAX)).contains(i) => Some(*i as u16),
        BatteryWmiValue::U32(u) if *u <= u32::from(u16::MAX) => Some(*u as u16),
        _ => None,
    };

    let function_list_mask: Option<u8> = match u_function_list {
        BatteryWmiValue::U8(b) => Some(*b),
        BatteryWmiValue::U16(us) if *us <= u16::from(u8::MAX) => Some(*us as u8),
        BatteryWmiValue::I32(i) if (0..=i32::from(u8::MAX)).contains(i) => Some(*i as u8),
        BatteryWmiValue::U32(u) if *u <= u32::from(u8::MAX) => Some(*u as u8),
        BatteryWmiValue::Bytes(bytes) if !bytes.is_empty() => Some(bytes[0]),
        _ => None,
    };

    let wmi_accepted = matches!(
        return_value,
        BatteryWmiValue::Null
            | BatteryWmiValue::Bool(true)
            | BatteryWmiValue::U32(0)
            | BatteryWmiValue::I32(0)
    );

    if !wmi_accepted || firmware_return.is_some_and(|code| code != 0) {
        return BatteryHealthControlReading {
            state: BatteryHealthControlState::Unknown,
            raw_status_byte: None,
            return_code: firmware_return,
            is_wmi_class_present,
            detail: format!(
                "GetBatteryHealthControlStatus returned uReturn={firmware_return:?}, ReturnValue={return_value:?}."
            ),
            function_list_mask,
        };
    }

    let status_byte: Option<u8> = match u_function_status {
        BatteryWmiValue::Bytes(bytes) if bytes.len() > 1 && bytes[1] == 1 => Some(2),
        BatteryWmiValue::Bytes(bytes) if !bytes.is_empty() => Some(bytes[0]),
        BatteryWmiValue::U16s(ushorts) if ushorts.len() > 1 && ushorts[1] == 1 => Some(2),
        BatteryWmiValue::U16s(ushorts)
            if !ushorts.is_empty() && ushorts[0] <= u16::from(u8::MAX) =>
        {
            Some(ushorts[0] as u8)
        }
        BatteryWmiValue::U8(b) => Some(*b),
        BatteryWmiValue::I32(i) if (0..=i32::from(u8::MAX)).contains(i) => Some(*i as u8),
        _ => None,
    };

    let Some(byte) = status_byte else {
        return BatteryHealthControlReading {
            state: BatteryHealthControlState::Unknown,
            raw_status_byte: None,
            return_code: firmware_return,
            is_wmi_class_present,
            detail: "GetBatteryHealthControlStatus returned no status byte.".to_string(),
            function_list_mask,
        };
    };

    let (state, detail) = match byte {
        0 => (
            BatteryHealthControlState::Full,
            "Firmware reports Full (100%) mode.".to_string(),
        ),
        1 => (
            BatteryHealthControlState::Optimized,
            "Firmware reports Optimized (80%) charge-limit mode.".to_string(),
        ),
        2 => (
            BatteryHealthControlState::Calibration,
            "Firmware reports Battery Calibration mode active.".to_string(),
        ),
        other => (
            BatteryHealthControlState::Unknown,
            format!("Firmware returned unrecognized BatteryControl status byte 0x{other:02X}."),
        ),
    };

    BatteryHealthControlReading {
        state,
        raw_status_byte: Some(byte),
        return_code: firmware_return,
        is_wmi_class_present,
        detail,
        function_list_mask,
    }
}

/// Separates WMI class presence, read capability, calibration write qualification,
/// and runtime availability for Acer Battery Calibration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryCalibrationCapability {
    pub has_battery_control_wmi_class: bool,
    pub can_read_health_control_status: bool,
    pub is_calibration_write_qualified: bool,
    pub runtime_state: RuntimeCapabilityState,
    pub reason: String,
}

impl BatteryCalibrationCapability {
    /// Projects into the shared `preysense-contracts` capability descriptor.
    pub fn to_contract(
        &self,
        current_state: BatteryHealthControlState,
    ) -> ContractCalibrationCapability {
        let state = if !self.has_battery_control_wmi_class || !self.is_calibration_write_qualified {
            BatteryCalibrationState::Unsupported
        } else {
            match current_state {
                BatteryHealthControlState::Calibration => BatteryCalibrationState::Active,
                BatteryHealthControlState::Full | BatteryHealthControlState::Optimized => {
                    BatteryCalibrationState::Idle
                }
                BatteryHealthControlState::Unsupported => BatteryCalibrationState::Unsupported,
                BatteryHealthControlState::Unknown
                | BatteryHealthControlState::TemporarilyInaccessible => {
                    BatteryCalibrationState::Failed
                }
            }
        };
        let capability = match self.runtime_state {
            RuntimeCapabilityState::Available => RuntimeCapabilityDescriptor::available(
                self.is_calibration_write_qualified,
                Some(self.reason.clone()),
            ),
            RuntimeCapabilityState::TemporarilyInaccessible => {
                RuntimeCapabilityDescriptor::temporarily_inaccessible(
                    self.has_battery_control_wmi_class,
                    self.is_calibration_write_qualified,
                    Some(self.reason.clone()),
                    false,
                )
            }
            RuntimeCapabilityState::Unavailable => RuntimeCapabilityDescriptor::unavailable(
                self.has_battery_control_wmi_class,
                self.is_calibration_write_qualified,
                Some(self.reason.clone()),
            ),
        };
        ContractCalibrationCapability {
            capability,
            state,
            requires_ac: true,
        }
    }
}

/// Result of a pre-flight check for starting Battery Calibration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryCalibrationPreflightResult {
    pub can_start: bool,
    pub reason: String,
}

/// Result of a Battery Calibration start or stop attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryCalibrationStartResult {
    pub started: bool,
    pub capability: BatteryCalibrationCapability,
    pub reading: Option<BatteryHealthControlReading>,
    pub message: String,
}

/// Evaluates Battery Calibration capability from a status reading and qualification flag.
pub fn evaluate_calibration_capability(
    reading: &BatteryHealthControlReading,
    is_calibration_write_qualified: bool,
) -> BatteryCalibrationCapability {
    if !reading.is_wmi_class_present || reading.state == BatteryHealthControlState::Unsupported {
        return BatteryCalibrationCapability {
            has_battery_control_wmi_class: false,
            can_read_health_control_status: false,
            is_calibration_write_qualified: false,
            runtime_state: RuntimeCapabilityState::Unavailable,
            reason: reading.detail.clone(),
        };
    }

    if reading.state == BatteryHealthControlState::TemporarilyInaccessible {
        return BatteryCalibrationCapability {
            has_battery_control_wmi_class: true,
            can_read_health_control_status: false,
            is_calibration_write_qualified: false,
            runtime_state: RuntimeCapabilityState::TemporarilyInaccessible,
            reason: reading.detail.clone(),
        };
    }

    let can_read = matches!(
        reading.state,
        BatteryHealthControlState::Full
            | BatteryHealthControlState::Optimized
            | BatteryHealthControlState::Calibration
    );

    if !is_calibration_write_qualified {
        let reason = match reading.function_list_mask {
            Some(mask) if (mask & BATTERY_CALIBRATION_FUNCTION_BIT) == 0 => format!(
                "Firmware BatteryControl uFunctionList (0x{mask:02X}) does not advertise Battery Calibration support."
            ),
            _ => "Battery Calibration is not supported or verified on this firmware.".to_string(),
        };
        return BatteryCalibrationCapability {
            has_battery_control_wmi_class: true,
            can_read_health_control_status: can_read,
            is_calibration_write_qualified: false,
            runtime_state: if can_read {
                RuntimeCapabilityState::Available
            } else {
                RuntimeCapabilityState::Unavailable
            },
            reason,
        };
    }

    BatteryCalibrationCapability {
        has_battery_control_wmi_class: true,
        can_read_health_control_status: can_read,
        is_calibration_write_qualified: true,
        runtime_state: if can_read {
            RuntimeCapabilityState::Available
        } else {
            RuntimeCapabilityState::TemporarilyInaccessible
        },
        reason: reading.detail.clone(),
    }
}

/// Evaluates whether Battery Calibration can safely start right now.
pub fn evaluate_calibration_preflight(
    power_reading: Option<&BatteryPowerReading>,
    health_reading: Option<&BatteryHealthControlReading>,
    capability: &BatteryCalibrationCapability,
) -> BatteryCalibrationPreflightResult {
    if !capability.has_battery_control_wmi_class {
        return BatteryCalibrationPreflightResult {
            can_start: false,
            reason: "BatteryControl WMI interface is not present on this system.".to_string(),
        };
    }
    if capability.runtime_state == RuntimeCapabilityState::TemporarilyInaccessible {
        return BatteryCalibrationPreflightResult {
            can_start: false,
            reason: "BatteryControl WMI interface is temporarily inaccessible.".to_string(),
        };
    }
    let Some(health) = health_reading.filter(|_| capability.can_read_health_control_status) else {
        return BatteryCalibrationPreflightResult {
            can_start: false,
            reason: "Firmware battery-control state could not be read.".to_string(),
        };
    };
    if health.state == BatteryHealthControlState::Calibration {
        return BatteryCalibrationPreflightResult {
            can_start: false,
            reason: "Battery calibration is already active in firmware.".to_string(),
        };
    }
    if !capability.is_calibration_write_qualified {
        return BatteryCalibrationPreflightResult {
            can_start: false,
            reason: capability.reason.clone(),
        };
    }
    if !health.is_calibration_supported() {
        return BatteryCalibrationPreflightResult {
            can_start: false,
            reason: "Firmware BatteryControl uFunctionList does not advertise bit 0x02."
                .to_string(),
        };
    }
    let Some(power) = power_reading else {
        return BatteryCalibrationPreflightResult {
            can_start: false,
            reason: "No battery detected.".to_string(),
        };
    };
    if power.is_unsupported || !power.has_battery {
        return BatteryCalibrationPreflightResult {
            can_start: false,
            reason: "No battery detected.".to_string(),
        };
    }
    if !power.is_ac_connected {
        return BatteryCalibrationPreflightResult {
            can_start: false,
            reason: "Connect AC power before starting battery calibration.".to_string(),
        };
    }

    BatteryCalibrationPreflightResult {
        can_start: true,
        reason: "Pre-flight checks passed.".to_string(),
    }
}

/// True only when firmware transitioned out of `Calibration` to `Full` or `Optimized`.
pub const fn has_exited_calibration(
    previous_state: BatteryHealthControlState,
    current_state: BatteryHealthControlState,
) -> bool {
    matches!(previous_state, BatteryHealthControlState::Calibration)
        && matches!(
            current_state,
            BatteryHealthControlState::Full | BatteryHealthControlState::Optimized
        )
}

/// Guards charge-limit writes against interrupting an active or indeterminate calibration.
/// An unavailable status method on a present WMI class cannot prove calibration ended.
pub const fn can_apply_charge_limit(
    reading: &BatteryHealthControlReading,
    persisted_calibration_in_progress: bool,
    sleep_guard_active: bool,
) -> bool {
    match reading.state {
        BatteryHealthControlState::Full | BatteryHealthControlState::Optimized => true,
        BatteryHealthControlState::Unsupported => {
            if !reading.is_wmi_class_present {
                true
            } else {
                !persisted_calibration_in_progress && !sleep_guard_active
            }
        }
        BatteryHealthControlState::Calibration
        | BatteryHealthControlState::Unknown
        | BatteryHealthControlState::TemporarilyInaccessible => false,
    }
}

/// Formats a UTC Unix timestamp in milliseconds as `"MMM d, yyyy"` (matching C# display).
pub fn format_last_calibrated(last_calibrated_unix_ms: Option<i64>, never_text: &str) -> String {
    let Some(ms) = last_calibrated_unix_ms else {
        return never_text.to_string();
    };
    let days = ms.div_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month_name = MONTHS[(month.clamp(1, 12) - 1) as usize];
    format!("{month_name} {day}, {year}")
}

/// Howard Hinnant's Gregorian calendar conversion from Unix epoch day count.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

// ---------------------------------------------------------------------------
// Serialized battery service traits & coordinator
// ---------------------------------------------------------------------------

/// Abstract `root\WMI:BatteryControl` transport seam.
pub trait BatteryWmiTransport: Send {
    fn read_health_control_status(&mut self) -> BatteryHealthControlReading;
    fn set_battery_health_control(&mut self, args: SetBatteryHealthControlArgs) -> bool;
}

/// Persistence seam mapping to `preysense.json` `Battery` section.
/// Calibration methods MUST never touch `charge_limit_enabled`.
pub trait BatteryConfigStore: Send {
    fn read_charge_limit_enabled(&self) -> Option<bool>;
    fn write_charge_limit_enabled(&mut self, enabled: bool) -> Result<(), String>;
    fn read_calibration_in_progress(&self) -> Option<bool>;
    fn write_calibration_in_progress(&mut self, active: bool) -> Result<(), String>;
    fn write_last_calibrated_unix_ms(&mut self, unix_ms: i64) -> Result<(), String>;
}

/// OS sleep-prevention seam (`PowerCreateRequest` / `PowerSetRequest(SystemRequired)`).
pub trait BatterySleepGuard: Send {
    fn is_active(&self) -> bool;
    fn acquire(&mut self) -> bool;
    fn release(&mut self);
    fn refresh(&mut self) -> bool {
        if self.is_active() {
            self.release();
        }
        self.acquire()
    }
}

struct BatteryServiceInner<W, C, S> {
    wmi: W,
    config: C,
    sleep_guard: S,
}

/// Thread-safe, strictly serialized battery charge-limit and calibration service.
///
/// Cloning shares the exact same internal `Mutex`, guaranteeing that concurrent
/// charge-limit writes, calibration start/stop calls, event handling, and live
/// firmware reconciliation can never interleave.
pub struct BatteryService<W, C, S> {
    inner: Arc<Mutex<BatteryServiceInner<W, C, S>>>,
}

impl<W, C, S> Clone for BatteryService<W, C, S> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<W, C, S> std::fmt::Debug for BatteryService<W, C, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BatteryService").finish_non_exhaustive()
    }
}

impl<W, C, S> BatteryService<W, C, S>
where
    W: BatteryWmiTransport,
    C: BatteryConfigStore,
    S: BatterySleepGuard,
{
    pub fn new(wmi: W, config: C, sleep_guard: S) -> Self {
        Self {
            inner: Arc::new(Mutex::new(BatteryServiceInner {
                wmi,
                config,
                sleep_guard,
            })),
        }
    }

    fn lock_inner(&self) -> MutexGuard<'_, BatteryServiceInner<W, C, S>> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Reads the saved charge-limit preference (defaults to `Full` on read failure).
    pub fn get_battery_limit(&self) -> BatteryChargeLimitMode {
        let inner = self.lock_inner();
        BatteryChargeLimitMode::from_enabled(
            inner.config.read_charge_limit_enabled().unwrap_or(false),
        )
    }

    /// Saves the charge-limit preference without touching hardware.
    pub fn save_battery_limit(&self, mode: BatteryChargeLimitMode) -> Result<(), String> {
        let mut inner = self.lock_inner();
        inner.config.write_charge_limit_enabled(mode.is_enabled())
    }

    /// Applies the charge-limit mode to firmware if and only if calibration guards allow it.
    /// Does not modify persisted config.
    pub fn apply_battery_limit(&self, mode: BatteryChargeLimitMode) -> bool {
        let mut inner = self.lock_inner();
        let reading = inner.wmi.read_health_control_status();
        // Fail closed when persisted calibration state cannot be read.
        let persisted_in_progress = inner.config.read_calibration_in_progress().unwrap_or(true);
        let sleep_guard_active = inner.sleep_guard.is_active();
        if !can_apply_charge_limit(&reading, persisted_in_progress, sleep_guard_active) {
            return false;
        }
        inner
            .wmi
            .set_battery_health_control(build_battery_mode_args(mode))
    }

    /// Applies the charge-limit mode to firmware and persists it only if hardware accepted it.
    pub fn set_battery_limit(&self, mode: BatteryChargeLimitMode) -> bool {
        let mut inner = self.lock_inner();
        let reading = inner.wmi.read_health_control_status();
        let persisted_in_progress = inner.config.read_calibration_in_progress().unwrap_or(true);
        let sleep_guard_active = inner.sleep_guard.is_active();
        if !can_apply_charge_limit(&reading, persisted_in_progress, sleep_guard_active) {
            return false;
        }
        let applied = inner
            .wmi
            .set_battery_health_control(build_battery_mode_args(mode));
        if applied {
            let _ = inner.config.write_charge_limit_enabled(mode.is_enabled());
        }
        applied
    }

    /// Queries calibration capability from live firmware status.
    pub fn calibration_capability(
        &self,
        is_calibration_write_qualified: bool,
    ) -> (BatteryHealthControlReading, BatteryCalibrationCapability) {
        let mut inner = self.lock_inner();
        let reading = inner.wmi.read_health_control_status();
        let qualified = is_calibration_write_qualified && reading.is_calibration_supported();
        let cap = evaluate_calibration_capability(&reading, qualified);
        (reading, cap)
    }

    /// Attempts to start Acer Battery Calibration via exact
    /// `SetBatteryHealthControl(1, 2, 1, [0, 0, 0, 0, 0])`.
    /// Never mutates `Battery.ChargeLimitEnabled`.
    pub fn try_start_calibration(
        &self,
        power_reading: Option<&BatteryPowerReading>,
        is_calibration_write_qualified: bool,
    ) -> BatteryCalibrationStartResult {
        let mut inner = self.lock_inner();
        let initial = inner.wmi.read_health_control_status();
        let qualified = is_calibration_write_qualified && initial.is_calibration_supported();
        let capability = evaluate_calibration_capability(&initial, qualified);
        let preflight = evaluate_calibration_preflight(power_reading, Some(&initial), &capability);
        if !preflight.can_start {
            return BatteryCalibrationStartResult {
                started: false,
                capability,
                reading: Some(initial),
                message: preflight.reason,
            };
        }

        if !inner
            .wmi
            .set_battery_health_control(build_battery_calibration_args(true))
        {
            return BatteryCalibrationStartResult {
                started: false,
                capability,
                reading: Some(initial),
                message: "Firmware rejected the battery calibration request.".to_string(),
            };
        }

        let confirmed = inner.wmi.read_health_control_status();
        if confirmed.state != BatteryHealthControlState::Calibration {
            return BatteryCalibrationStartResult {
                started: false,
                capability,
                reading: Some(confirmed),
                message: "Firmware did not confirm entry into calibration mode.".to_string(),
            };
        }

        let mut message = "Firmware entered battery calibration mode.".to_string();
        if let Err(err) = inner.config.write_calibration_in_progress(true) {
            message.push_str(&format!(" (Failed to persist calibration state: {err})"));
        }
        let _ = inner.sleep_guard.acquire();
        BatteryCalibrationStartResult {
            started: true,
            capability,
            reading: Some(confirmed),
            message,
        }
    }

    /// Attempts to cancel active Battery Calibration via exact
    /// `SetBatteryHealthControl(1, 2, 0, [0, 0, 0, 0, 0])`.
    /// Never mutates `Battery.ChargeLimitEnabled`.
    pub fn try_stop_calibration(&self) -> BatteryCalibrationStartResult {
        let mut inner = self.lock_inner();
        let initial = inner.wmi.read_health_control_status();
        let capability =
            evaluate_calibration_capability(&initial, initial.is_calibration_supported());
        if !capability.has_battery_control_wmi_class {
            return BatteryCalibrationStartResult {
                started: false,
                capability,
                reading: Some(initial),
                message: "BatteryControl WMI interface is not present on this system.".to_string(),
            };
        }
        if initial.state != BatteryHealthControlState::Calibration {
            return BatteryCalibrationStartResult {
                started: false,
                capability,
                reading: Some(initial),
                message: "Battery calibration is not currently active in firmware.".to_string(),
            };
        }
        if !inner
            .wmi
            .set_battery_health_control(build_battery_calibration_args(false))
        {
            return BatteryCalibrationStartResult {
                started: false,
                capability,
                reading: Some(initial),
                message: "Firmware rejected the battery calibration stop request.".to_string(),
            };
        }

        let confirmed = inner.wmi.read_health_control_status();
        if !has_exited_calibration(initial.state, confirmed.state) {
            return BatteryCalibrationStartResult {
                started: false,
                capability,
                reading: Some(confirmed),
                message: "Firmware did not confirm exit from calibration mode.".to_string(),
            };
        }

        let mut message = "Battery calibration cancelled.".to_string();
        if let Err(err) = inner.config.write_calibration_in_progress(false) {
            message.push_str(&format!(
                " (Failed to clear persisted calibration state: {err})"
            ));
        }
        inner.sleep_guard.release();
        BatteryCalibrationStartResult {
            started: true,
            capability,
            reading: Some(confirmed),
            message,
        }
    }

    /// Correlates an Acer WMI `0x0B` calibration completion/interruption event with
    /// the persisted `CalibrationInProgress` flag. Only `Succeeded` updates `LastCalibratedUtc`.
    pub fn handle_calibration_event(
        &self,
        outcome: BatteryCalibrationEventOutcome,
        timestamp_unix_ms: i64,
        verify_firmware_exit: bool,
    ) -> bool {
        let mut inner = self.lock_inner();
        if verify_firmware_exit {
            let reading = inner.wmi.read_health_control_status();
            if !has_exited_calibration(BatteryHealthControlState::Calibration, reading.state) {
                return false;
            }
        }
        if inner.config.read_calibration_in_progress() != Some(true) {
            return false;
        }
        if inner.config.write_calibration_in_progress(false).is_err() {
            return false;
        }
        if outcome == BatteryCalibrationEventOutcome::Succeeded {
            let _ = inner
                .config
                .write_last_calibrated_unix_ms(timestamp_unix_ms);
        }
        inner.sleep_guard.release();
        true
    }

    /// Clears persisted calibration state and releases the sleep guard after cancellation.
    pub fn handle_calibration_cancelled(&self) {
        let mut inner = self.lock_inner();
        let _ = inner.config.write_calibration_in_progress(false);
        inner.sleep_guard.release();
    }

    /// Reads and reconciles live firmware state atomically with respect to calibration
    /// and charge-limit writes. Clearing `CalibrationInProgress` without a confirmed
    /// `0x0B (byte1 = 1)` event never updates `LastCalibratedUtc`.
    pub fn reconcile_live_firmware_state(
        &self,
        refresh_sleep_guard: bool,
    ) -> (BatteryHealthControlReading, bool) {
        let mut inner = self.lock_inner();
        let persisted_in_progress = inner.config.read_calibration_in_progress().unwrap_or(true);
        let reading = inner.wmi.read_health_control_status();

        reconcile_firmware_state_locked(&mut inner, &reading, persisted_in_progress);
        if refresh_sleep_guard && inner.sleep_guard.is_active() {
            let _ = inner.sleep_guard.refresh();
        }
        let can_restore = can_apply_charge_limit(
            &reading,
            persisted_in_progress,
            inner.sleep_guard.is_active(),
        );
        (reading, can_restore)
    }

    /// Executes an arbitrary operation under the shared battery serialization mutex.
    pub fn execute_serialized<R>(&self, f: impl FnOnce() -> R) -> R {
        let _guard = self.lock_inner();
        f()
    }
}

fn reconcile_firmware_state_locked<W, C, S>(
    inner: &mut BatteryServiceInner<W, C, S>,
    reading: &BatteryHealthControlReading,
    persisted_in_progress: bool,
) where
    C: BatteryConfigStore,
    S: BatterySleepGuard,
{
    // A present WMI class with a missing status method is not proof that calibration ended.
    if reading.state == BatteryHealthControlState::Unsupported && reading.is_wmi_class_present {
        if persisted_in_progress {
            let _ = inner.sleep_guard.acquire();
        }
        return;
    }

    match reading.state {
        BatteryHealthControlState::Calibration => {
            if !persisted_in_progress {
                let _ = inner.config.write_calibration_in_progress(true);
            }
            let _ = inner.sleep_guard.acquire();
        }
        BatteryHealthControlState::Full
        | BatteryHealthControlState::Optimized
        | BatteryHealthControlState::Unsupported => {
            if persisted_in_progress {
                let _ = inner.config.write_calibration_in_progress(false);
            }
            inner.sleep_guard.release();
        }
        // Unknown and temporarily inaccessible are not proof that calibration ended.
        BatteryHealthControlState::Unknown | BatteryHealthControlState::TemporarilyInaccessible => {
            if persisted_in_progress {
                let _ = inner.sleep_guard.acquire();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::thread;

    #[derive(Debug, Default)]
    struct FakeWmi {
        readings: Vec<BatteryHealthControlReading>,
        read_idx: usize,
        commands: Vec<SetBatteryHealthControlArgs>,
        accept_writes: bool,
        active_calls: Arc<AtomicUsize>,
        max_concurrent_calls: Arc<AtomicUsize>,
    }

    impl FakeWmi {
        fn new(reading: BatteryHealthControlReading) -> Self {
            Self {
                readings: vec![reading],
                read_idx: 0,
                commands: Vec::new(),
                accept_writes: true,
                active_calls: Arc::new(AtomicUsize::new(0)),
                max_concurrent_calls: Arc::new(AtomicUsize::new(0)),
            }
        }

        fn record_concurrency(&self) {
            let current = self.active_calls.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_concurrent_calls
                .fetch_max(current, Ordering::SeqCst);
            std::thread::yield_now();
            self.active_calls.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl BatteryWmiTransport for FakeWmi {
        fn read_health_control_status(&mut self) -> BatteryHealthControlReading {
            self.record_concurrency();
            let idx = self.read_idx.min(self.readings.len().saturating_sub(1));
            self.read_idx += 1;
            self.readings[idx].clone()
        }

        fn set_battery_health_control(&mut self, args: SetBatteryHealthControlArgs) -> bool {
            self.record_concurrency();
            self.commands.push(args);
            self.accept_writes
        }
    }

    #[derive(Debug, Default)]
    struct FakeConfig {
        charge_limit_enabled: Option<bool>,
        charge_limit_writes: Vec<bool>,
        calibration_in_progress: Option<bool>,
        last_calibrated_unix_ms: Option<i64>,
    }

    impl BatteryConfigStore for FakeConfig {
        fn read_charge_limit_enabled(&self) -> Option<bool> {
            self.charge_limit_enabled
        }
        fn write_charge_limit_enabled(&mut self, enabled: bool) -> Result<(), String> {
            self.charge_limit_enabled = Some(enabled);
            self.charge_limit_writes.push(enabled);
            Ok(())
        }
        fn read_calibration_in_progress(&self) -> Option<bool> {
            self.calibration_in_progress
        }
        fn write_calibration_in_progress(&mut self, active: bool) -> Result<(), String> {
            self.calibration_in_progress = Some(active);
            Ok(())
        }
        fn write_last_calibrated_unix_ms(&mut self, unix_ms: i64) -> Result<(), String> {
            self.last_calibrated_unix_ms = Some(unix_ms);
            Ok(())
        }
    }

    #[derive(Debug, Default)]
    struct FakeSleepGuard {
        active: bool,
        acquires: usize,
        releases: usize,
    }

    impl BatterySleepGuard for FakeSleepGuard {
        fn is_active(&self) -> bool {
            self.active
        }
        fn acquire(&mut self) -> bool {
            self.active = true;
            self.acquires += 1;
            true
        }
        fn release(&mut self) {
            self.active = false;
            self.releases += 1;
        }
    }

    fn supported_reading(
        state: BatteryHealthControlState,
        mask: u8,
    ) -> BatteryHealthControlReading {
        BatteryHealthControlReading {
            state,
            raw_status_byte: Some(state as u8),
            return_code: Some(0),
            is_wmi_class_present: true,
            detail: "ok".into(),
            function_list_mask: Some(mask),
        }
    }

    fn ac_power_reading() -> BatteryPowerReading {
        interpret_battery_rate(15_000, BATTERY_SYSTEM_BATTERY, true, Some(75.0), true)
    }

    #[test]
    fn calibration_start_stop_exact_command_and_never_mutates_charge_limit() {
        let mut wmi = FakeWmi::new(supported_reading(
            BatteryHealthControlState::Optimized,
            0x03,
        ));
        wmi.readings = vec![
            supported_reading(BatteryHealthControlState::Optimized, 0x03), // start initial
            supported_reading(BatteryHealthControlState::Calibration, 0x03), // start confirm
            supported_reading(BatteryHealthControlState::Calibration, 0x03), // stop initial
            supported_reading(BatteryHealthControlState::Optimized, 0x03), // stop confirm
        ];
        let cfg = FakeConfig {
            charge_limit_enabled: Some(true),
            calibration_in_progress: Some(false),
            ..FakeConfig::default()
        };
        let service = BatteryService::new(wmi, cfg, FakeSleepGuard::default());

        let started = service.try_start_calibration(Some(&ac_power_reading()), true);
        assert!(started.started);
        assert_eq!(
            started.reading.unwrap().state,
            BatteryHealthControlState::Calibration
        );

        let stopped = service.try_stop_calibration();
        assert!(stopped.started);

        let inner = service.inner.lock().unwrap();
        assert_eq!(
            inner.wmi.commands,
            vec![
                SetBatteryHealthControlArgs {
                    battery_no: 1,
                    function_mask: 2,
                    function_status: 1,
                    reserved_in: [0, 0, 0, 0, 0],
                },
                SetBatteryHealthControlArgs {
                    battery_no: 1,
                    function_mask: 2,
                    function_status: 0,
                    reserved_in: [0, 0, 0, 0, 0],
                },
            ]
        );
        assert_eq!(inner.config.charge_limit_enabled, Some(true));
        assert!(inner.config.charge_limit_writes.is_empty());
        assert_eq!(inner.config.calibration_in_progress, Some(false));
        assert_eq!(inner.sleep_guard.acquires, 1);
        assert_eq!(inner.sleep_guard.releases, 1);
    }

    #[test]
    fn calibration_gated_by_function_list_bit_and_ac_power() {
        // Missing 0x02 bit blocks start even if caller claims write-qualified.
        let service = BatteryService::new(
            FakeWmi::new(supported_reading(BatteryHealthControlState::Full, 0x01)),
            FakeConfig::default(),
            FakeSleepGuard::default(),
        );
        let res = service.try_start_calibration(Some(&ac_power_reading()), true);
        assert!(!res.started);
        assert!(service.inner.lock().unwrap().wmi.commands.is_empty());

        // On battery blocks start even when 0x02 is advertised.
        let battery_only =
            interpret_battery_rate(-12_500, BATTERY_SYSTEM_BATTERY, false, Some(60.0), true);
        let service2 = BatteryService::new(
            FakeWmi::new(supported_reading(BatteryHealthControlState::Full, 0x03)),
            FakeConfig::default(),
            FakeSleepGuard::default(),
        );
        let res2 = service2.try_start_calibration(Some(&battery_only), true);
        assert!(!res2.started);
        assert!(res2.message.contains("AC power"));
        assert!(service2.inner.lock().unwrap().wmi.commands.is_empty());
    }

    #[test]
    fn can_apply_charge_limit_guards_calibration_and_ambiguous_states() {
        assert!(can_apply_charge_limit(
            &supported_reading(BatteryHealthControlState::Full, 0x03),
            false,
            false
        ));
        assert!(can_apply_charge_limit(
            &supported_reading(BatteryHealthControlState::Optimized, 0x03),
            true,
            true
        ));
        assert!(!can_apply_charge_limit(
            &supported_reading(BatteryHealthControlState::Calibration, 0x03),
            false,
            false
        ));
        assert!(!can_apply_charge_limit(
            &supported_reading(BatteryHealthControlState::Unknown, 0x03),
            false,
            false
        ));
        assert!(!can_apply_charge_limit(
            &supported_reading(BatteryHealthControlState::TemporarilyInaccessible, 0x03),
            false,
            false
        ));

        // Class absent: allowed even if persisted flag was stale.
        let absent = BatteryHealthControlReading::unsupported(false, "no class");
        assert!(can_apply_charge_limit(&absent, true, true));

        // Class present with Unsupported status method: allowed only if neither persisted nor sleep guard active.
        let present_unsupported = BatteryHealthControlReading::unsupported(true, "missing method");
        assert!(can_apply_charge_limit(&present_unsupported, false, false));
        assert!(!can_apply_charge_limit(&present_unsupported, true, false));
        assert!(!can_apply_charge_limit(&present_unsupported, false, true));

        // Config read failure fails closed in apply_battery_limit.
        let service = BatteryService::new(
            FakeWmi::new(present_unsupported),
            FakeConfig {
                calibration_in_progress: None,
                ..FakeConfig::default()
            },
            FakeSleepGuard::default(),
        );
        assert!(!service.apply_battery_limit(BatteryChargeLimitMode::Optimized));
        assert!(service.inner.lock().unwrap().wmi.commands.is_empty());
    }

    #[test]
    fn calibration_and_charge_limit_are_strictly_serialized() {
        let active_calls = Arc::new(AtomicUsize::new(0));
        let max_concurrent_calls = Arc::new(AtomicUsize::new(0));
        let wmi = FakeWmi {
            readings: vec![supported_reading(BatteryHealthControlState::Full, 0x03)],
            read_idx: 0,
            commands: Vec::new(),
            accept_writes: true,
            active_calls: Arc::clone(&active_calls),
            max_concurrent_calls: Arc::clone(&max_concurrent_calls),
        };
        let service = BatteryService::new(wmi, FakeConfig::default(), FakeSleepGuard::default());
        let done = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();
        for i in 0..4 {
            let s = service.clone();
            let d = Arc::clone(&done);
            handles.push(thread::spawn(move || {
                for _ in 0..25 {
                    if i % 2 == 0 {
                        let _ = s.apply_battery_limit(BatteryChargeLimitMode::Optimized);
                    } else {
                        let _ = s.reconcile_live_firmware_state(false);
                    }
                }
                d.store(true, Ordering::Release);
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(max_concurrent_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn power_telemetry_preserves_sign_and_never_fabricates_zero() {
        let unknown = interpret_battery_rate(
            BATTERY_UNKNOWN_RATE,
            BATTERY_SYSTEM_BATTERY,
            true,
            Some(80.0),
            true,
        );
        assert_eq!(unknown.power_watts, None);
        assert_eq!(unknown.state, BatteryPowerState::Unavailable);
        assert_eq!(unknown.formatted_watts(), "—");
        assert_eq!(unknown.to_telemetry(42).power_watts.value, None);

        let relative = interpret_battery_rate(
            10_000,
            BATTERY_SYSTEM_BATTERY | BATTERY_CAPACITY_RELATIVE,
            false,
            Some(50.0),
            true,
        );
        assert_eq!(relative.power_watts, None);
        assert!(relative.is_relative_units);

        let drain_ac =
            interpret_battery_rate(-8_250, BATTERY_SYSTEM_BATTERY, true, Some(90.0), true);
        assert_eq!(drain_ac.state, BatteryPowerState::DischargingOnAc);
        assert_eq!(drain_ac.formatted_watts(), "−8.2 W");

        let charging =
            interpret_battery_rate(42_600, BATTERY_SYSTEM_BATTERY, true, Some(40.0), true);
        assert_eq!(charging.state, BatteryPowerState::Charging);
        assert_eq!(charging.formatted_watts(), "+42.6 W");

        let idle = interpret_battery_rate(0, BATTERY_SYSTEM_BATTERY, true, Some(100.0), true);
        assert_eq!(idle.state, BatteryPowerState::Idle);
        assert_eq!(idle.formatted_watts(), "0.0 W");
    }

    #[test]
    fn decode_health_status_and_event_correlation() {
        let cal = decode_health_control_status(
            &BatteryWmiValue::Bytes(vec![0, 1]),
            &BatteryWmiValue::U16(0),
            &BatteryWmiValue::Bool(true),
            true,
            &BatteryWmiValue::U8(0x03),
        );
        assert_eq!(cal.state, BatteryHealthControlState::Calibration);
        assert!(cal.is_calibration_supported());

        let rejected = decode_health_control_status(
            &BatteryWmiValue::U8(0),
            &BatteryWmiValue::U16(1),
            &BatteryWmiValue::Bool(true),
            true,
            &BatteryWmiValue::U8(0x03),
        );
        assert_eq!(rejected.state, BatteryHealthControlState::Unknown);

        assert_eq!(
            try_parse_calibration_event(0x0B, 1),
            Some(BatteryCalibrationEventOutcome::Succeeded)
        );
        assert_eq!(
            try_parse_calibration_event(0x0B, 0),
            Some(BatteryCalibrationEventOutcome::FailedOrInterrupted)
        );
        assert_eq!(try_parse_calibration_event(0x0B, 2), None);
        assert_eq!(try_parse_calibration_event(0x0A, 1), None);
        assert_eq!(format_last_calibrated(Some(0), "Never"), "Jan 1, 1970");
        assert_eq!(format_last_calibrated(None, "Never"), "Never");
    }

    #[test]
    fn calibration_cancel_rejects_unknown_and_temporarily_inaccessible_readbacks() {
        for bad_state in [
            BatteryHealthControlState::Unknown,
            BatteryHealthControlState::TemporarilyInaccessible,
        ] {
            // Case 1: Stop invoked when initial firmware readback is indeterminate.
            let service_initial = BatteryService::new(
                FakeWmi::new(supported_reading(bad_state, 0x03)),
                FakeConfig {
                    charge_limit_enabled: Some(true),
                    calibration_in_progress: Some(true),
                    ..FakeConfig::default()
                },
                FakeSleepGuard {
                    active: true,
                    acquires: 1,
                    releases: 0,
                },
            );
            let res_initial = service_initial.try_stop_calibration();
            assert!(!res_initial.started);
            let inner = service_initial.inner.lock().unwrap();
            assert!(inner.wmi.commands.is_empty());
            assert_eq!(inner.config.calibration_in_progress, Some(true));
            assert_eq!(inner.config.charge_limit_enabled, Some(true));
            assert!(inner.sleep_guard.active);
            drop(inner);

            // Case 2: Stop command sent, but post-stop readback is indeterminate.
            let mut wmi_confirm = FakeWmi::new(supported_reading(
                BatteryHealthControlState::Calibration,
                0x03,
            ));
            wmi_confirm.readings = vec![
                supported_reading(BatteryHealthControlState::Calibration, 0x03),
                supported_reading(bad_state, 0x03),
            ];
            let service_confirm = BatteryService::new(
                wmi_confirm,
                FakeConfig {
                    charge_limit_enabled: Some(true),
                    calibration_in_progress: Some(true),
                    ..FakeConfig::default()
                },
                FakeSleepGuard {
                    active: true,
                    acquires: 1,
                    releases: 0,
                },
            );
            let res_confirm = service_confirm.try_stop_calibration();
            assert!(!res_confirm.started);
            assert_eq!(res_confirm.reading.unwrap().state, bad_state);
            let inner = service_confirm.inner.lock().unwrap();
            assert_eq!(inner.wmi.commands.len(), 1);
            assert_eq!(inner.config.calibration_in_progress, Some(true));
            assert_eq!(inner.config.charge_limit_enabled, Some(true));
            assert!(inner.config.charge_limit_writes.is_empty());
            assert!(inner.sleep_guard.active);
            assert_eq!(inner.sleep_guard.releases, 0);

            // Contract projection must report Failed (never Idle) for indeterminate states.
            let cap = BatteryCalibrationCapability {
                has_battery_control_wmi_class: true,
                can_read_health_control_status: true,
                is_calibration_write_qualified: true,
                runtime_state: RuntimeCapabilityState::Available,
                reason: "ok".into(),
            };
            assert_eq!(cap.to_contract(bad_state).state, BatteryCalibrationState::Failed);
        }
    }

    #[test]
    fn usb_charging_level_encode_and_strict_decode() {
        assert_eq!(encode_usb_charging_level(0), Some(663_300));
        assert_eq!(encode_usb_charging_level(10), Some(659_204));
        assert_eq!(encode_usb_charging_level(20), Some(1_314_564));
        assert_eq!(encode_usb_charging_level(30), Some(1_969_924));
        for invalid in [1u8, 5, 15, 25, 40, 100, 255] {
            assert_eq!(encode_usb_charging_level(invalid), None);
        }

        assert_eq!(decode_usb_charging_level(0x0A_1F00), Some(0));
        assert_eq!(decode_usb_charging_level(0x14_1F00), Some(0));
        assert_eq!(decode_usb_charging_level(0x1E_1F00), Some(0));
        assert_eq!(decode_usb_charging_level(0x0A_0F00), Some(10));
        assert_eq!(decode_usb_charging_level(0x14_0F00), Some(20));
        assert_eq!(decode_usb_charging_level(0x1E_0F00), Some(30));

        // Corrupt, unrecognized, or non-zero-status packets must never decode as Off (0).
        for bad in [
            0u64,
            0x00_1F00,
            0xFF_1F00,
            0xFF_1F04,
            0x0A_1F04,
            0x0A_0F01,
            0x0F_0F00,
            0x010A_1F00,
            u64::MAX,
        ] {
            assert_eq!(decode_usb_charging_level(bad), None, "expected None for 0x{bad:X}");
        }
    }
}
