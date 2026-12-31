//! Draft 2020-12 JSON Schema generator and pure-Rust authoring validator for sparse
//! `SchemaVersion = 5` `preysense.json` documents.
//!
//! This module is the single source of truth for `preysense.v5.schema.json`.
//! Closed authoring objects use `additionalProperties: false` to catch typos,
//! including unknown fields in individual `AdvancedCpuTuning.PCores` entries.
//! Runtime loading uses [`crate::schema::parse_config_str`], which tolerates
//! unknown keys for compatibility with existing files.
//! Plaintext `Games.SteamGridDbApiKey` is explicitly forbidden (case-insensitively).

use serde_json::{Map, Number, Value};

use crate::schema::{
    CANONICAL_MODE_ORDER, DISABLED_TRIP_CELSIUS, FACTORY_POWER_LIMIT_MAX_WATTS,
    FACTORY_POWER_LIMIT_MIN_WATTS, MAX_ADVANCED_CPU_PCORES,
    MAX_GAME_PROFILES, MAX_HYSTERESIS_CELSIUS, MAX_LIGHTING_DEVICES, MAX_OVERLAY_SLOTS,
    MAX_TAU_SECONDS,
};
use crate::themes;
use preysense_defs::{
    CONFIG_SCHEMA_VERSION, USER_POWER_LIMIT_MAX_WATTS, USER_POWER_LIMIT_MIN_WATTS,
};

const DRAFT_2020_12: &str = "https://json-schema.org/draft/2020-12/schema";
const SCHEMA_ID: &str = "urn:preysense:config:schema:v5";
const HEX_COLOR_PATTERN: &str = "^#[0-9a-fA-F]{6}$";
const LED_INDEX_KEY_PATTERN: &str = "^([0-9]|[1-9][0-9]{1,2}|[1-3][0-9]{3}|40([0-8][0-9]|9[0-5]))$";
const PCORE_ORDINAL_KEY_PATTERN: &str = "^([0-9]|1[0-5])$";
const FORBIDDEN_API_KEY_PATTERN: &str =
    "^[Ss][Tt][Ee][Aa][Mm][Gg][Rr][Ii][Dd][Dd][Bb][Aa][Pp][Ii][Kk][Ee][Yy]$";

const KNOWN_ROOT_SECTIONS: [&str; 11] = [
    "General",
    "Display",
    "Battery",
    "Hotkeys",
    "Overlay",
    "Profiles",
    "Calibration",
    "Session",
    "Games",
    "Lighting",
    "DiscoveryHints",
];

const APP_THEMES: [&str; 15] = [
    "Dark",
    "Light",
    "Glass",
    "Charcoal",
    "Graphite",
    "Midnight",
    "Predator",
    "Nord",
    "Mocha",
    "Dusk",
    "Obsidian",
    "Ember",
    "Forest",
    "Paper",
    "Custom",
];

const OVERLAY_THEMES: [&str; 12] = [
    "MatchApplication",
    "Dark",
    "Light",
    "Grey",
    "Predator",
    "Cyberpunk",
    "Terminal",
    "Nord",
    "Mocha",
    "Amber",
    "Ice",
    "Minimal",
];

const TEMPERATURE_UNITS: [&str; 2] = ["Celsius", "Fahrenheit"];
const BACKDROP_MODES: [&str; 2] = ["Solid", "GlassAcrylic"];
const ACCENT_MODES: [&str; 3] = ["ThemeDefault", "Windows", "Custom"];
const MODE_KEY_BEHAVIORS: [&str; 3] = ["Cycle", "ToggleTurbo", "TogglePerformance"];
const UPDATE_FREQUENCIES: [&str; 4] = ["OnStartup", "Daily", "Weekly", "Never"];
const OVERLAY_ORIENTATIONS: [&str; 2] = ["Horizontal", "Vertical"];
const POSITIONS_HORIZONTAL: [&str; 3] = ["Left", "Center", "Right"];
const POSITIONS_VERTICAL: [&str; 3] = ["Top", "Center", "Bottom"];

const CPU_METRICS: [&str; 12] = [
    "None",
    "Temperature",
    "Fan Speed",
    "Usage",
    "Effective Clock",
    "Voltage",
    "Power",
    "Power Limit",
    "PerfCap Reason",
    "Throttle Reason",
    "Memory",
    "Memory Speed",
];

const GPU_METRICS: [&str; 11] = [
    "None",
    "Temperature",
    "Fan Speed",
    "Usage",
    "Clock",
    "Voltage",
    "Power",
    "Power Limit",
    "PerfCap Reason",
    "Memory",
    "Memory Speed",
];

const FAN_CONTROL_METHODS: [&str; 2] = ["Software", "NativeEc"];
const FAN_CONTROL_MODES: [&str; 3] = ["Auto", "Max", "Custom"];
const SOFTWARE_FAN_RESPONSE_MODES: [&str; 3] = ["Fast", "Balanced", "Smooth"];
const FAN_TARGET_UNITS: [&str; 2] = ["Rpm", "BoostPercent"];
const WINDOWS_POWER_MODES: [&str; 4] = ["Efficiency", "Balanced", "Performance", "Unchanged"];
const GAME_STORE_PLATFORMS: [&str; 5] = ["Epic", "Gog", "Xbox", "Steam", "Standalone"];

const POWER_MODE_IDS: [i64; 5] = [0, 1, 4, 5, 6];
const USB_CHARGING_CUTOFFS: [i64; 4] = [0, 10, 20, 30];
const ADAPTER_POWER_LIMITS: [i64; 3] = [180, 230, 330];
const CORE_FACTORY_MODES: [&str; 4] = ["Quiet", "Balanced", "Performance", "Turbo"];

const APPLICATION_PALETTE_KEYS: [&str; 7] = [
    "Background",
    "Surface",
    "Control",
    "Text",
    "Secondary",
    "Border",
    "Accent",
];

const PREDATOR_KEY_FIELDS: [&str; 7] = [
    "Games",
    "Overlay",
    "Eco",
    "Quiet",
    "Balanced",
    "Performance",
    "Turbo",
];

const OVERLAY_SLOT_KEYS: [&str; 5] = ["Row", "Column", "CpuMetric", "GpuMetric", "ShowGraph"];
const OVERLAY_DESIGN_OVERRIDE_KEYS: [&str; 16] = [
    "Theme",
    "ScalePercent",
    "BackgroundOpacityPercent",
    "TextOpacityPercent",
    "CornerRadiusPixels",
    "ShowBackgroundShading",
    "ShowFps",
    "ShowCpuMetrics",
    "ShowGpuMetrics",
    "ShowHeaders",
    "ShowLabels",
    "EntryGapPixels",
    "PositionHorizontal",
    "PositionVertical",
    "Orientation",
    "Slots",
];
const CUSTOM_OVERLAY_PRESET_KEYS: [&str; 4] = ["Id", "Name", "BasePreset", "Overrides"];
const CUSTOM_OVERLAY_PRESET_REQUIRED_KEYS: [&str; 3] = ["Id", "Name", "BasePreset"];
const CPU_THERMAL_BASELINE_KEYS: [&str; 3] = ["HardwareKey", "TjMaxCelsius", "OffsetCelsius"];
const CPU_THERMAL_SETTINGS_KEYS: [&str; 4] =
    ["Enabled", "TargetCelsius", "Baseline", "RestorePending"];
const COMPACT_CURVE_KEYS: [&str; 3] = ["columns", "unit", "rows"];
const COMPACT_POINT_KEYS: [&str; 2] = ["Columns", "Rows"];
const COMPACT_STAGE_KEYS: [&str; 5] = [
    "layout_id",
    "columns",
    "rows",
    "cpu_ceiling_rpm",
    "gpu_ceiling_rpm",
];
const PROVENANCE_KEYS: [&str; 5] = [
    "model",
    "board_product",
    "bios_version",
    "ec_version",
    "measured_at_utc",
];
const FACTORY_MODE_REQUIRED_KEYS: [&str; 3] = ["CpuPl1Watts", "CpuPl2Watts", "TauSeconds"];
const FAN_CAL_KEYS: [&str; 6] = [
    "CpuMeasuredMaxRpm",
    "GpuMeasuredMaxRpm",
    "Model",
    "BiosVersion",
    "EcVersion",
    "MeasuredAtUtc",
];
const POLICY_OWNED_KEYS: [&str; 3] = ["Original", "Applied", "PriorApplied"];
const POLICY_ENTRY_KEYS: [&str; 4] = ["Scheme", "Setting", "Ac", "Dc"];
const POLICY_SNAPSHOT_KEYS: [&str; 2] = ["Entries", "RefreshPending"];
const INTEL_EPO_KEYS: [&str; 6] = [
    "SourceDriverStorePath",
    "SourceOemSha256",
    "GeneratedOverrideSha256",
    "HadPreExistingExternalOverride",
    "PreExistingExternalOverrideBase64",
    "PendingApply",
];

/// Builds the complete Draft 2020-12 JSON Schema for sparse `SchemaVersion = 5`
/// `preysense.json` documents.
pub fn generate_v5_json_schema() -> Value {
    let mut root = Map::new();
    root.insert("$schema".to_owned(), Value::from(DRAFT_2020_12));
    root.insert("$id".to_owned(), Value::from(SCHEMA_ID));
    root.insert(
        "title".to_owned(),
        Value::from("PreySense Settings (SchemaVersion 5)"),
    );
    root.insert(
        "description".to_owned(),
        Value::from(
            "Sparse SchemaVersion 5 configuration schema for preysense.json. Default values are omitted, SparseOverride fields distinguish absent (Inherit), null, \"disabled\", and explicit values (including 0), user PL1/PL2 limits are 5-250 W while Calibration factory measurements permit 5-1000 W without clamping, live runtime telemetry is never serialized, and plaintext Games.SteamGridDbApiKey is forbidden (use DPAPI-protected SteamGridDbApiKeyProtected).",
        ),
    );
    root.insert("type".to_owned(), Value::from("object"));
    root.insert(
        "required".to_owned(),
        Value::Array(vec![Value::from("SchemaVersion")]),
    );
    root.insert("additionalProperties".to_owned(), Value::Bool(true));

    let mut props = Map::new();
    let mut schema_ver = Map::new();
    schema_ver.insert("type".to_owned(), Value::from("integer"));
    schema_ver.insert("const".to_owned(), Value::from(CONFIG_SCHEMA_VERSION));
    schema_ver.insert("title".to_owned(), Value::from("Settings Format Version"));
    schema_ver.insert(
        "description".to_owned(),
        Value::from(
            "Must be 5 for native sparse documents. SchemaVersion 4 imports with an untouched backup; older (<4), future (>5), missing, or duplicate SchemaVersion keys are rejected without modifying the file.",
        ),
    );
    props.insert("SchemaVersion".to_owned(), Value::Object(schema_ver));
    props.insert("General".to_owned(), ref_schema("GeneralPreferences"));
    props.insert("Display".to_owned(), ref_schema("DisplayPreferences"));
    props.insert("Battery".to_owned(), ref_schema("BatteryPreferences"));
    props.insert("Hotkeys".to_owned(), ref_schema("HotkeyPreferences"));
    props.insert("Overlay".to_owned(), ref_schema("OverlayPreferences"));
    props.insert("Profiles".to_owned(), ref_schema("ProfilesSection"));
    props.insert("Calibration".to_owned(), ref_schema("CalibrationSection"));
    props.insert("Session".to_owned(), ref_schema("SessionSection"));
    props.insert("Games".to_owned(), ref_schema("GamesSection"));
    props.insert("Lighting".to_owned(), ref_schema("LightingSection"));
    props.insert("DiscoveryHints".to_owned(), nullable_ref("EcDiscoveryCache"));
    props.insert(
        "AdvancedCpuTuning".to_owned(),
        nullable_ref("AdvancedCpuTuningSettings"),
    );
    root.insert("properties".to_owned(), Value::Object(props));

    let mut defs = Map::new();
    defs.insert(
        "ApplicationPalette".to_owned(),
        build_application_palette_schema(),
    );
    defs.insert(
        "GeneralPreferences".to_owned(),
        build_general_preferences_schema(),
    );
    defs.insert(
        "DisplayPreferences".to_owned(),
        build_display_preferences_schema(),
    );
    defs.insert(
        "BatteryPreferences".to_owned(),
        build_battery_preferences_schema(),
    );
    defs.insert(
        "PredatorShortcutKeys".to_owned(),
        build_predator_keys_schema(),
    );
    defs.insert(
        "HotkeyPreferences".to_owned(),
        build_hotkey_preferences_schema(),
    );
    defs.insert("OverlaySlot".to_owned(), build_overlay_slot_schema());
    defs.insert(
        "OverlayDesignOverride".to_owned(),
        build_overlay_design_override_schema(),
    );
    defs.insert(
        "CustomOverlayPreset".to_owned(),
        build_custom_overlay_preset_schema(),
    );
    defs.insert(
        "OverlayPreferences".to_owned(),
        build_overlay_preferences_schema(),
    );
    defs.insert(
        "CpuThermalLimitBaseline".to_owned(),
        build_cpu_thermal_baseline_schema(),
    );
    defs.insert(
        "CpuThermalLimitSettings".to_owned(),
        build_cpu_thermal_settings_schema(),
    );
    defs.insert(
        "CompactFanCurveTable".to_owned(),
        build_compact_fan_curve_schema(),
    );
    defs.insert(
        "CompactFanPointTable".to_owned(),
        build_compact_fan_point_schema(),
    );
    defs.insert(
        "CompactNativeStageTable".to_owned(),
        build_compact_native_stage_schema(),
    );
    defs.insert(
        "ModeTuningProfile".to_owned(),
        build_mode_tuning_profile_schema(),
    );
    defs.insert("ModeFanProfile".to_owned(), build_mode_fan_profile_schema());
    defs.insert("ModeProfile".to_owned(), build_mode_profile_schema());
    defs.insert(
        "ProfilesSection".to_owned(),
        build_profiles_section_schema(),
    );
    defs.insert(
        "CalibrationProvenance".to_owned(),
        build_calibration_provenance_schema(),
    );
    defs.insert(
        "FanCalibrationRecord".to_owned(),
        build_fan_calibration_record_schema(),
    );
    defs.insert(
        "FactoryModeRecord".to_owned(),
        build_factory_mode_record_schema(),
    );
    defs.insert(
        "CalibrationSection".to_owned(),
        build_calibration_section_schema(),
    );
    defs.insert(
        "EcDiscoveryCache".to_owned(),
        build_ec_discovery_cache_schema(),
    );
    defs.insert(
        "ProcessorPolicyOwnedValueState".to_owned(),
        build_policy_owned_value_schema(),
    );
    defs.insert(
        "ProcessorPolicySnapshotEntryState".to_owned(),
        build_policy_entry_schema(),
    );
    defs.insert(
        "ProcessorPolicySnapshotState".to_owned(),
        build_policy_snapshot_schema(),
    );
    defs.insert(
        "IntelEpoOverrideState".to_owned(),
        build_intel_epo_override_schema(),
    );
    defs.insert("SessionSection".to_owned(), build_session_section_schema());
    defs.insert("GameProfile".to_owned(), build_game_profile_schema());
    defs.insert("GamesSection".to_owned(), build_games_section_schema());
    defs.insert(
        "KeyboardLightingConfig".to_owned(),
        build_keyboard_lighting_schema(),
    );
    defs.insert(
        "CoverLightingConfig".to_owned(),
        build_cover_lighting_schema(),
    );
    defs.insert(
        "DeviceLightingConfig".to_owned(),
        build_device_lighting_schema(),
    );
    defs.insert(
        "LightingSection".to_owned(),
        build_lighting_section_schema(),
    );
    defs.insert(
        "CoreRatioSettings".to_owned(),
        build_core_ratio_settings_schema(),
    );
    defs.insert(
        "AdvancedCpuTuningSettings".to_owned(),
        build_advanced_cpu_tuning_schema(),
    );
    root.insert("$defs".to_owned(), Value::Object(defs));

    Value::Object(root)
}

/// Serializes [`generate_v5_json_schema`] deterministically with 2-space indentation and LF endings.
pub fn generate_v5_json_schema_pretty() -> String {
    let mut text = serde_json::to_string_pretty(&generate_v5_json_schema())
        .expect("SchemaVersion 5 JSON Schema must serialize");
    text.push('\n');
    text
}

// ---------------------------------------------------------------------------
// Schema section builders
// ---------------------------------------------------------------------------

fn build_application_palette_schema() -> Value {
    let mut props = Map::new();
    for key in APPLICATION_PALETTE_KEYS {
        props.insert(key.to_owned(), hex_color_schema(None));
    }
    obj_schema(props, Some(&APPLICATION_PALETTE_KEYS), false)
}

fn build_general_preferences_schema() -> Value {
    let mut props = Map::new();
    props.insert(
        "Language".to_owned(),
        string_schema(Some("en-US"), None, None),
    );
    props.insert(
        "TemperatureUnit".to_owned(),
        enum_str_schema(&TEMPERATURE_UNITS, Some("Celsius")),
    );
    props.insert(
        "Theme".to_owned(),
        enum_str_schema(&APP_THEMES, Some("Glass")),
    );
    props.insert(
        "AccentMode".to_owned(),
        enum_str_schema(&ACCENT_MODES, Some("ThemeDefault")),
    );
    props.insert(
        "CustomAccentColor".to_owned(),
        hex_color_schema(Some("#00AEC7")),
    );
    props.insert("CustomTheme".to_owned(), nullable_ref("ApplicationPalette"));
    props.insert(
        "ModeKeyBehavior".to_owned(),
        enum_str_schema(&MODE_KEY_BEHAVIORS, Some("Cycle")),
    );
    props.insert(
        "UpdateCheckFrequency".to_owned(),
        enum_str_schema(&UPDATE_FREQUENCIES, Some("Daily")),
    );
    props.insert("HardwareTuningEnabled".to_owned(), bool_schema(Some(false)));
    props.insert("DebugLogging".to_owned(), bool_schema(Some(false)));
    props.insert(
        "LastUpdateCheckUtc".to_owned(),
        nullable_string(Some("date-time")),
    );
    props.insert("LastUpdateCheckVersion".to_owned(), nullable_string(None));
    props.insert("SkippedUpdateVersion".to_owned(), nullable_string(None));
    props.insert("StartMinimized".to_owned(), nullable_bool());
    props.insert("MinimizeToTrayOnClose".to_owned(), nullable_bool());
    props.insert(
        "BackdropMode".to_owned(),
        nullable_enum_str_schema(&BACKDROP_MODES),
    );
    props.insert("ReducedMotion".to_owned(), nullable_bool());
    obj_schema(props, None, true)
}

fn build_display_preferences_schema() -> Value {
    let mut props = Map::new();
    props.insert("AutoRefreshRate".to_owned(), bool_schema(Some(false)));
    props.insert("LcdOverdriveSupported".to_owned(), nullable_bool());
    props.insert("LcdOverdriveEnabled".to_owned(), bool_schema(Some(false)));
    obj_schema(props, None, true)
}

fn build_battery_preferences_schema() -> Value {
    let mut props = Map::new();
    props.insert(
        "UsbPowerOffChargingCutoffPercent".to_owned(),
        int_enum_schema(&USB_CHARGING_CUTOFFS, Some(0)),
    );
    props.insert("ChargeLimitEnabled".to_owned(), bool_schema(Some(true)));
    props.insert(
        "LastCalibratedUtc".to_owned(),
        nullable_string(Some("date-time")),
    );
    props.insert("CalibrationInProgress".to_owned(), bool_schema(Some(false)));
    obj_schema(props, None, true)
}

fn build_predator_keys_schema() -> Value {
    let defaults = [
        ("Games", 71),
        ("Overlay", 82),
        ("Eco", 49),
        ("Quiet", 50),
        ("Balanced", 51),
        ("Performance", 52),
        ("Turbo", 53),
    ];
    let mut props = Map::new();
    for (name, default_vk) in defaults {
        props.insert(name.to_owned(), int_range(8, 226, Some(default_vk)));
    }
    obj_schema(props, None, false)
}

fn build_hotkey_preferences_schema() -> Value {
    let mut props = Map::new();
    for name in [
        "Dashboard",
        "Games",
        "Overlay",
        "Eco",
        "Quiet",
        "Balanced",
        "Performance",
        "Turbo",
        "ModeKey",
    ] {
        props.insert(name.to_owned(), nullable_string(None));
    }
    props.insert(
        "PredatorKeys".to_owned(),
        ref_schema("PredatorShortcutKeys"),
    );
    obj_schema(props, None, true)
}

fn build_overlay_slot_schema() -> Value {
    let mut props = Map::new();
    props.insert("Row".to_owned(), nullable_int_min(0));
    props.insert("Column".to_owned(), nullable_int_min(0));
    props.insert(
        "CpuMetric".to_owned(),
        enum_str_schema(&CPU_METRICS, Some("None")),
    );
    props.insert(
        "GpuMetric".to_owned(),
        enum_str_schema(&GPU_METRICS, Some("None")),
    );
    props.insert("ShowGraph".to_owned(), bool_schema(Some(false)));
    obj_schema(props, None, false)
}

fn build_overlay_slots_array_schema() -> Value {
    let mut slots = Map::new();
    slots.insert("type".to_owned(), Value::from("array"));
    slots.insert("minItems".to_owned(), Value::from(1));
    slots.insert("maxItems".to_owned(), Value::from(MAX_OVERLAY_SLOTS));
    slots.insert("items".to_owned(), ref_schema("OverlaySlot"));
    Value::Object(slots)
}

fn build_overlay_design_override_schema() -> Value {
    let mut props = Map::new();
    props.insert("Theme".to_owned(), enum_str_schema(&OVERLAY_THEMES, None));
    props.insert("ScalePercent".to_owned(), int_range(50, 200, None));
    props.insert(
        "BackgroundOpacityPercent".to_owned(),
        int_range(0, 100, None),
    );
    props.insert("TextOpacityPercent".to_owned(), int_range(0, 100, None));
    props.insert("CornerRadiusPixels".to_owned(), int_range(0, 16, None));
    props.insert("ShowBackgroundShading".to_owned(), bool_schema(None));
    props.insert("ShowFps".to_owned(), bool_schema(None));
    props.insert("ShowCpuMetrics".to_owned(), bool_schema(None));
    props.insert("ShowGpuMetrics".to_owned(), bool_schema(None));
    props.insert("ShowHeaders".to_owned(), bool_schema(None));
    props.insert("ShowLabels".to_owned(), bool_schema(None));
    props.insert("EntryGapPixels".to_owned(), int_range(0, 24, None));
    props.insert(
        "PositionHorizontal".to_owned(),
        enum_str_schema(&POSITIONS_HORIZONTAL, None),
    );
    props.insert(
        "PositionVertical".to_owned(),
        enum_str_schema(&POSITIONS_VERTICAL, None),
    );
    props.insert(
        "Orientation".to_owned(),
        enum_str_schema(&OVERLAY_ORIENTATIONS, None),
    );
    props.insert("Slots".to_owned(), build_overlay_slots_array_schema());
    obj_schema(props, None, false)
}

fn build_custom_overlay_preset_schema() -> Value {
    let mut props = Map::new();
    props.insert("Id".to_owned(), string_schema(None, None, None));
    props.insert("Name".to_owned(), string_schema(None, None, None));
    props.insert("BasePreset".to_owned(), string_schema(None, None, None));
    props.insert("Overrides".to_owned(), ref_schema("OverlayDesignOverride"));
    obj_schema(props, Some(&CUSTOM_OVERLAY_PRESET_REQUIRED_KEYS), false)
}

fn build_overlay_preferences_schema() -> Value {
    let mut props = Map::new();
    props.insert(
        "Theme".to_owned(),
        enum_str_schema(&OVERLAY_THEMES, Some("MatchApplication")),
    );
    props.insert("Enabled".to_owned(), bool_schema(Some(false)));
    props.insert("ShowFps".to_owned(), bool_schema(Some(true)));
    props.insert("ScalePercent".to_owned(), int_range(50, 200, Some(100)));
    props.insert(
        "BackgroundOpacityPercent".to_owned(),
        int_range(0, 100, Some(100)),
    );
    props.insert(
        "TextOpacityPercent".to_owned(),
        int_range(0, 100, Some(100)),
    );
    props.insert(
        "BackgroundColorHex".to_owned(),
        hex_color_schema(Some("#000000")),
    );
    props.insert(
        "CpuTextColorHex".to_owned(),
        hex_color_schema(Some("#F5F5F7")),
    );
    props.insert(
        "GpuTextColorHex".to_owned(),
        hex_color_schema(Some("#F5F5F7")),
    );
    props.insert("CornerRadiusPixels".to_owned(), int_range(0, 16, Some(6)));
    props.insert("ShowBackgroundShading".to_owned(), bool_schema(Some(false)));
    props.insert(
        "PositionHorizontal".to_owned(),
        enum_str_schema(&POSITIONS_HORIZONTAL, Some("Left")),
    );
    props.insert(
        "PositionVertical".to_owned(),
        enum_str_schema(&POSITIONS_VERTICAL, Some("Top")),
    );
    props.insert("Anchor".to_owned(), int_unbounded(Some(-1)));
    props.insert("OffsetX".to_owned(), int_unbounded(Some(10)));
    props.insert("OffsetY".to_owned(), int_unbounded(Some(10)));
    props.insert("PositionOffsetX".to_owned(), int_unbounded(Some(0)));
    props.insert("PositionOffsetY".to_owned(), int_unbounded(Some(0)));
    props.insert(
        "Orientation".to_owned(),
        enum_str_schema(&OVERLAY_ORIENTATIONS, Some("Horizontal")),
    );
    props.insert(
        "Columns".to_owned(),
        int_range(1, MAX_OVERLAY_SLOTS as i64, Some(8)),
    );
    props.insert("Rows".to_owned(), int_range(2, 2, Some(2)));
    props.insert("ShowHeaders".to_owned(), bool_schema(Some(true)));
    props.insert("ShowLabels".to_owned(), bool_schema(Some(true)));
    props.insert("ShowCpuMetrics".to_owned(), bool_schema(Some(true)));
    props.insert("ShowGpuMetrics".to_owned(), bool_schema(Some(true)));
    props.insert("EntryGapPixels".to_owned(), int_range(0, 24, Some(6)));
    props.insert("Slots".to_owned(), build_overlay_slots_array_schema());
    props.insert("ActivePreset".to_owned(), nullable_string(None));
    let mut overrides_map = Map::new();
    overrides_map.insert("type".to_owned(), Value::from("object"));
    overrides_map.insert(
        "additionalProperties".to_owned(),
        ref_schema("OverlayDesignOverride"),
    );
    props.insert("PresetOverrides".to_owned(), Value::Object(overrides_map));
    let mut custom_presets = Map::new();
    custom_presets.insert("type".to_owned(), Value::from("array"));
    custom_presets.insert("items".to_owned(), ref_schema("CustomOverlayPreset"));
    props.insert("CustomPresets".to_owned(), Value::Object(custom_presets));
    props.insert("StudioPresetJson".to_owned(), nullable_string(None));
    props.insert("StudioThemeId".to_owned(), nullable_string(None));
    props.insert("StudioOpacityPercent".to_owned(), nullable_int_range(0, 100));
    props.insert(
        "StudioCornerRadiusDip".to_owned(),
        nullable_number_range(0.0, 64.0),
    );
    obj_schema(props, None, true)
}

fn build_cpu_thermal_baseline_schema() -> Value {
    let mut props = Map::new();
    props.insert("HardwareKey".to_owned(), string_schema(None, None, None));
    props.insert("TjMaxCelsius".to_owned(), int_unbounded(None));
    props.insert("OffsetCelsius".to_owned(), int_unbounded(None));
    obj_schema(props, Some(&CPU_THERMAL_BASELINE_KEYS), false)
}

fn build_cpu_thermal_settings_schema() -> Value {
    let mut props = Map::new();
    props.insert("Enabled".to_owned(), bool_schema(Some(false)));
    props.insert("TargetCelsius".to_owned(), nullable_int_unbounded());
    props.insert(
        "Baseline".to_owned(),
        nullable_ref("CpuThermalLimitBaseline"),
    );
    props.insert("RestorePending".to_owned(), bool_schema(Some(false)));
    obj_schema(props, None, false)
}

fn build_compact_fan_curve_schema() -> Value {
    let temp = int_range(0, i64::from(DISABLED_TRIP_CELSIUS) - 1, None);
    let rpm = int_range(0, i64::from(u16::MAX), None);
    let pct = int_range(0, 100, None);

    let mut columns = Map::new();
    columns.insert("type".to_owned(), Value::from("array"));
    columns.insert("minItems".to_owned(), Value::from(4));
    columns.insert("maxItems".to_owned(), Value::from(4));
    columns.insert("items".to_owned(), string_schema(None, None, None));

    let mut row = Map::new();
    row.insert("type".to_owned(), Value::from("array"));
    row.insert("minItems".to_owned(), Value::from(4));
    row.insert("maxItems".to_owned(), Value::from(4));
    row.insert(
        "prefixItems".to_owned(),
        Value::Array(vec![temp.clone(), temp.clone(), rpm.clone(), rpm]),
    );
    row.insert("items".to_owned(), Value::Bool(false));

    let mut rows = Map::new();
    rows.insert("type".to_owned(), Value::from("array"));
    rows.insert("minItems".to_owned(), Value::from(1));
    rows.insert("items".to_owned(), Value::Object(row));

    let mut props = Map::new();
    props.insert("columns".to_owned(), Value::Object(columns));
    props.insert(
        "unit".to_owned(),
        enum_str_schema(&FAN_TARGET_UNITS, Some("Rpm")),
    );
    props.insert("rows".to_owned(), Value::Object(rows));

    let mut schema = match obj_schema(props, Some(&COMPACT_CURVE_KEYS), false) {
        Value::Object(m) => m,
        _ => unreachable!(),
    };
    let mut cond_props = Map::new();
    let mut unit_const = Map::new();
    unit_const.insert("const".to_owned(), Value::from("BoostPercent"));
    cond_props.insert("unit".to_owned(), Value::Object(unit_const));
    let mut if_clause = Map::new();
    if_clause.insert("properties".to_owned(), Value::Object(cond_props));
    if_clause.insert(
        "required".to_owned(),
        Value::Array(vec![Value::from("unit")]),
    );

    let mut pct_row = Map::new();
    pct_row.insert(
        "prefixItems".to_owned(),
        Value::Array(vec![temp.clone(), temp, pct.clone(), pct]),
    );
    let mut pct_rows = Map::new();
    pct_rows.insert("items".to_owned(), Value::Object(pct_row));
    let mut then_props = Map::new();
    then_props.insert("rows".to_owned(), Value::Object(pct_rows));
    let mut then_clause = Map::new();
    then_clause.insert("properties".to_owned(), Value::Object(then_props));

    schema.insert("if".to_owned(), Value::Object(if_clause));
    schema.insert("then".to_owned(), Value::Object(then_clause));
    Value::Object(schema)
}

fn build_compact_fan_point_schema() -> Value {
    let mut columns = Map::new();
    columns.insert("type".to_owned(), Value::from("array"));
    columns.insert("minItems".to_owned(), Value::from(3));
    columns.insert("maxItems".to_owned(), Value::from(3));
    columns.insert("items".to_owned(), string_schema(None, None, None));

    let mut row = Map::new();
    row.insert("type".to_owned(), Value::from("array"));
    row.insert("minItems".to_owned(), Value::from(3));
    row.insert("maxItems".to_owned(), Value::from(3));
    row.insert(
        "prefixItems".to_owned(),
        Value::Array(vec![
            int_range(0, i64::from(DISABLED_TRIP_CELSIUS) - 1, None),
            int_range(0, 100, None),
            int_range(-1, i64::from(u16::MAX), None),
        ]),
    );
    row.insert("items".to_owned(), Value::Bool(false));

    let mut rows = Map::new();
    rows.insert("type".to_owned(), Value::from("array"));
    rows.insert("items".to_owned(), Value::Object(row));

    let mut props = Map::new();
    props.insert("Columns".to_owned(), Value::Object(columns));
    props.insert("Rows".to_owned(), Value::Object(rows));
    obj_schema(props, Some(&COMPACT_POINT_KEYS), false)
}

fn build_compact_native_stage_schema() -> Value {
    let mut columns = Map::new();
    columns.insert("type".to_owned(), Value::from("array"));
    columns.insert("minItems".to_owned(), Value::from(8));
    columns.insert("maxItems".to_owned(), Value::from(8));
    columns.insert("items".to_owned(), string_schema(None, None, None));

    let temp = int_range(0, i64::from(DISABLED_TRIP_CELSIUS), None);
    let rpm = int_range(0, i64::from(u16::MAX), None);
    let mut row = Map::new();
    row.insert("type".to_owned(), Value::from("array"));
    row.insert("minItems".to_owned(), Value::from(8));
    row.insert("maxItems".to_owned(), Value::from(8));
    row.insert(
        "prefixItems".to_owned(),
        Value::Array(vec![
            temp.clone(),
            temp.clone(),
            temp.clone(),
            temp,
            rpm.clone(),
            rpm,
            int_range(0, 255, None),
            int_range(0, 1, None),
        ]),
    );
    row.insert("items".to_owned(), Value::Bool(false));

    let mut rows = Map::new();
    rows.insert("type".to_owned(), Value::from("array"));
    rows.insert("items".to_owned(), Value::Object(row));

    let mut props = Map::new();
    props.insert("layout_id".to_owned(), string_schema(None, None, Some(1)));
    props.insert("columns".to_owned(), Value::Object(columns));
    props.insert("rows".to_owned(), Value::Object(rows));
    props.insert(
        "cpu_ceiling_rpm".to_owned(),
        nullable_int_range(0, i64::from(u16::MAX)),
    );
    props.insert(
        "gpu_ceiling_rpm".to_owned(),
        nullable_int_range(0, i64::from(u16::MAX)),
    );
    obj_schema(props, Some(&COMPACT_STAGE_KEYS), false)
}

fn build_mode_tuning_profile_schema() -> Value {
    let mut props = Map::new();
    props.insert("ApplyCpuLimits".to_owned(), bool_schema(Some(false)));
    props.insert(
        "CpuPl1Watts".to_owned(),
        sparse_override_int(
            i64::from(USER_POWER_LIMIT_MIN_WATTS),
            i64::from(USER_POWER_LIMIT_MAX_WATTS),
        ),
    );
    props.insert(
        "CpuPl2Watts".to_owned(),
        sparse_override_int(
            i64::from(USER_POWER_LIMIT_MIN_WATTS),
            i64::from(USER_POWER_LIMIT_MAX_WATTS),
        ),
    );
    props.insert(
        "TauSeconds".to_owned(),
        sparse_override_int(0, i64::from(MAX_TAU_SECONDS)),
    );
    props.insert("ApplyCpuThermalLimit".to_owned(), bool_schema(Some(false)));
    props.insert(
        "CpuThermalLimitCelsius".to_owned(),
        sparse_override_int(50, 125),
    );
    props.insert("ApplyCpuBoost".to_owned(), bool_schema(Some(false)));
    props.insert("CpuBoostMode".to_owned(), sparse_override_int(0, 6));
    props.insert("LegacyCpuBoost".to_owned(), nullable_bool());
    props.insert(
        "ApplyCpuProcessorPolicy".to_owned(),
        bool_schema(Some(false)),
    );
    props.insert(
        "CpuPCoreMaxFrequencyMhz".to_owned(),
        sparse_override_int(0, 10_000),
    );
    props.insert(
        "CpuECoreMaxFrequencyMhz".to_owned(),
        sparse_override_int(0, 10_000),
    );
    props.insert("ApplyGpuLimits".to_owned(), bool_schema(Some(false)));
    props.insert("GpuPowerCapWatts".to_owned(), sparse_override_int(5, 999));
    props.insert(
        "GpuNominalPowerWatts".to_owned(),
        nullable_int_range(1, 999),
    );
    props.insert("ApplyWindowsPowerMode".to_owned(), bool_schema(Some(true)));
    props.insert(
        "WindowsPowerMode".to_owned(),
        sparse_override_enum(&WINDOWS_POWER_MODES),
    );
    obj_schema(props, None, true)
}

fn build_mode_fan_profile_schema() -> Value {
    let mut props = Map::new();
    props.insert(
        "ControlMode".to_owned(),
        enum_str_schema(&FAN_CONTROL_MODES, Some("Auto")),
    );
    props.insert("WmiCpuBoostPercent".to_owned(), sparse_override_int(0, 100));
    props.insert("WmiGpuBoostPercent".to_owned(), sparse_override_int(0, 100));
    props.insert(
        "SoftwareCurve".to_owned(),
        nullable_ref("CompactFanCurveTable"),
    );
    props.insert(
        "UnifiedNativePoints".to_owned(),
        nullable_ref("CompactFanPointTable"),
    );
    props.insert("NativeLeadInPercent".to_owned(), int_range(0, 100, Some(0)));
    props.insert(
        "NativeHysteresisCelsius".to_owned(),
        int_range(0, i64::from(MAX_HYSTERESIS_CELSIUS), Some(3)),
    );
    props.insert(
        "NativeTransitionCounter".to_owned(),
        int_range(0, 255, Some(255)),
    );
    props.insert("NativeFilterEnabled".to_owned(), bool_schema(Some(true)));
    props.insert(
        "NativeStages".to_owned(),
        nullable_ref("CompactNativeStageTable"),
    );
    props.insert(
        "SoftwareCurveAnchors".to_owned(),
        build_software_curve_anchors_schema(),
    );
    obj_schema(props, None, true)
}

fn build_mode_profile_schema() -> Value {
    let mut props = Map::new();
    props.insert("Tuning".to_owned(), ref_schema("ModeTuningProfile"));
    props.insert("Fan".to_owned(), ref_schema("ModeFanProfile"));
    obj_schema(props, None, true)
}

fn build_profiles_section_schema() -> Value {
    let mut props = Map::new();
    props.insert(
        "CustomMethod".to_owned(),
        enum_str_schema(&FAN_CONTROL_METHODS, Some("Software")),
    );
    props.insert(
        "InterpolationMode".to_owned(),
        nullable_int_enum_schema(&[0, 1]),
    );
    props.insert(
        "HysteresisCelsius".to_owned(),
        int_range(0, i64::from(MAX_HYSTERESIS_CELSIUS), Some(3)),
    );
    props.insert(
        "SoftwareResponseMode".to_owned(),
        enum_str_schema(&SOFTWARE_FAN_RESPONSE_MODES, Some("Balanced")),
    );
    props.insert("CoolBoostEnabled".to_owned(), nullable_bool());
    props.insert("FirmwareLinkedTargets".to_owned(), bool_schema(Some(false)));
    props.insert(
        "AdapterPowerLimitWatts".to_owned(),
        nullable_int_enum_schema(&ADAPTER_POWER_LIMITS),
    );
    props.insert("AdapterPowerPresetVersion".to_owned(), int_min(0, Some(0)));
    props.insert(
        "AdapterPowerLimitConfirmedWatts".to_owned(),
        nullable_int_enum_schema(&ADAPTER_POWER_LIMITS),
    );
    props.insert(
        "CpuThermalLimit".to_owned(),
        nullable_ref("CpuThermalLimitSettings"),
    );
    for mode in CANONICAL_MODE_ORDER {
        props.insert(mode.to_owned(), ref_schema("ModeProfile"));
    }
    obj_schema(props, None, true)
}

fn build_calibration_provenance_schema() -> Value {
    let mut props = Map::new();
    props.insert("model".to_owned(), nullable_string(None));
    props.insert("board_product".to_owned(), nullable_string(None));
    props.insert("bios_version".to_owned(), nullable_string(None));
    props.insert("ec_version".to_owned(), nullable_string(None));
    props.insert(
        "measured_at_utc".to_owned(),
        nullable_string(Some("date-time")),
    );
    obj_schema(props, Some(&PROVENANCE_KEYS), false)
}

fn build_fan_calibration_record_schema() -> Value {
    let mut props = Map::new();
    props.insert(
        "CpuMeasuredMaxRpm".to_owned(),
        nullable_int_range(1, i64::from(u16::MAX)),
    );
    props.insert(
        "GpuMeasuredMaxRpm".to_owned(),
        nullable_int_range(1, i64::from(u16::MAX)),
    );
    props.insert("Model".to_owned(), nullable_string(None));
    props.insert("BiosVersion".to_owned(), nullable_string(None));
    props.insert("EcVersion".to_owned(), nullable_string(None));
    props.insert(
        "MeasuredAtUtc".to_owned(),
        nullable_string(Some("date-time")),
    );
    obj_schema(props, None, false)
}

fn build_factory_mode_record_schema() -> Value {
    let mut props = Map::new();
    props.insert("ApplyCpuLimits".to_owned(), bool_schema(Some(false)));
    props.insert(
        "CpuPl1Watts".to_owned(),
        int_range(
            i64::from(FACTORY_POWER_LIMIT_MIN_WATTS),
            i64::from(FACTORY_POWER_LIMIT_MAX_WATTS),
            None,
        ),
    );
    props.insert(
        "CpuPl2Watts".to_owned(),
        int_range(
            i64::from(FACTORY_POWER_LIMIT_MIN_WATTS),
            i64::from(FACTORY_POWER_LIMIT_MAX_WATTS),
            None,
        ),
    );
    props.insert(
        "TauSeconds".to_owned(),
        int_range(0, i64::from(MAX_TAU_SECONDS), None),
    );
    props.insert("CpuBoostMode".to_owned(), nullable_int_range(0, 6));
    props.insert("LegacyCpuBoost".to_owned(), nullable_bool());
    props.insert(
        "GpuNominalPowerWatts".to_owned(),
        nullable_int_range(1, 999),
    );
    props.insert("GpuPowerCapWatts".to_owned(), nullable_int_range(5, 999));
    props.insert("ApplyWindowsPowerMode".to_owned(), bool_schema(Some(true)));
    props.insert(
        "WindowsPowerMode".to_owned(),
        nullable_enum_str_schema(&WINDOWS_POWER_MODES),
    );
    props.insert("ApplyCpuBoost".to_owned(), nullable_bool());
    props.insert("ApplyCpuProcessorPolicy".to_owned(), nullable_bool());
    props.insert(
        "CpuPCoreMaxFrequencyMhz".to_owned(),
        nullable_int_range(0, 10_000),
    );
    props.insert(
        "CpuECoreMaxFrequencyMhz".to_owned(),
        nullable_int_range(0, 10_000),
    );
    props.insert("ApplyGpuLimits".to_owned(), nullable_bool());
    obj_schema(props, Some(&FACTORY_MODE_REQUIRED_KEYS), true)
}

fn build_calibration_section_schema() -> Value {
    let mut factory_defaults = Map::new();
    factory_defaults.insert("type".to_owned(), Value::from("object"));
    factory_defaults.insert(
        "additionalProperties".to_owned(),
        ref_schema("FactoryModeRecord"),
    );
    let mut if_non_empty = Map::new();
    if_non_empty.insert("minProperties".to_owned(), Value::from(1));
    let mut then_required = Map::new();
    then_required.insert(
        "required".to_owned(),
        Value::Array(CORE_FACTORY_MODES.iter().map(|m| Value::from(*m)).collect()),
    );
    factory_defaults.insert("if".to_owned(), Value::Object(if_non_empty));
    factory_defaults.insert("then".to_owned(), Value::Object(then_required));

    let mut props = Map::new();
    props.insert("Provenance".to_owned(), ref_schema("CalibrationProvenance"));
    props.insert("FanMaxRpm".to_owned(), nullable_ref("FanCalibrationRecord"));
    props.insert("GpuBasePowerWatts".to_owned(), nullable_int_range(1, 999));
    props.insert("Erm4GpuProfilesSupported".to_owned(), nullable_bool());
    props.insert(
        "FactoryStaticCpuPl1Watts".to_owned(),
        nullable_int_range(
            i64::from(FACTORY_POWER_LIMIT_MIN_WATTS),
            i64::from(FACTORY_POWER_LIMIT_MAX_WATTS),
        ),
    );
    props.insert(
        "FactoryStaticCpuPl2Watts".to_owned(),
        nullable_int_range(
            i64::from(FACTORY_POWER_LIMIT_MIN_WATTS),
            i64::from(FACTORY_POWER_LIMIT_MAX_WATTS),
        ),
    );
    props.insert(
        "DiscoveryCache".to_owned(),
        nullable_ref("EcDiscoveryCache"),
    );
    props.insert(
        "FactoryDefaults".to_owned(),
        Value::Object(factory_defaults),
    );

    let mut schema = match obj_schema(props, None, true) {
        Value::Object(m) => m,
        _ => unreachable!(),
    };
    let require_paired_int = |when_key: &str, then_key: &str| -> Value {
        let mut int_type = Map::new();
        int_type.insert("type".to_owned(), Value::from("integer"));

        let mut if_props = Map::new();
        if_props.insert(when_key.to_owned(), Value::Object(int_type.clone()));
        let mut if_clause = Map::new();
        if_clause.insert("properties".to_owned(), Value::Object(if_props));
        if_clause.insert(
            "required".to_owned(),
            Value::Array(vec![Value::from(when_key)]),
        );

        let mut then_props = Map::new();
        then_props.insert(then_key.to_owned(), Value::Object(int_type));
        let mut then_clause = Map::new();
        then_clause.insert("properties".to_owned(), Value::Object(then_props));
        then_clause.insert(
            "required".to_owned(),
            Value::Array(vec![Value::from(then_key)]),
        );

        let mut rule = Map::new();
        rule.insert("if".to_owned(), Value::Object(if_clause));
        rule.insert("then".to_owned(), Value::Object(then_clause));
        Value::Object(rule)
    };
    schema.insert(
        "allOf".to_owned(),
        Value::Array(vec![
            require_paired_int("FactoryStaticCpuPl1Watts", "FactoryStaticCpuPl2Watts"),
            require_paired_int("FactoryStaticCpuPl2Watts", "FactoryStaticCpuPl1Watts"),
        ]),
    );
    Value::Object(schema)
}

fn build_ec_discovery_cache_schema() -> Value {
    let mut props = Map::new();
    props.insert("ProductName".to_owned(), nullable_string(None));
    props.insert("BoardProduct".to_owned(), nullable_string(None));
    props.insert("BiosVersion".to_owned(), nullable_string(None));
    props.insert("EcVersion".to_owned(), nullable_string(None));
    props.insert("EramBase".to_owned(), nullable_int_min(0));
    props.insert("MchbarBase".to_owned(), nullable_int_min(0));
    props.insert("FanVariantBit".to_owned(), nullable_int_range(0, 7));
    obj_schema(props, None, false)
}

fn build_policy_owned_value_schema() -> Value {
    let mut props = Map::new();
    props.insert("Original".to_owned(), int_min(0, None));
    props.insert("Applied".to_owned(), int_min(0, None));
    props.insert("PriorApplied".to_owned(), nullable_int_min(0));
    obj_schema(props, Some(&["Original", "Applied"]), false)
}

fn build_policy_entry_schema() -> Value {
    let mut props = Map::new();
    props.insert("Scheme".to_owned(), string_schema(None, None, None));
    props.insert("Setting".to_owned(), string_schema(None, None, None));
    props.insert(
        "Ac".to_owned(),
        nullable_ref("ProcessorPolicyOwnedValueState"),
    );
    props.insert(
        "Dc".to_owned(),
        nullable_ref("ProcessorPolicyOwnedValueState"),
    );
    obj_schema(props, Some(&["Scheme", "Setting"]), false)
}

fn build_policy_snapshot_schema() -> Value {
    let mut entries = Map::new();
    entries.insert("type".to_owned(), Value::from("array"));
    entries.insert(
        "items".to_owned(),
        ref_schema("ProcessorPolicySnapshotEntryState"),
    );
    let mut props = Map::new();
    props.insert("Entries".to_owned(), Value::Object(entries));
    props.insert("RefreshPending".to_owned(), bool_schema(Some(false)));
    obj_schema(props, None, false)
}

fn build_intel_epo_override_schema() -> Value {
    let mut props = Map::new();
    props.insert(
        "SourceDriverStorePath".to_owned(),
        string_schema(None, None, None),
    );
    props.insert(
        "SourceOemSha256".to_owned(),
        string_schema(None, None, None),
    );
    props.insert(
        "GeneratedOverrideSha256".to_owned(),
        string_schema(None, None, None),
    );
    props.insert(
        "HadPreExistingExternalOverride".to_owned(),
        bool_schema(Some(false)),
    );
    props.insert(
        "PreExistingExternalOverrideBase64".to_owned(),
        nullable_string(None),
    );
    props.insert("PendingApply".to_owned(), bool_schema(Some(false)));
    obj_schema(props, None, false)
}

fn build_session_section_schema() -> Value {
    let mut props = Map::new();
    props.insert(
        "ActivePowerMode".to_owned(),
        int_enum_schema(&POWER_MODE_IDS, Some(1)),
    );
    props.insert(
        "AcPowerMode".to_owned(),
        int_enum_schema(&POWER_MODE_IDS, Some(1)),
    );
    props.insert(
        "BatteryPowerMode".to_owned(),
        int_enum_schema(&POWER_MODE_IDS, Some(6)),
    );
    props.insert(
        "GpuModePreference".to_owned(),
        int_enum_schema(&[0, 1, 2], Some(1)),
    );
    props.insert(
        "ProcessorPolicySnapshot".to_owned(),
        nullable_ref("ProcessorPolicySnapshotState"),
    );
    props.insert(
        "IntelEpoOverride".to_owned(),
        nullable_ref("IntelEpoOverrideState"),
    );
    obj_schema(props, None, true)
}

fn build_game_profile_schema() -> Value {
    let mut runtime_execs = Map::new();
    runtime_execs.insert("type".to_owned(), Value::from("array"));
    runtime_execs.insert("items".to_owned(), string_schema(None, None, None));

    let mut props = Map::new();
    props.insert("Id".to_owned(), string_schema(None, None, None));
    props.insert("ExecutablePath".to_owned(), string_schema(None, None, None));
    props.insert("DisplayName".to_owned(), string_schema(None, None, None));
    props.insert(
        "PowerMode".to_owned(),
        int_enum_schema(&POWER_MODE_IDS, Some(5)),
    );
    props.insert("Enabled".to_owned(), bool_schema(Some(true)));
    props.insert("IsFavorite".to_owned(), bool_schema(Some(false)));
    props.insert(
        "DateAddedUtc".to_owned(),
        nullable_string(Some("date-time")),
    );
    props.insert(
        "LastPlayedUtc".to_owned(),
        nullable_string(Some("date-time")),
    );
    props.insert(
        "ApplyWindowsPowerMode".to_owned(),
        bool_schema(Some(false)),
    );
    props.insert(
        "WindowsPowerMode".to_owned(),
        nullable_enum_str_schema(&WINDOWS_POWER_MODES),
    );
    props.insert("ApplyFanOverride".to_owned(), bool_schema(Some(false)));
    props.insert(
        "FanMode".to_owned(),
        enum_str_schema(&FAN_CONTROL_MODES, Some("Auto")),
    );
    props.insert("ApplyCpuLimits".to_owned(), bool_schema(Some(false)));
    props.insert(
        "CpuPl1Watts".to_owned(),
        nullable_int_range(
            i64::from(USER_POWER_LIMIT_MIN_WATTS),
            i64::from(USER_POWER_LIMIT_MAX_WATTS),
        ),
    );
    props.insert(
        "CpuPl2Watts".to_owned(),
        nullable_int_range(
            i64::from(USER_POWER_LIMIT_MIN_WATTS),
            i64::from(USER_POWER_LIMIT_MAX_WATTS),
        ),
    );
    props.insert(
        "TauSeconds".to_owned(),
        nullable_int_range(0, i64::from(MAX_TAU_SECONDS)),
    );
    props.insert(
        "ApplyCpuThermalLimit".to_owned(),
        bool_schema(Some(false)),
    );
    props.insert(
        "CpuThermalLimitCelsius".to_owned(),
        nullable_int_range(50, 125),
    );
    props.insert("ApplyGpuLimits".to_owned(), bool_schema(Some(false)));
    props.insert("GpuPowerCapWatts".to_owned(), nullable_int_range(5, 999));
    props.insert("ApplyCpuBoost".to_owned(), bool_schema(Some(false)));
    props.insert("CpuBoostMode".to_owned(), nullable_int_range(0, 6));
    props.insert(
        "ApplyCpuProcessorPolicy".to_owned(),
        bool_schema(Some(false)),
    );
    props.insert(
        "CpuPCoreMaxFrequencyMhz".to_owned(),
        nullable_int_range(0, 10_000),
    );
    props.insert(
        "CpuECoreMaxFrequencyMhz".to_owned(),
        nullable_int_range(0, 10_000),
    );
    props.insert(
        "RuntimeExecutables".to_owned(),
        Value::Object(runtime_execs),
    );
    props.insert("LaunchTarget".to_owned(), nullable_string(None));
    props.insert("LaunchArguments".to_owned(), nullable_string(None));
    props.insert("WorkingDirectory".to_owned(), nullable_string(None));
    props.insert("RunAsAdministrator".to_owned(), bool_schema(Some(false)));
    props.insert("SteamAppId".to_owned(), nullable_int_unbounded());
    props.insert(
        "Store".to_owned(),
        nullable_enum_str_schema(&GAME_STORE_PLATFORMS),
    );
    props.insert("StoreId".to_owned(), nullable_string(None));
    props.insert("InstallDirectory".to_owned(), nullable_string(None));
    props.insert("CustomArtworkPath".to_owned(), nullable_string(None));
    props.insert("CachedArtworkPath".to_owned(), nullable_string(None));
    props.insert(
        "CachedLandscapeArtworkPath".to_owned(),
        nullable_string(None),
    );
    obj_schema(props, None, true)
}

fn build_games_section_schema() -> Value {
    let mut scan_dirs = Map::new();
    scan_dirs.insert("type".to_owned(), Value::from("array"));
    scan_dirs.insert("items".to_owned(), string_schema(None, None, None));

    let mut forbidden_key = Map::new();
    forbidden_key.insert("not".to_owned(), Value::Object(Map::new()));
    forbidden_key.insert(
        "description".to_owned(),
        Value::from(
            "Forbidden in SchemaVersion 5. Plaintext SteamGridDB API keys must never be persisted; use SteamGridDbApiKeyProtected (Windows DPAPI CurrentUser Base64).",
        ),
    );

    let mut profiles = Map::new();
    profiles.insert("type".to_owned(), Value::from("array"));
    profiles.insert("maxItems".to_owned(), Value::from(MAX_GAME_PROFILES));
    profiles.insert("items".to_owned(), ref_schema("GameProfile"));

    let mut props = Map::new();
    props.insert("Enabled".to_owned(), bool_schema(Some(true)));
    props.insert(
        "ShowPerformanceModeControl".to_owned(),
        bool_schema(Some(true)),
    );
    props.insert("ShowCpuBoostControl".to_owned(), bool_schema(Some(true)));
    props.insert(
        "ShowCpuPowerLimitControl".to_owned(),
        bool_schema(Some(true)),
    );
    props.insert(
        "ShowGpuPowerLimitControl".to_owned(),
        bool_schema(Some(true)),
    );
    props.insert("ScanDirectories".to_owned(), Value::Object(scan_dirs));
    props.insert("ArtworkCacheEnabled".to_owned(), bool_schema(Some(true)));
    props.insert("SteamGridDbApiKey".to_owned(), Value::Object(forbidden_key));
    props.insert(
        "SteamGridDbApiKeyProtected".to_owned(),
        nullable_string(None),
    );
    props.insert("Profiles".to_owned(), Value::Object(profiles));

    let mut schema = match obj_schema(props, None, true) {
        Value::Object(m) => m,
        _ => unreachable!(),
    };
    let mut pattern_props = Map::new();
    pattern_props.insert(FORBIDDEN_API_KEY_PATTERN.to_owned(), Value::Bool(false));
    schema.insert("patternProperties".to_owned(), Value::Object(pattern_props));
    Value::Object(schema)
}

fn build_keyboard_lighting_schema() -> Value {
    let mut zone_brightness = Map::new();
    zone_brightness.insert(
        "type".to_owned(),
        Value::Array(vec![Value::from("array"), Value::from("null")]),
    );
    zone_brightness.insert("items".to_owned(), int_range(0, 100, None));

    let mut zone_base_colors = Map::new();
    zone_base_colors.insert(
        "type".to_owned(),
        Value::Array(vec![Value::from("array"), Value::from("null")]),
    );
    zone_base_colors.insert("items".to_owned(), hex_color_schema(None));

    let mut painted_keys = Map::new();
    painted_keys.insert(
        "type".to_owned(),
        Value::Array(vec![Value::from("object"), Value::from("null")]),
    );
    painted_keys.insert("additionalProperties".to_owned(), hex_color_schema(None));

    let mut props = Map::new();
    props.insert("Enabled".to_owned(), bool_schema(Some(true)));
    props.insert("Direction".to_owned(), nullable_int_range(0, 5));
    props.insert("Brightness".to_owned(), int_range(0, 100, Some(100)));
    props.insert("Speed".to_owned(), int_range(0, 100, Some(50)));
    props.insert(
        "BacklightTimeoutSeconds".to_owned(),
        int_range(0, 120, Some(30)),
    );
    props.insert(
        "SelectedColorHex".to_owned(),
        hex_color_schema(Some("#00AEC7")),
    );
    props.insert("SelectedZone".to_owned(), int_range(1, 4, Some(1)));
    props.insert("SyncZones".to_owned(), bool_schema(Some(false)));
    props.insert(
        "Zone1ColorHex".to_owned(),
        hex_color_schema(Some("#00AEC7")),
    );
    props.insert(
        "Zone2ColorHex".to_owned(),
        hex_color_schema(Some("#00AEC7")),
    );
    props.insert(
        "Zone3ColorHex".to_owned(),
        hex_color_schema(Some("#00E5FF")),
    );
    props.insert(
        "Zone4ColorHex".to_owned(),
        hex_color_schema(Some("#00E5FF")),
    );
    props.insert("ZoneBrightness".to_owned(), Value::Object(zone_brightness));
    props.insert("ZoneBaseColors".to_owned(), Value::Object(zone_base_colors));
    props.insert(
        "EffectTag".to_owned(),
        string_schema(Some("MODE"), None, None),
    );
    props.insert(
        "PresetTheme".to_owned(),
        string_schema(Some("Mode"), None, None),
    );
    props.insert(
        "SecondaryColorHex".to_owned(),
        hex_color_schema(Some("#FF0080")),
    );
    props.insert(
        "ThirdColorHex".to_owned(),
        hex_color_schema(Some("#8C00FF")),
    );
    props.insert(
        "FourthColorHex".to_owned(),
        hex_color_schema(Some("#00FF3C")),
    );
    props.insert("AutoColor".to_owned(), bool_schema(Some(false)));
    props.insert("OverlayEffectId".to_owned(), nullable_string(None));
    props.insert(
        "OverlayColorHex".to_owned(),
        hex_color_schema(Some("#FF0080")),
    );
    props.insert(
        "OverlaySecondaryColorHex".to_owned(),
        hex_color_schema(Some("#00AEC7")),
    );
    props.insert(
        "OverlayThirdColorHex".to_owned(),
        hex_color_schema(Some("#8C00FF")),
    );
    props.insert(
        "OverlayFourthColorHex".to_owned(),
        hex_color_schema(Some("#00FF3C")),
    );
    props.insert("OverlayAutoColor".to_owned(), bool_schema(Some(false)));
    props.insert("AnimationName".to_owned(), nullable_string(None));
    props.insert("PaintedKeys".to_owned(), Value::Object(painted_keys));
    obj_schema(props, None, true)
}

fn build_cover_lighting_schema() -> Value {
    let mut props = Map::new();
    props.insert("Enabled".to_owned(), bool_schema(Some(true)));
    props.insert("Mode".to_owned(), int_unbounded(Some(4)));
    props.insert("ColorHex".to_owned(), hex_color_schema(Some("#00AEC7")));
    props.insert("Brightness".to_owned(), int_range(0, 100, Some(100)));
    props.insert("Speed".to_owned(), int_range(0, 100, Some(50)));
    props.insert("SyncWithKeyboard".to_owned(), bool_schema(Some(false)));
    obj_schema(props, None, true)
}

fn build_device_lighting_schema() -> Value {
    let mut led_key = Map::new();
    led_key.insert("pattern".to_owned(), Value::from(LED_INDEX_KEY_PATTERN));
    let mut led_colors = Map::new();
    led_colors.insert("type".to_owned(), Value::from("object"));
    led_colors.insert("maxProperties".to_owned(), Value::from(1024));
    led_colors.insert("propertyNames".to_owned(), Value::Object(led_key));
    led_colors.insert("additionalProperties".to_owned(), hex_color_schema(None));

    let mut props = Map::new();
    props.insert("Enabled".to_owned(), bool_schema(Some(true)));
    props.insert("Mode".to_owned(), int_unbounded(Some(-2)));
    props.insert("Brightness".to_owned(), int_range(0, 100, Some(100)));
    props.insert("Speed".to_owned(), int_range(0, 100, Some(50)));
    props.insert(
        "AnimationSpeedLevel".to_owned(),
        nullable_int_range(0, i64::from(u16::MAX)),
    );
    props.insert("Direction".to_owned(), nullable_int_range(0, 5));
    props.insert("ColorHex".to_owned(), hex_color_schema(Some("#00AEC7")));
    props.insert(
        "SecondaryColorHex".to_owned(),
        hex_color_schema(Some("#FF0080")),
    );
    props.insert(
        "ThirdColorHex".to_owned(),
        hex_color_schema(Some("#8C00FF")),
    );
    props.insert(
        "FourthColorHex".to_owned(),
        hex_color_schema(Some("#00FF3C")),
    );
    props.insert("AutoColor".to_owned(), bool_schema(Some(false)));
    props.insert("SoftwareEffectId".to_owned(), nullable_string(None));
    props.insert("IndividualColors".to_owned(), bool_schema(Some(false)));
    props.insert("SyncLeds".to_owned(), bool_schema(Some(false)));
    props.insert("RandomColors".to_owned(), bool_schema(Some(false)));
    props.insert("LedColors".to_owned(), Value::Object(led_colors));
    props.insert("SyncWithKeyboard".to_owned(), bool_schema(Some(false)));
    obj_schema(props, None, true)
}

fn build_lighting_section_schema() -> Value {
    let mut pmc_keys = Map::new();
    pmc_keys.insert("minLength".to_owned(), Value::from(1));
    pmc_keys.insert("maxLength".to_owned(), Value::from(8));
    let mut pmc = Map::new();
    pmc.insert("type".to_owned(), Value::from("object"));
    pmc.insert("maxProperties".to_owned(), Value::from(32));
    pmc.insert("propertyNames".to_owned(), Value::Object(pmc_keys));
    pmc.insert("additionalProperties".to_owned(), hex_color_schema(None));

    let mut devices = Map::new();
    devices.insert("type".to_owned(), Value::from("object"));
    devices.insert(
        "maxProperties".to_owned(),
        Value::from(MAX_LIGHTING_DEVICES),
    );
    devices.insert(
        "additionalProperties".to_owned(),
        ref_schema("DeviceLightingConfig"),
    );

    let mut props = Map::new();
    props.insert("ModeBrightness".to_owned(), int_range(0, 100, Some(100)));
    props.insert("PowerModeColors".to_owned(), Value::Object(pmc));
    props.insert("Keyboard".to_owned(), ref_schema("KeyboardLightingConfig"));
    props.insert("Cover".to_owned(), ref_schema("CoverLightingConfig"));
    props.insert("Devices".to_owned(), Value::Object(devices));
    obj_schema(props, None, true)
}

fn build_core_ratio_settings_schema() -> Value {
    let mut props = Map::new();
    props.insert("MaxRatio".to_owned(), int_range(1, 255, None));
    obj_schema(props, Some(&["MaxRatio"]), false)
}

fn build_advanced_cpu_tuning_schema() -> Value {
    let mut p_cores = Map::new();
    p_cores.insert("type".to_owned(), Value::from("object"));
    p_cores.insert("minProperties".to_owned(), Value::from(1));
    p_cores.insert(
        "maxProperties".to_owned(),
        Value::from(MAX_ADVANCED_CPU_PCORES),
    );
    let mut pattern_props = Map::new();
    pattern_props.insert(
        PCORE_ORDINAL_KEY_PATTERN.to_owned(),
        ref_schema("CoreRatioSettings"),
    );
    p_cores.insert("patternProperties".to_owned(), Value::Object(pattern_props));
    p_cores.insert("additionalProperties".to_owned(), Value::Bool(false));

    let mut props = Map::new();
    props.insert("PCores".to_owned(), Value::Object(p_cores));
    obj_schema(props, Some(&["PCores"]), false)
}

// ---------------------------------------------------------------------------
// Schema JSON primitive helpers
// ---------------------------------------------------------------------------

fn obj_schema(props: Map<String, Value>, required: Option<&[&str]>, additional: bool) -> Value {
    let mut m = Map::new();
    m.insert("type".to_owned(), Value::from("object"));
    if let Some(req) = required {
        m.insert(
            "required".to_owned(),
            Value::Array(req.iter().map(|s| Value::from(*s)).collect()),
        );
    }
    m.insert("properties".to_owned(), Value::Object(props));
    m.insert("additionalProperties".to_owned(), Value::Bool(additional));
    Value::Object(m)
}

fn ref_schema(def_name: &str) -> Value {
    let mut m = Map::new();
    m.insert(
        "$ref".to_owned(),
        Value::from(format!("#/$defs/{def_name}")),
    );
    Value::Object(m)
}

fn nullable_ref(def_name: &str) -> Value {
    let mut null_schema = Map::new();
    null_schema.insert("type".to_owned(), Value::from("null"));
    let mut m = Map::new();
    m.insert(
        "oneOf".to_owned(),
        Value::Array(vec![ref_schema(def_name), Value::Object(null_schema)]),
    );
    Value::Object(m)
}

fn type_map(ty: &str, nullable: bool) -> Map<String, Value> {
    let mut m = Map::new();
    let ty_val = if nullable {
        Value::Array(vec![Value::from(ty), Value::from("null")])
    } else {
        Value::from(ty)
    };
    m.insert("type".to_owned(), ty_val);
    m
}

fn insert_default<T: Into<Value>>(m: &mut Map<String, Value>, default: Option<T>) {
    if let Some(d) = default {
        m.insert("default".to_owned(), d.into());
    }
}

fn int_schema(nullable: bool, min: Option<i64>, max: Option<i64>, default: Option<i64>) -> Value {
    let mut m = type_map("integer", nullable);
    if let Some(lo) = min {
        m.insert("minimum".to_owned(), Value::from(lo));
    }
    if let Some(hi) = max {
        m.insert("maximum".to_owned(), Value::from(hi));
    }
    insert_default(&mut m, default);
    Value::Object(m)
}

fn enum_schema<T: Copy + Into<Value>>(
    ty: &str,
    nullable: bool,
    values: &[T],
    default: Option<T>,
) -> Value {
    let mut m = type_map(ty, nullable);
    let mut vals: Vec<Value> = values.iter().map(|v| (*v).into()).collect();
    if nullable {
        vals.push(Value::Null);
    }
    m.insert("enum".to_owned(), Value::Array(vals));
    insert_default(&mut m, default);
    Value::Object(m)
}

fn sparse_override_schema(inner: Value) -> Value {
    let mut disabled = Map::new();
    disabled.insert("const".to_owned(), Value::from("disabled"));
    let mut null_schema = Map::new();
    null_schema.insert("type".to_owned(), Value::from("null"));
    let mut m = Map::new();
    m.insert(
        "oneOf".to_owned(),
        Value::Array(vec![
            inner,
            Value::Object(disabled),
            Value::Object(null_schema),
        ]),
    );
    Value::Object(m)
}

fn bool_schema(default: Option<bool>) -> Value {
    let mut m = type_map("boolean", false);
    insert_default(&mut m, default);
    Value::Object(m)
}

fn nullable_bool() -> Value {
    Value::Object(type_map("boolean", true))
}

fn string_schema(default: Option<&str>, format: Option<&str>, min_len: Option<usize>) -> Value {
    let mut m = type_map("string", false);
    if let Some(f) = format {
        m.insert("format".to_owned(), Value::from(f));
    }
    if let Some(n) = min_len {
        m.insert("minLength".to_owned(), Value::from(n));
    }
    insert_default(&mut m, default);
    Value::Object(m)
}

fn nullable_string(format: Option<&str>) -> Value {
    let mut m = type_map("string", true);
    if let Some(f) = format {
        m.insert("format".to_owned(), Value::from(f));
    }
    Value::Object(m)
}

fn hex_color_schema(default: Option<&str>) -> Value {
    let mut m = type_map("string", false);
    m.insert("pattern".to_owned(), Value::from(HEX_COLOR_PATTERN));
    insert_default(&mut m, default);
    Value::Object(m)
}

fn enum_str_schema(values: &[&str], default: Option<&str>) -> Value {
    enum_schema("string", false, values, default)
}

fn nullable_enum_str_schema(values: &[&str]) -> Value {
    enum_schema("string", true, values, None)
}

fn int_unbounded(default: Option<i64>) -> Value {
    int_schema(false, None, None, default)
}

fn nullable_int_unbounded() -> Value {
    int_schema(true, None, None, None)
}

fn int_min(min: i64, default: Option<i64>) -> Value {
    int_schema(false, Some(min), None, default)
}

fn nullable_int_min(min: i64) -> Value {
    int_schema(true, Some(min), None, None)
}

fn int_range(min: i64, max: i64, default: Option<i64>) -> Value {
    int_schema(false, Some(min), Some(max), default)
}

fn nullable_int_range(min: i64, max: i64) -> Value {
    int_schema(true, Some(min), Some(max), None)
}

fn nullable_number_range(min: f64, max: f64) -> Value {
    let mut map = Map::new();
    map.insert(
        "type".to_owned(),
        Value::Array(vec![Value::from("number"), Value::from("null")]),
    );
    map.insert("minimum".to_owned(), Value::from(min));
    map.insert("maximum".to_owned(), Value::from(max));
    Value::Object(map)
}

fn build_software_curve_anchors_schema() -> Value {
    let mut int_item = Map::new();
    int_item.insert("type".to_owned(), Value::from("integer"));

    let mut temps = Map::new();
    temps.insert("type".to_owned(), Value::from("array"));
    temps.insert("items".to_owned(), Value::Object(int_item));

    let mut bool_item = Map::new();
    bool_item.insert("type".to_owned(), Value::from("boolean"));

    let mut map = Map::new();
    map.insert(
        "type".to_owned(),
        Value::Array(vec![Value::from("array"), Value::from("null")]),
    );
    map.insert("minItems".to_owned(), Value::from(2));
    map.insert("maxItems".to_owned(), Value::from(2));
    map.insert(
        "prefixItems".to_owned(),
        Value::Array(vec![Value::Object(bool_item), Value::Object(temps)]),
    );
    map.insert("items".to_owned(), Value::Bool(false));
    Value::Object(map)
}

fn int_enum_schema(values: &[i64], default: Option<i64>) -> Value {
    enum_schema("integer", false, values, default)
}

fn nullable_int_enum_schema(values: &[i64]) -> Value {
    enum_schema("integer", true, values, None)
}

fn sparse_override_int(min: i64, max: i64) -> Value {
    sparse_override_schema(int_range(min, max, None))
}

fn sparse_override_enum(values: &[&str]) -> Value {
    sparse_override_schema(enum_str_schema(values, None))
}

// ---------------------------------------------------------------------------
// Pure-Rust SchemaVersion 5 document validator
// ---------------------------------------------------------------------------

/// Validates a parsed JSON value against the `SchemaVersion = 5` contract.
///
/// Returns an empty `Vec` when valid, or one diagnostic string per violation.
/// Checks:
/// - required integer `SchemaVersion == 5` (no case-insensitive duplicates)
/// - known top-level section types (`object`)
/// - enum string values across all sections
/// - user PL1/PL2 bounds (`5..=250` W) without clamping `Calibration` (`5..=1000` W)
/// - compact fan curve, native point, and native stage table column counts and ranges
/// - forbidden plaintext `Games.SteamGridDbApiKey` (case-insensitive)
/// - closed object shapes (`additionalProperties: false` structs)
pub fn validate_v5_document(value: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    let Some(root) = value.as_object() else {
        errors.push("root must be a JSON object".to_owned());
        return errors;
    };

    let sv_keys: Vec<(&String, &Value)> = root
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("SchemaVersion"))
        .collect();
    match sv_keys.as_slice() {
        [] => errors.push("SchemaVersion: required property is missing".to_owned()),
        [(_, v)] => match exact_i64(v) {
            Some(n) if n == i64::from(CONFIG_SCHEMA_VERSION) => {}
            Some(n) => errors.push(format!(
                "SchemaVersion: expected {CONFIG_SCHEMA_VERSION}, got {n}"
            )),
            None => errors.push("SchemaVersion: must be an integer equal to 5".to_owned()),
        },
        _ => errors.push("SchemaVersion: duplicate case-insensitive key at root".to_owned()),
    }

    for section in KNOWN_ROOT_SECTIONS {
        if let Some(val) = root.get(section)
            && !val.is_object()
        {
            errors.push(format!("{section}: must be a JSON object"));
        }
    }

    if let Some(obj) = root.get("General").and_then(Value::as_object) {
        validate_general(obj, &mut errors);
    }
    if let Some(obj) = root.get("Display").and_then(Value::as_object) {
        validate_display(obj, &mut errors);
    }
    if let Some(obj) = root.get("Battery").and_then(Value::as_object) {
        validate_battery(obj, &mut errors);
    }
    if let Some(obj) = root.get("Hotkeys").and_then(Value::as_object) {
        validate_hotkeys(obj, &mut errors);
    }
    if let Some(obj) = root.get("Overlay").and_then(Value::as_object) {
        validate_overlay(obj, &mut errors);
    }
    if let Some(obj) = root.get("Profiles").and_then(Value::as_object) {
        validate_profiles(obj, &mut errors);
    }
    if let Some(obj) = root.get("Calibration").and_then(Value::as_object) {
        validate_calibration(obj, &mut errors);
    }
    if let Some(obj) = root.get("Session").and_then(Value::as_object) {
        validate_session(obj, &mut errors);
    }
    if let Some(obj) = root.get("Games").and_then(Value::as_object) {
        validate_games(obj, &mut errors);
    }
    if let Some(obj) = root.get("Lighting").and_then(Value::as_object) {
        validate_lighting(obj, &mut errors);
    }
    if let Some(val) = root.get("AdvancedCpuTuning")
        && !val.is_null()
    {
        validate_advanced_cpu_tuning(val, &mut errors);
    }

    errors
}

fn validate_advanced_cpu_tuning(value: &Value, errors: &mut Vec<String>) {
    let Some(obj) = value.as_object() else {
        errors.push("AdvancedCpuTuning: must be a JSON object or null".to_owned());
        return;
    };
    reject_unknown_keys(obj, &["PCores"], "AdvancedCpuTuning", errors);
    let Some(p_cores_val) = obj.get("PCores") else {
        errors.push("AdvancedCpuTuning.PCores: required property is missing".to_owned());
        return;
    };
    let Some(p_cores) = p_cores_val.as_object() else {
        errors.push("AdvancedCpuTuning.PCores: must be a JSON object".to_owned());
        return;
    };
    if p_cores.is_empty() || p_cores.len() > MAX_ADVANCED_CPU_PCORES {
        errors.push(format!(
            "AdvancedCpuTuning.PCores: must contain 1..={MAX_ADVANCED_CPU_PCORES} entries"
        ));
    }
    for (ordinal, entry_val) in p_cores {
        let valid_ord = ordinal
            .parse::<usize>()
            .ok()
            .is_some_and(|idx| idx < MAX_ADVANCED_CPU_PCORES && ordinal == &idx.to_string());
        if !valid_ord {
            errors.push(format!(
                "AdvancedCpuTuning.PCores.{ordinal}: invalid ordinal (expected canonical '0'..'15')"
            ));
            continue;
        }
        let Some(entry) = entry_val.as_object() else {
            errors.push(format!(
                "AdvancedCpuTuning.PCores.{ordinal}: must be a JSON object"
            ));
            continue;
        };
        let path = format!("AdvancedCpuTuning.PCores.{ordinal}");
        reject_unknown_keys(entry, &["MaxRatio"], &path, errors);
        match entry.get("MaxRatio") {
            None => errors.push(format!("{path}.MaxRatio: required property is missing")),
            Some(v) => match exact_i64(v) {
                Some(r) if (1..=255).contains(&r) => {}
                Some(r) => errors.push(format!("{path}.MaxRatio: expected 1..=255, got {r}")),
                None => errors.push(format!("{path}.MaxRatio: must be an integer")),
            },
        }
    }
}

fn validate_general(obj: &Map<String, Value>, errors: &mut Vec<String>) {
    check_opt_string(obj, "Language", "General.Language", errors);
    check_opt_enum(
        obj,
        "TemperatureUnit",
        &TEMPERATURE_UNITS,
        "General.TemperatureUnit",
        errors,
    );
    check_opt_enum(obj, "Theme", &APP_THEMES, "General.Theme", errors);
    check_opt_enum(
        obj,
        "AccentMode",
        &ACCENT_MODES,
        "General.AccentMode",
        errors,
    );
    check_opt_hex(
        obj,
        "CustomAccentColor",
        "General.CustomAccentColor",
        errors,
    );
    if let Some(val) = obj.get("CustomTheme")
        && !val.is_null()
    {
        match val.as_object() {
            Some(pal) => {
                reject_unknown_keys(
                    pal,
                    &APPLICATION_PALETTE_KEYS,
                    "General.CustomTheme",
                    errors,
                );
                for key in APPLICATION_PALETTE_KEYS {
                    match pal.get(key) {
                        Some(v) => {
                            if !v.as_str().is_some_and(themes::is_rgb_hex) {
                                errors.push(format!(
                                    "General.CustomTheme.{key}: must be a #RRGGBB hex string"
                                ));
                            }
                        }
                        None => errors.push(format!(
                            "General.CustomTheme.{key}: required property is missing"
                        )),
                    }
                }
            }
            None => errors.push("General.CustomTheme: must be an object or null".to_owned()),
        }
    }
    check_opt_enum(
        obj,
        "ModeKeyBehavior",
        &MODE_KEY_BEHAVIORS,
        "General.ModeKeyBehavior",
        errors,
    );
    check_opt_enum(
        obj,
        "UpdateCheckFrequency",
        &UPDATE_FREQUENCIES,
        "General.UpdateCheckFrequency",
        errors,
    );
    check_opt_bool(
        obj,
        "HardwareTuningEnabled",
        "General.HardwareTuningEnabled",
        errors,
    );
    check_opt_bool(obj, "DebugLogging", "General.DebugLogging", errors);
    check_opt_nullable_string(
        obj,
        "LastUpdateCheckUtc",
        "General.LastUpdateCheckUtc",
        errors,
    );
    check_opt_nullable_string(
        obj,
        "LastUpdateCheckVersion",
        "General.LastUpdateCheckVersion",
        errors,
    );
    check_opt_nullable_string(
        obj,
        "SkippedUpdateVersion",
        "General.SkippedUpdateVersion",
        errors,
    );
    check_opt_nullable_bool(obj, "StartMinimized", "General.StartMinimized", errors);
    check_opt_nullable_bool(
        obj,
        "MinimizeToTrayOnClose",
        "General.MinimizeToTrayOnClose",
        errors,
    );
    check_opt_nullable_enum(
        obj,
        "BackdropMode",
        &BACKDROP_MODES,
        "General.BackdropMode",
        errors,
    );
    check_opt_nullable_bool(obj, "ReducedMotion", "General.ReducedMotion", errors);
}

fn validate_display(obj: &Map<String, Value>, errors: &mut Vec<String>) {
    check_opt_bool(obj, "AutoRefreshRate", "Display.AutoRefreshRate", errors);
    check_opt_nullable_bool(
        obj,
        "LcdOverdriveSupported",
        "Display.LcdOverdriveSupported",
        errors,
    );
    check_opt_bool(
        obj,
        "LcdOverdriveEnabled",
        "Display.LcdOverdriveEnabled",
        errors,
    );
}

fn validate_battery(obj: &Map<String, Value>, errors: &mut Vec<String>) {
    check_opt_int_enum(
        obj,
        "UsbPowerOffChargingCutoffPercent",
        &USB_CHARGING_CUTOFFS,
        "Battery.UsbPowerOffChargingCutoffPercent",
        errors,
    );
    check_opt_bool(
        obj,
        "ChargeLimitEnabled",
        "Battery.ChargeLimitEnabled",
        errors,
    );
    check_opt_nullable_string(
        obj,
        "LastCalibratedUtc",
        "Battery.LastCalibratedUtc",
        errors,
    );
    check_opt_bool(
        obj,
        "CalibrationInProgress",
        "Battery.CalibrationInProgress",
        errors,
    );
}

fn validate_hotkeys(obj: &Map<String, Value>, errors: &mut Vec<String>) {
    for name in [
        "Dashboard",
        "Games",
        "Overlay",
        "Eco",
        "Quiet",
        "Balanced",
        "Performance",
        "Turbo",
        "ModeKey",
    ] {
        check_opt_nullable_string(obj, name, &format!("Hotkeys.{name}"), errors);
    }
    if let Some(val) = obj.get("PredatorKeys") {
        match val.as_object() {
            Some(pk) => {
                reject_unknown_keys(pk, &PREDATOR_KEY_FIELDS, "Hotkeys.PredatorKeys", errors);
                for key in PREDATOR_KEY_FIELDS {
                    check_opt_int_range(
                        pk,
                        key,
                        8,
                        226,
                        &format!("Hotkeys.PredatorKeys.{key}"),
                        errors,
                    );
                }
            }
            None => errors.push("Hotkeys.PredatorKeys: must be an object".to_owned()),
        }
    }
}

fn validate_overlay_slots(
    obj: &Map<String, Value>,
    path_prefix: &str,
    errors: &mut Vec<String>,
) {
    if let Some(val) = obj.get("Slots") {
        match val.as_array() {
            Some(slots) => {
                if slots.is_empty() || slots.len() > MAX_OVERLAY_SLOTS {
                    errors.push(format!(
                        "{path_prefix}.Slots: length must be 1..={MAX_OVERLAY_SLOTS}, got {}",
                        slots.len()
                    ));
                }
                for (idx, item) in slots.iter().enumerate() {
                    let path = format!("{path_prefix}.Slots[{idx}]");
                    match item.as_object() {
                        Some(slot) => {
                            reject_unknown_keys(slot, &OVERLAY_SLOT_KEYS, &path, errors);
                            check_opt_nullable_int_min(
                                slot,
                                "Row",
                                0,
                                &format!("{path}.Row"),
                                errors,
                            );
                            check_opt_nullable_int_min(
                                slot,
                                "Column",
                                0,
                                &format!("{path}.Column"),
                                errors,
                            );
                            check_opt_enum(
                                slot,
                                "CpuMetric",
                                &CPU_METRICS,
                                &format!("{path}.CpuMetric"),
                                errors,
                            );
                            check_opt_enum(
                                slot,
                                "GpuMetric",
                                &GPU_METRICS,
                                &format!("{path}.GpuMetric"),
                                errors,
                            );
                            check_opt_bool(slot, "ShowGraph", &format!("{path}.ShowGraph"), errors);
                        }
                        None => errors.push(format!("{path}: must be an object")),
                    }
                }
            }
            None => errors.push(format!("{path_prefix}.Slots: must be an array")),
        }
    }
}

fn validate_overlay_design_override(
    obj: &Map<String, Value>,
    prefix: &str,
    errors: &mut Vec<String>,
) {
    reject_unknown_keys(obj, &OVERLAY_DESIGN_OVERRIDE_KEYS, prefix, errors);
    check_opt_enum(
        obj,
        "Theme",
        &OVERLAY_THEMES,
        &format!("{prefix}.Theme"),
        errors,
    );
    check_opt_int_range(
        obj,
        "ScalePercent",
        50,
        200,
        &format!("{prefix}.ScalePercent"),
        errors,
    );
    check_opt_int_range(
        obj,
        "BackgroundOpacityPercent",
        0,
        100,
        &format!("{prefix}.BackgroundOpacityPercent"),
        errors,
    );
    check_opt_int_range(
        obj,
        "TextOpacityPercent",
        0,
        100,
        &format!("{prefix}.TextOpacityPercent"),
        errors,
    );
    check_opt_int_range(
        obj,
        "CornerRadiusPixels",
        0,
        16,
        &format!("{prefix}.CornerRadiusPixels"),
        errors,
    );
    check_opt_bool(
        obj,
        "ShowBackgroundShading",
        &format!("{prefix}.ShowBackgroundShading"),
        errors,
    );
    check_opt_bool(obj, "ShowFps", &format!("{prefix}.ShowFps"), errors);
    check_opt_bool(
        obj,
        "ShowCpuMetrics",
        &format!("{prefix}.ShowCpuMetrics"),
        errors,
    );
    check_opt_bool(
        obj,
        "ShowGpuMetrics",
        &format!("{prefix}.ShowGpuMetrics"),
        errors,
    );
    check_opt_bool(obj, "ShowHeaders", &format!("{prefix}.ShowHeaders"), errors);
    check_opt_bool(obj, "ShowLabels", &format!("{prefix}.ShowLabels"), errors);
    check_opt_int_range(
        obj,
        "EntryGapPixels",
        0,
        24,
        &format!("{prefix}.EntryGapPixels"),
        errors,
    );
    check_opt_enum(
        obj,
        "PositionHorizontal",
        &POSITIONS_HORIZONTAL,
        &format!("{prefix}.PositionHorizontal"),
        errors,
    );
    check_opt_enum(
        obj,
        "PositionVertical",
        &POSITIONS_VERTICAL,
        &format!("{prefix}.PositionVertical"),
        errors,
    );
    check_opt_enum(
        obj,
        "Orientation",
        &OVERLAY_ORIENTATIONS,
        &format!("{prefix}.Orientation"),
        errors,
    );
    validate_overlay_slots(obj, prefix, errors);
}

fn validate_overlay(obj: &Map<String, Value>, errors: &mut Vec<String>) {
    check_opt_enum(obj, "Theme", &OVERLAY_THEMES, "Overlay.Theme", errors);
    check_opt_bool(obj, "Enabled", "Overlay.Enabled", errors);
    check_opt_bool(obj, "ShowFps", "Overlay.ShowFps", errors);
    check_opt_int_range(obj, "ScalePercent", 50, 200, "Overlay.ScalePercent", errors);
    check_opt_int_range(
        obj,
        "BackgroundOpacityPercent",
        0,
        100,
        "Overlay.BackgroundOpacityPercent",
        errors,
    );
    check_opt_int_range(
        obj,
        "TextOpacityPercent",
        0,
        100,
        "Overlay.TextOpacityPercent",
        errors,
    );
    check_opt_hex(
        obj,
        "BackgroundColorHex",
        "Overlay.BackgroundColorHex",
        errors,
    );
    check_opt_hex(obj, "CpuTextColorHex", "Overlay.CpuTextColorHex", errors);
    check_opt_hex(obj, "GpuTextColorHex", "Overlay.GpuTextColorHex", errors);
    check_opt_int_range(
        obj,
        "CornerRadiusPixels",
        0,
        16,
        "Overlay.CornerRadiusPixels",
        errors,
    );
    check_opt_bool(
        obj,
        "ShowBackgroundShading",
        "Overlay.ShowBackgroundShading",
        errors,
    );
    check_opt_enum(
        obj,
        "PositionHorizontal",
        &POSITIONS_HORIZONTAL,
        "Overlay.PositionHorizontal",
        errors,
    );
    check_opt_enum(
        obj,
        "PositionVertical",
        &POSITIONS_VERTICAL,
        "Overlay.PositionVertical",
        errors,
    );
    check_opt_int(obj, "Anchor", "Overlay.Anchor", errors);
    check_opt_int(obj, "OffsetX", "Overlay.OffsetX", errors);
    check_opt_int(obj, "OffsetY", "Overlay.OffsetY", errors);
    check_opt_int(obj, "PositionOffsetX", "Overlay.PositionOffsetX", errors);
    check_opt_int(obj, "PositionOffsetY", "Overlay.PositionOffsetY", errors);
    check_opt_enum(
        obj,
        "Orientation",
        &OVERLAY_ORIENTATIONS,
        "Overlay.Orientation",
        errors,
    );
    check_opt_int_range(
        obj,
        "Columns",
        1,
        MAX_OVERLAY_SLOTS as i64,
        "Overlay.Columns",
        errors,
    );
    check_opt_int_range(obj, "Rows", 2, 2, "Overlay.Rows", errors);
    check_opt_bool(obj, "ShowHeaders", "Overlay.ShowHeaders", errors);
    check_opt_bool(obj, "ShowLabels", "Overlay.ShowLabels", errors);
    check_opt_bool(obj, "ShowCpuMetrics", "Overlay.ShowCpuMetrics", errors);
    check_opt_bool(obj, "ShowGpuMetrics", "Overlay.ShowGpuMetrics", errors);
    check_opt_int_range(
        obj,
        "EntryGapPixels",
        0,
        24,
        "Overlay.EntryGapPixels",
        errors,
    );
    validate_overlay_slots(obj, "Overlay", errors);
    check_opt_nullable_string(obj, "ActivePreset", "Overlay.ActivePreset", errors);
    if let Some(val) = obj.get("PresetOverrides") {
        match val.as_object() {
            Some(map) => {
                for (id, ov_val) in map {
                    let path = format!("Overlay.PresetOverrides.{id}");
                    match ov_val.as_object() {
                        Some(ov) => validate_overlay_design_override(ov, &path, errors),
                        None => errors.push(format!("{path}: must be an object")),
                    }
                }
            }
            None => errors.push("Overlay.PresetOverrides: must be an object".to_owned()),
        }
    }
    if let Some(val) = obj.get("CustomPresets") {
        match val.as_array() {
            Some(list) => {
                for (idx, item) in list.iter().enumerate() {
                    let path = format!("Overlay.CustomPresets[{idx}]");
                    match item.as_object() {
                        Some(preset) => {
                            reject_unknown_keys(
                                preset,
                                &CUSTOM_OVERLAY_PRESET_KEYS,
                                &path,
                                errors,
                            );
                            for req in CUSTOM_OVERLAY_PRESET_REQUIRED_KEYS {
                                match preset.get(req) {
                                    Some(v) if v.is_string() => {}
                                    Some(_) => {
                                        errors.push(format!("{path}.{req}: must be a string"));
                                    }
                                    None => {
                                        errors.push(format!("{path}.{req}: required"));
                                    }
                                }
                            }
                            if let Some(ov_val) = preset.get("Overrides") {
                                match ov_val.as_object() {
                                    Some(ov) => validate_overlay_design_override(
                                        ov,
                                        &format!("{path}.Overrides"),
                                        errors,
                                    ),
                                    None => {
                                        errors.push(format!("{path}.Overrides: must be an object"));
                                    }
                                }
                            }
                        }
                        None => errors.push(format!("{path}: must be an object")),
                    }
                }
            }
            None => errors.push("Overlay.CustomPresets: must be an array".to_owned()),
        }
    }
    check_opt_nullable_string(obj, "StudioPresetJson", "Overlay.StudioPresetJson", errors);
    check_opt_nullable_string(obj, "StudioThemeId", "Overlay.StudioThemeId", errors);
    if let Some(val) = obj.get("StudioThemeId")
        && let Some(s) = val.as_str()
        && s.trim().is_empty()
    {
        errors.push("Overlay.StudioThemeId: must be a non-empty string".to_owned());
    }
    check_opt_nullable_int_range(
        obj,
        "StudioOpacityPercent",
        0,
        100,
        "Overlay.StudioOpacityPercent",
        errors,
    );
    check_opt_nullable_number_range(
        obj,
        "StudioCornerRadiusDip",
        0.0,
        64.0,
        "Overlay.StudioCornerRadiusDip",
        errors,
    );
}

fn validate_profiles(obj: &Map<String, Value>, errors: &mut Vec<String>) {
    check_opt_enum(
        obj,
        "CustomMethod",
        &FAN_CONTROL_METHODS,
        "Profiles.CustomMethod",
        errors,
    );
    check_opt_nullable_int_enum(
        obj,
        "InterpolationMode",
        &[0, 1],
        "Profiles.InterpolationMode",
        errors,
    );
    check_opt_int_range(
        obj,
        "HysteresisCelsius",
        0,
        i64::from(MAX_HYSTERESIS_CELSIUS),
        "Profiles.HysteresisCelsius",
        errors,
    );
    check_opt_enum(
        obj,
        "SoftwareResponseMode",
        &SOFTWARE_FAN_RESPONSE_MODES,
        "Profiles.SoftwareResponseMode",
        errors,
    );
    check_opt_nullable_bool(obj, "CoolBoostEnabled", "Profiles.CoolBoostEnabled", errors);
    check_opt_bool(
        obj,
        "FirmwareLinkedTargets",
        "Profiles.FirmwareLinkedTargets",
        errors,
    );
    check_opt_nullable_int_enum(
        obj,
        "AdapterPowerLimitWatts",
        &ADAPTER_POWER_LIMITS,
        "Profiles.AdapterPowerLimitWatts",
        errors,
    );
    check_opt_int_min(
        obj,
        "AdapterPowerPresetVersion",
        0,
        "Profiles.AdapterPowerPresetVersion",
        errors,
    );
    check_opt_nullable_int_enum(
        obj,
        "AdapterPowerLimitConfirmedWatts",
        &ADAPTER_POWER_LIMITS,
        "Profiles.AdapterPowerLimitConfirmedWatts",
        errors,
    );
    if let Some(val) = obj.get("CpuThermalLimit")
        && !val.is_null()
    {
        match val.as_object() {
            Some(ctl) => {
                reject_unknown_keys(
                    ctl,
                    &CPU_THERMAL_SETTINGS_KEYS,
                    "Profiles.CpuThermalLimit",
                    errors,
                );
                check_opt_bool(ctl, "Enabled", "Profiles.CpuThermalLimit.Enabled", errors);
                check_opt_nullable_int(
                    ctl,
                    "TargetCelsius",
                    "Profiles.CpuThermalLimit.TargetCelsius",
                    errors,
                );
                check_opt_bool(
                    ctl,
                    "RestorePending",
                    "Profiles.CpuThermalLimit.RestorePending",
                    errors,
                );
                if let Some(bval) = ctl.get("Baseline")
                    && !bval.is_null()
                {
                    match bval.as_object() {
                        Some(base) => {
                            reject_unknown_keys(
                                base,
                                &CPU_THERMAL_BASELINE_KEYS,
                                "Profiles.CpuThermalLimit.Baseline",
                                errors,
                            );
                            for req in CPU_THERMAL_BASELINE_KEYS {
                                if !base.contains_key(req) {
                                    errors.push(format!(
                                        "Profiles.CpuThermalLimit.Baseline.{req}: required property is missing"
                                    ));
                                }
                            }
                            check_opt_string(
                                base,
                                "HardwareKey",
                                "Profiles.CpuThermalLimit.Baseline.HardwareKey",
                                errors,
                            );
                            check_opt_int(
                                base,
                                "TjMaxCelsius",
                                "Profiles.CpuThermalLimit.Baseline.TjMaxCelsius",
                                errors,
                            );
                            check_opt_int(
                                base,
                                "OffsetCelsius",
                                "Profiles.CpuThermalLimit.Baseline.OffsetCelsius",
                                errors,
                            );
                        }
                        None => errors.push(
                            "Profiles.CpuThermalLimit.Baseline: must be an object or null"
                                .to_owned(),
                        ),
                    }
                }
            }
            None => errors.push("Profiles.CpuThermalLimit: must be an object or null".to_owned()),
        }
    }

    for mode in CANONICAL_MODE_ORDER {
        if let Some(val) = obj.get(mode) {
            let path = format!("Profiles.{mode}");
            match val.as_object() {
                Some(mode_obj) => {
                    if let Some(tval) = mode_obj.get("Tuning") {
                        match tval.as_object() {
                            Some(t) => validate_mode_tuning(t, &format!("{path}.Tuning"), errors),
                            None => errors.push(format!("{path}.Tuning: must be an object")),
                        }
                    }
                    if let Some(fval) = mode_obj.get("Fan") {
                        match fval.as_object() {
                            Some(f) => validate_mode_fan(f, &format!("{path}.Fan"), errors),
                            None => errors.push(format!("{path}.Fan: must be an object")),
                        }
                    }
                }
                None => errors.push(format!("{path}: must be an object")),
            }
        }
    }
}

fn validate_mode_tuning(obj: &Map<String, Value>, path: &str, errors: &mut Vec<String>) {
    check_opt_bool(
        obj,
        "ApplyCpuLimits",
        &format!("{path}.ApplyCpuLimits"),
        errors,
    );
    check_sparse_override_int(
        obj,
        "CpuPl1Watts",
        i64::from(USER_POWER_LIMIT_MIN_WATTS),
        i64::from(USER_POWER_LIMIT_MAX_WATTS),
        &format!("{path}.CpuPl1Watts"),
        errors,
    );
    check_sparse_override_int(
        obj,
        "CpuPl2Watts",
        i64::from(USER_POWER_LIMIT_MIN_WATTS),
        i64::from(USER_POWER_LIMIT_MAX_WATTS),
        &format!("{path}.CpuPl2Watts"),
        errors,
    );
    check_sparse_override_int(
        obj,
        "TauSeconds",
        0,
        i64::from(MAX_TAU_SECONDS),
        &format!("{path}.TauSeconds"),
        errors,
    );
    check_opt_bool(
        obj,
        "ApplyCpuThermalLimit",
        &format!("{path}.ApplyCpuThermalLimit"),
        errors,
    );
    check_sparse_override_int(
        obj,
        "CpuThermalLimitCelsius",
        50,
        125,
        &format!("{path}.CpuThermalLimitCelsius"),
        errors,
    );
    check_opt_bool(
        obj,
        "ApplyCpuBoost",
        &format!("{path}.ApplyCpuBoost"),
        errors,
    );
    check_sparse_override_int(
        obj,
        "CpuBoostMode",
        0,
        6,
        &format!("{path}.CpuBoostMode"),
        errors,
    );
    check_opt_nullable_bool(
        obj,
        "LegacyCpuBoost",
        &format!("{path}.LegacyCpuBoost"),
        errors,
    );
    check_opt_bool(
        obj,
        "ApplyCpuProcessorPolicy",
        &format!("{path}.ApplyCpuProcessorPolicy"),
        errors,
    );
    check_sparse_override_int(
        obj,
        "CpuPCoreMaxFrequencyMhz",
        0,
        10_000,
        &format!("{path}.CpuPCoreMaxFrequencyMhz"),
        errors,
    );
    check_sparse_override_int(
        obj,
        "CpuECoreMaxFrequencyMhz",
        0,
        10_000,
        &format!("{path}.CpuECoreMaxFrequencyMhz"),
        errors,
    );
    check_opt_bool(
        obj,
        "ApplyGpuLimits",
        &format!("{path}.ApplyGpuLimits"),
        errors,
    );
    check_sparse_override_int(
        obj,
        "GpuPowerCapWatts",
        5,
        999,
        &format!("{path}.GpuPowerCapWatts"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "GpuNominalPowerWatts",
        1,
        999,
        &format!("{path}.GpuNominalPowerWatts"),
        errors,
    );
    check_opt_bool(
        obj,
        "ApplyWindowsPowerMode",
        &format!("{path}.ApplyWindowsPowerMode"),
        errors,
    );
    check_sparse_override_enum(
        obj,
        "WindowsPowerMode",
        &WINDOWS_POWER_MODES,
        &format!("{path}.WindowsPowerMode"),
        errors,
    );
}

fn validate_mode_fan(obj: &Map<String, Value>, path: &str, errors: &mut Vec<String>) {
    check_opt_enum(
        obj,
        "ControlMode",
        &FAN_CONTROL_MODES,
        &format!("{path}.ControlMode"),
        errors,
    );
    check_sparse_override_int(
        obj,
        "WmiCpuBoostPercent",
        0,
        100,
        &format!("{path}.WmiCpuBoostPercent"),
        errors,
    );
    check_sparse_override_int(
        obj,
        "WmiGpuBoostPercent",
        0,
        100,
        &format!("{path}.WmiGpuBoostPercent"),
        errors,
    );
    if let Some(val) = obj.get("SoftwareCurve")
        && !val.is_null()
    {
        validate_compact_fan_curve_value(val, &format!("{path}.SoftwareCurve"), errors);
    }
    if let Some(val) = obj.get("UnifiedNativePoints")
        && !val.is_null()
    {
        validate_compact_fan_points_value(val, &format!("{path}.UnifiedNativePoints"), errors);
    }
    check_opt_int_range(
        obj,
        "NativeLeadInPercent",
        0,
        100,
        &format!("{path}.NativeLeadInPercent"),
        errors,
    );
    check_opt_int_range(
        obj,
        "NativeHysteresisCelsius",
        0,
        i64::from(MAX_HYSTERESIS_CELSIUS),
        &format!("{path}.NativeHysteresisCelsius"),
        errors,
    );
    check_opt_int_range(
        obj,
        "NativeTransitionCounter",
        0,
        255,
        &format!("{path}.NativeTransitionCounter"),
        errors,
    );
    check_opt_bool(
        obj,
        "NativeFilterEnabled",
        &format!("{path}.NativeFilterEnabled"),
        errors,
    );
    if let Some(val) = obj.get("NativeStages")
        && !val.is_null()
    {
        validate_compact_native_stages_value(val, &format!("{path}.NativeStages"), errors);
    }
    if let Some(val) = obj.get("SoftwareCurveAnchors")
        && !val.is_null()
    {
        validate_software_curve_anchors_value(
            val,
            &format!("{path}.SoftwareCurveAnchors"),
            errors,
        );
    }
}

fn validate_software_curve_anchors_value(val: &Value, path: &str, errors: &mut Vec<String>) {
    let Some(arr) = val.as_array() else {
        errors.push(format!("{path}: must be a [bool, int[]] array or null"));
        return;
    };
    if arr.len() != 2 {
        errors.push(format!("{path}: expected 2 elements, got {}", arr.len()));
        return;
    }
    if !arr[0].is_boolean() {
        errors.push(format!("{path}[0]: must be a boolean"));
    }
    match arr[1].as_array() {
        Some(temps) => {
            for (idx, item) in temps.iter().enumerate() {
                if exact_i64(item).is_none() {
                    errors.push(format!("{path}[1][{idx}]: must be an integer"));
                }
            }
        }
        None => errors.push(format!("{path}[1]: must be an array of integers")),
    }
}

fn validate_compact_fan_curve_value(val: &Value, path: &str, errors: &mut Vec<String>) {
    let Some(obj) = val.as_object() else {
        errors.push(format!("{path}: must be an object or null"));
        return;
    };
    reject_unknown_keys(obj, &COMPACT_CURVE_KEYS, path, errors);
    for req in COMPACT_CURVE_KEYS {
        if !obj.contains_key(req) {
            errors.push(format!("{path}.{req}: required property is missing"));
        }
    }
    if let Some(cols) = obj.get("columns") {
        match cols.as_array() {
            Some(arr) if arr.len() == 4 && arr.iter().all(Value::is_string) => {}
            _ => errors.push(format!("{path}.columns: must be an array of 4 strings")),
        }
    }
    let is_boost = match obj.get("unit").and_then(Value::as_str) {
        Some("Rpm") => false,
        Some("BoostPercent") => true,
        Some(other) => {
            errors.push(format!(
                "{path}.unit: expected one of {FAN_TARGET_UNITS:?}, got '{other}'"
            ));
            false
        }
        None => {
            if obj.contains_key("unit") {
                errors.push(format!("{path}.unit: must be a string"));
            }
            false
        }
    };
    if let Some(rows_val) = obj.get("rows") {
        match rows_val.as_array() {
            Some(rows) if !rows.is_empty() => {
                let target_max = if is_boost { 100 } else { i64::from(u16::MAX) };
                let mut prev_cpu: Option<i64> = None;
                let mut prev_gpu: Option<i64> = None;
                for (idx, row_val) in rows.iter().enumerate() {
                    let Some(row) = row_val.as_array() else {
                        errors.push(format!(
                            "{path}.rows[{idx}]: must be an array of 4 integers"
                        ));
                        continue;
                    };
                    if row.len() != 4 {
                        errors.push(format!(
                            "{path}.rows[{idx}]: expected 4 columns, got {}",
                            row.len()
                        ));
                        continue;
                    }
                    let ints: Vec<Option<i64>> = row.iter().map(exact_i64).collect();
                    if let [Some(cpu_t), Some(gpu_t), Some(cpu_v), Some(gpu_v)] = ints.as_slice() {
                        if !(0..i64::from(DISABLED_TRIP_CELSIUS)).contains(cpu_t)
                            || prev_cpu.is_some_and(|p| *cpu_t <= p)
                        {
                            errors.push(format!(
                                "{path}.rows[{idx}][0]: CPU temperature must strictly increase in 0..=126"
                            ));
                        }
                        if !(0..i64::from(DISABLED_TRIP_CELSIUS)).contains(gpu_t)
                            || prev_gpu.is_some_and(|p| *gpu_t <= p)
                        {
                            errors.push(format!(
                                "{path}.rows[{idx}][1]: GPU temperature must strictly increase in 0..=126"
                            ));
                        }
                        if !(0..=target_max).contains(cpu_v) || !(0..=target_max).contains(gpu_v) {
                            errors.push(format!(
                                "{path}.rows[{idx}]: target values must be in 0..={target_max}"
                            ));
                        }
                        prev_cpu = Some(*cpu_t);
                        prev_gpu = Some(*gpu_t);
                    } else {
                        errors.push(format!(
                            "{path}.rows[{idx}]: all 4 entries must be integers"
                        ));
                    }
                }
            }
            Some(_) => errors.push(format!("{path}.rows: must contain at least 1 row")),
            None => errors.push(format!("{path}.rows: must be an array")),
        }
    }
}

fn validate_compact_fan_points_value(val: &Value, path: &str, errors: &mut Vec<String>) {
    let Some(obj) = val.as_object() else {
        errors.push(format!("{path}: must be an object or null"));
        return;
    };
    reject_unknown_keys(obj, &COMPACT_POINT_KEYS, path, errors);
    for req in COMPACT_POINT_KEYS {
        if !obj.contains_key(req) {
            errors.push(format!("{path}.{req}: required property is missing"));
        }
    }
    if let Some(cols) = obj.get("Columns") {
        match cols.as_array() {
            Some(arr) if arr.len() == 3 && arr.iter().all(Value::is_string) => {}
            _ => errors.push(format!("{path}.Columns: must be an array of 3 strings")),
        }
    }
    if let Some(rows_val) = obj.get("Rows") {
        match rows_val.as_array() {
            Some(rows) => {
                for (idx, row_val) in rows.iter().enumerate() {
                    let Some(row) = row_val.as_array() else {
                        errors.push(format!(
                            "{path}.Rows[{idx}]: must be an array of 3 integers"
                        ));
                        continue;
                    };
                    if row.len() != 3 {
                        errors.push(format!(
                            "{path}.Rows[{idx}]: expected 3 columns, got {}",
                            row.len()
                        ));
                        continue;
                    }
                    match (exact_i64(&row[0]), exact_i64(&row[1]), exact_i64(&row[2])) {
                        (Some(temp), Some(boost), Some(rpm)) => {
                            if !(0..i64::from(DISABLED_TRIP_CELSIUS)).contains(&temp) {
                                errors.push(format!(
                                    "{path}.Rows[{idx}][0]: TempC must be in 0..=126"
                                ));
                            }
                            if !(0..=100).contains(&boost) {
                                errors.push(format!(
                                    "{path}.Rows[{idx}][1]: BoostPct must be in 0..=100"
                                ));
                            }
                            if !(-1..=i64::from(u16::MAX)).contains(&rpm) {
                                errors.push(format!(
                                    "{path}.Rows[{idx}][2]: TargetRpm must be in -1..=65535"
                                ));
                            }
                        }
                        _ => errors.push(format!(
                            "{path}.Rows[{idx}]: all 3 entries must be integers"
                        )),
                    }
                }
            }
            None => errors.push(format!("{path}.Rows: must be an array")),
        }
    }
}

fn validate_compact_native_stages_value(val: &Value, path: &str, errors: &mut Vec<String>) {
    let Some(obj) = val.as_object() else {
        errors.push(format!("{path}: must be an object or null"));
        return;
    };
    reject_unknown_keys(obj, &COMPACT_STAGE_KEYS, path, errors);
    for req in COMPACT_STAGE_KEYS {
        if !obj.contains_key(req) {
            errors.push(format!("{path}.{req}: required property is missing"));
        }
    }
    if let Some(lid) = obj.get("layout_id")
        && !lid.as_str().is_some_and(|s| !s.is_empty())
    {
        errors.push(format!("{path}.layout_id: must be a non-empty string"));
    }
    if let Some(cols) = obj.get("columns") {
        match cols.as_array() {
            Some(arr) if arr.len() == 8 && arr.iter().all(Value::is_string) => {}
            _ => errors.push(format!("{path}.columns: must be an array of 8 strings")),
        }
    }
    if let Some(rows_val) = obj.get("rows") {
        match rows_val.as_array() {
            Some(rows) => {
                let bounds: [(i64, i64); 8] = [
                    (0, i64::from(DISABLED_TRIP_CELSIUS)),
                    (0, i64::from(DISABLED_TRIP_CELSIUS)),
                    (0, i64::from(DISABLED_TRIP_CELSIUS)),
                    (0, i64::from(DISABLED_TRIP_CELSIUS)),
                    (0, i64::from(u16::MAX)),
                    (0, i64::from(u16::MAX)),
                    (0, 255),
                    (0, 1),
                ];
                for (idx, row_val) in rows.iter().enumerate() {
                    let Some(row) = row_val.as_array() else {
                        errors.push(format!(
                            "{path}.rows[{idx}]: must be an array of 8 integers"
                        ));
                        continue;
                    };
                    if row.len() != 8 {
                        errors.push(format!(
                            "{path}.rows[{idx}]: expected 8 columns, got {}",
                            row.len()
                        ));
                        continue;
                    }
                    for (col, ((min, max), cell)) in bounds.iter().zip(row.iter()).enumerate() {
                        match exact_i64(cell) {
                            Some(n) if (*min..=*max).contains(&n) => {}
                            Some(n) => errors.push(format!(
                                "{path}.rows[{idx}][{col}]: expected {min}..={max}, got {n}"
                            )),
                            None => errors
                                .push(format!("{path}.rows[{idx}][{col}]: must be an integer")),
                        }
                    }
                }
            }
            None => errors.push(format!("{path}.rows: must be an array")),
        }
    }
    check_opt_nullable_int_range(
        obj,
        "cpu_ceiling_rpm",
        0,
        i64::from(u16::MAX),
        &format!("{path}.cpu_ceiling_rpm"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "gpu_ceiling_rpm",
        0,
        i64::from(u16::MAX),
        &format!("{path}.gpu_ceiling_rpm"),
        errors,
    );
}

fn validate_calibration(obj: &Map<String, Value>, errors: &mut Vec<String>) {
    if let Some(val) = obj.get("Provenance") {
        match val.as_object() {
            Some(prov) => {
                reject_unknown_keys(prov, &PROVENANCE_KEYS, "Calibration.Provenance", errors);
                for key in PROVENANCE_KEYS {
                    match prov.get(key) {
                        Some(v) if v.is_null() || v.is_string() => {}
                        Some(_) => errors.push(format!(
                            "Calibration.Provenance.{key}: must be a string or null"
                        )),
                        None => errors.push(format!(
                            "Calibration.Provenance.{key}: required property is missing"
                        )),
                    }
                }
            }
            None => errors.push("Calibration.Provenance: must be an object".to_owned()),
        }
    }
    if let Some(val) = obj.get("FanMaxRpm")
        && !val.is_null()
    {
        match val.as_object() {
            Some(fc) => {
                reject_unknown_keys(fc, &FAN_CAL_KEYS, "Calibration.FanMaxRpm", errors);
                check_opt_nullable_int_range(
                    fc,
                    "CpuMeasuredMaxRpm",
                    1,
                    i64::from(u16::MAX),
                    "Calibration.FanMaxRpm.CpuMeasuredMaxRpm",
                    errors,
                );
                check_opt_nullable_int_range(
                    fc,
                    "GpuMeasuredMaxRpm",
                    1,
                    i64::from(u16::MAX),
                    "Calibration.FanMaxRpm.GpuMeasuredMaxRpm",
                    errors,
                );
                for s in ["Model", "BiosVersion", "EcVersion", "MeasuredAtUtc"] {
                    check_opt_nullable_string(fc, s, &format!("Calibration.FanMaxRpm.{s}"), errors);
                }
            }
            None => errors.push("Calibration.FanMaxRpm: must be an object or null".to_owned()),
        }
    }
    check_opt_nullable_int_range(
        obj,
        "GpuBasePowerWatts",
        1,
        999,
        "Calibration.GpuBasePowerWatts",
        errors,
    );
    check_opt_nullable_bool(
        obj,
        "Erm4GpuProfilesSupported",
        "Calibration.Erm4GpuProfilesSupported",
        errors,
    );

    // Factory CPU limits use 5..=1000 W (never clamped to user 250 W bound).
    let has_pl1 = obj
        .get("FactoryStaticCpuPl1Watts")
        .is_some_and(|v| !v.is_null());
    let has_pl2 = obj
        .get("FactoryStaticCpuPl2Watts")
        .is_some_and(|v| !v.is_null());
    if has_pl1 != has_pl2 {
        errors.push(
            "Calibration.FactoryStaticCpuLimits: FactoryStaticCpuPl1Watts and FactoryStaticCpuPl2Watts must both be present when either is set"
                .to_owned(),
        );
    }
    check_opt_nullable_int_range(
        obj,
        "FactoryStaticCpuPl1Watts",
        i64::from(FACTORY_POWER_LIMIT_MIN_WATTS),
        i64::from(FACTORY_POWER_LIMIT_MAX_WATTS),
        "Calibration.FactoryStaticCpuPl1Watts",
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "FactoryStaticCpuPl2Watts",
        i64::from(FACTORY_POWER_LIMIT_MIN_WATTS),
        i64::from(FACTORY_POWER_LIMIT_MAX_WATTS),
        "Calibration.FactoryStaticCpuPl2Watts",
        errors,
    );

    if let Some(val) = obj.get("DiscoveryCache")
        && !val.is_null()
    {
        match val.as_object() {
            Some(dc) => {
                reject_unknown_keys(
                    dc,
                    &[
                        "ProductName",
                        "BoardProduct",
                        "BiosVersion",
                        "EcVersion",
                        "EramBase",
                        "MchbarBase",
                        "FanVariantBit",
                    ],
                    "Calibration.DiscoveryCache",
                    errors,
                );
                for key in ["ProductName", "BoardProduct", "BiosVersion", "EcVersion"] {
                    check_opt_nullable_string(
                        dc,
                        key,
                        &format!("Calibration.DiscoveryCache.{key}"),
                        errors,
                    );
                }
                check_opt_nullable_int_min(
                    dc,
                    "EramBase",
                    0,
                    "Calibration.DiscoveryCache.EramBase",
                    errors,
                );
                check_opt_nullable_int_min(
                    dc,
                    "MchbarBase",
                    0,
                    "Calibration.DiscoveryCache.MchbarBase",
                    errors,
                );
                check_opt_nullable_int_range(
                    dc,
                    "FanVariantBit",
                    0,
                    7,
                    "Calibration.DiscoveryCache.FanVariantBit",
                    errors,
                );
            }
            None => errors.push("Calibration.DiscoveryCache: must be an object or null".to_owned()),
        }
    }

    if let Some(val) = obj.get("FactoryDefaults") {
        match val.as_object() {
            Some(fd) => {
                if !fd.is_empty() {
                    for core in CORE_FACTORY_MODES {
                        if !fd.contains_key(core) {
                            errors.push(format!(
                                "Calibration.FactoryDefaults: missing required core mode '{core}'"
                            ));
                        }
                    }
                }
                for (mode_name, rec_val) in fd {
                    let path = format!("Calibration.FactoryDefaults.{mode_name}");
                    match rec_val.as_object() {
                        Some(rec) => validate_factory_mode_record(rec, &path, errors),
                        None => errors.push(format!("{path}: must be an object")),
                    }
                }
            }
            None => errors.push("Calibration.FactoryDefaults: must be an object".to_owned()),
        }
    }
}

fn validate_factory_mode_record(obj: &Map<String, Value>, path: &str, errors: &mut Vec<String>) {
    check_opt_bool(
        obj,
        "ApplyCpuLimits",
        &format!("{path}.ApplyCpuLimits"),
        errors,
    );
    for (key, min, max) in [
        (
            "CpuPl1Watts",
            i64::from(FACTORY_POWER_LIMIT_MIN_WATTS),
            i64::from(FACTORY_POWER_LIMIT_MAX_WATTS),
        ),
        (
            "CpuPl2Watts",
            i64::from(FACTORY_POWER_LIMIT_MIN_WATTS),
            i64::from(FACTORY_POWER_LIMIT_MAX_WATTS),
        ),
        ("TauSeconds", 0, i64::from(MAX_TAU_SECONDS)),
    ] {
        let field_path = format!("{path}.{key}");
        match obj.get(key) {
            None => errors.push(format!("{field_path}: required property is missing")),
            Some(v) => match exact_i64(v) {
                Some(n) if (min..=max).contains(&n) => {}
                Some(n) => errors.push(format!("{field_path}: expected {min}..={max}, got {n}")),
                None => errors.push(format!("{field_path}: must be an integer")),
            },
        }
    }
    check_opt_nullable_int_range(
        obj,
        "CpuBoostMode",
        0,
        6,
        &format!("{path}.CpuBoostMode"),
        errors,
    );
    check_opt_nullable_bool(
        obj,
        "LegacyCpuBoost",
        &format!("{path}.LegacyCpuBoost"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "GpuNominalPowerWatts",
        1,
        999,
        &format!("{path}.GpuNominalPowerWatts"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "GpuPowerCapWatts",
        5,
        999,
        &format!("{path}.GpuPowerCapWatts"),
        errors,
    );
    check_opt_bool(
        obj,
        "ApplyWindowsPowerMode",
        &format!("{path}.ApplyWindowsPowerMode"),
        errors,
    );
    check_opt_nullable_enum(
        obj,
        "WindowsPowerMode",
        &WINDOWS_POWER_MODES,
        &format!("{path}.WindowsPowerMode"),
        errors,
    );
    check_opt_nullable_bool(
        obj,
        "ApplyCpuBoost",
        &format!("{path}.ApplyCpuBoost"),
        errors,
    );
    check_opt_nullable_bool(
        obj,
        "ApplyCpuProcessorPolicy",
        &format!("{path}.ApplyCpuProcessorPolicy"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "CpuPCoreMaxFrequencyMhz",
        0,
        10_000,
        &format!("{path}.CpuPCoreMaxFrequencyMhz"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "CpuECoreMaxFrequencyMhz",
        0,
        10_000,
        &format!("{path}.CpuECoreMaxFrequencyMhz"),
        errors,
    );
    check_opt_nullable_bool(
        obj,
        "ApplyGpuLimits",
        &format!("{path}.ApplyGpuLimits"),
        errors,
    );
}

fn validate_session(obj: &Map<String, Value>, errors: &mut Vec<String>) {
    check_opt_int_enum(
        obj,
        "ActivePowerMode",
        &POWER_MODE_IDS,
        "Session.ActivePowerMode",
        errors,
    );
    check_opt_int_enum(
        obj,
        "AcPowerMode",
        &POWER_MODE_IDS,
        "Session.AcPowerMode",
        errors,
    );
    check_opt_int_enum(
        obj,
        "BatteryPowerMode",
        &POWER_MODE_IDS,
        "Session.BatteryPowerMode",
        errors,
    );
    check_opt_int_enum(
        obj,
        "GpuModePreference",
        &[0, 1, 2],
        "Session.GpuModePreference",
        errors,
    );
    if let Some(val) = obj.get("ProcessorPolicySnapshot")
        && !val.is_null()
    {
        validate_policy_snapshot(val, "Session.ProcessorPolicySnapshot", errors);
    }
    if let Some(val) = obj.get("IntelEpoOverride")
        && !val.is_null()
    {
        match val.as_object() {
            Some(epo) => {
                reject_unknown_keys(epo, &INTEL_EPO_KEYS, "Session.IntelEpoOverride", errors);
                for s in [
                    "SourceDriverStorePath",
                    "SourceOemSha256",
                    "GeneratedOverrideSha256",
                ] {
                    check_opt_string(epo, s, &format!("Session.IntelEpoOverride.{s}"), errors);
                }
                check_opt_bool(
                    epo,
                    "HadPreExistingExternalOverride",
                    "Session.IntelEpoOverride.HadPreExistingExternalOverride",
                    errors,
                );
                check_opt_nullable_string(
                    epo,
                    "PreExistingExternalOverrideBase64",
                    "Session.IntelEpoOverride.PreExistingExternalOverrideBase64",
                    errors,
                );
                check_opt_bool(
                    epo,
                    "PendingApply",
                    "Session.IntelEpoOverride.PendingApply",
                    errors,
                );
            }
            None => errors.push("Session.IntelEpoOverride: must be an object or null".to_owned()),
        }
    }
}

fn validate_policy_snapshot(val: &Value, path: &str, errors: &mut Vec<String>) {
    let Some(snap) = val.as_object() else {
        errors.push(format!("{path}: must be an object or null"));
        return;
    };
    reject_unknown_keys(snap, &POLICY_SNAPSHOT_KEYS, path, errors);
    check_opt_bool(
        snap,
        "RefreshPending",
        &format!("{path}.RefreshPending"),
        errors,
    );
    if let Some(entries_val) = snap.get("Entries") {
        match entries_val.as_array() {
            Some(entries) => {
                for (idx, item) in entries.iter().enumerate() {
                    let epath = format!("{path}.Entries[{idx}]");
                    match item.as_object() {
                        Some(entry) => {
                            reject_unknown_keys(entry, &POLICY_ENTRY_KEYS, &epath, errors);
                            for req in ["Scheme", "Setting"] {
                                if !entry.get(req).is_some_and(Value::is_string) {
                                    errors.push(format!("{epath}.{req}: required string missing"));
                                }
                            }
                            for side in ["Ac", "Dc"] {
                                if let Some(sv) = entry.get(side)
                                    && !sv.is_null()
                                {
                                    let spath = format!("{epath}.{side}");
                                    match sv.as_object() {
                                        Some(owned) => {
                                            reject_unknown_keys(
                                                owned,
                                                &POLICY_OWNED_KEYS,
                                                &spath,
                                                errors,
                                            );
                                            for req in ["Original", "Applied"] {
                                                match owned.get(req).and_then(exact_i64) {
                                                    Some(n) if n >= 0 => {}
                                                    _ => errors.push(format!(
                                                        "{spath}.{req}: required non-negative integer missing"
                                                    )),
                                                }
                                            }
                                            check_opt_nullable_int_min(
                                                owned,
                                                "PriorApplied",
                                                0,
                                                &format!("{spath}.PriorApplied"),
                                                errors,
                                            );
                                        }
                                        None => errors
                                            .push(format!("{spath}: must be an object or null")),
                                    }
                                }
                            }
                        }
                        None => errors.push(format!("{epath}: must be an object")),
                    }
                }
            }
            None => errors.push(format!("{path}.Entries: must be an array")),
        }
    }
}

fn validate_games(obj: &Map<String, Value>, errors: &mut Vec<String>) {
    for key in obj.keys() {
        if key.eq_ignore_ascii_case("SteamGridDbApiKey") {
            errors.push(format!(
                "Games.{key}: plaintext SteamGridDbApiKey is forbidden in SchemaVersion 5; use SteamGridDbApiKeyProtected"
            ));
        }
    }
    for b in [
        "Enabled",
        "ShowPerformanceModeControl",
        "ShowCpuBoostControl",
        "ShowCpuPowerLimitControl",
        "ShowGpuPowerLimitControl",
        "ArtworkCacheEnabled",
    ] {
        check_opt_bool(obj, b, &format!("Games.{b}"), errors);
    }
    if let Some(dirs) = obj.get("ScanDirectories") {
        match dirs.as_array() {
            Some(arr) if arr.iter().all(Value::is_string) => {}
            _ => errors.push("Games.ScanDirectories: must be an array of strings".to_owned()),
        }
    }
    check_opt_nullable_string(
        obj,
        "SteamGridDbApiKeyProtected",
        "Games.SteamGridDbApiKeyProtected",
        errors,
    );
    if let Some(val) = obj.get("Profiles") {
        match val.as_array() {
            Some(profiles) => {
                if profiles.len() > MAX_GAME_PROFILES {
                    errors.push(format!(
                        "Games.Profiles: exceeds {MAX_GAME_PROFILES} entries"
                    ));
                }
                for (idx, item) in profiles.iter().enumerate() {
                    let path = format!("Games.Profiles[{idx}]");
                    match item.as_object() {
                        Some(p) => validate_game_profile(p, &path, errors),
                        None => errors.push(format!("{path}: must be an object")),
                    }
                }
            }
            None => errors.push("Games.Profiles: must be an array".to_owned()),
        }
    }
}

fn validate_game_profile(obj: &Map<String, Value>, path: &str, errors: &mut Vec<String>) {
    for s in ["Id", "ExecutablePath", "DisplayName"] {
        check_opt_string(obj, s, &format!("{path}.{s}"), errors);
    }
    check_opt_int_enum(
        obj,
        "PowerMode",
        &POWER_MODE_IDS,
        &format!("{path}.PowerMode"),
        errors,
    );
    for b in [
        "Enabled",
        "IsFavorite",
        "ApplyWindowsPowerMode",
        "ApplyFanOverride",
        "ApplyCpuLimits",
        "ApplyCpuThermalLimit",
        "ApplyGpuLimits",
        "ApplyCpuBoost",
        "ApplyCpuProcessorPolicy",
        "RunAsAdministrator",
    ] {
        check_opt_bool(obj, b, &format!("{path}.{b}"), errors);
    }
    check_opt_enum(
        obj,
        "WindowsPowerMode",
        &WINDOWS_POWER_MODES,
        &format!("{path}.WindowsPowerMode"),
        errors,
    );
    check_opt_enum(
        obj,
        "FanMode",
        &FAN_CONTROL_MODES,
        &format!("{path}.FanMode"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "CpuPl1Watts",
        i64::from(USER_POWER_LIMIT_MIN_WATTS),
        i64::from(USER_POWER_LIMIT_MAX_WATTS),
        &format!("{path}.CpuPl1Watts"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "CpuPl2Watts",
        i64::from(USER_POWER_LIMIT_MIN_WATTS),
        i64::from(USER_POWER_LIMIT_MAX_WATTS),
        &format!("{path}.CpuPl2Watts"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "TauSeconds",
        0,
        i64::from(MAX_TAU_SECONDS),
        &format!("{path}.TauSeconds"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "CpuThermalLimitCelsius",
        50,
        125,
        &format!("{path}.CpuThermalLimitCelsius"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "GpuPowerCapWatts",
        5,
        999,
        &format!("{path}.GpuPowerCapWatts"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "CpuBoostMode",
        0,
        6,
        &format!("{path}.CpuBoostMode"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "CpuPCoreMaxFrequencyMhz",
        0,
        10_000,
        &format!("{path}.CpuPCoreMaxFrequencyMhz"),
        errors,
    );
    check_opt_nullable_int_range(
        obj,
        "CpuECoreMaxFrequencyMhz",
        0,
        10_000,
        &format!("{path}.CpuECoreMaxFrequencyMhz"),
        errors,
    );
    if let Some(execs) = obj.get("RuntimeExecutables") {
        match execs.as_array() {
            Some(arr) if arr.iter().all(Value::is_string) => {}
            _ => errors.push(format!(
                "{path}.RuntimeExecutables: must be an array of strings"
            )),
        }
    }
    check_opt_nullable_int(obj, "SteamAppId", &format!("{path}.SteamAppId"), errors);
    check_opt_nullable_enum(
        obj,
        "Store",
        &GAME_STORE_PLATFORMS,
        &format!("{path}.Store"),
        errors,
    );
    for s in [
        "DateAddedUtc",
        "LastPlayedUtc",
        "LaunchTarget",
        "LaunchArguments",
        "WorkingDirectory",
        "StoreId",
        "InstallDirectory",
        "CustomArtworkPath",
        "CachedArtworkPath",
        "CachedLandscapeArtworkPath",
    ] {
        check_opt_nullable_string(obj, s, &format!("{path}.{s}"), errors);
    }
}

fn validate_lighting(obj: &Map<String, Value>, errors: &mut Vec<String>) {
    check_opt_int_range(
        obj,
        "ModeBrightness",
        0,
        100,
        "Lighting.ModeBrightness",
        errors,
    );
    if let Some(val) = obj.get("PowerModeColors") {
        match val.as_object() {
            Some(map) => {
                if map.len() > 32 {
                    errors.push("Lighting.PowerModeColors: exceeds 32 entries".to_owned());
                }
                for (k, v) in map {
                    if k.trim().is_empty() || k.len() > 8 {
                        errors.push(format!(
                            "Lighting.PowerModeColors.{k}: key length must be 1..=8"
                        ));
                    }
                    if !v.as_str().is_some_and(themes::is_rgb_hex) {
                        errors.push(format!(
                            "Lighting.PowerModeColors.{k}: must be a #RRGGBB hex string"
                        ));
                    }
                }
            }
            None => errors.push("Lighting.PowerModeColors: must be an object".to_owned()),
        }
    }
    if let Some(val) = obj.get("Keyboard") {
        match val.as_object() {
            Some(kb) => validate_keyboard_lighting(kb, errors),
            None => errors.push("Lighting.Keyboard: must be an object".to_owned()),
        }
    }
    if let Some(val) = obj.get("Cover") {
        match val.as_object() {
            Some(cover) => {
                check_opt_bool(cover, "Enabled", "Lighting.Cover.Enabled", errors);
                check_opt_int(cover, "Mode", "Lighting.Cover.Mode", errors);
                check_opt_hex(cover, "ColorHex", "Lighting.Cover.ColorHex", errors);
                check_opt_int_range(
                    cover,
                    "Brightness",
                    0,
                    100,
                    "Lighting.Cover.Brightness",
                    errors,
                );
                check_opt_int_range(cover, "Speed", 0, 100, "Lighting.Cover.Speed", errors);
                check_opt_bool(
                    cover,
                    "SyncWithKeyboard",
                    "Lighting.Cover.SyncWithKeyboard",
                    errors,
                );
            }
            None => errors.push("Lighting.Cover: must be an object".to_owned()),
        }
    }
    if let Some(val) = obj.get("Devices") {
        match val.as_object() {
            Some(devs) => {
                if devs.len() > MAX_LIGHTING_DEVICES {
                    errors.push(format!(
                        "Lighting.Devices: exceeds {MAX_LIGHTING_DEVICES} devices"
                    ));
                }
                for (id, dval) in devs {
                    let path = format!("Lighting.Devices.{id}");
                    match dval.as_object() {
                        Some(dev) => validate_device_lighting(dev, &path, errors),
                        None => errors.push(format!("{path}: must be an object")),
                    }
                }
            }
            None => errors.push("Lighting.Devices: must be an object".to_owned()),
        }
    }
}

fn validate_keyboard_lighting(kb: &Map<String, Value>, errors: &mut Vec<String>) {
    check_opt_bool(kb, "Enabled", "Lighting.Keyboard.Enabled", errors);
    check_opt_nullable_int_range(kb, "Direction", 0, 5, "Lighting.Keyboard.Direction", errors);
    check_opt_int_range(
        kb,
        "Brightness",
        0,
        100,
        "Lighting.Keyboard.Brightness",
        errors,
    );
    check_opt_int_range(kb, "Speed", 0, 100, "Lighting.Keyboard.Speed", errors);
    check_opt_int_range(
        kb,
        "BacklightTimeoutSeconds",
        0,
        120,
        "Lighting.Keyboard.BacklightTimeoutSeconds",
        errors,
    );
    check_opt_int_range(
        kb,
        "SelectedZone",
        1,
        4,
        "Lighting.Keyboard.SelectedZone",
        errors,
    );
    for b in ["SyncZones", "AutoColor", "OverlayAutoColor"] {
        check_opt_bool(kb, b, &format!("Lighting.Keyboard.{b}"), errors);
    }
    for s in ["EffectTag", "PresetTheme"] {
        check_opt_string(kb, s, &format!("Lighting.Keyboard.{s}"), errors);
    }
    for s in ["OverlayEffectId", "AnimationName"] {
        check_opt_nullable_string(kb, s, &format!("Lighting.Keyboard.{s}"), errors);
    }
    for hex in [
        "SelectedColorHex",
        "Zone1ColorHex",
        "Zone2ColorHex",
        "Zone3ColorHex",
        "Zone4ColorHex",
        "SecondaryColorHex",
        "ThirdColorHex",
        "FourthColorHex",
        "OverlayColorHex",
        "OverlaySecondaryColorHex",
        "OverlayThirdColorHex",
        "OverlayFourthColorHex",
    ] {
        check_opt_hex(kb, hex, &format!("Lighting.Keyboard.{hex}"), errors);
    }
    if let Some(val) = kb.get("ZoneBrightness")
        && !val.is_null()
    {
        match val.as_array() {
            Some(arr)
                if arr
                    .iter()
                    .all(|v| exact_i64(v).is_some_and(|n| (0..=100).contains(&n))) => {}
            _ => errors.push(
                "Lighting.Keyboard.ZoneBrightness: must be an array of integers 0..=100 or null"
                    .to_owned(),
            ),
        }
    }
    if let Some(val) = kb.get("ZoneBaseColors")
        && !val.is_null()
    {
        match val.as_array() {
            Some(arr)
                if arr
                    .iter()
                    .all(|v| v.as_str().is_some_and(themes::is_rgb_hex)) => {}
            _ => errors.push(
                "Lighting.Keyboard.ZoneBaseColors: must be an array of #RRGGBB strings or null"
                    .to_owned(),
            ),
        }
    }
    if let Some(val) = kb.get("PaintedKeys")
        && !val.is_null()
    {
        match val.as_object() {
            Some(map) => {
                for (k, v) in map {
                    if !v.as_str().is_some_and(themes::is_rgb_hex) {
                        errors.push(format!(
                            "Lighting.Keyboard.PaintedKeys.{k}: must be a #RRGGBB hex string"
                        ));
                    }
                }
            }
            None => {
                errors.push("Lighting.Keyboard.PaintedKeys: must be an object or null".to_owned())
            }
        }
    }
}

fn validate_device_lighting(dev: &Map<String, Value>, path: &str, errors: &mut Vec<String>) {
    for b in [
        "Enabled",
        "AutoColor",
        "IndividualColors",
        "SyncLeds",
        "RandomColors",
        "SyncWithKeyboard",
    ] {
        check_opt_bool(dev, b, &format!("{path}.{b}"), errors);
    }
    check_opt_int(dev, "Mode", &format!("{path}.Mode"), errors);
    check_opt_int_range(
        dev,
        "Brightness",
        0,
        100,
        &format!("{path}.Brightness"),
        errors,
    );
    check_opt_int_range(dev, "Speed", 0, 100, &format!("{path}.Speed"), errors);
    check_opt_nullable_int_range(
        dev,
        "AnimationSpeedLevel",
        0,
        i64::from(u16::MAX),
        &format!("{path}.AnimationSpeedLevel"),
        errors,
    );
    check_opt_nullable_int_range(dev, "Direction", 0, 5, &format!("{path}.Direction"), errors);
    check_opt_nullable_string(
        dev,
        "SoftwareEffectId",
        &format!("{path}.SoftwareEffectId"),
        errors,
    );
    for hex in [
        "ColorHex",
        "SecondaryColorHex",
        "ThirdColorHex",
        "FourthColorHex",
    ] {
        check_opt_hex(dev, hex, &format!("{path}.{hex}"), errors);
    }
    if let Some(val) = dev.get("LedColors") {
        match val.as_object() {
            Some(map) => {
                if map.len() > 1024 {
                    errors.push(format!("{path}.LedColors: exceeds 1024 entries"));
                }
                for (k, v) in map {
                    let key_ok = !k.is_empty()
                        && k.bytes().all(|b| b.is_ascii_digit())
                        && k.parse::<u32>()
                            .is_ok_and(|n| n <= 4095 && (k == "0" || !k.starts_with('0')));
                    if !key_ok {
                        errors.push(format!(
                            "{path}.LedColors.{k}: LED index key must be canonical decimal 0..=4095"
                        ));
                    }
                    if !v.as_str().is_some_and(themes::is_rgb_hex) {
                        errors.push(format!(
                            "{path}.LedColors.{k}: must be a #RRGGBB hex string"
                        ));
                    }
                }
            }
            None => errors.push(format!("{path}.LedColors: must be an object")),
        }
    }
}

// ---------------------------------------------------------------------------
// Validator primitive helpers
// ---------------------------------------------------------------------------

fn exact_i64(value: &Value) -> Option<i64> {
    value.as_number().and_then(Number::as_i64)
}

fn reject_unknown_keys(
    obj: &Map<String, Value>,
    allowed: &[&str],
    path: &str,
    errors: &mut Vec<String>,
) {
    // Match additionalProperties: false for authoring. Runtime loading ignores unknown keys.
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            errors.push(format!("{path}.{key}: unknown property is not allowed"));
        }
    }
}

fn check_opt_type(
    obj: &Map<String, Value>,
    key: &str,
    nullable: bool,
    is_valid: fn(&Value) -> bool,
    expected: &str,
    path: &str,
    errors: &mut Vec<String>,
) {
    if let Some(v) = obj.get(key)
        && !(nullable && v.is_null())
        && !is_valid(v)
    {
        errors.push(format!("{path}: must be {expected}"));
    }
}

fn check_opt_non_null(
    obj: &Map<String, Value>,
    key: &str,
    check: impl FnOnce(&Map<String, Value>, &str),
) {
    if let Some(v) = obj.get(key)
        && !v.is_null()
    {
        check(obj, key);
    }
}

fn check_opt_bool(obj: &Map<String, Value>, key: &str, path: &str, errors: &mut Vec<String>) {
    check_opt_type(
        obj,
        key,
        false,
        Value::is_boolean,
        "a boolean",
        path,
        errors,
    );
}

fn check_opt_nullable_bool(
    obj: &Map<String, Value>,
    key: &str,
    path: &str,
    errors: &mut Vec<String>,
) {
    check_opt_type(
        obj,
        key,
        true,
        Value::is_boolean,
        "a boolean or null",
        path,
        errors,
    );
}

fn check_opt_string(obj: &Map<String, Value>, key: &str, path: &str, errors: &mut Vec<String>) {
    check_opt_type(obj, key, false, Value::is_string, "a string", path, errors);
}

fn check_opt_nullable_string(
    obj: &Map<String, Value>,
    key: &str,
    path: &str,
    errors: &mut Vec<String>,
) {
    check_opt_type(
        obj,
        key,
        true,
        Value::is_string,
        "a string or null",
        path,
        errors,
    );
}

fn check_opt_hex(obj: &Map<String, Value>, key: &str, path: &str, errors: &mut Vec<String>) {
    if let Some(v) = obj.get(key)
        && !v.as_str().is_some_and(themes::is_rgb_hex)
    {
        errors.push(format!("{path}: must be a #RRGGBB hex string"));
    }
}

fn check_opt_enum(
    obj: &Map<String, Value>,
    key: &str,
    allowed: &[&str],
    path: &str,
    errors: &mut Vec<String>,
) {
    if let Some(v) = obj.get(key) {
        match v.as_str() {
            Some(s) if allowed.contains(&s) => {}
            Some(s) => errors.push(format!(
                "{path}: invalid enum value '{s}' (allowed: {allowed:?})"
            )),
            None => errors.push(format!("{path}: must be a string enum value")),
        }
    }
}

fn check_opt_nullable_enum(
    obj: &Map<String, Value>,
    key: &str,
    allowed: &[&str],
    path: &str,
    errors: &mut Vec<String>,
) {
    check_opt_non_null(obj, key, |o, k| check_opt_enum(o, k, allowed, path, errors));
}

fn is_exact_i64(v: &Value) -> bool {
    exact_i64(v).is_some()
}

fn check_opt_int(obj: &Map<String, Value>, key: &str, path: &str, errors: &mut Vec<String>) {
    check_opt_type(obj, key, false, is_exact_i64, "an integer", path, errors);
}

fn check_opt_nullable_int(
    obj: &Map<String, Value>,
    key: &str,
    path: &str,
    errors: &mut Vec<String>,
) {
    check_opt_type(
        obj,
        key,
        true,
        is_exact_i64,
        "an integer or null",
        path,
        errors,
    );
}

fn check_opt_int_pred(
    obj: &Map<String, Value>,
    key: &str,
    path: &str,
    errors: &mut Vec<String>,
    predicate: impl FnOnce(i64) -> Result<(), String>,
) {
    if let Some(v) = obj.get(key) {
        match exact_i64(v) {
            Some(n) => {
                if let Err(msg) = predicate(n) {
                    errors.push(format!("{path}: {msg}"));
                }
            }
            None => errors.push(format!("{path}: must be an integer")),
        }
    }
}

fn check_opt_int_min(
    obj: &Map<String, Value>,
    key: &str,
    min: i64,
    path: &str,
    errors: &mut Vec<String>,
) {
    check_opt_int_pred(obj, key, path, errors, |n| {
        if n >= min {
            Ok(())
        } else {
            Err(format!("expected >= {min}, got {n}"))
        }
    });
}

fn check_opt_nullable_int_min(
    obj: &Map<String, Value>,
    key: &str,
    min: i64,
    path: &str,
    errors: &mut Vec<String>,
) {
    check_opt_non_null(obj, key, |o, k| check_opt_int_min(o, k, min, path, errors));
}

fn check_opt_int_range(
    obj: &Map<String, Value>,
    key: &str,
    min: i64,
    max: i64,
    path: &str,
    errors: &mut Vec<String>,
) {
    check_opt_int_pred(obj, key, path, errors, |n| {
        if (min..=max).contains(&n) {
            Ok(())
        } else {
            Err(format!("expected {min}..={max}, got {n}"))
        }
    });
}

fn check_opt_nullable_int_range(
    obj: &Map<String, Value>,
    key: &str,
    min: i64,
    max: i64,
    path: &str,
    errors: &mut Vec<String>,
) {
    check_opt_non_null(obj, key, |o, k| {
        check_opt_int_range(o, k, min, max, path, errors);
    });
}

fn check_opt_nullable_number_range(
    obj: &Map<String, Value>,
    key: &str,
    min: f64,
    max: f64,
    path: &str,
    errors: &mut Vec<String>,
) {
    check_opt_non_null(obj, key, |o, k| {
        let Some(val) = o.get(k) else {
            return;
        };
        let Some(n) = val.as_f64() else {
            errors.push(format!("{path}: must be a number or null"));
            return;
        };
        if !n.is_finite() || !(min..=max).contains(&n) {
            errors.push(format!("{path}: expected {min}..={max}, got {n}"));
        }
    });
}

fn check_opt_int_enum(
    obj: &Map<String, Value>,
    key: &str,
    allowed: &[i64],
    path: &str,
    errors: &mut Vec<String>,
) {
    check_opt_int_pred(obj, key, path, errors, |n| {
        if allowed.contains(&n) {
            Ok(())
        } else {
            Err(format!("invalid value {n} (allowed: {allowed:?})"))
        }
    });
}

fn check_opt_nullable_int_enum(
    obj: &Map<String, Value>,
    key: &str,
    allowed: &[i64],
    path: &str,
    errors: &mut Vec<String>,
) {
    check_opt_non_null(obj, key, |o, k| {
        check_opt_int_enum(o, k, allowed, path, errors);
    });
}

fn check_sparse_override_int(
    obj: &Map<String, Value>,
    key: &str,
    min: i64,
    max: i64,
    path: &str,
    errors: &mut Vec<String>,
) {
    let Some(v) = obj.get(key) else {
        return;
    };
    match v {
        Value::Null => {}
        Value::String(s) if s == "disabled" => {}
        Value::Number(n) => match n.as_i64() {
            Some(i) if (min..=max).contains(&i) => {}
            Some(i) => errors.push(format!("{path}: expected {min}..={max}, got {i}")),
            None => errors.push(format!("{path}: must be an integer, \"disabled\", or null")),
        },
        _ => errors.push(format!("{path}: must be an integer, \"disabled\", or null")),
    }
}

fn check_sparse_override_enum(
    obj: &Map<String, Value>,
    key: &str,
    allowed: &[&str],
    path: &str,
    errors: &mut Vec<String>,
) {
    let Some(v) = obj.get(key) else {
        return;
    };
    match v {
        Value::Null => {}
        Value::String(s) if s == "disabled" || allowed.contains(&s.as_str()) => {}
        Value::String(s) => errors.push(format!(
            "{path}: invalid enum value '{s}' (allowed: {allowed:?}, \"disabled\", or null)"
        )),
        _ => errors.push(format!(
            "{path}: must be a valid enum string, \"disabled\", or null"
        )),
    }
}
