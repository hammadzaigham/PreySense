//! Overlay telemetry state, formatting helpers, graph value extraction, and
//! CPU/GPU throttle-reason bitmask decoders.
//!
//! Mirrors:
//! - `PreySense.Overlay/CpuThrottleReasonText.cs`
//! - `PreySense.Overlay/GpuThrottleReasonText.cs`
//! - `PreySense.Overlay/TelemetryText.cs`
//! - `PreySense.Overlay/TelemetryGraphValue.cs`
//! - `PreySense.Overlay/HardwareControl.cs`

use std::cell::RefCell;

use preysense_contracts::{GpuSensorSupply, TelemetrySnapshot, TemperatureUnit};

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

#[derive(Default)]
struct CachedMaskText {
    last_mask: Option<u64>,
    last_text: Option<String>,
}

thread_local! {
    static CPU_THROTTLE_CACHE: RefCell<CachedMaskText> = RefCell::new(CachedMaskText::default());
    static GPU_THROTTLE_CACHE: RefCell<CachedMaskText> = RefCell::new(CachedMaskText::default());
}

fn format_bitmask(
    mask: Option<u64>,
    table: &[(u64, &str)],
    cache: &'static std::thread::LocalKey<RefCell<CachedMaskText>>,
) -> String {
    let Some(bits) = mask else {
        return "-".to_owned();
    };
    cache.with(|cell| {
        let mut guard = cell.borrow_mut();
        if guard.last_mask == Some(bits)
            && let Some(ref cached) = guard.last_text
        {
            return cached.clone();
        }
        let text = if bits == 0 {
            "None".to_owned()
        } else {
            let mut remaining = bits;
            let mut out = String::new();
            for &(reason_mask, label) in table {
                if (remaining & reason_mask) != 0 {
                    if !out.is_empty() {
                        out.push('/');
                    }
                    out.push_str(label);
                    remaining &= !reason_mask;
                }
            }
            if remaining != 0 {
                if !out.is_empty() {
                    out.push('/');
                }
                out.push_str("Other");
            }
            out
        };
        guard.last_mask = Some(bits);
        guard.last_text = Some(text.clone());
        text
    })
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
        format_bitmask(mask, &CPU_THROTTLE_REASONS, &CPU_THROTTLE_CACHE)
    }
}

/// Compact labels for NVIDIA NVML clocks-event bitmask (not NVAPI PerfCap IDs).
#[derive(Debug, Clone, Copy, Default)]
pub struct GpuThrottleReasonText;

impl GpuThrottleReasonText {
    pub fn format(mask: Option<u64>) -> String {
        format_bitmask(mask, &GPU_THROTTLE_REASONS, &GPU_THROTTLE_CACHE)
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

    pub fn format_parts(
        value: Option<f64>,
        unit: &'static str,
        decimals: usize,
        allow_zero: bool,
    ) -> (String, &'static str) {
        let Some(v) = value else {
            return (UNAVAILABLE_TEXT.to_owned(), "");
        };
        if !v.is_finite() || v < 0.0 || (!allow_zero && v == 0.0) {
            return (UNAVAILABLE_TEXT.to_owned(), "");
        }
        (format!("{v:.decimals$}"), unit)
    }

    /// Formats live power readings with 1 decimal place (`0.0 W`), or `—` when unavailable.
    pub fn format_power(watts: Option<f64>) -> String {
        Self::format(watts, "W", 1, true)
    }

    /// Formats live power readings spaced with `0.0 W` for summary readouts, or `—`.
    pub fn format_power_spaced(watts: Option<f64>) -> String {
        Self::format(watts, " W", 1, true)
    }

    /// Formats a temperature in Celsius or Fahrenheit; `0` is treated as unavailable.
    pub fn format_temperature_parts(
        celsius: Option<f64>,
        unit: TemperatureUnit,
    ) -> (String, &'static str) {
        let suffix = temperature_unit_suffix(unit);
        let Some(c) = celsius else {
            return (UNAVAILABLE_TEXT.to_owned(), "");
        };
        if !c.is_finite() || c <= 0.0 {
            return (UNAVAILABLE_TEXT.to_owned(), "");
        }
        let converted = match unit {
            TemperatureUnit::Celsius => c,
            TemperatureUnit::Fahrenheit => c * 9.0 / 5.0 + 32.0,
        };
        (format!("{converted:.0}"), suffix)
    }

    /// Formats fan RPM; `0 RPM` is a valid reading while negative/`None` renders as `—`.
    pub fn format_fan_parts(rpm: Option<i32>) -> (String, &'static str) {
        match rpm {
            Some(r) if r >= 0 => (r.to_string(), "RPM"),
            _ => (UNAVAILABLE_TEXT.to_owned(), ""),
        }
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
    pub frame_process_id: Option<u32>,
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
            cpu_pl1_watts: None,
            cpu_pl2_watts: None,
            cpu_voltage: None,
            cpu_active_freq_mhz: None,
            cpu_effective_freq_mhz: None,
            cpu_rpm: snap.fans.cpu_rpm.value.map(|v| v as i32),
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
            gpu_power_limit_watts: None,
            gpu_voltage: None,
            gpu_active_clock_mhz: if gpu_in_use {
                snap.gpu.core_clock_mhz.value.map(|v| v as i32)
            } else {
                None
            },
            gpu_rpm: snap.fans.gpu_rpm.value.map(|v| v as i32),
            gpu_throttle_reasons: None,
            vram_used_mb: None,
            vram_speed_mhz: if gpu_in_use {
                snap.gpu.mem_clock_mhz.value.map(|v| v as i32)
            } else {
                None
            },
            frames_per_second: None,
            frame_time_ms: None,
            frame_process_id: None,
        }
    }
}

/// Frame sample returned by `HardwareOverlay::sample_frame_telemetry`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FrameTelemetry {
    pub frames_per_second: Option<f64>,
    pub frame_time_ms: Option<f64>,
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

    /// Formats a metric slot value and unit suffix for layout & rendering.
    pub fn metric_text_parts(
        &self,
        metric: &str,
        gpu: bool,
        temp_unit: TemperatureUnit,
    ) -> (String, &'static str) {
        match metric {
            "Fan Speed" => TelemetryText::format_fan_parts(if gpu {
                self.gpu_fan_rpm
            } else {
                self.cpu_fan_rpm
            }),
            "Usage" => TelemetryText::format_parts(
                if gpu { self.gpu_usage } else { self.cpu_usage }.map(f64::from),
                "%",
                0,
                true,
            ),
            "Clock" => TelemetryText::format_parts(
                if gpu {
                    self.gpu_active_mhz.map(f64::from)
                } else {
                    None
                },
                "MHz",
                0,
                true,
            ),
            "Effective Clock" => TelemetryText::format_parts(
                if gpu {
                    None
                } else {
                    self.cpu_effective_mhz.map(f64::from)
                },
                "MHz",
                0,
                true,
            ),
            "Voltage" => TelemetryText::format_parts(
                if gpu {
                    self.gpu_voltage
                } else {
                    self.cpu_voltage
                }
                .map(f64::from),
                "v",
                3,
                true,
            ),
            "Memory" => {
                let mb = if gpu {
                    self.vram_used_mb
                } else {
                    self.ram_used_mb
                };
                TelemetryText::format_parts(mb.map(|v| f64::from(v) / 1024.0), "GB", 1, true)
            }
            "Memory Speed" => TelemetryText::format_parts(
                if gpu {
                    self.vram_speed_mhz
                } else {
                    self.ram_speed_mhz
                }
                .map(f64::from),
                "MHz",
                0,
                true,
            ),
            "Temperature" => TelemetryText::format_temperature_parts(
                if gpu { self.gpu_temp } else { self.cpu_temp }.map(f64::from),
                temp_unit,
            ),
            "Power Limit" => TelemetryText::format_parts(
                if gpu {
                    self.gpu_power_limit.map(f64::from)
                } else {
                    self.cpu_pl1_watts.map(f64::from)
                },
                "W",
                1,
                true,
            ),
            "Power" => TelemetryText::format_parts(
                if gpu { self.gpu_power } else { self.cpu_power }.map(f64::from),
                "W",
                1,
                true,
            ),
            "PerfCap Reason" | "Throttle Reason" => {
                let text = if gpu {
                    GpuThrottleReasonText::format(self.gpu_throttle_reasons)
                } else {
                    CpuThrottleReasonText::format(self.cpu_throttle_reasons)
                };
                (text, "")
            }
            _ => (String::new(), ""),
        }
    }
}
