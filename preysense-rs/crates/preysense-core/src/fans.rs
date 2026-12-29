//! Unified fan control architecture: hardware profile registry, Quanta/Compal
//! binary codecs and coherent snapshot readers, exact ROM factory tables,
//! curve follower and two-zone CPU thermal demand smoothing, native EC table
//! compilers and 1 Hz simulator, Direct EC Boost / Compal PECM controllers,
//! `FanControlCoordinator`, and all thin per-family adapters.

pub mod compass_transition;
pub mod controllers;
pub mod coordinator;
pub mod curve;
pub mod discovery_controller;
pub mod quanta;
pub mod references;
pub mod registry;
pub mod software_loop;
pub mod types;
pub mod zpc_controller;

pub use controllers::{
    CompassFanTableCompiler, DirectEcBoostWmiAdapter, DirectEcFanBoostController, EcXramTransport,
    FactoryBoostWriter, NativeEcFanTableController, NativeEcSimulator, ZgrjFanTableTransport,
    ZgrjSoftwareApplyResult, ZgrjSoftwareFanController, ZpcFanTableCompiler,
};
pub use coordinator::{
    CompalCalibration, CompalFanAdapter, CompassFanAdapter, DiscoveryFanAdapter, EtronFanAdapter,
    FanControlCoordinator, FanHardwareAdapter, Neo16SMacanFanAdapter, ZgrjFanAdapter,
    ZpcFanAdapter,
};
pub use curve::{
    FanCurveFollower, SoftwareCpuTempFilter, SoftwareCpuThermalHints, SoftwareFanResponseMode,
    SoftwareGpuTempFilter, SoftwareGpuThermalPolicy, SoftwareGpuThermalPolicyResolver,
};
pub use quanta::{
    Compal8051ReferenceHelper, EXPECTED_ITE_CHIP_ID, FANM_ADDR, GPU_STAGE_ADDR, LOADED_SLOT_ADDR,
    NativeFanTableBinaryCodec, QUANTA_TABLE_BASE, QuantaEcSnapshotReader, QuantaFanSlotMapping,
    SNAPSHOT_SIZE_BYTES, STAGE_ADDR, VARIANT_SELECTOR_ADDR, format_wmi_mode_name, hex_decode,
    hex_encode_lower,
};
pub use references::{
    ClubmanFanReference, CompalFanCurve, CompassFanReference, CompassFanStage,
    DiscoveryFanReference, EtronFanReference, FactoryFanReference, MacanFanReference,
    Phn1672FanReference, ZpcFanReference, ZpcFanTable, ZpdFanReference,
};
pub use registry::{
    FactoryFanPreviewCurve, FanHardwareProfile, FanHardwareProfileRegistry, FanReferenceResolution,
    FanReferenceResolver, FanRpmEstimate, FanVariantSource,
};
pub use software_loop::{
    SOFTWARE_AUTO_RESTORE_RETRY_BACKOFF_MS, SOFTWARE_RECOVERY_REQUIRED_SAMPLES,
    SOFTWARE_SMOOTHING_THERMAL_STATUS_MASK, SoftwareFanActuatorMode, SoftwareFanLoop,
    SoftwareFanLoopPhase, SoftwareFanTickDecision, has_active_thermal_status,
};
pub use types::{
    DISABLED_TRIP_CELSIUS, EcFanPolicy, FactoryFanStage, FactoryFanTable, FanBoostReference,
    FanControlAuthority, FanControlPoint, FanCurveInterpolationMode, FanCurveProfile, FanFamilyId,
    FanHardwareCapabilities, FanReferenceIdentity, FanStage, NativeEcStageConfig,
    NativeFanControlMethods, NativeFanTableLayout, NativeFieldAccess, NativeRestorationCapability,
    NativeStageCoupling, NativeStageFieldPermissions, NativeStageRole, NativeWriteCapability,
    SoftwareCoolingPoint,
};
