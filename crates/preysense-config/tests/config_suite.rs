#![recursion_limit = "256"]

//! Comprehensive unit and integration tests for `preysense-config`.
//! Uses exclusively synthetic, disposable fixtures inside isolated temp directories.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use preysense_config::atomic::{
    AtomicWriteOutcome, CoalescedSaver, cleanup_orphan_temps, write_atomic,
};
use preysense_config::dpapi::{
    CredentialCache, SecretString, protect_to_base64, unprotect_from_base64,
};
use preysense_config::json_schema::{
    generate_v5_json_schema, generate_v5_json_schema_pretty, validate_v5_document,
};
use preysense_config::lighting_doc::{
    LightBarMode, LightBarRequest, LightingAnimation, LightingAnimationFrame, LightingDocument,
    LightingDocumentStore, LightingProfile, safe_json_path,
};
use preysense_config::logger::{
    BoundedFileLogger, DEFAULT_LOG_FILE_NAME, LogLevel, LoggerConfig, SanitizeContext,
    sanitize_log_message,
};
use preysense_config::schema::{
    CONFIG_FILE_NAME, ConfigError, ConfigurationStore, GameStorePlatform, PreySenseConfigV5,
    SparseField, SparseOverride, V4NativeEcStage, V4SoftwareCoolingPoint, load_or_migrate_file,
    pack_native_stages, pack_software_curve, parse_config_str, unpack_native_stages,
    unpack_software_curve,
};
use preysense_config::themes::{
    ApplicationPalette, BUILTIN_APPLICATION_THEMES, DEFAULT_APPLICATION_THEME, MODE_COLOR_BALANCED,
    MODE_COLOR_ECO, MODE_COLOR_PERFORMANCE, MODE_COLOR_QUIET, MODE_COLOR_TURBO,
    application_palette, is_light_theme, is_readable, overlay_palette, uses_dwm_backdrop,
};
use preysense_contracts::{ApplicationTheme, FanTargetUnit, OverlayTheme, PolicyOverride};
use preysense_defs::{CONFIG_SCHEMA_VERSION, USER_POWER_LIMIT_MAX_WATTS};
use serde_json::{Value, json};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "preysense-cfg-test-{label}-{}-{seq}-{nanos:x}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_synthetic_full_v4_json() -> String {
    let make_curve = |base_rpm: i32| -> Vec<Value> {
        (0..10)
            .map(|i| {
                json!({
                    "CpuTempC": 40 + i * 6,
                    "GpuTempC": 38 + i * 6,
                    "CoolingPercent": 0,
                    "CpuTargetRpm": if i == 0 { 0 } else { base_rpm + i * 350 },
                    "GpuTargetRpm": if i == 0 { 0 } else { base_rpm + 200 + i * 330 }
                })
            })
            .collect()
    };
    let make_native_stages = |base_rpm: i32| -> Vec<Value> {
        (0..12)
            .map(|i| {
                json!({
                    "CpuRiseC": if i >= 10 { 127 } else { 45 + i * 5 },
                    "CpuFallC": if i == 0 { 0 } else if i >= 11 { 127 } else { 38 + i * 5 },
                    "GpuRiseC": if i >= 10 { 127 } else { 42 + i * 5 },
                    "GpuFallC": if i == 0 { 0 } else if i >= 11 { 127 } else { 36 + i * 5 },
                    "CpuTargetRpm": if i == 0 { 0 } else { base_rpm + i * 300 },
                    "GpuTargetRpm": if i == 0 { 0 } else { base_rpm + 150 + i * 280 },
                    "TransitionCounter": 3,
                    "FilterEnabled": true
                })
            })
            .collect()
    };
    let default_mode_tuning = |pl1: i32, pl2: i32, tau: i32, nom_gpu: i32| {
        json!({
            "ApplyCpuLimits": false,
            "CpuPl1Watts": pl1,
            "CpuPl2Watts": pl2,
            "CpuTurboTimeLimitSeconds": tau,
            "CpuBoostMode": 2,
            "CpuBoost": true,
            "GpuNominalPowerWatts": nom_gpu,
            "WindowsPowerMode": "Balanced",
            "ApplyCpuBoost": false,
            "ApplyCpuProcessorPolicy": false,
            "CpuPCoreMaxFrequencyMhz": null,
            "CpuECoreMaxFrequencyMhz": null,
            "ApplyGpuLimits": false,
            "ApplyWindowsPowerMode": true,
            "GpuPowerCapWatts": null
        })
    };

    let doc = json!({
        "SchemaVersion": 4,
        "FutureRootFlag": { "nested": 42 },
        "General": {
            "Language": "fr-FR",
            "TemperatureUnit": 0,
            "Theme": "Graphite",
            "AccentMode": 0,
            "CustomAccentColor": "#00AEC7",
            "CustomTheme": null,
            "Hotkeys": {
                "Dashboard": "Ctrl+Alt+D",
                "Games": null,
                "Overlay": "Ctrl+Alt+O",
                "Eco": null,
                "Quiet": null,
                "Balanced": null,
                "Performance": null,
                "Turbo": null,
                "ModeKey": null,
                "PredatorKeys": {
                    "Games": 71,
                    "Overlay": 82,
                    "Eco": 49,
                    "Quiet": 50,
                    "Balanced": 51,
                    "Performance": 52,
                    "Turbo": 53
                }
            },
            "ModeKeyBehavior": 0,
            "UpdateCheckFrequency": "Daily",
            "HardwareTuningEnabled": true,
            "DebugLogging": false,
            "LastUpdateCheckUtc": null,
            "LastUpdateCheckVersion": null,
            "SkippedUpdateVersion": "3.4.9"
        },
        "Display": {
            "AutoRefreshRate": true,
            "LcdOverdriveSupported": null,
            "LcdOverdriveEnabled": false
        },
        "Battery": {
            "UsbPowerOffChargingCutoffPercent": 0,
            "ChargeLimitEnabled": true,
            "LastCalibratedUtc": "2026-10-01T12:00:00Z",
            "CalibrationInProgress": false
        },
        "Session": {
            "ActivePowerMode": 4,
            "AcPowerMode": 4,
            "BatteryPowerMode": 6,
            "GpuModePreference": 1
        },
        "Tuning": {
            "FutureTuningKey": "keep-me",
            "Quiet": default_mode_tuning(45, 75, 28, 60),
            "Eco": default_mode_tuning(35, 55, 0, 50),
            "Balanced": {
                "ApplyCpuLimits": true,
                "CpuPl1Watts": 85,
                "CpuPl2Watts": 300,
                "CpuTurboTimeLimitSeconds": 56,
                "CpuBoostMode": 4,
                "CpuBoost": true,
                "GpuNominalPowerWatts": 115,
                "WindowsPowerMode": "Balanced",
                "ApplyCpuBoost": true,
                "ApplyCpuProcessorPolicy": false,
                "CpuPCoreMaxFrequencyMhz": 0,
                "CpuECoreMaxFrequencyMhz": null,
                "ApplyGpuLimits": true,
                "ApplyWindowsPowerMode": true,
                "GpuPowerCapWatts": 3,
                "UnknownModeSetting": true
            },
            "Performance": default_mode_tuning(110, 145, 56, 140),
            "Turbo": default_mode_tuning(135, 175, 449, 175),
            "GpuBasePowerWatts": 150,
            "Erm4GpuProfilesSupported": true,
            "FactoryStaticCpuPl1Watts": 140,
            "FactoryStaticCpuPl2Watts": 280,
            "FactoryDefaults": {
                "Quiet": { "ApplyCpuLimits": false, "CpuPl1Watts": 45, "CpuPl2Watts": 80, "CpuTurboTimeLimitSeconds": 28, "GpuNominalPowerWatts": 60, "UnknownFactory": 9 },
                "Eco": { "ApplyCpuLimits": false, "CpuPl1Watts": 35, "CpuPl2Watts": 55, "CpuTurboTimeLimitSeconds": 28, "GpuNominalPowerWatts": 50 },
                "Balanced": { "ApplyCpuLimits": false, "CpuPl1Watts": 75, "CpuPl2Watts": 115, "CpuTurboTimeLimitSeconds": 56, "GpuNominalPowerWatts": 115 },
                "Performance": { "ApplyCpuLimits": false, "CpuPl1Watts": 115, "CpuPl2Watts": 160, "CpuTurboTimeLimitSeconds": 56, "GpuNominalPowerWatts": 140 },
                "Turbo": { "ApplyCpuLimits": false, "CpuPl1Watts": 140, "CpuPl2Watts": 280, "CpuTurboTimeLimitSeconds": 56, "GpuNominalPowerWatts": 175 }
            },
            "AdapterPowerLimitWatts": 330,
            "AdapterPowerPresetVersion": 0,
            "AdapterPowerLimitConfirmedWatts": null
        },
        "Fans": {
            "CustomMethod": 0,
            "InterpolationMode": 1,
            "HysteresisCelsius": 3,
            "DecreaseDelaySeconds": 4,
            "SoftwareResponseMode": 1,
            "CoolBoostEnabled": true,
            "FirmwareLinkedTargets": false,
            "Calibration": {
                "CpuMeasuredMaxRpm": 5800,
                "GpuMeasuredMaxRpm": 5600,
                "Model": "PHN16S-71-SYNTH",
                "BiosVersion": "V1.26",
                "EcVersion": "1.08",
                "MeasuredAtUtc": "2026-09-15T08:30:00Z"
            },
            "Quiet": { "ControlMode": 0, "WmiCpuBoostPercent": null, "WmiGpuBoostPercent": null, "SoftwareCoolingPoints": make_curve(1600), "NativeLeadInPercent": 0, "NativeHysteresisCelsius": 3, "NativeTransitionCounter": 255, "NativeFilterEnabled": true, "NativeStages": make_native_stages(1600), "NativeCustomCpuCeilingRpm": 5400, "NativeCustomGpuCeilingRpm": 5200 },
            "Eco": { "ControlMode": 0, "WmiCpuBoostPercent": null, "WmiGpuBoostPercent": null, "SoftwareCoolingPoints": make_curve(1400), "NativeLeadInPercent": 0, "NativeHysteresisCelsius": 3, "NativeTransitionCounter": 255, "NativeFilterEnabled": true, "NativeStages": make_native_stages(1400) },
            "Balanced": { "ControlMode": 2, "WmiCpuBoostPercent": 0, "WmiGpuBoostPercent": 45, "SoftwareCoolingPoints": make_curve(2000), "NativeLeadInPercent": 0, "NativeHysteresisCelsius": 3, "NativeTransitionCounter": 255, "NativeFilterEnabled": true, "NativeStages": make_native_stages(2000) },
            "Performance": { "ControlMode": 2, "WmiCpuBoostPercent": null, "WmiGpuBoostPercent": null, "SoftwareCoolingPoints": make_curve(2400), "NativeLeadInPercent": 0, "NativeHysteresisCelsius": 3, "NativeTransitionCounter": 255, "NativeFilterEnabled": true, "NativeStages": make_native_stages(2400) },
            "Turbo": { "ControlMode": 1, "WmiCpuBoostPercent": null, "WmiGpuBoostPercent": null, "SoftwareCoolingPoints": make_curve(2800), "NativeLeadInPercent": 0, "NativeHysteresisCelsius": 3, "NativeTransitionCounter": 255, "NativeFilterEnabled": true, "NativeStages": make_native_stages(2800) }
        },
        "Lighting": {
            "ModeBrightness": 80,
            "PowerModeColors": { "06": "#10FF10", "01": "#22CCAA" },
            "Keyboard": {
                "Enabled": true,
                "Brightness": 100,
                "Speed": 50,
                "BacklightTimeoutSeconds": 30,
                "SelectedColorHex": "#00AEC7",
                "SelectedZone": 1,
                "SyncZones": false,
                "Zone1ColorHex": "#00AEC7",
                "Zone2ColorHex": "#00AEC7",
                "Zone3ColorHex": "#00E5FF",
                "Zone4ColorHex": "#00E5FF",
                "EffectTag": "MODE",
                "PresetTheme": "Mode",
                "SecondaryColorHex": "#FF0080",
                "ThirdColorHex": "#8C00FF",
                "FourthColorHex": "#00FF3C",
                "AutoColor": false,
                "OverlayColorHex": "#FF0080",
                "OverlaySecondaryColorHex": "#00AEC7",
                "OverlayThirdColorHex": "#8C00FF",
                "OverlayFourthColorHex": "#00FF3C",
                "OverlayAutoColor": false,
                "PowerModeColors": { "05": "#FF3366" }
            },
            "Cover": {
                "Enabled": true,
                "Mode": 4,
                "ColorHex": "#00AEC7",
                "Brightness": 100,
                "Speed": 50,
                "SyncWithKeyboard": false
            },
            "Devices": {}
        },
        "Overlay": {
            "Theme": "NotARealOverlayTheme",
            "Enabled": false,
            "ShowFps": true,
            "ScalePercent": 100,
            "BackgroundOpacityPercent": 100,
            "TextOpacityPercent": 100,
            "BackgroundColorHex": "#000000",
            "CpuTextColorHex": "#F5F5F7",
            "GpuTextColorHex": "#F5F5F7",
            "CornerRadiusPixels": 6,
            "ShowBackgroundShading": false,
            "PositionHorizontal": "Left",
            "PositionVertical": "Top",
            "Anchor": -1,
            "OffsetX": 10,
            "OffsetY": 10,
            "Orientation": "Horizontal",
            "Columns": 6,
            "Rows": 2,
            "ShowHeaders": true,
            "ShowLabels": true,
            "ShowCpuMetrics": true,
            "ShowGpuMetrics": true,
            "EntryGapPixels": 6,
            "Slots": [
                { "Row": 0, "Column": 0, "CpuMetric": "Usage", "GpuMetric": "Usage", "ShowGraph": false },
                { "Row": 0, "Column": 1, "CpuMetric": "Temperature", "GpuMetric": "Temperature", "ShowGraph": false },
                { "Row": 0, "Column": 2, "CpuMetric": "Effective Clock", "GpuMetric": "Clock", "ShowGraph": false },
                { "Row": 0, "Column": 3, "CpuMetric": "Voltage", "GpuMetric": "Voltage", "ShowGraph": false },
                { "Row": 0, "Column": 4, "CpuMetric": "Power", "GpuMetric": "Power", "ShowGraph": false },
                { "Row": 0, "Column": 5, "CpuMetric": "Fan Speed", "GpuMetric": "Fan Speed", "ShowGraph": false }
            ]
        },
        "Games": {
            "Enabled": true,
            "ShowPerformanceModeControl": true,
            "ShowCpuBoostControl": true,
            "ShowCpuPowerLimitControl": true,
            "ShowGpuPowerLimitControl": true,
            "ScanDirectories": ["C:\\SyntheticGames"],
            "ArtworkCacheEnabled": true,
            "SteamGridDbApiKey": "synthetic-plaintext-api-key-123",
            "SteamGridDbApiKeyProtected": null,
            "Profiles": [
                {
                    "Id": "00000000-0000-4000-8000-000000000001",
                    "ExecutablePath": "C:\\SyntheticGames\\Demo\\demo.exe",
                    "DisplayName": "Synthetic Demo",
                    "PowerMode": 5,
                    "Enabled": true,
                    "IsFavorite": true,
                    "ApplyFanOverride": false,
                    "FanMode": 0,
                    "ApplyCpuLimits": true,
                    "CpuPl1Watts": 120,
                    "CpuPl2Watts": 275,
                    "TauSeconds": 0,
                    "Store": 3,
                    "StoreId": "123456",
                    "CustomGameMeta": "retain"
                }
            ]
        }
    });

    let mut formatted = serde_json::to_string_pretty(&doc).expect("format synthetic v4");
    formatted.push('\n');
    formatted
}

#[test]
fn sparse_default_v5_omits_defaults_and_has_no_telemetry() {
    let cfg = PreySenseConfigV5::default();
    let json = cfg.to_pretty_json().expect("serialize default v5");
    let val: Value = serde_json::from_str(&json).expect("parse v5");
    let obj = val.as_object().expect("root object");
    assert_eq!(obj.len(), 1);
    assert_eq!(obj["SchemaVersion"], CONFIG_SCHEMA_VERSION);
}

#[test]
fn absent_null_zero_disabled_and_value_states_round_trip() {
    let mut cfg = PreySenseConfigV5::default();
    cfg.display.lcd_overdrive_supported = SparseField::Null;
    let balanced = &mut cfg.profiles.balanced.tuning;
    balanced.cpu_pl1_watts = SparseOverride::Inherit;
    balanced.cpu_pl2_watts = SparseOverride::ExplicitNull;
    balanced.tau_seconds = SparseOverride::Value(0);
    balanced.cpu_p_core_max_frequency_mhz = SparseOverride::Value(0);
    balanced.cpu_boost_mode = SparseOverride::Disabled;
    balanced.gpu_power_cap_watts = SparseOverride::Value(140);

    let json = cfg.to_pretty_json().expect("serialize");
    assert!(!json.contains("\"CpuPl1Watts\""), "Inherit must be omitted");
    assert!(
        json.contains("\"CpuPl2Watts\": null"),
        "ExplicitNull must remain null"
    );
    assert!(
        json.contains("\"TauSeconds\": 0"),
        "Explicit zero must remain 0"
    );
    assert!(
        json.contains("\"CpuBoostMode\": \"disabled\""),
        "Disabled must serialize as \"disabled\""
    );
    assert!(
        json.contains("\"GpuPowerCapWatts\": 140"),
        "Value must serialize directly"
    );
    assert!(
        json.contains("\"LcdOverdriveSupported\": null"),
        "SparseField::Null must persist as null"
    );

    let (parsed, report) = parse_config_str(&json).expect("re-parse v5");
    assert!(report.is_none());
    assert_eq!(parsed.display.lcd_overdrive_supported, SparseField::Null);
    let t = &parsed.profiles.balanced.tuning;
    assert_eq!(t.cpu_pl1_watts, SparseOverride::Inherit);
    assert_eq!(t.cpu_pl2_watts, SparseOverride::ExplicitNull);
    assert_eq!(t.tau_seconds, SparseOverride::Value(0));
    assert_eq!(t.cpu_p_core_max_frequency_mhz, SparseOverride::Value(0));
    assert_eq!(t.cpu_boost_mode, SparseOverride::Disabled);
    assert_eq!(t.gpu_power_cap_watts, SparseOverride::Value(140));

    assert_eq!(
        t.cpu_pl1_watts.to_policy_override(),
        PolicyOverride::Inherit
    );
    assert_eq!(
        t.cpu_pl2_watts.to_policy_override(),
        PolicyOverride::Inherit
    );
    assert_eq!(
        t.cpu_boost_mode.to_policy_override(),
        PolicyOverride::Disabled
    );
    assert_eq!(t.tau_seconds.to_policy_override(), PolicyOverride::Value(0));
    assert_eq!(
        SparseOverride::from_policy_override(PolicyOverride::Value(99)),
        SparseOverride::Value(99)
    );
}

#[test]
fn compact_fan_and_native_stage_tables_round_trip_losslessly() {
    let rpm_pts = vec![
        V4SoftwareCoolingPoint {
            cpu_temp_c: 45,
            gpu_temp_c: 40,
            cooling_percent: 0,
            gpu_cooling_percent: None,
            cpu_target_rpm: Some(0),
            gpu_target_rpm: Some(0),
        },
        V4SoftwareCoolingPoint {
            cpu_temp_c: 65,
            gpu_temp_c: 60,
            cooling_percent: 0,
            gpu_cooling_percent: None,
            cpu_target_rpm: Some(3200),
            gpu_target_rpm: Some(3400),
        },
    ];
    let packed_rpm = pack_software_curve(&rpm_pts).expect("pack rpm");
    assert_eq!(packed_rpm.unit, FanTargetUnit::Rpm);
    assert_eq!(
        unpack_software_curve(&packed_rpm).expect("unpack rpm"),
        rpm_pts
    );

    let pct_pts = vec![
        V4SoftwareCoolingPoint {
            cpu_temp_c: 50,
            gpu_temp_c: 48,
            cooling_percent: 25,
            gpu_cooling_percent: None,
            cpu_target_rpm: None,
            gpu_target_rpm: None,
        },
        V4SoftwareCoolingPoint {
            cpu_temp_c: 75,
            gpu_temp_c: 72,
            cooling_percent: 60,
            gpu_cooling_percent: Some(80),
            cpu_target_rpm: None,
            gpu_target_rpm: None,
        },
    ];
    let packed_pct = pack_software_curve(&pct_pts).expect("pack pct");
    assert_eq!(packed_pct.unit, FanTargetUnit::BoostPercent);
    assert_eq!(
        unpack_software_curve(&packed_pct).expect("unpack pct"),
        pct_pts
    );

    let stages = vec![
        V4NativeEcStage {
            cpu_rise_c: 50,
            cpu_fall_c: 0,
            gpu_rise_c: 48,
            gpu_fall_c: 0,
            cpu_target_rpm: 0,
            gpu_target_rpm: 0,
            transition_counter: 3,
            filter_enabled: true,
        },
        V4NativeEcStage {
            cpu_rise_c: 127,
            cpu_fall_c: 85,
            gpu_rise_c: 127,
            gpu_fall_c: 80,
            cpu_target_rpm: 5600,
            gpu_target_rpm: 5400,
            transition_counter: 255,
            filter_enabled: false,
        },
    ];
    let packed_stages = pack_native_stages(&stages, Some(5200), Some(5000));
    let unpacked = unpack_native_stages(&packed_stages).expect("unpack stages");
    assert_eq!(unpacked.stages, stages);
    assert_eq!(unpacked.cpu_ceiling_rpm, Some(5200));
    assert_eq!(unpacked.gpu_ceiling_rpm, Some(5000));
}

#[test]
fn v4_to_v5_migration_backup_size_reduction_and_v4_rollback_export() {
    let dir = TempDir::new("migrate-v4");
    let cfg_path = dir.path().join(CONFIG_FILE_NAME);
    let original_v4 = build_synthetic_full_v4_json();
    let v4_bytes = original_v4.len();
    fs::write(&cfg_path, &original_v4).expect("write v4");

    let (v5, report) = load_or_migrate_file(&cfg_path).expect("migrate v4 -> v5");
    let report = report.expect("migration report must be emitted");
    assert_eq!(report.from_version, 4);
    assert_eq!(report.to_version, CONFIG_SCHEMA_VERSION);
    assert!(report.preserved_unknown_fields >= 5);
    assert!(report.preserved_calibrations >= 7);

    // Untouched byte-for-byte backup must exist and match original v4 exactly.
    let backup_path = PathBuf::from(report.backup_path.expect("backup path"));
    assert!(backup_path.is_file());
    assert_eq!(
        fs::read_to_string(&backup_path).expect("read backup"),
        original_v4
    );

    // Verify migrated v5 file size reduction and zero plaintext secret leak.
    let v5_json = fs::read_to_string(&cfg_path).expect("read migrated v5");
    let v5_bytes = v5_json.len();
    let v4_compact_bytes =
        serde_json::to_string(&serde_json::from_str::<Value>(&original_v4).unwrap())
            .unwrap()
            .len();
    let v5_compact_bytes = serde_json::to_string(&serde_json::from_str::<Value>(&v5_json).unwrap())
        .unwrap()
        .len();
    let reduction_pct = (1.0 - (v5_bytes as f64 / v4_bytes as f64)) * 100.0;
    let compact_reduction_pct = (1.0 - (v5_compact_bytes as f64 / v4_compact_bytes as f64)) * 100.0;
    println!(
        "SYNTHETIC_V4_TO_V5_BYTES: pretty {v4_bytes} -> {v5_bytes} ({reduction_pct:.1}%), compact {v4_compact_bytes} -> {v5_compact_bytes} ({compact_reduction_pct:.1}%)"
    );
    assert!(
        v5_bytes < v4_bytes,
        "Expected sparse v5 ({v5_bytes} B) to be significantly smaller than v4 ({v4_bytes} B)"
    );
    assert!(
        !v5_json.contains("synthetic-plaintext-api-key-123"),
        "Plaintext API key must NEVER be persisted in v5 JSON"
    );
    assert!(v5.games.steam_grid_db_api_key_protected.is_some());

    // Verify DPAPI round-trip via ConfigurationStore.
    let (store, reopen_report) = ConfigurationStore::open(&cfg_path).expect("reopen v5");
    assert!(reopen_report.is_none());
    assert_eq!(
        store
            .read_steam_grid_db_api_key()
            .expect("decrypt key")
            .as_deref(),
        Some("synthetic-plaintext-api-key-123")
    );

    // Verify normalizations and safety invariants.
    assert_eq!(
        v5.profiles.balanced.tuning.cpu_pl2_watts,
        SparseOverride::Value(USER_POWER_LIMIT_MAX_WATTS)
    );
    assert_eq!(
        v5.profiles.balanced.tuning.gpu_power_cap_watts,
        SparseOverride::Value(5)
    );
    assert_eq!(
        v5.profiles.balanced.fan.wmi_cpu_boost_percent,
        SparseOverride::Value(0)
    );
    assert!(
        !v5.profiles
            .extra
            .keys()
            .any(|k| k.eq_ignore_ascii_case("DecreaseDelaySeconds"))
    );
    assert_eq!(v5.profiles.adapter_power_preset_version, 1);
    assert_eq!(v5.profiles.adapter_power_limit_watts, SparseField::Absent);
    assert_eq!(v5.overlay.theme, OverlayTheme::MatchApplication);
    assert_eq!(
        v5.games.profiles[0].cpu_pl2_watts,
        Some(USER_POWER_LIMIT_MAX_WATTS)
    );
    assert_eq!(v5.games.profiles[0].store, Some(GameStorePlatform::Steam));

    // Verify Calibration provenance & >250 W factory measurements are NEVER dropped or clamped.
    assert_eq!(v5.calibration.factory_static_cpu_pl2_watts, Some(280));
    assert_eq!(
        v5.calibration.factory_defaults["Turbo"].cpu_pl2_watts,
        Some(280)
    );
    assert_eq!(
        v5.calibration.provenance.model.as_deref(),
        Some("PHN16S-71-SYNTH")
    );
    assert_eq!(
        v5.calibration.provenance.ec_version.as_deref(),
        Some("1.08")
    );
    assert_eq!(
        v5.calibration
            .fan_max_rpm
            .as_ref()
            .and_then(|c| c.cpu_measured_max_rpm),
        Some(5800)
    );

    // Verify Lighting PowerModeColors merged (default 06 stripped, custom 01 & 05 kept).
    assert!(!v5.lighting.power_mode_colors.contains_key("06"));
    assert_eq!(
        v5.lighting.power_mode_colors.get("01").map(String::as_str),
        Some("#22CCAA")
    );
    assert_eq!(
        v5.lighting.power_mode_colors.get("05").map(String::as_str),
        Some("#FF3366")
    );

    // Verify unknown fields survived across levels.
    assert_eq!(v5.extra["FutureRootFlag"]["nested"], 42);
    assert_eq!(v5.profiles.extra["FutureTuningKey"], "keep-me");
    assert_eq!(
        v5.profiles.balanced.tuning.extra["UnknownModeSetting"],
        true
    );
    assert_eq!(
        v5.calibration.factory_defaults["Quiet"].extra["UnknownFactory"],
        9
    );
    assert_eq!(v5.games.profiles[0].extra["CustomGameMeta"], "retain");

    // Verify v5 -> v4 rollback export path.
    let v4_export_path = dir.path().join("rollback-v4.json");
    let export_outcome = v5.export_to_v4_file(&v4_export_path).expect("export v4");
    assert_eq!(export_outcome, AtomicWriteOutcome::Written);
    let exported_v4 = fs::read_to_string(&v4_export_path).expect("read exported v4");
    assert!(
        !exported_v4.contains("synthetic-plaintext-api-key-123"),
        "v4 rollback export must never leak plaintext API key"
    );
    let exported_json: Value = serde_json::from_str(&exported_v4).expect("parse v4 export");
    assert_eq!(exported_json["SchemaVersion"], 4);
    assert_eq!(
        exported_json["General"]["Hotkeys"]["Dashboard"],
        "Ctrl+Alt+D"
    );
    assert_eq!(
        exported_json["Tuning"]["FactoryDefaults"]["Turbo"]["CpuPl2Watts"],
        280
    );
    assert_eq!(
        exported_json["Fans"]["Quiet"]["NativeCustomCpuCeilingRpm"],
        5400
    );
    assert_eq!(
        exported_json["Fans"]["Balanced"]["SoftwareCoolingPoints"]
            .as_array()
            .unwrap()
            .len(),
        10
    );

    // Re-importing exported v4 recovers identical domain data.
    let (reimported, re_report) = parse_config_str(&exported_v4).expect("reimport exported v4");
    assert!(re_report.is_some());
    assert_eq!(reimported.calibration, v5.calibration);
    assert_eq!(reimported.hotkeys, v5.hotkeys);
    assert_eq!(reimported.profiles.balanced.fan, v5.profiles.balanced.fan);
    assert_eq!(reimported.extra, v5.extra);
}

#[test]
fn rejected_schemas_and_malformed_json_never_modify_file() {
    let dir = TempDir::new("reject-invalid");
    let cases = [
        ("malformed", "{ not json"),
        ("array-root", "[1, 2, 3]"),
        ("missing-version", r#"{"General":{"Language":"en-US"}}"#),
        (
            "duplicate-version",
            r#"{"SchemaVersion":4,"schemaVersion":5,"Future":true}"#,
        ),
        ("older-v3", r#"{"SchemaVersion":3}"#),
        ("older-v0", r#"{"SchemaVersion":0}"#),
        ("future-v6", r#"{"SchemaVersion":6}"#),
    ];

    for (name, content) in cases {
        let path = dir.path().join(format!("{name}.json"));
        fs::write(&path, content).expect("write fixture");
        let err = load_or_migrate_file(&path).expect_err(&format!("{name} must fail"));
        let _ = err.to_string();
        assert_eq!(
            fs::read_to_string(&path).expect("read back"),
            content,
            "{name}: rejected file must NOT be modified"
        );
    }

    assert!(matches!(
        parse_config_str(r#"{"SchemaVersion":4,"schemaVersion":5}"#),
        Err(ConfigError::DuplicateSchemaVersion)
    ));
    assert!(matches!(
        parse_config_str(r#"{"SchemaVersion":3}"#),
        Err(ConfigError::UnsupportedOlderSchema(3))
    ));
    assert!(matches!(
        parse_config_str(r#"{"SchemaVersion":9}"#),
        Err(ConfigError::UnsupportedFutureSchema(9))
    ));
}

#[test]
fn atomic_write_skips_identical_and_cleans_orphan_temps() {
    let dir = TempDir::new("atomic");
    let target = dir.path().join("preysense.json");
    let orphan = dir.path().join("preysense.json.deadbeef.tmp");
    let fresh = dir.path().join("preysense.json.cafebabe.tmp");
    let unrelated = dir.path().join("other.tmp");
    fs::write(&orphan, b"stale").expect("write orphan");
    fs::File::options()
        .write(true)
        .open(&orphan)
        .expect("open orphan")
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(120))
        .expect("backdate orphan");
    fs::write(&fresh, b"active").expect("write fresh");
    fs::write(&unrelated, b"keep").expect("write unrelated");

    let first =
        write_atomic(&target, b"{\"SchemaVersion\":5}\n", "preysense.json").expect("initial write");
    assert_eq!(first, AtomicWriteOutcome::Written);
    assert!(!orphan.exists(), "aged orphan temp must be cleaned");
    assert!(fresh.exists(), "fresh temp inside grace window must survive");
    assert!(unrelated.exists(), "unrelated file must survive");

    let second = write_atomic(&target, b"{\"SchemaVersion\":5}\n", "preysense.json")
        .expect("identical write");
    assert_eq!(second, AtomicWriteOutcome::SkippedUnchanged);

    cleanup_orphan_temps(dir.path(), "preysense.json");
    assert!(unrelated.exists());

    let mut saver = CoalescedSaver::new(Duration::from_millis(200), Duration::from_millis(500));
    let t0 = Instant::now();
    saver.mark_dirty(t0);
    assert!(saver.is_pending());
    assert!(!saver.is_due(t0 + Duration::from_millis(100)));
    assert!(saver.is_due(t0 + Duration::from_millis(200)));
    // Repeated dirtying must still flush by max_delay (t0 + 500 ms).
    saver.mark_dirty(t0 + Duration::from_millis(450));
    assert!(!saver.is_due(t0 + Duration::from_millis(480)));
    assert!(saver.is_due(t0 + Duration::from_millis(500)));
    saver.mark_flushed();
    assert!(!saver.is_pending());
}

#[test]
fn dpapi_round_trip_cache_invalidation_and_redacted_debug() {
    let secret_text = "sk-synthetic-üñîçødé-key-9876";
    let protected = protect_to_base64(secret_text).expect("dpapi protect");
    assert!(!protected.contains("synthetic"));
    let decrypted = unprotect_from_base64(&protected).expect("dpapi unprotect");
    assert_eq!(decrypted.as_str(), secret_text);
    assert_eq!(format!("{decrypted:?}"), "<redacted>");

    let mut cache = CredentialCache::new();
    assert_eq!(
        cache.read(Some(&protected)).expect("cache read"),
        Some(secret_text)
    );
    let reused = cache
        .seal_plaintext(secret_text, Some(&protected))
        .expect("reuse matching blob");
    assert_eq!(reused, protected);

    assert_eq!(cache.read(None).expect("invalidate on None"), None);
    let secret_wrap = SecretString::new("ephemeral".to_owned());
    assert_eq!(format!("{secret_wrap:?}"), "<redacted>");

    assert!(unprotect_from_base64("!!!not-base64!!!").is_err());
    assert!(protect_to_base64("").is_err());
}

#[test]
fn lighting_doc_lazy_creation_cleaning_and_reserved_names() {
    let dir = TempDir::new("lighting-doc");
    let path = dir.path().join("nested").join("lighting.json");
    let store = LightingDocumentStore::open(&path);

    // Loading or saving empty content must NOT create file or directory.
    assert!(store.load().expect("load absent").is_none());
    assert_eq!(
        store
            .save(&LightingDocument::default())
            .expect("skip empty"),
        AtomicWriteOutcome::SkippedUnchanged
    );
    assert!(!path.exists());
    assert!(!path.parent().unwrap().exists());

    // Saving real content creates one readable PascalCase JSON file.
    let mut keys = BTreeMap::new();
    keys.insert("W".to_owned(), "#00aec7".to_owned());
    keys.insert("Bad".to_owned(), "not-a-color".to_owned());
    let anim = LightingAnimation {
        name: "Pulse".to_owned(),
        frames: vec![LightingAnimationFrame {
            hold: f64::NAN,
            fade: 999.0,
            keys,
        }],
        music: Some("BEAT".to_owned()),
    };
    let doc = LightingDocument {
        favorites: vec!["aurora".to_owned()],
        swatches: vec!["00aec7".to_owned()],
        animations: vec![anim],
    };
    assert_eq!(
        store.save(&doc).expect("save doc"),
        AtomicWriteOutcome::Written
    );
    let raw = fs::read_to_string(&path).expect("read lighting.json");
    let val: Value = serde_json::from_str(&raw).expect("parse lighting.json");
    assert_eq!(val["Favorites"], json!(["aurora"]));
    assert_eq!(val["Swatches"], json!(["00AEC7"]));
    assert_eq!(val["Animations"][0]["Music"], "beat");
    assert_eq!(val["Animations"][0]["Frames"][0]["Hold"], 0.0);
    assert_eq!(val["Animations"][0]["Frames"][0]["Fade"], 30.0);
    assert_eq!(
        val["Animations"][0]["Frames"][0]["Keys"],
        json!({ "W": "00AEC7" })
    );

    // Import deduplicates animation names cleanly.
    let imported = store
        .import_animation_json(
            r#"{"Name":"Pulse","Frames":[{"Hold":0.5,"Fade":0.1,"Keys":{"A":"FF0000"}}]}"#,
            "fallback",
        )
        .expect("import duplicate name");
    assert_eq!(imported.name, "Pulse 2");

    // Profile JSON parity.
    let profile = LightingProfile {
        name: "Game".to_owned(),
        light_bar: Some(LightBarRequest {
            mode: Some(LightBarMode::Wave),
            color: "00AEC7".to_owned(),
            zones: vec!["Rear".to_owned()],
            brightness: 100,
            speed: 5,
        }),
        ..LightingProfile::default()
    };
    let prof_json = serde_json::to_string_pretty(&profile).expect("serialize profile");
    let parsed_prof: LightingProfile = serde_json::from_str(&prof_json).expect("parse profile");
    assert_eq!(parsed_prof, profile);

    // Reserved Windows device names neutralized.
    assert!(
        safe_json_path("CON", dir.path())
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with('_')
    );
    assert!(
        safe_json_path("LPT9", dir.path())
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with('_')
    );
    assert!(
        safe_json_path("..", dir.path())
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with('_')
    );
}

#[test]
fn all_14_builtin_themes_custom_fallback_and_overlay_palettes() {
    assert_eq!(BUILTIN_APPLICATION_THEMES.len(), 14);
    assert_eq!(DEFAULT_APPLICATION_THEME, ApplicationTheme::Glass);
    // An unknown theme in an existing v5 config falls back cleanly to Glass.
    let v5_legacy: PreySenseConfigV5 = serde_json::from_str(
        r#"{"SchemaVersion": 5, "General": {"Theme": "UnknownTheme"}}"#,
    )
    .expect("v5 config with an unknown theme should deserialize cleanly");
    assert_eq!(v5_legacy.general.theme, ApplicationTheme::Glass);
    assert!(uses_dwm_backdrop(ApplicationTheme::Glass));
    assert!(!uses_dwm_backdrop(ApplicationTheme::Graphite));
    assert!(is_light_theme(ApplicationTheme::Light));
    assert!(is_light_theme(ApplicationTheme::Paper));

    for theme in BUILTIN_APPLICATION_THEMES {
        let palette = application_palette(theme, None);
        assert!(palette.is_valid(), "{theme:?} palette invalid");
        assert!(
            is_readable(&palette),
            "{theme:?} palette failed WCAG AA 4.5:1 contrast"
        );
    }

    // Unreadable Custom theme falls back to the default theme (Glass).
    let bad_custom = ApplicationPalette::from_static(
        "#111111", "#111111", "#111111", "#121212", "#131313", "#222222", "#00AEC7",
    );
    assert!(!is_readable(&bad_custom));
    assert_eq!(
        application_palette(ApplicationTheme::Custom, Some(&bad_custom)),
        application_palette(DEFAULT_APPLICATION_THEME, None)
    );

    // Invalid Custom theme during v4 migration falls back to the default theme (Glass).
    let mut cfg = PreySenseConfigV5::default();
    cfg.general.theme = ApplicationTheme::Custom;
    cfg.general.custom_theme = Some(bad_custom);
    let warnings = cfg.normalize_and_validate().expect("normalize fallback");
    assert_eq!(cfg.general.theme, DEFAULT_APPLICATION_THEME);
    assert!(cfg.general.custom_theme.is_none());
    assert!(!warnings.is_empty());

    // All 12 overlay themes resolve valid palettes.
    for ov in [
        OverlayTheme::MatchApplication,
        OverlayTheme::Dark,
        OverlayTheme::Light,
        OverlayTheme::Grey,
        OverlayTheme::Predator,
        OverlayTheme::Cyberpunk,
        OverlayTheme::Terminal,
        OverlayTheme::Nord,
        OverlayTheme::Mocha,
        OverlayTheme::Amber,
        OverlayTheme::Ice,
        OverlayTheme::Minimal,
    ] {
        let pal = overlay_palette(ov, ApplicationTheme::Graphite, None).expect("overlay palette");
        assert!(pal.is_valid(), "{ov:?} overlay palette invalid");
    }

    assert_eq!(MODE_COLOR_ECO, "#10FF10");
    assert_eq!(MODE_COLOR_QUIET, "#A0FF90");
    assert_eq!(MODE_COLOR_BALANCED, "#00AEC7");
    assert_eq!(MODE_COLOR_PERFORMANCE, "#2E09D0");
    assert_eq!(MODE_COLOR_TURBO, "#C700FF");
}

#[test]
fn bounded_logger_lazy_thread_trimming_fallback_and_redaction() {
    let dir = TempDir::new("logger");
    let cfg = LoggerConfig {
        primary_dir: dir.path().to_path_buf(),
        fallback_dir: None,
        max_file_bytes: 2048,
        trim_target_bytes: 1024,
        queue_capacity: 128,
        rate_limit_window: Duration::ZERO,
        sanitize_context: SanitizeContext {
            user_profile: Some(r"C:\Users\Alice".to_owned()),
            local_app_data: Some(r"C:\Users\Alice\AppData\Local".to_owned()),
            app_data: Some(r"C:\Users\Alice\AppData\Roaming".to_owned()),
            user_name: Some("Alice".to_owned()),
            machine_name: Some("PREDATOR-LAB".to_owned()),
        },
    };

    let logger = BoundedFileLogger::new(cfg);
    assert!(!logger.is_worker_started(), "worker must start lazily");
    let mut called = false;
    logger.debug_lazy(|| {
        called = true;
        "never-evaluated".to_owned()
    });
    assert!(!called, "debug_lazy must skip closure when debug disabled");
    assert!(!logger.is_worker_started());

    // Emit multi-byte UTF-8 lines past max_file_bytes to trigger line-boundary trim.
    for i in 0..80 {
        logger.info(&format!("line-{i:03}-café-日本語-temperature-ok"));
    }
    assert!(logger.flush(Duration::from_secs(3)));
    let log_path = dir.path().join(DEFAULT_LOG_FILE_NAME);
    assert!(log_path.is_file());
    let content = fs::read_to_string(&log_path).expect("trimmed log must stay valid UTF-8");
    assert!(content.len() <= 2048, "trimmed log exceeded max cap");
    assert!(content.contains("line-079"));
    assert!(!content.contains("line-000"));
    assert!(!dir.path().join("logs").exists());

    // Redaction check.
    let sanitized = sanitize_log_message(
        "path=C:\\Users\\Alice\\AppData\\Local\\PreySense\\x.json other=D:\\Users\\Bob\\file.txt api_key=SUPERSECRET --token mytok123 Authorization: Bearer abcdef123456 serial number: SN998877 {12345678-1234-1234-1234-123456789abc} host=PREDATOR-LAB user=Alice",
        &SanitizeContext {
            user_profile: Some(r"C:\Users\Alice".to_owned()),
            local_app_data: Some(r"C:\Users\Alice\AppData\Local".to_owned()),
            app_data: Some(r"C:\Users\Alice\AppData\Roaming".to_owned()),
            user_name: Some("Alice".to_owned()),
            machine_name: Some("PREDATOR-LAB".to_owned()),
        },
    );
    for forbidden in [
        "Alice",
        "Bob",
        "SUPERSECRET",
        "mytok123",
        "abcdef123456",
        "SN998877",
        "12345678-1234-1234-1234-123456789abc",
        "PREDATOR-LAB",
    ] {
        assert!(
            !sanitized.contains(forbidden),
            "forbidden secret '{forbidden}' leaked in: {sanitized}"
        );
    }

    // Clear truncates log without removing unrelated files.
    let unrelated = dir.path().join("preysense.json");
    fs::write(&unrelated, "{}").expect("write unrelated");
    logger.clear();
    assert_eq!(fs::metadata(&log_path).expect("meta").len(), 0);
    assert!(unrelated.exists());
    logger.shutdown();

    // Verify fallback directory activation when primary path is an existing file (unwritable dir).
    let blocker = dir.path().join("blocked-dir");
    fs::write(&blocker, b"not a directory").expect("create blocker file");
    let fallback = dir.path().join("fallback-logs");
    let fb_logger = BoundedFileLogger::new(LoggerConfig {
        primary_dir: blocker,
        fallback_dir: Some(fallback.clone()),
        max_file_bytes: 4096,
        trim_target_bytes: 2048,
        queue_capacity: 64,
        rate_limit_window: Duration::from_secs(10),
        sanitize_context: SanitizeContext::default(),
    });
    fb_logger.set_minimum_level(LogLevel::Warning);
    fb_logger.warn("repeated-warning");
    fb_logger.warn("repeated-warning");
    assert!(fb_logger.flush(Duration::from_secs(2)));
    assert_eq!(fb_logger.active_dir(), fallback);
    assert!(fallback.join(DEFAULT_LOG_FILE_NAME).is_file());
    assert_eq!(fb_logger.recent_warnings_and_errors(5).len(), 1);
    fb_logger.shutdown();
}

#[test]
fn migration_never_overwrites_different_existing_backup_and_preserves_confirmed_330w() {
    let dir = TempDir::new("backup-collision");
    let cfg_path = dir.path().join(CONFIG_FILE_NAME);
    let prior_backup = dir.path().join("preysense.v4.bak.json");
    fs::write(&prior_backup, r#"{"SchemaVersion":4,"Prior":true}"#).expect("seed prior backup");

    let doc = json!({
        "SchemaVersion": 4,
        "General": {
            "Theme": "Custom",
            "CustomTheme": {
                "Background": "#111111",
                "Surface": "#111111",
                "Control": "#111111",
                "Text": "#121212",
                "Secondary": "#131313",
                "Border": "#222222",
                "Accent": "#00AEC7"
            },
            "Hotkeys": {
                "PredatorEco": 5,
                "PredatorQuiet": 4,
                "PredatorBalanced": 3,
                "PredatorPerformance": 2,
                "PredatorTurbo": 1
            }
        },
        "Tuning": {
            "AdapterPowerLimitWatts": 330,
            "AdapterPowerPresetVersion": 0,
            "AdapterPowerLimitConfirmedWatts": 330
        }
    });
    let original = serde_json::to_string_pretty(&doc).expect("serialize");
    fs::write(&cfg_path, &original).expect("write v4");

    let (v5, report) = load_or_migrate_file(&cfg_path).expect("migrate");
    let report = report.expect("report");
    let backup_path = PathBuf::from(report.backup_path.expect("backup path"));
    assert_ne!(
        backup_path, prior_backup,
        "must not overwrite distinct prior backup"
    );
    assert_eq!(
        fs::read_to_string(&backup_path).expect("read new backup"),
        original
    );
    assert_eq!(
        fs::read_to_string(&prior_backup).expect("read prior backup"),
        r#"{"SchemaVersion":4,"Prior":true}"#
    );
    assert_eq!(v5.general.theme, ApplicationTheme::Glass);
    assert!(v5.general.custom_theme.is_none());
    assert_eq!(
        v5.profiles.adapter_power_limit_watts,
        SparseField::Value(330)
    );
    assert_eq!(v5.profiles.adapter_power_preset_version, 1);
    assert_eq!(v5.hotkeys.predator_keys.eco, u32::from(b'5'));
    assert_eq!(v5.hotkeys.predator_keys.turbo, u32::from(b'1'));
}

#[test]
fn compact_curve_validation_and_lighting_import_limits() {
    let bad_pts = vec![V4SoftwareCoolingPoint {
        cpu_temp_c: 60,
        gpu_temp_c: 60,
        cooling_percent: 120,
        gpu_cooling_percent: None,
        cpu_target_rpm: None,
        gpu_target_rpm: None,
    }];
    let packed = pack_software_curve(&bad_pts).expect("pack");
    assert!(unpack_software_curve(&packed).is_err());

    let non_monotonic = vec![
        V4SoftwareCoolingPoint {
            cpu_temp_c: 70,
            gpu_temp_c: 60,
            cooling_percent: 30,
            gpu_cooling_percent: None,
            cpu_target_rpm: None,
            gpu_target_rpm: None,
        },
        V4SoftwareCoolingPoint {
            cpu_temp_c: 65,
            gpu_temp_c: 65,
            cooling_percent: 50,
            gpu_cooling_percent: None,
            cpu_target_rpm: None,
            gpu_target_rpm: None,
        },
    ];
    let packed_nm = pack_software_curve(&non_monotonic).expect("pack nm");
    assert!(unpack_software_curve(&packed_nm).is_err());

    let dir = TempDir::new("lighting-limits");
    let store = LightingDocumentStore::open(dir.path().join("lighting.json"));
    let oversized = " ".repeat((5 * 1024 * 1024) + 1);
    assert!(store.import_animation_json(&oversized, "too-big").is_err());
    assert!(store.save_animation(&LightingAnimation::default()).is_err());
    assert!(
        !store.exists(),
        "failed saves must never create lighting.json"
    );
}

#[test]
fn logger_rate_limits_repeated_warnings_and_reports_suppressed_count() {
    let dir = TempDir::new("logger-ratelimit");
    let logger = BoundedFileLogger::new(LoggerConfig {
        primary_dir: dir.path().to_path_buf(),
        fallback_dir: None,
        max_file_bytes: 8192,
        trim_target_bytes: 4096,
        queue_capacity: 64,
        rate_limit_window: Duration::from_millis(80),
        sanitize_context: SanitizeContext::default(),
    });
    logger.warn("burst-warning");
    logger.warn("burst-warning");
    logger.warn("burst-warning");
    std::thread::sleep(Duration::from_millis(120));
    logger.warn("burst-warning");
    assert!(logger.flush(Duration::from_secs(2)));
    let text = fs::read_to_string(dir.path().join(DEFAULT_LOG_FILE_NAME)).expect("read log");
    assert!(
        text.contains("(suppressed 2 similar)"),
        "expected suppression notice in: {text}"
    );
    logger.shutdown();
}

#[test]
fn sanitize_log_message_handles_turkish_dotted_capital_i_and_unicode_paths() {
    let ctx = SanitizeContext {
        user_profile: Some(r"C:\Users\Alice".to_owned()),
        local_app_data: Some(r"C:\Users\İrem\AppData\Local".to_owned()),
        app_data: None,
        user_name: Some("Alice".to_owned()),
        machine_name: None,
    };
    let input = r"İSTANBUL İİİ path1=C:\Users\Alice\foo path2=c:\users\i̇rem\appdata\local\bar";
    let sanitized = sanitize_log_message(input, &ctx);
    assert!(sanitized.contains("%USERPROFILE%\\foo"), "got: {sanitized}");
    assert!(
        sanitized.contains("%LOCALAPPDATA%\\bar"),
        "got: {sanitized}"
    );
    assert!(!sanitized.contains("Alice"), "got: {sanitized}");
}

#[test]
fn v5_plaintext_api_key_in_extra_is_stripped_and_sealed_never_persisted() {
    let dir = TempDir::new("v5-extra-secret");
    let cfg_path = dir.path().join(CONFIG_FILE_NAME);
    let raw = r#"{
  "SchemaVersion": 5,
  "Games": {
    "SteamGridDbApiKey": "v5-leak-test-key-xyz"
  }
}"#;
    fs::write(&cfg_path, raw).expect("write v5 with leaked key");

    let (cfg, report) = load_or_migrate_file(&cfg_path).expect("load v5");
    assert!(report.is_none());
    assert!(cfg.games.extra.is_empty());
    assert!(cfg.games.steam_grid_db_api_key_protected.is_some());

    let persisted = fs::read_to_string(&cfg_path).expect("read rewritten v5");
    assert!(
        !persisted.contains("v5-leak-test-key-xyz"),
        "plaintext key must never survive in v5 file: {persisted}"
    );

    let (store, _) = ConfigurationStore::open(&cfg_path).expect("reopen v5");
    assert_eq!(
        store
            .read_steam_grid_db_api_key()
            .expect("decrypt")
            .as_deref(),
        Some("v5-leak-test-key-xyz")
    );

    // Even without normalize_and_validate(), export_to_v4_json must drop case-insensitive key in extra.
    let mut unnormalized = PreySenseConfigV5::default();
    unnormalized.games.extra.insert(
        "steamGridDbApiKey".to_owned(),
        Value::from("unnormalized-secret-abc"),
    );
    let exported = unnormalized.export_to_v4_json().expect("export v4");
    assert!(!exported.contains("unnormalized-secret-abc"));
}

#[test]
fn v5_removed_decrease_delay_is_dropped_on_load() {
    let dir = TempDir::new("v5-decrease-delay");
    let cfg_path = dir.path().join(CONFIG_FILE_NAME);
    let raw = r#"{
  "SchemaVersion": 5,
  "Profiles": {
    "DecreaseDelaySeconds": 4
  }
}"#;
    fs::write(&cfg_path, raw).expect("write v5 with removed delay");

    let (cfg, _) = load_or_migrate_file(&cfg_path).expect("load v5");
    assert!(cfg.profiles.extra.is_empty());
    let exported = cfg.export_to_v4_json().expect("export v4");
    assert!(!exported.contains("DecreaseDelaySeconds"));
}

#[test]
fn v4_rollback_export_preserves_all_factory_mode_fields() {
    let mut v5 = PreySenseConfigV5::default();
    let rec = preysense_config::schema::FactoryModeRecord {
        apply_cpu_limits: true,
        cpu_pl1_watts: Some(110),
        cpu_pl2_watts: Some(280),
        tau_seconds: Some(56),
        cpu_boost_mode: Some(2),
        legacy_cpu_boost: Some(true),
        gpu_nominal_power_watts: Some(140),
        gpu_power_cap_watts: Some(140),
        apply_windows_power_mode: true,
        windows_power_mode: Some(preysense_config::schema::WindowsPowerMode::Performance),
        apply_cpu_boost: Some(true),
        apply_cpu_processor_policy: Some(true),
        cpu_p_core_max_frequency_mhz: Some(4800),
        cpu_e_core_max_frequency_mhz: Some(3600),
        apply_gpu_limits: Some(true),
        extra: serde_json::Map::new(),
    };
    for core in ["Quiet", "Balanced", "Performance", "Turbo"] {
        v5.calibration
            .factory_defaults
            .insert(core.to_owned(), rec.clone());
    }
    let exported = v5.export_to_v4_json().expect("export v4");
    let (reimported, report) = parse_config_str(&exported).expect("reimport v4");
    assert!(report.is_some());
    assert_eq!(reimported.calibration.factory_defaults["Turbo"], rec);
}

#[test]
fn logger_flush_does_not_hang_on_queue_overflow() {
    let dir = TempDir::new("logger-overflow");
    let logger = BoundedFileLogger::new(LoggerConfig {
        primary_dir: dir.path().to_path_buf(),
        fallback_dir: None,
        max_file_bytes: 64 * 1024,
        trim_target_bytes: 32 * 1024,
        queue_capacity: 16,
        rate_limit_window: Duration::ZERO,
        sanitize_context: SanitizeContext::default(),
    });
    for i in 0..200 {
        logger.info(&format!("overflow-msg-{i}"));
    }
    assert!(
        logger.flush(Duration::from_secs(3)),
        "flush must complete promptly even after queue overflow"
    );
    logger.shutdown();
}

#[test]
fn v5_json_schema_file_matches_generator_byte_for_byte_and_enforces_contracts() {
    let schema_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("preysense.v5.schema.json");
    let on_disk = fs::read_to_string(&schema_path).expect("read preysense.v5.schema.json");
    let generated = generate_v5_json_schema_pretty();
    assert_eq!(
        on_disk.as_bytes(),
        generated.as_bytes(),
        "preysense.v5.schema.json drifted from generate_v5_json_schema_pretty()"
    );

    let schema = generate_v5_json_schema();
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(schema["required"], json!(["SchemaVersion"]));
    assert_eq!(schema["properties"]["SchemaVersion"]["const"], 5);
    assert_eq!(schema["additionalProperties"], true);
    assert!(
        schema["$defs"]["GamesSection"]["properties"]["SteamGridDbApiKey"]
            .get("not")
            .is_some(),
        "Games.SteamGridDbApiKey must be explicitly forbidden"
    );
    assert!(
        schema["$defs"]["GamesSection"]["patternProperties"]
            .as_object()
            .is_some_and(|m| m.values().all(|v| v == &Value::Bool(false))),
        "case-insensitive SteamGridDbApiKey pattern must be forbidden"
    );

    // Every struct WITH #[serde(flatten)] pub extra allows additionalProperties;
    // every struct WITHOUT it forbids additionalProperties.
    let defs = schema["$defs"].as_object().expect("$defs object");
    for open_def in [
        "GeneralPreferences",
        "DisplayPreferences",
        "BatteryPreferences",
        "HotkeyPreferences",
        "OverlayPreferences",
        "ProfilesSection",
        "ModeProfile",
        "ModeTuningProfile",
        "ModeFanProfile",
        "FactoryModeRecord",
        "CalibrationSection",
        "SessionSection",
        "GameProfile",
        "GamesSection",
        "LightingSection",
        "KeyboardLightingConfig",
        "CoverLightingConfig",
        "DeviceLightingConfig",
    ] {
        assert_eq!(
            defs[open_def]["additionalProperties"], true,
            "{open_def} has serde(flatten) extra and must allow additionalProperties"
        );
    }
    for closed_def in [
        "ApplicationPalette",
        "PredatorShortcutKeys",
        "OverlaySlot",
        "OverlayDesignOverride",
        "CustomOverlayPreset",
        "CpuThermalLimitBaseline",
        "CpuThermalLimitSettings",
        "CompactFanCurveTable",
        "CompactFanPointTable",
        "CompactNativeStageTable",
        "CalibrationProvenance",
        "FanCalibrationRecord",
        "ProcessorPolicyOwnedValueState",
        "ProcessorPolicySnapshotEntryState",
        "ProcessorPolicySnapshotState",
        "IntelEpoOverrideState",
    ] {
        assert_eq!(
            defs[closed_def]["additionalProperties"], false,
            "{closed_def} has no serde(flatten) extra and must forbid additionalProperties"
        );
    }

    // Confirm user PL1/PL2 bounds are 5..=250 while Calibration factory bounds are 5..=1000.
    let user_pl1 = &defs["ModeTuningProfile"]["properties"]["CpuPl1Watts"]["oneOf"][0];
    assert_eq!(user_pl1["minimum"], 5);
    assert_eq!(user_pl1["maximum"], 250);
    let game_pl2 = &defs["GameProfile"]["properties"]["CpuPl2Watts"];
    assert_eq!(game_pl2["minimum"], 5);
    assert_eq!(game_pl2["maximum"], 250);
    assert_eq!(
        defs["CalibrationSection"]["properties"]["FactoryStaticCpuPl2Watts"]["maximum"],
        1000
    );
    assert_eq!(
        defs["FactoryModeRecord"]["required"],
        json!(["CpuPl1Watts", "CpuPl2Watts", "TauSeconds"])
    );
    assert_eq!(
        defs["FactoryModeRecord"]["properties"]["CpuPl1Watts"]["type"],
        "integer"
    );
    assert_eq!(
        defs["FactoryModeRecord"]["properties"]["CpuPl2Watts"]["type"],
        "integer"
    );
    assert_eq!(
        defs["FactoryModeRecord"]["properties"]["TauSeconds"]["type"],
        "integer"
    );
    assert_eq!(
        defs["FactoryModeRecord"]["properties"]["CpuPl2Watts"]["maximum"],
        1000
    );
    assert!(
        defs["CalibrationSection"]
            .get("dependentRequired")
            .is_none(),
        "CalibrationSection must reject null paired values via allOf, not key-only dependentRequired"
    );
    assert_eq!(
        defs["CalibrationSection"]["allOf"].as_array().map(Vec::len),
        Some(2)
    );
}

#[test]
fn validate_v5_document_accepts_default_customized_and_migrated_v4_docs() {
    // 1. Default sparse v5 document.
    let default_val: Value =
        serde_json::from_str(&PreySenseConfigV5::default().to_pretty_json().unwrap()).unwrap();
    let errs = validate_v5_document(&default_val);
    assert!(errs.is_empty(), "default v5 errors: {errs:?}");

    // 2. Customized sparse v5 document covering all sections, compact tables,
    //    SparseOverride states, >250 W factory calibrations, and extension fields.
    let mut cfg = PreySenseConfigV5::default();
    cfg.extra
        .insert("CustomRootExtension".to_owned(), json!({ "enabled": true }));
    cfg.general.language = "tr-TR".to_owned();
    cfg.general.theme = ApplicationTheme::Nord;
    cfg.general.custom_theme = Some(application_palette(ApplicationTheme::Nord, None));
    cfg.display.lcd_overdrive_supported = SparseField::Null;
    cfg.battery.usb_power_off_charging_cutoff_percent = 20;
    cfg.hotkeys.dashboard = SparseField::Value("Ctrl+Alt+D".to_owned());
    cfg.overlay.theme = OverlayTheme::Amber;
    cfg.profiles.balanced.tuning.cpu_pl1_watts = SparseOverride::Value(85);
    cfg.profiles.balanced.tuning.cpu_pl2_watts = SparseOverride::Disabled;
    cfg.profiles.balanced.tuning.tau_seconds = SparseOverride::ExplicitNull;
    cfg.profiles.balanced.tuning.cpu_p_core_max_frequency_mhz = SparseOverride::Value(0);
    cfg.profiles.balanced.tuning.windows_power_mode =
        SparseOverride::Value(preysense_config::schema::WindowsPowerMode::Performance);
    cfg.profiles.balanced.fan.software_curve = Some(
        pack_software_curve(&[
            V4SoftwareCoolingPoint {
                cpu_temp_c: 45,
                gpu_temp_c: 40,
                cooling_percent: 0,
                gpu_cooling_percent: None,
                cpu_target_rpm: Some(0),
                gpu_target_rpm: Some(0),
            },
            V4SoftwareCoolingPoint {
                cpu_temp_c: 75,
                gpu_temp_c: 70,
                cooling_percent: 0,
                gpu_cooling_percent: None,
                cpu_target_rpm: Some(4200),
                gpu_target_rpm: Some(4000),
            },
        ])
        .unwrap(),
    );
    cfg.profiles.eco.fan.software_curve = Some(
        pack_software_curve(&[V4SoftwareCoolingPoint {
            cpu_temp_c: 50,
            gpu_temp_c: 48,
            cooling_percent: 35,
            gpu_cooling_percent: Some(50),
            cpu_target_rpm: None,
            gpu_target_rpm: None,
        }])
        .unwrap(),
    );
    cfg.profiles.quiet.fan.unified_native_points =
        Some(preysense_config::schema::CompactFanPointTable {
            columns: [
                "TempC".to_owned(),
                "BoostPct".to_owned(),
                "TargetRpm".to_owned(),
            ],
            rows: vec![[50, 20, -1], [75, 65, 4200]],
        });
    cfg.profiles.performance.fan.native_stages = Some(pack_native_stages(
        &[V4NativeEcStage {
            cpu_rise_c: 50,
            cpu_fall_c: 0,
            gpu_rise_c: 48,
            gpu_fall_c: 0,
            cpu_target_rpm: 2400,
            gpu_target_rpm: 2200,
            transition_counter: 3,
            filter_enabled: true,
        }],
        Some(5600),
        Some(5400),
    ));
    cfg.profiles.turbo.fan.native_stages = Some(pack_native_stages(&[], Some(5800), Some(5600)));
    cfg.calibration.factory_static_cpu_pl1_watts = Some(140);
    cfg.calibration.factory_static_cpu_pl2_watts = Some(280);
    cfg.calibration.provenance.model = Some("SYNTH-MODEL".to_owned());
    for core in ["Quiet", "Balanced", "Performance", "Turbo"] {
        cfg.calibration.factory_defaults.insert(
            core.to_owned(),
            preysense_config::schema::FactoryModeRecord {
                cpu_pl1_watts: Some(110),
                cpu_pl2_watts: Some(280),
                tau_seconds: Some(56),
                ..Default::default()
            },
        );
    }
    cfg.session.intel_epo_override = Some(preysense_config::schema::IntelEpoOverrideState {
        source_driver_store_path: "oem.inf".to_owned(),
        source_oem_sha256: "abc".to_owned(),
        generated_override_sha256: "def".to_owned(),
        had_pre_existing_external_override: false,
        pre_existing_external_override_base64: None,
        pending_apply: false,
    });
    cfg.games.steam_grid_db_api_key_protected = Some("AQAA-SYNTHETIC".to_owned());
    cfg.games
        .profiles
        .push(preysense_config::schema::GameProfile {
            id: "00000000-0000-4000-8000-000000000099".to_owned(),
            executable_path: "demo.exe".to_owned(),
            display_name: "Demo".to_owned(),
            power_mode: 5,
            enabled: true,
            is_favorite: false,
            date_added_utc: None,
            last_played_utc: None,
            apply_windows_power_mode: false,
            windows_power_mode: None,
            apply_fan_override: false,
            fan_mode: preysense_contracts::FanControlMode::Custom,
            apply_cpu_limits: true,
            cpu_pl1_watts: Some(90),
            cpu_pl2_watts: Some(250),
            tau_seconds: Some(56),
            apply_gpu_limits: false,
            gpu_power_cap_watts: None,
            apply_cpu_boost: false,
            cpu_boost_mode: Some(2),
            apply_cpu_processor_policy: false,
            cpu_p_core_max_frequency_mhz: None,
            cpu_e_core_max_frequency_mhz: None,
            runtime_executables: vec![],
            launch_target: None,
            launch_arguments: None,
            working_directory: None,
            run_as_administrator: false,
            steam_app_id: None,
            store: Some(GameStorePlatform::Steam),
            store_id: None,
            install_directory: None,
            custom_artwork_path: None,
            cached_artwork_path: None,
            cached_landscape_artwork_path: None,
            extra: serde_json::Map::new(),
        });
    cfg.lighting
        .power_mode_colors
        .insert("01".to_owned(), "#22CCAA".to_owned());
    let mut led_colors = BTreeMap::new();
    led_colors.insert(0, "#00AEC7".to_owned());
    led_colors.insert(4095, "#FF0080".to_owned());
    cfg.lighting.devices.insert(
        "dev-0".to_owned(),
        preysense_config::schema::DeviceLightingConfig {
            led_colors,
            ..Default::default()
        },
    );
    cfg.normalize_and_validate()
        .expect("customized v5 normalizes");
    let custom_val: Value = serde_json::from_str(&cfg.to_pretty_json().unwrap()).unwrap();
    let errs = validate_v5_document(&custom_val);
    assert!(errs.is_empty(), "customized v5 errors: {errs:?}");

    // 3. v4-migrated sparse v5 document.
    let dir = TempDir::new("validate-migrated-v5");
    let cfg_path = dir.path().join(CONFIG_FILE_NAME);
    fs::write(&cfg_path, build_synthetic_full_v4_json()).expect("write synthetic v4");
    let (migrated, report) = load_or_migrate_file(&cfg_path).expect("migrate v4");
    assert!(report.is_some());
    let migrated_val: Value =
        serde_json::from_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
    let errs = validate_v5_document(&migrated_val);
    assert!(errs.is_empty(), "migrated v5 errors: {errs:?}");
    assert_eq!(migrated.calibration.factory_static_cpu_pl2_watts, Some(280));
}

#[test]
fn validate_v5_document_rejects_violations() {
    // Future SchemaVersion 6.
    let errs = validate_v5_document(&json!({ "SchemaVersion": 6 }));
    assert!(
        errs.iter()
            .any(|e| e.contains("SchemaVersion") && e.contains('6')),
        "expected SchemaVersion 6 error, got: {errs:?}"
    );

    // Duplicate case-insensitive SchemaVersion.
    let errs = validate_v5_document(&json!({ "SchemaVersion": 5, "schemaVersion": 5 }));
    assert!(errs.iter().any(|e| e.contains("duplicate")));

    // Plaintext SteamGridDbApiKey (exact, case-variant, and even null).
    for key in ["SteamGridDbApiKey", "steamGridDbApiKey"] {
        let doc = json!({
            "SchemaVersion": 5,
            "Games": { key: "secret-key" }
        });
        let errs = validate_v5_document(&doc);
        assert!(
            errs.iter().any(|e| e.contains("SteamGridDbApiKey")),
            "expected plaintext key error for {key}, got: {errs:?}"
        );
    }
    let errs = validate_v5_document(&json!({
        "SchemaVersion": 5,
        "Games": { "SteamGridDbApiKey": null }
    }));
    assert!(errs.iter().any(|e| e.contains("SteamGridDbApiKey")));

    // Bad section type, bad enums, user PL1/PL2 out of 5..=250, factory > 1000,
    // compact table column mismatches, and closed-object extra keys.
    let bad_doc = json!({
        "SchemaVersion": 5,
        "Display": [],
        "General": {
            "Theme": "NotATheme",
            "CustomTheme": {
                "Background": "#000000",
                "Surface": "#111111",
                "Control": "#222222",
                "Text": "#FFFFFF",
                "Secondary": "#CCCCCC",
                "Border": "#333333",
                "Accent": "#00AEC7",
                "Extra": true
            }
        },
        "Profiles": {
            "CustomMethod": "CarrierPigeon",
            "Balanced": {
                "Tuning": {
                    "CpuPl1Watts": 4,
                    "CpuPl2Watts": 251,
                    "WindowsPowerMode": "Turbo"
                },
                "Fan": {
                    "ControlMode": "Hyper",
                    "SoftwareCurve": {
                        "columns": ["CpuTempC", "GpuTempC", "CpuBoostPct"],
                        "unit": "BoostPercent",
                        "rows": [[50, 50, 120, 50]],
                        "extra": 1
                    },
                    "UnifiedNativePoints": {
                        "Columns": ["TempC", "BoostPct"],
                        "Rows": [[50, 20]]
                    },
                    "NativeStages": {
                        "layout_id": "discovery_12",
                        "columns": ["a", "b", "c"],
                        "rows": [[1, 2, 3]],
                        "cpu_ceiling_rpm": null,
                        "gpu_ceiling_rpm": null
                    }
                }
            }
        },
        "Calibration": {
            "FactoryStaticCpuPl1Watts": 140,
            "FactoryStaticCpuPl2Watts": 1200
        },
        "Games": {
            "Profiles": [
                {
                    "PowerMode": 99,
                    "FanMode": "Silent",
                    "Store": "Origin",
                    "CpuPl2Watts": 280
                }
            ]
        },
        "Lighting": {
            "Devices": {
                "d0": {
                    "LedColors": {
                        "00": "#00AEC7",
                        "4096": "#FF0080"
                    }
                }
            }
        }
    });
    let errs = validate_v5_document(&bad_doc);
    for needle in [
        "Display: must be a JSON object",
        "General.Theme",
        "General.CustomTheme.Extra",
        "Profiles.CustomMethod",
        "Profiles.Balanced.Tuning.CpuPl1Watts",
        "Profiles.Balanced.Tuning.CpuPl2Watts",
        "Profiles.Balanced.Tuning.WindowsPowerMode",
        "Profiles.Balanced.Fan.ControlMode",
        "SoftwareCurve.extra",
        "SoftwareCurve.columns",
        "SoftwareCurve.rows[0]: target values",
        "UnifiedNativePoints.Columns",
        "UnifiedNativePoints.Rows[0]: expected 3 columns",
        "NativeStages.columns",
        "NativeStages.rows[0]: expected 8 columns",
        "Calibration.FactoryStaticCpuPl2Watts",
        "Games.Profiles[0].PowerMode",
        "Games.Profiles[0].FanMode",
        "Games.Profiles[0].Store",
        "Games.Profiles[0].CpuPl2Watts",
        "LedColors.00",
        "LedColors.4096",
    ] {
        assert!(
            errs.iter().any(|e| e.contains(needle)),
            "missing expected error containing '{needle}' in: {errs:#?}"
        );
    }

    // FactoryModeRecord must require non-null CpuPl1Watts, CpuPl2Watts, and TauSeconds
    // matching schema.rs::validate_factory_mode_record().
    let bad_factory = json!({
        "SchemaVersion": 5,
        "Calibration": {
            "FactoryStaticCpuPl1Watts": 140,
            "FactoryStaticCpuPl2Watts": null,
            "FactoryDefaults": {
                "Quiet": {},
                "Balanced": { "CpuPl1Watts": null, "CpuPl2Watts": 120, "TauSeconds": 28 },
                "Performance": { "CpuPl1Watts": 110, "CpuPl2Watts": 160, "TauSeconds": 500 },
                "Turbo": { "CpuPl1Watts": 140, "CpuPl2Watts": 280, "TauSeconds": 56 }
            }
        }
    });
    let factory_errs = validate_v5_document(&bad_factory);
    for needle in [
        "Calibration.FactoryStaticCpuLimits",
        "Calibration.FactoryDefaults.Quiet.CpuPl1Watts: required",
        "Calibration.FactoryDefaults.Quiet.CpuPl2Watts: required",
        "Calibration.FactoryDefaults.Quiet.TauSeconds: required",
        "Calibration.FactoryDefaults.Balanced.CpuPl1Watts: must be an integer",
        "Calibration.FactoryDefaults.Performance.TauSeconds: expected 0..=449",
    ] {
        assert!(
            factory_errs.iter().any(|e| e.contains(needle)),
            "missing expected error containing '{needle}' in: {factory_errs:#?}"
        );
    }
    let null_static = json!({
        "SchemaVersion": 5,
        "Calibration": {
            "FactoryStaticCpuPl1Watts": null,
            "FactoryStaticCpuPl2Watts": null
        }
    });
    assert!(
        validate_v5_document(&null_static).is_empty(),
        "both-null static factory limits must remain valid"
    );
}

#[test]
fn advanced_cpu_tuning_is_json_only_omitted_by_default_and_strictly_validated() {
    let default_json = PreySenseConfigV5::default().to_pretty_json().unwrap();
    assert!(
        !default_json.contains(PreySenseConfigV5::ADVANCED_CPU_TUNING_KEY),
        "default config must omit AdvancedCpuTuning"
    );

    let ok_doc = json!({
        "SchemaVersion": 5,
        "AdvancedCpuTuning": {
            "PCores": {
                "0": { "MaxRatio": 50 },
                "7": { "MaxRatio": 48 },
                "11": { "MaxRatio": 46 }
            }
        }
    });
    assert!(validate_v5_document(&ok_doc).is_empty());
    let cfg: PreySenseConfigV5 = serde_json::from_value(ok_doc).unwrap();
    let parsed = cfg.parse_advanced_cpu_tuning().unwrap().unwrap();
    let p_cores = parsed.p_cores.unwrap();
    assert_eq!(p_cores["7"].as_ref().unwrap().max_ratio, Some(48));
    assert_eq!(p_cores["11"].as_ref().unwrap().max_ratio, Some(46));

    // Null disables cleanly.
    let null_doc = json!({ "SchemaVersion": 5, "AdvancedCpuTuning": null });
    assert!(validate_v5_document(&null_doc).is_empty());
    let null_cfg: PreySenseConfigV5 = serde_json::from_value(null_doc).unwrap();
    assert!(null_cfg.parse_advanced_cpu_tuning().unwrap().is_none());

    // Unknown nested fields (e.g. ThermalVelocityBoost) are rejected strictly without
    // preventing the rest of preysense.json from loading.
    let unknown_doc = json!({
        "SchemaVersion": 5,
        "AdvancedCpuTuning": {
            "PCores": {
                "7": { "MaxRatio": 48, "ThermalVelocityBoost": { "Temperature1": 65 } }
            }
        }
    });
    let unknown_cfg: PreySenseConfigV5 = serde_json::from_value(unknown_doc.clone()).unwrap();
    assert!(unknown_cfg.parse_advanced_cpu_tuning().is_err());
    assert!(!validate_v5_document(&unknown_doc).is_empty());

    // Invalid ordinals, empty PCores, missing/out-of-range MaxRatio are rejected.
    for bad in [
        json!({ "SchemaVersion": 5, "AdvancedCpuTuning": { "PCores": {} } }),
        json!({ "SchemaVersion": 5, "AdvancedCpuTuning": { "PCores": { "00": { "MaxRatio": 48 } } } }),
        json!({ "SchemaVersion": 5, "AdvancedCpuTuning": { "PCores": { "16": { "MaxRatio": 48 } } } }),
        json!({ "SchemaVersion": 5, "AdvancedCpuTuning": { "PCores": { "0": { "MaxRatio": 0 } } } }),
        json!({ "SchemaVersion": 5, "AdvancedCpuTuning": { "PCores": { "0": {} } } }),
    ] {
        let bad_cfg: PreySenseConfigV5 = serde_json::from_value(bad.clone()).unwrap();
        assert!(bad_cfg.parse_advanced_cpu_tuning().is_err(), "expected error for {bad}");
        assert!(!validate_v5_document(&bad).is_empty(), "expected schema error for {bad}");
    }

    // SchemaVersion 4 -> 5 migration preserves AdvancedCpuTuning untouched.
    let v4 = r#"{"SchemaVersion":4,"AdvancedCpuTuning":{"PCores":{"7":{"MaxRatio":48}}}}"#;
    let tmp = TempDir::new("adv-cpu-migrate");
    fs::write(tmp.path().join("preysense.json"), v4).unwrap();
    let (store, report) = ConfigurationStore::open(tmp.path().join("preysense.json")).unwrap();
    assert!(report.is_some());
    let migrated = store.snapshot();
    assert_eq!(
        migrated
            .parse_advanced_cpu_tuning()
            .unwrap()
            .unwrap()
            .p_cores
            .unwrap()["7"]
            .as_ref()
            .unwrap()
            .max_ratio,
        Some(48)
    );
}
