//! Authoritative runtime orchestration, capability detection, unified fan control
//! and firmware-specific adapters, CPU tuning, battery/calibration, display/CCD/overdrive,
//! game store discovery/artwork/sessions, demand-driven telemetry, diagnostics, updater,
//! and deterministic mock hardware transports.

pub mod battery;
pub mod cpu;
pub mod diagnostics;
pub mod display;
pub mod fans;
pub mod games;
pub mod gpu_switch;
pub mod hardware_runtime;
pub mod mock;
pub mod orchestrator;
pub mod policy;
pub mod production_adapters;
pub mod scheduler;
pub mod telemetry;
pub mod updater;

pub use mock::{MockFault, MockHardwareBackend, RecordedOp};
pub use orchestrator::{CoordinatorHandle, CoordinatorRuntimeState, HardwareCoordinator};
