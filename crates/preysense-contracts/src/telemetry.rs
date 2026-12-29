use serde::{Deserialize, Serialize};

use crate::domain::{GpuSensorSupply, PowerSourceKind};

/// Bitflags representing active telemetry consumers (demand-driven polling).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct TelemetryDemand(pub u32);

impl TelemetryDemand {
    pub const NONE: Self = Self(0);
    pub const MAIN_WINDOW: Self = Self(1 << 0);
    pub const OVERLAY: Self = Self(1 << 1);
    pub const FAN_CONTROLLER: Self = Self(1 << 2);
    pub const FAN_WINDOW: Self = Self(1 << 3);
    pub const METRICS_WINDOW: Self = Self(1 << 4);
    pub const BATTERY_WINDOW: Self = Self(1 << 5);

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn needs_gpu(self) -> bool {
        (self.0
            & (Self::MAIN_WINDOW.0
                | Self::OVERLAY.0
                | Self::FAN_CONTROLLER.0
                | Self::FAN_WINDOW.0
                | Self::METRICS_WINDOW.0))
            != 0
    }

    pub const fn needs_battery(self) -> bool {
        (self.0 & (Self::MAIN_WINDOW.0 | Self::BATTERY_WINDOW.0 | Self::OVERLAY.0)) != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum TelemetryFreshness {
    #[default]
    Unavailable,
    Fresh,
    Stale,
}

/// Preserves explicit timestamp, freshness, and unavailable (`None`) semantics.
/// Never fabricate zero for missing sensor readings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySample<T> {
    pub value: Option<T>,
    pub timestamp_ns: u64,
    pub freshness: TelemetryFreshness,
}

impl<T> Default for TelemetrySample<T> {
    fn default() -> Self {
        Self::unavailable(0)
    }
}

impl<T> TelemetrySample<T> {
    pub const fn fresh(value: T, timestamp_ns: u64) -> Self {
        Self {
            value: Some(value),
            timestamp_ns,
            freshness: TelemetryFreshness::Fresh,
        }
    }

    pub const fn stale(value: T, timestamp_ns: u64) -> Self {
        Self {
            value: Some(value),
            timestamp_ns,
            freshness: TelemetryFreshness::Stale,
        }
    }

    pub const fn unavailable(timestamp_ns: u64) -> Self {
        Self {
            value: None,
            timestamp_ns,
            freshness: TelemetryFreshness::Unavailable,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CpuTelemetry {
    pub pl1_watts: TelemetrySample<i32>,
    pub pl2_watts: TelemetrySample<i32>,
    pub voltage: TelemetrySample<f32>,
    pub active_clock_mhz: TelemetrySample<i32>,
    pub effective_clock_mhz: TelemetrySample<i32>,
    pub temp_celsius: TelemetrySample<i32>,
    pub package_power_watts: TelemetrySample<f32>,
    pub tj_max_celsius: TelemetrySample<i32>,
    pub effective_thermal_limit_celsius: TelemetrySample<i32>,
    pub throttle_reasons: TelemetrySample<u64>,
    pub usage_percent: TelemetrySample<f32>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuTelemetry {
    pub supply: GpuSensorSupply,
    pub temp_celsius: TelemetrySample<i32>,
    pub power_watts: TelemetrySample<f32>,
    pub power_limit_watts: TelemetrySample<f32>,
    pub usage_percent: TelemetrySample<f32>,
    pub core_clock_mhz: TelemetrySample<u32>,
    pub mem_clock_mhz: TelemetrySample<u32>,
    pub mem_used_mb: TelemetrySample<u32>,
    /// GPU core voltage in volts (`V`), converted from NVAPI `GetCurrentVoltage` microvolts.
    pub voltage: TelemetrySample<f32>,
    pub throttle_reasons: TelemetrySample<u64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct FanTelemetry {
    pub cpu_rpm: TelemetrySample<u32>,
    pub gpu_rpm: TelemetrySample<u32>,
    pub cpu_max_rpm: TelemetrySample<u32>,
    pub gpu_max_rpm: TelemetrySample<u32>,
    pub native_stage: TelemetrySample<u8>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BatteryTelemetry {
    pub percent: TelemetrySample<f32>,
    pub power_source: PowerSourceKind,
    /// Signed power in watts (positive charging / negative discharging; check sign convention in core).
    pub power_watts: TelemetrySample<f32>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub sequence: u64,
    pub captured_at_ns: u64,
    pub cpu: CpuTelemetry,
    pub gpu: GpuTelemetry,
    pub fans: FanTelemetry,
    pub battery: BatteryTelemetry,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_telemetry_default_leaves_nvml_overlay_fields_unavailable() {
        let gpu = GpuTelemetry::default();
        assert_eq!(gpu.power_limit_watts.value, None);
        assert_eq!(gpu.mem_used_mb.value, None);
        assert_eq!(gpu.voltage.value, None);
        assert_eq!(gpu.throttle_reasons.value, None);
        assert_eq!(
            gpu.power_limit_watts.freshness,
            TelemetryFreshness::Unavailable
        );
        assert_eq!(gpu.mem_used_mb.freshness, TelemetryFreshness::Unavailable);
        assert_eq!(gpu.voltage.freshness, TelemetryFreshness::Unavailable);
        assert_eq!(
            gpu.throttle_reasons.freshness,
            TelemetryFreshness::Unavailable
        );
    }
}
