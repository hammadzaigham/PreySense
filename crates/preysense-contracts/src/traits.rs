use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::capability::RuntimeCapabilityDescriptor;
use crate::domain::{FanControlMode, GpuMuxMode, PowerMode, PowerSourceKind};
use crate::lighting::LightingRgb;
use crate::telemetry::{TelemetryDemand, TelemetrySnapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum BatteryCalibrationState {
    #[default]
    Unsupported,
    Idle,
    Active,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatteryCalibrationCapability {
    pub capability: RuntimeCapabilityDescriptor,
    pub state: BatteryCalibrationState,
    pub requires_ac: bool,
}

#[derive(Debug, Error)]
pub enum HardwareBackendError {
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("temporarily unavailable: {0}")]
    TemporarilyUnavailable(String),
    #[error("rejected: {0}")]
    Rejected(String),
    #[error("hardware failure: {0}")]
    Failed(String),
    #[error("partial failure: {0}")]
    PartialFailure(String),
}

/// Transport-agnostic lighting output sink implemented by hardware adapters.
pub trait LightingTransportSink: Send + Sync {
    fn device_id(&self) -> &str;
    fn kind(&self) -> crate::lighting::LightingSinkKind;
    fn led_count(&self) -> usize;
    fn max_target_fps(&self) -> u32;
    fn supports_hardware_effects(&self) -> bool;
    fn apply_frame(&mut self, frame_cells: &[LightingRgb], brightness_percent: u8) -> bool;
    fn apply_static(&mut self, led_colors: &[LightingRgb], brightness_percent: u8) -> bool;
    fn apply_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        random_colors: bool,
    ) -> bool;

    /// Dispatches a `BuiltInEffect` enum discriminant using the sink's native mapping.
    /// Defaults to [`Self::apply_hardware_effect`] for sinks whose protocol already maps it.
    fn apply_built_in_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        random_colors: bool,
    ) -> bool {
        self.apply_hardware_effect(
            mode_id,
            color,
            speed_percent,
            brightness_percent,
            direction,
            random_colors,
        )
    }
}

/// Abstract hardware backend consumed by the authoritative coordinator.
/// Allows deterministic fake/recorded backends in tests and real hardware in production.
pub trait HardwareBackend: Send {
    fn power_source(&self) -> PowerSourceKind;
    fn supported_power_modes(&self) -> Vec<PowerMode>;
    fn read_power_mode(&mut self) -> Result<PowerMode, HardwareBackendError>;
    fn write_power_mode(&mut self, mode: PowerMode) -> Result<PowerMode, HardwareBackendError>;

    fn set_fan_mode(
        &mut self,
        mode: FanControlMode,
    ) -> Result<FanControlMode, HardwareBackendError>;
    fn set_fan_boost(&mut self, cpu: u8, gpu: u8) -> Result<(u8, u8), HardwareBackendError>;
    fn set_cool_boost(&mut self, enabled: bool) -> Result<bool, HardwareBackendError>;
    fn restore_factory_fans(&mut self) -> Result<(), HardwareBackendError>;

    fn read_gpu_mux(&mut self) -> Result<Option<GpuMuxMode>, HardwareBackendError>;
    fn write_gpu_mux(&mut self, mux: GpuMuxMode) -> Result<GpuMuxMode, HardwareBackendError>;

    fn sample_telemetry(&mut self, demand: TelemetryDemand, now_ns: u64) -> TelemetrySnapshot;

    fn battery_calibration_capability(&mut self) -> BatteryCalibrationCapability;
    fn set_battery_calibration(
        &mut self,
        start: bool,
    ) -> Result<BatteryCalibrationState, HardwareBackendError>;

    fn shutdown_and_restore(&mut self) -> Result<(), HardwareBackendError>;
}
