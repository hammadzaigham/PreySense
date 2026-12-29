//! Domain types, three-state capability descriptors, strongly typed internal
//! command/event protocol, telemetry snapshots, and shared crate traits.
//!
//! Architectural invariant: this crate MUST NEVER depend on UI, GPU, driver,
//! platform, or hardware implementation crates.

pub mod capability;
pub mod clock;
pub mod domain;
pub mod lifecycle;
pub mod lighting;
pub mod policy;
pub mod protocol;
pub mod telemetry;
pub mod traits;
pub mod transaction;
pub mod transport_health;

pub use capability::{RuntimeCapabilityDescriptor, RuntimeCapabilityState};
pub use clock::{Clock, FakeClock, SystemClock};
pub use domain::{
    ApplicationTheme, FanControlMethod, FanControlMode, GpuModeTile, GpuMuxMode, GpuSensorSupply,
    ModeKeyBehavior, OverlayTheme, PowerMode, PowerSourceKind, TemperatureUnit,
    UpdateCheckFrequency,
};
pub use lifecycle::{ManagedSubsystem, StartupTier, SubsystemLifecycleState};
pub use lighting::{LightingRgb, LightingSinkConfig, LightingSinkKind, LightingSinkSyncMode};
pub use policy::{
    CalibrationProvenance, CompactFanCurveTable, CompactNativeStageTable, ConfigMigrationReport,
    FanTargetUnit, PolicyLayer, PolicyOverride, ResolvedCpuPolicy, ResolvedFanPolicy,
    ResolvedGpuPolicy, ResolvedHardwarePolicy,
};
pub use protocol::{
    CommandEnvelope, CommandOutcome, CommandResult, FanCommand, HardwareCommand, HardwareEvent,
    RequestId, SettingState, StateGeneration,
};
pub use telemetry::{
    BatteryTelemetry, CpuTelemetry, FanTelemetry, GpuTelemetry, TelemetryDemand,
    TelemetryFreshness, TelemetrySample, TelemetrySnapshot,
};
pub use traits::{
    BatteryCalibrationCapability, BatteryCalibrationState, HardwareBackend, HardwareBackendError,
    LightingTransportSink,
};
pub use transaction::{
    HardwareTransactionPlan, HardwareTransactionReport, HardwareTransactionStep, StepRecoveryKind,
    TransactionStepOutcome,
};
pub use transport_health::{
    TransportAcquireError, TransportDomain, TransportHealthState, TransportHealthThresholds,
    TransportHealthTracker, TransportLaneSnapshot, TransportPermit,
};
