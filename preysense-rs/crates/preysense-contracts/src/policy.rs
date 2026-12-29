//! Canonical hardware policy resolution types, calibration provenance,
//! compact lossless fan table representations, and schema migration metadata.

use serde::{Deserialize, Serialize};

use crate::domain::{FanControlMethod, FanControlMode, PowerMode, PowerSourceKind};
use crate::protocol::StateGeneration;

/// Tri-state override value preserving the exact distinction between:
/// - `Inherit` (absent / null: follow lower-precedence layer or mode default)
/// - `Disabled` (explicitly off / cleared override)
/// - `Value(T)` (explicit value, including meaningful zero such as `0 RPM` or `0%`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PolicyOverride<T> {
    #[default]
    Inherit,
    Disabled,
    Value(T),
}

impl<T> PolicyOverride<T> {
    pub fn as_option(&self) -> Option<&T> {
        match self {
            Self::Value(v) => Some(v),
            _ => None,
        }
    }

    pub fn is_inherit(&self) -> bool {
        matches!(self, Self::Inherit)
    }

    pub fn is_disabled(&self) -> bool {
        matches!(self, Self::Disabled)
    }
}

/// Provenance identity for verified factory calibrations.
/// Calibration entries MUST be preserved even when compacting configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CalibrationProvenance {
    pub model: Option<String>,
    pub board_product: Option<String>,
    pub bios_version: Option<String>,
    pub ec_version: Option<String>,
    pub measured_at_utc: Option<String>,
}

/// Compact, lossless, self-describing Software fan curve table.
/// Each row is `[cpu_temp_c, gpu_temp_c, cpu_target, gpu_target]` where targets
/// are either absolute RPMs or boost percentages as indicated by `target_unit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FanTargetUnit {
    #[default]
    Rpm,
    BoostPercent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactFanCurveTable {
    pub columns: [String; 4],
    pub unit: FanTargetUnit,
    pub rows: Vec<[u16; 4]>,
}

/// Compact, lossless, self-describing native firmware stage table.
/// Preserves exact stage index, transition/hysteresis, rise/fall thresholds,
/// CPU/GPU RPM targets, and filter flags without repeating field names per row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactNativeStageTable {
    pub layout_id: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<i32>>,
    pub cpu_ceiling_rpm: Option<u32>,
    pub gpu_ceiling_rpm: Option<u32>,
}

/// Precedence layers feeding the single authoritative profile resolver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PolicyLayer {
    FactoryBaseline = 0,
    PerformanceMode = 1,
    PowerSource = 2,
    GameProfile = 3,
    SessionOverride = 4,
}

/// Effective CPU power/boost/thermal settings produced by the resolver.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ResolvedCpuPolicy {
    pub apply_limits: bool,
    pub pl1_watts: Option<u32>,
    pub pl2_watts: Option<u32>,
    pub tau_seconds: Option<u32>,
    pub boost_mode: Option<u8>,
    pub windows_power_mode: Option<String>,
    pub thermal_limit_celsius: Option<u8>,
    pub source_layer: Option<PolicyLayer>,
}

/// Effective GPU settings produced by the resolver.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ResolvedGpuPolicy {
    pub apply_limits: bool,
    pub power_cap_watts: Option<u32>,
    pub nominal_baseline_watts: Option<u32>,
    pub source_layer: Option<PolicyLayer>,
}

/// Effective fan settings produced by the resolver.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ResolvedFanPolicy {
    pub mode: FanControlMode,
    pub method: FanControlMethod,
    pub cool_boost: Option<bool>,
    pub source_layer: Option<PolicyLayer>,
}

/// Complete validated effective hardware policy computed by the single
/// authoritative `ProfileResolver` — never computed independently inside views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedHardwarePolicy {
    pub generation: StateGeneration,
    pub power_source: PowerSourceKind,
    pub power_mode: PowerMode,
    pub active_game_id: Option<String>,
    pub cpu: ResolvedCpuPolicy,
    pub gpu: ResolvedGpuPolicy,
    pub fan: ResolvedFanPolicy,
    pub adapter_power_limit_watts: Option<u32>,
}

/// Audit summary emitted when migrating SchemaVersion 4 -> SchemaVersion 5.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ConfigMigrationReport {
    pub from_version: u32,
    pub to_version: u32,
    pub backup_path: Option<String>,
    pub preserved_unknown_fields: usize,
    pub preserved_calibrations: usize,
    pub warnings: Vec<String>,
}
