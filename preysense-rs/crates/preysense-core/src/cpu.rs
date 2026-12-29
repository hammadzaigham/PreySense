//! CPU power policy, profile cycling/fallback, adapter power-limit (ACTP/ProjectHook),
//! hybrid CPU efficiency topology, Windows power/boost/processor policies, game sessions,
//! and hotkey code tables / cross-transport deduplication.

pub mod adapter_power_limit;
pub mod profile_manager;
pub mod windows_policy;

pub use adapter_power_limit::{
    ACTP_PHYSICAL_ADDRESS, AdapterPowerLimitApplyResult, AdapterPowerLimitProfile,
    AdapterPowerLimitReadResult, AdapterPowerLimitService, AdapterPowerPreset,
    BarrelAdapterPresetApplicability, COMPAL_PROJECT_HOOK_PHYSICAL_ADDRESS, EcPowerInletTelemetry,
    PhysicalMemoryByteAccess, PowerInletKind, QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
    ReadOnlyActpDiagnosticProfile, ReadOnlyActpDiagnosticSnapshot, ZpcActpJournal,
    ZpcActpProbeResult, decode_phn16s71_actp_watts, evaluate_barrel_preset_applicability,
    matches_model_token, qualified_charger_staging,
};
pub use profile_manager::{
    DEFAULT_BATTERY_SOURCE_MODE, DEFAULT_BRIGHTNESS_COOLDOWN_MS, DEFAULT_MODE_COOLDOWN_MS,
    GameModeSession, HotkeyCoordinator, HotkeyTransportSource, OPERATING_MODE_TRANSITION_MS,
    battery_source_profile_index_or_default, battery_source_profile_mode_or_default, cycle_mode,
    get_available_modes, is_acpi_brightness_event, is_acpi_mode_key_event, is_brightness_down_code,
    is_brightness_up_code, is_chassis_mode_scan_code, is_known_brightness_scan_code,
    is_mode_available_for_power_source, is_supported_mode, mode_key_toggle_target,
    mode_to_profile_name, parse_supported_profiles_mask, resolve_fallback_mode,
    resolve_mode_key_target, source_profile_index, source_profile_mode,
};
pub use windows_policy::{
    BOOST_MODE_GUID, CpuBoostPolicySnapshot, CpuTopologyInfo, MAX_FREQUENCY_CLASS1_GUID,
    MAX_FREQUENCY_GUID, PERF_BOOST_MODE_MAX, PowerSchemeStore, ProcessorPolicyApplyResult,
    ProcessorPolicyRequest, ProcessorPolicySnapshot, TAU_INFINITE_SECONDS, WindowsProcessorPolicy,
    detect_cpu_topology, merge_temporary_boost_restore, validate_cpu_power_limits,
};
