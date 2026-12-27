//! Core fan domain types, layouts, capabilities, authority contracts, and `EcFanPolicy`.

use preysense_contracts::{FanControlMethod, FanControlMode};

/// Sentinel temperature (°C) disabling a rising/falling EC stage transition.
pub const DISABLED_TRIP_CELSIUS: i32 = 127;

/// Canonical native EC fan-table hardware family identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FanFamilyId {
    Neo16S,
    Macan,
    Compass,
    Zpc,
    Discovery,
    Etron,
    Compal,
}

/// System identity tuple used for strict hardware qualification.
/// Never infer compatibility from EC chip ID or register address alone.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FanReferenceIdentity {
    pub model: Option<String>,
    pub bios_version: Option<String>,
    pub ec_version: Option<String>,
    pub board_product: Option<String>,
}

impl FanReferenceIdentity {
    pub fn new(
        model: impl Into<String>,
        bios_version: Option<&str>,
        ec_version: Option<&str>,
        board_product: Option<&str>,
    ) -> Self {
        Self {
            model: Some(model.into()),
            bios_version: bios_version.map(str::to_string),
            ec_version: ec_version.map(str::to_string),
            board_product: board_product.map(str::to_string),
        }
    }
}

/// One EC-style fan stage matching `FanStage.cs`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FanStage {
    pub cpu_rise_c: i32,
    pub cpu_fall_c: i32,
    pub gpu_rise_c: i32,
    pub gpu_fall_c: i32,
    pub cpu_boost_percent: i32,
    pub gpu_boost_percent: i32,
}

impl FanStage {
    pub const fn rise_c(&self, gpu: bool) -> i32 {
        if gpu {
            self.gpu_rise_c
        } else {
            self.cpu_rise_c
        }
    }

    pub const fn boost_percent(&self, gpu: bool) -> i32 {
        if gpu {
            self.gpu_boost_percent
        } else {
            self.cpu_boost_percent
        }
    }

    pub fn normalize(&mut self) {
        self.cpu_rise_c = clamp_trip(self.cpu_rise_c);
        self.gpu_rise_c = clamp_trip(self.gpu_rise_c);
        self.cpu_fall_c = derive_fall(self.cpu_rise_c, self.cpu_fall_c);
        self.gpu_fall_c = derive_fall(self.gpu_rise_c, self.gpu_fall_c);
        self.cpu_boost_percent = self.cpu_boost_percent.clamp(0, 100);
        self.gpu_boost_percent = self.gpu_boost_percent.clamp(0, 100);
    }
}

const fn clamp_trip(value: i32) -> i32 {
    if value >= DISABLED_TRIP_CELSIUS {
        DISABLED_TRIP_CELSIUS
    } else if value < 1 {
        1
    } else if value > DISABLED_TRIP_CELSIUS - 1 {
        DISABLED_TRIP_CELSIUS - 1
    } else {
        value
    }
}

const fn derive_fall(rise: i32, fall: i32) -> i32 {
    if rise >= DISABLED_TRIP_CELSIUS {
        DISABLED_TRIP_CELSIUS
    } else if fall <= 0 {
        0
    } else if fall > rise - 1 {
        rise - 1
    } else {
        fall
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FanCurveInterpolationMode {
    Stepped,
    Linear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeEcStageConfig {
    pub cpu_rise_c: i32,
    pub cpu_fall_c: i32,
    pub gpu_rise_c: i32,
    pub gpu_fall_c: i32,
    pub cpu_target_rpm: i32,
    pub gpu_target_rpm: i32,
    pub transition_counter: i32,
    pub filter_enabled: bool,
}

impl Default for NativeEcStageConfig {
    fn default() -> Self {
        Self {
            cpu_rise_c: 0,
            cpu_fall_c: 0,
            gpu_rise_c: 0,
            gpu_fall_c: 0,
            cpu_target_rpm: 0,
            gpu_target_rpm: 0,
            transition_counter: 3,
            filter_enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FanControlPoint {
    pub temp_c: i32,
    pub boost_percent: i32,
    pub target_rpm: Option<i32>,
}

/// Shared Software cooling point preserving non-zero-anchored targets and optional per-fan override.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SoftwareCoolingPoint {
    pub cpu_temp_c: i32,
    pub gpu_temp_c: i32,
    pub cooling_percent: i32,
    pub gpu_cooling_percent: Option<i32>,
    pub cpu_target_rpm: Option<i32>,
    pub gpu_target_rpm: Option<i32>,
}

impl SoftwareCoolingPoint {
    pub fn demand(&self, gpu: bool) -> i32 {
        if gpu {
            self.gpu_cooling_percent.unwrap_or(self.cooling_percent)
        } else {
            self.cooling_percent
        }
    }

    pub const fn temperature(&self, gpu: bool) -> i32 {
        if gpu {
            self.gpu_temp_c
        } else {
            self.cpu_temp_c
        }
    }

    pub const fn target_rpm(&self, gpu: bool) -> Option<i32> {
        if gpu {
            self.gpu_target_rpm
        } else {
            self.cpu_target_rpm
        }
    }
}

/// Full fan curve profile matching `FanCurveProfile.cs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanCurveProfile {
    pub control_mode: FanControlMode,
    pub custom_method: FanControlMethod,
    pub interpolation_mode: FanCurveInterpolationMode,
    pub hysteresis_celsius: i32,
    pub decrease_delay_seconds: i32,
    pub software_cooling_points: Vec<SoftwareCoolingPoint>,
    pub native_lead_in_percent: i32,
    pub native_hysteresis_celsius: i32,
    pub native_transition_counter: i32,
    pub native_filter_enabled: bool,
    pub native_stages: Option<Vec<NativeEcStageConfig>>,
    pub native_custom_cpu_ceiling_rpm: Option<i32>,
    pub native_custom_gpu_ceiling_rpm: Option<i32>,
    pub stages: Vec<FanStage>,
}

impl FanCurveProfile {
    pub const DEFAULT_HYSTERESIS_CELSIUS: i32 = 3;
    pub const MAX_HYSTERESIS_CELSIUS: i32 = DISABLED_TRIP_CELSIUS - 1;
    pub const MAX_SOFTWARE_HYSTERESIS_CELSIUS: i32 = 5;
    pub const MAX_DECREASE_DELAY_SECONDS: i32 = 30;
    pub const MAX_SOFTWARE_DECREASE_DELAY_SECONDS: i32 = 5;
    pub const MAX_NATIVE_TRANSITION_COUNTER: i32 = 0xFF;
    pub const GENERIC_DEFAULT_TEMPS: [i32; 5] = [50, 60, 70, 80, 90];

    pub fn generic_default() -> Self {
        Self {
            control_mode: FanControlMode::Auto,
            custom_method: FanControlMethod::Software,
            interpolation_mode: FanCurveInterpolationMode::Linear,
            hysteresis_celsius: Self::DEFAULT_HYSTERESIS_CELSIUS,
            decrease_delay_seconds: 0,
            software_cooling_points: Self::GENERIC_DEFAULT_TEMPS
                .into_iter()
                .map(|t| SoftwareCoolingPoint {
                    cpu_temp_c: t,
                    gpu_temp_c: t,
                    cooling_percent: 0,
                    gpu_cooling_percent: None,
                    cpu_target_rpm: None,
                    gpu_target_rpm: None,
                })
                .collect(),
            native_lead_in_percent: 0,
            native_hysteresis_celsius: Self::DEFAULT_HYSTERESIS_CELSIUS,
            native_transition_counter: 0xFF,
            native_filter_enabled: true,
            native_stages: None,
            native_custom_cpu_ceiling_rpm: None,
            native_custom_gpu_ceiling_rpm: None,
            stages: Vec::new(),
        }
    }

    pub fn default_native_stages(factory: &FactoryFanTable) -> Vec<NativeEcStageConfig> {
        let count = factory
            .stages
            .len()
            .min(factory.layout.writable_record_count);
        factory.stages[..count]
            .iter()
            .map(|s| NativeEcStageConfig {
                cpu_rise_c: s.cpu_rise_c,
                cpu_fall_c: s.cpu_fall_c,
                gpu_rise_c: s.gpu_rise_c,
                gpu_fall_c: s.gpu_fall_c,
                cpu_target_rpm: s.cpu_target_rpm,
                gpu_target_rpm: s.gpu_target_rpm,
                transition_counter: s.transition_counter_raw,
                filter_enabled: s.filter_flag_raw == 1,
            })
            .collect()
    }

    /// Resolves native stages against the factory layout (recovering Discovery stage 11 if omitted).
    pub fn resolve_native_stages(&self, factory: &FactoryFanTable) -> Vec<NativeEcStageConfig> {
        let mut stages = self
            .native_stages
            .clone()
            .unwrap_or_else(|| Self::default_native_stages(factory));
        if factory.layout.layout_id == "PH16-71-ZGRB-E"
            && stages.len() == 11
            && factory.stages.len() == 12
        {
            let last = &factory.stages[11];
            stages.push(NativeEcStageConfig {
                cpu_rise_c: last.cpu_rise_c,
                cpu_fall_c: last.cpu_fall_c,
                gpu_rise_c: last.gpu_rise_c,
                gpu_fall_c: last.gpu_fall_c,
                cpu_target_rpm: last.cpu_target_rpm,
                gpu_target_rpm: last.gpu_target_rpm,
                transition_counter: last.transition_counter_raw,
                filter_enabled: last.filter_flag_raw == 1,
            });
        }
        stages
    }

    pub fn has_valid_software_cooling_points(points: &[SoftwareCoolingPoint]) -> bool {
        if points.is_empty() {
            return false;
        }
        let absolute = points[0].cpu_target_rpm.is_some();
        let mut prev_cpu = -1;
        let mut prev_gpu = -1;
        for pt in points {
            if pt.cpu_temp_c <= prev_cpu
                || pt.cpu_temp_c >= DISABLED_TRIP_CELSIUS
                || pt.gpu_temp_c <= prev_gpu
                || pt.gpu_temp_c >= DISABLED_TRIP_CELSIUS
                || !(0..=100).contains(&pt.cooling_percent)
                || pt
                    .gpu_cooling_percent
                    .is_some_and(|v| !(0..=100).contains(&v))
            {
                return false;
            }
            if absolute {
                if !matches!(pt.cpu_target_rpm, Some(0..=65535))
                    || !matches!(pt.gpu_target_rpm, Some(0..=65535))
                {
                    return false;
                }
            } else if pt.cpu_target_rpm.is_some() || pt.gpu_target_rpm.is_some() {
                return false;
            }
            prev_cpu = pt.cpu_temp_c;
            prev_gpu = pt.gpu_temp_c;
        }
        true
    }
}

/// Custom-mode EC duty clamp policy (`0..=100%`, zero RPM always permitted).
#[derive(Debug, Default)]
pub struct EcFanPolicy;

impl EcFanPolicy {
    pub const MIN_DUTY_PERCENT: i32 = 0;
    pub const MAX_DUTY_PERCENT: i32 = 100;

    pub const fn floor_percent(_temperature_c: f32) -> i32 {
        Self::MIN_DUTY_PERCENT
    }

    pub const fn clamp_duty(percent: i32) -> i32 {
        if percent < Self::MIN_DUTY_PERCENT {
            Self::MIN_DUTY_PERCENT
        } else if percent > Self::MAX_DUTY_PERCENT {
            Self::MAX_DUTY_PERCENT
        } else {
            percent
        }
    }
}

/// Stage coupling behavior between CPU and GPU sensors in an EC fan table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeStageCoupling {
    Unknown,
    CoupledCpuGpu,
    IndependentCpuGpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeStageRole {
    LeadIn,
    Normal,
    Terminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeFieldAccess {
    Unavailable,
    Protected,
    Constrained,
    Editable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeWriteCapability {
    OfflineReadOnly,
    OfflineCompilableOnly,
    ProductionVerifiedWritable,
    FactoryQualifiedRpmTargets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeRestorationCapability {
    Unverified,
    VerifiedXramAndModeRestore,
}

/// Bitflags describing verified control methods for an EC fan-table family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeFanControlMethods(pub u8);

impl NativeFanControlMethods {
    pub const NONE: Self = Self(0);
    pub const WMI_PERCENTAGE_BOOST: Self = Self(1 << 0);
    pub const DIRECT_EC_BOOST: Self = Self(1 << 1);
    pub const NATIVE_EC_FAN_TABLE: Self = Self(1 << 2);
    pub const OFFLINE_TABLE_COMPILATION: Self = Self(1 << 3);

    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) == flag.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeStageFieldPermissions {
    pub role: NativeStageRole,
    pub cpu_rise: NativeFieldAccess,
    pub cpu_fall: NativeFieldAccess,
    pub gpu_rise: NativeFieldAccess,
    pub gpu_fall: NativeFieldAccess,
    pub cpu_target_rpm: NativeFieldAccess,
    pub gpu_target_rpm: NativeFieldAccess,
    pub transition_counter: NativeFieldAccess,
    pub filter_flag: NativeFieldAccess,
    pub is_terminal_custom_ceiling: bool,
    pub is_reachable_in_normal_cooling: bool,
}

/// Complete wire-layout descriptor matching `NativeFanTableLayout.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeFanTableLayout {
    pub layout_id: &'static str,
    pub model_family: &'static str,
    pub record_count: usize,
    pub record_size: usize,
    pub snapshot_length: usize,
    pub big_endian_rpm: bool,
    pub stage_coupling: NativeStageCoupling,
    pub has_filter_flag: bool,
    pub has_terminal_custom_ceiling: bool,
    pub writable_record_count: usize,
    pub lead_in_target_editable: bool,
    pub supported_control_methods: NativeFanControlMethods,
    pub write_capability: NativeWriteCapability,
    pub restoration_capability: NativeRestorationCapability,
    pub lead_in_permissions: NativeStageFieldPermissions,
    pub normal_permissions: NativeStageFieldPermissions,
    pub terminal_permissions: NativeStageFieldPermissions,
}

impl NativeFanTableLayout {
    pub const STANDARD_SNAPSHOT_LENGTH: usize = 132;

    pub const fn table_size_bytes(&self) -> usize {
        self.record_count * self.record_size
    }

    pub const fn editable_graph_boundaries(&self) -> usize {
        self.writable_record_count.saturating_sub(1)
    }

    pub const fn uses_factory_boost(&self) -> bool {
        matches!(
            self.write_capability,
            NativeWriteCapability::OfflineReadOnly
        ) && self
            .supported_control_methods
            .contains(NativeFanControlMethods::DIRECT_EC_BOOST)
    }

    pub const fn is_live_write_supported(&self) -> bool {
        matches!(
            self.write_capability,
            NativeWriteCapability::ProductionVerifiedWritable
                | NativeWriteCapability::FactoryQualifiedRpmTargets
        )
    }

    pub const fn neo16s() -> Self {
        let lead_in = NativeStageFieldPermissions {
            role: NativeStageRole::LeadIn,
            cpu_rise: NativeFieldAccess::Editable,
            cpu_fall: NativeFieldAccess::Constrained,
            gpu_rise: NativeFieldAccess::Editable,
            gpu_fall: NativeFieldAccess::Constrained,
            cpu_target_rpm: NativeFieldAccess::Editable,
            gpu_target_rpm: NativeFieldAccess::Editable,
            transition_counter: NativeFieldAccess::Editable,
            filter_flag: NativeFieldAccess::Constrained,
            is_terminal_custom_ceiling: false,
            is_reachable_in_normal_cooling: true,
        };
        let normal = NativeStageFieldPermissions {
            role: NativeStageRole::Normal,
            cpu_rise: NativeFieldAccess::Editable,
            cpu_fall: NativeFieldAccess::Editable,
            gpu_rise: NativeFieldAccess::Editable,
            gpu_fall: NativeFieldAccess::Editable,
            cpu_target_rpm: NativeFieldAccess::Editable,
            gpu_target_rpm: NativeFieldAccess::Editable,
            transition_counter: NativeFieldAccess::Editable,
            filter_flag: NativeFieldAccess::Constrained,
            is_terminal_custom_ceiling: false,
            is_reachable_in_normal_cooling: true,
        };
        let terminal = NativeStageFieldPermissions {
            role: NativeStageRole::Terminal,
            cpu_rise: NativeFieldAccess::Protected,
            cpu_fall: NativeFieldAccess::Protected,
            gpu_rise: NativeFieldAccess::Protected,
            gpu_fall: NativeFieldAccess::Protected,
            cpu_target_rpm: NativeFieldAccess::Editable,
            gpu_target_rpm: NativeFieldAccess::Editable,
            transition_counter: NativeFieldAccess::Protected,
            filter_flag: NativeFieldAccess::Protected,
            is_terminal_custom_ceiling: true,
            is_reachable_in_normal_cooling: false,
        };
        Self {
            layout_id: "PHN16S-71-ZBJ-KQ",
            model_family: "Predator PHN16S-71 (ZBJ-KQ EC 1.08)",
            record_count: 12,
            record_size: 11,
            snapshot_length: Self::STANDARD_SNAPSHOT_LENGTH,
            big_endian_rpm: true,
            stage_coupling: NativeStageCoupling::CoupledCpuGpu,
            has_filter_flag: true,
            has_terminal_custom_ceiling: true,
            writable_record_count: 11,
            lead_in_target_editable: true,
            supported_control_methods: NativeFanControlMethods(
                NativeFanControlMethods::WMI_PERCENTAGE_BOOST.0
                    | NativeFanControlMethods::DIRECT_EC_BOOST.0
                    | NativeFanControlMethods::NATIVE_EC_FAN_TABLE.0
                    | NativeFanControlMethods::OFFLINE_TABLE_COMPILATION.0,
            ),
            write_capability: NativeWriteCapability::ProductionVerifiedWritable,
            restoration_capability: NativeRestorationCapability::VerifiedXramAndModeRestore,
            lead_in_permissions: lead_in,
            normal_permissions: normal,
            terminal_permissions: terminal,
        }
    }

    pub const fn macan() -> Self {
        let mut layout = Self::neo16s();
        layout.layout_id = "PHN16-73-Macan";
        layout.model_family = "Predator PHN16-73 (Macan_ARX EC 1.08)";
        layout
    }

    pub const fn compass() -> Self {
        let editable = NativeStageFieldPermissions {
            role: NativeStageRole::Normal,
            cpu_rise: NativeFieldAccess::Editable,
            cpu_fall: NativeFieldAccess::Editable,
            gpu_rise: NativeFieldAccess::Editable,
            gpu_fall: NativeFieldAccess::Editable,
            cpu_target_rpm: NativeFieldAccess::Editable,
            gpu_target_rpm: NativeFieldAccess::Editable,
            transition_counter: NativeFieldAccess::Editable,
            filter_flag: NativeFieldAccess::Unavailable,
            is_terminal_custom_ceiling: false,
            is_reachable_in_normal_cooling: true,
        };
        let mut lead_in = editable;
        lead_in.role = NativeStageRole::LeadIn;
        let mut terminal = editable;
        terminal.role = NativeStageRole::Terminal;
        Self {
            layout_id: "PHN16-71-ZGRJ",
            model_family: "Predator PHN16-71 (ZGRJ EC 1.05)",
            record_count: 11,
            record_size: 10,
            snapshot_length: Self::STANDARD_SNAPSHOT_LENGTH,
            big_endian_rpm: true,
            stage_coupling: NativeStageCoupling::IndependentCpuGpu,
            has_filter_flag: false,
            has_terminal_custom_ceiling: false,
            writable_record_count: 11,
            lead_in_target_editable: true,
            supported_control_methods: NativeFanControlMethods(
                NativeFanControlMethods::WMI_PERCENTAGE_BOOST.0
                    | NativeFanControlMethods::NATIVE_EC_FAN_TABLE.0
                    | NativeFanControlMethods::OFFLINE_TABLE_COMPILATION.0,
            ),
            write_capability: NativeWriteCapability::ProductionVerifiedWritable,
            restoration_capability: NativeRestorationCapability::VerifiedXramAndModeRestore,
            lead_in_permissions: lead_in,
            normal_permissions: editable,
            terminal_permissions: terminal,
        }
    }

    pub const fn discovery() -> Self {
        let base = Self::compass();
        let mut terminal = base.terminal_permissions;
        terminal.cpu_rise = NativeFieldAccess::Protected;
        terminal.gpu_rise = NativeFieldAccess::Protected;
        Self {
            layout_id: "PH16-71-ZGRB-E",
            model_family: "Predator PH16-71 / PH18-71 (ZGRB-E EC 1.06)",
            record_count: 12,
            record_size: 10,
            snapshot_length: Self::STANDARD_SNAPSHOT_LENGTH,
            big_endian_rpm: true,
            stage_coupling: NativeStageCoupling::CoupledCpuGpu,
            has_filter_flag: false,
            has_terminal_custom_ceiling: false,
            writable_record_count: 12,
            lead_in_target_editable: true,
            supported_control_methods: NativeFanControlMethods(
                NativeFanControlMethods::NATIVE_EC_FAN_TABLE.0
                    | NativeFanControlMethods::OFFLINE_TABLE_COMPILATION.0,
            ),
            write_capability: NativeWriteCapability::FactoryQualifiedRpmTargets,
            restoration_capability: NativeRestorationCapability::VerifiedXramAndModeRestore,
            lead_in_permissions: base.lead_in_permissions,
            normal_permissions: base.normal_permissions,
            terminal_permissions: terminal,
        }
    }

    pub const fn emira() -> Self {
        let lead_in = NativeStageFieldPermissions {
            role: NativeStageRole::LeadIn,
            cpu_rise: NativeFieldAccess::Editable,
            cpu_fall: NativeFieldAccess::Editable,
            gpu_rise: NativeFieldAccess::Editable,
            gpu_fall: NativeFieldAccess::Editable,
            cpu_target_rpm: NativeFieldAccess::Editable,
            gpu_target_rpm: NativeFieldAccess::Editable,
            transition_counter: NativeFieldAccess::Editable,
            filter_flag: NativeFieldAccess::Editable,
            is_terminal_custom_ceiling: false,
            is_reachable_in_normal_cooling: true,
        };
        let mut normal = lead_in;
        normal.role = NativeStageRole::Normal;
        let terminal = NativeStageFieldPermissions {
            role: NativeStageRole::Terminal,
            cpu_rise: NativeFieldAccess::Protected,
            cpu_fall: NativeFieldAccess::Protected,
            gpu_rise: NativeFieldAccess::Protected,
            gpu_fall: NativeFieldAccess::Protected,
            cpu_target_rpm: NativeFieldAccess::Protected,
            gpu_target_rpm: NativeFieldAccess::Protected,
            transition_counter: NativeFieldAccess::Protected,
            filter_flag: NativeFieldAccess::Protected,
            is_terminal_custom_ceiling: true,
            is_reachable_in_normal_cooling: false,
        };
        Self {
            layout_id: "PH16-73-ZPC",
            model_family: "Predator PH16-73 (ZPC EC 1.05)",
            record_count: 11,
            record_size: 11,
            snapshot_length: Self::STANDARD_SNAPSHOT_LENGTH,
            big_endian_rpm: true,
            stage_coupling: NativeStageCoupling::IndependentCpuGpu,
            has_filter_flag: true,
            has_terminal_custom_ceiling: true,
            writable_record_count: 10,
            lead_in_target_editable: true,
            supported_control_methods: NativeFanControlMethods(
                NativeFanControlMethods::WMI_PERCENTAGE_BOOST.0
                    | NativeFanControlMethods::NATIVE_EC_FAN_TABLE.0
                    | NativeFanControlMethods::OFFLINE_TABLE_COMPILATION.0,
            ),
            write_capability: NativeWriteCapability::FactoryQualifiedRpmTargets,
            restoration_capability: NativeRestorationCapability::Unverified,
            lead_in_permissions: lead_in,
            normal_permissions: normal,
            terminal_permissions: terminal,
        }
    }

    pub const fn etron() -> Self {
        Self {
            layout_id: "PH16-72-ZGWB-E",
            model_family: "Predator PH16-72 (ZGWB-E EC 1.05)",
            record_count: 12,
            record_size: 10,
            snapshot_length: Self::STANDARD_SNAPSHOT_LENGTH,
            big_endian_rpm: true,
            stage_coupling: NativeStageCoupling::IndependentCpuGpu,
            has_filter_flag: false,
            has_terminal_custom_ceiling: true,
            writable_record_count: 0,
            lead_in_target_editable: false,
            supported_control_methods: NativeFanControlMethods::DIRECT_EC_BOOST,
            write_capability: NativeWriteCapability::OfflineReadOnly,
            restoration_capability: NativeRestorationCapability::Unverified,
            lead_in_permissions: readonly_etron_permissions(NativeStageRole::LeadIn),
            normal_permissions: readonly_etron_permissions(NativeStageRole::Normal),
            terminal_permissions: readonly_etron_permissions(NativeStageRole::Terminal),
        }
    }
}

const fn readonly_etron_permissions(role: NativeStageRole) -> NativeStageFieldPermissions {
    NativeStageFieldPermissions {
        role,
        cpu_rise: NativeFieldAccess::Protected,
        cpu_fall: NativeFieldAccess::Protected,
        gpu_rise: NativeFieldAccess::Protected,
        gpu_fall: NativeFieldAccess::Protected,
        cpu_target_rpm: NativeFieldAccess::Protected,
        gpu_target_rpm: NativeFieldAccess::Protected,
        transition_counter: NativeFieldAccess::Protected,
        filter_flag: NativeFieldAccess::Unavailable,
        is_terminal_custom_ceiling: matches!(role, NativeStageRole::Terminal),
        is_reachable_in_normal_cooling: true,
    }
}

/// Rising factory target & boost conversion contract shared across Quanta and Compal curves.
pub trait FanBoostReference {
    fn estimate_target_rpm_at_temp(&self, temperature_c: i32, boost_percent: i32, gpu: bool)
    -> i32;
    fn estimate_boost_percent_at_temp(
        &self,
        temperature_c: i32,
        requested_rpm: i32,
        gpu: bool,
    ) -> i32;
}

/// Decoded row from a Quanta factory fan table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactoryFanStage {
    pub index: usize,
    pub transition_counter_raw: i32,
    pub cpu_rise_c: i32,
    pub cpu_fall_c: i32,
    pub gpu_rise_c: i32,
    pub gpu_fall_c: i32,
    pub cpu_target_rpm: i32,
    pub gpu_target_rpm: i32,
    pub filter_flag_raw: i32,
    pub raw_hex: String,
}

/// Complete decoded factory reference table for one mode/variant/layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactoryFanTable {
    pub mode_name: &'static str,
    pub wmi_mode: u8,
    pub variant_bit: i32,
    pub ec_mode_code: i32,
    pub ec_image_offset: usize,
    pub stages: Vec<FactoryFanStage>,
    pub layout: NativeFanTableLayout,
}

impl FactoryFanTable {
    pub fn editable_point_capacity(&self) -> usize {
        self.layout.editable_graph_boundaries()
    }

    pub fn max_cpu_rpm(&self) -> i32 {
        self.stages.last().map_or(0, |s| s.cpu_target_rpm)
    }

    pub fn max_gpu_rpm(&self) -> i32 {
        self.stages.last().map_or(0, |s| s.gpu_target_rpm)
    }

    pub fn max_rpm(&self, gpu: bool) -> i32 {
        if gpu {
            self.max_gpu_rpm()
        } else {
            self.max_cpu_rpm()
        }
    }

    pub fn factory_target_rpm(&self, stage: usize, gpu: bool) -> i32 {
        let s = &self.stages[stage];
        if gpu {
            s.gpu_target_rpm
        } else {
            s.cpu_target_rpm
        }
    }

    pub fn last_normal_stage_index(&self) -> usize {
        for (i, s) in self.stages.iter().enumerate() {
            if s.cpu_rise_c >= DISABLED_TRIP_CELSIUS && s.gpu_rise_c >= DISABLED_TRIP_CELSIUS {
                return i;
            }
        }
        self.stages.len().saturating_sub(1)
    }

    pub fn get_editable_control_temperatures(&self, gpu: bool) -> Vec<i32> {
        let limit = self.last_normal_stage_index();
        let mut temps = Vec::with_capacity(limit);
        for s in &self.stages[..limit] {
            let trip = if gpu { s.gpu_rise_c } else { s.cpu_rise_c };
            if trip >= DISABLED_TRIP_CELSIUS {
                continue;
            }
            let clamped = trip.clamp(1, DISABLED_TRIP_CELSIUS - 1);
            if temps.last().is_none_or(|&prev| clamped > prev) {
                temps.push(clamped);
            }
        }
        temps
    }

    pub fn find_rising_stage(&self, temperature_c: i32, gpu: bool) -> usize {
        let temp = temperature_c.clamp(0, 125);
        let last = self.last_normal_stage_index();
        let mut stage = 0;
        while stage < last {
            let s = &self.stages[stage];
            let trip = if gpu { s.gpu_rise_c } else { s.cpu_rise_c };
            if trip >= DISABLED_TRIP_CELSIUS || temp < trip {
                break;
            }
            stage += 1;
        }
        stage
    }

    pub fn get_selectable_rpm_range(&self, temperature_c: i32, gpu: bool) -> (i32, i32) {
        let stage = self.find_rising_stage(temperature_c, gpu);
        (self.factory_target_rpm(stage, gpu), self.max_rpm(gpu))
    }

    /// Exact EC boost target arithmetic (preserving ZGWB-E integer divide-before-multiply).
    pub fn estimate_custom_target_rpm(&self, stage: usize, percent: i32, gpu: bool) -> i32 {
        let pct = percent.clamp(0, 100);
        let baseline = self.factory_target_rpm(stage, gpu);
        let maximum = self.max_rpm(gpu);
        if self.layout.uses_factory_boost() {
            baseline + (maximum - baseline) / 100 * pct
        } else {
            baseline + round_away_from_zero((maximum - baseline) as f64 * pct as f64 / 100.0)
        }
    }

    pub fn estimate_boost_percent(&self, stage: usize, requested_rpm: i32, gpu: bool) -> i32 {
        let baseline = self.factory_target_rpm(stage, gpu);
        let maximum = self.max_rpm(gpu);
        let mut headroom = maximum - baseline;
        if self.layout.uses_factory_boost() {
            headroom = (headroom / 100) * 100;
        }
        if headroom <= 0 {
            return 0;
        }
        let clamped = requested_rpm.clamp(baseline, maximum);
        round_away_from_zero(100.0 * (clamped - baseline) as f64 / headroom as f64).clamp(0, 100)
    }

    pub fn estimate_absolute_target_rpm(&self, percent: i32, gpu: bool) -> i32 {
        let pct = percent.clamp(0, 100);
        round_away_from_zero(self.max_rpm(gpu) as f64 * pct as f64 / 100.0)
    }

    pub fn estimate_absolute_boost_percent(&self, requested_rpm: i32, gpu: bool) -> i32 {
        let max = self.max_rpm(gpu);
        if max <= 0 {
            return 0;
        }
        let clamped = requested_rpm.clamp(0, max);
        round_away_from_zero(100.0 * clamped as f64 / max as f64).clamp(0, 100)
    }
}

impl FanBoostReference for FactoryFanTable {
    fn estimate_target_rpm_at_temp(
        &self,
        temperature_c: i32,
        boost_percent: i32,
        gpu: bool,
    ) -> i32 {
        let stage = self.find_rising_stage(temperature_c, gpu);
        self.estimate_custom_target_rpm(stage, boost_percent, gpu)
    }

    fn estimate_boost_percent_at_temp(
        &self,
        temperature_c: i32,
        requested_rpm: i32,
        gpu: bool,
    ) -> i32 {
        let stage = self.find_rising_stage(temperature_c, gpu);
        self.estimate_boost_percent(stage, requested_rpm, gpu)
    }
}

/// Verified per-model fan capabilities matching `FanHardwareCapabilities.cs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanHardwareCapabilities {
    pub model: &'static str,
    pub ec_version: &'static str,
    pub max_cpu_rpm: i32,
    pub max_gpu_rpm: i32,
    pub factory_cpu_lead_in_zero: bool,
    pub factory_gpu_lead_in_zero: bool,
    pub below_factory_supported: bool,
    pub absolute_rpm_supported: bool,
    pub hybrid_absolute_software_supported: bool,
    pub native_table_software_supported: bool,
    pub firmware_table_supported: bool,
    pub direct_ec_boost_supported: bool,
    pub ec_gpu_temp_telemetry_qualified: bool,
}

impl FanHardwareCapabilities {
    pub const fn phn16s71_ec108() -> Self {
        Self {
            model: "Predator PHN16S-71",
            ec_version: "1.08",
            max_cpu_rpm: 6800,
            max_gpu_rpm: 6400,
            factory_cpu_lead_in_zero: true,
            factory_gpu_lead_in_zero: true,
            below_factory_supported: true,
            absolute_rpm_supported: true,
            hybrid_absolute_software_supported: true,
            native_table_software_supported: false,
            firmware_table_supported: true,
            direct_ec_boost_supported: true,
            ec_gpu_temp_telemetry_qualified: true,
        }
    }

    pub const fn phn1673_ec108() -> Self {
        Self {
            model: "Predator PHN16-73",
            ec_version: "1.08",
            max_cpu_rpm: 6400,
            max_gpu_rpm: 6150,
            factory_cpu_lead_in_zero: true,
            factory_gpu_lead_in_zero: true,
            below_factory_supported: true,
            absolute_rpm_supported: true,
            hybrid_absolute_software_supported: true,
            native_table_software_supported: false,
            firmware_table_supported: true,
            direct_ec_boost_supported: true,
            ec_gpu_temp_telemetry_qualified: false,
        }
    }

    pub const fn phn1671_ec105() -> Self {
        Self {
            model: "Predator PHN16-71",
            ec_version: "1.05",
            max_cpu_rpm: 6436,
            max_gpu_rpm: 6100,
            factory_cpu_lead_in_zero: true,
            factory_gpu_lead_in_zero: false,
            below_factory_supported: true,
            absolute_rpm_supported: true,
            hybrid_absolute_software_supported: false,
            native_table_software_supported: true,
            firmware_table_supported: true,
            direct_ec_boost_supported: false,
            ec_gpu_temp_telemetry_qualified: false,
        }
    }

    pub const fn ph1673_ec105() -> Self {
        Self {
            model: "Predator PH16-73",
            ec_version: "1.05",
            max_cpu_rpm: 6000,
            max_gpu_rpm: 6100,
            factory_cpu_lead_in_zero: true,
            factory_gpu_lead_in_zero: true,
            below_factory_supported: true,
            absolute_rpm_supported: true,
            hybrid_absolute_software_supported: false,
            native_table_software_supported: true,
            firmware_table_supported: true,
            direct_ec_boost_supported: true,
            ec_gpu_temp_telemetry_qualified: false,
        }
    }

    pub const fn ph1873_ec109() -> Self {
        Self {
            model: "Predator PH18-73",
            ec_version: "1.09",
            max_cpu_rpm: 5000,
            max_gpu_rpm: 5000,
            factory_cpu_lead_in_zero: true,
            factory_gpu_lead_in_zero: true,
            below_factory_supported: true,
            absolute_rpm_supported: true,
            hybrid_absolute_software_supported: false,
            native_table_software_supported: true,
            firmware_table_supported: true,
            direct_ec_boost_supported: true,
            ec_gpu_temp_telemetry_qualified: false,
        }
    }

    pub const fn discovery_ec106() -> Self {
        Self {
            model: "Predator PH16-71 / PH18-71",
            ec_version: "1.06",
            max_cpu_rpm: 5900,
            max_gpu_rpm: 6100,
            factory_cpu_lead_in_zero: true,
            factory_gpu_lead_in_zero: true,
            below_factory_supported: true,
            absolute_rpm_supported: true,
            hybrid_absolute_software_supported: false,
            native_table_software_supported: true,
            firmware_table_supported: true,
            direct_ec_boost_supported: false,
            ec_gpu_temp_telemetry_qualified: false,
        }
    }

    pub const fn etron_ec105() -> Self {
        Self {
            model: "Predator PH16-72",
            ec_version: "1.05",
            max_cpu_rpm: 0,
            max_gpu_rpm: 0,
            factory_cpu_lead_in_zero: true,
            factory_gpu_lead_in_zero: true,
            below_factory_supported: false,
            absolute_rpm_supported: false,
            hybrid_absolute_software_supported: false,
            native_table_software_supported: false,
            firmware_table_supported: false,
            direct_ec_boost_supported: true,
            ec_gpu_temp_telemetry_qualified: false,
        }
    }

    pub const fn has_complete_custom_control_authority(&self) -> bool {
        self.absolute_rpm_supported
            && (self.firmware_table_supported
                || self.hybrid_absolute_software_supported
                || self.native_table_software_supported)
    }

    /// Zero RPM is selectable on every fan (no artificial minimum RPM clamp).
    pub const fn selectable_native_min_rpm(&self, _gpu: bool) -> i32 {
        0
    }

    /// Zero RPM is selectable on every fan (no artificial minimum RPM clamp).
    pub const fn selectable_software_min_rpm(&self, _gpu: bool) -> i32 {
        0
    }

    pub const fn selectable_max_rpm(&self, gpu: bool) -> i32 {
        if gpu {
            self.max_gpu_rpm
        } else {
            self.max_cpu_rpm
        }
    }

    pub const fn is_native_target_rpm_qualified(&self, _stage: usize, rpm: i32, gpu: bool) -> bool {
        if rpm == 0 {
            self.absolute_rpm_supported
                && (self.firmware_table_supported
                    || self.hybrid_absolute_software_supported
                    || self.native_table_software_supported)
        } else {
            rpm > 0 && rpm <= self.selectable_max_rpm(gpu)
        }
    }

    pub fn for_factory_table(&self, table: &FactoryFanTable) -> Self {
        if !table.layout.has_terminal_custom_ceiling {
            return self.clone();
        }
        Self {
            max_cpu_rpm: table.max_cpu_rpm(),
            max_gpu_rpm: table.max_gpu_rpm(),
            ..self.clone()
        }
    }
}

/// Authoritative custom-fan capability contract matching `FanControlAuthority.cs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanControlAuthority {
    pub has_complete_control: bool,
    pub absolute_rpm_supported: bool,
    pub below_factory_supported: bool,
    pub firmware_table_supported: bool,
    pub hybrid_absolute_software_supported: bool,
    pub selectable_min_cpu_rpm: i32,
    pub selectable_max_cpu_rpm: i32,
    pub selectable_min_gpu_rpm: i32,
    pub selectable_max_gpu_rpm: i32,
    pub source: String,
}

impl FanControlAuthority {
    pub fn none() -> Self {
        Self {
            has_complete_control: false,
            absolute_rpm_supported: false,
            below_factory_supported: false,
            firmware_table_supported: false,
            hybrid_absolute_software_supported: false,
            selectable_min_cpu_rpm: 0,
            selectable_max_cpu_rpm: 0,
            selectable_min_gpu_rpm: 0,
            selectable_max_gpu_rpm: 0,
            source: "Unverified".into(),
        }
    }

    pub const fn restrict_to_factory_envelope(&self) -> bool {
        !self.has_complete_control
    }

    pub fn from_capabilities(caps: Option<&FanHardwareCapabilities>) -> Self {
        let Some(caps) = caps else {
            return Self::none();
        };
        Self {
            has_complete_control: caps.has_complete_custom_control_authority(),
            absolute_rpm_supported: caps.absolute_rpm_supported,
            below_factory_supported: caps.below_factory_supported,
            firmware_table_supported: caps.firmware_table_supported,
            hybrid_absolute_software_supported: caps.hybrid_absolute_software_supported,
            selectable_min_cpu_rpm: caps.selectable_software_min_rpm(false),
            selectable_max_cpu_rpm: caps.selectable_max_rpm(false),
            selectable_min_gpu_rpm: caps.selectable_software_min_rpm(true),
            selectable_max_gpu_rpm: caps.selectable_max_rpm(true),
            source: if caps.model.is_empty() {
                "Verified capabilities".into()
            } else {
                format!("{} EC {}", caps.model, caps.ec_version)
            },
        }
    }
}

#[inline]
pub(crate) fn round_away_from_zero(value: f64) -> i32 {
    if value >= 0.0 {
        (value + 0.5).floor() as i32
    } else {
        (value - 0.5).ceil() as i32
    }
}
