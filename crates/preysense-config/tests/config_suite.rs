#![recursion_limit = "256"]

//! Comprehensive unit and integration tests for `preysense-config`.
//! Uses exclusively synthetic, disposable fixtures inside isolated temp directories.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use preysense_config::atomic::{
    AtomicWriteError, AtomicWriteOutcome, CoalescedSaver, cleanup_orphan_temps, write_atomic,
};
use preysense_config::dpapi::{
    CredentialCache, SecretString, protect_to_base64, unprotect_from_base64, wipe_bytes,
};
use preysense_config::json_schema::{
    generate_v5_json_schema, generate_v5_json_schema_pretty, validate_v5_document,
};
use preysense_config::lighting_doc::{
    LightBarMode, LightBarRequest, LightingAnimation, LightingAnimationFrame, LightingDocError,
    LightingDocument, LightingDocumentStore, LightingProfile, MAX_ANIMATION_FRAMES,
    MAX_ANIMATION_NAME_LEN, safe_json_path,
};
use preysense_config::logger::{
    BoundedFileLogger, DEFAULT_LOG_FILE_NAME, LogLevel, LoggerConfig, SanitizeContext,
    sanitize_log_message,
};
use preysense_config::schema::{
    CONFIG_FILE_NAME, CompactFanPointTable, ConfigError, ConfigurationStore, GameStorePlatform,
    PreySenseConfigV5, SparseField, SparseOverride, V4NativeEcStage, V4SoftwareCoolingPoint,
    load_or_migrate_file, pack_native_stages, pack_software_curve, parse_config_str,
    unpack_software_curve,
};
use preysense_config::themes::{
    ApplicationPalette, BUILTIN_APPLICATION_THEMES, DEFAULT_APPLICATION_THEME, MODE_COLOR_BALANCED,
    MODE_COLOR_ECO, MODE_COLOR_PERFORMANCE, MODE_COLOR_QUIET, MODE_COLOR_TURBO,
    application_palette, is_light_theme, is_readable, overlay_palette, uses_dwm_backdrop,
};
use preysense_contracts::{ApplicationTheme, OverlayTheme};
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
        ("older-v4", r#"{"SchemaVersion":4}"#),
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

    // Invalid Custom theme falls back to the default theme (Glass).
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
fn v5_unknown_keys_ignored_on_load_and_omitted_on_save() {
    let dir = TempDir::new("v5-unknown-ignored");
    let cfg_path = dir.path().join(CONFIG_FILE_NAME);
    let raw = r#"{
  "SchemaVersion": 5,
  "ExtraRoot": true,
  "Games": {
    "SteamGridDbApiKey": "ignored-key-xyz"
  },
  "Profiles": {
    "DecreaseDelaySeconds": 4
  }
}"#;
    fs::write(&cfg_path, raw).expect("write v5 with unknown keys");

    let cfg = load_or_migrate_file(&cfg_path).expect("load v5");
    let saved = cfg.to_pretty_json().expect("serialize");
    assert!(!saved.contains("ExtraRoot"));
    assert!(!saved.contains("ignored-key-xyz"));
    assert!(!saved.contains("SteamGridDbApiKey"));
    assert!(!saved.contains("DecreaseDelaySeconds"));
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

    // These sections allow extensions in the authoring schema, while closed
    // definitions constrain their properties.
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
            "{open_def} must allow additionalProperties"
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
            "{closed_def} must forbid additionalProperties"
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
fn validate_v5_document_accepts_default_and_customized_docs() {
    // 1. Default sparse v5 document.
    let default_val: Value =
        serde_json::from_str(&PreySenseConfigV5::default().to_pretty_json().unwrap()).unwrap();
    let errs = validate_v5_document(&default_val);
    assert!(errs.is_empty(), "default v5 errors: {errs:?}");

    // 2. Customized sparse v5 document covering all sections, compact tables,
    //    SparseOverride states, >250 W factory calibrations, and extension fields.
    let mut cfg = PreySenseConfigV5::default();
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
            apply_cpu_thermal_limit: false,
            cpu_thermal_limit_celsius: None,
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
        "Profiles.CustomMethod",
        "Profiles.Balanced.Tuning.CpuPl1Watts",
        "Profiles.Balanced.Tuning.CpuPl2Watts",
        "Profiles.Balanced.Tuning.WindowsPowerMode",
        "Profiles.Balanced.Fan.ControlMode",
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

    // SchemaVersion 4 is rejected untouched.
    let v4 = r#"{"SchemaVersion":4,"AdvancedCpuTuning":{"PCores":{"7":{"MaxRatio":48}}}}"#;
    let tmp = TempDir::new("adv-cpu-reject-v4");
    let v4_path = tmp.path().join("preysense.json");
    fs::write(&v4_path, v4).unwrap();
    assert!(ConfigurationStore::open(&v4_path).is_err());
    assert_eq!(fs::read_to_string(&v4_path).unwrap(), v4);
}

#[test]
fn closed_pcore_authoring_schema_rejects_keys_that_runtime_ignores() {
    let schema = generate_v5_json_schema();
    let defs = &schema["$defs"];
    let cores = &defs["AdvancedCpuTuningSettings"]["properties"]["PCores"];
    assert_eq!(cores["additionalProperties"], false);
    assert_eq!(
        cores["patternProperties"]["^([0-9]|1[0-5])$"]["$ref"],
        "#/$defs/CoreRatioSettings"
    );
    assert_eq!(defs["CoreRatioSettings"]["additionalProperties"], false);
    assert!(
        defs["CoreRatioSettings"]["properties"]
            .get("FutureOption")
            .is_none()
    );

    let mut doc = json!({
        "SchemaVersion": 5,
        "AdvancedCpuTuning": { "PCores": { "7": { "MaxRatio": 48 } } }
    });
    assert!(validate_v5_document(&doc).is_empty());
    doc["AdvancedCpuTuning"]["PCores"]["7"]["FutureOption"] = json!(true);
    assert_eq!(
        validate_v5_document(&doc),
        ["AdvancedCpuTuning.PCores.7.FutureOption: unknown property is not allowed"]
    );
    let config = parse_config_str(&doc.to_string()).unwrap();
    let tuning = config.parse_advanced_cpu_tuning().unwrap().unwrap();
    assert_eq!(
        tuning.p_cores.unwrap()["7"].as_ref().unwrap().max_ratio,
        Some(48)
    );
}

#[test]
fn synchronous_update_persists_an_identical_pending_edit() {
    let dir = TempDir::new("persist-pending");
    let path = dir.path().join(CONFIG_FILE_NAME);
    let store = ConfigurationStore::open(&path).unwrap();
    store.update(|cfg| cfg.overlay.enabled = true).unwrap();
    store
        .mark_dirty_update(Instant::now(), |cfg| cfg.overlay.scale_percent = 120)
        .unwrap();

    assert_eq!(
        store.update(|cfg| cfg.overlay.scale_percent = 120).unwrap(),
        AtomicWriteOutcome::Written
    );
    let saved = load_or_migrate_file(&path).unwrap();
    assert_eq!(saved.overlay.scale_percent, 120);
    assert_eq!(store.persisted_revision(), store.revision());
    assert_eq!(store.next_flush_deadline(), None);
}

#[test]
fn invalid_dirty_merge_preserves_the_concurrent_edit_without_replaying_the_mutator() {
    let dir = TempDir::new("invalid-dirty-merge");
    let path = dir.path().join(CONFIG_FILE_NAME);
    let store = ConfigurationStore::open(&path).unwrap();
    store
        .update(|cfg| {
            cfg.calibration.factory_static_cpu_pl1_watts = Some(45);
            cfg.calibration.factory_static_cpu_pl2_watts = Some(65);
        })
        .unwrap();

    let now = Instant::now();
    let result = store.mark_dirty_update(now, |draft| {
        // Update one limit after the outer edit has taken its snapshot.
        store
            .mark_dirty_update(now, |cfg| {
                cfg.calibration.factory_static_cpu_pl2_watts = Some(75);
            })
            .unwrap();
        draft.calibration.factory_static_cpu_pl1_watts = None;
        draft.calibration.factory_static_cpu_pl2_watts = None;
    });
    assert!(matches!(
        result,
        Err(ConfigError::Validation { field: "config", .. })
    ));
    store.flush().unwrap();
    let saved = load_or_migrate_file(&path).unwrap();
    assert_eq!(saved.calibration.factory_static_cpu_pl1_watts, Some(45));
    assert_eq!(saved.calibration.factory_static_cpu_pl2_watts, Some(75));
}

#[test]
fn secret_equality_matches_contents_and_wiping_clears_every_byte() {
    let mut bytes = *b"synthetic secret";
    wipe_bytes(&mut bytes);
    assert_eq!(bytes, [0; b"synthetic secret".len()]);

    let first = SecretString::new("synthetic a".to_owned());
    assert_eq!(first, first.clone());
    assert_ne!(first, SecretString::new("synthetic b".to_owned()));
}

#[test]
fn lighting_frames_default_to_half_second_and_exports_preserve_regular_names() {
    let frame: LightingAnimationFrame = serde_json::from_str("{}").unwrap();
    assert_eq!(frame.hold, 0.5);

    let dir = std::path::Path::new("profiles");
    for name in ["COM0", "LPT10", "AB12", "Regular profile"] {
        assert_eq!(safe_json_path(name, dir), dir.join(format!("{name}.json")));
    }
    for name in ["CON.txt", "COM1", "LPT9"] {
        assert_eq!(safe_json_path(name, dir), dir.join(format!("_{name}.json")));
    }
}

#[test]
fn atomic_replace_error_paths_orphan_cleanup_and_coalescer_bounds() {
    let dir = TempDir::new("atomic-edges");

    // Validation errors before touching disk.
    assert!(matches!(
        write_atomic(&dir.path().join("a.json"), b"{}", "   "),
        Err(AtomicWriteError::EmptyPrefix)
    ));
    assert!(matches!(
        write_atomic(std::path::Path::new("bare.json"), b"{}", "preysense.json"),
        Err(AtomicWriteError::MissingDirectory(_))
    ));

    // Overwriting existing file with different bytes exercises ReplaceFileW.
    let target = dir.path().join("nested").join("cfg.json");
    assert_eq!(
        write_atomic(&target, b"{\"a\":1}\n", "cfg.json").unwrap(),
        AtomicWriteOutcome::Written
    );
    assert_eq!(
        write_atomic(&target, b"{\"a\":2}\n", "cfg.json").unwrap(),
        AtomicWriteOutcome::Written
    );
    assert_eq!(fs::read(&target).unwrap(), b"{\"a\":2}\n");

    // Equal-length buffers differing past the 8192-byte read chunk are not skipped.
    let mut big1 = vec![b'A'; 9000];
    let mut big2 = vec![b'A'; 9000];
    big2[8500] = b'B';
    assert_eq!(
        write_atomic(&target, &big1, "cfg.json").unwrap(),
        AtomicWriteOutcome::Written
    );
    assert_eq!(
        write_atomic(&target, &big2, "cfg.json").unwrap(),
        AtomicWriteOutcome::Written
    );
    big1[8500] = b'B';
    assert_eq!(
        write_atomic(&target, &big1, "cfg.json").unwrap(),
        AtomicWriteOutcome::SkippedUnchanged
    );

    // Locked target (share_mode(0)) triggers Win32Replace failure and TempFileGuard cleans up .tmp files.
    let locked = dir.path().join("locked.json");
    fs::write(&locked, b"locked").unwrap();
    let _exclusive = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&locked)
            .unwrap()
    };
    assert!(matches!(
        write_atomic(&locked, b"new-bytes", "locked.json"),
        Err(AtomicWriteError::Win32Replace { .. })
    ));
    drop(_exclusive);
    let remaining_tmps: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(remaining_tmps.is_empty(), "temp file leaked on error");

    // cleanup_orphan_temps removes only stale (>=60s) matching .tmp files.
    let stale_match = dir.path().join("cfg.json.1.1.tmp");
    let fresh_match = dir.path().join("cfg.json.1.2.tmp");
    let stale_other = dir.path().join("other.json.1.1.tmp");
    for p in [&stale_match, &fresh_match, &stale_other] {
        fs::write(p, b"tmp").unwrap();
    }
    let old_time = SystemTime::now() - Duration::from_secs(120);
    for p in [&stale_match, &stale_other] {
        let f = fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_modified(old_time).unwrap();
    }
    cleanup_orphan_temps(dir.path(), "cfg.json");
    assert!(!stale_match.exists());
    assert!(fresh_match.exists());
    assert!(stale_other.exists());

    // CoalescedSaver clamps max_delay < debounce and clears on mark_flushed.
    let mut saver = CoalescedSaver::new(Duration::from_millis(200), Duration::from_millis(50));
    assert_eq!(saver.next_deadline(), None);
    let t0 = Instant::now();
    saver.mark_dirty(t0);
    assert_eq!(saver.next_deadline(), Some(t0 + Duration::from_millis(200)));
    assert!(!saver.is_due(t0 + Duration::from_millis(199)));
    assert!(saver.is_due(t0 + Duration::from_millis(200)));
    saver.mark_flushed();
    assert!(!saver.is_pending());
    assert_eq!(saver.next_deadline(), None);
}

#[test]
fn lighting_names_that_clean_to_empty_do_not_create_a_document() {
    let dir = TempDir::new("lighting-empty-cleaned-name");
    let path = dir.path().join("lighting.json");
    let store = LightingDocumentStore::open(&path);
    let animation = LightingAnimation {
        name: "\u{7}".to_owned(),
        frames: vec![LightingAnimationFrame::default()],
        music: None,
    };
    let doc = LightingDocument {
        animations: vec![animation.clone()],
        ..Default::default()
    };

    assert!(doc.cleaned().is_empty());
    assert_eq!(
        store.save(&doc).unwrap(),
        AtomicWriteOutcome::SkippedUnchanged
    );
    assert!(matches!(
        store.save_animation(&animation),
        Err(LightingDocError::EmptyName)
    ));
    assert!(!path.exists());
}

#[test]
fn lighting_doc_crud_truncation_dedup_and_malformed_inputs() {
    let dir = TempDir::new("lighting-crud");
    let cfg_path = dir.path().join("preysense.json");
    let store = LightingDocumentStore::beside_config(&cfg_path);
    assert_eq!(store.path(), dir.path().join("lighting.json"));

    // Malformed JSON and BOM handling on load.
    fs::write(store.path(), "{not valid json").unwrap();
    assert!(matches!(store.load(), Err(LightingDocError::Json(_))));
    fs::write(
        store.path(),
        "\u{FEFF}{\"Favorites\":[\"Glow\",\"glow\",\"  \"],\"Swatches\":[],\"Animations\":[]}",
    )
    .unwrap();
    let loaded = store.load().unwrap().unwrap();
    assert_eq!(loaded.favorites, vec!["Glow".to_owned()]);

    // save_animation cleans control chars/length, replaces case-insensitively.
    let long_name = format!("  {}\x07  ", "A".repeat(80));
    let saved = store
        .save_animation(&LightingAnimation {
            name: long_name,
            frames: vec![LightingAnimationFrame::default(); MAX_ANIMATION_FRAMES + 25],
            music: Some("invalid-mode".to_owned()),
        })
        .unwrap();
    assert_eq!(saved.name.chars().count(), MAX_ANIMATION_NAME_LEN);
    assert_eq!(saved.frames.len(), MAX_ANIMATION_FRAMES);
    assert_eq!(saved.music, None);

    // rename_animation: empty, missing, collision, and success.
    assert!(matches!(
        store.rename_animation(&saved.name, "   "),
        Err(LightingDocError::EmptyName)
    ));
    assert!(store.rename_animation("Missing", "NewName").unwrap().is_none());
    store
        .save_animation(&LightingAnimation {
            name: "Second".to_owned(),
            frames: vec![LightingAnimationFrame::default()],
            music: None,
        })
        .unwrap();
    assert!(
        store
            .rename_animation(&saved.name, "second")
            .unwrap()
            .is_none(),
        "collision must return Ok(None)"
    );
    let renamed = store
        .rename_animation(&saved.name, "First")
        .unwrap()
        .expect("rename");
    assert_eq!(renamed.name, "First");

    // import_animation_json: invalid JSON, empty frames, BOM + fallback name, long stem collision.
    assert!(matches!(
        store.import_animation_json("not json", "fallback"),
        Err(LightingDocError::InvalidAnimation)
    ));
    assert!(matches!(
        store.import_animation_json(r#"{"Name":"Empty","Frames":[]}"#, "fallback"),
        Err(LightingDocError::InvalidAnimation)
    ));
    let bom_import = store
        .import_animation_json(
            "\u{FEFF}{\"Name\":\"\",\"Frames\":[{\"Hold\":0.5,\"Fade\":0.0,\"Keys\":{}}]}",
            "  ",
        )
        .unwrap();
    assert_eq!(bom_import.name, "Animation");

    let max_stem = "X".repeat(MAX_ANIMATION_NAME_LEN);
    store
        .save_animation(&LightingAnimation {
            name: max_stem.clone(),
            frames: vec![LightingAnimationFrame::default()],
            music: None,
        })
        .unwrap();
    let collided = store
        .import_animation_json(
            &format!(r#"{{"Name":"{max_stem}","Frames":[{{"Hold":0.5}}]}}"#),
            "fallback",
        )
        .unwrap();
    assert!(collided.name.chars().count() <= MAX_ANIMATION_NAME_LEN);
    assert!(collided.name.ends_with(" 2"));

    // delete_animation: empty, missing, existing.
    assert!(!store.delete_animation("   ").unwrap());
    assert!(!store.delete_animation("NoSuch").unwrap());
    assert!(store.delete_animation("first").unwrap());
    assert!(!store.delete_animation("First").unwrap());
}

#[test]
fn dpapi_whitespace_and_cache_invalidation_on_mismatch() {
    assert!(protect_to_base64("   ").is_err());
    let mut cache = CredentialCache::new();
    let old_blob = protect_to_base64("old-secret").unwrap();
    let new_blob = cache
        .seal_plaintext("new-secret", Some(&old_blob))
        .expect("re-seal");
    assert_ne!(new_blob, old_blob);
    assert_eq!(cache.read(Some(&new_blob)).unwrap(), Some("new-secret"));
    assert!(cache.seal_plaintext("   ", Some(&new_blob)).is_err());
    assert_eq!(cache.read(None).unwrap(), None);
}

#[test]
fn obsolete_backdrop_is_ignored_like_any_unknown_general_key() {
    let dir = TempDir::new("backdrop-upgrade");
    let path = dir.path().join(CONFIG_FILE_NAME);
    for value in [json!("MicaAlt"), json!("Solid"), json!({"unknown": true})] {
        let doc = json!({
            "SchemaVersion": 5,
            "General": { "BackdropMode": value, "Language": "fr-FR", "Theme": "Glass" }
        });
        assert!(validate_v5_document(&doc).is_empty());
        let raw = doc.to_string();
        fs::write(&path, &raw).unwrap();
        let store = ConfigurationStore::open(&path).unwrap();
        assert_eq!(store.snapshot().general.theme, ApplicationTheme::Glass);
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        store
            .update(|cfg| cfg.general.debug_logging = true)
            .unwrap();
        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["General"]["Language"], "fr-FR");
        assert!(saved["General"].get("BackdropMode").is_none());
    }
}

#[test]
fn promoted_v5_fields_and_fan_profile_validation_parity() {
    let valid_doc = json!({
        "SchemaVersion": 5,
        "General": {
            "StartMinimized": true,
            "MinimizeToTrayOnClose": false,
            "ReducedMotion": true
        },
        "Overlay": {
            "StudioPresetJson": "{\"id\":\"minimal\"}",
            "StudioThemeId": "aurora",
            "StudioOpacityPercent": 85,
            "StudioCornerRadiusDip": 12.5
        },
        "Profiles": {
            "Balanced": {
                "Fan": {
                    "UnifiedNativePoints": {
                        "Columns": ["TempC", "BoostPct", "TargetRpm"],
                        "Rows": [[40, 30, 1800], [80, 100, -1]]
                    },
                    "NativeLeadInPercent": 25,
                    "NativeHysteresisCelsius": 3,
                    "NativeTransitionCounter": 200,
                    "SoftwareCurveAnchors": [true, [40, 60, 80]]
                }
            }
        }
    });
    assert!(
        validate_v5_document(&valid_doc).is_empty(),
        "unexpected errors: {:?}",
        validate_v5_document(&valid_doc)
    );
    let parsed: PreySenseConfigV5 = serde_json::from_value(valid_doc.clone()).unwrap();
    parsed.validate().expect("valid promoted fields");
    let round_trip = serde_json::to_value(&parsed).unwrap();
    assert_eq!(round_trip["Overlay"]["StudioOpacityPercent"], 85);
    assert_eq!(round_trip["Overlay"]["StudioCornerRadiusDip"], 12.5);

    // Invalid promoted/fan fields are rejected by both validate_v5_document and PreySenseConfigV5::validate.
    for bad in [
        json!({ "SchemaVersion": 5, "Overlay": { "StudioThemeId": "   " } }),
        json!({ "SchemaVersion": 5, "Overlay": { "StudioOpacityPercent": 101 } }),
        json!({ "SchemaVersion": 5, "Overlay": { "StudioCornerRadiusDip": 65.0 } }),
        json!({ "SchemaVersion": 5, "Profiles": { "Balanced": { "Fan": { "SoftwareCurveAnchors": ["not-bool", [40]] } } } }),
    ] {
        assert!(
            !validate_v5_document(&bad).is_empty(),
            "schema validator must reject {bad}"
        );
        let cfg: PreySenseConfigV5 = serde_json::from_value(bad.clone()).unwrap();
        assert!(cfg.validate().is_err(), "struct validator must reject {bad}");
    }

    // SparseField null vs absent + UnifiedNativePoints / NaN validation in Rust structs.
    let mut cfg = PreySenseConfigV5::default();
    cfg.general.last_update_check_version = SparseField::Null;
    let json_str = cfg.to_pretty_json().unwrap();
    assert!(json_str.contains("\"LastUpdateCheckVersion\": null"));

    let mut bad_nan = PreySenseConfigV5::default();
    bad_nan.overlay.studio_corner_radius_dip = Some(f64::NAN);
    assert!(bad_nan.validate().is_err());

    let mut bad_points = PreySenseConfigV5::default();
    bad_points.profiles.balanced.fan.unified_native_points = Some(CompactFanPointTable {
        columns: ["TempC".into(), "BoostPct".into(), "TargetRpm".into()],
        rows: vec![[130, 50, 2000]],
    });
    assert!(bad_points.validate().is_err());
}
