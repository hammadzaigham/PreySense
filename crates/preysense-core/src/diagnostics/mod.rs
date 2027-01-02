//! Hardware diagnostics data model, probe contract, all 8 capability
//! evaluators, 5 detailed sections, Macan read-only ACTP decoding, PII-redacted
//! text/JSON/Markdown exporters, ERAM/XRAM telemetry decoders, and bounded
//! Compass/ZPC fan validation state machines (zero live hardware access).

pub mod actp_profiles;
pub mod compass_validation;
pub mod ec_telemetry;
pub mod sanitizer;
pub mod zpc_validation;

pub use actp_profiles::{
    ACTP_OFFSET, ACTP_PHYSICAL_ADDRESS, AdapterPowerLimitProfile, AdapterPowerPreset,
    BarrelAdapterPresetApplicability, COMPAL_PROJECT_HOOK_PHYSICAL_ADDRESS, FACTORY_DEFAULT_WATTS,
    FanReferenceIdentity, FanVariantSource, MACAN_ACTP_PROFILE, PHN16S71_ERAM_BASE,
    PHN1671_ERAM_BASE, PRESET_135W_WATTS, PRESET_180W_WATTS, PRESET_330W_WATTS,
    QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS, ReadOnlyActpDiagnosticProfile, decode_macan_cooling_group,
    decode_macan_readonly_actp_watts, decode_phn16s71_actp_watts,
    evaluate_barrel_preset_applicability, has_verified_quanta_actp_decode,
    macan_matches_factory_records, matches_compass, matches_discovery, matches_macan,
    matches_phn16s71, matches_zpc, matches_zpd, read_macan_live_table, recognize_platform,
    resolve_ec_compatibility_profile, try_decode_code, try_encode_watts, try_get_profile,
    try_get_read_only_diagnostic_profile,
};
pub use compass_validation::{
    COMPASS_CHIP_ID, COMPASS_MAX_JOURNAL_BYTES, COMPASS_MAX_SAFE_TEMP_C, COMPASS_PERFORMANCE_MODE,
    COMPASS_PERFORMANCE_SLOT, COMPASS_RESPONSE_PROBE_ADDRESS, COMPASS_RESPONSE_PROBE_STAGE,
    COMPASS_RESPONSE_PROBE_TARGET_RPM, COMPASS_SNAPSHOT_SIZE_BYTES, CompassFanDiagnosticVerdict,
    CompassFanSamplingCompleteness, CompassFanStage, CompassFanStageConsistency,
    CompassProbeResult, CompassProbeSnapshot, CompassRecoveryJournal, CompassSample,
    CompassValidationOutcome, CompassValidationTransport, compass_check_sample_safety,
    compass_decode_table, compass_factory_slot_for_mode, compass_factory_table_bytes,
    compass_matches_factory_snapshot, compass_restore, compass_restore_response_probe,
    compass_run_probe, compass_run_response_probe, compass_select_temperature,
    compass_try_plan_performance_cpu_probe, compass_try_plan_response_probe,
    evaluate_compass_verdict, execute_compass_validation,
};
pub use ec_telemetry::{
    EcBacklightRegisters, EcDiagnosticsSnapshot, EcPowerInletTelemetry, EcThermalTelemetry,
    EcXramReader, EramPowerReadingStatus, FanRpmSelection, MAX_PLAUSIBLE_ERAM_POWER_WATTS,
    MIN_PLAUSIBLE_ERAM_POWER_WATTS, PhysicalMemoryByteAccess, PowerInletKind,
    ReadOnlyActpDiagnosticSnapshot, UsbCPdContractTelemetry, assemble_power_inlet_telemetry,
    build_usbc_pd_contract, cell_voltage_difference_mv, decode_active_usbc_port, decode_inlet,
    format_inlet_label, has_predator_erm4_signature, has_predator_signature_for_telemetry,
    is_port_attached, prefer_cpu_temperature, prefer_fan_rpms, prefer_gpu_temperature,
    read_actp_diagnostic, read_battery_details, read_ec_diagnostics_snapshot, read_eram_u16_be,
    read_eram_u16_le, to_ac_battery_kind, try_decode_eram_power_watts,
    try_read_backlight_registers, try_read_battery_temperature_c, try_read_fan_rpms_eram,
    try_read_macan_gpu_temperature, try_read_power_inlet_telemetry,
    try_read_thermal_telemetry_eram, try_read_zpc_actp_diagnostic,
    try_resolve_verified_predator_eram_base, try_select_qualified_ec_gpu_temperature,
};
pub use sanitizer::{REDACTED, sanitize_default, sanitize_diagnostic_text, sanitize_with_explicit};
pub use zpc_validation::{
    ActpWriteCommand, CONFIRM_EXPERIMENTAL_WRITE_FLAG, CONFIRM_MACAN_ADAPTER_FLAG,
    RECOVER_MACAN_ACTP_FLAG, VALIDATE_MACAN_ACTP_FLAG, ZPC_EXPECTED_CHIP_ID, ZPC_MAX_JOURNAL_BYTES,
    ZPC_MAX_SAFE_TEMP_C, ZPC_MIN_RESPONSE_DELTA_RPM, ZPC_PHASE1_NAME, ZPC_PHASE2_NAME,
    ZPC_PREFERRED_RESPONSE_DELTA_RPM, ZPC_PROBE_DELTA_RPM, ZPC_TURBO_FANM_SLOT, ZPC_TURBO_WMI_MODE,
    ZpcByteWriteStep, ZpcFanStage, ZpcFanTable, ZpcProbePlan, ZpcProbeResult, ZpcProbeSnapshot,
    ZpcRecoveryJournal, ZpcRpmResponseSummary, ZpcSample, ZpcTwoPhaseResult,
    ZpcValidationTransport, build_readonly_actp_diagnostic_report, execute_zpc_recovery,
    execute_zpc_validation, is_actp_write_command, macan_actp_descriptor, parse_actp_write_command,
    zpc_decode_table, zpc_encode_table, zpc_evaluate_rpm_response, zpc_get_factory_slot,
    zpc_get_factory_table, zpc_is_thermal_safe, zpc_match_plan_state_index, zpc_restore,
    zpc_run_planned, zpc_run_two_phase, zpc_try_get_verified_fanm_for_wmi_mode,
    zpc_try_plan_turbo_cpu_probe, zpc_try_plan_turbo_cpu_response_probe,
    zpc_try_validate_compiled_table,
};

use std::collections::HashSet;

use preysense_contracts::RuntimeCapabilityState;
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticCapabilityStatus {
    Supported,
    Unsupported,
    Unavailable,
    Unknown,
}

impl DiagnosticCapabilityStatus {
    pub const fn to_runtime_state(self) -> RuntimeCapabilityState {
        match self {
            Self::Supported => RuntimeCapabilityState::Available,
            Self::Unsupported => RuntimeCapabilityState::Unavailable,
            Self::Unavailable | Self::Unknown => RuntimeCapabilityState::TemporarilyInaccessible,
        }
    }
}

/// Static/discovery lighting capability support state matching C# `CapabilitySupportState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilitySupportState {
    Unknown,
    Detecting,
    Supported,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticCapabilityItem {
    pub key: String,
    pub status: DiagnosticCapabilityStatus,
    pub details: Option<String>,
}

/// Structured initialization or read-only probe failure observed during diagnostics collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticProbeFailure {
    pub subsystem: String,
    pub message: String,
    pub is_warning: bool,
}

impl DiagnosticProbeFailure {
    pub fn error(subsystem: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            subsystem: subsystem.into(),
            message: message.into(),
            is_warning: false,
        }
    }

    pub fn warning(subsystem: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            subsystem: subsystem.into(),
            message: message.into(),
            is_warning: true,
        }
    }

    pub fn format_sanitized(&self) -> String {
        let prefix = if self.is_warning { "[WRN] " } else { "" };
        sanitize_default(&format!("{prefix}{}: {}", self.subsystem, self.message))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DttApatDiagnostics {
    pub ipfsvc_running: bool,
    pub dptftcs_running: bool,
    pub ipfsvc_version: Option<String>,
    pub dptftcs_version: Option<String>,
    pub datavault_revision: Option<u64>,
    pub matched_prefix: Option<String>,
    pub file_bytes: Option<u64>,
    pub file_fingerprint: Option<String>,
    pub fallback_reason: String,
    pub matched_modes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactoryModePowerLimit {
    pub mode: String,
    pub pl1_watts: Option<i32>,
    pub pl2_watts: Option<i32>,
    pub gpu_watts: Option<i32>,
    pub tcc_offset_celsius: Option<i32>,
    pub prochot_celsius: Option<i32>,
    pub raw_pl1_watts: Option<i32>,
    pub raw_pl2_watts: Option<i32>,
    pub policy_source: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CpuPowerDiagnosticsSection {
    pub configured_pl1_watts: Option<i32>,
    pub configured_pl2_watts: Option<i32>,
    pub configured_tau_seconds: Option<i32>,
    pub ec_requested_pl1_watts: Option<f64>,
    pub ec_requested_pl2_watts: Option<f64>,
    pub msr_pl1_watts: Option<i32>,
    pub msr_pl2_watts: Option<i32>,
    pub msr_locked: Option<bool>,
    pub mmio_pl1_watts: Option<i32>,
    pub mmio_pl2_watts: Option<i32>,
    pub mmio_locked: Option<bool>,
    pub cpu_boost_policy: Option<String>,
    pub software_pl1_range: Option<String>,
    pub software_pl2_range: Option<String>,
    pub software_tau_range: Option<String>,
    pub factory_mode_limits: Vec<FactoryModePowerLimit>,
    pub available_interfaces: String,
    pub factory_mode_limit_source: Option<String>,
    pub dtt_apat_diagnostics: Option<DttApatDiagnostics>,
    pub msr_tau_seconds: Option<f64>,
    pub mmio_tau_seconds: Option<f64>,
    pub msr_pl1_enabled: Option<bool>,
    pub msr_pl2_enabled: Option<bool>,
    pub mmio_pl1_enabled: Option<bool>,
    pub mmio_pl2_enabled: Option<bool>,
    pub ec_requested_pl1_raw: Option<u16>,
    pub ec_requested_pl2_raw: Option<u16>,
    pub ec_requested_pl1_status: EramPowerReadingStatus,
    pub ec_requested_pl2_status: EramPowerReadingStatus,
    pub msr_status: Option<String>,
    pub mmio_status: Option<String>,
    pub prochot_tj_max_celsius: Option<i32>,
    pub prochot_effective_celsius: Option<i32>,
    pub prochot_factory_celsius: Option<i32>,
    pub prochot_tcc_offset_celsius: Option<i32>,
    pub prochot_locked: Option<bool>,
    pub prochot_writable: Option<bool>,
    pub cpu_p_core_base_mhz: Option<u32>,
    pub cpu_p_core_turbo_mhz: Option<u32>,
    pub cpu_e_core_base_mhz: Option<u32>,
    pub cpu_e_core_turbo_mhz: Option<u32>,
    pub intel_epo_config_valid: Option<bool>,
    pub intel_epo_status: Option<String>,
    pub factory_mode_tau_seconds: Vec<(String, Option<i32>)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GpuDisplayDiagnosticsSection {
    pub current_gpu_mode: Option<String>,
    pub available_modes: Option<String>,
    pub gpu_power_range: Option<String>,
    pub factory_gpu_power_limit_watts: Option<i32>,
    pub configured_gpu_power_limit_watts: Option<i32>,
    pub enforced_gpu_power_limit_watts: Option<i32>,
    pub vbios_version: Option<String>,
    pub dds_capability: String,
    pub bios_mux_capability: String,
    pub display_panel: Option<String>,
    pub current_refresh_rate: Option<String>,
    pub supported_refresh_rates: Option<String>,
    pub ec_vgaf_dgpu_active: Option<bool>,
    pub vbios_default_power_limit_watts: Option<i32>,
    pub gpu_power_range_status: Option<String>,
    pub dgpu_power_state: Option<String>,
    pub nvapi_hotspot_celsius: Option<i32>,
    pub nvapi_memory_celsius: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FansThermalDiagnosticsSection {
    pub fan_control_backend: Option<String>,
    pub factory_reference_source: Option<String>,
    pub cooling_variant: Option<String>,
    pub factory_max_cpu_rpm: Option<i32>,
    pub factory_max_gpu_rpm: Option<i32>,
    pub measured_max_cpu_rpm: Option<i32>,
    pub measured_max_gpu_rpm: Option<i32>,
    pub active_fan_stage: Option<i32>,
    pub current_cpu_rpm: Option<i32>,
    pub current_gpu_rpm: Option<i32>,
    pub supported_fan_modes: Option<String>,
    pub telemetry_backend: Option<String>,
    pub cooling_variant_raw_details: Option<String>,
    pub stage_target_cpu_rpm: Option<i32>,
    pub stage_target_gpu_rpm: Option<i32>,
    pub cool_boost_status: Option<String>,
    pub live_table_source_status: Option<String>,
    pub native_fan_control_status: Option<String>,
    pub verified_temperatures_summary: Option<String>,
    pub requested_cpu_rpm: Option<i32>,
    pub requested_gpu_rpm: Option<i32>,
    pub configured_fan_backend: Option<String>,
    pub cooling_variant_bit: Option<i32>,
    pub cooling_variant_source: FanVariantSource,
    pub macan_live_table: Option<String>,
    pub verified_cpu_temperature_c: Option<i32>,
    pub verified_gpu_temperature_c: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BatteryAcDiagnosticsSection {
    pub factory_adapter_watts: Option<i32>,
    pub configured_adapter_limit_watts: Option<i32>,
    pub raw_actp_code: Option<u8>,
    pub battery_charge_limit_percent: Option<i32>,
    pub design_capacity_mwh: Option<i32>,
    pub full_charge_capacity_mwh: Option<i32>,
    pub battery_health_percent: Option<f64>,
    pub battery_temperature_c: Option<f64>,
    pub battery_voltage_mv: Option<i32>,
    pub battery_current_ma: Option<i32>,
    pub cell_voltages_mv: Vec<i32>,
    pub cell_voltage_difference_mv: Option<i32>,
    pub cycle_count: Option<i32>,
    pub ec_actp_power_class_watts: Option<i32>,
    pub firmware_calculated_adapter_watts: Option<i32>,
    pub charger_input_current_register: Option<i32>,
    pub platform_peci_limit_08c2_raw: Option<i32>,
    pub platform_peci_limit_08c4_raw: Option<i32>,
    pub platform_peci_limit_08c6_raw: Option<i32>,
    pub hybrid_peci_limit_05a4_raw: Option<i32>,
    pub host_msr_65c_pl1_watts: Option<i32>,
    pub host_msr_65c_pl2_watts: Option<i32>,
    pub host_msr_65c_locked: Option<bool>,
    pub hybrid_power_throttled: Option<bool>,
    pub active_power_inlet: Option<String>,
    pub usb_c_contract_summary: Option<String>,
    pub barrel_adapter_preset_writable: Option<bool>,
    pub barrel_adapter_preset_status: Option<String>,
    pub ec_requested_pl1_watts: Option<f64>,
    pub ec_requested_pl2_watts: Option<f64>,
    pub ec_requested_pl1_raw: Option<u16>,
    pub ec_requested_pl2_raw: Option<u16>,
    pub ec_requested_pl1_status: EramPowerReadingStatus,
    pub ec_requested_pl2_status: EramPowerReadingStatus,
    pub battery_power_watts: Option<f64>,
    pub calibration_state: Option<String>,
    pub calibration_function_mask: Option<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LightingEcDiagnosticsSection {
    pub ec_chip_id: Option<String>,
    pub ec_firmware_version: Option<String>,
    pub ec_access_mechanism: Option<String>,
    pub lighting_devices: Vec<String>,
    pub supported_transports: Option<String>,
    pub ec_reported_brightness: Option<i32>,
    pub configured_rgb_brightness: Option<i32>,
    pub backlight_timeout_seconds: Option<i32>,
    pub ec_compatibility_profile: Option<String>,
    pub umas_flag: Option<bool>,
    pub brightness_source_label: Option<String>,
    pub brightness_sync_status: Option<String>,
    pub ec_brightness_step: Option<i32>,
    pub ec_pwm_brightness: Option<i32>,
    pub ec_backlight_enabled: Option<bool>,
    pub ec_backlight_active: Option<bool>,
    pub ec_timeout_seconds: Option<i32>,
    pub ec_remaining_countdown_seconds: Option<i32>,
    pub ec_wake_reload_flag: Option<bool>,
    pub backlight_timeout_owner: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HardwareDiagnosticsReport {
    pub manufacturer: String,
    pub model: String,
    pub bios_version: String,
    pub motherboard: String,
    pub ec_firmware_version: String,
    pub windows_version: String,
    pub preysense_version: String,
    pub cpu_model: String,
    pub gpu_models: Vec<String>,
    pub driver_status: String,
    pub active_performance_mode: String,
    pub power_source: String,
    pub capabilities: Vec<DiagnosticCapabilityItem>,
    pub runtime_warnings: Vec<String>,
    pub failures: Vec<String>,
    pub cpu_power: CpuPowerDiagnosticsSection,
    pub gpu_display: GpuDisplayDiagnosticsSection,
    pub fans_thermal: FansThermalDiagnosticsSection,
    pub battery_ac: BatteryAcDiagnosticsSection,
    pub lighting_ec: LightingEcDiagnosticsSection,
    pub commit_revision: String,
    pub supported_performance_modes: Vec<String>,
    pub generated_at_utc: String,
    pub telemetry_backend: Option<String>,
    pub ec_compatibility_profile: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DiagnosticHardwareContext {
    pub active_performance_mode: Option<String>,
    pub power_source: Option<String>,
    pub configured_pl1_watts: Option<i32>,
    pub configured_pl2_watts: Option<i32>,
    pub configured_tau_seconds: Option<i32>,
    pub is_dds_hardware_supported: Option<bool>,
    pub is_bios_mux_hardware_supported: Option<bool>,
    pub fan_control_backend: Option<String>,
    pub configured_rgb_brightness: Option<i32>,
    pub backlight_timeout_seconds: Option<i32>,
    pub is_mock_hardware: bool,
    pub is_hardware_tuning_enabled: Option<bool>,
    pub supported_pl1_range: Option<String>,
    pub supported_pl2_range: Option<String>,
    pub supported_tau_range: Option<String>,
    pub factory_mode_limits: Vec<FactoryModePowerLimit>,
    pub factory_mode_limit_source: Option<String>,
    pub dtt_apat_diagnostics: Option<DttApatDiagnostics>,
    pub is_adapter_power_limit_available: Option<bool>,
    pub configured_adapter_limit_watts: Option<i32>,
    pub is_mode_gpu_power_tuning_available: Option<bool>,
    pub gpu_power_cap_summary: Option<String>,
    pub gpu_power_cap_unavailable_reason: Option<String>,
    pub factory_gpu_power_limit_watts: Option<i32>,
    pub configured_gpu_power_limit_watts: Option<i32>,
    pub enforced_gpu_power_limit_watts: Option<i32>,
    pub is_bios_discrete_gpu_active: Option<bool>,
    pub active_gpu_mux_mode: Option<i32>,
    pub gpu_mux_mode_name: Option<String>,
    pub available_gpu_modes_summary: Option<String>,
    pub nvidia_display_disabled: Option<bool>,
    pub is_dds_available: Option<bool>,
    pub is_gpu_detection_pending: bool,
    pub gpu_diagnostics_summary: Option<String>,
    pub is_rgb_available: Option<bool>,
    pub keyboard_lighting_capability_state: Option<CapabilitySupportState>,
    pub lighting_device_summaries: Vec<String>,
    pub lighting_transports_summary: Option<String>,
    pub brightness_source_label: Option<String>,
    pub uses_ec_backlight_brightness: Option<bool>,
    pub backlight_timeout_owner: Option<String>,
    pub ec_compatibility_profile: Option<String>,
    pub fan_control_state_summary: Option<String>,
    pub fan_control_details_summary: Option<String>,
    pub configured_fan_backend: Option<String>,
    pub fan_factory_reference_source: Option<String>,
    pub fan_cooling_variant_bit: Option<i32>,
    pub fan_cooling_variant_source: FanVariantSource,
    pub fan_variant_detection_source: Option<String>,
    pub fan_factory_max_cpu_rpm: Option<i32>,
    pub fan_factory_max_gpu_rpm: Option<i32>,
    pub fan_measured_max_cpu_rpm: Option<i32>,
    pub fan_measured_max_gpu_rpm: Option<i32>,
    pub supported_fan_modes: Option<String>,
    pub cool_boost_supported: Option<bool>,
    pub cool_boost_enabled: Option<bool>,
    pub native_fan_table_active: bool,
    pub native_fan_table_supported: Option<bool>,
    pub stage_target_cpu_rpm: Option<i32>,
    pub stage_target_gpu_rpm: Option<i32>,
    pub requested_cpu_rpm: Option<i32>,
    pub requested_gpu_rpm: Option<i32>,
    pub live_table_available: bool,
    pub cpu_temperature_c: Option<i32>,
    pub gpu_temperature_c: Option<i32>,
    pub supported_performance_modes: Vec<String>,
    pub recent_diagnostic_message: Option<String>,
    pub probe_failures: Vec<DiagnosticProbeFailure>,
    pub prochot_tj_max_celsius: Option<i32>,
    pub prochot_effective_celsius: Option<i32>,
    pub prochot_factory_celsius: Option<i32>,
    pub prochot_tcc_offset_celsius: Option<i32>,
    pub prochot_locked: Option<bool>,
    pub prochot_writable: Option<bool>,
    pub cpu_p_core_base_mhz: Option<u32>,
    pub cpu_p_core_turbo_mhz: Option<u32>,
    pub cpu_e_core_base_mhz: Option<u32>,
    pub cpu_e_core_turbo_mhz: Option<u32>,
    pub intel_epo_config_valid: Option<bool>,
    pub intel_epo_status: Option<String>,
    pub factory_mode_tau_seconds: Vec<(String, Option<i32>)>,
    pub nvapi_hotspot_celsius: Option<i32>,
    pub nvapi_memory_celsius: Option<i32>,
    pub battery_power_watts: Option<f64>,
    pub battery_calibration_state: Option<String>,
    pub battery_calibration_function_mask: Option<u8>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PowerLimitDetails {
    pub pl1_watts: Option<i32>,
    pub pl2_watts: Option<i32>,
    pub tau_seconds: Option<f64>,
    pub pl1_enabled: Option<bool>,
    pub pl2_enabled: Option<bool>,
    pub locked: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GpuDisplayDetails {
    pub vbios_version: Option<String>,
    pub panel_name: Option<String>,
    pub current_refresh_rate: Option<String>,
    pub supported_rates: Vec<i32>,
    pub default_power_limit_watts: Option<i32>,
    pub enforced_power_limit_watts: Option<i32>,
    pub power_range: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EcHidBacklightStatus {
    pub brightness: i32,
    pub enabled: bool,
    pub timeout_seconds: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverInfo {
    pub is_initialized: bool,
    pub service_running: bool,
    pub status: String,
    pub error: Option<String>,
}

pub trait HardwareDiagnosticsProbe {
    fn manufacturer(&self) -> String;
    fn model(&self) -> String;
    fn bios_version(&self) -> String;
    fn motherboard(&self) -> String;
    fn ec_firmware_version(&self) -> String;
    fn windows_version(&self) -> String;
    fn app_version(&self) -> String;
    fn cpu_model(&self) -> String;
    fn gpu_models(&self) -> Vec<String>;
    fn driver_status(&self) -> (bool, String, Option<String>);
    fn has_gaming_wmi(&self) -> Option<bool>;
    fn has_battery_wmi(&self) -> Option<bool>;
    fn has_nvidia_adapter(&self) -> bool;
    /// Must use passive OS power state (e.g., `CM_POWER_DATA`), never wake dGPU.
    fn nvidia_d_state(&self) -> Option<u32>;
    fn configured_battery_limit_percent(&self) -> i32;
    fn battery_health_mwh(&self) -> (Option<i32>, Option<i32>, Option<i32>);
    fn recent_errors(&self) -> Vec<String>;

    // Defaulted parity hooks matching `IHardwareDiagnosticsProbe`.
    fn commit_revision(&self) -> String {
        "unknown".into()
    }
    fn driver_service_running(&self) -> bool {
        self.driver_status().0
    }
    fn cpu_boost_policy_available(&self) -> bool {
        false
    }
    fn cpu_boost_policy_name(&self) -> String {
        if self.cpu_boost_policy_available() {
            "Unknown".into()
        } else {
            "Unavailable".into()
        }
    }
    fn ec_diagnostics(&self, _model: &str) -> EcDiagnosticsSnapshot {
        EcDiagnosticsSnapshot::default()
    }
    fn msr_cpu_power_details(&self) -> PowerLimitDetails {
        PowerLimitDetails::default()
    }
    fn mmio_cpu_power_details(&self) -> PowerLimitDetails {
        PowerLimitDetails::default()
    }
    fn msr_platform_power_limits(&self) -> (Option<i32>, Option<i32>, Option<bool>) {
        (None, None, None)
    }
    fn gpu_display_details(&self, _dgpu_active: bool) -> GpuDisplayDetails {
        GpuDisplayDetails::default()
    }
    fn ec_hid_keyboard_backlight_status(&self) -> Option<EcHidBacklightStatus> {
        None
    }
    fn read_macan_fan_table(&self) -> Option<String> {
        None
    }
    fn generated_at_utc(&self) -> String {
        "1970-01-01 00:00:00 UTC".into()
    }
}

pub fn is_runtime_warning(message: &str) -> bool {
    preysense_defs::contains_ignore_ascii_case(message, "slow ec") || message.contains("[WRN]")
}

/// Summary of the trailing 5 steady-state tachometer samples matching `CompassFanRpmWindow.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RpmWindowSummary {
    pub sample_count: usize,
    pub median_rpm: i32,
    pub min_rpm: i32,
    pub max_rpm: i32,
}

impl RpmWindowSummary {
    pub const STEADY_SAMPLES: usize = 5;
    pub const MAX_SPREAD_RPM: i32 = 75;
    pub const MIN_RISE_RPM: i32 = 150;

    pub const fn is_stable(self) -> bool {
        self.max_rpm - self.min_rpm <= Self::MAX_SPREAD_RPM
    }

    pub fn summarize(samples: &[i32]) -> Option<Self> {
        if samples.len() < Self::STEADY_SAMPLES {
            return None;
        }
        let mut steady = [0i32; Self::STEADY_SAMPLES];
        steady.copy_from_slice(&samples[samples.len() - Self::STEADY_SAMPLES..]);
        steady.sort_unstable();
        Some(Self {
            sample_count: samples.len(),
            median_rpm: steady[Self::STEADY_SAMPLES / 2],
            min_rpm: steady[0],
            max_rpm: steady[Self::STEADY_SAMPLES - 1],
        })
    }

    pub fn has_repeatable_rise(
        baseline: Option<Self>,
        modified: Option<Self>,
        restored: Option<Self>,
    ) -> bool {
        let (Some(b), Some(m), Some(r)) = (baseline, modified, restored) else {
            return false;
        };
        b.is_stable()
            && m.is_stable()
            && r.is_stable()
            && (b.median_rpm - r.median_rpm).abs() <= Self::MAX_SPREAD_RPM
            && m.min_rpm - b.max_rpm.max(r.max_rpm) >= Self::MIN_RISE_RPM
    }
}

// --- All 8 capability evaluators (`HardwareDiagnosticsService.cs`) ---

pub fn evaluate_embedded_controller(
    has_gaming_wmi: Option<bool>,
    ctx: &DiagnosticHardwareContext,
) -> DiagnosticCapabilityItem {
    if ctx.is_mock_hardware {
        return DiagnosticCapabilityItem {
            key: "embedded_controller".into(),
            status: DiagnosticCapabilityStatus::Unknown,
            details: Some("Simulated hardware".into()),
        };
    }
    let (status, detail) = match has_gaming_wmi {
        Some(true) => (
            DiagnosticCapabilityStatus::Supported,
            "AcerGamingFunction WMI",
        ),
        Some(false) => (
            DiagnosticCapabilityStatus::Unsupported,
            "AcerGamingFunction WMI not present",
        ),
        None => (DiagnosticCapabilityStatus::Unknown, "WMI query unavailable"),
    };
    DiagnosticCapabilityItem {
        key: "embedded_controller".into(),
        status,
        details: Some(detail.into()),
    }
}

pub fn evaluate_cpu_boost_and_power_limits(
    driver: &DriverInfo,
    cpu_boost_available: bool,
    ctx: &DiagnosticHardwareContext,
) -> DiagnosticCapabilityItem {
    let tuning_enabled = ctx
        .is_hardware_tuning_enabled
        .unwrap_or(driver.is_initialized);
    if tuning_enabled && driver.is_initialized {
        let detail = if cpu_boost_available {
            "Driver + Windows Boost Policy"
        } else {
            "Driver PL1/PL2"
        };
        return DiagnosticCapabilityItem {
            key: "cpu_boost_and_power_limits".into(),
            status: DiagnosticCapabilityStatus::Supported,
            details: Some(detail.into()),
        };
    }
    if driver.is_initialized {
        let detail = if cpu_boost_available {
            "Driver ready; factory defaults uncaptured"
        } else {
            "Driver ready"
        };
        return DiagnosticCapabilityItem {
            key: "cpu_boost_and_power_limits".into(),
            status: DiagnosticCapabilityStatus::Unavailable,
            details: Some(detail.into()),
        };
    }
    if let Some(err) = driver.error.as_deref().filter(|s| !s.trim().is_empty()) {
        let clean = sanitize_default(err);
        let detail = if cpu_boost_available {
            format!("Boost policy available; driver unavailable ({clean})")
        } else {
            clean
        };
        return DiagnosticCapabilityItem {
            key: "cpu_boost_and_power_limits".into(),
            status: DiagnosticCapabilityStatus::Unavailable,
            details: Some(detail),
        };
    }
    if cpu_boost_available {
        DiagnosticCapabilityItem {
            key: "cpu_boost_and_power_limits".into(),
            status: DiagnosticCapabilityStatus::Unavailable,
            details: Some("Boost policy available; driver not initialized".into()),
        }
    } else {
        DiagnosticCapabilityItem {
            key: "cpu_boost_and_power_limits".into(),
            status: DiagnosticCapabilityStatus::Unknown,
            details: Some("Driver not initialized".into()),
        }
    }
}

pub fn evaluate_gpu_power_limit(
    has_nvidia: bool,
    nvidia_power_state: Option<u32>,
    ctx: &DiagnosticHardwareContext,
) -> DiagnosticCapabilityItem {
    if has_nvidia
        && let Some(reason) = ctx
            .gpu_power_cap_unavailable_reason
            .as_deref()
            .filter(|s| !s.is_empty())
        && matches!(nvidia_power_state, None | Some(1))
    {
        return DiagnosticCapabilityItem {
            key: "gpu_power_limit".into(),
            status: DiagnosticCapabilityStatus::Unavailable,
            details: Some(sanitize_default(reason)),
        };
    }
    if ctx.is_mode_gpu_power_tuning_available == Some(true) {
        let detail = ctx
            .gpu_power_cap_summary
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(sanitize_default)
            .unwrap_or_else(|| "NVPCF / runtime cap".into());
        return DiagnosticCapabilityItem {
            key: "gpu_power_limit".into(),
            status: DiagnosticCapabilityStatus::Supported,
            details: Some(detail),
        };
    }
    if !has_nvidia {
        return DiagnosticCapabilityItem {
            key: "gpu_power_limit".into(),
            status: DiagnosticCapabilityStatus::Unsupported,
            details: Some("No NVIDIA GPU detected".into()),
        };
    }
    if let Some(state) = nvidia_power_state
        && state != 1
    {
        return DiagnosticCapabilityItem {
            key: "gpu_power_limit".into(),
            status: DiagnosticCapabilityStatus::Unavailable,
            details: Some(format!("dGPU asleep (D{state}; not woken)")),
        };
    }
    if ctx.is_mode_gpu_power_tuning_available == Some(false) {
        return DiagnosticCapabilityItem {
            key: "gpu_power_limit".into(),
            status: DiagnosticCapabilityStatus::Unavailable,
            details: Some("NVPCF / profile baseline unavailable".into()),
        };
    }
    DiagnosticCapabilityItem {
        key: "gpu_power_limit".into(),
        status: DiagnosticCapabilityStatus::Unknown,
        details: Some("Not queried".into()),
    }
}

pub fn evaluate_ac_adapter_power_limit(
    model: &str,
    profile: Option<&AdapterPowerLimitProfile>,
    driver: &DriverInfo,
    ctx: Option<&DiagnosticHardwareContext>,
) -> DiagnosticCapabilityItem {
    let Some(profile) = profile else {
        if let Some(ro) = try_get_read_only_diagnostic_profile(model) {
            return DiagnosticCapabilityItem {
                key: "ac_adapter_power_limit".into(),
                status: DiagnosticCapabilityStatus::Unsupported,
                details: Some(format!(
                    "Read-only diagnostics only ({}, {} @ 0x{:08X}, boot policy 0x{:04X}, charger 0x{:04X}); live ACTP apply and restoration remain unverified",
                    ro.platform_name,
                    ro.register_name,
                    ro.actp_physical_address,
                    ro.boot_policy_wattage_xram_address,
                    ro.charger_input_current_xram_address
                )),
            };
        }
        if preysense_defs::contains_ignore_ascii_case(model, "PHN16-73") {
            return DiagnosticCapabilityItem {
                key: "ac_adapter_power_limit".into(),
                status: DiagnosticCapabilityStatus::Unsupported,
                details: Some("Macan ACTP at XRAM 0x056D (read-only diagnostics only)".into()),
            };
        }
        return DiagnosticCapabilityItem {
            key: "ac_adapter_power_limit".into(),
            status: DiagnosticCapabilityStatus::Unsupported,
            details: Some(
                "No verified Quanta ACTP / Compal ProjectHook firmware profile (model is a hint; family expansion needs community probe evidence)".into(),
            ),
        };
    };

    let profile_detail = format!(
        "{} ({} @ 0x{:08X}); EC preset register only — electrical draw / PSYS not verified",
        profile.platform_name, profile.register_name, profile.physical_address
    );
    match ctx.and_then(|c| c.is_adapter_power_limit_available) {
        Some(true) => DiagnosticCapabilityItem {
            key: "ac_adapter_power_limit".into(),
            status: DiagnosticCapabilityStatus::Supported,
            details: Some(profile_detail),
        },
        Some(false) => {
            let reason = if driver.is_initialized {
                "ACTP register access is unavailable to the runtime"
            } else {
                "driver unavailable"
            };
            DiagnosticCapabilityItem {
                key: "ac_adapter_power_limit".into(),
                status: DiagnosticCapabilityStatus::Unavailable,
                details: Some(format!("{profile_detail}; {reason}")),
            }
        }
        None if ctx.is_some() => DiagnosticCapabilityItem {
            key: "ac_adapter_power_limit".into(),
            status: DiagnosticCapabilityStatus::Unknown,
            details: Some(format!(
                "{profile_detail}; ACTP capability has not been probed"
            )),
        },
        None => DiagnosticCapabilityItem {
            key: "ac_adapter_power_limit".into(),
            status: DiagnosticCapabilityStatus::Unknown,
            details: Some(format!(
                "{profile_detail}; ACTP runtime capability not supplied"
            )),
        },
    }
}

pub fn evaluate_fan_control(
    has_gaming_wmi: Option<bool>,
    ctx: &DiagnosticHardwareContext,
) -> DiagnosticCapabilityItem {
    match has_gaming_wmi {
        Some(false) => DiagnosticCapabilityItem {
            key: "fan_control".into(),
            status: DiagnosticCapabilityStatus::Unsupported,
            details: Some("AcerGamingFunction WMI not present".into()),
        },
        Some(true) => {
            let raw = ctx
                .fan_control_details_summary
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    ctx.fan_control_state_summary
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                });
            let detail = raw
                .map(sanitize_default)
                .unwrap_or_else(|| "WMI fan control".into());
            DiagnosticCapabilityItem {
                key: "fan_control".into(),
                status: DiagnosticCapabilityStatus::Supported,
                details: Some(detail),
            }
        }
        None => DiagnosticCapabilityItem {
            key: "fan_control".into(),
            status: DiagnosticCapabilityStatus::Unknown,
            details: Some("WMI status unknown".into()),
        },
    }
}

pub fn evaluate_keyboard_lighting(ctx: &DiagnosticHardwareContext) -> DiagnosticCapabilityItem {
    if let Some(state) = ctx.keyboard_lighting_capability_state {
        return match state {
            CapabilitySupportState::Supported => {
                let detail = if !ctx.lighting_device_summaries.is_empty() {
                    sanitize_default(&ctx.lighting_device_summaries.join(", "))
                } else {
                    "OEM RGB available".into()
                };
                DiagnosticCapabilityItem {
                    key: "keyboard_lighting".into(),
                    status: DiagnosticCapabilityStatus::Supported,
                    details: Some(detail),
                }
            }
            CapabilitySupportState::Unsupported => DiagnosticCapabilityItem {
                key: "keyboard_lighting".into(),
                status: DiagnosticCapabilityStatus::Unsupported,
                details: Some("No OEM keyboard lighting detected".into()),
            },
            CapabilitySupportState::Detecting => DiagnosticCapabilityItem {
                key: "keyboard_lighting".into(),
                status: DiagnosticCapabilityStatus::Unknown,
                details: Some("Detecting keyboard lighting...".into()),
            },
            CapabilitySupportState::Unknown => DiagnosticCapabilityItem {
                key: "keyboard_lighting".into(),
                status: DiagnosticCapabilityStatus::Unknown,
                details: Some("Lighting discovery pending".into()),
            },
        };
    }
    match ctx.is_rgb_available {
        Some(true) => {
            let detail = if !ctx.lighting_device_summaries.is_empty() {
                sanitize_default(&ctx.lighting_device_summaries.join(", "))
            } else {
                "OEM RGB available".into()
            };
            DiagnosticCapabilityItem {
                key: "keyboard_lighting".into(),
                status: DiagnosticCapabilityStatus::Supported,
                details: Some(detail),
            }
        }
        Some(false) => DiagnosticCapabilityItem {
            key: "keyboard_lighting".into(),
            status: DiagnosticCapabilityStatus::Unsupported,
            details: Some("No OEM keyboard lighting detected".into()),
        },
        None => DiagnosticCapabilityItem {
            key: "keyboard_lighting".into(),
            status: DiagnosticCapabilityStatus::Unknown,
            details: Some("Lighting discovery not provided".into()),
        },
    }
}

pub fn evaluate_battery_charge_limit(
    has_battery_wmi: Option<bool>,
    limit_percent: i32,
    ctx: &DiagnosticHardwareContext,
) -> DiagnosticCapabilityItem {
    if ctx.is_mock_hardware {
        return DiagnosticCapabilityItem {
            key: "battery_charge_limit".into(),
            status: DiagnosticCapabilityStatus::Unknown,
            details: Some("Simulated hardware".into()),
        };
    }
    let (status, detail) = match has_battery_wmi {
        Some(true) => (
            DiagnosticCapabilityStatus::Supported,
            format!("Configured: {limit_percent}%"),
        ),
        Some(false) => (
            DiagnosticCapabilityStatus::Unsupported,
            "BatteryControl WMI not present".into(),
        ),
        None => (
            DiagnosticCapabilityStatus::Unknown,
            "WMI query unavailable".into(),
        ),
    };
    DiagnosticCapabilityItem {
        key: "battery_charge_limit".into(),
        status,
        details: Some(detail),
    }
}

pub fn evaluate_mux_dds(
    has_nvidia: bool,
    nvidia_power_state: Option<u32>,
    ctx: &DiagnosticHardwareContext,
) -> DiagnosticCapabilityItem {
    if ctx.is_gpu_detection_pending {
        let detail = ctx
            .gpu_diagnostics_summary
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(sanitize_default)
            .unwrap_or_else(|| "Detecting GPU capabilities".into());
        return DiagnosticCapabilityItem {
            key: "mux_dds".into(),
            status: DiagnosticCapabilityStatus::Unknown,
            details: Some(detail),
        };
    }
    if ctx.is_bios_discrete_gpu_active == Some(true) {
        let detail = ctx
            .gpu_diagnostics_summary
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(sanitize_default)
            .unwrap_or_else(|| "BIOS dGPU Only".into());
        return DiagnosticCapabilityItem {
            key: "mux_dds".into(),
            status: DiagnosticCapabilityStatus::Supported,
            details: Some(detail),
        };
    }
    if ctx.nvidia_display_disabled == Some(true) {
        let detail = ctx
            .gpu_diagnostics_summary
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(sanitize_default)
            .unwrap_or_else(|| "NVIDIA display adapter disabled (iGPU only)".into());
        return DiagnosticCapabilityItem {
            key: "mux_dds".into(),
            status: DiagnosticCapabilityStatus::Unavailable,
            details: Some(detail),
        };
    }
    if ctx.is_dds_hardware_supported == Some(true)
        || ctx.is_bios_mux_hardware_supported == Some(true)
    {
        if ctx.is_dds_hardware_supported == Some(true)
            && ctx.is_bios_mux_hardware_supported != Some(true)
            && let Some(state) = nvidia_power_state
            && state != 1
        {
            return DiagnosticCapabilityItem {
                key: "mux_dds".into(),
                status: DiagnosticCapabilityStatus::Unavailable,
                details: Some(format!("DDS available; dGPU asleep (D{state})")),
            };
        }
        let detail = ctx
            .gpu_diagnostics_summary
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(sanitize_default)
            .unwrap_or_else(|| "Switchable GPU MUX supported".into());
        return DiagnosticCapabilityItem {
            key: "mux_dds".into(),
            status: DiagnosticCapabilityStatus::Supported,
            details: Some(detail),
        };
    }
    if ctx.is_dds_hardware_supported == Some(false)
        && ctx.is_bios_mux_hardware_supported == Some(false)
    {
        let detail = ctx
            .gpu_diagnostics_summary
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(sanitize_default)
            .unwrap_or_else(|| "No switchable display MUX".into());
        return DiagnosticCapabilityItem {
            key: "mux_dds".into(),
            status: DiagnosticCapabilityStatus::Unsupported,
            details: Some(detail),
        };
    }
    if let Some(mode) = ctx.active_gpu_mux_mode
        && (0..=2).contains(&mode)
    {
        let detail = ctx
            .gpu_mux_mode_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(sanitize_default)
            .unwrap_or_else(|| format!("Mode {mode}"));
        return DiagnosticCapabilityItem {
            key: "mux_dds".into(),
            status: DiagnosticCapabilityStatus::Supported,
            details: Some(detail),
        };
    }
    if !has_nvidia {
        return DiagnosticCapabilityItem {
            key: "mux_dds".into(),
            status: DiagnosticCapabilityStatus::Unsupported,
            details: Some("No NVIDIA GPU detected".into()),
        };
    }
    if ctx.is_dds_available == Some(true) {
        if let Some(state) = nvidia_power_state
            && state != 1
        {
            return DiagnosticCapabilityItem {
                key: "mux_dds".into(),
                status: DiagnosticCapabilityStatus::Unavailable,
                details: Some(format!("DDS available; dGPU asleep (D{state})")),
            };
        }
        return DiagnosticCapabilityItem {
            key: "mux_dds".into(),
            status: DiagnosticCapabilityStatus::Supported,
            details: Some("NVIDIA DDS available".into()),
        };
    }
    if ctx.is_dds_available == Some(false) {
        return DiagnosticCapabilityItem {
            key: "mux_dds".into(),
            status: DiagnosticCapabilityStatus::Unsupported,
            details: Some("DDS unavailable".into()),
        };
    }
    DiagnosticCapabilityItem {
        key: "mux_dds".into(),
        status: DiagnosticCapabilityStatus::Unknown,
        details: Some("Not queried".into()),
    }
}

pub fn collect_diagnostics<P: HardwareDiagnosticsProbe>(
    probe: &P,
    ctx: &DiagnosticHardwareContext,
) -> HardwareDiagnosticsReport {
    let manufacturer = sanitize_or_fallback(probe.manufacturer(), "Unknown");
    let raw_model_owned = probe.model();
    let raw_model = {
        let trimmed = raw_model_owned.trim();
        if trimmed.is_empty() {
            "Unknown"
        } else {
            trimmed
        }
    };
    let model = sanitize_or_fallback(raw_model.to_string(), "Unknown");
    let raw_bios_owned = probe.bios_version();
    let raw_bios_version = {
        let trimmed = raw_bios_owned.trim();
        if trimmed.is_empty() {
            "Unknown"
        } else {
            trimmed
        }
    };
    let bios_version = sanitize_or_fallback(raw_bios_version.to_string(), "Unknown");
    let raw_board_owned = probe.motherboard();
    let raw_motherboard = {
        let trimmed = raw_board_owned.trim();
        if trimmed.is_empty() {
            "Unknown"
        } else {
            trimmed
        }
    };
    let motherboard = sanitize_or_fallback(raw_motherboard.to_string(), "Unknown");
    let raw_ec_owned = probe.ec_firmware_version();
    let raw_ec_firmware_version = {
        let trimmed = raw_ec_owned.trim();
        if trimmed.is_empty() {
            "Unknown"
        } else {
            trimmed
        }
    };
    let ec_firmware_version = sanitize_or_fallback(raw_ec_firmware_version.to_string(), "Unknown");
    let windows_version = sanitize_or_fallback(probe.windows_version(), "Unknown");
    let preysense_version = sanitize_or_fallback(probe.app_version(), "Unknown");
    let commit_revision = sanitize_or_fallback(probe.commit_revision(), "unknown");
    let cpu_model = sanitize_or_fallback(probe.cpu_model(), "Unknown");

    let mut seen_gpus = HashSet::new();
    let gpu_models: Vec<String> = probe
        .gpu_models()
        .into_iter()
        .map(|g| sanitize_default(&g).trim().to_string())
        .filter(|g| !g.is_empty() && seen_gpus.insert(g.to_ascii_lowercase()))
        .collect();

    let (driver_ok, driver_msg, driver_err) = probe.driver_status();
    let driver = DriverInfo {
        is_initialized: driver_ok,
        service_running: probe.driver_service_running(),
        status: driver_msg.clone(),
        error: driver_err.clone(),
    };
    let driver_status = build_driver_status_string(&driver);

    let has_gaming = probe.has_gaming_wmi();
    let has_battery = probe.has_battery_wmi();
    let cpu_boost_policy = probe.cpu_boost_policy_name();
    let cpu_boost_available = cpu_boost_policy != "Unavailable";
    let adapter_profile = try_get_profile(raw_model);
    let has_nv = probe.has_nvidia_adapter();
    let nv_d = if has_nv { probe.nvidia_d_state() } else { None };
    let battery_limit_percent = probe.configured_battery_limit_percent();
    let (design_mwh, full_mwh, cycles) = probe.battery_health_mwh();
    let health_pct = match (design_mwh, full_mwh) {
        (Some(d), Some(f)) if d > 0 && f > 0 => {
            Some((((f as f64) * 100.0 / (d as f64)) * 10.0).round_ties_even() / 10.0)
        }
        _ => None,
    };

    let identity = FanReferenceIdentity::new(raw_model, raw_bios_version, raw_ec_firmware_version)
        .with_board(raw_motherboard);
    let is_macan = !ctx.is_mock_hardware && matches_macan(&identity);
    let ec_snap = if ctx.is_mock_hardware {
        EcDiagnosticsSnapshot::default()
    } else {
        probe.ec_diagnostics(raw_model)
    };
    let msr_limits = if driver.is_initialized {
        probe.msr_cpu_power_details()
    } else {
        PowerLimitDetails::default()
    };
    let mmio_limits = if driver.is_initialized {
        probe.mmio_cpu_power_details()
    } else {
        PowerLimitDetails::default()
    };
    let platform_msr = if driver.is_initialized {
        probe.msr_platform_power_limits()
    } else {
        (None, None, None)
    };
    let dgpu_active = has_nv && nv_d == Some(1);
    let gpu_details = probe.gpu_display_details(dgpu_active);
    let ec_hid_kbd = if ctx.is_mock_hardware {
        None
    } else {
        probe.ec_hid_keyboard_backlight_status()
    };
    let telemetry_backend =
        build_telemetry_backend_summary(&ec_snap, has_gaming, has_nv, driver.is_initialized);
    let ec_profile =
        resolve_ec_compatibility_profile(&identity, ctx.ec_compatibility_profile.as_deref());

    let capabilities = vec![
        evaluate_embedded_controller(has_gaming, ctx),
        evaluate_cpu_boost_and_power_limits(&driver, cpu_boost_available, ctx),
        evaluate_gpu_power_limit(has_nv, nv_d, ctx),
        evaluate_ac_adapter_power_limit(raw_model, adapter_profile, &driver, Some(ctx)),
        evaluate_fan_control(has_gaming, ctx),
        evaluate_keyboard_lighting(ctx),
        evaluate_battery_charge_limit(has_battery, battery_limit_percent, ctx),
        evaluate_mux_dds(has_nv, nv_d, ctx),
    ];

    let all_issues = collect_issues(probe, &driver, has_gaming, ctx);
    let mut runtime_warnings = Vec::new();
    let mut failures = Vec::new();
    for msg in all_issues {
        if is_runtime_warning(&msg) {
            runtime_warnings.push(msg);
        } else {
            failures.push(msg);
        }
    }

    let cpu_power = build_cpu_power_section(
        &driver,
        cpu_boost_available,
        cpu_boost_policy,
        &msr_limits,
        &mmio_limits,
        &ec_snap,
        ctx,
    );
    let gpu_display = build_gpu_display_section(has_nv, nv_d, &ec_snap, &gpu_details, ctx);
    let mut fans_thermal = build_fans_thermal_section(&ec_snap, &telemetry_backend, ctx);
    if is_macan {
        fans_thermal.macan_live_table = probe.read_macan_fan_table().map(|s| sanitize_default(&s));
    }
    let mut battery_ac = build_battery_ac_section(
        raw_model,
        adapter_profile,
        battery_limit_percent,
        (design_mwh, full_mwh, cycles, health_pct),
        &ec_snap,
        platform_msr,
        ctx,
    );
    if is_macan && adapter_profile.is_none() {
        battery_ac.barrel_adapter_preset_status =
            Some("Macan ACTP at XRAM 0x056D (read-only)".into());
        battery_ac.ec_actp_power_class_watts = ec_snap
            .raw_actp_code
            .and_then(decode_macan_readonly_actp_watts);
    }
    let lighting_ec =
        build_lighting_ec_section(raw_ec_firmware_version, &ec_profile, &ec_snap, ec_hid_kbd, ctx);

    let supported_modes = if !ctx.supported_performance_modes.is_empty() {
        ctx.supported_performance_modes.clone()
    } else {
        vec![
            "Eco".into(),
            "Quiet".into(),
            "Balanced".into(),
            "Performance".into(),
            "Turbo".into(),
        ]
    };

    HardwareDiagnosticsReport {
        manufacturer,
        model,
        bios_version,
        motherboard,
        ec_firmware_version,
        windows_version,
        preysense_version,
        cpu_model,
        gpu_models: if gpu_models.is_empty() {
            vec!["Unknown".into()]
        } else {
            gpu_models
        },
        driver_status: sanitize_default(&driver_status),
        active_performance_mode: ctx
            .active_performance_mode
            .clone()
            .unwrap_or_else(|| "Unknown".into()),
        power_source: ctx.power_source.clone().unwrap_or_else(|| "Unknown".into()),
        capabilities,
        runtime_warnings,
        failures,
        cpu_power,
        gpu_display,
        fans_thermal,
        battery_ac,
        lighting_ec,
        commit_revision,
        supported_performance_modes: supported_modes,
        generated_at_utc: probe.generated_at_utc(),
        telemetry_backend: Some(telemetry_backend),
        ec_compatibility_profile: Some(ec_profile),
    }
}

fn collect_issues<P: HardwareDiagnosticsProbe>(
    probe: &P,
    driver: &DriverInfo,
    has_gaming: Option<bool>,
    ctx: &DiagnosticHardwareContext,
) -> Vec<String> {
    let mut raw = Vec::new();
    if !driver.is_initialized
        && let Some(err) = driver.error.as_deref().filter(|s| !s.trim().is_empty())
    {
        raw.push(format!("Driver: {err}"));
    }
    if has_gaming == Some(false) {
        raw.push("WMI: AcerGamingFunction class not found in root\\WMI.".into());
    }
    if let Some(msg) = ctx
        .recent_diagnostic_message
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let lower = msg.to_ascii_lowercase();
        if lower.contains("fail") || lower.contains("error") {
            raw.push(msg.to_string());
        }
    }
    for f in &ctx.probe_failures {
        if !f.message.trim().is_empty() {
            raw.push(f.format_sanitized());
        }
    }
    for line in probe.recent_errors() {
        if !line.trim().is_empty() {
            raw.push(line);
        }
    }
    let mut seen = HashSet::new();
    raw.into_iter()
        .map(|f| sanitize_default(&f))
        .filter(|f| !f.trim().is_empty() && seen.insert(f.to_ascii_lowercase()))
        .take(10)
        .collect()
}

fn build_driver_status_string(info: &DriverInfo) -> String {
    if info.is_initialized {
        if info.service_running {
            "Initialized (service running)".into()
        } else {
            info.status.clone()
        }
    } else if info.service_running {
        format!("Service running ({})", info.status)
    } else if info.status.trim().is_empty() {
        "Not initialized".into()
    } else {
        info.status.clone()
    }
}

fn build_cpu_power_section(
    driver: &DriverInfo,
    cpu_boost_available: bool,
    cpu_boost_policy: String,
    msr: &PowerLimitDetails,
    mmio: &PowerLimitDetails,
    ec: &EcDiagnosticsSnapshot,
    ctx: &DiagnosticHardwareContext,
) -> CpuPowerDiagnosticsSection {
    let mut interfaces = Vec::with_capacity(2);
    if driver.is_initialized {
        interfaces.push("MSR / MMIO (PreySenseDriver)");
    }
    if cpu_boost_available {
        interfaces.push("Windows Power Plan (Boost Policy)");
    }
    let msr_status = if msr.pl1_watts.is_some() || msr.pl2_watts.is_some() {
        "Available"
    } else if !driver.is_initialized {
        "Driver unavailable"
    } else {
        "Unavailable"
    };
    let mmio_status = if mmio.pl1_watts.is_some() || mmio.pl2_watts.is_some() {
        "Available"
    } else if !driver.is_initialized {
        "Driver unavailable"
    } else {
        "Unavailable"
    };
    CpuPowerDiagnosticsSection {
        configured_pl1_watts: ctx.configured_pl1_watts,
        configured_pl2_watts: ctx.configured_pl2_watts,
        configured_tau_seconds: ctx.configured_tau_seconds,
        ec_requested_pl1_watts: ec.ec_requested_pl1_watts,
        ec_requested_pl2_watts: ec.ec_requested_pl2_watts,
        msr_pl1_watts: msr.pl1_watts,
        msr_pl2_watts: msr.pl2_watts,
        msr_locked: msr.locked,
        mmio_pl1_watts: mmio.pl1_watts,
        mmio_pl2_watts: mmio.pl2_watts,
        mmio_locked: mmio.locked,
        cpu_boost_policy: Some(cpu_boost_policy),
        software_pl1_range: ctx.supported_pl1_range.clone(),
        software_pl2_range: ctx.supported_pl2_range.clone(),
        software_tau_range: ctx.supported_tau_range.clone(),
        factory_mode_limits: ctx.factory_mode_limits.clone(),
        available_interfaces: if interfaces.is_empty() {
            "Unavailable".into()
        } else {
            interfaces.join(", ")
        },
        factory_mode_limit_source: ctx.factory_mode_limit_source.clone(),
        dtt_apat_diagnostics: ctx.dtt_apat_diagnostics.clone(),
        msr_tau_seconds: msr.tau_seconds,
        mmio_tau_seconds: mmio.tau_seconds,
        msr_pl1_enabled: msr.pl1_enabled,
        msr_pl2_enabled: msr.pl2_enabled,
        mmio_pl1_enabled: mmio.pl1_enabled,
        mmio_pl2_enabled: mmio.pl2_enabled,
        ec_requested_pl1_raw: ec.ec_requested_pl1_raw,
        ec_requested_pl2_raw: ec.ec_requested_pl2_raw,
        ec_requested_pl1_status: ec.ec_requested_pl1_status,
        ec_requested_pl2_status: ec.ec_requested_pl2_status,
        msr_status: Some(msr_status.into()),
        mmio_status: Some(mmio_status.into()),
        prochot_tj_max_celsius: ctx.prochot_tj_max_celsius,
        prochot_effective_celsius: ctx.prochot_effective_celsius,
        prochot_factory_celsius: ctx.prochot_factory_celsius,
        prochot_tcc_offset_celsius: ctx.prochot_tcc_offset_celsius,
        prochot_locked: ctx.prochot_locked,
        prochot_writable: ctx.prochot_writable,
        cpu_p_core_base_mhz: ctx.cpu_p_core_base_mhz,
        cpu_p_core_turbo_mhz: ctx.cpu_p_core_turbo_mhz,
        cpu_e_core_base_mhz: ctx.cpu_e_core_base_mhz,
        cpu_e_core_turbo_mhz: ctx.cpu_e_core_turbo_mhz,
        intel_epo_config_valid: ctx.intel_epo_config_valid,
        intel_epo_status: ctx.intel_epo_status.clone(),
        factory_mode_tau_seconds: ctx.factory_mode_tau_seconds.clone(),
    }
}

fn build_gpu_display_section(
    has_nv: bool,
    nv_d: Option<u32>,
    ec: &EcDiagnosticsSnapshot,
    details: &GpuDisplayDetails,
    ctx: &DiagnosticHardwareContext,
) -> GpuDisplayDiagnosticsSection {
    let dds_text =
        if ctx.is_dds_hardware_supported == Some(true) || ctx.is_dds_available == Some(true) {
            "Supported"
        } else if ctx.is_dds_hardware_supported == Some(false) {
            "Unsupported"
        } else {
            "Unknown"
        };
    let mux_text = opt_bool_label(ctx.is_bios_mux_hardware_supported);
    let supported_rates = (!details.supported_rates.is_empty()).then(|| {
        details
            .supported_rates
            .iter()
            .map(|r| format!("{r} Hz"))
            .collect::<Vec<_>>()
            .join(", ")
    });
    let range_status = if !has_nv {
        "Unsupported"
    } else if matches!(nv_d, Some(s) if s > 1) {
        "dGPU asleep"
    } else if nv_d != Some(1) {
        "dGPU power state unknown"
    } else {
        "Unavailable"
    };
    GpuDisplayDiagnosticsSection {
        current_gpu_mode: ctx.gpu_mux_mode_name.clone(),
        available_modes: ctx.available_gpu_modes_summary.clone(),
        gpu_power_range: ctx
            .gpu_power_cap_summary
            .clone()
            .or_else(|| details.power_range.clone()),
        factory_gpu_power_limit_watts: ctx.factory_gpu_power_limit_watts,
        configured_gpu_power_limit_watts: ctx.configured_gpu_power_limit_watts,
        enforced_gpu_power_limit_watts: details
            .enforced_power_limit_watts
            .or(ctx.enforced_gpu_power_limit_watts),
        vbios_version: details
            .vbios_version
            .clone()
            .or_else(|| (has_nv && nv_d != Some(1)).then(|| "dGPU asleep".into())),
        dds_capability: dds_text.into(),
        bios_mux_capability: mux_text.into(),
        display_panel: details.panel_name.clone(),
        current_refresh_rate: details.current_refresh_rate.clone(),
        supported_refresh_rates: supported_rates,
        ec_vgaf_dgpu_active: ec.vgaf_dgpu_active,
        vbios_default_power_limit_watts: details.default_power_limit_watts,
        gpu_power_range_status: Some(range_status.into()),
        dgpu_power_state: Some(format_dgpu_power_state(has_nv, nv_d)),
        nvapi_hotspot_celsius: ctx.nvapi_hotspot_celsius,
        nvapi_memory_celsius: ctx.nvapi_memory_celsius,
    }
}

fn build_fans_thermal_section(
    ec: &EcDiagnosticsSnapshot,
    telemetry_backend: &str,
    ctx: &DiagnosticHardwareContext,
) -> FansThermalDiagnosticsSection {
    let verified_cpu = ec
        .cpu_temperature_c
        .filter(|&v| v > 0)
        .or_else(|| ctx.cpu_temperature_c.filter(|&v| v > 0));
    let verified_gpu = ec
        .gpu_temperature_c
        .filter(|&v| v > 0)
        .or_else(|| ctx.gpu_temperature_c.filter(|&v| v > 0));
    let mut temps = Vec::with_capacity(2);
    if let Some(t) = ec.cpu_temperature_c.filter(|&v| v > 0) {
        temps.push(format!("CPU {t} °C (EC CTMP)"));
    } else if let Some(t) = ctx.cpu_temperature_c.filter(|&v| v > 0) {
        temps.push(format!("CPU {t} °C"));
    }
    if let Some(t) = ec.gpu_temperature_c.filter(|&v| v > 0) {
        temps.push(format!("GPU {t} °C (EC GTMP)"));
    } else if let Some(t) = ctx.gpu_temperature_c.filter(|&v| v > 0) {
        temps.push(format!("GPU {t} °C"));
    }
    let cool_boost = ctx.cool_boost_supported.map(|supported| {
        if supported {
            match ctx.cool_boost_enabled {
                Some(true) => "Supported (On)".into(),
                Some(false) => "Supported (Off)".into(),
                None => "Supported (Unknown)".into(),
            }
        } else {
            "Unsupported".into()
        }
    });
    let live_status = if ctx.live_table_available {
        "Live EC XRAM"
    } else if ctx.native_fan_table_active {
        "Native table active (snapshot unavailable)"
    } else {
        "Unavailable"
    };
    let native_status = ctx.native_fan_table_supported.map(|sup| {
        if sup {
            if ctx.native_fan_table_active {
                "Enabled".into()
            } else {
                "Disabled".into()
            }
        } else {
            "Unsupported".into()
        }
    });

    FansThermalDiagnosticsSection {
        fan_control_backend: ctx.fan_control_backend.clone(),
        factory_reference_source: ctx.fan_factory_reference_source.clone(),
        cooling_variant: ctx.fan_cooling_variant_bit.map(|v| format!("Variant {v}")),
        factory_max_cpu_rpm: ctx.fan_factory_max_cpu_rpm,
        factory_max_gpu_rpm: ctx.fan_factory_max_gpu_rpm,
        measured_max_cpu_rpm: ctx.fan_measured_max_cpu_rpm,
        measured_max_gpu_rpm: ctx.fan_measured_max_gpu_rpm,
        active_fan_stage: ec.active_fan_stage,
        current_cpu_rpm: ec.cpu_fan_rpm,
        current_gpu_rpm: ec.gpu_fan_rpm,
        supported_fan_modes: ctx.supported_fan_modes.clone(),
        telemetry_backend: Some(telemetry_backend.into()),
        cooling_variant_raw_details: ctx.fan_variant_detection_source.clone(),
        stage_target_cpu_rpm: ctx.stage_target_cpu_rpm,
        stage_target_gpu_rpm: ctx.stage_target_gpu_rpm,
        cool_boost_status: cool_boost,
        live_table_source_status: Some(live_status.into()),
        native_fan_control_status: native_status,
        verified_temperatures_summary: (!temps.is_empty()).then(|| temps.join(" / ")),
        requested_cpu_rpm: ctx.requested_cpu_rpm,
        requested_gpu_rpm: ctx.requested_gpu_rpm,
        configured_fan_backend: ctx
            .configured_fan_backend
            .clone()
            .or_else(|| ctx.fan_control_backend.clone()),
        cooling_variant_bit: ctx.fan_cooling_variant_bit,
        cooling_variant_source: ctx.fan_cooling_variant_source,
        macan_live_table: None,
        verified_cpu_temperature_c: verified_cpu,
        verified_gpu_temperature_c: verified_gpu,
    }
}

fn build_battery_ac_section(
    model: &str,
    adapter_profile: Option<&AdapterPowerLimitProfile>,
    battery_limit_percent: i32,
    health: (Option<i32>, Option<i32>, Option<i32>, Option<f64>),
    ec: &EcDiagnosticsSnapshot,
    host_msr: (Option<i32>, Option<i32>, Option<bool>),
    ctx: &DiagnosticHardwareContext,
) -> BatteryAcDiagnosticsSection {
    let (design_mwh, full_mwh, cycle_count, health_pct) = health;
    let cell_diff = cell_voltage_difference_mv(&ec.battery_cell_voltages_mv);
    let mut inlet_label = None;
    let mut usb_contract = None;
    let ro_profile = try_get_read_only_diagnostic_profile(model);

    if let Some(inlet) = ec.power_inlet.as_ref().filter(|i| i.supported) {
        inlet_label = Some(format_inlet_label(inlet.inlet, &inlet.contract));
        if inlet.inlet == PowerInletKind::UsbCPd {
            let c = &inlet.contract;
            usb_contract = Some(if c.is_valid {
                format!(
                    "Port {}: {:.2} V / {:.3} A / {} W negotiated contract (not instantaneous draw)",
                    c.active_port.unwrap_or_default(),
                    c.voltage_volts.unwrap_or_default(),
                    c.current_amps.unwrap_or_default(),
                    c.negotiated_watts.unwrap_or_default()
                )
            } else {
                format!(
                    "Invalid / unavailable ({})",
                    c.invalid_reason.as_deref().unwrap_or("inconsistent")
                )
            });
        }
    }

    let (barrel_writable, barrel_status) = if let Some(profile) = adapter_profile {
        match ctx.is_adapter_power_limit_available {
            None => (None, "ACTP capability has not been probed yet".to_string()),
            Some(false) => (
                Some(false),
                "ACTP register access is unavailable to the runtime".to_string(),
            ),
            Some(true) => {
                let app =
                    evaluate_barrel_preset_applicability(Some(profile), ec.power_inlet.as_ref());
                (Some(app.can_apply), app.reason)
            }
        }
    } else {
        let usbc_active = ec
            .power_inlet
            .as_ref()
            .is_some_and(|i| i.supported && i.inlet == PowerInletKind::UsbCPd);
        let msg = if let Some(ro) = ro_profile {
            if usbc_active {
                format!(
                    "Read-only {} ACTP diagnostics only (no verified writable profile); USB-C PD active",
                    ro.platform_name
                )
            } else {
                format!(
                    "Read-only {} ACTP diagnostics only (no verified writable profile)",
                    ro.platform_name
                )
            }
        } else if usbc_active {
            "No verified ACTP / ProjectHook profile for this model (read-only); USB-C PD active"
                .into()
        } else {
            "No verified ACTP / ProjectHook profile for this model (read-only)".into()
        };
        (Some(false), msg)
    };

    let actp_watts = adapter_profile
        .zip(ec.raw_actp_code)
        .and_then(|(p, c)| try_decode_code(p.presets, c))
        .or(ec.adapter_wattage_watts);

    BatteryAcDiagnosticsSection {
        factory_adapter_watts: adapter_profile.map(|p| p.factory_default_watts),
        configured_adapter_limit_watts: ctx.configured_adapter_limit_watts,
        raw_actp_code: ec.raw_actp_code,
        battery_charge_limit_percent: Some(battery_limit_percent),
        design_capacity_mwh: design_mwh,
        full_charge_capacity_mwh: full_mwh,
        battery_health_percent: health_pct,
        battery_temperature_c: ec.battery_temperature_c,
        battery_voltage_mv: ec.battery_voltage_mv,
        battery_current_ma: ec.battery_current_ma,
        cell_voltages_mv: ec.battery_cell_voltages_mv.clone(),
        cell_voltage_difference_mv: cell_diff,
        cycle_count,
        ec_actp_power_class_watts: actp_watts,
        firmware_calculated_adapter_watts: ec.firmware_calculated_adapter_watts,
        charger_input_current_register: ec.charger_input_current_register,
        platform_peci_limit_08c2_raw: ec.platform_peci_limit_08c2_raw,
        platform_peci_limit_08c4_raw: ec.platform_peci_limit_08c4_raw,
        platform_peci_limit_08c6_raw: ec.platform_peci_limit_08c6_raw,
        hybrid_peci_limit_05a4_raw: ec.hybrid_peci_limit_05a4_raw,
        host_msr_65c_pl1_watts: host_msr.0,
        host_msr_65c_pl2_watts: host_msr.1,
        host_msr_65c_locked: host_msr.2,
        hybrid_power_throttled: ec.hybrid_power_throttled,
        active_power_inlet: inlet_label,
        usb_c_contract_summary: usb_contract,
        barrel_adapter_preset_writable: barrel_writable,
        barrel_adapter_preset_status: Some(barrel_status),
        ec_requested_pl1_watts: ec.ec_requested_pl1_watts,
        ec_requested_pl2_watts: ec.ec_requested_pl2_watts,
        ec_requested_pl1_raw: ec.ec_requested_pl1_raw,
        ec_requested_pl2_raw: ec.ec_requested_pl2_raw,
        ec_requested_pl1_status: ec.ec_requested_pl1_status,
        ec_requested_pl2_status: ec.ec_requested_pl2_status,
        battery_power_watts: ctx.battery_power_watts,
        calibration_state: ctx.battery_calibration_state.clone(),
        calibration_function_mask: ctx.battery_calibration_function_mask,
    }
}

fn build_telemetry_backend_summary(
    ec: &EcDiagnosticsSnapshot,
    has_gaming_wmi: Option<bool>,
    has_nvidia: bool,
    driver_initialized: bool,
) -> String {
    let mut backends = Vec::with_capacity(4);
    if let Some(m) = ec
        .access_mechanism
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        backends.push(m);
    }
    if has_gaming_wmi == Some(true) {
        backends.push("WMI");
    }
    if has_nvidia {
        backends.push("NVML");
    }
    if driver_initialized {
        backends.push("MSR / MMIO");
    }
    if backends.is_empty() {
        "Unavailable".into()
    } else {
        backends.join(" / ")
    }
}

fn build_lighting_ec_section(
    ec_fw_version: &str,
    ec_profile: &str,
    ec: &EcDiagnosticsSnapshot,
    ec_hid: Option<EcHidBacklightStatus>,
    ctx: &DiagnosticHardwareContext,
) -> LightingEcDiagnosticsSection {
    let regs = ec.backlight_registers.as_ref();
    let ec_hid_bri = ec_hid.map(|h| h.brightness);
    let ec_compare_bri = regs.map(|r| r.pwm_brightness_percent).or(ec_hid_bri);
    let sync_status = if ctx.uses_ec_backlight_brightness == Some(false) {
        Some("Separate RGB transport".into())
    } else if let (Some(ec_bri), Some(cfg_bri)) = (ec_compare_bri, ctx.configured_rgb_brightness) {
        Some(if ec_bri == cfg_bri {
            "Synchronized".into()
        } else {
            format!("Mismatch (EC {ec_bri}% vs Config {cfg_bri}%)")
        })
    } else {
        None
    };
    let timeout_owner = ctx
        .backlight_timeout_owner
        .clone()
        .or_else(|| (ctx.backlight_timeout_seconds == Some(0)).then(|| "Always On".into()));

    LightingEcDiagnosticsSection {
        ec_chip_id: ec.ec_chip_id.clone(),
        ec_firmware_version: Some(ec_fw_version.to_string()),
        ec_access_mechanism: ec.access_mechanism.clone(),
        lighting_devices: ctx.lighting_device_summaries.clone(),
        supported_transports: ctx.lighting_transports_summary.clone(),
        ec_reported_brightness: ec_hid_bri,
        configured_rgb_brightness: ctx.configured_rgb_brightness,
        backlight_timeout_seconds: ctx.backlight_timeout_seconds,
        ec_compatibility_profile: Some(ec_profile.to_string()),
        umas_flag: ec.umas_flag,
        brightness_source_label: ctx.brightness_source_label.clone(),
        brightness_sync_status: sync_status,
        ec_brightness_step: regs.map(|r| r.brightness_step),
        ec_pwm_brightness: regs.map(|r| r.pwm_brightness_percent),
        ec_backlight_enabled: regs
            .map(|r| r.enabled_flag)
            .or_else(|| ec_hid.map(|h| h.enabled)),
        ec_backlight_active: regs.map(|r| r.active_flag),
        ec_timeout_seconds: regs
            .map(|r| r.configured_timeout_seconds)
            .or_else(|| ec_hid.map(|h| h.timeout_seconds)),
        ec_remaining_countdown_seconds: regs.map(|r| r.remaining_countdown_seconds),
        ec_wake_reload_flag: regs.map(|r| r.wake_reload_flag),
        backlight_timeout_owner: timeout_owner,
    }
}

fn sanitize_or_fallback(s: String, fallback: &str) -> String {
    let cleaned = sanitize_default(&s);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn opt_bool_label(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "Supported",
        Some(false) => "Unsupported",
        None => "Unknown",
    }
}

/// Converts a driver-layer ERAM/XRAM diagnostics snapshot into the core diagnostics model
/// without promoting unavailable or out-of-range power words into valid wattage readings.
pub fn ec_diagnostics_from_driver(
    src: &preysense_driver::eram::EcDiagnosticsSnapshot,
) -> EcDiagnosticsSnapshot {
    let map_status = |s: preysense_driver::eram::EramPowerReadingStatus| match s {
        preysense_driver::eram::EramPowerReadingStatus::Unavailable => {
            EramPowerReadingStatus::Unavailable
        }
        preysense_driver::eram::EramPowerReadingStatus::Valid => EramPowerReadingStatus::Valid,
        preysense_driver::eram::EramPowerReadingStatus::OutOfRange => {
            EramPowerReadingStatus::OutOfRange
        }
    };
    let s1 = map_status(src.ec_requested_pl1_status);
    let s2 = map_status(src.ec_requested_pl2_status);
    let ec_requested_pl1_watts = (s1 == EramPowerReadingStatus::Valid)
        .then_some(src.ec_requested_pl1_watts)
        .flatten();
    let ec_requested_pl2_watts = (s2 == EramPowerReadingStatus::Valid)
        .then_some(src.ec_requested_pl2_watts)
        .flatten();
    let backlight_registers = src.backlight_registers.map(|r| EcBacklightRegisters {
        enabled_flag: r.enabled_flag,
        active_flag: r.active_flag,
        brightness_step: i32::from(r.brightness_step),
        pwm_brightness_percent: i32::from(r.pwm_brightness_percent),
        configured_timeout_seconds: i32::from(r.configured_timeout_seconds),
        remaining_countdown_seconds: i32::from(r.remaining_countdown_seconds),
        wake_reload_flag: r.wake_reload_flag,
    });
    let power_inlet = src.power_inlet.as_ref().map(|inlet| {
        let kind = match inlet.inlet {
            preysense_driver::eram::PowerInletKind::Unknown => PowerInletKind::Unknown,
            preysense_driver::eram::PowerInletKind::Battery => PowerInletKind::Battery,
            preysense_driver::eram::PowerInletKind::UsbCPd => PowerInletKind::UsbCPd,
            preysense_driver::eram::PowerInletKind::Barrel => PowerInletKind::Barrel,
        };
        EcPowerInletTelemetry {
            supported: inlet.supported,
            inlet: kind,
            raw_source_code: inlet.raw_source_code,
            raw_source_mirror: inlet.raw_source_mirror,
            source_mirror_matches: inlet.source_mirror_matches,
            decision_trace_code: inlet.decision_trace_code,
            port0_attached: inlet.port0_attached,
            port1_attached: inlet.port1_attached,
            contract: UsbCPdContractTelemetry {
                active_port: inlet.contract.active_port.map(i32::from),
                voltage_volts: inlet.contract.voltage_volts,
                current_amps: inlet.contract.current_amps,
                negotiated_watts: inlet
                    .contract
                    .negotiated_watts
                    .and_then(|v| i32::try_from(v).ok()),
                is_valid: inlet.contract.is_valid,
                invalid_reason: inlet.contract.invalid_reason.clone(),
            },
            detail: inlet.detail.clone(),
        }
    });

    EcDiagnosticsSnapshot {
        vgaf_dgpu_active: src.vgaf_dgpu_active,
        umas_flag: src.umas_flag,
        raw_actp_code: src.raw_actp_code,
        adapter_wattage_watts: src
            .adapter_wattage_watts
            .and_then(|v| i32::try_from(v).ok()),
        firmware_calculated_adapter_watts: src.firmware_calculated_adapter_watts.map(i32::from),
        charger_input_current_register: src.charger_input_current_register.map(i32::from),
        ec_requested_pl1_watts,
        ec_requested_pl2_watts,
        platform_peci_limit_08c2_raw: src.platform_peci_limit_08c2_raw.map(i32::from),
        platform_peci_limit_08c4_raw: src.platform_peci_limit_08c4_raw.map(i32::from),
        platform_peci_limit_08c6_raw: src.platform_peci_limit_08c6_raw.map(i32::from),
        hybrid_peci_limit_05a4_raw: src.hybrid_peci_limit_05a4_raw.map(i32::from),
        hybrid_power_throttled: src.hybrid_power_throttled,
        active_fan_stage: src.active_fan_stage.map(i32::from),
        cpu_temperature_c: src.cpu_temperature_c,
        gpu_temperature_c: src.gpu_temperature_c,
        cpu_fan_rpm: src.cpu_fan_rpm.and_then(|v| i32::try_from(v).ok()),
        gpu_fan_rpm: src.gpu_fan_rpm.and_then(|v| i32::try_from(v).ok()),
        battery_temperature_c: src.battery_temperature_c,
        battery_voltage_mv: src.battery_voltage_mv.map(i32::from),
        battery_current_ma: src.battery_current_ma.map(i32::from),
        battery_cell_voltages_mv: src
            .battery_cell_voltages_mv
            .iter()
            .copied()
            .map(i32::from)
            .collect(),
        ec_chip_id: src.ec_chip_id.clone(),
        access_mechanism: src.access_mechanism.clone(),
        backlight_registers,
        power_inlet,
        ec_requested_pl1_raw: src.ec_requested_pl1_raw,
        ec_requested_pl2_raw: src.ec_requested_pl2_raw,
        ec_requested_pl1_status: s1,
        ec_requested_pl2_status: s2,
    }
}

/// Formats Windows `PERFBOOSTMODE` AC/DC indices matching C# `SystemHardwareDiagnosticsProbe.FormatCpuBoostPolicy`.
pub fn format_cpu_boost_policy(ac: Option<u32>, dc: Option<u32>) -> String {
    let name = |mode: Option<u32>| match mode {
        Some(0) => "Disabled".to_string(),
        Some(1) => "Enabled".to_string(),
        Some(2) => "Aggressive".to_string(),
        Some(3) => "Efficient Enabled".to_string(),
        Some(4) => "Efficient Aggressive".to_string(),
        Some(5) => "Aggressive at Guaranteed".to_string(),
        Some(6) => "Efficient Aggressive at Guaranteed".to_string(),
        None => "Unavailable".to_string(),
        Some(other) => format!("Mode {other}"),
    };
    if ac == dc {
        name(ac)
    } else {
        format!("AC: {} / Battery: {}", name(ac), name(dc))
    }
}

/// Formats Windows version metadata matching C# `SystemHardwareDiagnosticsProbe.ReadWindowsVersion`.
pub fn format_windows_version(
    product_name: &str,
    display_version: Option<&str>,
    current_build: Option<&str>,
    ubr: Option<u32>,
) -> String {
    let mut product = product_name.trim().to_string();
    if product.is_empty() {
        product = "Windows".to_string();
    }
    let build = current_build.map(str::trim).filter(|s| !s.is_empty());
    if let Some(b) = build
        && let Ok(build_num) = b.parse::<u32>()
        && build_num >= 22_000
        && preysense_defs::contains_ignore_ascii_case(&product, "windows 10")
        && let Some(idx) = product.to_ascii_lowercase().find("windows 10")
    {
        product.replace_range(idx..idx + 10, "Windows 11");
    }
    let display = display_version.map(str::trim).filter(|s| !s.is_empty());
    match (display, build) {
        (Some(dv), Some(b)) => match ubr {
            Some(u) => format!("{product} {dv} (Build {b}.{u})"),
            None => format!("{product} {dv} (Build {b})"),
        },
        (None, Some(b)) => match ubr {
            Some(u) => format!("{product} (Build {b}.{u})"),
            None => format!("{product} (Build {b})"),
        },
        (Some(dv), None) => format!("{product} {dv}"),
        (None, None) => product,
    }
}

/// Formats a passive Windows `DEVICE_POWER_STATE` code (`1=D0`, `2=D1`, `3=D2`, `4=D3`).
pub fn format_dgpu_power_state(has_nvidia: bool, power_state: Option<u32>) -> String {
    if !has_nvidia {
        return "Unsupported".into();
    }
    match power_state {
        Some(1) => "D0 (Awake)".into(),
        Some(2) => "D1 (Asleep)".into(),
        Some(3) => "D2 (Asleep)".into(),
        Some(4) => "D3 (Asleep)".into(),
        Some(other) => format!("Power state {other}"),
        None => "Unknown".into(),
    }
}

/// Formats SMBIOS `Win32_BIOS` EC major/minor bytes (`255` sentinel returns `None`).
pub fn parse_ec_fw_version(major: u8, minor: u8) -> Option<String> {
    (major != u8::MAX && minor != u8::MAX).then(|| format!("{major}.{minor:02}"))
}

/// Converts a Unix timestamp in seconds into `"YYYY-MM-DD HH:MM:SS UTC"`.
pub fn format_utc_timestamp(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let secs_of_day = unix_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

/// Translates a read-only Intel DTT/EPO `.config` header check into `(valid, status)` without
/// leaking local filesystem paths.
pub fn describe_intel_epo_check(
    result: Result<bool, &str>,
    file_exists: Option<bool>,
) -> (Option<bool>, Option<String>) {
    match result {
        Ok(true) => (Some(true), Some("Config header valid".into())),
        Ok(false) => {
            if file_exists == Some(false) {
                (None, Some("Config file absent".into()))
            } else {
                (
                    Some(false),
                    Some("Config header invalid or unrecognized".into()),
                )
            }
        }
        Err(_) => (None, Some("Unavailable".into())),
    }
}

fn fmt_watts(w: Option<i32>) -> String {
    w.map_or_else(|| "—".into(), |v| format!("{v} W"))
}

fn fmt_rpm(r: Option<i32>) -> String {
    r.map_or_else(|| "—".into(), |v| format!("{v} RPM"))
}

fn fmt_enable_pair(pl1: Option<bool>, pl2: Option<bool>) -> String {
    let one = |v: Option<bool>| match v {
        Some(true) => "On",
        Some(false) => "Off",
        None => "—",
    };
    format!("{}/{}", one(pl1), one(pl2))
}

fn fmt_ec_requested_power(
    watts: Option<f64>,
    raw: Option<u16>,
    status: EramPowerReadingStatus,
) -> String {
    if let Some(w) = watts {
        return format!("{w:.1} W");
    }
    if status == EramPowerReadingStatus::OutOfRange || raw.is_some() {
        return match raw {
            Some(r) => format!("Out of range (raw 0x{r:04X})"),
            None => "Out of range".into(),
        };
    }
    "—".into()
}

fn fmt_peci_staging(raw: Option<i32>) -> String {
    let Some(r) = raw else {
        return "—".into();
    };
    if let Ok(word) = u16::try_from(r) {
        let (status, watts) = try_decode_eram_power_watts(Some(word));
        if status == EramPowerReadingStatus::Valid
            && let Some(w) = watts
        {
            return format!("{w:.1} W (raw 0x{r:04X}; EC staging only)");
        }
    }
    format!("Out of range (raw 0x{r:04X}; EC staging only)")
}

fn escape_md_cell(value: &str) -> String {
    value.replace('|', "\\|").replace(['\r', '\n'], " ")
}

fn format_capability_label(key: &str) -> &str {
    match key {
        "EmbeddedController" | "embedded_controller" => "Embedded Controller",
        "CpuBoostAndPowerLimits" | "cpu_boost_and_power_limits" | "cpu_power_limits" => {
            "CPU Boost & Power Limits"
        }
        "GpuPowerLimit" | "gpu_power_limit" => "GPU Power Limit",
        "AcAdapterPowerLimit" | "ac_adapter_power_limit" => "AC Adapter Power Limit",
        "FanControl" | "fan_control" => "Fan Control",
        "KeyboardLighting" | "keyboard_lighting" => "Keyboard Lighting",
        "BatteryChargeLimit" | "battery_charge_limit" => "Battery Charge Limit",
        "MuxDds" | "mux_dds" => "MUX / DDS",
        other => other,
    }
}

/// PII-redacted Markdown export matching `HardwareDiagnosticsService.FormatMarkdownReport`.
pub fn format_diagnostics_markdown(report: &HardwareDiagnosticsReport) -> String {
    let mut out = String::new();
    out.push_str("## PreySense Hardware Diagnostics\n\n");
    out.push_str("| Field | Value |\n| --- | --- |\n");
    out.push_str(&format!(
        "| PreySense Version | {} ({}) |\n",
        escape_md_cell(&report.preysense_version),
        escape_md_cell(&report.commit_revision)
    ));
    out.push_str(&format!(
        "| Manufacturer / Model | {} {} |\n",
        escape_md_cell(&report.manufacturer),
        escape_md_cell(&report.model)
    ));
    out.push_str(&format!(
        "| Motherboard | {} |\n",
        escape_md_cell(&report.motherboard)
    ));
    out.push_str(&format!(
        "| BIOS / EC Firmware | {} / {} |\n",
        escape_md_cell(&report.bios_version),
        escape_md_cell(&report.ec_firmware_version)
    ));
    out.push_str(&format!(
        "| Active Mode / Power Source | {} / {} |\n",
        escape_md_cell(&report.active_performance_mode),
        escape_md_cell(&report.power_source)
    ));
    out.push_str(&format!(
        "| Windows Version | {} |\n",
        escape_md_cell(&report.windows_version)
    ));
    out.push_str(&format!(
        "| CPU | {} |\n",
        escape_md_cell(&report.cpu_model)
    ));
    out.push_str(&format!(
        "| GPU | {} |\n",
        escape_md_cell(&report.gpu_models.join(", "))
    ));
    out.push_str(&format!(
        "| Hardware Access Driver | {} |\n",
        escape_md_cell(&report.driver_status)
    ));
    out.push_str(&format!(
        "| Telemetry Backend | {} |\n",
        escape_md_cell(report.telemetry_backend.as_deref().unwrap_or("—"))
    ));
    out.push_str(&format!(
        "| EC Compatibility Profile | {} |\n",
        escape_md_cell(report.ec_compatibility_profile.as_deref().unwrap_or("—"))
    ));
    out.push_str(&format!(
        "| Supported Performance Modes | {} |\n\n",
        escape_md_cell(&report.supported_performance_modes.join(", "))
    ));

    // CPU & Power Limits
    let cpu = &report.cpu_power;
    out.push_str("### CPU & Power Limits\n\n| Field | Value |\n| --- | --- |\n");
    let tau_text = cpu
        .configured_tau_seconds
        .map_or_else(|| "Unavailable".into(), |t| format!("{t} s"));
    out.push_str(&format!(
        "| Configured PL1 / PL2 / Tau | {} / {} / {tau_text} |\n",
        fmt_watts(cpu.configured_pl1_watts),
        fmt_watts(cpu.configured_pl2_watts)
    ));
    out.push_str(&format!(
        "| EC-Requested PL1 / PL2 | {} / {} |\n",
        fmt_ec_requested_power(
            cpu.ec_requested_pl1_watts,
            cpu.ec_requested_pl1_raw,
            cpu.ec_requested_pl1_status
        ),
        fmt_ec_requested_power(
            cpu.ec_requested_pl2_watts,
            cpu.ec_requested_pl2_raw,
            cpu.ec_requested_pl2_status
        )
    ));
    out.push_str(&format!(
        "| MSR PL1 / PL2 / Tau (Enabled / Lock) | {} / {} / {} ({} / {}) |\n",
        fmt_watts(cpu.msr_pl1_watts),
        fmt_watts(cpu.msr_pl2_watts),
        cpu.msr_tau_seconds
            .map_or_else(|| "—".into(), |v| format!("{v:.2} s")),
        fmt_enable_pair(cpu.msr_pl1_enabled, cpu.msr_pl2_enabled),
        cpu.msr_locked
            .map_or("—", |l| if l { "Locked" } else { "Unlocked" })
    ));
    out.push_str(&format!(
        "| MMIO PL1 / PL2 / Tau (Enabled / Lock) | {} / {} / {} ({} / {}) |\n",
        fmt_watts(cpu.mmio_pl1_watts),
        fmt_watts(cpu.mmio_pl2_watts),
        cpu.mmio_tau_seconds
            .map_or_else(|| "—".into(), |v| format!("{v:.2} s")),
        fmt_enable_pair(cpu.mmio_pl1_enabled, cpu.mmio_pl2_enabled),
        cpu.mmio_locked
            .map_or("—", |l| if l { "Locked" } else { "Unlocked" })
    ));
    out.push_str(&format!(
        "| CPU Boost Policy | {} |\n",
        escape_md_cell(cpu.cpu_boost_policy.as_deref().unwrap_or("—"))
    ));
    out.push_str(&format!(
        "| Software Adjustment Range | {} / {} |\n",
        escape_md_cell(cpu.software_pl1_range.as_deref().unwrap_or("—")),
        escape_md_cell(cpu.software_tau_range.as_deref().unwrap_or("—"))
    ));
    out.push_str(&format!(
        "| Available Interfaces | {} |\n",
        escape_md_cell(&cpu.available_interfaces)
    ));
    if cpu.msr_status.is_some() || cpu.mmio_status.is_some() {
        out.push_str(&format!(
            "| MSR / MMIO Status | {} / {} |\n",
            escape_md_cell(cpu.msr_status.as_deref().unwrap_or("—")),
            escape_md_cell(cpu.mmio_status.as_deref().unwrap_or("—"))
        ));
    }
    if cpu.prochot_tj_max_celsius.is_some() || cpu.prochot_effective_celsius.is_some() {
        let tj = cpu
            .prochot_tj_max_celsius
            .map_or_else(|| "—".into(), |v| format!("{v} °C"));
        let eff = cpu
            .prochot_effective_celsius
            .map_or_else(|| "—".into(), |v| format!("{v} °C"));
        let off = cpu
            .prochot_tcc_offset_celsius
            .map_or_else(|| "—".into(), |v| format!("{v} °C"));
        let lock = cpu
            .prochot_locked
            .map_or("—", |l| if l { "Locked" } else { "Unlocked" });
        out.push_str(&format!(
            "| PROCHOT / TjMax / TCC Offset (Lock) | {eff} / {tj} / {off} ({lock}) |\n"
        ));
    }
    if cpu.cpu_p_core_base_mhz.is_some()
        || cpu.cpu_p_core_turbo_mhz.is_some()
        || cpu.cpu_e_core_base_mhz.is_some()
        || cpu.cpu_e_core_turbo_mhz.is_some()
    {
        let fmt_mhz = |v: Option<u32>| v.map_or_else(|| "—".into(), |m| format!("{m} MHz"));
        out.push_str(&format!(
            "| CPU Frequencies (P Base/Turbo, E Base/Turbo) | {} / {}, {} / {} |\n",
            fmt_mhz(cpu.cpu_p_core_base_mhz),
            fmt_mhz(cpu.cpu_p_core_turbo_mhz),
            fmt_mhz(cpu.cpu_e_core_base_mhz),
            fmt_mhz(cpu.cpu_e_core_turbo_mhz)
        ));
    }
    if let Some(epo) = &cpu.intel_epo_status {
        out.push_str(&format!(
            "| Intel EPO Override | {} |\n",
            escape_md_cell(epo)
        ));
    }
    out.push('\n');
    if !cpu.factory_mode_limits.is_empty() {
        out.push_str("#### Factory Mode Limits\n");
        let has_tau = !cpu.factory_mode_tau_seconds.is_empty();
        let has_gpu = cpu.factory_mode_limits.iter().any(|m| m.gpu_watts.is_some());
        let has_prochot = cpu
            .factory_mode_limits
            .iter()
            .any(|m| m.prochot_celsius.is_some());
        let source = escape_md_cell(
            cpu.factory_mode_limit_source
                .as_deref()
                .unwrap_or("Unknown"),
        );
        let mut header = "| Mode | PL1 | PL2".to_string();
        let mut sep = "| --- | ---: | ---:".to_string();
        if has_tau {
            header.push_str(" | Tau");
            sep.push_str(" | ---:");
        }
        if has_gpu {
            header.push_str(" | GPU");
            sep.push_str(" | ---:");
        }
        if has_prochot {
            header.push_str(" | PROCHOT");
            sep.push_str(" | ---:");
        }
        header.push_str(" |\n");
        sep.push_str(" |\n");
        out.push_str(&format!("Captured source: {source}.\n\n{header}{sep}"));
        for m in &cpu.factory_mode_limits {
            out.push_str(&format!(
                "| {} | {} | {}",
                escape_md_cell(&m.mode),
                fmt_watts(m.pl1_watts),
                fmt_watts(m.pl2_watts),
            ));
            if has_tau {
                let tau_cell = cpu
                    .factory_mode_tau_seconds
                    .iter()
                    .find(|(mode, _)| mode.eq_ignore_ascii_case(&m.mode))
                    .and_then(|(_, t)| *t)
                    .map_or_else(|| "—".into(), |t| format!("{t} s"));
                out.push_str(&format!(" | {tau_cell}"));
            }
            if has_gpu {
                out.push_str(&format!(" | {}", fmt_watts(m.gpu_watts)));
            }
            if has_prochot {
                let pc = m
                    .prochot_celsius
                    .map_or_else(|| "—".into(), |c| format!("{c} °C"));
                out.push_str(&format!(" | {pc}"));
            }
            out.push_str(" |\n");
        }
        let policy_notes: Vec<String> = cpu
            .factory_mode_limits
            .iter()
            .filter_map(|m| {
                let src = m.policy_source.as_deref()?;
                let raw_pl1 = m.raw_pl1_watts;
                let raw_pl2 = m.raw_pl2_watts;
                let tcc_changed = m.tcc_offset_celsius.is_some();
                if raw_pl1 == m.pl1_watts && raw_pl2 == m.pl2_watts && !tcc_changed {
                    return None;
                }
                let tcc_suffix = m
                    .tcc_offset_celsius
                    .map_or_else(String::new, |off| format!("; TCC offset {off} °C"));
                Some(format!(
                    "- **{}**: effective {} / {} via {}; raw ERM4 {} / {}{tcc_suffix}.",
                    escape_md_cell(&m.mode),
                    fmt_watts(m.pl1_watts),
                    fmt_watts(m.pl2_watts),
                    escape_md_cell(src),
                    fmt_watts(raw_pl1),
                    fmt_watts(raw_pl2),
                ))
            })
            .collect();
        if !policy_notes.is_empty() {
            out.push('\n');
            for note in policy_notes {
                out.push_str(&note);
                out.push('\n');
            }
        }
        out.push('\n');
    }
    if let Some(apat) = &cpu.dtt_apat_diagnostics {
        out.push_str("#### Intel DTT APAT Policy\n\n| Field | Value |\n| --- | --- |\n");
        let ipf = if apat.ipfsvc_running {
            apat.ipfsvc_version
                .as_deref()
                .map_or_else(|| "Running".to_owned(), |v| format!("Running ({v})"))
        } else {
            apat.ipfsvc_version
                .as_deref()
                .map_or_else(|| "Stopped/Absent".to_owned(), |v| format!("Stopped ({v})"))
        };
        let dptf = if apat.dptftcs_running {
            apat.dptftcs_version
                .as_deref()
                .map_or_else(|| "Running".to_owned(), |v| format!("Running ({v})"))
        } else {
            apat.dptftcs_version
                .as_deref()
                .map_or_else(|| "Stopped/Absent".to_owned(), |v| format!("Stopped ({v})"))
        };
        out.push_str(&format!(
            "| ipfsvc / dptftcs | {} / {} |\n",
            escape_md_cell(&ipf),
            escape_md_cell(&dptf)
        ));
        out.push_str(&format!(
            "| DataVault Revision | {} |\n",
            apat.datavault_revision
                .map_or_else(|| "—".into(), |r| r.to_string())
        ));
        out.push_str(&format!(
            "| Matched Board Prefix | {} |\n",
            escape_md_cell(apat.matched_prefix.as_deref().unwrap_or("—"))
        ));
        if !apat.matched_modes.is_empty() {
            out.push_str(&format!(
                "| Matched Mode Profiles | {} |\n",
                escape_md_cell(&apat.matched_modes.join(", "))
            ));
        }
        if let Some(fp) = &apat.file_fingerprint {
            let size_text = apat
                .file_bytes
                .map_or_else(String::new, |b| format!(" ({b} bytes)"));
            out.push_str(&format!(
                "| Policy Fingerprint | {}{size_text} |\n",
                escape_md_cell(fp)
            ));
        }
        out.push_str(&format!(
            "| APAT Status / Fallback | {} |\n\n",
            escape_md_cell(&apat.fallback_reason)
        ));
    }

    // GPU & Display
    let gpu = &report.gpu_display;
    out.push_str("### GPU & Display\n\n| Field | Value |\n| --- | --- |\n");
    out.push_str(&format!(
        "| Current / Available GPU Modes | {} ({}) |\n",
        escape_md_cell(gpu.current_gpu_mode.as_deref().unwrap_or("—")),
        escape_md_cell(gpu.available_modes.as_deref().unwrap_or("—"))
    ));
    out.push_str(&format!(
        "| GPU Power Range | {} |\n",
        escape_md_cell(
            gpu.gpu_power_range
                .as_deref()
                .or(gpu.gpu_power_range_status.as_deref())
                .unwrap_or("Unavailable")
        )
    ));
    out.push_str(&format!(
        "| Factory GPU Limit | {} |\n",
        fmt_watts(gpu.factory_gpu_power_limit_watts)
    ));
    out.push_str(&format!(
        "| Configured GPU Limit | {} |\n",
        fmt_watts(gpu.configured_gpu_power_limit_watts)
    ));
    out.push_str(&format!(
        "| Enforced GPU Limit | {} |\n",
        fmt_watts(gpu.enforced_gpu_power_limit_watts)
    ));
    out.push_str(&format!(
        "| vBIOS Default GPU Limit | {} |\n",
        fmt_watts(gpu.vbios_default_power_limit_watts)
    ));
    out.push_str(&format!(
        "| vBIOS Version | {} |\n",
        escape_md_cell(gpu.vbios_version.as_deref().unwrap_or("—"))
    ));
    out.push_str(&format!(
        "| DDS / BIOS MUX | {} / {} |\n",
        escape_md_cell(&gpu.dds_capability),
        escape_md_cell(&gpu.bios_mux_capability)
    ));
    out.push_str(&format!(
        "| EC VGAF (dGPU Power State) | {} |\n",
        gpu.ec_vgaf_dgpu_active
            .map_or("—", |v| if v { "Awake (1)" } else { "Asleep (0)" })
    ));
    if let Some(dstate) = &gpu.dgpu_power_state {
        out.push_str(&format!(
            "| dGPU Power State (Passive) | {} |\n",
            escape_md_cell(dstate)
        ));
    }
    if gpu.nvapi_hotspot_celsius.is_some() || gpu.nvapi_memory_celsius.is_some() {
        let fmt_c = |v: Option<i32>| v.map_or_else(|| "—".into(), |c| format!("{c} °C"));
        out.push_str(&format!(
            "| NVAPI Hotspot / Memory Temp | {} / {} |\n",
            fmt_c(gpu.nvapi_hotspot_celsius),
            fmt_c(gpu.nvapi_memory_celsius)
        ));
    }
    if let Some(panel) = &gpu.display_panel {
        out.push_str(&format!(
            "| Display Panel ID | {} |\n",
            escape_md_cell(panel)
        ));
    }
    if let Some(rate) = &gpu.current_refresh_rate {
        out.push_str(&format!(
            "| Current Refresh Rate | {} |\n",
            escape_md_cell(rate)
        ));
    }
    if let Some(rates) = &gpu.supported_refresh_rates {
        out.push_str(&format!(
            "| Supported Refresh Rates | {} |\n",
            escape_md_cell(rates)
        ));
    }
    out.push('\n');

    // Fans & Thermal
    let fans = &report.fans_thermal;
    out.push_str("### Fans & Thermal\n\n| Field | Value |\n| --- | --- |\n");
    out.push_str(&format!(
        "| Factory Reference Source | {} |\n",
        escape_md_cell(
            fans.factory_reference_source
                .as_deref()
                .unwrap_or("Unavailable")
        )
    ));
    out.push_str(&format!(
        "| Configured / Active Fan Backend | {} / {} |\n",
        escape_md_cell(fans.configured_fan_backend.as_deref().unwrap_or("—")),
        escape_md_cell(fans.fan_control_backend.as_deref().unwrap_or("—"))
    ));
    out.push_str(&format!(
        "| Cooling Variant | {} ({}) |\n",
        escape_md_cell(fans.cooling_variant.as_deref().unwrap_or("—")),
        escape_md_cell(fans.cooling_variant_raw_details.as_deref().unwrap_or("—"))
    ));
    out.push_str(&format!(
        "| Factory Max RPM (CPU / GPU) | {} / {} |\n",
        fmt_rpm(fans.factory_max_cpu_rpm),
        fmt_rpm(fans.factory_max_gpu_rpm)
    ));
    out.push_str(&format!(
        "| Measured Max RPM (CPU / GPU) | {} / {} |\n",
        fmt_rpm(fans.measured_max_cpu_rpm),
        fmt_rpm(fans.measured_max_gpu_rpm)
    ));
    out.push_str(&format!(
        "| Active Stage / Current RPM | {} ({} / {}) |\n",
        fans.active_fan_stage
            .map_or_else(|| "—".into(), |s| s.to_string()),
        fmt_rpm(fans.current_cpu_rpm),
        fmt_rpm(fans.current_gpu_rpm)
    ));
    out.push_str(&format!(
        "| Factory Stage Target RPM | {} / {} |\n",
        fmt_rpm(fans.stage_target_cpu_rpm),
        fmt_rpm(fans.stage_target_gpu_rpm)
    ));
    out.push_str(&format!(
        "| Requested RPM (estimated) | {} / {} |\n",
        fmt_rpm(fans.requested_cpu_rpm),
        fmt_rpm(fans.requested_gpu_rpm)
    ));
    out.push_str(&format!(
        "| CoolBoost / Live Table / Native Firmware Fan Table | {} / {} / {} |\n",
        escape_md_cell(fans.cool_boost_status.as_deref().unwrap_or("—")),
        escape_md_cell(fans.live_table_source_status.as_deref().unwrap_or("—")),
        escape_md_cell(fans.native_fan_control_status.as_deref().unwrap_or("—"))
    ));
    if let Some(macan_table) = &fans.macan_live_table {
        out.push_str(&format!(
            "| Macan factory table readback | {} |\n",
            escape_md_cell(macan_table)
        ));
    }
    out.push_str(&format!(
        "| Verified Temperatures | {} |\n\n",
        escape_md_cell(fans.verified_temperatures_summary.as_deref().unwrap_or("—"))
    ));

    // Battery & AC Adapter
    let bat = &report.battery_ac;
    out.push_str("### Battery & AC Adapter\n\n| Field | Value |\n| --- | --- |\n");
    out.push_str(&format!(
        "| Active Power Inlet | {} |\n",
        escape_md_cell(bat.active_power_inlet.as_deref().unwrap_or("—"))
    ));
    out.push_str(&format!(
        "| USB-C Negotiated Contract | {} |\n",
        escape_md_cell(bat.usb_c_contract_summary.as_deref().unwrap_or("—"))
    ));
    out.push_str(&format!(
        "| Factory / Configured Barrel Adapter Limit | {} / {} |\n",
        fmt_watts(bat.factory_adapter_watts),
        fmt_watts(bat.configured_adapter_limit_watts)
    ));
    out.push_str(&format!(
        "| Barrel ACTP Preset Writable | {} ({}) |\n",
        bat.barrel_adapter_preset_writable
            .map_or("—", |w| if w { "Yes" } else { "No" }),
        escape_md_cell(bat.barrel_adapter_preset_status.as_deref().unwrap_or("—"))
    ));
    let actp_class = match (bat.ec_actp_power_class_watts, bat.raw_actp_code) {
        (Some(w), _) => format!("{w} W"),
        (None, Some(_)) => "Unverified decode".into(),
        (None, None) => "—".into(),
    };
    out.push_str(&format!(
        "| EC ACTP Class / Fw Barrel Label (0x012E boot/policy; not live ACTP) | {actp_class} ({}) / {} |\n",
        bat.raw_actp_code
            .map_or_else(|| "—".into(), |c| format!("0x{c:02X}")),
        fmt_watts(bat.firmware_calculated_adapter_watts)
    ));
    out.push_str(&format!(
        "| Charger InputCurrent staging (0x05DE) | {} |\n",
        bat.charger_input_current_register.map_or_else(
            || "—".into(),
            |v| format!("{v} (firmware table units; not proven wall amps)")
        )
    ));
    out.push_str(&format!(
        "| EC-Requested CPU PL1 / PL2 | {} / {} |\n",
        fmt_ec_requested_power(
            bat.ec_requested_pl1_watts,
            bat.ec_requested_pl1_raw,
            bat.ec_requested_pl1_status
        ),
        fmt_ec_requested_power(
            bat.ec_requested_pl2_watts,
            bat.ec_requested_pl2_raw,
            bat.ec_requested_pl2_status
        )
    ));
    out.push_str(&format!(
        "| Platform PECI staging 0x08C2 / 0x08C4 / 0x08C6 (requested by EC) | {} / {} / {} |\n",
        fmt_peci_staging(bat.platform_peci_limit_08c2_raw),
        fmt_peci_staging(bat.platform_peci_limit_08c4_raw),
        fmt_peci_staging(bat.platform_peci_limit_08c6_raw)
    ));
    out.push_str(&format!(
        "| Hybrid PECI staging 0x05A4 (requested by EC) | {} |\n",
        fmt_peci_staging(bat.hybrid_peci_limit_05a4_raw)
    ));
    let host_65c = if bat.host_msr_65c_pl1_watts.is_some() || bat.host_msr_65c_pl2_watts.is_some() {
        format!(
            "{} / {} ({}; host MSR readback — not proof of EC enforcement)",
            fmt_watts(bat.host_msr_65c_pl1_watts),
            fmt_watts(bat.host_msr_65c_pl2_watts),
            bat.host_msr_65c_locked
                .map_or("—", |l| if l { "Locked" } else { "Unlocked" })
        )
    } else {
        "— (unread)".into()
    };
    out.push_str(&format!(
        "| Host MSR 0x65C PLATFORM PL1 / PL2 | {host_65c} |\n"
    ));
    let hybrid_supp = match bat.hybrid_power_throttled {
        Some(ht) => {
            let mut s = if ht {
                "Throttle active".to_string()
            } else {
                "Inactive".to_string()
            };
            if let Some(ma) = bat.battery_current_ma {
                if ma < -50 {
                    s.push_str("; battery discharging (supplement)");
                } else if ma > 50 {
                    s.push_str("; battery charging");
                }
            }
            s
        }
        None => "—".into(),
    };
    out.push_str(&format!(
        "| Hybrid-Power / Battery Supplementation | {} |\n",
        escape_md_cell(&hybrid_supp)
    ));
    out.push_str(&format!(
        "| Charge Limit | {} |\n",
        bat.battery_charge_limit_percent
            .map_or_else(|| "—".into(), |c| format!("{c}%"))
    ));
    if let Some(pw) = bat.battery_power_watts {
        out.push_str(&format!("| Battery Power | {pw:.1} W |\n"));
    }
    if let Some(cal) = &bat.calibration_state {
        let mask_suffix = bat
            .calibration_function_mask
            .map_or_else(String::new, |m| format!(" (uFunctionList 0x{m:02X})"));
        out.push_str(&format!(
            "| Battery Calibration | {}{mask_suffix} |\n",
            escape_md_cell(cal)
        ));
    }
    out.push_str(&format!(
        "| Design / Full Charge / Health | {} / {} / {} |\n",
        bat.design_capacity_mwh
            .map_or_else(|| "—".into(), |d| format!("{:.2} Wh", d as f64 / 1000.0)),
        bat.full_charge_capacity_mwh
            .map_or_else(|| "—".into(), |f| format!("{:.2} Wh", f as f64 / 1000.0)),
        bat.battery_health_percent
            .map_or_else(|| "—".into(), |h| format!("{h:.1}%"))
    ));
    out.push_str(&format!(
        "| Battery Temp / Voltage / Current | {} / {} / {} |\n",
        bat.battery_temperature_c
            .map_or_else(|| "—".into(), |t| format!("{t:.1} °C")),
        bat.battery_voltage_mv
            .map_or_else(|| "—".into(), |v| format!("{:.3} V", v as f64 / 1000.0)),
        bat.battery_current_ma
            .map_or_else(|| "—".into(), |a| format!("{:.2} A", a as f64 / 1000.0))
    ));
    let cells_text = if bat.cell_voltages_mv.is_empty() {
        "—".into()
    } else {
        bat.cell_voltages_mv
            .iter()
            .map(|c| format!("{:.3} V", *c as f64 / 1000.0))
            .collect::<Vec<_>>()
            .join(", ")
    };
    out.push_str(&format!(
        "| Cell Voltages / Max Diff / Cycle Count | {cells_text} ({}) / {} |\n\n",
        bat.cell_voltage_difference_mv
            .map_or_else(|| "—".into(), |d| format!("{d} mV")),
        bat.cycle_count
            .map_or_else(|| "—".into(), |c| c.to_string())
    ));

    // Lighting & Embedded Controller
    let lec = &report.lighting_ec;
    out.push_str("### Lighting & Embedded Controller\n\n| Field | Value |\n| --- | --- |\n");
    out.push_str(&format!(
        "| EC Chip / Firmware / Access | {} / {} / {} |\n",
        escape_md_cell(lec.ec_chip_id.as_deref().unwrap_or("—")),
        escape_md_cell(lec.ec_firmware_version.as_deref().unwrap_or("—")),
        escape_md_cell(lec.ec_access_mechanism.as_deref().unwrap_or("—"))
    ));
    out.push_str(&format!(
        "| UMAS Flag (Read-Only) | {} |\n",
        lec.umas_flag.map_or("—", |u| if u { "1" } else { "0" })
    ));
    out.push_str(&format!(
        "| Lighting Devices | {} |\n",
        if lec.lighting_devices.is_empty() {
            "—".into()
        } else {
            escape_md_cell(&lec.lighting_devices.join(", "))
        }
    ));
    out.push_str(&format!(
        "| EC HID / Configured Brightness / Timeout | {} / {} / {} |\n",
        lec.ec_reported_brightness
            .map_or_else(|| "—".into(), |b| format!("{b}%")),
        lec.configured_rgb_brightness
            .map_or_else(|| "—".into(), |b| format!("{b}%")),
        lec.backlight_timeout_seconds.map_or_else(
            || "—".into(),
            |t| if t == 0 {
                "Always On".into()
            } else {
                format!("{t} s")
            }
        )
    ));
    if let Some(step) = lec.ec_brightness_step {
        out.push_str(&format!(
            "| EC Step / PWM / Active / Countdown | {step} / 4, {}, {}, {} |\n",
            lec.ec_pwm_brightness
                .map_or_else(|| "—".into(), |p| format!("{p}%")),
            lec.ec_backlight_active
                .map_or("—", |a| if a { "On" } else { "Off" }),
            lec.ec_remaining_countdown_seconds
                .map_or_else(|| "—".into(), |cd| format!("{cd} s"))
        ));
    }
    out.push_str(&format!(
        "| Timeout Owner | {} |\n",
        escape_md_cell(lec.backlight_timeout_owner.as_deref().unwrap_or("—"))
    ));
    out.push_str(&format!(
        "| EC Backlight Timeout | {} |\n",
        lec.ec_timeout_seconds.map_or_else(
            || "Unavailable".into(),
            |t| if t == 0 {
                "Always On".into()
            } else {
                format!("{t} s")
            }
        )
    ));
    out.push_str(&format!(
        "| Brightness Sync Status | {} |\n\n",
        escape_md_cell(lec.brightness_sync_status.as_deref().unwrap_or("—"))
    ));

    // Capabilities
    out.push_str(
        "### Interfaces & Capabilities\n\n| Interface | Status | Details |\n| --- | --- | --- |\n",
    );
    for c in &report.capabilities {
        let label = format_capability_label(&c.key);
        let details = c
            .details
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(escape_md_cell)
            .unwrap_or_else(|| "—".into());
        out.push_str(&format!("| {label} | {:?} | {details} |\n", c.status));
    }

    // Initialization Failures & Errors
    out.push_str("\n### Initialization Failures & Errors\n\n");
    if report.failures.is_empty() {
        out.push_str("None reported.\n");
    } else {
        for f in &report.failures {
            out.push_str(&format!("- {f}\n"));
        }
    }
    if !report.runtime_warnings.is_empty() {
        out.push_str("\n### Runtime Warnings\n\n");
        for w in &report.runtime_warnings {
            out.push_str(&format!("- {w}\n"));
        }
    }
    out.push_str(&format!("\n_Generated: {}_\n", report.generated_at_utc));
    sanitize_default(&out)
}

/// PII-redacted plain-text export.
pub fn format_diagnostics_text(report: &HardwareDiagnosticsReport) -> String {
    let mut out = String::new();
    out.push_str("PreySense Hardware Diagnostics\n");
    out.push_str("==============================\n");
    out.push_str(&format!(
        "Version: {} ({})\n",
        report.preysense_version, report.commit_revision
    ));
    out.push_str(&format!(
        "System: {} {} (Board: {})\n",
        report.manufacturer, report.model, report.motherboard
    ));
    out.push_str(&format!(
        "BIOS / EC: {} / {}\n",
        report.bios_version, report.ec_firmware_version
    ));
    out.push_str(&format!("OS: {}\n", report.windows_version));
    out.push_str(&format!("CPU: {}\n", report.cpu_model));
    out.push_str(&format!("GPU: {}\n", report.gpu_models.join(", ")));
    out.push_str(&format!("Driver: {}\n", report.driver_status));
    out.push_str(&format!(
        "Mode / Power: {} / {}\n",
        report.active_performance_mode, report.power_source
    ));
    out.push_str(&format!(
        "Telemetry Backend: {}\n",
        report.telemetry_backend.as_deref().unwrap_or("—")
    ));
    out.push_str(&format!(
        "EC Compatibility Profile: {}\n\n",
        report.ec_compatibility_profile.as_deref().unwrap_or("—")
    ));

    out.push_str("[CPU & Power Limits]\n");
    out.push_str(&format!(
        "  PL1/PL2/Tau: {} / {} / {}\n",
        fmt_watts(report.cpu_power.configured_pl1_watts),
        fmt_watts(report.cpu_power.configured_pl2_watts),
        report
            .cpu_power
            .configured_tau_seconds
            .map_or_else(|| "—".into(), |t| format!("{t} s"))
    ));
    out.push_str(&format!(
        "  EC-Requested PL1/PL2: {} / {}\n",
        fmt_ec_requested_power(
            report.cpu_power.ec_requested_pl1_watts,
            report.cpu_power.ec_requested_pl1_raw,
            report.cpu_power.ec_requested_pl1_status
        ),
        fmt_ec_requested_power(
            report.cpu_power.ec_requested_pl2_watts,
            report.cpu_power.ec_requested_pl2_raw,
            report.cpu_power.ec_requested_pl2_status
        )
    ));
    out.push_str(&format!(
        "  Interfaces: {}\n\n",
        report.cpu_power.available_interfaces
    ));

    out.push_str("[GPU & Display]\n");
    out.push_str(&format!(
        "  DDS / BIOS MUX: {} / {}\n",
        report.gpu_display.dds_capability, report.gpu_display.bios_mux_capability
    ));
    out.push_str(&format!(
        "  Power Range: {}\n\n",
        report
            .gpu_display
            .gpu_power_range
            .as_deref()
            .or(report.gpu_display.gpu_power_range_status.as_deref())
            .unwrap_or("Unavailable")
    ));

    out.push_str("[Fans & Thermal]\n");
    out.push_str(&format!(
        "  Backend: {}\n",
        report
            .fans_thermal
            .fan_control_backend
            .as_deref()
            .unwrap_or("—")
    ));
    if let Some(macan) = &report.fans_thermal.macan_live_table {
        out.push_str(&format!("  Macan Live Table: {macan}\n"));
    }
    out.push_str(&format!(
        "  RPM (CPU/GPU): {} / {}\n\n",
        fmt_rpm(report.fans_thermal.current_cpu_rpm),
        fmt_rpm(report.fans_thermal.current_gpu_rpm)
    ));

    out.push_str("[Battery & AC Adapter]\n");
    out.push_str(&format!(
        "  Inlet: {}\n",
        report
            .battery_ac
            .active_power_inlet
            .as_deref()
            .unwrap_or("—")
    ));
    out.push_str(&format!(
        "  ACTP Status: {}\n",
        report
            .battery_ac
            .barrel_adapter_preset_status
            .as_deref()
            .unwrap_or("—")
    ));
    out.push_str(&format!(
        "  Charge Limit: {}\n\n",
        report
            .battery_ac
            .battery_charge_limit_percent
            .map_or_else(|| "—".into(), |c| format!("{c}%"))
    ));

    out.push_str("[Lighting & EC]\n");
    out.push_str(&format!(
        "  EC Chip / FW: {} / {}\n\n",
        report.lighting_ec.ec_chip_id.as_deref().unwrap_or("—"),
        report
            .lighting_ec
            .ec_firmware_version
            .as_deref()
            .unwrap_or("—")
    ));

    out.push_str("[Capabilities]\n");
    for c in &report.capabilities {
        let details = c
            .details
            .as_deref()
            .map(|d| format!(" ({d})"))
            .unwrap_or_default();
        out.push_str(&format!(
            "  {}: {:?}{details}\n",
            format_capability_label(&c.key),
            c.status
        ));
    }

    if !report.failures.is_empty() {
        out.push_str("\n[Failures]\n");
        for f in &report.failures {
            out.push_str(&format!("  - {f}\n"));
        }
    }
    if !report.runtime_warnings.is_empty() {
        out.push_str("\n[Runtime Warnings]\n");
        for w in &report.runtime_warnings {
            out.push_str(&format!("  - {w}\n"));
        }
    }
    out.push_str(&format!("\nGenerated: {}\n", report.generated_at_utc));
    sanitize_default(&out)
}

/// PII-redacted JSON export using `serde_json`.
pub fn format_diagnostics_json(report: &HardwareDiagnosticsReport) -> Result<String, String> {
    let caps: Vec<Value> = report
        .capabilities
        .iter()
        .map(|c| {
            json!({
                "key": c.key,
                "label": format_capability_label(&c.key),
                "status": format!("{:?}", c.status),
                "runtimeState": format!("{:?}", c.status.to_runtime_state()),
                "details": c.details,
            })
        })
        .collect();
    let factory_limits: Vec<Value> = report
        .cpu_power
        .factory_mode_limits
        .iter()
        .map(|m| {
            let mut obj = json!({
                "mode": m.mode,
                "pl1Watts": m.pl1_watts,
                "pl2Watts": m.pl2_watts,
                "gpuWatts": m.gpu_watts,
            });
            if let Some(map) = obj.as_object_mut() {
                if let Some(tcc) = m.tcc_offset_celsius {
                    map.insert("tccOffsetCelsius".to_owned(), json!(tcc));
                }
                if let Some(prochot) = m.prochot_celsius {
                    map.insert("prochotCelsius".to_owned(), json!(prochot));
                }
                if let Some(raw_pl1) = m.raw_pl1_watts {
                    map.insert("rawPl1Watts".to_owned(), json!(raw_pl1));
                }
                if let Some(raw_pl2) = m.raw_pl2_watts {
                    map.insert("rawPl2Watts".to_owned(), json!(raw_pl2));
                }
                if let Some(ref src) = m.policy_source {
                    map.insert("policySource".to_owned(), json!(src));
                }
            }
            obj
        })
        .collect();
    let mut cpu_power = json!({
        "configuredPl1Watts": report.cpu_power.configured_pl1_watts,
        "configuredPl2Watts": report.cpu_power.configured_pl2_watts,
        "configuredTauSeconds": report.cpu_power.configured_tau_seconds,
        "ecRequestedPl1Watts": report.cpu_power.ec_requested_pl1_watts,
        "ecRequestedPl2Watts": report.cpu_power.ec_requested_pl2_watts,
        "ecRequestedPl1Raw": report.cpu_power.ec_requested_pl1_raw,
        "ecRequestedPl2Raw": report.cpu_power.ec_requested_pl2_raw,
        "ecRequestedPl1Status": format!("{:?}", report.cpu_power.ec_requested_pl1_status),
        "ecRequestedPl2Status": format!("{:?}", report.cpu_power.ec_requested_pl2_status),
        "msrPl1Watts": report.cpu_power.msr_pl1_watts,
        "msrPl2Watts": report.cpu_power.msr_pl2_watts,
        "msrTauSeconds": report.cpu_power.msr_tau_seconds,
        "msrPl1Enabled": report.cpu_power.msr_pl1_enabled,
        "msrPl2Enabled": report.cpu_power.msr_pl2_enabled,
        "msrLocked": report.cpu_power.msr_locked,
        "mmioPl1Watts": report.cpu_power.mmio_pl1_watts,
        "mmioPl2Watts": report.cpu_power.mmio_pl2_watts,
        "mmioTauSeconds": report.cpu_power.mmio_tau_seconds,
        "mmioPl1Enabled": report.cpu_power.mmio_pl1_enabled,
        "mmioPl2Enabled": report.cpu_power.mmio_pl2_enabled,
        "mmioLocked": report.cpu_power.mmio_locked,
        "cpuBoostPolicy": report.cpu_power.cpu_boost_policy,
        "softwarePl1Range": report.cpu_power.software_pl1_range,
        "softwarePl2Range": report.cpu_power.software_pl2_range,
        "softwareTauRange": report.cpu_power.software_tau_range,
        "factoryModeLimits": factory_limits,
        "factoryModeTauSeconds": report.cpu_power.factory_mode_tau_seconds.iter().map(|(m, t)| json!({"mode": m, "tauSeconds": t})).collect::<Vec<_>>(),
        "factoryModeLimitSource": report.cpu_power.factory_mode_limit_source,
        "dttApatDiagnostics": report.cpu_power.dtt_apat_diagnostics.as_ref().map(|a| json!({
            "ipfsvcRunning": a.ipfsvc_running,
            "dptftcsRunning": a.dptftcs_running,
            "ipfsvcVersion": a.ipfsvc_version,
            "dptftcsVersion": a.dptftcs_version,
            "dataVaultRevision": a.datavault_revision,
            "matchedPrefix": a.matched_prefix,
            "fileBytes": a.file_bytes,
            "fileFingerprint": a.file_fingerprint,
            "fallbackReason": a.fallback_reason,
            "matchedModes": a.matched_modes,
        })),
        "availableInterfaces": report.cpu_power.available_interfaces,
    });
    if let Some(obj) = cpu_power.as_object_mut() {
        obj.insert("msrStatus".to_owned(), json!(report.cpu_power.msr_status));
        obj.insert("mmioStatus".to_owned(), json!(report.cpu_power.mmio_status));
        obj.insert(
            "prochotTjMaxCelsius".to_owned(),
            json!(report.cpu_power.prochot_tj_max_celsius),
        );
        obj.insert(
            "prochotEffectiveCelsius".to_owned(),
            json!(report.cpu_power.prochot_effective_celsius),
        );
        obj.insert(
            "prochotFactoryCelsius".to_owned(),
            json!(report.cpu_power.prochot_factory_celsius),
        );
        obj.insert(
            "prochotTccOffsetCelsius".to_owned(),
            json!(report.cpu_power.prochot_tcc_offset_celsius),
        );
        obj.insert(
            "prochotLocked".to_owned(),
            json!(report.cpu_power.prochot_locked),
        );
        obj.insert(
            "prochotWritable".to_owned(),
            json!(report.cpu_power.prochot_writable),
        );
        obj.insert(
            "cpuPCoreBaseMhz".to_owned(),
            json!(report.cpu_power.cpu_p_core_base_mhz),
        );
        obj.insert(
            "cpuPCoreTurboMhz".to_owned(),
            json!(report.cpu_power.cpu_p_core_turbo_mhz),
        );
        obj.insert(
            "cpuECoreBaseMhz".to_owned(),
            json!(report.cpu_power.cpu_e_core_base_mhz),
        );
        obj.insert(
            "cpuECoreTurboMhz".to_owned(),
            json!(report.cpu_power.cpu_e_core_turbo_mhz),
        );
        obj.insert(
            "intelEpoConfigValid".to_owned(),
            json!(report.cpu_power.intel_epo_config_valid),
        );
        obj.insert(
            "intelEpoStatus".to_owned(),
            json!(report.cpu_power.intel_epo_status),
        );
    }
    let gpu_display = json!({
        "currentGpuMode": report.gpu_display.current_gpu_mode,
        "availableModes": report.gpu_display.available_modes,
        "gpuPowerRange": report.gpu_display.gpu_power_range,
        "gpuPowerRangeStatus": report.gpu_display.gpu_power_range_status,
        "dgpuPowerState": report.gpu_display.dgpu_power_state,
        "nvapiHotspotCelsius": report.gpu_display.nvapi_hotspot_celsius,
        "nvapiMemoryCelsius": report.gpu_display.nvapi_memory_celsius,
        "factoryGpuPowerLimitWatts": report.gpu_display.factory_gpu_power_limit_watts,
        "configuredGpuPowerLimitWatts": report.gpu_display.configured_gpu_power_limit_watts,
        "enforcedGpuPowerLimitWatts": report.gpu_display.enforced_gpu_power_limit_watts,
        "vbiosDefaultPowerLimitWatts": report.gpu_display.vbios_default_power_limit_watts,
        "vbiosVersion": report.gpu_display.vbios_version,
        "ddsCapability": report.gpu_display.dds_capability,
        "biosMuxCapability": report.gpu_display.bios_mux_capability,
        "ecVgafDgpuActive": report.gpu_display.ec_vgaf_dgpu_active,
        "displayPanel": report.gpu_display.display_panel,
        "currentRefreshRate": report.gpu_display.current_refresh_rate,
        "supportedRefreshRates": report.gpu_display.supported_refresh_rates,
    });
    let fans_thermal = json!({
        "fanControlBackend": report.fans_thermal.fan_control_backend,
        "configuredFanBackend": report.fans_thermal.configured_fan_backend,
        "factoryReferenceSource": report.fans_thermal.factory_reference_source,
        "coolingVariant": report.fans_thermal.cooling_variant,
        "coolingVariantBit": report.fans_thermal.cooling_variant_bit,
        "coolingVariantSource": format!("{:?}", report.fans_thermal.cooling_variant_source),
        "coolingVariantRawDetails": report.fans_thermal.cooling_variant_raw_details,
        "factoryMaxCpuRpm": report.fans_thermal.factory_max_cpu_rpm,
        "factoryMaxGpuRpm": report.fans_thermal.factory_max_gpu_rpm,
        "measuredMaxCpuRpm": report.fans_thermal.measured_max_cpu_rpm,
        "measuredMaxGpuRpm": report.fans_thermal.measured_max_gpu_rpm,
        "activeFanStage": report.fans_thermal.active_fan_stage,
        "currentCpuRpm": report.fans_thermal.current_cpu_rpm,
        "currentGpuRpm": report.fans_thermal.current_gpu_rpm,
        "stageTargetCpuRpm": report.fans_thermal.stage_target_cpu_rpm,
        "stageTargetGpuRpm": report.fans_thermal.stage_target_gpu_rpm,
        "requestedCpuRpm": report.fans_thermal.requested_cpu_rpm,
        "requestedGpuRpm": report.fans_thermal.requested_gpu_rpm,
        "supportedFanModes": report.fans_thermal.supported_fan_modes,
        "coolBoostStatus": report.fans_thermal.cool_boost_status,
        "liveTableSourceStatus": report.fans_thermal.live_table_source_status,
        "nativeFanControlStatus": report.fans_thermal.native_fan_control_status,
        "macanLiveTable": report.fans_thermal.macan_live_table,
        "verifiedTemperaturesSummary": report.fans_thermal.verified_temperatures_summary,
        "verifiedCpuTemperatureC": report.fans_thermal.verified_cpu_temperature_c,
        "verifiedGpuTemperatureC": report.fans_thermal.verified_gpu_temperature_c,
        "telemetryBackend": report.fans_thermal.telemetry_backend,
    });
    let battery_ac = json!({
        "factoryAdapterWatts": report.battery_ac.factory_adapter_watts,
        "configuredAdapterLimitWatts": report.battery_ac.configured_adapter_limit_watts,
        "rawActpCode": report.battery_ac.raw_actp_code.map(|c| format!("0x{c:02X}")),
        "ecActpPowerClassWatts": report.battery_ac.ec_actp_power_class_watts,
        "firmwareCalculatedAdapterWatts": report.battery_ac.firmware_calculated_adapter_watts,
        "chargerInputCurrentRegister": report.battery_ac.charger_input_current_register,
        "platformPeciLimit08C2Raw": report.battery_ac.platform_peci_limit_08c2_raw,
        "platformPeciLimit08C4Raw": report.battery_ac.platform_peci_limit_08c4_raw,
        "platformPeciLimit08C6Raw": report.battery_ac.platform_peci_limit_08c6_raw,
        "hybridPeciLimit05A4Raw": report.battery_ac.hybrid_peci_limit_05a4_raw,
        "hostMsr65cPl1Watts": report.battery_ac.host_msr_65c_pl1_watts,
        "hostMsr65cPl2Watts": report.battery_ac.host_msr_65c_pl2_watts,
        "hostMsr65cLocked": report.battery_ac.host_msr_65c_locked,
        "hybridPowerThrottled": report.battery_ac.hybrid_power_throttled,
        "batteryChargeLimitPercent": report.battery_ac.battery_charge_limit_percent,
        "designCapacityMwh": report.battery_ac.design_capacity_mwh,
        "fullChargeCapacityMwh": report.battery_ac.full_charge_capacity_mwh,
        "batteryHealthPercent": report.battery_ac.battery_health_percent,
        "batteryTemperatureC": report.battery_ac.battery_temperature_c,
        "batteryVoltageMv": report.battery_ac.battery_voltage_mv,
        "batteryCurrentMa": report.battery_ac.battery_current_ma,
        "cellVoltagesMv": report.battery_ac.cell_voltages_mv,
        "cellVoltageDifferenceMv": report.battery_ac.cell_voltage_difference_mv,
        "cycleCount": report.battery_ac.cycle_count,
        "activePowerInlet": report.battery_ac.active_power_inlet,
        "usbCContractSummary": report.battery_ac.usb_c_contract_summary,
        "barrelAdapterPresetWritable": report.battery_ac.barrel_adapter_preset_writable,
        "barrelAdapterPresetStatus": report.battery_ac.barrel_adapter_preset_status,
        "batteryPowerWatts": report.battery_ac.battery_power_watts,
        "calibrationState": report.battery_ac.calibration_state,
        "calibrationFunctionMask": report.battery_ac.calibration_function_mask.map(|m| format!("0x{m:02X}")),
    });
    let lighting_ec = json!({
        "ecChipId": report.lighting_ec.ec_chip_id,
        "ecFirmwareVersion": report.lighting_ec.ec_firmware_version,
        "ecAccessMechanism": report.lighting_ec.ec_access_mechanism,
        "umasFlag": report.lighting_ec.umas_flag,
        "lightingDevices": report.lighting_ec.lighting_devices,
        "supportedTransports": report.lighting_ec.supported_transports,
        "ecReportedBrightness": report.lighting_ec.ec_reported_brightness,
        "configuredRgbBrightness": report.lighting_ec.configured_rgb_brightness,
        "brightnessSourceLabel": report.lighting_ec.brightness_source_label,
        "backlightTimeoutSeconds": report.lighting_ec.backlight_timeout_seconds,
        "brightnessSyncStatus": report.lighting_ec.brightness_sync_status,
        "ecBrightnessStep": report.lighting_ec.ec_brightness_step,
        "ecPwmBrightness": report.lighting_ec.ec_pwm_brightness,
        "ecBacklightEnabled": report.lighting_ec.ec_backlight_enabled,
        "ecBacklightActive": report.lighting_ec.ec_backlight_active,
        "ecTimeoutSeconds": report.lighting_ec.ec_timeout_seconds,
        "ecRemainingCountdownSeconds": report.lighting_ec.ec_remaining_countdown_seconds,
        "ecWakeReloadFlag": report.lighting_ec.ec_wake_reload_flag,
        "backlightTimeoutOwner": report.lighting_ec.backlight_timeout_owner,
        "ecCompatibilityProfile": report.lighting_ec.ec_compatibility_profile,
    });
    let val = json!({
        "manufacturer": report.manufacturer,
        "model": report.model,
        "biosVersion": report.bios_version,
        "motherboard": report.motherboard,
        "ecFirmwareVersion": report.ec_firmware_version,
        "windowsVersion": report.windows_version,
        "preysenseVersion": report.preysense_version,
        "commitRevision": report.commit_revision,
        "cpuModel": report.cpu_model,
        "gpuModels": report.gpu_models,
        "driverStatus": report.driver_status,
        "activePerformanceMode": report.active_performance_mode,
        "powerSource": report.power_source,
        "supportedPerformanceModes": report.supported_performance_modes,
        "telemetryBackend": report.telemetry_backend,
        "ecCompatibilityProfile": report.ec_compatibility_profile,
        "generatedAtUtc": report.generated_at_utc,
        "capabilities": caps,
        "runtimeWarnings": report.runtime_warnings,
        "failures": report.failures,
        "cpuPower": cpu_power,
        "gpuDisplay": gpu_display,
        "fansThermal": fans_thermal,
        "batteryAc": battery_ac,
        "lightingEc": lighting_ec,
    });
    let mut sanitized = val;
    let sanitizer = sanitizer::ResolvedSanitizer::from_env();
    sanitize_json_strings(&mut sanitized, &sanitizer);
    serde_json::to_string_pretty(&sanitized).map_err(|e| e.to_string())
}

fn sanitize_json_strings(value: &mut Value, sanitizer: &sanitizer::ResolvedSanitizer) {
    match value {
        Value::String(s) => *s = sanitizer.sanitize(s),
        Value::Array(items) => {
            for item in items {
                sanitize_json_strings(item, sanitizer);
            }
        }
        Value::Object(map) => {
            for (_, v) in map.iter_mut() {
                sanitize_json_strings(v, sanitizer);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    struct FakeProbe {
        nvidia_d: Option<u32>,
    }

    impl HardwareDiagnosticsProbe for FakeProbe {
        fn manufacturer(&self) -> String {
            "Acer".into()
        }
        fn model(&self) -> String {
            "Predator PHN16S-71".into()
        }
        fn bios_version(&self) -> String {
            "V1.10".into()
        }
        fn motherboard(&self) -> String {
            "FTYPE_ARX".into()
        }
        fn ec_firmware_version(&self) -> String {
            "1.08".into()
        }
        fn windows_version(&self) -> String {
            "Windows 11".into()
        }
        fn app_version(&self) -> String {
            "3.4.8.5".into()
        }
        fn cpu_model(&self) -> String {
            "Intel Core Ultra 9 275HX".into()
        }
        fn gpu_models(&self) -> Vec<String> {
            vec!["Intel Graphics".into(), "RTX 5070 Ti".into()]
        }
        fn driver_status(&self) -> (bool, String, Option<String>) {
            (true, "Running".into(), None)
        }
        fn has_gaming_wmi(&self) -> Option<bool> {
            Some(true)
        }
        fn has_battery_wmi(&self) -> Option<bool> {
            Some(true)
        }
        fn has_nvidia_adapter(&self) -> bool {
            true
        }
        fn nvidia_d_state(&self) -> Option<u32> {
            self.nvidia_d
        }
        fn configured_battery_limit_percent(&self) -> i32 {
            80
        }
        fn battery_health_mwh(&self) -> (Option<i32>, Option<i32>, Option<i32>) {
            (Some(90_000), Some(85_500), Some(42))
        }
        fn recent_errors(&self) -> Vec<String> {
            vec!["[WRN] Slow EC read".into(), "Missing descriptor".into()]
        }
    }

    struct MacanProbe;

    impl HardwareDiagnosticsProbe for MacanProbe {
        fn manufacturer(&self) -> String {
            "Acer".into()
        }
        fn model(&self) -> String {
            "Predator PHN16-73".into()
        }
        fn bios_version(&self) -> String {
            "V1.28".into()
        }
        fn motherboard(&self) -> String {
            "Macan_ARX".into()
        }
        fn ec_firmware_version(&self) -> String {
            "1.08".into()
        }
        fn windows_version(&self) -> String {
            "Windows 11".into()
        }
        fn app_version(&self) -> String {
            "3.4.8.5".into()
        }
        fn cpu_model(&self) -> String {
            "Intel Core Ultra 9 275HX".into()
        }
        fn gpu_models(&self) -> Vec<String> {
            vec!["RTX 5080".into()]
        }
        fn driver_status(&self) -> (bool, String, Option<String>) {
            (true, "Initialized".into(), None)
        }
        fn has_gaming_wmi(&self) -> Option<bool> {
            Some(true)
        }
        fn has_battery_wmi(&self) -> Option<bool> {
            Some(true)
        }
        fn has_nvidia_adapter(&self) -> bool {
            true
        }
        fn nvidia_d_state(&self) -> Option<u32> {
            Some(1)
        }
        fn configured_battery_limit_percent(&self) -> i32 {
            80
        }
        fn battery_health_mwh(&self) -> (Option<i32>, Option<i32>, Option<i32>) {
            (Some(90_000), Some(88_200), Some(5))
        }
        fn recent_errors(&self) -> Vec<String> {
            Vec::new()
        }
        fn ec_diagnostics(&self, _model: &str) -> EcDiagnosticsSnapshot {
            EcDiagnosticsSnapshot {
                raw_actp_code: Some(0x09),
                battery_cell_voltages_mv: vec![4100, 4125, 4110, 4105],
                ..Default::default()
            }
        }
        fn read_macan_fan_table(&self) -> Option<String> {
            Some(
                "Factory bytes match (FANM 1, selector 0x00, cooling group 0, loaded slot 1)."
                    .into(),
            )
        }
    }

    #[derive(Default)]
    struct MapMem(HashMap<u64, u8>);
    impl PhysicalMemoryByteAccess for MapMem {
        fn read_physical_byte(&self, address: u64) -> Option<u8> {
            self.0.get(&address).copied()
        }
    }

    #[test]
    fn separates_warnings_from_failures_and_respects_sleeping_dgpu() {
        let report = collect_diagnostics(
            &FakeProbe { nvidia_d: Some(4) },
            &DiagnosticHardwareContext::default(),
        );
        assert_eq!(report.runtime_warnings.len(), 1);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.battery_ac.battery_health_percent, Some(95.0));
        assert_eq!(report.capabilities.len(), 8);
        let gpu_cap = report
            .capabilities
            .iter()
            .find(|c| c.key == "gpu_power_limit")
            .unwrap();
        assert_eq!(gpu_cap.status, DiagnosticCapabilityStatus::Unavailable);
        assert!(format_diagnostics_markdown(&report).contains("PHN16S-71"));

        let base = RpmWindowSummary::summarize(&[2400, 2410, 2420, 2415, 2405]);
        let mod_w = RpmWindowSummary::summarize(&[2650, 2660, 2655, 2670, 2665]);
        let rest = RpmWindowSummary::summarize(&[2410, 2415, 2420, 2405, 2412]);
        assert!(RpmWindowSummary::has_repeatable_rise(base, mod_w, rest));
        assert!(!RpmWindowSummary::has_repeatable_rise(base, base, rest));
    }

    #[test]
    fn evaluates_all_eight_capabilities_and_macan_readonly_actp() {
        let driver_ready = DriverInfo {
            is_initialized: true,
            service_running: true,
            status: "ready".into(),
            error: None,
        };
        let driver_down = DriverInfo {
            is_initialized: false,
            service_running: false,
            status: "stopped".into(),
            error: Some("Service missing".into()),
        };

        let mock_ctx = DiagnosticHardwareContext {
            is_mock_hardware: true,
            ..Default::default()
        };
        assert_eq!(
            evaluate_embedded_controller(Some(true), &mock_ctx).status,
            DiagnosticCapabilityStatus::Unknown
        );
        assert_eq!(
            evaluate_battery_charge_limit(Some(true), 80, &mock_ctx).status,
            DiagnosticCapabilityStatus::Unknown
        );

        let full_ctx = DiagnosticHardwareContext {
            is_hardware_tuning_enabled: Some(true),
            is_mode_gpu_power_tuning_available: Some(true),
            gpu_power_cap_summary: Some("50-115 W".into()),
            is_adapter_power_limit_available: Some(true),
            fan_control_details_summary: Some("Native EC".into()),
            keyboard_lighting_capability_state: Some(CapabilitySupportState::Supported),
            lighting_device_summaries: vec!["Sunrex RGB".into()],
            is_dds_hardware_supported: Some(true),
            is_bios_mux_hardware_supported: Some(false),
            ..Default::default()
        };
        assert_eq!(
            evaluate_cpu_boost_and_power_limits(&driver_ready, true, &full_ctx).status,
            DiagnosticCapabilityStatus::Supported
        );
        assert_eq!(
            evaluate_cpu_boost_and_power_limits(&driver_down, true, &full_ctx).status,
            DiagnosticCapabilityStatus::Unavailable
        );
        assert_eq!(
            evaluate_gpu_power_limit(true, Some(1), &full_ctx).status,
            DiagnosticCapabilityStatus::Supported
        );
        assert_eq!(
            evaluate_ac_adapter_power_limit(
                "Predator PHN16S-71",
                try_get_profile("Predator PHN16S-71"),
                &driver_ready,
                Some(&full_ctx),
            )
            .status,
            DiagnosticCapabilityStatus::Supported
        );
        // Standalone collect without context must NOT infer ACTP support from driver init alone.
        assert_eq!(
            evaluate_ac_adapter_power_limit(
                "Predator PHN16S-71",
                try_get_profile("Predator PHN16S-71"),
                &driver_ready,
                None,
            )
            .status,
            DiagnosticCapabilityStatus::Unknown
        );
        // Read-only profile (PH16-73) reports Unsupported with read-only metadata.
        let zpc_cap = evaluate_ac_adapter_power_limit(
            "Predator PH16-73",
            None,
            &driver_ready,
            Some(&full_ctx),
        );
        assert_eq!(zpc_cap.status, DiagnosticCapabilityStatus::Unsupported);
        assert!(zpc_cap.details.unwrap().contains("Read-only"));

        assert_eq!(
            evaluate_fan_control(Some(true), &full_ctx).status,
            DiagnosticCapabilityStatus::Supported
        );
        assert_eq!(
            evaluate_fan_control(Some(false), &full_ctx).status,
            DiagnosticCapabilityStatus::Unsupported
        );
        assert_eq!(
            evaluate_keyboard_lighting(&full_ctx).status,
            DiagnosticCapabilityStatus::Supported
        );
        // DDS-only with sleeping dGPU reports Unavailable.
        assert_eq!(
            evaluate_mux_dds(true, Some(3), &full_ctx).status,
            DiagnosticCapabilityStatus::Unavailable
        );
        assert_eq!(
            evaluate_mux_dds(true, Some(1), &full_ctx).status,
            DiagnosticCapabilityStatus::Supported
        );

        let macan = collect_diagnostics(&MacanProbe, &DiagnosticHardwareContext::default());
        assert_eq!(macan.battery_ac.ec_actp_power_class_watts, Some(330));
        assert_eq!(
            macan.battery_ac.barrel_adapter_preset_status.as_deref(),
            Some("Macan ACTP at XRAM 0x056D (read-only)")
        );
        assert_eq!(macan.battery_ac.cell_voltage_difference_mv, Some(25));
        assert!(macan.fans_thermal.macan_live_table.is_some());

        let md = format_diagnostics_markdown(&macan);
        assert!(md.contains("Macan factory table readback"));
        let txt = format_diagnostics_text(&macan);
        assert!(txt.contains("Macan Live Table"));
        let js = format_diagnostics_json(&macan).unwrap();
        let parsed: Value = serde_json::from_str(&js).unwrap();
        assert_eq!(parsed["batteryAc"]["ecActpPowerClassWatts"], 330);
    }

    #[test]
    fn sanitizes_pii_paths_credentials_serials_guids_and_identifiers() {
        let raw = "User Alice on MY-RIG at C:\\Users\\Alice\\AppData\\Local\\PreySense \
api_key=\"topsecret99\" --token cli_tok Authorization: Bearer abcdef1234567890 \
Serial Number: NX9876543210 GUID={12345678-1234-1234-1234-123456789abc}";
        let clean = sanitize_with_explicit(
            raw,
            Some("Alice"),
            Some("MY-RIG"),
            Some(r"C:\Users\Alice"),
            Some(r"C:\Users\Alice\AppData\Local"),
            None,
        );
        for forbidden in [
            "Alice",
            "MY-RIG",
            "topsecret99",
            "cli_tok",
            "abcdef1234567890",
            "NX9876543210",
            "12345678-1234-1234-1234-123456789abc",
        ] {
            assert!(!clean.contains(forbidden), "leaked {forbidden} in: {clean}");
        }
        assert!(clean.contains("%LOCALAPPDATA%"));
        assert!(clean.contains(REDACTED));
    }

    #[test]
    fn rejects_panther_lake_out_of_range_eram_power_and_selects_thermals() {
        // Panther Lake FPACE_PTB raw BE words: 0x3002 (1536.25 -> 1536.2 W) and 0x8002 (4096.25 -> 4096.2 W).
        assert_eq!(
            try_decode_eram_power_watts(Some(0x3002)),
            (EramPowerReadingStatus::OutOfRange, None)
        );
        assert_eq!(
            try_decode_eram_power_watts(Some(0x8002)),
            (EramPowerReadingStatus::OutOfRange, None)
        );
        assert_eq!(
            try_decode_eram_power_watts(Some(0x0010)),
            (EramPowerReadingStatus::OutOfRange, None) // 2.0 W < 5.0 W
        );
        assert_eq!(
            try_decode_eram_power_watts(Some(0x0280)),
            (EramPowerReadingStatus::Valid, Some(80.0))
        );
        assert_eq!(
            try_decode_eram_power_watts(None),
            (EramPowerReadingStatus::Unavailable, None)
        );

        let ec_sleep = EcThermalTelemetry {
            cpu_temp_c: Some(58),
            gpu_temp_c: Some(61),
            cpu_rpm: Some(2500),
            gpu_rpm: None,
            fan_stage: Some(3),
            dgpu_active: false,
        };
        assert_eq!(
            prefer_cpu_temperature(Some(&ec_sleep), None, Some(|| Some(60))),
            Some(58)
        );
        assert_eq!(
            prefer_cpu_temperature(Some(&ec_sleep), Some(65), Some(|| Some(60))),
            Some(65)
        );
        // Sleeping dGPU must NOT return EC GTMP.
        assert_eq!(prefer_gpu_temperature(None, Some(&ec_sleep)), None);
        assert_eq!(
            try_select_qualified_ec_gpu_temperature(true, true, Some(&ec_sleep)),
            None
        );
        let mut wmi_called = false;
        let rpm_sel = prefer_fan_rpms(Some(&ec_sleep), true, true, |need_cpu, need_gpu| {
            wmi_called = true;
            assert!(!need_cpu && need_gpu);
            (None, Some(2600))
        });
        assert!(wmi_called && rpm_sel.used_ec && rpm_sel.used_wmi);
        assert_eq!((rpm_sel.cpu, rpm_sel.gpu), (Some(2500), Some(2600)));

        // Power inlet mirror mismatch must report Unknown.
        let mismatched = assemble_power_inlet_telemetry(3, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        assert!(!mismatched.source_mirror_matches);
        assert_eq!(mismatched.inlet, PowerInletKind::Unknown);
        let pd = assemble_power_inlet_telemetry(1, 1, 0, 1, 0, 500, 400, 0, 0, 100, 0);
        assert!(pd.contract.is_valid);
        assert_eq!(pd.contract.negotiated_watts, Some(100));
        assert_eq!(
            format_inlet_label(pd.inlet, &pd.contract),
            "USB-C PD (Port 0, 100 W contract)"
        );

        // Predator ERM4 signature verification.
        let mut mem = MapMem::default();
        for (i, b) in b"Predator".iter().enumerate() {
            mem.0.insert(PHN16S71_ERAM_BASE - 0x100 + i as u64, *b);
        }
        mem.0.insert(PHN16S71_ERAM_BASE + ACTP_OFFSET, 0x08);
        assert!(try_resolve_verified_predator_eram_base(&mem, "PHN16S-71").is_some());
    }

    #[test]
    fn validates_compass_recovery_journal_and_preconditions() {
        let mut baseline = compass_factory_table_bytes(COMPASS_PERFORMANCE_SLOT as usize).unwrap();
        baseline.resize(COMPASS_SNAPSHOT_SIZE_BYTES, 0);
        let sig = FanReferenceIdentity::new("Predator PHN16-71", "V1.20", "1.05");

        let (addr, orig, prop) =
            compass_try_plan_performance_cpu_probe(&baseline, COMPASS_PERFORMANCE_MODE, 5).unwrap();
        assert_eq!(orig, 0x92);
        assert_eq!(prop, 0xC4);
        let journal = CompassRecoveryJournal {
            signature: sig.clone(),
            mode: COMPASS_PERFORMANCE_MODE,
            chip: COMPASS_CHIP_ID,
            address: addr,
            original: orig,
            proposed: prop,
            baseline_hex: actp_profiles::encode_hex_lower(&baseline),
            response_probe: false,
        };
        let encoded = journal.to_json_pretty().unwrap();
        assert!(encoded.len() <= COMPASS_MAX_JOURNAL_BYTES);
        let (parsed, decoded_base) =
            CompassRecoveryJournal::parse_and_validate(encoded.as_bytes(), &sig).unwrap();
        assert_eq!(parsed.address, addr);
        assert_eq!(decoded_base, baseline);

        // Oversized journal rejected.
        let huge = vec![b' '; COMPASS_MAX_JOURNAL_BYTES + 1];
        assert!(CompassRecoveryJournal::parse_and_validate(&huge, &sig).is_err());

        // Mismatched identity rejected.
        let wrong_sig = FanReferenceIdentity::new("Predator PHN16S-71", "V1.28", "1.08");
        assert!(
            CompassRecoveryJournal::parse_and_validate(encoded.as_bytes(), &wrong_sig).is_err()
        );

        // Temperature >= 75 C and missing AC rejected.
        let hot = CompassSample {
            on_ac: true,
            wmi_cpu_temp_c: 75,
            wmi_gpu_temp_c: 55,
            thermal: EcThermalTelemetry {
                cpu_temp_c: Some(75),
                gpu_temp_c: Some(55),
                cpu_rpm: Some(3000),
                gpu_rpm: Some(3000),
                fan_stage: Some(9),
                dgpu_active: true,
            },
        };
        assert!(compass_check_sample_safety(&hot, "baseline").is_err());
        let dc = CompassSample {
            on_ac: false,
            wmi_cpu_temp_c: 50,
            wmi_gpu_temp_c: 50,
            thermal: EcThermalTelemetry {
                cpu_temp_c: Some(50),
                gpu_temp_c: Some(50),
                cpu_rpm: Some(3000),
                gpu_rpm: Some(3000),
                fan_stage: Some(9),
                dgpu_active: true,
            },
        };
        assert!(compass_check_sample_safety(&dc, "baseline").is_err());

        // Other-controller running blocks validation with zero writes.
        struct BusyCompassTransport(FanReferenceIdentity);
        impl CompassValidationTransport for BusyCompassTransport {
            fn identity(&self) -> FanReferenceIdentity {
                self.0.clone()
            }
            fn other_controllers_running(&self) -> bool {
                true
            }
            fn both_fans_read_back_auto(&self) -> bool {
                true
            }
            fn read_power_profile_wmi(&self) -> Option<u8> {
                Some(COMPASS_PERFORMANCE_MODE)
            }
            fn read_chip_id(&self) -> Option<u16> {
                Some(COMPASS_CHIP_ID)
            }
            fn read_xram_byte(&self, _addr: u16) -> Option<u8> {
                None
            }
            fn read_xram_bytes(&self, _addr: u16, _len: usize) -> Option<Vec<u8>> {
                None
            }
            fn sample_telemetry(&mut self) -> CompassSample {
                panic!("must not sample when another controller is running")
            }
            fn write_xram_byte(&mut self, _a: u16, _v: u8, _c: u16) -> Result<(), String> {
                panic!("must never write")
            }
            fn save_journal(&mut self, _j: &CompassRecoveryJournal) -> Result<(), String> {
                panic!("must never save journal")
            }
            fn delete_journal(&mut self) {}
        }
        let outcome = execute_compass_validation(&mut BusyCompassTransport(sig), None, 5);
        assert_eq!(outcome.verdict.write_outcome, "not-attempted");
        assert!(outcome.result.detail.contains("Another fan-control"));
    }

    #[test]
    fn validates_zpc_two_phase_journal_and_macan_barrel_gate() {
        let table = zpc_get_factory_table(ZPC_TURBO_FANM_SLOT, 0).unwrap();
        let baseline = zpc_encode_table(&table, true).unwrap();
        let sig = FanReferenceIdentity::new("Predator PH16-73", "V1.53", "1.05");

        // Phase 1 (+50 RPM) and Phase 2 (+500..+1000 RPM) on Stage 2 (2500 -> 2550 / 3100 RPM).
        let p1 = zpc_try_plan_turbo_cpu_probe(&baseline, ZPC_TURBO_WMI_MODE, 0, 0, 2).unwrap();
        assert_eq!(p1.delta_cpu_rpm(), 50);
        assert_eq!(p1.steps.len(), 1);
        let p2 =
            zpc_try_plan_turbo_cpu_response_probe(&baseline, ZPC_TURBO_WMI_MODE, 0, 0, 2).unwrap();
        assert!((500..=1000).contains(&p2.delta_cpu_rpm()));
        assert!(!p2.steps.is_empty());

        // Terminal Stage 10 and Stage 0 rejected.
        assert!(zpc_try_plan_turbo_cpu_probe(&baseline, ZPC_TURBO_WMI_MODE, 0, 0, 0).is_err());
        assert!(zpc_try_plan_turbo_cpu_probe(&baseline, ZPC_TURBO_WMI_MODE, 0, 0, 10).is_err());

        // Journal round-trip and oversize rejection.
        let journal = ZpcRecoveryJournal::from_plan(sig.clone(), &p2, "2026-12-27T00:00:00Z");
        let text = journal.to_json_pretty().unwrap();
        let (_parsed, restored_plan) =
            ZpcRecoveryJournal::parse_and_validate(text.as_bytes(), &sig).unwrap();
        assert_eq!(restored_plan.address, p2.address);
        assert_eq!(restored_plan.proposed_bytes, p2.proposed_bytes);
        assert!(
            ZpcRecoveryJournal::parse_and_validate(&vec![b'x'; ZPC_MAX_JOURNAL_BYTES + 1], &sig)
                .is_err()
        );

        // Thermal safety rules: missing GPU allowed ONLY when dgpu_active == Some(false).
        assert!(zpc_is_thermal_safe(Some(60), None, Some(false)));
        assert!(!zpc_is_thermal_safe(Some(60), None, Some(true)));
        assert!(!zpc_is_thermal_safe(Some(90), Some(50), Some(true)));

        // Macan 330 W barrel confirmation gate.
        assert!(
            parse_actp_write_command(
                &[
                    VALIDATE_MACAN_ACTP_FLAG,
                    CONFIRM_EXPERIMENTAL_WRITE_FLAG,
                    "230"
                ],
                true
            )
            .is_err()
        );
        assert!(
            parse_actp_write_command(
                &[
                    VALIDATE_MACAN_ACTP_FLAG,
                    CONFIRM_EXPERIMENTAL_WRITE_FLAG,
                    "230",
                    CONFIRM_MACAN_ADAPTER_FLAG,
                ],
                false
            )
            .is_err()
        );
        assert!(
            parse_actp_write_command(
                &[
                    VALIDATE_MACAN_ACTP_FLAG,
                    CONFIRM_EXPERIMENTAL_WRITE_FLAG,
                    "180",
                    CONFIRM_MACAN_ADAPTER_FLAG,
                ],
                true
            )
            .is_err()
        );
        let ok_cmd = parse_actp_write_command(
            &[
                VALIDATE_MACAN_ACTP_FLAG,
                CONFIRM_EXPERIMENTAL_WRITE_FLAG,
                "230",
                CONFIRM_MACAN_ADAPTER_FLAG,
            ],
            true,
        )
        .unwrap();
        assert!(ok_cmd.macan && ok_cmd.watts == 230 && !ok_cmd.recovery);

        // Read-only ACTP diagnostic JSON report never permits writes.
        let report = build_readonly_actp_diagnostic_report(&sig, None, "2026-12-27T00:00:00Z");
        assert_eq!(report["isWritable"], false);
        assert_eq!(report["readOnlyProfile"]["allowWrites"], false);
    }

    #[test]
    fn converts_driver_ec_snapshot_and_formats_pure_diagnostics_helpers() {
        let driver_snap = preysense_driver::eram::EcDiagnosticsSnapshot {
            ec_requested_pl1_watts: Some(1536.25),
            ec_requested_pl1_raw: Some(0x3002),
            ec_requested_pl1_status: preysense_driver::eram::EramPowerReadingStatus::OutOfRange,
            ec_requested_pl2_watts: Some(115.0),
            ec_requested_pl2_raw: Some(0x0398),
            ec_requested_pl2_status: preysense_driver::eram::EramPowerReadingStatus::Valid,
            battery_voltage_mv: Some(16_400),
            battery_current_ma: Some(-1_250),
            battery_cell_voltages_mv: vec![4_100, 4_112, 4_098, 4_105],
            active_fan_stage: Some(3),
            cpu_fan_rpm: Some(2_800),
            gpu_fan_rpm: Some(2_900),
            backlight_registers: Some(preysense_driver::eram::EcBacklightRegisters {
                enabled_flag: true,
                active_flag: true,
                brightness_step: 3,
                pwm_brightness_percent: 75,
                configured_timeout_seconds: 30,
                remaining_countdown_seconds: 12,
                wake_reload_flag: false,
            }),
            power_inlet: Some(preysense_driver::eram::EcPowerInletTelemetry {
                supported: true,
                inlet: preysense_driver::eram::PowerInletKind::UsbCPd,
                raw_source_code: Some(1),
                raw_source_mirror: Some(1),
                source_mirror_matches: true,
                decision_trace_code: Some(0),
                port0_attached: true,
                port1_attached: false,
                contract: preysense_driver::eram::UsbCPdContractTelemetry {
                    active_port: Some(0),
                    voltage_volts: Some(20.0),
                    current_amps: Some(5.0),
                    negotiated_watts: Some(100),
                    is_valid: true,
                    invalid_reason: None,
                },
                detail: None,
            }),
            ..Default::default()
        };
        let converted = ec_diagnostics_from_driver(&driver_snap);
        // Out-of-range Panther Lake reading MUST NOT retain wattage!
        assert_eq!(
            converted.ec_requested_pl1_status,
            EramPowerReadingStatus::OutOfRange
        );
        assert_eq!(converted.ec_requested_pl1_watts, None);
        assert_eq!(converted.ec_requested_pl1_raw, Some(0x3002));
        assert_eq!(
            converted.ec_requested_pl2_status,
            EramPowerReadingStatus::Valid
        );
        assert_eq!(converted.ec_requested_pl2_watts, Some(115.0));
        assert_eq!(converted.battery_voltage_mv, Some(16_400));
        assert_eq!(converted.battery_current_ma, Some(-1_250));
        assert_eq!(
            converted.battery_cell_voltages_mv,
            vec![4_100, 4_112, 4_098, 4_105]
        );
        assert_eq!(
            converted
                .backlight_registers
                .as_ref()
                .map(|r| r.pwm_brightness_percent),
            Some(75)
        );
        assert_eq!(
            converted.power_inlet.as_ref().map(|i| i.inlet),
            Some(PowerInletKind::UsbCPd)
        );
        assert_eq!(
            converted
                .power_inlet
                .as_ref()
                .and_then(|i| i.contract.negotiated_watts),
            Some(100)
        );

        assert_eq!(format_cpu_boost_policy(Some(2), Some(2)), "Aggressive");
        assert_eq!(
            format_cpu_boost_policy(Some(4), Some(0)),
            "AC: Efficient Aggressive / Battery: Disabled"
        );
        assert_eq!(format_cpu_boost_policy(None, None), "Unavailable");

        assert_eq!(
            format_windows_version("Windows 10 Pro", Some("24H2"), Some("26100"), Some(1742)),
            "Windows 11 Pro 24H2 (Build 26100.1742)"
        );
        assert_eq!(
            format_windows_version("Windows 10 Home", Some("22H2"), Some("19045"), None),
            "Windows 10 Home 22H2 (Build 19045)"
        );

        assert_eq!(format_dgpu_power_state(false, None), "Unsupported");
        assert_eq!(format_dgpu_power_state(true, Some(1)), "D0 (Awake)");
        assert_eq!(format_dgpu_power_state(true, Some(4)), "D3 (Asleep)");
        assert_eq!(format_dgpu_power_state(true, None), "Unknown");

        assert_eq!(parse_ec_fw_version(1, 8), Some("1.08".into()));
        assert_eq!(parse_ec_fw_version(255, 0), None);
        assert_eq!(format_utc_timestamp(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(
            format_utc_timestamp(1_735_689_600),
            "2025-01-01 00:00:00 UTC"
        );

        assert_eq!(
            describe_intel_epo_check(Ok(true), Some(true)),
            (Some(true), Some("Config header valid".into()))
        );
        assert_eq!(
            describe_intel_epo_check(Ok(false), Some(false)),
            (None, Some("Config file absent".into()))
        );
        assert_eq!(
            describe_intel_epo_check(Ok(false), Some(true)),
            (
                Some(false),
                Some("Config header invalid or unrecognized".into())
            )
        );
        assert_eq!(
            describe_intel_epo_check(Err("no path"), None),
            (None, Some("Unavailable".into()))
        );

        // Structured probe failure routes warning vs error accurately.
        let ctx = DiagnosticHardwareContext {
            probe_failures: vec![
                DiagnosticProbeFailure::error("Driver", "open failed"),
                DiagnosticProbeFailure::warning("Transport", "WMI slow (1200 ms)"),
            ],
            prochot_tj_max_celsius: Some(105),
            prochot_effective_celsius: Some(95),
            prochot_tcc_offset_celsius: Some(10),
            prochot_locked: Some(false),
            cpu_p_core_base_mhz: Some(2700),
            cpu_p_core_turbo_mhz: Some(5400),
            intel_epo_config_valid: Some(true),
            intel_epo_status: Some("Config header valid".into()),
            battery_calibration_state: Some("Idle (Optimized)".into()),
            battery_calibration_function_mask: Some(0x03),
            factory_mode_limits: vec![FactoryModePowerLimit {
                mode: "Balanced".into(),
                pl1_watts: Some(55),
                pl2_watts: Some(115),
                gpu_watts: None,
                tcc_offset_celsius: None,
                prochot_celsius: None,
                raw_pl1_watts: None,
                raw_pl2_watts: None,
                policy_source: None,
            }],
            factory_mode_tau_seconds: vec![("Balanced".into(), Some(28))],
            cool_boost_supported: Some(true),
            cool_boost_enabled: None,
            ..Default::default()
        };
        let report = collect_diagnostics(&FakeProbe { nvidia_d: Some(4) }, &ctx);
        assert!(
            report
                .failures
                .iter()
                .any(|f| f.contains("Driver: open failed"))
        );
        assert!(
            report
                .runtime_warnings
                .iter()
                .any(|w| w.contains("Transport: WMI slow"))
        );
        assert_eq!(
            report.fans_thermal.cool_boost_status.as_deref(),
            Some("Supported (Unknown)")
        );
        assert_eq!(
            report.gpu_display.dgpu_power_state.as_deref(),
            Some("D3 (Asleep)")
        );
        assert_eq!(
            report.battery_ac.calibration_state.as_deref(),
            Some("Idle (Optimized)")
        );
        let md = format_diagnostics_markdown(&report);
        assert!(md.contains("PROCHOT / TjMax / TCC Offset"));
        assert!(md.contains("CPU Frequencies"));
        assert!(md.contains("Intel EPO Override"));
        assert!(md.contains("Battery Calibration"));
        assert!(md.contains("28 s"));
        let js = format_diagnostics_json(&report).unwrap();
        let parsed: Value = serde_json::from_str(&js).unwrap();
        assert_eq!(parsed["cpuPower"]["prochotTccOffsetCelsius"], 10);
        assert_eq!(parsed["batteryAc"]["calibrationFunctionMask"], "0x03");
        assert_eq!(parsed["gpuDisplay"]["dgpuPowerState"], "D3 (Asleep)");
    }

    #[test]
    fn ec_compatibility_profile_matches_raw_model_even_when_username_redacts_brand() {
        struct CompassProbe;
        impl HardwareDiagnosticsProbe for CompassProbe {
            fn manufacturer(&self) -> String {
                "Acer".into()
            }
            fn model(&self) -> String {
                "Predator PHN16-71".into()
            }
            fn bios_version(&self) -> String {
                "V1.20".into()
            }
            fn motherboard(&self) -> String {
                "Compass_RTX".into()
            }
            fn ec_firmware_version(&self) -> String {
                "1.05".into()
            }
            fn windows_version(&self) -> String {
                "Windows 11 Pro".into()
            }
            fn app_version(&self) -> String {
                "4.0.6.10".into()
            }
            fn cpu_model(&self) -> String {
                "i7-13700HX".into()
            }
            fn gpu_models(&self) -> Vec<String> {
                vec!["RTX 4070 Laptop GPU".into()]
            }
            fn driver_status(&self) -> (bool, String, Option<String>) {
                (true, "Initialized".into(), None)
            }
            fn has_gaming_wmi(&self) -> Option<bool> {
                None
            }
            fn has_battery_wmi(&self) -> Option<bool> {
                None
            }
            fn has_nvidia_adapter(&self) -> bool {
                true
            }
            fn nvidia_d_state(&self) -> Option<u32> {
                Some(1)
            }
            fn cpu_boost_policy_name(&self) -> String {
                "Aggressive".into()
            }
            fn configured_battery_limit_percent(&self) -> i32 {
                80
            }
            fn battery_health_mwh(&self) -> (Option<i32>, Option<i32>, Option<i32>) {
                (None, None, None)
            }
            fn recent_errors(&self) -> Vec<String> {
                Vec::new()
            }
        }
        // Temporarily set USERNAME=Predator (serialized) to mirror issue #210.
        static USERNAME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = USERNAME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var_os("USERNAME");
        // SAFETY: serialized via USERNAME_LOCK for this unit test.
        unsafe { std::env::set_var("USERNAME", "Predator") };
        let report = collect_diagnostics(&CompassProbe, &DiagnosticHardwareContext::default());
        match prev {
            // SAFETY: serialized via USERNAME_LOCK for this unit test.
            Some(v) => unsafe { std::env::set_var("USERNAME", v) },
            // SAFETY: serialized via USERNAME_LOCK for this unit test.
            None => unsafe { std::env::remove_var("USERNAME") },
        }
        assert!(
            report.model.contains("<redacted>"),
            "expected exported model to still redact username, got {:?}",
            report.model
        );
        assert_eq!(
            report.ec_compatibility_profile.as_deref(),
            Some("PHN16-71 (Compass_RTX / ZGRJ) (recognized platform)")
        );
        assert!(
            report
                .capabilities
                .iter()
                .find(|c| c.key == "ac_adapter_power_limit")
                .and_then(|c| c.details.as_deref())
                .is_some_and(|d| d.contains("ZGRJ"))
        );
    }
}
