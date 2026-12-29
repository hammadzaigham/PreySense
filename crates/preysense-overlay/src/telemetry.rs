//! Overlay telemetry state, formatting helpers, graph value extraction, and
//! CPU/GPU throttle-reason bitmask decoders.
//!
//! Mirrors:
//! - `PreySense.Overlay/CpuThrottleReasonText.cs`
//! - `PreySense.Overlay/GpuThrottleReasonText.cs`
//! - `PreySense.Overlay/TelemetryText.cs`
//! - `PreySense.Overlay/TelemetryGraphValue.cs`
//! - `PreySense.Overlay/HardwareControl.cs`

use std::fmt::Write as _;

use preysense_contracts::{
    GpuSensorSupply, PowerSourceKind, TelemetryFreshness, TelemetrySnapshot, TemperatureUnit,
};

use crate::config::OverlayTelemetrySelection;

/// Unavailable reading glyph (em dash U+2014).
pub const UNAVAILABLE_TEXT: &str = "—";

/// Active Intel `IA32_PACKAGE_THERM_STATUS` (MSR `0x1B1`) live status mask (excludes sticky logs).
pub const CPU_ACTIVE_THROTTLE_STATUS_MASK: u64 = 0x001 | 0x004 | 0x010 | 0x040 | 0x100 | 0x400;

const CPU_THROTTLE_REASONS: [(u64, &str); 6] = [
    (0x400, "Pwr"),
    (0x001, "Thrm"),
    (0x004, "PROCHOT"),
    (0x010, "Crit"),
    (0x040, "Thrm1"),
    (0x100, "Thrm2"),
];

// https://docs.nvidia.com/deploy/nvml-api/latest/api/group__nvmlClocksEventReasons.html
const GPU_THROTTLE_REASONS: [(u64, &str); 11] = [
    (0x004, "Pwr"),
    (0x020, "Thrm"),
    (0x040, "HWThrm"),
    (0x080, "Brake"),
    (0x200, "Board"),
    (0x400, "VRel"),
    (0x008, "HWSlw"),
    (0x002, "Clock"),
    (0x010, "Sync"),
    (0x100, "Disp"),
    (0x001, "Idle"),
];

fn write_bitmask(mask: Option<u64>, table: &[(u64, &str)], out: &mut String) {
    let Some(bits) = mask else {
        out.push('-');
        return;
    };
    if bits == 0 {
        out.push_str("None");
        return;
    }
    let mut remaining = bits;
    let start_len = out.len();
    for &(reason_mask, label) in table {
        if (remaining & reason_mask) != 0 {
            if out.len() > start_len {
                out.push('/');
            }
            out.push_str(label);
            remaining &= !reason_mask;
        }
    }
    if remaining != 0 {
        if out.len() > start_len {
            out.push('/');
        }
        out.push_str("Other");
    }
}

fn format_bitmask(mask: Option<u64>, table: &[(u64, &str)]) -> String {
    let mut out = String::new();
    write_bitmask(mask, table, &mut out);
    out
}

/// Masks out sticky log bits from raw `IA32_PACKAGE_THERM_STATUS` (MSR `0x1B1`).
pub const fn decode_package_throttle_reasons(package_therm_status_raw: u64) -> u64 {
    package_therm_status_raw & CPU_ACTIVE_THROTTLE_STATUS_MASK
}

/// Compact labels for Intel `IA32_PACKAGE_THERM_STATUS` (0x1B1) live throttle bits.
#[derive(Debug, Clone, Copy, Default)]
pub struct CpuThrottleReasonText;

impl CpuThrottleReasonText {
    pub fn format(mask: Option<u64>) -> String {
        format_bitmask(mask, &CPU_THROTTLE_REASONS)
    }

    pub(crate) fn write(mask: Option<u64>, out: &mut String) {
        write_bitmask(mask, &CPU_THROTTLE_REASONS, out);
    }
}

/// Compact labels for NVIDIA NVML clocks-event bitmask (not NVAPI PerfCap IDs).
#[derive(Debug, Clone, Copy, Default)]
pub struct GpuThrottleReasonText;

impl GpuThrottleReasonText {
    pub fn format(mask: Option<u64>) -> String {
        format_bitmask(mask, &GPU_THROTTLE_REASONS)
    }

    pub(crate) fn write(mask: Option<u64>, out: &mut String) {
        write_bitmask(mask, &GPU_THROTTLE_REASONS, out);
    }
}

/// Numeric formatting helpers ensuring unavailable readings render as `—` (em dash)
/// and live power readings render as `0.0 W`.
#[derive(Debug, Clone, Copy, Default)]
pub struct TelemetryText;

impl TelemetryText {
    pub fn format(value: Option<f64>, unit: &str, decimals: usize, allow_zero: bool) -> String {
        let Some(v) = value else {
            return UNAVAILABLE_TEXT.to_owned();
        };
        if !v.is_finite() || v < 0.0 || (!allow_zero && v == 0.0) {
            return UNAVAILABLE_TEXT.to_owned();
        }
        format!("{v:.decimals$}{unit}")
    }

    pub(crate) fn write_parts(
        value: Option<f64>,
        unit: &'static str,
        decimals: usize,
        allow_zero: bool,
        out: &mut String,
    ) -> &'static str {
        let Some(v) = value else {
            out.push_str(UNAVAILABLE_TEXT);
            return "";
        };
        if !v.is_finite() || v < 0.0 || (!allow_zero && v == 0.0) {
            out.push_str(UNAVAILABLE_TEXT);
            return "";
        }
        let _ = write!(out, "{v:.decimals$}");
        unit
    }

    pub fn format_parts(
        value: Option<f64>,
        unit: &'static str,
        decimals: usize,
        allow_zero: bool,
    ) -> (String, &'static str) {
        let mut out = String::new();
        let u = Self::write_parts(value, unit, decimals, allow_zero, &mut out);
        (out, u)
    }

    /// Formats live power readings with 1 decimal place (`0.0 W`), or `—` when unavailable.
    pub fn format_power(watts: Option<f64>) -> String {
        Self::format(watts, "W", 1, true)
    }

    /// Formats live power readings spaced with `0.0 W` for summary readouts, or `—`.
    pub fn format_power_spaced(watts: Option<f64>) -> String {
        Self::format(watts, " W", 1, true)
    }

    pub(crate) fn write_temperature_parts(
        celsius: Option<f64>,
        unit: TemperatureUnit,
        out: &mut String,
    ) -> &'static str {
        let suffix = temperature_unit_suffix(unit);
        let Some(c) = celsius else {
            out.push_str(UNAVAILABLE_TEXT);
            return "";
        };
        if !c.is_finite() || c <= 0.0 {
            out.push_str(UNAVAILABLE_TEXT);
            return "";
        }
        let converted = match unit {
            TemperatureUnit::Celsius => c,
            TemperatureUnit::Fahrenheit => c * 9.0 / 5.0 + 32.0,
        };
        let _ = write!(out, "{converted:.0}");
        suffix
    }

    /// Formats a temperature in Celsius or Fahrenheit; `0` is treated as unavailable.
    pub fn format_temperature_parts(
        celsius: Option<f64>,
        unit: TemperatureUnit,
    ) -> (String, &'static str) {
        let mut out = String::new();
        let suffix = Self::write_temperature_parts(celsius, unit, &mut out);
        (out, suffix)
    }

    pub(crate) fn write_fan_parts(rpm: Option<i32>, out: &mut String) -> &'static str {
        match rpm {
            Some(r) if r >= 0 => {
                let mut buf = [0u8; 16];
                out.push_str(crate::layout::format_nonneg_i32(r, &mut buf));
                "RPM"
            }
            _ => {
                out.push_str(UNAVAILABLE_TEXT);
                ""
            }
        }
    }

    /// Formats fan RPM; `0 RPM` is a valid reading while negative/`None` renders as `—`.
    pub fn format_fan_parts(rpm: Option<i32>) -> (String, &'static str) {
        let mut out = String::new();
        let unit = Self::write_fan_parts(rpm, &mut out);
        (out, unit)
    }
}

pub const fn temperature_unit_suffix(unit: TemperatureUnit) -> &'static str {
    match unit {
        TemperatureUnit::Celsius => "°C",
        TemperatureUnit::Fahrenheit => "°F",
    }
}

/// Overlay-facing telemetry snapshot carrying both `preysense-contracts` core fields
/// and the extended overlay metrics (`voltage`, `ram`, `vram`, `clocks`, `fps`, etc.).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OverlayTelemetrySnapshot {
    pub timestamp_ns: u64,
    pub is_valid: bool,
    pub is_fan_only: bool,
    pub gpu_in_use: bool,

    pub cpu_temp: Option<f32>,
    pub cpu_usage: Option<i32>,
    pub cpu_pkg_power_watts: Option<f32>,
    pub cpu_pl1_watts: Option<i32>,
    pub cpu_pl2_watts: Option<i32>,
    pub cpu_voltage: Option<f32>,
    pub cpu_active_freq_mhz: Option<i32>,
    pub cpu_effective_freq_mhz: Option<i32>,
    pub cpu_rpm: Option<i32>,
    pub cpu_throttle_reasons: Option<u64>,

    pub ram_usage: Option<i32>,
    pub ram_used_mb: Option<i32>,
    pub ram_speed_mhz: Option<i32>,

    pub gpu_temp: Option<f32>,
    pub gpu_usage: Option<i32>,
    pub gpu_power_watts: Option<f32>,
    pub gpu_power_limit_watts: Option<f32>,
    pub gpu_voltage: Option<f32>,
    pub gpu_active_clock_mhz: Option<i32>,
    pub gpu_rpm: Option<i32>,
    pub gpu_throttle_reasons: Option<u64>,
    pub vram_used_mb: Option<i32>,
    pub vram_speed_mhz: Option<i32>,

    pub frames_per_second: Option<f64>,
    pub frame_time_ms: Option<f64>,
    pub avg_frame_time_ms: Option<f64>,
    pub one_percent_low_fps: Option<f64>,
    pub point_one_percent_low_fps: Option<f64>,
    pub frame_process_id: Option<u32>,

    pub battery_percent: Option<f64>,
    pub battery_power_watts: Option<f64>,
    pub battery_is_discharging: Option<bool>,
}

impl From<&TelemetrySnapshot> for OverlayTelemetrySnapshot {
    fn from(snap: &TelemetrySnapshot) -> Self {
        let gpu_in_use = matches!(snap.gpu.supply, GpuSensorSupply::Available);
        Self {
            timestamp_ns: snap.captured_at_ns,
            is_valid: true,
            is_fan_only: false,
            gpu_in_use,
            cpu_temp: snap.cpu.temp_celsius.value.map(|v| v as f32),
            cpu_usage: snap
                .cpu
                .usage_percent
                .value
                .filter(|v| v.is_finite())
                .map(|v| v.round() as i32),
            cpu_pkg_power_watts: snap.cpu.package_power_watts.value,
            cpu_pl1_watts: snap.cpu.pl1_watts.value,
            cpu_pl2_watts: snap.cpu.pl2_watts.value,
            cpu_voltage: snap.cpu.voltage.value,
            cpu_active_freq_mhz: snap.cpu.active_clock_mhz.value,
            cpu_effective_freq_mhz: snap.cpu.effective_clock_mhz.value,
            cpu_rpm: snap.fans.cpu_rpm.value.and_then(|v| i32::try_from(v).ok()),
            cpu_throttle_reasons: snap.cpu.throttle_reasons.value,
            ram_usage: None,
            ram_used_mb: None,
            ram_speed_mhz: None,
            gpu_temp: if gpu_in_use {
                snap.gpu.temp_celsius.value.map(|v| v as f32)
            } else {
                None
            },
            gpu_usage: if gpu_in_use {
                snap.gpu
                    .usage_percent
                    .value
                    .filter(|v| v.is_finite())
                    .map(|v| v.round() as i32)
            } else {
                None
            },
            gpu_power_watts: if gpu_in_use {
                snap.gpu.power_watts.value
            } else {
                None
            },
            gpu_power_limit_watts: if gpu_in_use {
                snap.gpu.power_limit_watts.value
            } else {
                None
            },
            gpu_voltage: if gpu_in_use
                && snap.gpu.voltage.freshness == TelemetryFreshness::Fresh
            {
                snap.gpu.voltage.value.filter(|v| v.is_finite() && *v > 0.0)
            } else {
                None
            },
            gpu_active_clock_mhz: if gpu_in_use {
                snap.gpu
                    .core_clock_mhz
                    .value
                    .and_then(|v| i32::try_from(v).ok())
            } else {
                None
            },
            gpu_rpm: snap.fans.gpu_rpm.value.and_then(|v| i32::try_from(v).ok()),
            gpu_throttle_reasons: if gpu_in_use {
                snap.gpu.throttle_reasons.value
            } else {
                None
            },
            vram_used_mb: if gpu_in_use {
                snap.gpu
                    .mem_used_mb
                    .value
                    .and_then(|v| i32::try_from(v).ok())
            } else {
                None
            },
            vram_speed_mhz: if gpu_in_use {
                snap.gpu
                    .mem_clock_mhz
                    .value
                    .and_then(|v| i32::try_from(v).ok())
            } else {
                None
            },
            frames_per_second: None,
            frame_time_ms: None,
            avg_frame_time_ms: None,
            one_percent_low_fps: None,
            point_one_percent_low_fps: None,
            frame_process_id: None,
            battery_percent: snap.battery.percent.value.map(f64::from),
            battery_power_watts: snap.battery.power_watts.value.map(f64::from),
            battery_is_discharging: match snap.battery.power_source {
                PowerSourceKind::Battery => Some(true),
                PowerSourceKind::Ac => Some(false),
                PowerSourceKind::Unknown => None,
            },
        }
    }
}

/// Frame sample returned by `HardwareOverlay::sample_frame_telemetry`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FrameTelemetry {
    pub frames_per_second: Option<f64>,
    pub frame_time_ms: Option<f64>,
    pub avg_frame_time_ms: Option<f64>,
    pub one_percent_low_fps: Option<f64>,
    pub point_one_percent_low_fps: Option<f64>,
    pub process_id: Option<u32>,
}

/// Extracts a finite non-negative float graph sample matching `TelemetryGraphValue.Read`.
/// Returns `f32::NAN` when unavailable, negative, or non-finite.
pub fn read_graph_value(snapshot: &OverlayTelemetrySnapshot, metric: &str, gpu: bool) -> f32 {
    let value: Option<f32> = match metric {
        "Usage" => {
            if gpu {
                snapshot.gpu_usage.map(|v| v as f32)
            } else {
                snapshot.cpu_usage.map(|v| v as f32)
            }
        }
        "Temperature" => {
            if gpu {
                snapshot.gpu_temp
            } else {
                snapshot.cpu_temp
            }
        }
        "Clock" => {
            if gpu {
                snapshot.gpu_active_clock_mhz.map(|v| v as f32)
            } else {
                None
            }
        }
        "Effective Clock" => {
            if gpu {
                None
            } else {
                snapshot.cpu_effective_freq_mhz.map(|v| v as f32)
            }
        }
        "Voltage" => {
            if gpu {
                snapshot.gpu_voltage
            } else {
                snapshot.cpu_voltage
            }
        }
        "Power" => {
            if gpu {
                snapshot.gpu_power_watts
            } else {
                snapshot.cpu_pkg_power_watts
            }
        }
        "Power Limit" => {
            if gpu {
                snapshot.gpu_power_limit_watts
            } else {
                snapshot.cpu_pl1_watts.map(|v| v as f32)
            }
        }
        "Memory" => {
            if gpu {
                snapshot.vram_used_mb.map(|v| v as f32)
            } else {
                snapshot.ram_used_mb.map(|v| v as f32)
            }
        }
        "Memory Speed" => {
            if gpu {
                snapshot.vram_speed_mhz.map(|v| v as f32)
            } else {
                snapshot.ram_speed_mhz.map(|v| v as f32)
            }
        }
        "Fan Speed" => {
            if gpu {
                snapshot.gpu_rpm.map(|v| v as f32)
            } else {
                snapshot.cpu_rpm.map(|v| v as f32)
            }
        }
        _ => None,
    };

    match value {
        Some(v) if v.is_finite() && v >= 0.0 => v,
        _ => f32::NAN,
    }
}

/// Overlay-owned sensor cache mirroring `PreySense.Overlay/HardwareControl.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OverlayHardwareState {
    pub cpu_temp: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub cpu_power: Option<f32>,
    pub gpu_power: Option<f32>,
    pub gpu_power_limit: Option<f32>,
    pub cpu_pl1_watts: Option<i32>,
    pub cpu_pl2_watts: Option<i32>,
    pub cpu_fan_rpm: Option<i32>,
    pub gpu_fan_rpm: Option<i32>,
    pub cpu_usage: Option<i32>,
    pub gpu_usage: Option<i32>,
    pub ram_usage: Option<i32>,
    pub vram_used_mb: Option<i32>,
    pub ram_used_mb: Option<i32>,
    pub cpu_active_mhz: Option<i32>,
    pub cpu_effective_mhz: Option<i32>,
    pub gpu_active_mhz: Option<i32>,
    pub gpu_voltage: Option<f32>,
    pub cpu_voltage: Option<f32>,
    pub ram_speed_mhz: Option<i32>,
    pub vram_speed_mhz: Option<i32>,
    pub cpu_throttle_reasons: Option<u64>,
    pub gpu_throttle_reasons: Option<u64>,
}

impl OverlayHardwareState {
    pub fn reset_metrics(&mut self) {
        self.cpu_temp = None;
        self.cpu_fan_rpm = None;
        self.gpu_fan_rpm = None;
        self.ram_speed_mhz = None;
        self.cpu_usage = None;
        self.ram_usage = None;
        self.ram_used_mb = None;
        self.cpu_power = None;
        self.cpu_pl1_watts = None;
        self.cpu_pl2_watts = None;
        self.cpu_active_mhz = None;
        self.cpu_effective_mhz = None;
        self.cpu_voltage = None;
        self.cpu_throttle_reasons = None;
        self.clear_gpu_metrics();
    }

    pub fn clear_gpu_metrics(&mut self) {
        self.gpu_temp = None;
        self.gpu_usage = None;
        self.vram_used_mb = None;
        self.vram_speed_mhz = None;
        self.gpu_power = None;
        self.gpu_power_limit = None;
        self.gpu_active_mhz = None;
        self.gpu_voltage = None;
        self.gpu_throttle_reasons = None;
    }

    /// Applies a telemetry snapshot; idle/asleep GPU snapshots clear stale GPU readings.
    pub fn apply_snapshot(&mut self, snapshot: &OverlayTelemetrySnapshot) {
        self.cpu_temp = snapshot.cpu_temp.filter(|v| v.is_finite() && *v >= 0.0);
        self.cpu_fan_rpm = snapshot.cpu_rpm.filter(|v| *v >= 0);
        self.gpu_fan_rpm = snapshot.gpu_rpm.filter(|v| *v >= 0);

        self.cpu_usage = snapshot.cpu_usage;
        self.ram_speed_mhz = snapshot.ram_speed_mhz;
        self.ram_usage = snapshot.ram_usage;
        self.ram_used_mb = snapshot.ram_used_mb;
        self.cpu_power = snapshot.cpu_pkg_power_watts;
        self.cpu_pl1_watts = snapshot.cpu_pl1_watts;
        self.cpu_pl2_watts = snapshot.cpu_pl2_watts;
        self.cpu_voltage = snapshot.cpu_voltage;
        self.cpu_active_mhz = snapshot.cpu_active_freq_mhz;
        self.cpu_effective_mhz = snapshot.cpu_effective_freq_mhz;
        self.cpu_throttle_reasons = snapshot.cpu_throttle_reasons;

        if !snapshot.gpu_in_use {
            self.clear_gpu_metrics();
            return;
        }

        self.gpu_temp = snapshot.gpu_temp.filter(|v| v.is_finite() && *v >= 0.0);
        self.gpu_power = snapshot.gpu_power_watts;
        self.gpu_power_limit = snapshot.gpu_power_limit_watts;
        self.gpu_voltage = snapshot.gpu_voltage;
        self.gpu_active_mhz = snapshot.gpu_active_clock_mhz;
        self.gpu_usage = snapshot.gpu_usage;
        self.vram_used_mb = snapshot.vram_used_mb;
        self.vram_speed_mhz = snapshot.vram_speed_mhz;
        self.gpu_throttle_reasons = snapshot.gpu_throttle_reasons;
    }

    /// Returns `true` only if a sensor selected by `selection` changed between `self` and `other`.
    pub(crate) fn differs_in_selection(
        &self,
        other: &Self,
        selection: OverlayTelemetrySelection,
    ) -> bool {
        if selection.contains(OverlayTelemetrySelection::CPU_TEMPERATURE)
            && opt_f32_ne(self.cpu_temp, other.cpu_temp)
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::CPU_FAN_RPM)
            && self.cpu_fan_rpm != other.cpu_fan_rpm
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::GPU_TEMPERATURE)
            && opt_f32_ne(self.gpu_temp, other.gpu_temp)
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::GPU_FAN_RPM)
            && self.gpu_fan_rpm != other.gpu_fan_rpm
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::CPU_USAGE)
            && self.cpu_usage != other.cpu_usage
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::CPU_CLOCK)
            && self.cpu_active_mhz != other.cpu_active_mhz
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::CPU_VOLTAGE)
            && opt_f32_ne(self.cpu_voltage, other.cpu_voltage)
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::CPU_POWER)
            && opt_f32_ne(self.cpu_power, other.cpu_power)
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::RAM_USAGE)
            && (self.ram_usage != other.ram_usage || self.ram_used_mb != other.ram_used_mb)
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::RAM_SPEED)
            && self.ram_speed_mhz != other.ram_speed_mhz
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::GPU_USAGE)
            && self.gpu_usage != other.gpu_usage
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::GPU_VOLTAGE)
            && opt_f32_ne(self.gpu_voltage, other.gpu_voltage)
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::GPU_POWER)
            && opt_f32_ne(self.gpu_power, other.gpu_power)
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::GPU_MEMORY)
            && self.vram_used_mb != other.vram_used_mb
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::GPU_MEMORY_CLOCK)
            && self.vram_speed_mhz != other.vram_speed_mhz
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::GPU_THROTTLE_REASONS)
            && self.gpu_throttle_reasons != other.gpu_throttle_reasons
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::GPU_POWER_LIMIT)
            && opt_f32_ne(self.gpu_power_limit, other.gpu_power_limit)
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::CPU_EFFECTIVE_CLOCK)
            && self.cpu_effective_mhz != other.cpu_effective_mhz
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::CPU_POWER_LIMIT)
            && self.cpu_pl1_watts != other.cpu_pl1_watts
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::GPU_ACTIVE_CLOCK)
            && self.gpu_active_mhz != other.gpu_active_mhz
        {
            return true;
        }
        if selection.contains(OverlayTelemetrySelection::CPU_THROTTLE_REASONS)
            && self.cpu_throttle_reasons != other.cpu_throttle_reasons
        {
            return true;
        }
        false
    }

    /// Formats a metric slot value directly into `out` (reusing its capacity) and returns its unit.
    pub(crate) fn write_metric_text_parts(
        &self,
        metric: &str,
        gpu: bool,
        temp_unit: TemperatureUnit,
        out: &mut String,
    ) -> &'static str {
        out.clear();
        match metric {
            "Fan Speed" => TelemetryText::write_fan_parts(
                if gpu {
                    self.gpu_fan_rpm
                } else {
                    self.cpu_fan_rpm
                },
                out,
            ),
            "Usage" => TelemetryText::write_parts(
                if gpu { self.gpu_usage } else { self.cpu_usage }.map(f64::from),
                "%",
                0,
                true,
                out,
            ),
            "Clock" => TelemetryText::write_parts(
                if gpu {
                    self.gpu_active_mhz.map(f64::from)
                } else {
                    None
                },
                "MHz",
                0,
                true,
                out,
            ),
            "Effective Clock" => TelemetryText::write_parts(
                if gpu {
                    None
                } else {
                    self.cpu_effective_mhz.map(f64::from)
                },
                "MHz",
                0,
                true,
                out,
            ),
            "Voltage" => TelemetryText::write_parts(
                if gpu {
                    self.gpu_voltage
                } else {
                    self.cpu_voltage
                }
                .map(f64::from),
                "v",
                3,
                true,
                out,
            ),
            "Memory" => {
                let mb = if gpu {
                    self.vram_used_mb
                } else {
                    self.ram_used_mb
                };
                TelemetryText::write_parts(mb.map(|v| f64::from(v) / 1024.0), "GB", 1, true, out)
            }
            "Memory Speed" => TelemetryText::write_parts(
                if gpu {
                    self.vram_speed_mhz
                } else {
                    self.ram_speed_mhz
                }
                .map(f64::from),
                "MHz",
                0,
                true,
                out,
            ),
            "Temperature" => TelemetryText::write_temperature_parts(
                if gpu { self.gpu_temp } else { self.cpu_temp }.map(f64::from),
                temp_unit,
                out,
            ),
            "Power Limit" => TelemetryText::write_parts(
                if gpu {
                    self.gpu_power_limit.map(f64::from)
                } else {
                    self.cpu_pl1_watts.map(f64::from)
                },
                "W",
                1,
                true,
                out,
            ),
            "Power" => TelemetryText::write_parts(
                if gpu { self.gpu_power } else { self.cpu_power }.map(f64::from),
                "W",
                1,
                true,
                out,
            ),
            "PerfCap Reason" | "Throttle Reason" => {
                if gpu {
                    GpuThrottleReasonText::write(self.gpu_throttle_reasons, out);
                } else {
                    CpuThrottleReasonText::write(self.cpu_throttle_reasons, out);
                }
                ""
            }
            _ => "",
        }
    }

    /// Formats a metric slot value and unit suffix for layout & rendering.
    pub fn metric_text_parts(
        &self,
        metric: &str,
        gpu: bool,
        temp_unit: TemperatureUnit,
    ) -> (String, &'static str) {
        let mut value = String::new();
        let unit = self.write_metric_text_parts(metric, gpu, temp_unit, &mut value);
        (value, unit)
    }
}

#[inline]
fn opt_f32_ne(a: Option<f32>, b: Option<f32>) -> bool {
    match (a, b) {
        (None, None) => false,
        (Some(x), Some(y)) => {
            if x.is_nan() && y.is_nan() {
                false
            } else {
                x != y
            }
        }
        _ => true,
    }
}

#[cfg(test)]
mod gpu_overlay_mapping_tests {
    use super::*;
    use preysense_contracts::{GpuTelemetry, TelemetrySample};

    fn live_gpu_snapshot() -> TelemetrySnapshot {
        TelemetrySnapshot {
            gpu: GpuTelemetry {
                supply: GpuSensorSupply::Available,
                temp_celsius: TelemetrySample::fresh(71, 10),
                power_watts: TelemetrySample::fresh(85.4, 10),
                power_limit_watts: TelemetrySample::fresh(115.0, 10),
                usage_percent: TelemetrySample::fresh(92.0, 10),
                core_clock_mhz: TelemetrySample::fresh(2100, 10),
                mem_clock_mhz: TelemetrySample::fresh(9000, 10),
                mem_used_mb: TelemetrySample::fresh(2048, 10),
                voltage: TelemetrySample::fresh(0.925, 10),
                throttle_reasons: TelemetrySample::fresh(0x004, 10),
            },
            ..Default::default()
        }

    }

    #[test]
    fn contract_gpu_nvml_fields_map_into_overlay_snapshot() {
        let converted = OverlayTelemetrySnapshot::from(&live_gpu_snapshot());
        assert!(converted.gpu_in_use);
        assert_eq!(converted.vram_used_mb, Some(2048));
        assert_eq!(converted.gpu_power_limit_watts, Some(115.0));
        assert_eq!(converted.gpu_voltage, Some(0.925));
        assert_eq!(converted.gpu_throttle_reasons, Some(0x004));
        assert_eq!(read_graph_value(&converted, "Memory", true), 2048.0);
        assert_eq!(read_graph_value(&converted, "Power Limit", true), 115.0);
        assert_eq!(read_graph_value(&converted, "Voltage", true), 0.925);

        let mut state = OverlayHardwareState::default();
        state.apply_snapshot(&converted);
        assert_eq!(state.vram_used_mb, Some(2048));
        assert_eq!(state.gpu_power_limit, Some(115.0));
        assert_eq!(state.gpu_voltage, Some(0.925));
        assert_eq!(state.gpu_throttle_reasons, Some(0x004));
        assert_eq!(
            state.metric_text_parts("Memory", true, TemperatureUnit::Celsius),
            ("2.0".to_owned(), "GB")
        );
        assert_eq!(
            state.metric_text_parts("Voltage", true, TemperatureUnit::Celsius),
            ("0.925".to_owned(), "v")
        );
    }

    #[test]
    fn missing_or_asleep_gpu_nvml_fields_stay_unavailable() {
        let mut missing = live_gpu_snapshot();
        missing.gpu.mem_used_mb = TelemetrySample::unavailable(10);
        missing.gpu.power_limit_watts = TelemetrySample::unavailable(10);
        missing.gpu.throttle_reasons = TelemetrySample::unavailable(10);
        let converted_missing = OverlayTelemetrySnapshot::from(&missing);
        assert_eq!(converted_missing.vram_used_mb, None);
        assert_eq!(converted_missing.gpu_power_limit_watts, None);
        assert_eq!(converted_missing.gpu_throttle_reasons, None);

        let mut asleep = live_gpu_snapshot();
        asleep.gpu.supply = GpuSensorSupply::ConfirmedAsleep;
        let converted_asleep = OverlayTelemetrySnapshot::from(&asleep);
        assert!(!converted_asleep.gpu_in_use);
        assert_eq!(converted_asleep.vram_used_mb, None);
        assert_eq!(converted_asleep.gpu_power_limit_watts, None);
        assert_eq!(converted_asleep.gpu_throttle_reasons, None);

        let mut zero_vram = live_gpu_snapshot();
        zero_vram.gpu.mem_used_mb = TelemetrySample::fresh(0, 10);
        zero_vram.gpu.throttle_reasons = TelemetrySample::fresh(0, 10);
        let converted_zero = OverlayTelemetrySnapshot::from(&zero_vram);
        assert_eq!(converted_zero.vram_used_mb, Some(0));
        assert_eq!(converted_zero.gpu_throttle_reasons, Some(0));
    }

    #[test]
    fn gpu_voltage_forwards_only_when_fresh_positive_and_awake() {
        let mut unavailable = live_gpu_snapshot();
        unavailable.gpu.voltage = TelemetrySample::unavailable(10);
        assert_eq!(OverlayTelemetrySnapshot::from(&unavailable).gpu_voltage, None);

        let mut stale = live_gpu_snapshot();
        stale.gpu.voltage = TelemetrySample::stale(0.925, 10);
        assert_eq!(OverlayTelemetrySnapshot::from(&stale).gpu_voltage, None);

        let mut asleep = live_gpu_snapshot();
        asleep.gpu.supply = GpuSensorSupply::ConfirmedAsleep;
        let asleep_overlay = OverlayTelemetrySnapshot::from(&asleep);
        assert_eq!(asleep_overlay.gpu_voltage, None);

        for invalid in [0.0, -0.5, f32::NAN, f32::INFINITY] {
            let mut snap = live_gpu_snapshot();
            snap.gpu.voltage = TelemetrySample::fresh(invalid, 10);
            assert_eq!(OverlayTelemetrySnapshot::from(&snap).gpu_voltage, None);
        }

        let mut state = OverlayHardwareState::default();
        state.apply_snapshot(&OverlayTelemetrySnapshot::from(&live_gpu_snapshot()));
        assert_eq!(state.gpu_voltage, Some(0.925));
        state.apply_snapshot(&asleep_overlay);
        assert_eq!(state.gpu_voltage, None);
    }
}
