//! Sparse `SchemaVersion = 5` configuration model with:
//! - Default omission and explicit preservation of absent (`Inherit`), `null`, `0`, `Disabled`,
//!   and `Value` states via `SparseField<T>` and `SparseOverride<T>`.
//! - Compact, lossless, self-describing `CompactFanCurveTable` and `CompactNativeStageTable`.
//! - Separate logical sections: User Preferences (`General`, `Display`, `Battery`, `Hotkeys`,
//!   `Overlay`), `Profiles`, `Calibration` (full provenance, never dropped), `Session`, `Games`,
//!   and `Lighting` — zero live runtime telemetry serialized.
//! - Unknown field retention at root, sections, tuning profiles, and nested objects.
//! - Complete `SchemaVersion = 4` importer creating an untouched byte-for-byte backup before
//!   replacement, strict rejection without modifying rejected files, and `SchemaVersion = 4`
//!   rollback export for returning to the C# application.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};

use preysense_contracts::{
    ApplicationTheme, CalibrationProvenance, CompactFanCurveTable, CompactNativeStageTable,
    ConfigMigrationReport, FanControlMethod, FanControlMode, FanTargetUnit, OverlayTheme,
    PolicyOverride, TemperatureUnit, UpdateCheckFrequency,
};
use preysense_defs::{
    CONFIG_SCHEMA_VERSION, LEGACY_CONFIG_SCHEMA_VERSION, USER_POWER_LIMIT_MAX_WATTS,
    USER_POWER_LIMIT_MIN_WATTS,
};
use serde::de::{self, DeserializeOwned, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use thiserror::Error;

use crate::atomic::{self, AtomicWriteError, AtomicWriteOutcome, CoalescedSaver};
use crate::dpapi::{CredentialCache, DpapiError, SecretString};
use crate::themes::{self, ApplicationPalette, DEFAULT_ACCENT_HEX, DEFAULT_APPLICATION_THEME};

/// Canonical config file name beside `PreySense.exe`.
pub const CONFIG_FILE_NAME: &str = "preysense.json";

/// Canonical mode key ordering matching C# serialization (`Quiet`, `Eco`, `Balanced`, `Performance`, `Turbo`).
pub const CANONICAL_MODE_ORDER: [&str; 5] = ["Quiet", "Eco", "Balanced", "Performance", "Turbo"];

/// Absolute measured/factory CPU PL1/PL2 bounds in watts (never clamped to user 250 W limit).
pub const FACTORY_POWER_LIMIT_MIN_WATTS: u32 = 5;
pub const FACTORY_POWER_LIMIT_MAX_WATTS: u32 = 1000;

/// Maximum Tau duration (449 = Infinite).
pub const MAX_TAU_SECONDS: u32 = 449;
/// Disabled EC stage trip temperature sentinel.
pub const DISABLED_TRIP_CELSIUS: u16 = 127;
/// Maximum software fan hysteresis ceiling (encoding bound).
pub const MAX_HYSTERESIS_CELSIUS: u32 = 126;
/// Maximum overlay coupled slots.
pub const MAX_OVERLAY_SLOTS: usize = 8;
/// Maximum JSON-only per-physical-P-core ratio override entries.
pub const MAX_ADVANCED_CPU_PCORES: usize = 16;
/// Maximum lighting device profiles.
pub const MAX_LIGHTING_DEVICES: usize = 128;
/// Maximum game profiles.
pub const MAX_GAME_PROFILES: usize = 2048;

static FALLBACK_ID_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Errors raised while parsing, migrating, validating, exporting, or saving configuration.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("configuration JSON is malformed: {0}")]
    MalformedJson(#[from] serde_json::Error),
    #[error("configuration root must be a JSON object")]
    RootNotObject,
    #[error("duplicate SchemaVersion key at root; file was not modified")]
    DuplicateSchemaVersion,
    #[error("SchemaVersion is missing or unsupported; file was not modified")]
    MissingSchemaVersion,
    #[error(
        "SchemaVersion {0} is older than minimum supported baseline ({LEGACY_CONFIG_SCHEMA_VERSION}); file was not modified"
    )]
    UnsupportedOlderSchema(i64),
    #[error(
        "SchemaVersion {0} is newer than this build ({CONFIG_SCHEMA_VERSION}); file was not modified"
    )]
    UnsupportedFutureSchema(i64),
    #[error("configuration validation failed at '{field}': {message}")]
    Validation {
        field: &'static str,
        message: String,
    },
    #[error("compact fan table error: {0}")]
    CompactTable(String),
    #[error("DPAPI credential error: {0}")]
    Dpapi(#[from] DpapiError),
    #[error("I/O error for '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("atomic write failed: {0}")]
    Atomic(#[from] AtomicWriteError),
}

// ---------------------------------------------------------------------------
// Sparse tri-/quad-state value wrappers
// ---------------------------------------------------------------------------

/// Distinguishes absent (omitted), explicit `null`, and explicit `Value(T)` (including `0`/`false`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SparseField<T> {
    #[default]
    Absent,
    Null,
    Value(T),
}

impl<T> SparseField<T> {
    pub fn is_absent(&self) -> bool {
        matches!(self, Self::Absent)
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn as_option(&self) -> Option<&T> {
        match self {
            Self::Value(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_option_mut(&mut self) -> Option<&mut T> {
        match self {
            Self::Value(v) => Some(v),
            _ => None,
        }
    }

    pub fn from_option_preserve_null(opt: Option<T>) -> Self {
        match opt {
            Some(v) => Self::Value(v),
            None => Self::Null,
        }
    }

    pub fn from_option_omit_none(opt: Option<T>) -> Self {
        match opt {
            Some(v) => Self::Value(v),
            None => Self::Absent,
        }
    }

    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> SparseField<U> {
        match self {
            Self::Absent => SparseField::Absent,
            Self::Null => SparseField::Null,
            Self::Value(v) => SparseField::Value(f(v)),
        }
    }
}

impl<T: Serialize> Serialize for SparseField<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Absent | Self::Null => serializer.serialize_none(),
            Self::Value(v) => v.serialize(serializer),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for SparseField<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Option::<T>::deserialize(deserializer).map(|opt| match opt {
            Some(v) => Self::Value(v),
            None => Self::Null,
        })
    }
}

/// Preserves all five semantic states required by SchemaVersion 5:
/// - `Inherit` (key absent / omitted in JSON)
/// - `ExplicitNull` (key present with literal `null`)
/// - `Disabled` (key present with `"disabled"`)
/// - `Value(T)` (literal JSON value including `0` / `false`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SparseOverride<T> {
    #[default]
    Inherit,
    ExplicitNull,
    Disabled,
    Value(T),
}

impl<T> SparseOverride<T> {
    pub fn is_inherit(&self) -> bool {
        matches!(self, Self::Inherit)
    }

    pub fn is_disabled(&self) -> bool {
        matches!(self, Self::Disabled)
    }

    pub fn is_explicit_null(&self) -> bool {
        matches!(self, Self::ExplicitNull)
    }

    pub fn as_option(&self) -> Option<&T> {
        match self {
            Self::Value(v) => Some(v),
            _ => None,
        }
    }

    pub fn to_policy_override(self) -> PolicyOverride<T> {
        match self {
            Self::Inherit | Self::ExplicitNull => PolicyOverride::Inherit,
            Self::Disabled => PolicyOverride::Disabled,
            Self::Value(v) => PolicyOverride::Value(v),
        }
    }

    pub fn from_policy_override(policy: PolicyOverride<T>) -> Self {
        match policy {
            PolicyOverride::Inherit => Self::Inherit,
            PolicyOverride::Disabled => Self::Disabled,
            PolicyOverride::Value(v) => Self::Value(v),
        }
    }
}

impl<T: Serialize> Serialize for SparseOverride<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Inherit | Self::ExplicitNull => serializer.serialize_none(),
            Self::Disabled => serializer.serialize_str("disabled"),
            Self::Value(v) => v.serialize(serializer),
        }
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for SparseOverride<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        match value {
            Value::Null => Ok(Self::ExplicitNull),
            Value::String(ref s) if s.eq_ignore_ascii_case("disabled") => Ok(Self::Disabled),
            other => serde_json::from_value(other)
                .map(Self::Value)
                .map_err(de::Error::custom),
        }
    }
}

// ---------------------------------------------------------------------------
// Shared helper enums
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AccentColorMode {
    #[default]
    ThemeDefault,
    Windows,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum OverlayOrientation {
    #[default]
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum WindowsPowerMode {
    Efficiency,
    #[default]
    Balanced,
    Performance,
    Unchanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SoftwareFanResponseMode {
    Fast = 0,
    #[default]
    Balanced = 1,
    Smooth = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GameStorePlatform {
    Epic = 0,
    Gog = 1,
    Xbox = 2,
    Steam = 3,
    Standalone = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum ModeKeyBehaviorConfig {
    #[default]
    Cycle = 0,
    ToggleTurbo = 1,
    TogglePerformance = 2,
}

/// Compact lossless table for `UnifiedNativePoints` (`[TempC, BoostPct, TargetRpmOrNeg1]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CompactFanPointTable {
    pub columns: [String; 3],
    pub rows: Vec<[i32; 3]>,
}

// ---------------------------------------------------------------------------
// Root SchemaVersion 5 configuration model
// ---------------------------------------------------------------------------

/// JSON-only per-physical-P-core maximum turbo ratio settings (`AdvancedCpuTuning`).
/// Unknown properties are rejected strictly to match C# `CpuAdvancedTuning.Settings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdvancedCpuTuningSettings {
    #[serde(rename = "PCores")]
    pub p_cores: Option<BTreeMap<String, Option<CoreRatioSettings>>>,
}

/// JSON-only single P-core ratio cap (`AdvancedCpuTuning.PCores["<ordinal>"]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreRatioSettings {
    #[serde(rename = "MaxRatio")]
    pub max_ratio: Option<i32>,
}

/// Canonical sparse `preysense.json` SchemaVersion 5 root document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PreySenseConfigV5 {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "GeneralPreferences::is_default")]
    pub general: GeneralPreferences,
    #[serde(default, skip_serializing_if = "DisplayPreferences::is_default")]
    pub display: DisplayPreferences,
    #[serde(default, skip_serializing_if = "BatteryPreferences::is_default")]
    pub battery: BatteryPreferences,
    #[serde(default, skip_serializing_if = "HotkeyPreferences::is_default")]
    pub hotkeys: HotkeyPreferences,
    #[serde(default, skip_serializing_if = "OverlayPreferences::is_default")]
    pub overlay: OverlayPreferences,
    #[serde(default, skip_serializing_if = "ProfilesSection::is_default")]
    pub profiles: ProfilesSection,
    #[serde(default, skip_serializing_if = "CalibrationSection::is_empty")]
    pub calibration: CalibrationSection,
    #[serde(default, skip_serializing_if = "SessionSection::is_default")]
    pub session: SessionSection,
    #[serde(default, skip_serializing_if = "GamesSection::is_default")]
    pub games: GamesSection,
    #[serde(default, skip_serializing_if = "LightingSection::is_default")]
    pub lighting: LightingSection,
    #[serde(default, skip_serializing_if = "DiscoveryHintsSection::is_empty")]
    pub discovery_hints: DiscoveryHintsSection,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for PreySenseConfigV5 {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            general: GeneralPreferences::default(),
            display: DisplayPreferences::default(),
            battery: BatteryPreferences::default(),
            hotkeys: HotkeyPreferences::default(),
            overlay: OverlayPreferences::default(),
            profiles: ProfilesSection::default(),
            calibration: CalibrationSection::default(),
            session: SessionSection::default(),
            games: GamesSection::default(),
            lighting: LightingSection::default(),
            discovery_hints: DiscoveryHintsSection::default(),
            extra: Map::new(),
        }
    }
}

impl PreySenseConfigV5 {
    /// Serializes to readable 2-space JSON with `\n` endings and single-line compact table rows.
    /// Plaintext `Games.SteamGridDbApiKey` is never serialized (`#[serde(skip)]`).
    pub fn to_pretty_json(&self) -> Result<String, ConfigError> {
        let value = serde_json::to_value(self)?;
        Ok(format_value_with_compact_tables(&value))
    }

    /// Exports representable settings back to canonical C#-compatible `SchemaVersion = 4` JSON.
    pub fn export_to_v4_json(&self) -> Result<String, ConfigError> {
        let value = self.to_v4_value()?;
        let mut text = serde_json::to_string_pretty(&value)?;
        text.push('\n');
        Ok(text)
    }

    /// Writes a compatible `SchemaVersion = 4` rollback copy atomically to `path`.
    pub fn export_to_v4_file(&self, path: &Path) -> Result<AtomicWriteOutcome, ConfigError> {
        let json = self.export_to_v4_json()?;
        let prefix = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(CONFIG_FILE_NAME);
        Ok(atomic::write_atomic(path, json.as_bytes(), prefix)?)
    }

    /// Normalizes loaded preferences and validates all safety/range invariants.
    pub fn normalize_and_validate(&mut self) -> Result<Vec<String>, ConfigError> {
        let mut warnings = Vec::new();
        self.normalize_in_place(&mut warnings);
        self.validate()?;
        Ok(warnings)
    }

    fn normalize_in_place(&mut self, warnings: &mut Vec<String>) {
        // CustomTheme validity and fallback to Graphite.
        if let Some(ref custom) = self.general.custom_theme
            && !themes::is_readable(custom)
        {
            self.general.custom_theme = None;
            warnings.push("Invalid or unreadable General.CustomTheme was discarded.".to_owned());
        }
        if self.general.theme == ApplicationTheme::Custom && self.general.custom_theme.is_none() {
            self.general.theme = DEFAULT_APPLICATION_THEME;
            warnings.push(
                "General.Theme 'Custom' had no valid palette; fell back to Glass.".to_owned(),
            );
        }

        // CustomAccentColor check.
        if !themes::is_rgb_hex(&self.general.custom_accent_color) {
            self.general.custom_accent_color = DEFAULT_ACCENT_HEX.to_owned();
            if self.general.accent_mode == AccentColorMode::Custom {
                self.general.accent_mode = AccentColorMode::ThemeDefault;
            }
            warnings
                .push("Invalid General.CustomAccentColor was reset to default #00AEC7.".to_owned());
        }

        // Hotkeys normalization (drop invalid or duplicate bindings).
        self.hotkeys.normalize();

        // Clamp user PL1/PL2 > 250 W to 250 W (NEVER clamp Calibration!).
        for mode_name in CANONICAL_MODE_ORDER {
            let mode = self.profiles.mode_mut(mode_name);
            normalize_user_tuning_profile(mode_name, &mut mode.tuning, warnings);
        }

        let removed_delay_keys: Vec<String> = self
            .profiles
            .extra
            .keys()
            .filter(|k| k.eq_ignore_ascii_case("DecreaseDelaySeconds"))
            .cloned()
            .collect();
        for key in removed_delay_keys {
            self.profiles.extra.remove(&key);
            warnings.push(
                "Profiles.DecreaseDelaySeconds was removed; the falling temperature EMA paces fan ramp-down."
                    .to_owned(),
            );
        }

        // Adapter power preset version 0 -> 1 unconfirmed 330 W clearing.
        if self.profiles.adapter_power_preset_version < 1 {
            if self.profiles.adapter_power_limit_watts.as_option() == Some(&330)
                && self.profiles.adapter_power_limit_confirmed_watts != Some(330)
            {
                self.profiles.adapter_power_limit_watts = SparseField::Absent;
                warnings.push(
                    "Unconfirmed legacy 330 W AdapterPowerLimitWatts was cleared during preset v1 migration."
                        .to_owned(),
                );
            }
            self.profiles.adapter_power_preset_version = 1;
        }

        // Overlay coupled slots and minimum device visibility.
        self.overlay.normalize_slots();
        self.overlay.ensure_device_metrics_visible();
        self.overlay.preset_overrides.retain(|_, ov| !ov.is_empty());

        // Lighting mode color overrides: keep only custom non-default entries.
        if !is_already_custom_mode_colors(&self.lighting.power_mode_colors) {
            self.lighting.power_mode_colors =
                only_custom_mode_colors(&self.lighting.power_mode_colors);
        }

        // Games profiles: strip any plaintext SteamGridDbApiKey captured in extra,
        // ensure IDs exist, and clamp user PL1/PL2 > 250 W.
        if !self.games.extra.is_empty() {
            let extra_plain_keys: Vec<String> = self
                .games
                .extra
                .keys()
                .filter(|k| k.eq_ignore_ascii_case("SteamGridDbApiKey"))
                .cloned()
                .collect();
            for key in extra_plain_keys {
                if let Some(val) = self.games.extra.remove(&key) {
                    if let Some(plain) = val.as_str().map(str::trim).filter(|s| !s.is_empty())
                        && self.games.steam_grid_db_api_key_runtime.is_none()
                    {
                        self.games.steam_grid_db_api_key_runtime =
                            Some(SecretString::new(plain.to_owned()));
                    }
                    warnings.push(
                        "Detected plaintext Games.SteamGridDbApiKey in extension fields; it will never be written back unencrypted."
                            .to_owned(),
                    );
                }
            }
        }
        self.games.enabled = true;
        self.games.artwork_cache_enabled = true;
        for profile in &mut self.games.profiles {
            if profile.id.trim().is_empty() {
                profile.id = generate_profile_id();
            }
            if let Some(pl1) = profile.cpu_pl1_watts
                && pl1 > USER_POWER_LIMIT_MAX_WATTS
            {
                profile.cpu_pl1_watts = Some(USER_POWER_LIMIT_MAX_WATTS);
                warnings.push(format!(
                    "Game '{}' CpuPl1Watts {pl1} W exceeded {USER_POWER_LIMIT_MAX_WATTS} W and was normalized.",
                    profile.display_name
                ));
            }
            if let Some(pl2) = profile.cpu_pl2_watts
                && pl2 > USER_POWER_LIMIT_MAX_WATTS
            {
                profile.cpu_pl2_watts = Some(USER_POWER_LIMIT_MAX_WATTS);
                warnings.push(format!(
                    "Game '{}' CpuPl2Watts {pl2} W exceeded {USER_POWER_LIMIT_MAX_WATTS} W and was normalized.",
                    profile.display_name
                ));
            }
            if let Some(cap) = profile.gpu_power_cap_watts
                && (1..5).contains(&cap)
            {
                profile.gpu_power_cap_watts = Some(5);
            }
        }
    }

    pub const ADVANCED_CPU_TUNING_KEY: &'static str = "AdvancedCpuTuning";

    /// Returns the raw JSON-only `AdvancedCpuTuning` section from `extra`, if present.
    pub fn advanced_cpu_tuning_raw(&self) -> Option<&Value> {
        self.extra.get(Self::ADVANCED_CPU_TUNING_KEY)
    }

    /// Parses and strictly validates the optional JSON-only `AdvancedCpuTuning` section.
    /// Absent or `null` returns `Ok(None)`; unknown fields, invalid ordinals, empty maps,
    /// or missing/out-of-range `MaxRatio` values return `Err(ConfigError::Validation)`.
    pub fn parse_advanced_cpu_tuning(
        &self,
    ) -> Result<Option<AdvancedCpuTuningSettings>, ConfigError> {
        let Some(raw) = self.advanced_cpu_tuning_raw() else {
            return Ok(None);
        };
        if raw.is_null() {
            return Ok(None);
        }
        let parsed: AdvancedCpuTuningSettings = serde_json::from_value(raw.clone())?;
        let Some(ref p_cores) = parsed.p_cores else {
            return Err(validation(
                "AdvancedCpuTuning.PCores",
                format!("requires 1..={MAX_ADVANCED_CPU_PCORES} P-core entries"),
            ));
        };
        if p_cores.is_empty() || p_cores.len() > MAX_ADVANCED_CPU_PCORES {
            return Err(validation(
                "AdvancedCpuTuning.PCores",
                format!("requires 1..={MAX_ADVANCED_CPU_PCORES} P-core entries"),
            ));
        }
        for (ordinal, maybe_entry) in p_cores {
            let valid_ordinal = ordinal
                .parse::<usize>()
                .ok()
                .is_some_and(|idx| idx < MAX_ADVANCED_CPU_PCORES && ordinal == &idx.to_string());
            if !valid_ordinal {
                return Err(validation(
                    "AdvancedCpuTuning.PCores",
                    format!("invalid P-core ordinal '{ordinal}' (expected canonical '0'..'15')"),
                ));
            }
            let Some(entry) = maybe_entry else {
                return Err(validation(
                    "AdvancedCpuTuning.PCores",
                    format!("P-core '{ordinal}' must be an object with MaxRatio"),
                ));
            };
            let Some(ratio) = entry.max_ratio else {
                return Err(validation(
                    "AdvancedCpuTuning.PCores",
                    format!("P-core '{ordinal}' requires integer MaxRatio"),
                ));
            };
            if !(1..=255).contains(&ratio) {
                return Err(validation(
                    "AdvancedCpuTuning.PCores",
                    format!("P-core '{ordinal}' MaxRatio must be 1..=255"),
                ));
            }
        }
        Ok(Some(parsed))
    }

    /// Validates all fields without mutating the document.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.schema_version != CONFIG_SCHEMA_VERSION {
            return Err(validation(
                "SchemaVersion",
                format!(
                    "expected {CONFIG_SCHEMA_VERSION}, got {}",
                    self.schema_version
                ),
            ));
        }

        if !themes::is_rgb_hex(&self.general.custom_accent_color) {
            return Err(validation("General.CustomAccentColor", "must be #RRGGBB"));
        }
        if let Some(ref custom) = self.general.custom_theme
            && !themes::is_readable(custom)
        {
            return Err(validation(
                "General.CustomTheme",
                "must contain valid readable WCAG AA colors",
            ));
        }

        if !matches!(
            self.battery.usb_power_off_charging_cutoff_percent,
            0 | 10 | 20 | 30
        ) {
            return Err(validation(
                "Battery.UsbPowerOffChargingCutoffPercent",
                "must be 0, 10, 20, or 30",
            ));
        }

        validate_power_mode("Session.ActivePowerMode", self.session.active_power_mode)?;
        validate_power_mode("Session.AcPowerMode", self.session.ac_power_mode)?;
        validate_power_mode("Session.BatteryPowerMode", self.session.battery_power_mode)?;
        if self.session.gpu_mode_preference > 2 {
            return Err(validation(
                "Session.GpuModePreference",
                "must be 0, 1, or 2",
            ));
        }

        if self.profiles.hysteresis_celsius > MAX_HYSTERESIS_CELSIUS {
            return Err(validation(
                "Profiles.HysteresisCelsius",
                format!("must be 0..={MAX_HYSTERESIS_CELSIUS}"),
            ));
        }
        for name in CANONICAL_MODE_ORDER {
            let mode = self.profiles.mode(name);
            validate_tuning_profile("Profiles", &mode.tuning, false)?;
            if let Some(ref table) = mode.fan.software_curve {
                validate_compact_fan_curve(table)?;
            }
            if let Some(ref table) = mode.fan.native_stages {
                validate_compact_native_stages(table)?;
            }
        }

        // Calibration fan RPM bounds and factory CPU limits (never clamped to 250 W).
        if let Some(ref fan_cal) = self.calibration.fan_max_rpm {
            if let Some(rpm) = fan_cal.cpu_measured_max_rpm
                && !(1..=65535).contains(&rpm)
            {
                return Err(validation(
                    "Calibration.FanMaxRpm.CpuMeasuredMaxRpm",
                    "must be 1..=65535",
                ));
            }
            if let Some(rpm) = fan_cal.gpu_measured_max_rpm
                && !(1..=65535).contains(&rpm)
            {
                return Err(validation(
                    "Calibration.FanMaxRpm.GpuMeasuredMaxRpm",
                    "must be 1..=65535",
                ));
            }
        }
        if !self.calibration.factory_defaults.is_empty() {
            const CORE: [&str; 4] = ["Quiet", "Balanced", "Performance", "Turbo"];
            for core in CORE {
                let Some(entry) = self.calibration.factory_defaults.get(core) else {
                    return Err(validation(
                        "Calibration.FactoryDefaults",
                        format!("missing required core mode '{core}'"),
                    ));
                };
                validate_factory_mode_record(entry)?;
            }
            for entry in self.calibration.factory_defaults.values() {
                validate_factory_mode_record(entry)?;
            }
        }
        if self.calibration.factory_static_cpu_pl1_watts.is_some()
            || self.calibration.factory_static_cpu_pl2_watts.is_some()
        {
            let pl1_ok = self
                .calibration
                .factory_static_cpu_pl1_watts
                .is_some_and(|w| {
                    (FACTORY_POWER_LIMIT_MIN_WATTS..=FACTORY_POWER_LIMIT_MAX_WATTS).contains(&w)
                });
            let pl2_ok = self
                .calibration
                .factory_static_cpu_pl2_watts
                .is_some_and(|w| {
                    (FACTORY_POWER_LIMIT_MIN_WATTS..=FACTORY_POWER_LIMIT_MAX_WATTS).contains(&w)
                });
            if !pl1_ok || !pl2_ok {
                return Err(validation(
                    "Calibration.FactoryStaticCpuLimits",
                    "both PL1 and PL2 must be 5..=1000 W when present",
                ));
            }
        }

        self.overlay.validate_designs()?;
        for (field, color) in [
            (
                "Overlay.BackgroundColorHex",
                &self.overlay.background_color_hex,
            ),
            ("Overlay.CpuTextColorHex", &self.overlay.cpu_text_color_hex),
            ("Overlay.GpuTextColorHex", &self.overlay.gpu_text_color_hex),
        ] {
            if !themes::is_rgb_hex(color) {
                return Err(validation(field, "must be #RRGGBB"));
            }
        }

        if self.lighting.mode_brightness > 100 {
            return Err(validation("Lighting.ModeBrightness", "must be 0..=100"));
        }
        if self.lighting.power_mode_colors.len() > 32 {
            return Err(validation("Lighting.PowerModeColors", "exceeds 32 entries"));
        }
        for (k, v) in &self.lighting.power_mode_colors {
            if k.trim().is_empty() || k.len() > 8 || !themes::is_rgb_hex(v) {
                return Err(validation(
                    "Lighting.PowerModeColors",
                    "keys must be <= 8 chars and colors must be #RRGGBB",
                ));
            }
        }
        if self.lighting.devices.len() > MAX_LIGHTING_DEVICES {
            return Err(validation(
                "Lighting.Devices",
                format!("exceeds {MAX_LIGHTING_DEVICES} devices"),
            ));
        }
        for dev in self.lighting.devices.values() {
            validate_device_lighting(dev)?;
        }
        if self.lighting.keyboard.brightness > 100 || self.lighting.keyboard.speed > 100 {
            return Err(validation(
                "Lighting.Keyboard",
                "brightness and speed must be 0..=100",
            ));
        }
        if !(1..=4).contains(&self.lighting.keyboard.selected_zone) {
            return Err(validation(
                "Lighting.Keyboard.SelectedZone",
                "must be 1..=4",
            ));
        }
        if self.lighting.cover.brightness > 100 || self.lighting.cover.speed > 100 {
            return Err(validation(
                "Lighting.Cover",
                "brightness and speed must be 0..=100",
            ));
        }

        if self.games.profiles.len() > MAX_GAME_PROFILES {
            return Err(validation(
                "Games.Profiles",
                format!("exceeds {MAX_GAME_PROFILES} profiles"),
            ));
        }
        for profile in &self.games.profiles {
            validate_game_profile(profile)?;
        }

        Ok(())
    }
}

// ---------------------------------------------------------------------------
// User Preferences sections
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct GeneralPreferences {
    #[serde(
        default = "default_language",
        skip_serializing_if = "is_default_language"
    )]
    pub language: String,
    #[serde(default, skip_serializing_if = "is_default_temp_unit")]
    pub temperature_unit: TemperatureUnit,
    #[serde(
        default = "default_app_theme",
        deserialize_with = "deserialize_app_theme",
        skip_serializing_if = "is_default_app_theme"
    )]
    pub theme: ApplicationTheme,
    #[serde(default, skip_serializing_if = "is_default_accent_mode")]
    pub accent_mode: AccentColorMode,
    #[serde(
        default = "default_accent_hex",
        skip_serializing_if = "is_default_accent_hex"
    )]
    pub custom_accent_color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_theme: Option<ApplicationPalette>,
    #[serde(default, skip_serializing_if = "is_default_mode_key_behavior")]
    pub mode_key_behavior: ModeKeyBehaviorConfig,
    #[serde(default, skip_serializing_if = "is_default_update_freq")]
    pub update_check_frequency: UpdateCheckFrequency,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hardware_tuning_enabled: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub debug_logging: bool,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub last_update_check_utc: SparseField<String>,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub last_update_check_version: SparseField<String>,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub skipped_update_version: SparseField<String>,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for GeneralPreferences {
    fn default() -> Self {
        Self {
            language: default_language(),
            temperature_unit: TemperatureUnit::Celsius,
            theme: DEFAULT_APPLICATION_THEME,
            accent_mode: AccentColorMode::ThemeDefault,
            custom_accent_color: default_accent_hex(),
            custom_theme: None,
            mode_key_behavior: ModeKeyBehaviorConfig::Cycle,
            update_check_frequency: UpdateCheckFrequency::Daily,
            hardware_tuning_enabled: false,
            debug_logging: false,
            last_update_check_utc: SparseField::Absent,
            last_update_check_version: SparseField::Absent,
            skipped_update_version: SparseField::Absent,
            extra: Map::new(),
        }
    }
}

impl GeneralPreferences {
    pub fn is_default(&self) -> bool {
        self.language == "en-US"
            && self.temperature_unit == TemperatureUnit::Celsius
            && self.theme == DEFAULT_APPLICATION_THEME
            && self.accent_mode == AccentColorMode::ThemeDefault
            && self.custom_accent_color == DEFAULT_ACCENT_HEX
            && self.custom_theme.is_none()
            && self.mode_key_behavior == ModeKeyBehaviorConfig::Cycle
            && self.update_check_frequency == UpdateCheckFrequency::Daily
            && !self.hardware_tuning_enabled
            && !self.debug_logging
            && self.last_update_check_utc.is_absent()
            && self.last_update_check_version.is_absent()
            && self.skipped_update_version.is_absent()
            && self.extra.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DisplayPreferences {
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto_refresh_rate: bool,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub lcd_overdrive_supported: SparseField<bool>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub lcd_overdrive_enabled: bool,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl DisplayPreferences {
    pub fn is_default(&self) -> bool {
        !self.auto_refresh_rate
            && self.lcd_overdrive_supported.is_absent()
            && !self.lcd_overdrive_enabled
            && self.extra.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BatteryPreferences {
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub usb_power_off_charging_cutoff_percent: u32,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub charge_limit_enabled: bool,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub last_calibrated_utc: SparseField<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub calibration_in_progress: bool,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for BatteryPreferences {
    fn default() -> Self {
        Self {
            usb_power_off_charging_cutoff_percent: 0,
            charge_limit_enabled: true,
            last_calibrated_utc: SparseField::Absent,
            calibration_in_progress: false,
            extra: Map::new(),
        }
    }
}

impl BatteryPreferences {
    pub fn is_default(&self) -> bool {
        self.usb_power_off_charging_cutoff_percent == 0
            && self.charge_limit_enabled
            && self.last_calibrated_utc.is_absent()
            && !self.calibration_in_progress
            && self.extra.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PredatorShortcutKeys {
    #[serde(default = "pk_games")]
    pub games: u32,
    #[serde(default = "pk_overlay")]
    pub overlay: u32,
    #[serde(default = "pk_eco")]
    pub eco: u32,
    #[serde(default = "pk_quiet")]
    pub quiet: u32,
    #[serde(default = "pk_balanced")]
    pub balanced: u32,
    #[serde(default = "pk_performance")]
    pub performance: u32,
    #[serde(default = "pk_turbo")]
    pub turbo: u32,
}

impl Default for PredatorShortcutKeys {
    fn default() -> Self {
        Self {
            games: pk_games(),
            overlay: pk_overlay(),
            eco: pk_eco(),
            quiet: pk_quiet(),
            balanced: pk_balanced(),
            performance: pk_performance(),
            turbo: pk_turbo(),
        }
    }
}

impl PredatorShortcutKeys {
    pub fn is_default(&self) -> bool {
        self.games == pk_games()
            && self.overlay == pk_overlay()
            && self.eco == pk_eco()
            && self.quiet == pk_quiet()
            && self.balanced == pk_balanced()
            && self.performance == pk_performance()
            && self.turbo == pk_turbo()
    }

    pub fn is_valid(&self) -> bool {
        let keys = [
            self.games,
            self.overlay,
            self.eco,
            self.quiet,
            self.balanced,
            self.performance,
            self.turbo,
        ];
        for (i, &vk) in keys.iter().enumerate() {
            if !is_supported_vk(vk) || keys[..i].contains(&vk) {
                return false;
            }
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum BrightnessShortcutMode {
    #[default]
    Linked,
    Independent,
}

impl BrightnessShortcutMode {
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Linked)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BrightnessShortcutPair {
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub decrease: SparseField<String>,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub increase: SparseField<String>,
}

impl BrightnessShortcutPair {
    pub fn is_default(&self) -> bool {
        self.decrease.is_absent() && self.increase.is_absent()
    }

    fn normalize_syntax(&mut self) {
        for field in [&mut self.decrease, &mut self.increase] {
            if let SparseField::Value(raw) = field {
                if let Some(norm) = normalize_shortcut(raw) {
                    if *raw != norm {
                        *raw = norm;
                    }
                } else {
                    *field = SparseField::Absent;
                }
            }
        }
    }
}

/// Opt-in custom lighting brightness shortcut configuration (`Issue #189`).
/// Omitted completely from `preysense.json` when disabled and unassigned.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LightingHotkeyPreferences {
    #[serde(default, skip_serializing_if = "is_false")]
    pub custom_enabled: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub link_factory_fn_keys: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub fn_linked_devices: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BrightnessShortcutMode::is_default")]
    pub mode: BrightnessShortcutMode,
    #[serde(default, skip_serializing_if = "BrightnessShortcutPair::is_default")]
    pub linked: BrightnessShortcutPair,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub devices: BTreeMap<String, BrightnessShortcutPair>,
}

impl LightingHotkeyPreferences {
    pub fn is_default(&self) -> bool {
        !self.custom_enabled
            && !self.link_factory_fn_keys
            && self.fn_linked_devices.is_empty()
            && self.mode.is_default()
            && self.linked.is_default()
            && self.devices.is_empty()
    }

    /// Returns whether `device_key` follows the factory Fn brightness keys (and any
    /// custom brightness shortcuts assigned to the linked Keyboard RGB row).
    /// `keyboard` always follows Fn.
    pub fn zone_follows_fn(&self, device_key: &str) -> bool {
        if device_key == "keyboard" {
            return true;
        }
        if self.fn_linked_devices.contains(device_key) {
            return true;
        }
        // Backward compatibility for configs saved with legacy global `link_factory_fn_keys`.
        self.link_factory_fn_keys && self.fn_linked_devices.is_empty()
    }

    /// Sets per-zone Fn linking for a secondary device (`cover`, `turbo_key`, `light_bar`).
    /// Keeps `link_factory_fn_keys` synchronized for demand tracking and legacy readers.
    pub fn set_zone_follows_fn(
        &mut self,
        device_key: &str,
        follows: bool,
        known_secondary_keys: &[&str],
    ) {
        if device_key == "keyboard" {
            return;
        }
        // Materialize legacy global flag into explicit per-zone entries before mutating one zone.
        if self.link_factory_fn_keys && self.fn_linked_devices.is_empty() {
            for &k in known_secondary_keys {
                if k != "keyboard" {
                    self.fn_linked_devices.insert(k.to_owned());
                }
            }
        }
        if follows {
            self.fn_linked_devices.insert(device_key.to_owned());
        } else {
            self.fn_linked_devices.remove(device_key);
        }
        self.link_factory_fn_keys = !self.fn_linked_devices.is_empty();
    }

    pub fn pair_for_device(&self, device_key: &str) -> Option<&BrightnessShortcutPair> {
        self.devices.get(device_key)
    }

    pub fn set_device_shortcut(
        &mut self,
        device_key: &str,
        increase: bool,
        shortcut: SparseField<String>,
    ) {
        let pair = self.devices.entry(device_key.to_owned()).or_default();
        if increase {
            pair.increase = shortcut;
        } else {
            pair.decrease = shortcut;
        }
        if pair.is_default() {
            self.devices.remove(device_key);
        }
    }

    fn normalize_syntax(&mut self) {
        self.linked.normalize_syntax();
        let mut normalized = BTreeMap::new();
        for (k, mut pair) in std::mem::take(&mut self.devices) {
            pair.normalize_syntax();
            if !pair.is_default() {
                normalized.insert(k, pair);
            }
        }
        self.devices = normalized;
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct HotkeyPreferences {
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub dashboard: SparseField<String>,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub games: SparseField<String>,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub overlay: SparseField<String>,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub eco: SparseField<String>,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub quiet: SparseField<String>,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub balanced: SparseField<String>,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub performance: SparseField<String>,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub turbo: SparseField<String>,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub mode_key: SparseField<String>,
    #[serde(default, skip_serializing_if = "PredatorShortcutKeys::is_default")]
    pub predator_keys: PredatorShortcutKeys,
    #[serde(default, skip_serializing_if = "LightingHotkeyPreferences::is_default")]
    pub lighting: LightingHotkeyPreferences,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl HotkeyPreferences {
    pub fn is_default(&self) -> bool {
        self.dashboard.is_absent()
            && self.games.is_absent()
            && self.overlay.is_absent()
            && self.eco.is_absent()
            && self.quiet.is_absent()
            && self.balanced.is_absent()
            && self.performance.is_absent()
            && self.turbo.is_absent()
            && self.mode_key.is_absent()
            && self.predator_keys.is_default()
            && self.lighting.is_default()
            && self.extra.is_empty()
    }

    pub fn normalize(&mut self) {
        if !self.predator_keys.is_valid() {
            self.predator_keys = PredatorShortcutKeys::default();
        }
        self.lighting.normalize_syntax();
        let mut used: Vec<String> = Vec::with_capacity(19);
        {
            let mut fields = [
                &mut self.dashboard,
                &mut self.games,
                &mut self.overlay,
                &mut self.eco,
                &mut self.quiet,
                &mut self.balanced,
                &mut self.performance,
                &mut self.turbo,
                &mut self.mode_key,
            ];
            for field in &mut fields {
                if let SparseField::Value(raw) = field {
                    match normalize_shortcut(raw) {
                        Some(norm)
                            if !used.iter().any(|prev| prev.eq_ignore_ascii_case(&norm)) =>
                        {
                            if *raw != norm {
                                *raw = norm.clone();
                            }
                            used.push(norm);
                        }
                        _ => {
                            **field = SparseField::Absent;
                        }
                    }
                }
            }
        }
        // Only deduplicate active lighting shortcuts; keep inactive/disabled bindings preserved.
        if self.lighting.custom_enabled {
            let dedup_field = |field: &mut SparseField<String>, used: &mut Vec<String>| {
                if let SparseField::Value(raw) = field {
                    if used.iter().any(|prev| prev.eq_ignore_ascii_case(raw)) {
                        *field = SparseField::Absent;
                    } else {
                        used.push(raw.clone());
                    }
                }
            };
            match self.lighting.mode {
                BrightnessShortcutMode::Linked => {
                    dedup_field(&mut self.lighting.linked.decrease, &mut used);
                    dedup_field(&mut self.lighting.linked.increase, &mut used);
                }
                BrightnessShortcutMode::Independent => {
                    for pair in self.lighting.devices.values_mut() {
                        dedup_field(&mut pair.decrease, &mut used);
                        dedup_field(&mut pair.increase, &mut used);
                    }
                    self.lighting.devices.retain(|_, pair| !pair.is_default());
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct OverlaySlot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<i32>,
    #[serde(default = "default_none_metric")]
    pub cpu_metric: String,
    #[serde(default = "default_none_metric")]
    pub gpu_metric: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub show_graph: bool,
}

// Use the same tolerant theme parser for v4, v5 and saved designs. Only v4
// migration has a warning report, and v5 must never trigger a migration write.
fn deserialize_app_theme<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<ApplicationTheme, D::Error> {
    let Some(value) = Option::<Value>::deserialize(deserializer)? else {
        return Ok(DEFAULT_APPLICATION_THEME);
    };
    if let Ok(theme) = serde_json::from_value::<ApplicationTheme>(value.clone()) {
        return Ok(theme);
    }
    let mut warnings = Vec::new();
    let parsed = parse_app_theme_value(&value, &mut warnings);
    if warnings.is_empty() {
        Ok(parsed)
    } else {
        Ok(DEFAULT_APPLICATION_THEME)
    }
}

fn deserialize_optional_overlay_theme<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<OverlayTheme>, D::Error> {
    Ok(Option::<Value>::deserialize(deserializer)?
        .map(|value| parse_overlay_theme(&value, &mut Vec::new())))
}

fn deserialize_overlay_theme<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<OverlayTheme, D::Error> {
    Ok(deserialize_optional_overlay_theme(deserializer)?.unwrap_or_default())
}

/// Only fields differing from the selected built-in design are stored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct OverlayDesignOverride {
    #[serde(default, deserialize_with = "deserialize_optional_overlay_theme", skip_serializing_if = "Option::is_none")]
    pub theme: Option<OverlayTheme>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_percent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_opacity_percent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_opacity_percent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corner_radius_pixels: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_background_shading: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_fps: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_cpu_metrics: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_gpu_metrics: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_headers: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_labels: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_gap_pixels: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_horizontal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_vertical: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<OverlayOrientation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots: Option<Vec<OverlaySlot>>,
}

impl OverlayDesignOverride {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if self.scale_percent.is_some_and(|v| !(50..=200).contains(&v)) {
            return Err(validation("Overlay.ScalePercent", "must be 50..=200"));
        }
        if self.background_opacity_percent.is_some_and(|v| v > 100) {
            return Err(validation("Overlay.BackgroundOpacityPercent", "must be 0..=100"));
        }
        if self.text_opacity_percent.is_some_and(|v| v > 100) {
            return Err(validation("Overlay.TextOpacityPercent", "must be 0..=100"));
        }
        if self.corner_radius_pixels.is_some_and(|v| v > 16) {
            return Err(validation("Overlay.CornerRadiusPixels", "must be 0..=16"));
        }
        if self.entry_gap_pixels.is_some_and(|v| v > 24) {
            return Err(validation("Overlay.EntryGapPixels", "must be 0..=24"));
        }
        if self.slots.as_ref().is_some_and(|slots| !(1..=MAX_OVERLAY_SLOTS).contains(&slots.len())) {
            return Err(validation("Overlay.Slots", "must contain 1..=8 slots"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CustomOverlayPreset {
    pub id: String,
    pub name: String,
    pub base_preset: String,
    #[serde(default, skip_serializing_if = "OverlayDesignOverride::is_empty")]
    pub overrides: OverlayDesignOverride,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct OverlayPreferences {
    #[serde(default, deserialize_with = "deserialize_overlay_theme", skip_serializing_if = "is_default_overlay_theme")]
    pub theme: OverlayTheme,
    #[serde(default, skip_serializing_if = "is_false")]
    pub enabled: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub show_fps: bool,
    #[serde(default = "default_100", skip_serializing_if = "is_100")]
    pub scale_percent: u32,
    #[serde(default = "default_100", skip_serializing_if = "is_100")]
    pub background_opacity_percent: u32,
    #[serde(default = "default_100", skip_serializing_if = "is_100")]
    pub text_opacity_percent: u32,
    #[serde(default = "default_black_hex", skip_serializing_if = "is_black_hex")]
    pub background_color_hex: String,
    #[serde(
        default = "default_overlay_text_hex",
        skip_serializing_if = "is_overlay_text_hex"
    )]
    pub cpu_text_color_hex: String,
    #[serde(
        default = "default_overlay_text_hex",
        skip_serializing_if = "is_overlay_text_hex"
    )]
    pub gpu_text_color_hex: String,
    #[serde(default = "default_6", skip_serializing_if = "is_6")]
    pub corner_radius_pixels: u32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub show_background_shading: bool,
    #[serde(default = "default_left", skip_serializing_if = "is_left")]
    pub position_horizontal: String,
    #[serde(default = "default_top", skip_serializing_if = "is_top")]
    pub position_vertical: String,
    #[serde(default = "default_neg1", skip_serializing_if = "is_neg1")]
    pub anchor: i32,
    #[serde(default = "default_10", skip_serializing_if = "is_10")]
    pub offset_x: i32,
    #[serde(default = "default_10", skip_serializing_if = "is_10")]
    pub offset_y: i32,
    /// Signed screen-pixel adjustments, independent of the legacy corner anchor distances.
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub position_offset_x: i32,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub position_offset_y: i32,
    #[serde(default, skip_serializing_if = "is_default_orientation")]
    pub orientation: OverlayOrientation,
    #[serde(default = "default_8", skip_serializing_if = "is_8")]
    pub columns: u32,
    #[serde(default = "default_2", skip_serializing_if = "is_2")]
    pub rows: u32,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub show_headers: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub show_labels: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub show_cpu_metrics: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub show_gpu_metrics: bool,
    #[serde(default = "default_6", skip_serializing_if = "is_6")]
    pub entry_gap_pixels: u32,
    #[serde(
        default = "default_overlay_slots",
        skip_serializing_if = "is_default_overlay_slots"
    )]
    pub slots: Vec<OverlaySlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_preset: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub preset_overrides: BTreeMap<String, OverlayDesignOverride>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_presets: Vec<CustomOverlayPreset>,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for OverlayPreferences {
    fn default() -> Self {
        Self {
            theme: OverlayTheme::MatchApplication,
            enabled: false,
            show_fps: true,
            scale_percent: 100,
            background_opacity_percent: 100,
            text_opacity_percent: 100,
            background_color_hex: default_black_hex(),
            cpu_text_color_hex: default_overlay_text_hex(),
            gpu_text_color_hex: default_overlay_text_hex(),
            corner_radius_pixels: 6,
            show_background_shading: false,
            position_horizontal: default_left(),
            position_vertical: default_top(),
            anchor: -1,
            offset_x: 10,
            offset_y: 10,
            position_offset_x: 0,
            position_offset_y: 0,
            orientation: OverlayOrientation::Horizontal,
            columns: 8,
            rows: 2,
            show_headers: true,
            show_labels: true,
            show_cpu_metrics: true,
            show_gpu_metrics: true,
            entry_gap_pixels: 6,
            slots: default_overlay_slots(),
            active_preset: None,
            preset_overrides: BTreeMap::new(),
            custom_presets: Vec::new(),
            extra: Map::new(),
        }
    }
}

impl OverlayPreferences {
    pub fn is_default(&self) -> bool {
        self.theme == OverlayTheme::MatchApplication
            && !self.enabled
            && self.show_fps
            && self.scale_percent == 100
            && self.background_opacity_percent == 100
            && self.text_opacity_percent == 100
            && self.background_color_hex == "#000000"
            && self.cpu_text_color_hex == "#F5F5F7"
            && self.gpu_text_color_hex == "#F5F5F7"
            && self.corner_radius_pixels == 6
            && !self.show_background_shading
            && self.position_horizontal == "Left"
            && self.position_vertical == "Top"
            && self.anchor == -1
            && self.offset_x == 10
            && self.offset_y == 10
            && self.position_offset_x == 0
            && self.position_offset_y == 0
            && self.orientation == OverlayOrientation::Horizontal
            && self.columns == 8
            && self.rows == 2
            && self.show_headers
            && self.show_labels
            && self.show_cpu_metrics
            && self.show_gpu_metrics
            && self.entry_gap_pixels == 6
            && is_default_overlay_slots(&self.slots)
            && self.active_preset.is_none()
            && self.preset_overrides.is_empty()
            && self.custom_presets.is_empty()
            && self.extra.is_empty()
    }

    fn validate_designs(&self) -> Result<(), ConfigError> {
        OverlayDesignOverride {
            scale_percent: Some(self.scale_percent),
            background_opacity_percent: Some(self.background_opacity_percent),
            text_opacity_percent: Some(self.text_opacity_percent),
            corner_radius_pixels: Some(self.corner_radius_pixels),
            entry_gap_pixels: Some(self.entry_gap_pixels),
            ..Default::default()
        }.validate()?;
        if self.active_preset.as_ref().is_some_and(|id| id.trim().is_empty()) {
            return Err(validation("Overlay.ActivePreset", "must have a nonempty id"));
        }
        for (id, ov) in &self.preset_overrides {
            if id.trim().is_empty() {
                return Err(validation("Overlay.PresetOverrides", "must have nonempty ids"));
            }
            ov.validate()?;
        }
        let mut ids = std::collections::BTreeSet::new();
        for preset in &self.custom_presets {
            if preset.id.trim().is_empty() || preset.name.trim().is_empty()
                || preset.base_preset.trim().is_empty() || !ids.insert(preset.id.trim().to_ascii_lowercase())
            {
                return Err(validation("Overlay.CustomPresets", "requires unique ids and nonempty names and base presets"));
            }
            preset.overrides.validate()?;
        }
        Ok(())
    }

    pub fn ensure_device_metrics_visible(&mut self) {
        if !self.show_fps && !self.show_cpu_metrics && !self.show_gpu_metrics {
            self.show_cpu_metrics = true;
            self.show_gpu_metrics = true;
        }
    }

    pub fn normalize_slots(&mut self) {
        if !self.slots.is_empty()
            && self.slots.len() <= MAX_OVERLAY_SLOTS
            && self.slots.iter().enumerate().all(|(i, slot)| {
                if matches!(slot.cpu_metric.as_str(), "Battery Temp" | "Hybrid Throttle")
                    || matches!(slot.gpu_metric.as_str(), "Battery Temp" | "Hybrid Throttle")
                {
                    return false;
                }
                let (cpu, gpu) = couple_overlay_metrics(&slot.cpu_metric, &slot.gpu_metric);
                slot.row == Some(0)
                    && slot.column == Some(i as i32)
                    && slot.cpu_metric == normalize_cpu_metric(cpu)
                    && slot.gpu_metric == normalize_gpu_metric(gpu)
            })
        {
            self.columns = self.slots.len().clamp(1, MAX_OVERLAY_SLOTS) as u32;
            self.rows = 2;
            return;
        }

        let mut normalized = Vec::with_capacity(self.slots.len().min(MAX_OVERLAY_SLOTS));
        for slot in &self.slots {
            if matches!(slot.cpu_metric.as_str(), "Battery Temp" | "Hybrid Throttle")
                || matches!(slot.gpu_metric.as_str(), "Battery Temp" | "Hybrid Throttle")
            {
                continue;
            }
            let (cpu, gpu) = couple_overlay_metrics(&slot.cpu_metric, &slot.gpu_metric);
            normalized.push(OverlaySlot {
                row: Some(0),
                column: Some(normalized.len() as i32),
                cpu_metric: normalize_cpu_metric(cpu).to_owned(),
                gpu_metric: normalize_gpu_metric(gpu).to_owned(),
                show_graph: slot.show_graph,
            });
            if normalized.len() == MAX_OVERLAY_SLOTS {
                break;
            }
        }
        if normalized.is_empty() {
            normalized = default_overlay_slots();
        }
        self.columns = normalized.len().clamp(1, MAX_OVERLAY_SLOTS) as u32;
        self.rows = 2;
        self.slots = normalized;
    }
}

pub fn default_overlay_slots() -> Vec<OverlaySlot> {
    DEFAULT_OVERLAY_SLOTS
        .iter()
        .map(|&(col, cpu, gpu, show_graph)| OverlaySlot {
            row: Some(0),
            column: Some(col),
            cpu_metric: cpu.to_owned(),
            gpu_metric: gpu.to_owned(),
            show_graph,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Profiles section (user-desired per-mode tuning & compact fan tables)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ProfilesSection {
    #[serde(default, skip_serializing_if = "is_default_fan_method")]
    pub custom_method: FanControlMethod,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub interpolation_mode: SparseField<u32>,
    #[serde(default = "default_3", skip_serializing_if = "is_3")]
    pub hysteresis_celsius: u32,
    #[serde(default, skip_serializing_if = "is_default_response_mode")]
    pub software_response_mode: SoftwareFanResponseMode,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub cool_boost_enabled: SparseField<bool>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub firmware_linked_targets: bool,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub adapter_power_limit_watts: SparseField<u32>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub adapter_power_preset_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter_power_limit_confirmed_watts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_thermal_limit: Option<CpuThermalLimitSettings>,
    #[serde(default, skip_serializing_if = "ModeProfile::is_default")]
    pub quiet: ModeProfile,
    #[serde(default, skip_serializing_if = "ModeProfile::is_default")]
    pub eco: ModeProfile,
    #[serde(default, skip_serializing_if = "ModeProfile::is_default")]
    pub balanced: ModeProfile,
    #[serde(default, skip_serializing_if = "ModeProfile::is_default")]
    pub performance: ModeProfile,
    #[serde(default, skip_serializing_if = "ModeProfile::is_default")]
    pub turbo: ModeProfile,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for ProfilesSection {
    fn default() -> Self {
        Self {
            custom_method: FanControlMethod::Software,
            interpolation_mode: SparseField::Absent,
            hysteresis_celsius: 3,
            software_response_mode: SoftwareFanResponseMode::Balanced,
            cool_boost_enabled: SparseField::Absent,
            firmware_linked_targets: false,
            adapter_power_limit_watts: SparseField::Absent,
            adapter_power_preset_version: 0,
            adapter_power_limit_confirmed_watts: None,
            cpu_thermal_limit: None,
            quiet: ModeProfile::default(),
            eco: ModeProfile::default(),
            balanced: ModeProfile::default(),
            performance: ModeProfile::default(),
            turbo: ModeProfile::default(),
            extra: Map::new(),
        }
    }
}

impl ProfilesSection {
    pub fn is_default(&self) -> bool {
        self.custom_method == FanControlMethod::Software
            && self.interpolation_mode.is_absent()
            && self.hysteresis_celsius == 3
            && self.software_response_mode == SoftwareFanResponseMode::Balanced
            && self.cool_boost_enabled.is_absent()
            && !self.firmware_linked_targets
            && self.adapter_power_limit_watts.is_absent()
            && self.adapter_power_preset_version == 0
            && self.adapter_power_limit_confirmed_watts.is_none()
            && self.cpu_thermal_limit.is_none()
            && self.quiet.is_default()
            && self.eco.is_default()
            && self.balanced.is_default()
            && self.performance.is_default()
            && self.turbo.is_default()
            && self.extra.is_empty()
    }

    pub fn mode(&self, name: &str) -> &ModeProfile {
        match name {
            "Quiet" => &self.quiet,
            "Eco" => &self.eco,
            "Balanced" => &self.balanced,
            "Performance" => &self.performance,
            "Turbo" => &self.turbo,
            _ => &self.balanced,
        }
    }

    pub fn mode_mut(&mut self, name: &str) -> &mut ModeProfile {
        match name {
            "Quiet" => &mut self.quiet,
            "Eco" => &mut self.eco,
            "Balanced" => &mut self.balanced,
            "Performance" => &mut self.performance,
            "Turbo" => &mut self.turbo,
            _ => &mut self.balanced,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ModeProfile {
    #[serde(default, skip_serializing_if = "ModeTuningProfile::is_default")]
    pub tuning: ModeTuningProfile,
    #[serde(default, skip_serializing_if = "ModeFanProfile::is_default")]
    pub fan: ModeFanProfile,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl ModeProfile {
    pub fn is_default(&self) -> bool {
        self.tuning.is_default() && self.fan.is_default() && self.extra.is_empty()
    }
}

/// User-desired per-mode CPU/GPU/Windows tuning profile using `SparseOverride<T>` to keep
/// absent (`Inherit`), explicit `null`, explicit `0`, `Disabled`, and `Value` distinct.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ModeTuningProfile {
    #[serde(default, skip_serializing_if = "is_false")]
    pub apply_cpu_limits: bool,
    #[serde(default, skip_serializing_if = "SparseOverride::is_inherit")]
    pub cpu_pl1_watts: SparseOverride<u32>,
    #[serde(default, skip_serializing_if = "SparseOverride::is_inherit")]
    pub cpu_pl2_watts: SparseOverride<u32>,
    #[serde(default, skip_serializing_if = "SparseOverride::is_inherit")]
    pub tau_seconds: SparseOverride<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub apply_cpu_boost: bool,
    #[serde(default, skip_serializing_if = "SparseOverride::is_inherit")]
    pub cpu_boost_mode: SparseOverride<u8>,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub legacy_cpu_boost: SparseField<bool>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub apply_cpu_processor_policy: bool,
    #[serde(default, skip_serializing_if = "SparseOverride::is_inherit")]
    pub cpu_p_core_max_frequency_mhz: SparseOverride<u32>,
    #[serde(default, skip_serializing_if = "SparseOverride::is_inherit")]
    pub cpu_e_core_max_frequency_mhz: SparseOverride<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub apply_gpu_limits: bool,
    #[serde(default, skip_serializing_if = "SparseOverride::is_inherit")]
    pub gpu_power_cap_watts: SparseOverride<u32>,
    #[serde(default, skip_serializing_if = "SparseField::is_absent")]
    pub gpu_nominal_power_watts: SparseField<u32>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub apply_windows_power_mode: bool,
    #[serde(default, skip_serializing_if = "SparseOverride::is_inherit")]
    pub windows_power_mode: SparseOverride<WindowsPowerMode>,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for ModeTuningProfile {
    fn default() -> Self {
        Self {
            apply_cpu_limits: false,
            cpu_pl1_watts: SparseOverride::Inherit,
            cpu_pl2_watts: SparseOverride::Inherit,
            tau_seconds: SparseOverride::Inherit,
            apply_cpu_boost: false,
            cpu_boost_mode: SparseOverride::Inherit,
            legacy_cpu_boost: SparseField::Absent,
            apply_cpu_processor_policy: false,
            cpu_p_core_max_frequency_mhz: SparseOverride::Inherit,
            cpu_e_core_max_frequency_mhz: SparseOverride::Inherit,
            apply_gpu_limits: false,
            gpu_power_cap_watts: SparseOverride::Inherit,
            gpu_nominal_power_watts: SparseField::Absent,
            apply_windows_power_mode: true,
            windows_power_mode: SparseOverride::Inherit,
            extra: Map::new(),
        }
    }
}

impl ModeTuningProfile {
    pub fn is_default(&self) -> bool {
        !self.apply_cpu_limits
            && self.cpu_pl1_watts.is_inherit()
            && self.cpu_pl2_watts.is_inherit()
            && self.tau_seconds.is_inherit()
            && !self.apply_cpu_boost
            && self.cpu_boost_mode.is_inherit()
            && self.legacy_cpu_boost.is_absent()
            && !self.apply_cpu_processor_policy
            && self.cpu_p_core_max_frequency_mhz.is_inherit()
            && self.cpu_e_core_max_frequency_mhz.is_inherit()
            && !self.apply_gpu_limits
            && self.gpu_power_cap_watts.is_inherit()
            && self.gpu_nominal_power_watts.is_absent()
            && self.apply_windows_power_mode
            && self.windows_power_mode.is_inherit()
            && self.extra.is_empty()
    }
}

/// Per-mode fan configuration storing compact, lossless self-describing tables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ModeFanProfile {
    #[serde(default, skip_serializing_if = "is_default_fan_mode")]
    pub control_mode: FanControlMode,
    #[serde(default, skip_serializing_if = "SparseOverride::is_inherit")]
    pub wmi_cpu_boost_percent: SparseOverride<u32>,
    #[serde(default, skip_serializing_if = "SparseOverride::is_inherit")]
    pub wmi_gpu_boost_percent: SparseOverride<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub software_curve: Option<CompactFanCurveTable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unified_native_points: Option<CompactFanPointTable>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub native_lead_in_percent: u32,
    #[serde(default = "default_3", skip_serializing_if = "is_3")]
    pub native_hysteresis_celsius: u32,
    #[serde(default = "default_0xff", skip_serializing_if = "is_0xff")]
    pub native_transition_counter: u32,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub native_filter_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_stages: Option<CompactNativeStageTable>,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for ModeFanProfile {
    fn default() -> Self {
        Self {
            control_mode: FanControlMode::Auto,
            wmi_cpu_boost_percent: SparseOverride::Inherit,
            wmi_gpu_boost_percent: SparseOverride::Inherit,
            software_curve: None,
            unified_native_points: None,
            native_lead_in_percent: 0,
            native_hysteresis_celsius: 3,
            native_transition_counter: 0xFF,
            native_filter_enabled: true,
            native_stages: None,
            extra: Map::new(),
        }
    }
}

impl ModeFanProfile {
    pub fn is_default(&self) -> bool {
        self.control_mode == FanControlMode::Auto
            && self.wmi_cpu_boost_percent.is_inherit()
            && self.wmi_gpu_boost_percent.is_inherit()
            && self.software_curve.is_none()
            && self.unified_native_points.is_none()
            && self.native_lead_in_percent == 0
            && self.native_hysteresis_celsius == 3
            && self.native_transition_counter == 0xFF
            && self.native_filter_enabled
            && self.native_stages.is_none()
            && self.extra.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CpuThermalLimitBaseline {
    pub hardware_key: String,
    pub tj_max_celsius: i32,
    pub offset_celsius: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CpuThermalLimitSettings {
    #[serde(default, skip_serializing_if = "is_false")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_celsius: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<CpuThermalLimitBaseline>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub restore_pending: bool,
}

// ---------------------------------------------------------------------------
// Calibration section (verified factory baselines + provenance, NEVER dropped)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct FanCalibrationRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_measured_max_rpm: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_measured_max_rpm: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bios_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ec_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured_at_utc: Option<String>,
}

/// Measured/factory per-mode record. Power limits are NEVER clamped to user bounds.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct FactoryModeRecord {
    #[serde(default, skip_serializing_if = "is_false")]
    pub apply_cpu_limits: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_pl1_watts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_pl2_watts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tau_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_boost_mode: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_cpu_boost: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_nominal_power_watts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_power_cap_watts: Option<u32>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub apply_windows_power_mode: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows_power_mode: Option<WindowsPowerMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apply_cpu_boost: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apply_cpu_processor_policy: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_p_core_max_frequency_mhz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_e_core_max_frequency_mhz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apply_gpu_limits: Option<bool>,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

/// Verified factory calibration baselines with complete hardware/firmware provenance.
/// Cached hardware discovery addresses for one exact firmware identity
/// (`product_name`, `board_product`, `bios_version`, `ec_version`).
///
/// Reused only when the live identity matches exactly and after lightweight
/// signature/enable-bit verification (skips full ACPI DSDT parsing on boot).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct EcDiscoveryCache {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_product: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bios_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ec_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eram_base: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mchbar_base: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_variant_bit: Option<i32>,
}

impl EcDiscoveryCache {
    pub fn matches_identity(
        &self,
        product_name: &str,
        board_product: Option<&str>,
        bios_version: Option<&str>,
        ec_version: Option<&str>,
    ) -> bool {
        let eq_opt = |a: Option<&str>, b: Option<&str>| {
            a.map(str::trim).filter(|s| !s.is_empty())
                == b.map(str::trim).filter(|s| !s.is_empty())
                || a.zip(b)
                    .is_some_and(|(x, y)| x.trim().eq_ignore_ascii_case(y.trim()))
        };
        let p = product_name.trim();
        !p.is_empty()
            && self
                .product_name
                .as_deref()
                .is_some_and(|s| s.trim().eq_ignore_ascii_case(p))
            && eq_opt(self.board_product.as_deref(), board_product)
            && eq_opt(self.bios_version.as_deref(), bios_version)
            && eq_opt(self.ec_version.as_deref(), ec_version)
    }
}

/// This section is never stripped or clamped during compaction.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CalibrationSection {
    #[serde(default, skip_serializing_if = "is_empty_provenance")]
    pub provenance: CalibrationProvenance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_max_rpm: Option<FanCalibrationRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_base_power_watts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub erm4_gpu_profiles_supported: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub factory_static_cpu_pl1_watts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub factory_static_cpu_pl2_watts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_cache: Option<EcDiscoveryCache>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub factory_defaults: BTreeMap<String, FactoryModeRecord>,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl CalibrationSection {
    pub fn is_empty(&self) -> bool {
        is_empty_provenance(&self.provenance)
            && self.fan_max_rpm.is_none()
            && self.gpu_base_power_watts.is_none()
            && self.erm4_gpu_profiles_supported.is_none()
            && self.factory_static_cpu_pl1_watts.is_none()
            && self.factory_static_cpu_pl2_watts.is_none()
            && self.discovery_cache.is_none()
            && self.factory_defaults.is_empty()
            && self.extra.is_empty()
    }

    pub fn record_count(&self) -> usize {
        let mut count = self.factory_defaults.len();
        if self.fan_max_rpm.is_some() {
            count += 1;
        }
        if self.factory_static_cpu_pl1_watts.is_some()
            || self.factory_static_cpu_pl2_watts.is_some()
        {
            count += 1;
        }
        if self.gpu_base_power_watts.is_some() {
            count += 1;
        }
        count
    }
}

// ---------------------------------------------------------------------------
// Session section (persisted mode desires + OS override ownership snapshots)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ProcessorPolicyOwnedValueState {
    pub original: u32,
    pub applied: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_applied: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ProcessorPolicySnapshotEntryState {
    pub scheme: String,
    pub setting: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ac: Option<ProcessorPolicyOwnedValueState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dc: Option<ProcessorPolicyOwnedValueState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ProcessorPolicySnapshotState {
    #[serde(default)]
    pub entries: Vec<ProcessorPolicySnapshotEntryState>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub refresh_pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct IntelEpoOverrideState {
    #[serde(default)]
    pub source_driver_store_path: String,
    #[serde(default)]
    pub source_oem_sha256: String,
    #[serde(default)]
    pub generated_override_sha256: String,
    #[serde(default)]
    pub had_pre_existing_external_override: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_existing_external_override_base64: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub pending_apply: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SessionSection {
    #[serde(default = "default_1", skip_serializing_if = "is_1_u8")]
    pub active_power_mode: u8,
    #[serde(default = "default_1", skip_serializing_if = "is_1_u8")]
    pub ac_power_mode: u8,
    #[serde(default = "default_6_u8", skip_serializing_if = "is_6_u8")]
    pub battery_power_mode: u8,
    #[serde(default = "default_1", skip_serializing_if = "is_1_u8")]
    pub gpu_mode_preference: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processor_policy_snapshot: Option<ProcessorPolicySnapshotState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intel_epo_override: Option<IntelEpoOverrideState>,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for SessionSection {
    fn default() -> Self {
        Self {
            active_power_mode: 1,
            ac_power_mode: 1,
            battery_power_mode: 6,
            gpu_mode_preference: 1,
            processor_policy_snapshot: None,
            intel_epo_override: None,
            extra: Map::new(),
        }
    }
}

impl SessionSection {
    pub fn is_default(&self) -> bool {
        self.active_power_mode == 1
            && self.ac_power_mode == 1
            && self.battery_power_mode == 6
            && self.gpu_mode_preference == 1
            && self.processor_policy_snapshot.is_none()
            && self.intel_epo_override.is_none()
            && self.extra.is_empty()
    }
}

/// Firmware-fingerprinted UI discovery hints cached inside `preysense.json` so windows
/// can render initial device tabs and supported modes instantly before live background
/// reconciliation completes. NEVER used to authorize hardware writes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DiscoveryHintsSection {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub firmware_fingerprint: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lighting_device_tabs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_zone_count: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supported_power_modes: Vec<u8>,
}

impl DiscoveryHintsSection {
    pub fn is_empty(&self) -> bool {
        self.firmware_fingerprint.is_empty()
            && self.lighting_device_tabs.is_empty()
            && self.keyboard_zone_count.is_none()
            && self.supported_power_modes.is_empty()
    }

    pub fn matches_fingerprint(&self, current: &str) -> bool {
        !current.is_empty()
            && !self.firmware_fingerprint.is_empty()
            && self.firmware_fingerprint == current
    }
}

// ---------------------------------------------------------------------------
// Games section (plaintext API key is strictly in-memory, NEVER serialized)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct GameProfile {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub executable_path: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default = "default_5_u8", skip_serializing_if = "is_5_u8")]
    pub power_mode: u8,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_favorite: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_added_utc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played_utc: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub apply_windows_power_mode: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows_power_mode: Option<WindowsPowerMode>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub apply_fan_override: bool,
    #[serde(default, skip_serializing_if = "is_default_fan_mode")]
    pub fan_mode: FanControlMode,
    #[serde(default, skip_serializing_if = "is_false")]
    pub apply_cpu_limits: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_pl1_watts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_pl2_watts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tau_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub apply_gpu_limits: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_power_cap_watts: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub apply_cpu_boost: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_boost_mode: Option<u8>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub apply_cpu_processor_policy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_p_core_max_frequency_mhz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_e_core_max_frequency_mhz: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runtime_executables: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_arguments: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub run_as_administrator: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_app_id: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<GameStorePlatform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_directory: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_artwork_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_artwork_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_landscape_artwork_path: Option<String>,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct GamesSection {
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub show_performance_mode_control: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub show_cpu_boost_control: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub show_cpu_power_limit_control: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub show_gpu_power_limit_control: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scan_directories: Vec<String>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub artwork_cache_enabled: bool,
    /// DPAPI-protected (`CurrentUser`) Base64 credential; portable plaintext is never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_grid_db_api_key_protected: Option<String>,
    /// Strictly in-memory decrypted key — never written to JSON.
    #[serde(skip)]
    pub steam_grid_db_api_key_runtime: Option<SecretString>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<GameProfile>,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for GamesSection {
    fn default() -> Self {
        Self {
            enabled: true,
            show_performance_mode_control: true,
            show_cpu_boost_control: true,
            show_cpu_power_limit_control: true,
            show_gpu_power_limit_control: true,
            scan_directories: Vec::new(),
            artwork_cache_enabled: true,
            steam_grid_db_api_key_protected: None,
            steam_grid_db_api_key_runtime: None,
            profiles: Vec::new(),
            extra: Map::new(),
        }
    }
}

impl GamesSection {
    pub fn is_default(&self) -> bool {
        self.enabled
            && self.show_performance_mode_control
            && self.show_cpu_boost_control
            && self.show_cpu_power_limit_control
            && self.show_gpu_power_limit_control
            && self.scan_directories.is_empty()
            && self.artwork_cache_enabled
            && self.steam_grid_db_api_key_protected.is_none()
            && self.profiles.is_empty()
            && self.extra.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Lighting section
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LightingSection {
    #[serde(default = "default_100", skip_serializing_if = "is_100")]
    pub mode_brightness: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub power_mode_colors: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "KeyboardLightingConfig::is_default")]
    pub keyboard: KeyboardLightingConfig,
    #[serde(default, skip_serializing_if = "CoverLightingConfig::is_default")]
    pub cover: CoverLightingConfig,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub devices: BTreeMap<String, DeviceLightingConfig>,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for LightingSection {
    fn default() -> Self {
        Self {
            mode_brightness: 100,
            power_mode_colors: BTreeMap::new(),
            keyboard: KeyboardLightingConfig::default(),
            cover: CoverLightingConfig::default(),
            devices: BTreeMap::new(),
            extra: Map::new(),
        }
    }
}

impl LightingSection {
    pub fn is_default(&self) -> bool {
        self.mode_brightness == 100
            && self.power_mode_colors.is_empty()
            && self.keyboard.is_default()
            && self.cover.is_default()
            && self.devices.is_empty()
            && self.extra.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct KeyboardLightingConfig {
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<i32>,
    #[serde(default = "default_100", skip_serializing_if = "is_100")]
    pub brightness: u32,
    #[serde(default = "default_50", skip_serializing_if = "is_50")]
    pub speed: u32,
    #[serde(default = "default_30", skip_serializing_if = "is_30")]
    pub backlight_timeout_seconds: u32,
    #[serde(
        default = "default_accent_hex",
        skip_serializing_if = "is_default_accent_hex"
    )]
    pub selected_color_hex: String,
    #[serde(default = "default_1_u32", skip_serializing_if = "is_1_u32")]
    pub selected_zone: u32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub sync_zones: bool,
    #[serde(
        default = "default_accent_hex",
        skip_serializing_if = "is_default_accent_hex"
    )]
    pub zone1_color_hex: String,
    #[serde(
        default = "default_accent_hex",
        skip_serializing_if = "is_default_accent_hex"
    )]
    pub zone2_color_hex: String,
    #[serde(default = "default_cyan_hex", skip_serializing_if = "is_cyan_hex")]
    pub zone3_color_hex: String,
    #[serde(default = "default_cyan_hex", skip_serializing_if = "is_cyan_hex")]
    pub zone4_color_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone_brightness: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone_base_colors: Option<Vec<String>>,
    #[serde(
        default = "default_effect_tag",
        skip_serializing_if = "is_default_effect_tag"
    )]
    pub effect_tag: String,
    #[serde(
        default = "default_preset_theme",
        skip_serializing_if = "is_default_preset_theme"
    )]
    pub preset_theme: String,
    #[serde(
        default = "default_secondary_hex",
        skip_serializing_if = "is_secondary_hex"
    )]
    pub secondary_color_hex: String,
    #[serde(default = "default_third_hex", skip_serializing_if = "is_third_hex")]
    pub third_color_hex: String,
    #[serde(default = "default_fourth_hex", skip_serializing_if = "is_fourth_hex")]
    pub fourth_color_hex: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto_color: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay_effect_id: Option<String>,
    #[serde(
        default = "default_secondary_hex",
        skip_serializing_if = "is_secondary_hex"
    )]
    pub overlay_color_hex: String,
    #[serde(
        default = "default_accent_hex",
        skip_serializing_if = "is_default_accent_hex"
    )]
    pub overlay_secondary_color_hex: String,
    #[serde(default = "default_third_hex", skip_serializing_if = "is_third_hex")]
    pub overlay_third_color_hex: String,
    #[serde(default = "default_fourth_hex", skip_serializing_if = "is_fourth_hex")]
    pub overlay_fourth_color_hex: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub overlay_auto_color: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub painted_keys: Option<BTreeMap<String, String>>,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for KeyboardLightingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            direction: None,
            brightness: 100,
            speed: 50,
            backlight_timeout_seconds: 30,
            selected_color_hex: default_accent_hex(),
            selected_zone: 1,
            sync_zones: false,
            zone1_color_hex: default_accent_hex(),
            zone2_color_hex: default_accent_hex(),
            zone3_color_hex: default_cyan_hex(),
            zone4_color_hex: default_cyan_hex(),
            zone_brightness: None,
            zone_base_colors: None,
            effect_tag: default_effect_tag(),
            preset_theme: default_preset_theme(),
            secondary_color_hex: default_secondary_hex(),
            third_color_hex: default_third_hex(),
            fourth_color_hex: default_fourth_hex(),
            auto_color: false,
            overlay_effect_id: None,
            overlay_color_hex: default_secondary_hex(),
            overlay_secondary_color_hex: default_accent_hex(),
            overlay_third_color_hex: default_third_hex(),
            overlay_fourth_color_hex: default_fourth_hex(),
            overlay_auto_color: false,
            animation_name: None,
            painted_keys: None,
            extra: Map::new(),
        }
    }
}

impl KeyboardLightingConfig {
    pub fn is_default(&self) -> bool {
        self.enabled
            && self.direction.is_none()
            && self.brightness == 100
            && self.speed == 50
            && self.backlight_timeout_seconds == 30
            && self.selected_color_hex == DEFAULT_ACCENT_HEX
            && self.selected_zone == 1
            && !self.sync_zones
            && self.zone1_color_hex == DEFAULT_ACCENT_HEX
            && self.zone2_color_hex == DEFAULT_ACCENT_HEX
            && self.zone3_color_hex == "#00E5FF"
            && self.zone4_color_hex == "#00E5FF"
            && self.zone_brightness.is_none()
            && self.zone_base_colors.is_none()
            && self.effect_tag == "MODE"
            && self.preset_theme == "Mode"
            && self.secondary_color_hex == "#FF0080"
            && self.third_color_hex == "#8C00FF"
            && self.fourth_color_hex == "#00FF3C"
            && !self.auto_color
            && self.overlay_effect_id.is_none()
            && self.overlay_color_hex == "#FF0080"
            && self.overlay_secondary_color_hex == DEFAULT_ACCENT_HEX
            && self.overlay_third_color_hex == "#8C00FF"
            && self.overlay_fourth_color_hex == "#00FF3C"
            && !self.overlay_auto_color
            && self.animation_name.is_none()
            && self.painted_keys.is_none()
            && self.extra.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CoverLightingConfig {
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(default = "default_4", skip_serializing_if = "is_4")]
    pub mode: i32,
    #[serde(
        default = "default_accent_hex",
        skip_serializing_if = "is_default_accent_hex"
    )]
    pub color_hex: String,
    #[serde(default = "default_100", skip_serializing_if = "is_100")]
    pub brightness: u32,
    #[serde(default = "default_50", skip_serializing_if = "is_50")]
    pub speed: u32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub sync_with_keyboard: bool,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for CoverLightingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: 4,
            color_hex: default_accent_hex(),
            brightness: 100,
            speed: 50,
            sync_with_keyboard: false,
            extra: Map::new(),
        }
    }
}

impl CoverLightingConfig {
    pub fn is_default(&self) -> bool {
        self.enabled
            && self.mode == 4
            && self.color_hex == DEFAULT_ACCENT_HEX
            && self.brightness == 100
            && self.speed == 50
            && !self.sync_with_keyboard
            && self.extra.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DeviceLightingConfig {
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(
        default = "default_follow_mode",
        skip_serializing_if = "is_follow_mode"
    )]
    pub mode: i32,
    #[serde(default = "default_100", skip_serializing_if = "is_100")]
    pub brightness: u32,
    #[serde(default = "default_50", skip_serializing_if = "is_50")]
    pub speed: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation_speed_level: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<i32>,
    #[serde(
        default = "default_accent_hex",
        skip_serializing_if = "is_default_accent_hex"
    )]
    pub color_hex: String,
    #[serde(
        default = "default_secondary_hex",
        skip_serializing_if = "is_secondary_hex"
    )]
    pub secondary_color_hex: String,
    #[serde(default = "default_third_hex", skip_serializing_if = "is_third_hex")]
    pub third_color_hex: String,
    #[serde(default = "default_fourth_hex", skip_serializing_if = "is_fourth_hex")]
    pub fourth_color_hex: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto_color: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub software_effect_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub individual_colors: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub sync_leds: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub random_colors: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub led_colors: BTreeMap<i32, String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub sync_with_keyboard: bool,
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for DeviceLightingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: -2,
            brightness: 100,
            speed: 50,
            animation_speed_level: None,
            direction: None,
            color_hex: default_accent_hex(),
            secondary_color_hex: default_secondary_hex(),
            third_color_hex: default_third_hex(),
            fourth_color_hex: default_fourth_hex(),
            auto_color: false,
            software_effect_id: None,
            individual_colors: false,
            sync_leds: false,
            random_colors: false,
            led_colors: BTreeMap::new(),
            sync_with_keyboard: false,
            extra: Map::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Compact fan table conversion helpers
// ---------------------------------------------------------------------------

/// Legacy v4 software cooling point shape used for import and rollback export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V4SoftwareCoolingPoint {
    pub cpu_temp_c: u16,
    pub gpu_temp_c: u16,
    pub cooling_percent: u16,
    pub gpu_cooling_percent: Option<u16>,
    pub cpu_target_rpm: Option<u16>,
    pub gpu_target_rpm: Option<u16>,
}

/// Legacy v4 native EC stage record shape used for import and rollback export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V4NativeEcStage {
    pub cpu_rise_c: i32,
    pub cpu_fall_c: i32,
    pub gpu_rise_c: i32,
    pub gpu_fall_c: i32,
    pub cpu_target_rpm: i32,
    pub gpu_target_rpm: i32,
    pub transition_counter: i32,
    pub filter_enabled: bool,
}

/// Packs v4 `SoftwareCoolingPoints` into a lossless `CompactFanCurveTable`.
pub fn pack_software_curve(
    points: &[V4SoftwareCoolingPoint],
) -> Result<CompactFanCurveTable, ConfigError> {
    if points.is_empty() {
        return Err(ConfigError::CompactTable(
            "software cooling curve must have at least one point".to_owned(),
        ));
    }
    let uses_rpm = points[0].cpu_target_rpm.is_some();
    let mut rows = Vec::with_capacity(points.len());
    for pt in points {
        if uses_rpm {
            let cpu_rpm = pt.cpu_target_rpm.ok_or_else(|| {
                ConfigError::CompactTable("mixed RPM and boost points in software curve".to_owned())
            })?;
            let gpu_rpm = pt.gpu_target_rpm.ok_or_else(|| {
                ConfigError::CompactTable("missing GPU RPM target in software curve".to_owned())
            })?;
            rows.push([pt.cpu_temp_c, pt.gpu_temp_c, cpu_rpm, gpu_rpm]);
        } else {
            if pt.cpu_target_rpm.is_some() || pt.gpu_target_rpm.is_some() {
                return Err(ConfigError::CompactTable(
                    "mixed boost and RPM points in software curve".to_owned(),
                ));
            }
            let gpu_pct = pt.gpu_cooling_percent.unwrap_or(pt.cooling_percent);
            rows.push([pt.cpu_temp_c, pt.gpu_temp_c, pt.cooling_percent, gpu_pct]);
        }
    }

    let (unit, columns) = if uses_rpm {
        (
            FanTargetUnit::Rpm,
            [
                "CpuTempC".to_owned(),
                "GpuTempC".to_owned(),
                "CpuRpm".to_owned(),
                "GpuRpm".to_owned(),
            ],
        )
    } else {
        (
            FanTargetUnit::BoostPercent,
            [
                "CpuTempC".to_owned(),
                "GpuTempC".to_owned(),
                "CpuBoostPct".to_owned(),
                "GpuBoostPct".to_owned(),
            ],
        )
    };

    Ok(CompactFanCurveTable {
        columns,
        unit,
        rows,
    })
}

/// Unpacks a `CompactFanCurveTable` back into exact v4 `SoftwareCoolingPoints`.
pub fn unpack_software_curve(
    table: &CompactFanCurveTable,
) -> Result<Vec<V4SoftwareCoolingPoint>, ConfigError> {
    validate_compact_fan_curve(table)?;
    let mut out = Vec::with_capacity(table.rows.len());
    for row in &table.rows {
        let [cpu_temp, gpu_temp, cpu_target, gpu_target] = *row;
        match table.unit {
            FanTargetUnit::Rpm => out.push(V4SoftwareCoolingPoint {
                cpu_temp_c: cpu_temp,
                gpu_temp_c: gpu_temp,
                cooling_percent: 0,
                gpu_cooling_percent: None,
                cpu_target_rpm: Some(cpu_target),
                gpu_target_rpm: Some(gpu_target),
            }),
            FanTargetUnit::BoostPercent => out.push(V4SoftwareCoolingPoint {
                cpu_temp_c: cpu_temp,
                gpu_temp_c: gpu_temp,
                cooling_percent: cpu_target,
                gpu_cooling_percent: (gpu_target != cpu_target).then_some(gpu_target),
                cpu_target_rpm: None,
                gpu_target_rpm: None,
            }),
        }
    }
    Ok(out)
}

/// Packs v4 `NativeStages` plus ceiling overrides into a lossless `CompactNativeStageTable`.
pub fn pack_native_stages(
    stages: &[V4NativeEcStage],
    cpu_ceiling_rpm: Option<u32>,
    gpu_ceiling_rpm: Option<u32>,
) -> CompactNativeStageTable {
    let layout_id = match stages.len() {
        12 => "discovery_12".to_owned(),
        11 => "native_11".to_owned(),
        n => format!("native_{n}"),
    };
    let columns = vec![
        "CpuRiseC".to_owned(),
        "CpuFallC".to_owned(),
        "GpuRiseC".to_owned(),
        "GpuFallC".to_owned(),
        "CpuTargetRpm".to_owned(),
        "GpuTargetRpm".to_owned(),
        "TransitionCounter".to_owned(),
        "FilterEnabled".to_owned(),
    ];
    let rows = stages
        .iter()
        .map(|s| {
            vec![
                s.cpu_rise_c,
                s.cpu_fall_c,
                s.gpu_rise_c,
                s.gpu_fall_c,
                s.cpu_target_rpm,
                s.gpu_target_rpm,
                s.transition_counter,
                i32::from(s.filter_enabled),
            ]
        })
        .collect();
    CompactNativeStageTable {
        layout_id,
        columns,
        rows,
        cpu_ceiling_rpm,
        gpu_ceiling_rpm,
    }
}

/// Unpacked legacy v4 native EC stages plus optional ceiling overrides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnpackedNativeStages {
    pub stages: Vec<V4NativeEcStage>,
    pub cpu_ceiling_rpm: Option<u32>,
    pub gpu_ceiling_rpm: Option<u32>,
}

/// Unpacks a `CompactNativeStageTable` back into exact v4 `NativeStages` and ceiling overrides.
pub fn unpack_native_stages(
    table: &CompactNativeStageTable,
) -> Result<UnpackedNativeStages, ConfigError> {
    validate_compact_native_stages(table)?;
    let stages = table
        .rows
        .iter()
        .map(|r| V4NativeEcStage {
            cpu_rise_c: r[0],
            cpu_fall_c: r[1],
            gpu_rise_c: r[2],
            gpu_fall_c: r[3],
            cpu_target_rpm: r[4],
            gpu_target_rpm: r[5],
            transition_counter: r[6],
            filter_enabled: r[7] != 0,
        })
        .collect();
    Ok(UnpackedNativeStages {
        stages,
        cpu_ceiling_rpm: table.cpu_ceiling_rpm,
        gpu_ceiling_rpm: table.gpu_ceiling_rpm,
    })
}

// ---------------------------------------------------------------------------
// Loading, strict SchemaVersion checking, v4 -> v5 migration & backup
// ---------------------------------------------------------------------------

/// Parses a `preysense.json` string (either `SchemaVersion 5` or `SchemaVersion 4`).
///
/// Never mutates disk. Rejects malformed JSON, duplicate `SchemaVersion`, missing version,
/// `< 4` older versions, and `> 5` future versions.
pub fn parse_config_str(
    json: &str,
) -> Result<(PreySenseConfigV5, Option<ConfigMigrationReport>), ConfigError> {
    let text = json.strip_prefix('\u{FEFF}').unwrap_or(json);
    let (schema_version, root_value) = detect_schema_version_and_parse(text)?;

    match schema_version {
        v if v == i64::from(CONFIG_SCHEMA_VERSION) => {
            let mut cfg: PreySenseConfigV5 = serde_json::from_value(root_value)?;
            let _ = cfg.normalize_and_validate()?;
            Ok((cfg, None))
        }
        v if v == i64::from(LEGACY_CONFIG_SCHEMA_VERSION) => {
            let Some(root_obj) = root_value.as_object() else {
                return Err(ConfigError::RootNotObject);
            };
            let (cfg, report) = migrate_v4_object(root_obj)?;
            Ok((cfg, Some(report)))
        }
        v if v < i64::from(LEGACY_CONFIG_SCHEMA_VERSION) => {
            Err(ConfigError::UnsupportedOlderSchema(v))
        }
        v => Err(ConfigError::UnsupportedFutureSchema(v)),
    }
}

/// Loads `preysense.json` from `path`.
///
/// - Missing file -> returns `(PreySenseConfigV5::default(), None)` without creating any file.
/// - Rejected file (malformed/duplicate/missing/older/future) -> returns error without modifying it.
/// - `SchemaVersion 4` -> validates migrated v5 first, seals any plaintext API key via DPAPI,
///   saves an **untouched byte-for-byte backup** of the original v4 file, then writes sparse v5
///   atomically and returns `ConfigMigrationReport` with `backup_path`.
pub fn load_or_migrate_file(
    path: &Path,
) -> Result<(PreySenseConfigV5, Option<ConfigMigrationReport>), ConfigError> {
    if !path.exists() {
        return Ok((PreySenseConfigV5::default(), None));
    }

    let original_bytes = fs::read(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let raw_text = std::str::from_utf8(&original_bytes).map_err(|_| {
        ConfigError::MalformedJson(serde::de::Error::custom("file is not valid UTF-8"))
    })?;

    let (mut cfg, mut report) = parse_config_str(raw_text)?;

    // Seal any legacy plaintext SteamGridDB API key carried in memory during v4 import.
    let mut sealed_key = false;
    if let Some(secret) = cfg.games.steam_grid_db_api_key_runtime.take() {
        let mut cache = CredentialCache::new();
        let protected = cache.seal_plaintext(
            secret.as_str(),
            cfg.games.steam_grid_db_api_key_protected.as_deref(),
        )?;
        cfg.games.steam_grid_db_api_key_protected = Some(protected);
        sealed_key = true;
    }

    if let Some(ref mut rep) = report {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("preysense");
        let backup_path = atomic::write_untouched_backup(path, stem, &original_bytes)?;
        rep.backup_path = Some(backup_path.to_string_lossy().into_owned());
        if sealed_key {
            rep.warnings.push(
                "Legacy plaintext Games.SteamGridDbApiKey was sealed with Windows DPAPI (CurrentUser); original untouched backup retains the source file."
                    .to_owned(),
            );
        }
        let canonical = cfg.to_pretty_json()?;
        let prefix = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(CONFIG_FILE_NAME);
        let _ = atomic::write_atomic(path, canonical.as_bytes(), prefix)?;
    } else if sealed_key {
        let canonical = cfg.to_pretty_json()?;
        let prefix = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(CONFIG_FILE_NAME);
        let _ = atomic::write_atomic(path, canonical.as_bytes(), prefix)?;
    }

    Ok((cfg, report))
}

/// Migrates a parsed `SchemaVersion = 4` JSON string into canonical sparse v5 without touching disk.
pub fn migrate_v4_str(
    json: &str,
) -> Result<(PreySenseConfigV5, ConfigMigrationReport), ConfigError> {
    let text = json.strip_prefix('\u{FEFF}').unwrap_or(json);
    let (version, val) = detect_schema_version_and_parse(text)?;
    if version < i64::from(LEGACY_CONFIG_SCHEMA_VERSION) {
        return Err(ConfigError::UnsupportedOlderSchema(version));
    }
    if version > i64::from(LEGACY_CONFIG_SCHEMA_VERSION) {
        return Err(ConfigError::UnsupportedFutureSchema(version));
    }
    let obj = val.as_object().ok_or(ConfigError::RootNotObject)?;
    migrate_v4_object(obj)
}

fn migrate_v4_object(
    root: &Map<String, Value>,
) -> Result<(PreySenseConfigV5, ConfigMigrationReport), ConfigError> {
    let mut cfg = PreySenseConfigV5::default();
    let mut warnings = Vec::new();
    let mut unknown_count = 0usize;

    let known_root = [
        "SchemaVersion",
        "General",
        "Display",
        "Battery",
        "Session",
        "Tuning",
        "Fans",
        "Lighting",
        "Overlay",
        "Games",
    ];
    for (k, v) in root {
        if !known_root.iter().any(|known| known.eq_ignore_ascii_case(k)) {
            cfg.extra.insert(k.clone(), v.clone());
            unknown_count += 1;
        }
    }

    // General + Hotkeys
    if let Some(general_obj) = get_ci_obj(root, "General") {
        if let Some(s) = get_ci_str(general_obj, "Language") {
            cfg.general.language = s.to_owned();
        }
        if let Some(u) = get_ci_u64(general_obj, "TemperatureUnit") {
            cfg.general.temperature_unit = if u == 1 {
                TemperatureUnit::Fahrenheit
            } else {
                TemperatureUnit::Celsius
            };
        } else if let Some(s) = get_ci_str(general_obj, "TemperatureUnit") {
            cfg.general.temperature_unit = if s.eq_ignore_ascii_case("Fahrenheit") {
                TemperatureUnit::Fahrenheit
            } else {
                TemperatureUnit::Celsius
            };
        }
        if let Some(theme_val) = get_ci(general_obj, "Theme") {
            match theme_val {
                Value::Null => cfg.general.theme = DEFAULT_APPLICATION_THEME,
                v => cfg.general.theme = parse_v4_app_theme_value(v, &mut warnings),
            }
        }
        if let Some(am_val) = get_ci(general_obj, "AccentMode") {
            cfg.general.accent_mode = parse_accent_mode_value(am_val, &mut warnings);
        }
        if let Some(c) = get_ci_str(general_obj, "CustomAccentColor") {
            cfg.general.custom_accent_color = c.to_owned();
        }
        if let Some(ct_val) = get_ci(general_obj, "CustomTheme")
            && !ct_val.is_null()
        {
            match serde_json::from_value::<ApplicationPalette>(ct_val.clone()) {
                Ok(palette) if themes::is_readable(&palette) => {
                    cfg.general.custom_theme = Some(palette);
                }
                _ => {
                    warnings.push(
                        "Invalid or unreadable General.CustomTheme dropped during v4 migration."
                            .to_owned(),
                    );
                }
            }
        }
        if let Some(mk_val) = get_ci(general_obj, "ModeKeyBehavior") {
            cfg.general.mode_key_behavior = parse_mode_key_behavior(mk_val, &mut warnings);
        }
        if let Some(uf_val) = get_ci(general_obj, "UpdateCheckFrequency") {
            cfg.general.update_check_frequency = parse_update_freq(uf_val, &mut warnings);
        }
        if let Some(b) = get_ci_bool(general_obj, "HardwareTuningEnabled") {
            cfg.general.hardware_tuning_enabled = b;
        }
        if let Some(b) = get_ci_bool(general_obj, "DebugLogging") {
            cfg.general.debug_logging = b;
        }
        assign_sparse_string(
            &mut cfg.general.last_update_check_utc,
            general_obj,
            "LastUpdateCheckUtc",
        );
        assign_sparse_string(
            &mut cfg.general.last_update_check_version,
            general_obj,
            "LastUpdateCheckVersion",
        );
        assign_sparse_string(
            &mut cfg.general.skipped_update_version,
            general_obj,
            "SkippedUpdateVersion",
        );

        if let Some(hk) = get_ci_obj(general_obj, "Hotkeys") {
            cfg.hotkeys = import_v4_hotkeys(hk, &mut unknown_count);
        }
        copy_unknown_fields(
            general_obj,
            &[
                "Language",
                "TemperatureUnit",
                "Theme",
                "AccentMode",
                "CustomAccentColor",
                "CustomTheme",
                "Hotkeys",
                "ModeKeyBehavior",
                "UpdateCheckFrequency",
                "HardwareTuningEnabled",
                "DebugLogging",
                "LastUpdateCheckUtc",
                "LastUpdateCheckVersion",
                "SkippedUpdateVersion",
            ],
            &mut cfg.general.extra,
            &mut unknown_count,
        );
    }

    // Display
    if let Some(disp) = get_ci_obj(root, "Display") {
        if let Some(b) = get_ci_bool(disp, "AutoRefreshRate") {
            cfg.display.auto_refresh_rate = b;
        }
        if let Some(val) = get_ci(disp, "LcdOverdriveSupported") {
            cfg.display.lcd_overdrive_supported = match val {
                Value::Null => SparseField::Null,
                Value::Bool(b) => SparseField::Value(*b),
                _ => SparseField::Absent,
            };
        }
        if let Some(b) = get_ci_bool(disp, "LcdOverdriveEnabled") {
            cfg.display.lcd_overdrive_enabled = b;
        }
        copy_unknown_fields(
            disp,
            &[
                "AutoRefreshRate",
                "LcdOverdriveSupported",
                "LcdOverdriveEnabled",
            ],
            &mut cfg.display.extra,
            &mut unknown_count,
        );
    }

    // Battery
    if let Some(bat) = get_ci_obj(root, "Battery") {
        if let Some(v) =
            checked_u32_ci(bat, "UsbPowerOffChargingCutoffPercent", "Battery.UsbPowerOffChargingCutoffPercent")?
        {
            cfg.battery.usb_power_off_charging_cutoff_percent = v;
        }
        if let Some(b) = get_ci_bool(bat, "ChargeLimitEnabled") {
            cfg.battery.charge_limit_enabled = b;
        }
        assign_sparse_string(
            &mut cfg.battery.last_calibrated_utc,
            bat,
            "LastCalibratedUtc",
        );
        if let Some(b) = get_ci_bool(bat, "CalibrationInProgress") {
            cfg.battery.calibration_in_progress = b;
        }
        copy_unknown_fields(
            bat,
            &[
                "UsbPowerOffChargingCutoffPercent",
                "ChargeLimitEnabled",
                "LastCalibratedUtc",
                "CalibrationInProgress",
            ],
            &mut cfg.battery.extra,
            &mut unknown_count,
        );
    }

    // Session
    if let Some(sess) = get_ci_obj(root, "Session") {
        if let Some(v) = checked_u8_ci(sess, "ActivePowerMode", "Session.ActivePowerMode")? {
            cfg.session.active_power_mode = v;
        }
        if let Some(v) = checked_u8_ci(sess, "AcPowerMode", "Session.AcPowerMode")? {
            cfg.session.ac_power_mode = v;
        }
        if let Some(v) = checked_u8_ci(sess, "BatteryPowerMode", "Session.BatteryPowerMode")? {
            cfg.session.battery_power_mode = v;
        }
        if let Some(v) = checked_u8_ci(sess, "GpuModePreference", "Session.GpuModePreference")? {
            cfg.session.gpu_mode_preference = v;
        }
        copy_unknown_fields(
            sess,
            &[
                "ActivePowerMode",
                "AcPowerMode",
                "BatteryPowerMode",
                "GpuModePreference",
            ],
            &mut cfg.session.extra,
            &mut unknown_count,
        );
    }

    // Tuning -> Profiles + Calibration + Session snapshots
    if let Some(tuning) = get_ci_obj(root, "Tuning") {
        if let Some(w) = checked_u32_ci(tuning, "GpuBasePowerWatts", "Tuning.GpuBasePowerWatts")? {
            cfg.calibration.gpu_base_power_watts = Some(w);
        }
        if let Some(b) = get_ci_bool(tuning, "Erm4GpuProfilesSupported") {
            cfg.calibration.erm4_gpu_profiles_supported = Some(b);
        }
        if let Some(w) = checked_u32_ci(
            tuning,
            "FactoryStaticCpuPl1Watts",
            "Tuning.FactoryStaticCpuPl1Watts",
        )? {
            cfg.calibration.factory_static_cpu_pl1_watts = Some(w);
        }
        if let Some(w) = checked_u32_ci(
            tuning,
            "FactoryStaticCpuPl2Watts",
            "Tuning.FactoryStaticCpuPl2Watts",
        )? {
            cfg.calibration.factory_static_cpu_pl2_watts = Some(w);
        }
        if let Some(fd) = get_ci_obj(tuning, "FactoryDefaults") {
            for mode_name in CANONICAL_MODE_ORDER {
                if let Some(mode_obj) = get_ci_obj(fd, mode_name) {
                    let rec = import_v4_factory_mode(mode_obj, &mut unknown_count)?;
                    cfg.calibration
                        .factory_defaults
                        .insert(mode_name.to_owned(), rec);
                }
            }
            for (k, v) in fd {
                if !CANONICAL_MODE_ORDER
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case(k))
                    && let Some(mode_obj) = v.as_object()
                {
                    let rec = import_v4_factory_mode(mode_obj, &mut unknown_count)?;
                    cfg.calibration.factory_defaults.insert(k.clone(), rec);
                }
            }
        }
        if let Some(val) = get_ci(tuning, "AdapterPowerLimitWatts") {
            cfg.profiles.adapter_power_limit_watts = match val {
                Value::Null => SparseField::Null,
                v => match v.as_u64() {
                    Some(n) => SparseField::Value(u32::try_from(n).map_err(|_| {
                        validation("Tuning.AdapterPowerLimitWatts", "integer exceeds u32 range")
                    })?),
                    None => SparseField::Absent,
                },
            };
        }
        if let Some(v) = checked_u32_ci(
            tuning,
            "AdapterPowerPresetVersion",
            "Tuning.AdapterPowerPresetVersion",
        )? {
            cfg.profiles.adapter_power_preset_version = v;
        }
        if let Some(v) = checked_u32_ci(
            tuning,
            "AdapterPowerLimitConfirmedWatts",
            "Tuning.AdapterPowerLimitConfirmedWatts",
        )? {
            cfg.profiles.adapter_power_limit_confirmed_watts = Some(v);
        }
        if let Some(ctl) = get_ci(tuning, "CpuThermalLimit")
            && !ctl.is_null()
        {
            match serde_json::from_value(ctl.clone()) {
                Ok(parsed) => cfg.profiles.cpu_thermal_limit = Some(parsed),
                Err(err) => {
                    warnings.push(format!(
                        "Could not import Tuning.CpuThermalLimit ({err}); preserved raw JSON."
                    ));
                    cfg.profiles
                        .extra
                        .insert("_v4RawCpuThermalLimit".to_owned(), ctl.clone());
                }
            }
        }
        if let Some(pps) = get_ci(tuning, "ProcessorPolicySnapshot")
            && !pps.is_null()
        {
            match serde_json::from_value(pps.clone()) {
                Ok(parsed) => cfg.session.processor_policy_snapshot = Some(parsed),
                Err(err) => {
                    warnings.push(format!(
                        "Could not import Tuning.ProcessorPolicySnapshot ({err}); preserved raw JSON."
                    ));
                    cfg.session
                        .extra
                        .insert("_v4RawProcessorPolicySnapshot".to_owned(), pps.clone());
                }
            }
        }
        if let Some(epo) = get_ci(tuning, "IntelEpoOverride")
            && !epo.is_null()
        {
            match serde_json::from_value(epo.clone()) {
                Ok(parsed) => cfg.session.intel_epo_override = Some(parsed),
                Err(err) => {
                    warnings.push(format!(
                        "Could not import Tuning.IntelEpoOverride ({err}); preserved raw JSON."
                    ));
                    cfg.session
                        .extra
                        .insert("_v4RawIntelEpoOverride".to_owned(), epo.clone());
                }
            }
        }

        for mode_name in CANONICAL_MODE_ORDER {
            if let Some(mode_obj) = get_ci_obj(tuning, mode_name) {
                let imported = import_v4_mode_tuning(mode_obj, &mut unknown_count)?;
                cfg.profiles.mode_mut(mode_name).tuning = imported;
            }
        }

        copy_unknown_fields(
            tuning,
            &[
                "GpuBasePowerWatts",
                "Erm4GpuProfilesSupported",
                "FactoryStaticCpuPl1Watts",
                "FactoryStaticCpuPl2Watts",
                "FactoryDefaults",
                "AdapterPowerLimitWatts",
                "AdapterPowerPresetVersion",
                "AdapterPowerLimitConfirmedWatts",
                "ProcessorPolicySnapshot",
                "IntelEpoOverride",
                "CpuThermalLimit",
                "Quiet",
                "Eco",
                "Balanced",
                "Performance",
                "Turbo",
            ],
            &mut cfg.profiles.extra,
            &mut unknown_count,
        );
    }

    // Fans -> Profiles + Calibration.FanMaxRpm
    if let Some(fans) = get_ci_obj(root, "Fans") {
        if let Some(m) = get_ci_u64(fans, "CustomMethod") {
            cfg.profiles.custom_method = if m == 1 {
                FanControlMethod::NativeEc
            } else {
                FanControlMethod::Software
            };
        }
        if let Some(val) = get_ci(fans, "InterpolationMode") {
            cfg.profiles.interpolation_mode = match val {
                Value::Null => SparseField::Null,
                v => match v.as_u64() {
                    Some(n) => SparseField::Value(u32::try_from(n).map_err(|_| {
                        validation("Fans.InterpolationMode", "integer exceeds u32 range")
                    })?),
                    None => SparseField::Absent,
                },
            };
        }
        if let Some(h) = get_ci_u64(fans, "HysteresisCelsius") {
            cfg.profiles.hysteresis_celsius =
                u32::try_from(h).unwrap_or(MAX_HYSTERESIS_CELSIUS).min(MAX_HYSTERESIS_CELSIUS);
        }
        if let Some(d) = get_ci_u64(fans, "DecreaseDelaySeconds")
            && d > 0
        {
            warnings.push(format!(
                "Legacy Fans.DecreaseDelaySeconds ({d} s) was dropped; the falling temperature EMA paces fan ramp-down."
            ));
        }
        if let Some(rm) = get_ci_u64(fans, "SoftwareResponseMode") {
            cfg.profiles.software_response_mode = match rm {
                0 => SoftwareFanResponseMode::Fast,
                2 => SoftwareFanResponseMode::Smooth,
                _ => SoftwareFanResponseMode::Balanced,
            };
        }
        if let Some(val) = get_ci(fans, "CoolBoostEnabled") {
            cfg.profiles.cool_boost_enabled = match val {
                Value::Null => SparseField::Null,
                Value::Bool(b) => SparseField::Value(*b),
                _ => SparseField::Absent,
            };
        }
        if let Some(b) = get_ci_bool(fans, "FirmwareLinkedTargets") {
            cfg.profiles.firmware_linked_targets = b;
        }
        if let Some(cal) = get_ci_obj(fans, "Calibration") {
            let rec = FanCalibrationRecord {
                cpu_measured_max_rpm: checked_u32_ci(
                    cal,
                    "CpuMeasuredMaxRpm",
                    "Calibration.FanMaxRpm.CpuMeasuredMaxRpm",
                )?,
                gpu_measured_max_rpm: checked_u32_ci(
                    cal,
                    "GpuMeasuredMaxRpm",
                    "Calibration.FanMaxRpm.GpuMeasuredMaxRpm",
                )?,
                model: get_ci_str(cal, "Model").map(ToOwned::to_owned),
                bios_version: get_ci_str(cal, "BiosVersion").map(ToOwned::to_owned),
                ec_version: get_ci_str(cal, "EcVersion").map(ToOwned::to_owned),
                measured_at_utc: get_ci_str(cal, "MeasuredAtUtc").map(ToOwned::to_owned),
            };
            cfg.calibration.provenance = CalibrationProvenance {
                model: rec.model.clone(),
                board_product: None,
                bios_version: rec.bios_version.clone(),
                ec_version: rec.ec_version.clone(),
                measured_at_utc: rec.measured_at_utc.clone(),
            };
            cfg.calibration.fan_max_rpm = Some(rec);
            let mut cal_extra = Map::new();
            copy_unknown_fields(
                cal,
                &[
                    "CpuMeasuredMaxRpm",
                    "GpuMeasuredMaxRpm",
                    "Model",
                    "BiosVersion",
                    "EcVersion",
                    "MeasuredAtUtc",
                ],
                &mut cal_extra,
                &mut unknown_count,
            );
            if !cal_extra.is_empty() {
                cfg.profiles
                    .extra
                    .insert("_v4FansCalibrationExtra".to_owned(), Value::Object(cal_extra));
            }
        }

        for mode_name in CANONICAL_MODE_ORDER {
            if let Some(mode_obj) = get_ci_obj(fans, mode_name) {
                cfg.profiles.mode_mut(mode_name).fan =
                    import_v4_mode_fan(mode_name, mode_obj, &mut warnings, &mut unknown_count)?;
            }
        }

        let mut fans_extra = Map::new();
        copy_unknown_fields(
            fans,
            &[
                "CustomMethod",
                "InterpolationMode",
                "HysteresisCelsius",
                "DecreaseDelaySeconds",
                "SoftwareResponseMode",
                "CoolBoostEnabled",
                "FirmwareLinkedTargets",
                "Calibration",
                "Quiet",
                "Eco",
                "Balanced",
                "Performance",
                "Turbo",
            ],
            &mut fans_extra,
            &mut unknown_count,
        );
        if !fans_extra.is_empty() {
            cfg.profiles
                .extra
                .insert("_v4FansExtra".to_owned(), Value::Object(fans_extra));
        }
    }

    // Lighting
    if let Some(lighting) = get_ci_obj(root, "Lighting") {
        cfg.lighting = import_v4_lighting(lighting, &mut warnings, &mut unknown_count)?;
    }

    // Overlay
    if let Some(overlay) = get_ci_obj(root, "Overlay") {
        cfg.overlay = import_v4_overlay(overlay, &mut warnings, &mut unknown_count)?;
    }

    // Games
    if let Some(games) = get_ci_obj(root, "Games") {
        cfg.games = import_v4_games(games, &mut warnings, &mut unknown_count)?;
    }

    let mut norm_warnings = cfg.normalize_and_validate()?;
    warnings.append(&mut norm_warnings);

    let report = ConfigMigrationReport {
        from_version: LEGACY_CONFIG_SCHEMA_VERSION,
        to_version: CONFIG_SCHEMA_VERSION,
        backup_path: None,
        preserved_unknown_fields: unknown_count,
        preserved_calibrations: cfg.calibration.record_count(),
        warnings,
    };
    Ok((cfg, report))
}

// ---------------------------------------------------------------------------
// SchemaVersion 4 import helpers
// ---------------------------------------------------------------------------

fn import_v4_hotkeys(hk: &Map<String, Value>, unknown_count: &mut usize) -> HotkeyPreferences {
    let mut out = HotkeyPreferences::default();
    assign_sparse_string(&mut out.dashboard, hk, "Dashboard");
    assign_sparse_string(&mut out.games, hk, "Games");
    assign_sparse_string(&mut out.overlay, hk, "Overlay");
    assign_sparse_string(&mut out.eco, hk, "Eco");
    assign_sparse_string(&mut out.quiet, hk, "Quiet");
    assign_sparse_string(&mut out.balanced, hk, "Balanced");
    assign_sparse_string(&mut out.performance, hk, "Performance");
    assign_sparse_string(&mut out.turbo, hk, "Turbo");
    assign_sparse_string(&mut out.mode_key, hk, "ModeKey");

    let mut predator = PredatorShortcutKeys::default();
    if let Some(pk) = get_ci_obj(hk, "PredatorKeys") {
        if let Some(v) = get_ci_u64(pk, "Games").and_then(|v| u32::try_from(v).ok()) {
            predator.games = v;
        }
        if let Some(v) = get_ci_u64(pk, "Overlay").and_then(|v| u32::try_from(v).ok()) {
            predator.overlay = v;
        }
        if let Some(v) = get_ci_u64(pk, "Eco").and_then(|v| u32::try_from(v).ok()) {
            predator.eco = v;
        }
        if let Some(v) = get_ci_u64(pk, "Quiet").and_then(|v| u32::try_from(v).ok()) {
            predator.quiet = v;
        }
        if let Some(v) = get_ci_u64(pk, "Balanced").and_then(|v| u32::try_from(v).ok()) {
            predator.balanced = v;
        }
        if let Some(v) = get_ci_u64(pk, "Performance").and_then(|v| u32::try_from(v).ok()) {
            predator.performance = v;
        }
        if let Some(v) = get_ci_u64(pk, "Turbo").and_then(|v| u32::try_from(v).ok()) {
            predator.turbo = v;
        }
    }

    // Legacy v3.4.0.7 PredatorEco..PredatorTurbo permutation migration.
    let legacy = [
        get_ci_u64(hk, "PredatorEco").map_or(Some(1u32), |v| u32::try_from(v).ok()),
        get_ci_u64(hk, "PredatorQuiet").map_or(Some(2u32), |v| u32::try_from(v).ok()),
        get_ci_u64(hk, "PredatorBalanced").map_or(Some(3u32), |v| u32::try_from(v).ok()),
        get_ci_u64(hk, "PredatorPerformance").map_or(Some(4u32), |v| u32::try_from(v).ok()),
        get_ci_u64(hk, "PredatorTurbo").map_or(Some(5u32), |v| u32::try_from(v).ok()),
    ];
    if let [Some(a), Some(b), Some(c), Some(d), Some(e)] = legacy {
        let legacy_vals = [a, b, c, d, e];
        let mut sorted = legacy_vals;
        sorted.sort_unstable();
        if predator.is_default() && sorted == [1, 2, 3, 4, 5] && legacy_vals != [1, 2, 3, 4, 5] {
            predator.eco = 0x30 + legacy_vals[0];
            predator.quiet = 0x30 + legacy_vals[1];
            predator.balanced = 0x30 + legacy_vals[2];
            predator.performance = 0x30 + legacy_vals[3];
            predator.turbo = 0x30 + legacy_vals[4];
        }
    }
    out.predator_keys = predator;

    copy_unknown_fields(
        hk,
        &[
            "Dashboard",
            "Games",
            "Overlay",
            "Eco",
            "Quiet",
            "Balanced",
            "Performance",
            "Turbo",
            "ModeKey",
            "PredatorKeys",
            "PredatorEco",
            "PredatorQuiet",
            "PredatorBalanced",
            "PredatorPerformance",
            "PredatorTurbo",
        ],
        &mut out.extra,
        unknown_count,
    );
    out
}

fn import_v4_mode_tuning(
    obj: &Map<String, Value>,
    unknown_count: &mut usize,
) -> Result<ModeTuningProfile, ConfigError> {
    let mut out = ModeTuningProfile::default();
    if let Some(b) = get_ci_bool(obj, "ApplyCpuLimits") {
        out.apply_cpu_limits = b;
    }
    assign_sparse_override_saturating_u32(&mut out.cpu_pl1_watts, obj, "CpuPl1Watts");
    assign_sparse_override_saturating_u32(&mut out.cpu_pl2_watts, obj, "CpuPl2Watts");
    assign_sparse_override_checked(&mut out.tau_seconds, obj, "CpuTurboTimeLimitSeconds", "Tuning.CpuTurboTimeLimitSeconds", |v| {
        u32::try_from(v).ok()
    })?;
    if let Some(b) = get_ci_bool(obj, "ApplyCpuBoost") {
        out.apply_cpu_boost = b;
    }
    assign_sparse_override_checked(&mut out.cpu_boost_mode, obj, "CpuBoostMode", "Tuning.CpuBoostMode", |v| {
        u8::try_from(v).ok()
    })?;
    if let Some(val) = get_ci(obj, "CpuBoost") {
        out.legacy_cpu_boost = match val {
            Value::Null => SparseField::Null,
            Value::Bool(b) => SparseField::Value(*b),
            _ => SparseField::Absent,
        };
    }
    if let Some(b) = get_ci_bool(obj, "ApplyCpuProcessorPolicy") {
        out.apply_cpu_processor_policy = b;
    }
    assign_sparse_override_checked(
        &mut out.cpu_p_core_max_frequency_mhz,
        obj,
        "CpuPCoreMaxFrequencyMhz",
        "Tuning.CpuPCoreMaxFrequencyMhz",
        |v| u32::try_from(v).ok(),
    )?;
    assign_sparse_override_checked(
        &mut out.cpu_e_core_max_frequency_mhz,
        obj,
        "CpuECoreMaxFrequencyMhz",
        "Tuning.CpuECoreMaxFrequencyMhz",
        |v| u32::try_from(v).ok(),
    )?;
    if let Some(b) = get_ci_bool(obj, "ApplyGpuLimits") {
        out.apply_gpu_limits = b;
    }
    assign_sparse_override_checked(
        &mut out.gpu_power_cap_watts,
        obj,
        "GpuPowerCapWatts",
        "Tuning.GpuPowerCapWatts",
        |v| u32::try_from(v).ok(),
    )?;
    if let Some(val) = get_ci(obj, "GpuNominalPowerWatts") {
        out.gpu_nominal_power_watts = match val {
            Value::Null => SparseField::Null,
            v => match v.as_u64() {
                Some(n) => SparseField::Value(u32::try_from(n).map_err(|_| {
                    validation("Tuning.GpuNominalPowerWatts", "integer exceeds u32 range")
                })?),
                None => SparseField::Absent,
            },
        };
    }
    if let Some(b) = get_ci_bool(obj, "ApplyWindowsPowerMode") {
        out.apply_windows_power_mode = b;
    }
    if let Some(val) = get_ci(obj, "WindowsPowerMode") {
        out.windows_power_mode = match val {
            Value::Null => SparseOverride::ExplicitNull,
            v => {
                let parsed = parse_windows_power_mode(v);
                if parsed == Some(WindowsPowerMode::Unchanged) {
                    out.apply_windows_power_mode = false;
                }
                parsed.map_or(SparseOverride::Inherit, SparseOverride::Value)
            }
        };
    }

    // Legacy CpuBoost -> CpuBoostMode promotion matching C# NormalizeModeTuning.
    if matches!(
        out.cpu_boost_mode,
        SparseOverride::Inherit | SparseOverride::ExplicitNull
    ) && let SparseField::Value(legacy) = out.legacy_cpu_boost
    {
        out.cpu_boost_mode = SparseOverride::Value(u8::from(legacy));
    }

    copy_unknown_fields(
        obj,
        &[
            "ApplyCpuLimits",
            "CpuPl1Watts",
            "CpuPl2Watts",
            "CpuTurboTimeLimitSeconds",
            "ApplyCpuBoost",
            "CpuBoostMode",
            "CpuBoost",
            "ApplyCpuProcessorPolicy",
            "CpuPCoreMaxFrequencyMhz",
            "CpuECoreMaxFrequencyMhz",
            "ApplyGpuLimits",
            "GpuPowerCapWatts",
            "GpuNominalPowerWatts",
            "ApplyWindowsPowerMode",
            "WindowsPowerMode",
        ],
        &mut out.extra,
        unknown_count,
    );
    Ok(out)
}

fn import_v4_factory_mode(
    obj: &Map<String, Value>,
    unknown_count: &mut usize,
) -> Result<FactoryModeRecord, ConfigError> {
    let mut rec = FactoryModeRecord {
        apply_cpu_limits: get_ci_bool(obj, "ApplyCpuLimits").unwrap_or(false),
        cpu_pl1_watts: checked_u32_ci(obj, "CpuPl1Watts", "Calibration.FactoryDefaults.CpuPl1Watts")?,
        cpu_pl2_watts: checked_u32_ci(obj, "CpuPl2Watts", "Calibration.FactoryDefaults.CpuPl2Watts")?,
        tau_seconds: checked_u32_ci(obj, "CpuTurboTimeLimitSeconds", "Calibration.FactoryDefaults.TauSeconds")?,
        cpu_boost_mode: checked_u8_ci(obj, "CpuBoostMode", "Calibration.FactoryDefaults.CpuBoostMode")?,
        legacy_cpu_boost: get_ci_bool(obj, "CpuBoost"),
        gpu_nominal_power_watts: checked_u32_ci(obj, "GpuNominalPowerWatts", "Calibration.FactoryDefaults.GpuNominalPowerWatts")?,
        gpu_power_cap_watts: checked_u32_ci(obj, "GpuPowerCapWatts", "Calibration.FactoryDefaults.GpuPowerCapWatts")?,
        apply_windows_power_mode: get_ci_bool(obj, "ApplyWindowsPowerMode").unwrap_or(true),
        windows_power_mode: get_ci(obj, "WindowsPowerMode").and_then(parse_windows_power_mode),
        apply_cpu_boost: get_ci_bool(obj, "ApplyCpuBoost"),
        apply_cpu_processor_policy: get_ci_bool(obj, "ApplyCpuProcessorPolicy"),
        cpu_p_core_max_frequency_mhz: checked_u32_ci(obj, "CpuPCoreMaxFrequencyMhz", "Calibration.FactoryDefaults.CpuPCoreMaxFrequencyMhz")?,
        cpu_e_core_max_frequency_mhz: checked_u32_ci(obj, "CpuECoreMaxFrequencyMhz", "Calibration.FactoryDefaults.CpuECoreMaxFrequencyMhz")?,
        apply_gpu_limits: get_ci_bool(obj, "ApplyGpuLimits"),
        extra: Map::new(),
    };
    if rec.cpu_boost_mode.is_none()
        && let Some(b) = rec.legacy_cpu_boost
    {
        rec.cpu_boost_mode = Some(u8::from(b));
    }
    copy_unknown_fields(
        obj,
        &[
            "ApplyCpuLimits",
            "CpuPl1Watts",
            "CpuPl2Watts",
            "CpuTurboTimeLimitSeconds",
            "CpuBoostMode",
            "CpuBoost",
            "GpuNominalPowerWatts",
            "GpuPowerCapWatts",
            "ApplyWindowsPowerMode",
            "WindowsPowerMode",
            "ApplyCpuBoost",
            "ApplyCpuProcessorPolicy",
            "CpuPCoreMaxFrequencyMhz",
            "CpuECoreMaxFrequencyMhz",
            "ApplyGpuLimits",
        ],
        &mut rec.extra,
        unknown_count,
    );
    Ok(rec)
}

fn import_v4_mode_fan(
    mode_name: &str,
    obj: &Map<String, Value>,
    warnings: &mut Vec<String>,
    unknown_count: &mut usize,
) -> Result<ModeFanProfile, ConfigError> {
    let mut fan = ModeFanProfile::default();
    if let Some(m) = get_ci_u64(obj, "ControlMode") {
        fan.control_mode = match m {
            1 => FanControlMode::Max,
            2 => FanControlMode::Custom,
            _ => FanControlMode::Auto,
        };
    }
    assign_sparse_override_checked(
        &mut fan.wmi_cpu_boost_percent,
        obj,
        "WmiCpuBoostPercent",
        "Fans.WmiCpuBoostPercent",
        |v| u32::try_from(v).ok(),
    )?;
    assign_sparse_override_checked(
        &mut fan.wmi_gpu_boost_percent,
        obj,
        "WmiGpuBoostPercent",
        "Fans.WmiGpuBoostPercent",
        |v| u32::try_from(v).ok(),
    )?;

    if let Some(arr) = get_ci(obj, "SoftwareCoolingPoints").and_then(Value::as_array) {
        let mut pts = Vec::with_capacity(arr.len());
        let mut valid = !arr.is_empty();
        for item in arr {
            let Some(p) = item.as_object() else {
                valid = false;
                break;
            };
            let Some(cpu_t) = get_ci_u64(p, "CpuTempC").and_then(|v| u16::try_from(v).ok()) else {
                valid = false;
                break;
            };
            let Some(gpu_t) = get_ci_u64(p, "GpuTempC").and_then(|v| u16::try_from(v).ok()) else {
                valid = false;
                break;
            };
            let cool = match get_ci_u64(p, "CoolingPercent") {
                Some(v) => match u16::try_from(v) {
                    Ok(c) => c,
                    Err(_) => {
                        valid = false;
                        break;
                    }
                },
                None => 0,
            };
            let gpu_cool = match get_ci_u64(p, "GpuCoolingPercent") {
                Some(v) => match u16::try_from(v) {
                    Ok(c) => Some(c),
                    Err(_) => {
                        valid = false;
                        break;
                    }
                },
                None => None,
            };
            let cpu_rpm = match get_ci_u64(p, "CpuTargetRpm") {
                Some(v) => match u16::try_from(v) {
                    Ok(r) => Some(r),
                    Err(_) => {
                        valid = false;
                        break;
                    }
                },
                None => None,
            };
            let gpu_rpm = match get_ci_u64(p, "GpuTargetRpm") {
                Some(v) => match u16::try_from(v) {
                    Ok(r) => Some(r),
                    Err(_) => {
                        valid = false;
                        break;
                    }
                },
                None => None,
            };
            pts.push(V4SoftwareCoolingPoint {
                cpu_temp_c: cpu_t,
                gpu_temp_c: gpu_t,
                cooling_percent: cool,
                gpu_cooling_percent: gpu_cool,
                cpu_target_rpm: cpu_rpm,
                gpu_target_rpm: gpu_rpm,
            });
        }
        if valid {
            match pack_software_curve(&pts) {
                Ok(table) if validate_compact_fan_curve(&table).is_ok() => {
                    fan.software_curve = Some(table);
                }
                _ => {
                    warnings.push(format!(
                        "Fans.{mode_name}.SoftwareCoolingPoints was invalid and omitted."
                    ));
                }
            }
        } else {
            warnings.push(format!(
                "Fans.{mode_name}.SoftwareCoolingPoints was invalid and omitted."
            ));
        }
    }

    if let Some(arr) = get_ci(obj, "UnifiedNativePoints").and_then(Value::as_array) {
        let mut rows = Vec::with_capacity(arr.len());
        for item in arr {
            if let Some(p) = item.as_object() {
                let temp = get_ci_i64(p, "TempC")
                    .and_then(|v| i32::try_from(v).ok())
                    .unwrap_or(0)
                    .clamp(1, i32::from(DISABLED_TRIP_CELSIUS) - 1);
                let boost = get_ci_i64(p, "BoostPercent")
                    .and_then(|v| i32::try_from(v).ok())
                    .unwrap_or(0)
                    .clamp(0, 100);
                let rpm = get_ci_i64(p, "TargetRpm")
                    .map_or(-1, |v| v.clamp(0, i64::from(u16::MAX)) as i32);
                rows.push([temp, boost, rpm]);
            }
        }
        if !rows.is_empty() {
            fan.unified_native_points = Some(CompactFanPointTable {
                columns: [
                    "TempC".to_owned(),
                    "BoostPct".to_owned(),
                    "TargetRpm".to_owned(),
                ],
                rows,
            });
        }
    }

    if let Some(v) = get_ci_u64(obj, "NativeLeadInPercent") {
        fan.native_lead_in_percent = u32::try_from(v).unwrap_or(100).min(100);
    }
    if let Some(v) = get_ci_u64(obj, "NativeHysteresisCelsius") {
        fan.native_hysteresis_celsius =
            u32::try_from(v).unwrap_or(MAX_HYSTERESIS_CELSIUS).min(MAX_HYSTERESIS_CELSIUS);
    }
    if let Some(v) = get_ci_u64(obj, "NativeTransitionCounter") {
        fan.native_transition_counter = u32::try_from(v).unwrap_or(0xFF).min(0xFF);
    }
    if let Some(b) = get_ci_bool(obj, "NativeFilterEnabled") {
        fan.native_filter_enabled = b;
    }

    let cpu_ceil = checked_u32_ci(
        obj,
        "NativeCustomCpuCeilingRpm",
        "Fans.NativeCustomCpuCeilingRpm",
    )?;
    let gpu_ceil = checked_u32_ci(
        obj,
        "NativeCustomGpuCeilingRpm",
        "Fans.NativeCustomGpuCeilingRpm",
    )?;

    if let Some(arr) = get_ci(obj, "NativeStages").and_then(Value::as_array) {
        let mut stages = Vec::with_capacity(arr.len());
        for item in arr {
            if let Some(s) = item.as_object() {
                stages.push(V4NativeEcStage {
                    cpu_rise_c: checked_i32_ci(s, "CpuRiseC", "Fans.NativeStages.CpuRiseC")?
                        .unwrap_or(0),
                    cpu_fall_c: checked_i32_ci(s, "CpuFallC", "Fans.NativeStages.CpuFallC")?
                        .unwrap_or(0),
                    gpu_rise_c: checked_i32_ci(s, "GpuRiseC", "Fans.NativeStages.GpuRiseC")?
                        .unwrap_or(0),
                    gpu_fall_c: checked_i32_ci(s, "GpuFallC", "Fans.NativeStages.GpuFallC")?
                        .unwrap_or(0),
                    cpu_target_rpm: checked_i32_ci(
                        s,
                        "CpuTargetRpm",
                        "Fans.NativeStages.CpuTargetRpm",
                    )?
                    .unwrap_or(0),
                    gpu_target_rpm: checked_i32_ci(
                        s,
                        "GpuTargetRpm",
                        "Fans.NativeStages.GpuTargetRpm",
                    )?
                    .unwrap_or(0),
                    transition_counter: checked_i32_ci(
                        s,
                        "TransitionCounter",
                        "Fans.NativeStages.TransitionCounter",
                    )?
                    .unwrap_or(3),
                    filter_enabled: get_ci_bool(s, "FilterEnabled").unwrap_or(true),
                });
            }
        }
        if !stages.is_empty() {
            fan.native_stages = Some(pack_native_stages(&stages, cpu_ceil, gpu_ceil));
        } else if cpu_ceil.is_some() || gpu_ceil.is_some() {
            fan.native_stages = Some(pack_native_stages(&[], cpu_ceil, gpu_ceil));
        }
    } else if cpu_ceil.is_some() || gpu_ceil.is_some() {
        fan.native_stages = Some(pack_native_stages(&[], cpu_ceil, gpu_ceil));
    }

    // Match C# FanCurveProfile.Load: clamp transition counter to 1..=0xFF when native tables exist.
    if fan.unified_native_points.is_some()
        || fan
            .native_stages
            .as_ref()
            .is_some_and(|t| !t.rows.is_empty())
    {
        fan.native_transition_counter = fan.native_transition_counter.clamp(1, 0xFF);
    }

    copy_unknown_fields(
        obj,
        &[
            "ControlMode",
            "WmiCpuBoostPercent",
            "WmiGpuBoostPercent",
            "SoftwareCoolingPoints",
            "UnifiedNativePoints",
            "NativeLeadInPercent",
            "NativeHysteresisCelsius",
            "NativeTransitionCounter",
            "NativeFilterEnabled",
            "NativeStages",
            "NativeCustomCpuCeilingRpm",
            "NativeCustomGpuCeilingRpm",
        ],
        &mut fan.extra,
        unknown_count,
    );
    Ok(fan)
}

fn import_v4_lighting(
    obj: &Map<String, Value>,
    warnings: &mut Vec<String>,
    unknown_count: &mut usize,
) -> Result<LightingSection, ConfigError> {
    let mut out = LightingSection::default();
    if let Some(b) = checked_u32_ci(obj, "ModeBrightness", "Lighting.ModeBrightness")? {
        out.mode_brightness = b;
    }

    // Merge global PowerModeColors deterministically (global -> Keyboard -> Devices sorted by ID).
    let mut merged_colors = BTreeMap::<String, String>::new();
    if let Some(pmc) = get_ci_obj(obj, "PowerModeColors") {
        merge_power_mode_colors(&mut merged_colors, pmc);
    }

    if let Some(kb) = get_ci_obj(obj, "Keyboard") {
        if let Some(pmc) = get_ci_obj(kb, "PowerModeColors") {
            merge_power_mode_colors(&mut merged_colors, pmc);
        }
        match serde_json::from_value::<KeyboardLightingConfig>(Value::Object(kb.clone())) {
            Ok(parsed) => {
                out.keyboard = parsed;
                out.keyboard.extra.remove("PowerModeColors");
            }
            Err(err) => {
                warnings.push(format!(
                    "Could not import Lighting.Keyboard ({err}); preserved raw JSON."
                ));
                out.extra
                    .insert("_v4RawKeyboard".to_owned(), Value::Object(kb.clone()));
            }
        }
    }
    if let Some(cover) = get_ci_obj(obj, "Cover") {
        match serde_json::from_value::<CoverLightingConfig>(Value::Object(cover.clone())) {
            Ok(parsed) => {
                out.cover = parsed;
            }
            Err(err) => {
                warnings.push(format!(
                    "Could not import Lighting.Cover ({err}); preserved raw JSON."
                ));
                out.extra
                    .insert("_v4RawCover".to_owned(), Value::Object(cover.clone()));
            }
        }
    }
    if let Some(devs) = get_ci_obj(obj, "Devices") {
        let mut keys: Vec<&String> = devs.keys().collect();
        keys.sort();
        for key in keys {
            if let Some(dev_obj) = devs[key].as_object() {
                if let Some(pmc) = get_ci_obj(dev_obj, "PowerModeColors") {
                    merge_power_mode_colors(&mut merged_colors, pmc);
                }
                match serde_json::from_value::<DeviceLightingConfig>(Value::Object(dev_obj.clone()))
                {
                    Ok(mut parsed) => {
                        parsed.extra.remove("PowerModeColors");
                        out.devices.insert(key.clone(), parsed);
                    }
                    Err(err) => {
                        warnings.push(format!(
                            "Could not import Lighting.Devices.{key} ({err}); preserved raw JSON."
                        ));
                        out.extra.insert(
                            format!("_v4RawDevice_{key}"),
                            Value::Object(dev_obj.clone()),
                        );
                    }
                }
            }
        }
    }
    out.power_mode_colors = only_custom_mode_colors(&merged_colors);

    copy_unknown_fields(
        obj,
        &[
            "ModeBrightness",
            "PowerModeColors",
            "Keyboard",
            "Cover",
            "Devices",
        ],
        &mut out.extra,
        unknown_count,
    );
    Ok(out)
}

fn import_v4_overlay(
    obj: &Map<String, Value>,
    warnings: &mut Vec<String>,
    unknown_count: &mut usize,
) -> Result<OverlayPreferences, ConfigError> {
    let mut out = OverlayPreferences::default();
    if let Some(t) = get_ci(obj, "Theme") {
        out.theme = parse_overlay_theme(t, warnings);
    }
    if let Some(b) = get_ci_bool(obj, "Enabled") {
        out.enabled = b;
    }
    if let Some(b) = get_ci_bool(obj, "ShowFps") {
        out.show_fps = b;
    }
    if let Some(v) = checked_u32_ci(obj, "ScalePercent", "Overlay.ScalePercent")? {
        out.scale_percent = v;
    }
    if let Some(v) = checked_u32_ci(
        obj,
        "BackgroundOpacityPercent",
        "Overlay.BackgroundOpacityPercent",
    )? {
        out.background_opacity_percent = v;
    }
    if let Some(v) = checked_u32_ci(obj, "TextOpacityPercent", "Overlay.TextOpacityPercent")? {
        out.text_opacity_percent = v;
    }
    if let Some(s) = get_ci_str(obj, "BackgroundColorHex") {
        out.background_color_hex = s.to_owned();
    }
    if let Some(s) = get_ci_str(obj, "CpuTextColorHex") {
        out.cpu_text_color_hex = s.to_owned();
    }
    if let Some(s) = get_ci_str(obj, "GpuTextColorHex") {
        out.gpu_text_color_hex = s.to_owned();
    }
    if let Some(v) = checked_u32_ci(obj, "CornerRadiusPixels", "Overlay.CornerRadiusPixels")? {
        out.corner_radius_pixels = v;
    }
    if let Some(b) = get_ci_bool(obj, "ShowBackgroundShading") {
        out.show_background_shading = b;
    }
    if let Some(s) = get_ci_str(obj, "PositionHorizontal") {
        out.position_horizontal = s.to_owned();
    }
    if let Some(s) = get_ci_str(obj, "PositionVertical") {
        out.position_vertical = s.to_owned();
    }
    if let Some(v) = checked_i32_ci(obj, "Anchor", "Overlay.Anchor")? {
        out.anchor = v;
    }
    if let Some(v) = checked_i32_ci(obj, "OffsetX", "Overlay.OffsetX")? {
        out.offset_x = v;
    }
    if let Some(v) = checked_i32_ci(obj, "OffsetY", "Overlay.OffsetY")? {
        out.offset_y = v;
    }
    if let Some(v) = get_ci(obj, "Orientation") {
        out.orientation = match v {
            Value::Number(n) if n.as_u64() == Some(1) => OverlayOrientation::Vertical,
            Value::String(s) if s.eq_ignore_ascii_case("Vertical") => OverlayOrientation::Vertical,
            _ => OverlayOrientation::Horizontal,
        };
    }
    if let Some(v) = checked_u32_ci(obj, "Columns", "Overlay.Columns")? {
        out.columns = v;
    }
    if let Some(v) = checked_u32_ci(obj, "Rows", "Overlay.Rows")? {
        out.rows = v;
    }
    if let Some(b) = get_ci_bool(obj, "ShowHeaders") {
        out.show_headers = b;
    }
    if let Some(b) = get_ci_bool(obj, "ShowLabels") {
        out.show_labels = b;
    }
    if let Some(b) = get_ci_bool(obj, "ShowCpuMetrics") {
        out.show_cpu_metrics = b;
    }
    if let Some(b) = get_ci_bool(obj, "ShowGpuMetrics") {
        out.show_gpu_metrics = b;
    }
    if let Some(v) = checked_u32_ci(obj, "EntryGapPixels", "Overlay.EntryGapPixels")? {
        out.entry_gap_pixels = v;
    }
    if let Some(arr) = get_ci(obj, "Slots").and_then(Value::as_array) {
        let mut slots = Vec::with_capacity(arr.len());
        for s in arr.iter().filter_map(Value::as_object) {
            slots.push(OverlaySlot {
                row: checked_i32_ci(s, "Row", "Overlay.Slots.Row")?,
                column: checked_i32_ci(s, "Column", "Overlay.Slots.Column")?,
                cpu_metric: get_ci_str(s, "CpuMetric").unwrap_or("None").to_owned(),
                gpu_metric: get_ci_str(s, "GpuMetric").unwrap_or("None").to_owned(),
                show_graph: get_ci_bool(s, "ShowGraph").unwrap_or(false),
            });
        }
        out.slots = slots;
    }

    copy_unknown_fields(
        obj,
        &[
            "Theme",
            "Enabled",
            "ShowFps",
            "ScalePercent",
            "BackgroundOpacityPercent",
            "TextOpacityPercent",
            "BackgroundColorHex",
            "CpuTextColorHex",
            "GpuTextColorHex",
            "CornerRadiusPixels",
            "ShowBackgroundShading",
            "PositionHorizontal",
            "PositionVertical",
            "Anchor",
            "OffsetX",
            "OffsetY",
            "Orientation",
            "Columns",
            "Rows",
            "ShowHeaders",
            "ShowLabels",
            "ShowCpuMetrics",
            "ShowGpuMetrics",
            "EntryGapPixels",
            "Slots",
        ],
        &mut out.extra,
        unknown_count,
    );
    Ok(out)
}

fn import_v4_games(
    obj: &Map<String, Value>,
    warnings: &mut Vec<String>,
    unknown_count: &mut usize,
) -> Result<GamesSection, ConfigError> {
    let mut out = GamesSection::default();
    if let Some(b) = get_ci_bool(obj, "Enabled") {
        out.enabled = b;
    }
    if let Some(b) = get_ci_bool(obj, "ShowPerformanceModeControl") {
        out.show_performance_mode_control = b;
    }
    if let Some(b) = get_ci_bool(obj, "ShowCpuBoostControl") {
        out.show_cpu_boost_control = b;
    }
    if let Some(b) = get_ci_bool(obj, "ShowCpuPowerLimitControl") {
        out.show_cpu_power_limit_control = b;
    }
    if let Some(b) = get_ci_bool(obj, "ShowGpuPowerLimitControl") {
        out.show_gpu_power_limit_control = b;
    }
    if let Some(arr) = get_ci(obj, "ScanDirectories").and_then(Value::as_array) {
        out.scan_directories = arr
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect();
    }
    if let Some(b) = get_ci_bool(obj, "ArtworkCacheEnabled") {
        out.artwork_cache_enabled = b;
    }
    if let Some(p) = get_ci_str(obj, "SteamGridDbApiKeyProtected")
        && !p.trim().is_empty()
    {
        out.steam_grid_db_api_key_protected = Some(p.trim().to_owned());
    }
    // Capture legacy plaintext key strictly in memory (sealed via DPAPI on file load; never persisted).
    if let Some(plain) = get_ci_str(obj, "SteamGridDbApiKey")
        && !plain.trim().is_empty()
    {
        out.steam_grid_db_api_key_runtime = Some(SecretString::new(plain.trim().to_owned()));
        warnings.push(
            "Detected legacy plaintext Games.SteamGridDbApiKey; it will never be written back unencrypted."
                .to_owned(),
        );
    }
    if let Some(arr) = get_ci(obj, "Profiles").and_then(Value::as_array) {
        for item in arr {
            if let Some(p) = item.as_object() {
                out.profiles.push(import_v4_game_profile(p, unknown_count)?);
            }
        }
    }

    copy_unknown_fields(
        obj,
        &[
            "Enabled",
            "ShowPerformanceModeControl",
            "ShowCpuBoostControl",
            "ShowCpuPowerLimitControl",
            "ShowGpuPowerLimitControl",
            "ScanDirectories",
            "ArtworkCacheEnabled",
            "SteamGridDbApiKey",
            "SteamGridDbApiKeyProtected",
            "Profiles",
        ],
        &mut out.extra,
        unknown_count,
    );
    Ok(out)
}

fn import_v4_game_profile(
    obj: &Map<String, Value>,
    unknown_count: &mut usize,
) -> Result<GameProfile, ConfigError> {
    let mut profile = GameProfile {
        id: get_ci_str(obj, "Id").unwrap_or("").to_owned(),
        executable_path: get_ci_str(obj, "ExecutablePath").unwrap_or("").to_owned(),
        display_name: get_ci_str(obj, "DisplayName").unwrap_or("").to_owned(),
        power_mode: checked_u8_ci(obj, "PowerMode", "Games.Profiles.PowerMode")?.unwrap_or(5),
        enabled: get_ci_bool(obj, "Enabled").unwrap_or(true),
        is_favorite: get_ci_bool(obj, "IsFavorite").unwrap_or(false),
        date_added_utc: get_ci_str(obj, "DateAddedUtc").map(ToOwned::to_owned),
        last_played_utc: get_ci_str(obj, "LastPlayedUtc").map(ToOwned::to_owned),
        apply_windows_power_mode: get_ci_bool(obj, "ApplyWindowsPowerMode").unwrap_or(false),
        windows_power_mode: get_ci(obj, "WindowsPowerMode").and_then(parse_windows_power_mode),
        apply_fan_override: get_ci_bool(obj, "ApplyFanOverride").unwrap_or(false),
        fan_mode: match get_ci_u64(obj, "FanMode") {
            Some(1) => FanControlMode::Max,
            Some(2) => FanControlMode::Custom,
            _ => FanControlMode::Auto,
        },
        apply_cpu_limits: get_ci_bool(obj, "ApplyCpuLimits").unwrap_or(false),
        cpu_pl1_watts: get_ci_u64(obj, "CpuPl1Watts").map(|v| u32::try_from(v).unwrap_or(u32::MAX)),
        cpu_pl2_watts: get_ci_u64(obj, "CpuPl2Watts").map(|v| u32::try_from(v).unwrap_or(u32::MAX)),
        tau_seconds: checked_u32_ci(obj, "TauSeconds", "Games.Profiles.TauSeconds")?,
        apply_gpu_limits: get_ci_bool(obj, "ApplyGpuLimits").unwrap_or(false),
        gpu_power_cap_watts: checked_u32_ci(
            obj,
            "GpuPowerCapWatts",
            "Games.Profiles.GpuPowerCapWatts",
        )?,
        apply_cpu_boost: get_ci_bool(obj, "ApplyCpuBoost").unwrap_or(false),
        cpu_boost_mode: checked_u8_ci(obj, "CpuBoostMode", "Games.Profiles.CpuBoostMode")?,
        apply_cpu_processor_policy: get_ci_bool(obj, "ApplyCpuProcessorPolicy").unwrap_or(false),
        cpu_p_core_max_frequency_mhz: checked_u32_ci(
            obj,
            "CpuPCoreMaxFrequencyMhz",
            "Games.Profiles.FrequencyMhz",
        )?,
        cpu_e_core_max_frequency_mhz: checked_u32_ci(
            obj,
            "CpuECoreMaxFrequencyMhz",
            "Games.Profiles.FrequencyMhz",
        )?,
        runtime_executables: get_ci(obj, "RuntimeExecutables")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        launch_target: get_ci_str(obj, "LaunchTarget").map(ToOwned::to_owned),
        launch_arguments: get_ci_str(obj, "LaunchArguments").map(ToOwned::to_owned),
        working_directory: get_ci_str(obj, "WorkingDirectory").map(ToOwned::to_owned),
        run_as_administrator: get_ci_bool(obj, "RunAsAdministrator").unwrap_or(false),
        steam_app_id: checked_i32_ci(obj, "SteamAppId", "Games.Profiles.SteamAppId")?,
        store: get_ci(obj, "Store").and_then(parse_store_platform),
        store_id: get_ci_str(obj, "StoreId").map(ToOwned::to_owned),
        install_directory: get_ci_str(obj, "InstallDirectory").map(ToOwned::to_owned),
        custom_artwork_path: get_ci_str(obj, "CustomArtworkPath").map(ToOwned::to_owned),
        cached_artwork_path: get_ci_str(obj, "CachedArtworkPath").map(ToOwned::to_owned),
        cached_landscape_artwork_path: get_ci_str(obj, "CachedLandscapeArtworkPath")
            .map(ToOwned::to_owned),
        extra: Map::new(),
    };
    copy_unknown_fields(
        obj,
        &[
            "Id",
            "ExecutablePath",
            "DisplayName",
            "PowerMode",
            "Enabled",
            "IsFavorite",
            "DateAddedUtc",
            "LastPlayedUtc",
            "ApplyWindowsPowerMode",
            "WindowsPowerMode",
            "ApplyFanOverride",
            "FanMode",
            "ApplyCpuLimits",
            "CpuPl1Watts",
            "CpuPl2Watts",
            "TauSeconds",
            "ApplyGpuLimits",
            "GpuPowerCapWatts",
            "ApplyCpuBoost",
            "CpuBoostMode",
            "ApplyCpuProcessorPolicy",
            "CpuPCoreMaxFrequencyMhz",
            "CpuECoreMaxFrequencyMhz",
            "RuntimeExecutables",
            "LaunchTarget",
            "LaunchArguments",
            "WorkingDirectory",
            "RunAsAdministrator",
            "SteamAppId",
            "Store",
            "StoreId",
            "InstallDirectory",
            "CustomArtworkPath",
            "CachedArtworkPath",
            "CachedLandscapeArtworkPath",
        ],
        &mut profile.extra,
        unknown_count,
    );
    Ok(profile)
}

// ---------------------------------------------------------------------------
// SchemaVersion 4 rollback exporter
// ---------------------------------------------------------------------------

impl PreySenseConfigV5 {
    fn to_v4_value(&self) -> Result<Value, ConfigError> {
        let mut root = Map::new();
        root.insert(
            "SchemaVersion".to_owned(),
            Value::from(LEGACY_CONFIG_SCHEMA_VERSION),
        );

        // General (includes Hotkeys in v4)
        let mut general_obj = Map::new();
        general_obj.insert(
            "Language".to_owned(),
            Value::from(self.general.language.clone()),
        );
        general_obj.insert(
            "TemperatureUnit".to_owned(),
            Value::from(u8::from(matches!(
                self.general.temperature_unit,
                TemperatureUnit::Fahrenheit
            ))),
        );
        general_obj.insert(
            "Theme".to_owned(),
            Value::from(format!("{:?}", self.general.theme)),
        );
        general_obj.insert(
            "AccentMode".to_owned(),
            Value::from(match self.general.accent_mode {
                AccentColorMode::ThemeDefault => 0,
                AccentColorMode::Windows => 1,
                AccentColorMode::Custom => 2,
            }),
        );
        general_obj.insert(
            "CustomAccentColor".to_owned(),
            Value::from(self.general.custom_accent_color.clone()),
        );
        general_obj.insert(
            "CustomTheme".to_owned(),
            match &self.general.custom_theme {
                Some(p) => serde_json::to_value(p)?,
                None => Value::Null,
            },
        );
        general_obj.insert("Hotkeys".to_owned(), export_v4_hotkeys(&self.hotkeys));
        general_obj.insert(
            "ModeKeyBehavior".to_owned(),
            Value::from(self.general.mode_key_behavior as u8),
        );
        general_obj.insert(
            "UpdateCheckFrequency".to_owned(),
            Value::from(format!("{:?}", self.general.update_check_frequency)),
        );
        general_obj.insert(
            "HardwareTuningEnabled".to_owned(),
            Value::from(self.general.hardware_tuning_enabled),
        );
        general_obj.insert(
            "DebugLogging".to_owned(),
            Value::from(self.general.debug_logging),
        );
        general_obj.insert(
            "LastUpdateCheckUtc".to_owned(),
            sparse_string_to_json(&self.general.last_update_check_utc),
        );
        general_obj.insert(
            "LastUpdateCheckVersion".to_owned(),
            sparse_string_to_json(&self.general.last_update_check_version),
        );
        general_obj.insert(
            "SkippedUpdateVersion".to_owned(),
            sparse_string_to_json(&self.general.skipped_update_version),
        );
        merge_v4_extra(&mut general_obj, &self.general.extra, &["ReducedMotion", "Hotkeys"]);
        root.insert("General".to_owned(), Value::Object(general_obj));

        // Display
        let mut disp = Map::new();
        disp.insert(
            "AutoRefreshRate".to_owned(),
            Value::from(self.display.auto_refresh_rate),
        );
        disp.insert(
            "LcdOverdriveSupported".to_owned(),
            match self.display.lcd_overdrive_supported {
                SparseField::Value(b) => Value::from(b),
                SparseField::Absent | SparseField::Null => Value::Null,
            },
        );
        disp.insert(
            "LcdOverdriveEnabled".to_owned(),
            Value::from(self.display.lcd_overdrive_enabled),
        );
        merge_extra(&mut disp, &self.display.extra);
        root.insert("Display".to_owned(), Value::Object(disp));

        // Battery
        let mut bat = Map::new();
        bat.insert(
            "UsbPowerOffChargingCutoffPercent".to_owned(),
            Value::from(self.battery.usb_power_off_charging_cutoff_percent),
        );
        bat.insert(
            "ChargeLimitEnabled".to_owned(),
            Value::from(self.battery.charge_limit_enabled),
        );
        bat.insert(
            "LastCalibratedUtc".to_owned(),
            sparse_string_to_json(&self.battery.last_calibrated_utc),
        );
        bat.insert(
            "CalibrationInProgress".to_owned(),
            Value::from(self.battery.calibration_in_progress),
        );
        merge_extra(&mut bat, &self.battery.extra);
        root.insert("Battery".to_owned(), Value::Object(bat));

        // Session
        let mut sess = Map::new();
        sess.insert(
            "ActivePowerMode".to_owned(),
            Value::from(self.session.active_power_mode),
        );
        sess.insert(
            "AcPowerMode".to_owned(),
            Value::from(self.session.ac_power_mode),
        );
        sess.insert(
            "BatteryPowerMode".to_owned(),
            Value::from(self.session.battery_power_mode),
        );
        sess.insert(
            "GpuModePreference".to_owned(),
            Value::from(self.session.gpu_mode_preference),
        );
        merge_v4_extra(&mut sess, &self.session.extra, &["_v4RawProcessorPolicySnapshot", "_v4RawIntelEpoOverride"]);
        root.insert("Session".to_owned(), Value::Object(sess));

        // Tuning (merges Profiles.*.tuning + Calibration + Session OS snapshots)
        let mut tuning = Map::new();
        for mode_name in CANONICAL_MODE_ORDER {
            tuning.insert(
                mode_name.to_owned(),
                export_v4_mode_tuning(&self.profiles.mode(mode_name).tuning),
            );
        }
        tuning.insert(
            "GpuBasePowerWatts".to_owned(),
            opt_num_to_json(self.calibration.gpu_base_power_watts),
        );
        tuning.insert(
            "Erm4GpuProfilesSupported".to_owned(),
            match self.calibration.erm4_gpu_profiles_supported {
                Some(b) => Value::from(b),
                None => Value::Null,
            },
        );
        tuning.insert(
            "FactoryStaticCpuPl1Watts".to_owned(),
            opt_num_to_json(self.calibration.factory_static_cpu_pl1_watts),
        );
        tuning.insert(
            "FactoryStaticCpuPl2Watts".to_owned(),
            opt_num_to_json(self.calibration.factory_static_cpu_pl2_watts),
        );
        let mut factory_map = Map::new();
        for mode_name in CANONICAL_MODE_ORDER {
            if let Some(rec) = self.calibration.factory_defaults.get(mode_name) {
                factory_map.insert(mode_name.to_owned(), export_v4_factory_mode(rec));
            }
        }
        for (k, rec) in &self.calibration.factory_defaults {
            if !CANONICAL_MODE_ORDER.contains(&k.as_str()) {
                factory_map.insert(k.clone(), export_v4_factory_mode(rec));
            }
        }
        tuning.insert("FactoryDefaults".to_owned(), Value::Object(factory_map));
        tuning.insert(
            "AdapterPowerLimitWatts".to_owned(),
            match self.profiles.adapter_power_limit_watts {
                SparseField::Value(w) => Value::from(w),
                SparseField::Absent | SparseField::Null => Value::Null,
            },
        );
        tuning.insert(
            "AdapterPowerPresetVersion".to_owned(),
            Value::from(self.profiles.adapter_power_preset_version),
        );
        if let Some(confirmed) = self.profiles.adapter_power_limit_confirmed_watts {
            tuning.insert(
                "AdapterPowerLimitConfirmedWatts".to_owned(),
                Value::from(confirmed),
            );
        }
        if let Some(ref pps) = self.session.processor_policy_snapshot {
            tuning.insert(
                "ProcessorPolicySnapshot".to_owned(),
                serde_json::to_value(pps)?,
            );
        } else if let Some(raw) = self.session.extra.get("_v4RawProcessorPolicySnapshot") {
            tuning.insert("ProcessorPolicySnapshot".to_owned(), raw.clone());
        }
        if let Some(ref epo) = self.session.intel_epo_override {
            tuning.insert("IntelEpoOverride".to_owned(), serde_json::to_value(epo)?);
        } else if let Some(raw) = self.session.extra.get("_v4RawIntelEpoOverride") {
            tuning.insert("IntelEpoOverride".to_owned(), raw.clone());
        }
        if let Some(ref ctl) = self.profiles.cpu_thermal_limit {
            tuning.insert("CpuThermalLimit".to_owned(), serde_json::to_value(ctl)?);
        } else if let Some(raw) = self.profiles.extra.get("_v4RawCpuThermalLimit") {
            tuning.insert("CpuThermalLimit".to_owned(), raw.clone());
        }
        merge_v4_extra(
            &mut tuning,
            &self.profiles.extra,
            &[
                "_v4FansExtra",
                "_v4FansCalibrationExtra",
                "_v4RawCpuThermalLimit",
            ],
        );
        root.insert("Tuning".to_owned(), Value::Object(tuning));

        // Fans
        let mut fans = Map::new();
        fans.insert(
            "CustomMethod".to_owned(),
            Value::from(self.profiles.custom_method as u8),
        );
        if let SparseField::Value(m) = self.profiles.interpolation_mode {
            fans.insert("InterpolationMode".to_owned(), Value::from(m));
        }
        fans.insert(
            "HysteresisCelsius".to_owned(),
            Value::from(self.profiles.hysteresis_celsius),
        );
        fans.insert(
            "SoftwareResponseMode".to_owned(),
            Value::from(self.profiles.software_response_mode as u8),
        );
        if let SparseField::Value(cb) = self.profiles.cool_boost_enabled {
            fans.insert("CoolBoostEnabled".to_owned(), Value::from(cb));
        }
        fans.insert(
            "FirmwareLinkedTargets".to_owned(),
            Value::from(self.profiles.firmware_linked_targets),
        );
        if let Some(ref cal) = self.calibration.fan_max_rpm {
            let mut c = Map::new();
            c.insert(
                "CpuMeasuredMaxRpm".to_owned(),
                opt_num_to_json(cal.cpu_measured_max_rpm),
            );
            c.insert(
                "GpuMeasuredMaxRpm".to_owned(),
                opt_num_to_json(cal.gpu_measured_max_rpm),
            );
            c.insert("Model".to_owned(), opt_str_to_json(&cal.model));
            c.insert("BiosVersion".to_owned(), opt_str_to_json(&cal.bios_version));
            c.insert("EcVersion".to_owned(), opt_str_to_json(&cal.ec_version));
            c.insert(
                "MeasuredAtUtc".to_owned(),
                opt_str_to_json(&cal.measured_at_utc),
            );
            if let Some(Value::Object(cal_extra)) =
                self.profiles.extra.get("_v4FansCalibrationExtra")
            {
                merge_extra(&mut c, cal_extra);
            }
            fans.insert("Calibration".to_owned(), Value::Object(c));
        }
        for mode_name in CANONICAL_MODE_ORDER {
            fans.insert(
                mode_name.to_owned(),
                export_v4_mode_fan(&self.profiles.mode(mode_name).fan)?,
            );
        }
        if let Some(Value::Object(fans_extra)) = self.profiles.extra.get("_v4FansExtra") {
            merge_extra(&mut fans, fans_extra);
        }
        root.insert("Fans".to_owned(), Value::Object(fans));

        // Lighting
        root.insert("Lighting".to_owned(), serde_json::to_value(&self.lighting)?);

        // Overlay
        let mut ov = Map::new();
        ov.insert(
            "Theme".to_owned(),
            Value::from(format!("{:?}", self.overlay.theme)),
        );
        ov.insert("Enabled".to_owned(), Value::from(self.overlay.enabled));
        ov.insert("ShowFps".to_owned(), Value::from(self.overlay.show_fps));
        ov.insert(
            "ScalePercent".to_owned(),
            Value::from(self.overlay.scale_percent),
        );
        ov.insert(
            "BackgroundOpacityPercent".to_owned(),
            Value::from(self.overlay.background_opacity_percent),
        );
        ov.insert(
            "TextOpacityPercent".to_owned(),
            Value::from(self.overlay.text_opacity_percent),
        );
        ov.insert(
            "BackgroundColorHex".to_owned(),
            Value::from(self.overlay.background_color_hex.clone()),
        );
        ov.insert(
            "CpuTextColorHex".to_owned(),
            Value::from(self.overlay.cpu_text_color_hex.clone()),
        );
        ov.insert(
            "GpuTextColorHex".to_owned(),
            Value::from(self.overlay.gpu_text_color_hex.clone()),
        );
        ov.insert(
            "CornerRadiusPixels".to_owned(),
            Value::from(self.overlay.corner_radius_pixels),
        );
        ov.insert(
            "ShowBackgroundShading".to_owned(),
            Value::from(self.overlay.show_background_shading),
        );
        ov.insert(
            "PositionHorizontal".to_owned(),
            Value::from(self.overlay.position_horizontal.clone()),
        );
        ov.insert(
            "PositionVertical".to_owned(),
            Value::from(self.overlay.position_vertical.clone()),
        );
        ov.insert("Anchor".to_owned(), Value::from(self.overlay.anchor));
        ov.insert("OffsetX".to_owned(), Value::from(self.overlay.offset_x));
        ov.insert("OffsetY".to_owned(), Value::from(self.overlay.offset_y));
        ov.insert(
            "Orientation".to_owned(),
            Value::from(format!("{:?}", self.overlay.orientation)),
        );
        ov.insert("Columns".to_owned(), Value::from(self.overlay.columns));
        ov.insert("Rows".to_owned(), Value::from(self.overlay.rows));
        ov.insert(
            "ShowHeaders".to_owned(),
            Value::from(self.overlay.show_headers),
        );
        ov.insert(
            "ShowLabels".to_owned(),
            Value::from(self.overlay.show_labels),
        );
        ov.insert(
            "ShowCpuMetrics".to_owned(),
            Value::from(self.overlay.show_cpu_metrics),
        );
        ov.insert(
            "ShowGpuMetrics".to_owned(),
            Value::from(self.overlay.show_gpu_metrics),
        );
        ov.insert(
            "EntryGapPixels".to_owned(),
            Value::from(self.overlay.entry_gap_pixels),
        );
        let slots: Vec<Value> = self
            .overlay
            .slots
            .iter()
            .map(|s| {
                let mut m = Map::new();
                m.insert("Row".to_owned(), opt_num_to_json(s.row));
                m.insert("Column".to_owned(), opt_num_to_json(s.column));
                m.insert("CpuMetric".to_owned(), Value::from(s.cpu_metric.clone()));
                m.insert("GpuMetric".to_owned(), Value::from(s.gpu_metric.clone()));
                m.insert("ShowGraph".to_owned(), Value::from(s.show_graph));
                Value::Object(m)
            })
            .collect();
        ov.insert("Slots".to_owned(), Value::Array(slots));
        merge_v4_extra(&mut ov, &self.overlay.extra, &["ActivePreset", "PresetOverrides", "CustomPresets"]);
        root.insert("Overlay".to_owned(), Value::Object(ov));

        // Games (NEVER writes plaintext API key)
        let mut games = Map::new();
        games.insert("Enabled".to_owned(), Value::from(self.games.enabled));
        games.insert(
            "ShowPerformanceModeControl".to_owned(),
            Value::from(self.games.show_performance_mode_control),
        );
        games.insert(
            "ShowCpuBoostControl".to_owned(),
            Value::from(self.games.show_cpu_boost_control),
        );
        games.insert(
            "ShowCpuPowerLimitControl".to_owned(),
            Value::from(self.games.show_cpu_power_limit_control),
        );
        games.insert(
            "ShowGpuPowerLimitControl".to_owned(),
            Value::from(self.games.show_gpu_power_limit_control),
        );
        games.insert(
            "ScanDirectories".to_owned(),
            Value::Array(
                self.games
                    .scan_directories
                    .iter()
                    .map(|d| Value::from(d.clone()))
                    .collect(),
            ),
        );
        games.insert(
            "ArtworkCacheEnabled".to_owned(),
            Value::from(self.games.artwork_cache_enabled),
        );
        games.insert("SteamGridDbApiKey".to_owned(), Value::Null);
        games.insert(
            "SteamGridDbApiKeyProtected".to_owned(),
            opt_str_to_json(&self.games.steam_grid_db_api_key_protected),
        );
        let mut profiles_arr = Vec::with_capacity(self.games.profiles.len());
        for p in &self.games.profiles {
            let mut val = serde_json::to_value(p)?;
            if let Some(obj) = val.as_object_mut()
                && let Some(store) = p.store
            {
                obj.insert("Store".to_owned(), Value::from(store as u8));
            }
            if let Some(obj) = val.as_object_mut() {
                obj.insert("FanMode".to_owned(), Value::from(p.fan_mode as u8));
            }
            profiles_arr.push(val);
        }
        games.insert("Profiles".to_owned(), Value::Array(profiles_arr));
        for (k, v) in &self.games.extra {
            if !k.eq_ignore_ascii_case("SteamGridDbApiKey") && !games.contains_key(k) {
                games.insert(k.clone(), v.clone());
            }
        }
        root.insert("Games".to_owned(), Value::Object(games));

        merge_v4_extra(&mut root, &self.extra, &["DiscoveryHints", "Hotkeys", "General", "Overlay"]);
        Ok(Value::Object(root))
    }
}

fn export_v4_hotkeys(hk: &HotkeyPreferences) -> Value {
    let mut m = Map::new();
    m.insert("Dashboard".to_owned(), sparse_string_to_json(&hk.dashboard));
    m.insert("Games".to_owned(), sparse_string_to_json(&hk.games));
    m.insert("Overlay".to_owned(), sparse_string_to_json(&hk.overlay));
    m.insert("Eco".to_owned(), sparse_string_to_json(&hk.eco));
    m.insert("Quiet".to_owned(), sparse_string_to_json(&hk.quiet));
    m.insert("Balanced".to_owned(), sparse_string_to_json(&hk.balanced));
    m.insert(
        "Performance".to_owned(),
        sparse_string_to_json(&hk.performance),
    );
    m.insert("Turbo".to_owned(), sparse_string_to_json(&hk.turbo));
    m.insert("ModeKey".to_owned(), sparse_string_to_json(&hk.mode_key));
    let mut pk = Map::new();
    pk.insert("Games".to_owned(), Value::from(hk.predator_keys.games));
    pk.insert("Overlay".to_owned(), Value::from(hk.predator_keys.overlay));
    pk.insert("Eco".to_owned(), Value::from(hk.predator_keys.eco));
    pk.insert("Quiet".to_owned(), Value::from(hk.predator_keys.quiet));
    pk.insert(
        "Balanced".to_owned(),
        Value::from(hk.predator_keys.balanced),
    );
    pk.insert(
        "Performance".to_owned(),
        Value::from(hk.predator_keys.performance),
    );
    pk.insert("Turbo".to_owned(), Value::from(hk.predator_keys.turbo));
    m.insert("PredatorKeys".to_owned(), Value::Object(pk));
    merge_v4_extra(&mut m, &hk.extra, &["Lighting"]);
    Value::Object(m)
}

fn export_v4_mode_tuning(t: &ModeTuningProfile) -> Value {
    let mut m = Map::new();
    m.insert("ApplyCpuLimits".to_owned(), Value::from(t.apply_cpu_limits));
    m.insert("CpuPl1Watts".to_owned(), override_to_json(t.cpu_pl1_watts));
    m.insert("CpuPl2Watts".to_owned(), override_to_json(t.cpu_pl2_watts));
    m.insert(
        "CpuTurboTimeLimitSeconds".to_owned(),
        override_to_json(t.tau_seconds),
    );
    m.insert(
        "CpuBoostMode".to_owned(),
        override_to_json(t.cpu_boost_mode),
    );
    let legacy_boost = match t.cpu_boost_mode {
        SparseOverride::Value(v) => Value::from(v > 0),
        _ => match t.legacy_cpu_boost {
            SparseField::Value(b) => Value::from(b),
            _ => Value::Null,
        },
    };
    m.insert("CpuBoost".to_owned(), legacy_boost);
    m.insert(
        "GpuNominalPowerWatts".to_owned(),
        match t.gpu_nominal_power_watts {
            SparseField::Value(w) => Value::from(w),
            _ => Value::Null,
        },
    );
    m.insert(
        "WindowsPowerMode".to_owned(),
        match t.windows_power_mode {
            SparseOverride::Value(wpm) => Value::from(format!("{wpm:?}")),
            _ => Value::Null,
        },
    );
    m.insert("ApplyCpuBoost".to_owned(), Value::from(t.apply_cpu_boost));
    m.insert(
        "ApplyCpuProcessorPolicy".to_owned(),
        Value::from(t.apply_cpu_processor_policy),
    );
    m.insert(
        "CpuPCoreMaxFrequencyMhz".to_owned(),
        override_to_json(t.cpu_p_core_max_frequency_mhz),
    );
    m.insert(
        "CpuECoreMaxFrequencyMhz".to_owned(),
        override_to_json(t.cpu_e_core_max_frequency_mhz),
    );
    m.insert("ApplyGpuLimits".to_owned(), Value::from(t.apply_gpu_limits));
    m.insert(
        "ApplyWindowsPowerMode".to_owned(),
        Value::from(t.apply_windows_power_mode),
    );
    m.insert(
        "GpuPowerCapWatts".to_owned(),
        override_to_json(t.gpu_power_cap_watts),
    );
    merge_extra(&mut m, &t.extra);
    Value::Object(m)
}

fn export_v4_factory_mode(f: &FactoryModeRecord) -> Value {
    let mut m = Map::new();
    m.insert("ApplyCpuLimits".to_owned(), Value::from(f.apply_cpu_limits));
    m.insert("CpuPl1Watts".to_owned(), opt_num_to_json(f.cpu_pl1_watts));
    m.insert("CpuPl2Watts".to_owned(), opt_num_to_json(f.cpu_pl2_watts));
    m.insert(
        "CpuTurboTimeLimitSeconds".to_owned(),
        opt_num_to_json(f.tau_seconds),
    );
    m.insert("CpuBoostMode".to_owned(), opt_num_to_json(f.cpu_boost_mode));
    m.insert(
        "CpuBoost".to_owned(),
        match f.cpu_boost_mode {
            Some(v) => Value::from(v > 0),
            None => match f.legacy_cpu_boost {
                Some(b) => Value::from(b),
                None => Value::Null,
            },
        },
    );
    m.insert(
        "GpuNominalPowerWatts".to_owned(),
        opt_num_to_json(f.gpu_nominal_power_watts),
    );
    m.insert(
        "WindowsPowerMode".to_owned(),
        match f.windows_power_mode {
            Some(wpm) => Value::from(format!("{wpm:?}")),
            None => Value::Null,
        },
    );
    m.insert(
        "ApplyWindowsPowerMode".to_owned(),
        Value::from(f.apply_windows_power_mode),
    );
    m.insert(
        "GpuPowerCapWatts".to_owned(),
        opt_num_to_json(f.gpu_power_cap_watts),
    );
    if let Some(b) = f.apply_cpu_boost {
        m.insert("ApplyCpuBoost".to_owned(), Value::from(b));
    }
    if let Some(b) = f.apply_cpu_processor_policy {
        m.insert("ApplyCpuProcessorPolicy".to_owned(), Value::from(b));
    }
    if let Some(mhz) = f.cpu_p_core_max_frequency_mhz {
        m.insert("CpuPCoreMaxFrequencyMhz".to_owned(), Value::from(mhz));
    }
    if let Some(mhz) = f.cpu_e_core_max_frequency_mhz {
        m.insert("CpuECoreMaxFrequencyMhz".to_owned(), Value::from(mhz));
    }
    if let Some(b) = f.apply_gpu_limits {
        m.insert("ApplyGpuLimits".to_owned(), Value::from(b));
    }
    merge_extra(&mut m, &f.extra);
    Value::Object(m)
}

fn export_v4_mode_fan(fan: &ModeFanProfile) -> Result<Value, ConfigError> {
    let mut m = Map::new();
    m.insert(
        "ControlMode".to_owned(),
        Value::from(fan.control_mode as u8),
    );
    m.insert(
        "WmiCpuBoostPercent".to_owned(),
        override_to_json(fan.wmi_cpu_boost_percent),
    );
    m.insert(
        "WmiGpuBoostPercent".to_owned(),
        override_to_json(fan.wmi_gpu_boost_percent),
    );

    if let Some(ref table) = fan.software_curve {
        let pts = unpack_software_curve(table)?;
        let arr: Vec<Value> = pts
            .into_iter()
            .map(|pt| {
                let mut pm = Map::new();
                pm.insert("CpuTempC".to_owned(), Value::from(pt.cpu_temp_c));
                pm.insert("GpuTempC".to_owned(), Value::from(pt.gpu_temp_c));
                pm.insert("CoolingPercent".to_owned(), Value::from(pt.cooling_percent));
                if let Some(gp) = pt.gpu_cooling_percent {
                    pm.insert("GpuCoolingPercent".to_owned(), Value::from(gp));
                }
                pm.insert(
                    "CpuTargetRpm".to_owned(),
                    opt_num_to_json(pt.cpu_target_rpm),
                );
                pm.insert(
                    "GpuTargetRpm".to_owned(),
                    opt_num_to_json(pt.gpu_target_rpm),
                );
                Value::Object(pm)
            })
            .collect();
        m.insert("SoftwareCoolingPoints".to_owned(), Value::Array(arr));
    }

    if let Some(ref table) = fan.unified_native_points {
        let arr: Vec<Value> = table
            .rows
            .iter()
            .map(|r| {
                let mut pm = Map::new();
                pm.insert("TempC".to_owned(), Value::from(r[0]));
                pm.insert("BoostPercent".to_owned(), Value::from(r[1]));
                if r[2] >= 0 {
                    pm.insert("TargetRpm".to_owned(), Value::from(r[2]));
                }
                Value::Object(pm)
            })
            .collect();
        m.insert("UnifiedNativePoints".to_owned(), Value::Array(arr));
    }

    m.insert(
        "NativeLeadInPercent".to_owned(),
        Value::from(fan.native_lead_in_percent),
    );
    m.insert(
        "NativeHysteresisCelsius".to_owned(),
        Value::from(fan.native_hysteresis_celsius),
    );
    m.insert(
        "NativeTransitionCounter".to_owned(),
        Value::from(fan.native_transition_counter),
    );
    m.insert(
        "NativeFilterEnabled".to_owned(),
        Value::from(fan.native_filter_enabled),
    );

    if let Some(ref table) = fan.native_stages {
        let unpacked = unpack_native_stages(table)?;
        let stages = unpacked.stages;
        let cpu_ceil = unpacked.cpu_ceiling_rpm;
        let gpu_ceil = unpacked.gpu_ceiling_rpm;
        if !stages.is_empty() {
            let arr: Vec<Value> = stages
                .into_iter()
                .map(|s| {
                    let mut sm = Map::new();
                    sm.insert("CpuRiseC".to_owned(), Value::from(s.cpu_rise_c));
                    sm.insert("CpuFallC".to_owned(), Value::from(s.cpu_fall_c));
                    sm.insert("GpuRiseC".to_owned(), Value::from(s.gpu_rise_c));
                    sm.insert("GpuFallC".to_owned(), Value::from(s.gpu_fall_c));
                    sm.insert("CpuTargetRpm".to_owned(), Value::from(s.cpu_target_rpm));
                    sm.insert("GpuTargetRpm".to_owned(), Value::from(s.gpu_target_rpm));
                    sm.insert(
                        "TransitionCounter".to_owned(),
                        Value::from(s.transition_counter),
                    );
                    sm.insert("FilterEnabled".to_owned(), Value::from(s.filter_enabled));
                    Value::Object(sm)
                })
                .collect();
            m.insert("NativeStages".to_owned(), Value::Array(arr));
        }
        if let Some(c) = cpu_ceil {
            m.insert("NativeCustomCpuCeilingRpm".to_owned(), Value::from(c));
        }
        if let Some(g) = gpu_ceil {
            m.insert("NativeCustomGpuCeilingRpm".to_owned(), Value::from(g));
        }
    }

    merge_extra(&mut m, &fan.extra);
    Ok(Value::Object(m))
}

// ---------------------------------------------------------------------------
// Thread-safe ConfigurationService wrapper
// ---------------------------------------------------------------------------

/// Stateful configuration store owning `preysense.json`, DPAPI cache, and coalesced save state.
#[derive(Debug)]
pub struct ConfigurationStore {
    path: PathBuf,
    /// Serializes disk writes without holding `state` during synchronous write-through I/O.
    /// Lock ordering: always acquire `io_gate` before `state` when both are needed.
    io_gate: Mutex<()>,
    state: Mutex<StoreInner>,
}

#[derive(Debug)]
struct StoreInner {
    /// Live config shared with `shared_snapshot` readers; mutate only via copy-on-write.
    config: Arc<PreySenseConfigV5>,
    credentials: CredentialCache,
    coalescer: CoalescedSaver,
    retry_at: Option<std::time::Instant>,
    revision: u64,
    persisted_revision: u64,
    serialized_json: Option<Arc<str>>,
}

impl StoreInner {
    fn flush_deadline(&self) -> Option<std::time::Instant> {
        self.retry_at.or_else(|| self.coalescer.next_deadline())
    }
}

impl ConfigurationStore {
    /// Opens and loads (or migrates v4 -> v5 with untouched backup) `path`.
    pub fn open(
        path: impl Into<PathBuf>,
    ) -> Result<(Self, Option<ConfigMigrationReport>), ConfigError> {
        let path = path.into();
        if let Some(dir) = path.parent() {
            let prefix = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(CONFIG_FILE_NAME);
            atomic::cleanup_orphan_temps(dir, prefix);
        }
        let (config, report) = load_or_migrate_file(&path)?;
        let rev = u64::from(path.exists());
        let store = Self {
            path,
            io_gate: Mutex::new(()),
            state: Mutex::new(StoreInner {
                config: Arc::new(config),
                credentials: CredentialCache::new(),
                coalescer: CoalescedSaver::default(),
                retry_at: None,
                revision: rev,
                persisted_revision: rev,
                serialized_json: None,
            }),
        };
        Ok((store, report))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn snapshot(&self) -> PreySenseConfigV5 {
        let inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        PreySenseConfigV5::clone(&inner.config)
    }

    /// Returns a shared, immutable snapshot of the in-memory config without cloning it.
    ///
    /// Repeated calls reuse the same allocation until the config is mutated. Later
    /// mutations replace the store's copy and never alter previously returned snapshots.
    pub fn shared_snapshot(&self) -> Arc<PreySenseConfigV5> {
        let inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(&inner.config)
    }

    /// Reads fields from the in-memory config under the store lock without cloning
    /// the entire `PreySenseConfigV5` document.
    pub fn read<R>(&self, reader: impl FnOnce(&PreySenseConfigV5) -> R) -> R {
        let inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        reader(&inner.config)
    }

    pub fn revision(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revision
    }

    pub fn persisted_revision(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .persisted_revision
    }

    /// Reads the decrypted SteamGridDB API key using the in-memory DPAPI cache.
    pub fn read_steam_grid_db_api_key(&self) -> Result<Option<String>, ConfigError> {
        let mut inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let protected = inner.config.games.steam_grid_db_api_key_protected.clone();
        Ok(inner
            .credentials
            .read(protected.as_deref())?
            .map(ToOwned::to_owned))
    }

    /// Updates and durably persists the SteamGridDB API key via Windows DPAPI (`CurrentUser`).
    ///
    /// Leaves in-memory config and credential cache unchanged if the disk write fails.
    pub fn set_steam_grid_db_api_key(&self, api_key: Option<&str>) -> Result<(), ConfigError> {
        self.update(|config| {
            let games = &mut config.games;
            games.steam_grid_db_api_key_runtime = api_key
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| SecretString::new(value.to_owned()));
            if games.steam_grid_db_api_key_runtime.is_none() {
                games.steam_grid_db_api_key_protected = None;
            }
        })
        .map(|_| ())
    }

    /// Mutates config in memory and persists atomically & durably.
    ///
    /// Leaves in-memory config, credential cache, and dirty state unchanged if the disk write fails.
    pub fn update<F>(&self, mutator: F) -> Result<AtomicWriteOutcome, ConfigError>
    where
        F: FnOnce(&mut PreySenseConfigV5),
    {
        let _io = self.io_gate.lock().unwrap_or_else(|e| e.into_inner());
        let (base_rev, base_config, draft, unchanged, sealed_cred, json) = {
            let inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let base_rev = inner.revision;
            let base_config = Arc::clone(&inner.config);
            let mut draft = PreySenseConfigV5::clone(&inner.config);
            mutator(&mut draft);
            draft.schema_version = CONFIG_SCHEMA_VERSION;
            let _ = draft.normalize_and_validate()?;
            let sealed_cred = if let Some(secret) = draft.games.steam_grid_db_api_key_runtime.take()
            {
                let mut cache = CredentialCache::new();
                let sealed = cache.seal_plaintext(
                    secret.as_str(),
                    draft.games.steam_grid_db_api_key_protected.as_deref(),
                )?;
                draft.games.steam_grid_db_api_key_protected = Some(sealed);
                Some(cache)
            } else {
                None
            };
            let unchanged = draft == *inner.config;
            if unchanged && inner.persisted_revision > 0 {
                return Ok(AtomicWriteOutcome::SkippedUnchanged);
            }
            let json = if unchanged
                && let Some(ref cached) = inner.serialized_json
            {
                Arc::clone(cached)
            } else {
                Arc::<str>::from(draft.to_pretty_json()?)
            };
            (base_rev, base_config, draft, unchanged, sealed_cred, json)
        };

        let prefix = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(CONFIG_FILE_NAME);
        let outcome = atomic::write_atomic(&self.path, json.as_bytes(), prefix)?;

        let mut inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        inner.retry_at = None;
        if let Some(cache) = sealed_cred {
            inner.credentials = cache;
        } else if base_config.games.steam_grid_db_api_key_protected
            != draft.games.steam_grid_db_api_key_protected
        {
            inner.credentials.invalidate();
        }

        if inner.revision == base_rev {
            if !unchanged {
                inner.config = Arc::new(draft);
                inner.serialized_json = Some(Arc::clone(&json));
                inner.revision = inner.revision.saturating_add(1);
            } else {
                if inner.serialized_json.is_none() {
                    inner.serialized_json = Some(Arc::clone(&json));
                }
                if outcome == AtomicWriteOutcome::Written && inner.persisted_revision == 0 {
                    inner.revision = inner.revision.saturating_add(1);
                }
            }
            inner.persisted_revision = inner.revision;
            inner.coalescer.mark_flushed();
        } else if !unchanged {
            if let Some(merged) = merge_configs_three_way(&base_config, &draft, &inner.config) {
                inner.config = Arc::new(merged);
                inner.serialized_json = None;
                inner.revision = inner.revision.saturating_add(1);
                inner.coalescer.mark_dirty(std::time::Instant::now());
            } else {
                inner.coalescer.mark_dirty(std::time::Instant::now());
                return Err(ConfigError::Validation {
                    field: "config",
                    message: "Concurrent configuration edit conflicted with synchronous save."
                        .to_owned(),
                });
            }
        }
        Ok(outcome)
    }

    /// Mutates config in memory and marks dirty for scheduler-driven coalesced flushing.
    pub fn mark_dirty_update<F>(
        &self,
        now: std::time::Instant,
        mutator: F,
    ) -> Result<(), ConfigError>
    where
        F: FnOnce(&mut PreySenseConfigV5),
    {
        // Keep the lock, draft, validation and scheduling in one compiled function
        // for all callers. The borrowed adapter also accepts edits that move a value.
        let mut edit = Some(mutator);
        self.apply_dirty_update(now, &mut |draft| {
            let edit = edit.take().expect("configuration edit called twice");
            edit(draft);
        })
    }

    #[inline(never)]
    fn apply_dirty_update(
        &self,
        now: std::time::Instant,
        mutator: &mut dyn FnMut(&mut PreySenseConfigV5),
    ) -> Result<(), ConfigError> {
        let base_config = {
            let inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(&inner.config)
        };
        let mut draft = PreySenseConfigV5::clone(&base_config);
        mutator(&mut draft);
        draft.schema_version = CONFIG_SCHEMA_VERSION;
        let _ = draft.normalize_and_validate()?;
        let sealed_cred = if let Some(secret) = draft.games.steam_grid_db_api_key_runtime.take() {
            let mut cache = CredentialCache::new();
            let sealed = cache.seal_plaintext(
                secret.as_str(),
                draft.games.steam_grid_db_api_key_protected.as_deref(),
            )?;
            draft.games.steam_grid_db_api_key_protected = Some(sealed);
            Some(cache)
        } else {
            None
        };
        let mut inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut final_draft = if Arc::ptr_eq(&inner.config, &base_config) {
            draft
        } else if let Some(merged) = merge_configs_three_way(&base_config, &draft, &inner.config) {
            merged
        } else {
            let mut retry = PreySenseConfigV5::clone(&inner.config);
            mutator(&mut retry);
            retry.schema_version = CONFIG_SCHEMA_VERSION;
            let _ = retry.normalize_and_validate()?;
            if let Some(secret) = retry.games.steam_grid_db_api_key_runtime.take() {
                let sealed = inner.credentials.seal_plaintext(
                    secret.as_str(),
                    retry.games.steam_grid_db_api_key_protected.as_deref(),
                )?;
                retry.games.steam_grid_db_api_key_protected = Some(sealed);
            }
            retry
        };
        if let Some(cache) = sealed_cred {
            inner.credentials = cache;
        } else if final_draft.games.steam_grid_db_api_key_protected
            != inner.config.games.steam_grid_db_api_key_protected
        {
            inner.credentials.invalidate();
        }
        if final_draft == *inner.config && inner.persisted_revision > 0 {
            return Ok(());
        }
        final_draft.schema_version = CONFIG_SCHEMA_VERSION;
        inner.config = Arc::new(final_draft);
        inner.serialized_json = None;
        inner.revision = inner.revision.saturating_add(1);
        inner.coalescer.mark_dirty(now);
        Ok(())
    }

    /// Returns the earliest deadline by which pending coalesced config changes should flush.
    pub fn next_flush_deadline(&self) -> Option<std::time::Instant> {
        let inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        inner.flush_deadline()
    }

    /// Flushes dirty config state only once its 200 ms debounce or 2 s max delay has elapsed.
    pub fn flush_if_due(&self, now: std::time::Instant) -> Result<AtomicWriteOutcome, ConfigError> {
        let due = {
            let inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
            inner.flush_deadline().is_some_and(|deadline| now >= deadline)
        };
        if !due {
            return Ok(AtomicWriteOutcome::SkippedUnchanged);
        }
        let _io = self.io_gate.lock().unwrap_or_else(|e| e.into_inner());
        let (target_revision, json) = {
            let mut inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if inner.flush_deadline().is_none_or(|deadline| now < deadline) {
                return Ok(AtomicWriteOutcome::SkippedUnchanged);
            }
            Self::prepare_persist_locked(&mut inner, true)?
        };
        self.commit_persist_io(target_revision, &json, now)
    }

    /// Flushes immediately if dirty state is due or pending.
    pub fn flush(&self) -> Result<AtomicWriteOutcome, ConfigError> {
        let pending = {
            let inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
            inner.coalescer.is_pending() || inner.revision != inner.persisted_revision
        };
        if !pending {
            return Ok(AtomicWriteOutcome::SkippedUnchanged);
        }
        let _io = self.io_gate.lock().unwrap_or_else(|e| e.into_inner());
        let (target_revision, json) = {
            let mut inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !inner.coalescer.is_pending() && inner.revision == inner.persisted_revision {
                return Ok(AtomicWriteOutcome::SkippedUnchanged);
            }
            Self::prepare_persist_locked(&mut inner, true)?
        };
        self.commit_persist_io(target_revision, &json, std::time::Instant::now())
    }

    /// Exports current config to a C#-compatible `SchemaVersion 4` file.
    pub fn export_v4(&self, path: &Path) -> Result<AtomicWriteOutcome, ConfigError> {
        self.snapshot().export_to_v4_file(path)
    }

    fn prepare_persist_locked(
        inner: &mut StoreInner,
        already_validated: bool,
    ) -> Result<(u64, Arc<str>), ConfigError> {
        if !already_validated {
            inner.config.validate()?;
        }
        let json = match &inner.serialized_json {
            Some(json) => Arc::clone(json),
            None => {
                let text = Arc::<str>::from(inner.config.to_pretty_json()?);
                inner.serialized_json = Some(Arc::clone(&text));
                text
            }
        };
        Ok((inner.revision, json))
    }

    /// Writes `json` to disk with `self.state` unlocked so concurrent readers and
    /// UI dirty updates never stall behind synchronous write-through disk I/O.
    /// Callers must hold `self.io_gate` so writes remain strictly serialized.
    fn commit_persist_io(
        &self,
        target_revision: u64,
        json: &Arc<str>,
        now: std::time::Instant,
    ) -> Result<AtomicWriteOutcome, ConfigError> {
        let prefix = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(CONFIG_FILE_NAME);
        let result = atomic::write_atomic(&self.path, json.as_bytes(), prefix);
        let mut inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(error) => {
                // The debounce and maximum-delay deadlines may both be expired.
                // Keep pending changes, but let explicit flushes bypass the retry delay.
                let failed_at = now.max(std::time::Instant::now());
                inner.coalescer.mark_dirty(failed_at);
                inner.retry_at = Some(failed_at + std::time::Duration::from_secs(5));
                return Err(error.into());
            }
        };
        inner.retry_at = None;
        if inner.revision == target_revision {
            inner.coalescer.mark_flushed();
            inner.persisted_revision = target_revision;
        } else {
            // A concurrent mutation arrived during disk I/O; record the written
            // snapshot without clearing the dirty state of the newer revision.
            inner.persisted_revision = inner.persisted_revision.max(target_revision);
        }
        Ok(outcome)
    }
}

// ---------------------------------------------------------------------------
// Strict top-level SchemaVersion scanner (detects duplicate case-insensitive keys)
// ---------------------------------------------------------------------------

fn detect_schema_version_and_parse(json: &str) -> Result<(i64, Value), ConfigError> {
    // Parse strictly once first to validate syntax & root type.
    let parsed: Value = serde_json::from_str(json)?;
    if !parsed.is_object() {
        return Err(ConfigError::RootNotObject);
    }

    // Scan top-level object keys directly on the raw JSON text so duplicate
    // case-insensitive SchemaVersion entries (e.g. `SchemaVersion` + `schemaVersion`)
    // are caught before serde_json's map collapses them.
    let bytes = json.as_bytes();
    let mut idx = skip_ws(bytes, 0);
    if bytes.get(idx) != Some(&b'{') {
        return Err(ConfigError::RootNotObject);
    }
    idx += 1;

    let mut found_version: Option<i64> = None;
    let mut count = 0usize;

    loop {
        idx = skip_ws(bytes, idx);
        if bytes.get(idx) == Some(&b'}') {
            break;
        }
        let (key, next_idx) = parse_json_string_token(json, idx)?;
        idx = skip_ws(bytes, next_idx);
        if bytes.get(idx) != Some(&b':') {
            return Err(ConfigError::MalformedJson(serde::de::Error::custom(
                "expected ':' after key",
            )));
        }
        idx = skip_ws(bytes, idx + 1);
        let value_end = skip_json_value(json, idx)?;
        if key.eq_ignore_ascii_case("SchemaVersion") {
            count += 1;
            if count > 1 {
                return Err(ConfigError::DuplicateSchemaVersion);
            }
            let val: Value = serde_json::from_str(&json[idx..value_end])?;
            if let Some(n) = val.as_i64() {
                found_version = Some(n);
            }
        }
        idx = skip_ws(bytes, value_end);
        match bytes.get(idx) {
            Some(b',') => idx += 1,
            Some(b'}') => break,
            _ => {
                return Err(ConfigError::MalformedJson(serde::de::Error::custom(
                    "expected ',' or '}'",
                )));
            }
        }
    }

    match found_version {
        Some(v) => Ok((v, parsed)),
        None => Err(ConfigError::MissingSchemaVersion),
    }
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    i
}

fn parse_json_string_token(json: &str, start: usize) -> Result<(String, usize), ConfigError> {
    let bytes = json.as_bytes();
    if bytes.get(start) != Some(&b'"') {
        return Err(ConfigError::MalformedJson(serde::de::Error::custom(
            "expected string key",
        )));
    }
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => {
                let s: String = serde_json::from_str(&json[start..=i])?;
                return Ok((s, i + 1));
            }
            _ => i += 1,
        }
    }
    Err(ConfigError::MalformedJson(serde::de::Error::custom(
        "unterminated string",
    )))
}

fn skip_json_value(json: &str, start: usize) -> Result<usize, ConfigError> {
    let bytes = json.as_bytes();
    let i = skip_ws(bytes, start);
    let Some(&first) = bytes.get(i) else {
        return Err(ConfigError::MalformedJson(serde::de::Error::custom(
            "unexpected EOF",
        )));
    };
    match first {
        b'"' => {
            let (_, end) = parse_json_string_token(json, i)?;
            Ok(end)
        }
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut j = i;
            while j < bytes.len() {
                match bytes[j] {
                    b'"' => {
                        let (_, end) = parse_json_string_token(json, j)?;
                        j = end;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Ok(j + 1);
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            Err(ConfigError::MalformedJson(serde::de::Error::custom(
                "unterminated container",
            )))
        }
        _ => {
            let mut j = i;
            while j < bytes.len()
                && !matches!(bytes[j], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n')
            {
                j += 1;
            }
            Ok(j)
        }
    }
}

// ---------------------------------------------------------------------------
// Pretty JSON writer that keeps numeric Rows arrays compact on one line
// ---------------------------------------------------------------------------

fn format_value_with_compact_tables(root: &Value) -> String {
    let mut out = Vec::with_capacity(4096);
    write_json_value(&mut out, root, 0, false);
    out.push(b'\n');
    String::from_utf8(out).expect("serde_json emits valid UTF-8")
}

fn write_json_value(out: &mut Vec<u8>, value: &Value, indent: usize, compact_row: bool) {
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Value::Number(_) | Value::String(_) => {
            serde_json::to_writer(&mut *out, value).expect("serialize scalar");
        }
        Value::Array(items) => {
            if items.is_empty() {
                out.extend_from_slice(b"[]");
                return;
            }
            if compact_row || items.iter().all(is_scalar_number) {
                out.push(b'[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.extend_from_slice(b", ");
                    }
                    write_json_value(out, item, 0, true);
                }
                out.push(b']');
                return;
            }
            out.extend_from_slice(b"[\n");
            for (i, item) in items.iter().enumerate() {
                write_indent(out, indent + 1);
                write_json_value(out, item, indent + 1, false);
                if i + 1 < items.len() {
                    out.push(b',');
                }
                out.push(b'\n');
            }
            write_indent(out, indent);
            out.push(b']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.extend_from_slice(b"{}");
                return;
            }
            out.extend_from_slice(b"{\n");
            for (i, (k, v)) in map.iter().enumerate() {
                write_indent(out, indent + 1);
                serde_json::to_writer(&mut *out, k).expect("serialize key");
                out.extend_from_slice(b": ");
                let inline_columns = k.eq_ignore_ascii_case("Columns")
                    && v.as_array().is_some_and(|a| a.iter().all(Value::is_string));
                write_json_value(out, v, indent + 1, inline_columns);
                if i + 1 < map.len() {
                    out.push(b',');
                }
                out.push(b'\n');
            }
            write_indent(out, indent);
            out.push(b'}');
        }
    }
}

fn write_indent(out: &mut Vec<u8>, depth: usize) {
    const SPACES: &[u8] = b"                                ";
    let mut remaining = depth * 2;
    while remaining > 0 {
        let chunk = remaining.min(SPACES.len());
        out.extend_from_slice(&SPACES[..chunk]);
        remaining -= chunk;
    }
}

fn is_scalar_number(v: &Value) -> bool {
    matches!(v, Value::Number(_))
}

// ---------------------------------------------------------------------------
// Validation & normalization helpers
// ---------------------------------------------------------------------------

fn validation(field: &'static str, message: impl Into<String>) -> ConfigError {
    ConfigError::Validation {
        field,
        message: message.into(),
    }
}

fn validate_power_mode(field: &'static str, mode: u8) -> Result<(), ConfigError> {
    if matches!(mode, 0 | 1 | 4 | 5 | 6) {
        Ok(())
    } else {
        Err(validation(field, "must be 0, 1, 4, 5, or 6"))
    }
}

fn normalize_user_tuning_profile(
    mode_name: &str,
    profile: &mut ModeTuningProfile,
    warnings: &mut Vec<String>,
) {
    if let SparseOverride::Value(pl1) = profile.cpu_pl1_watts
        && pl1 > USER_POWER_LIMIT_MAX_WATTS
    {
        profile.cpu_pl1_watts = SparseOverride::Value(USER_POWER_LIMIT_MAX_WATTS);
        warnings.push(format!(
            "Profiles.{mode_name}.Tuning.CpuPl1Watts {pl1} W exceeded {USER_POWER_LIMIT_MAX_WATTS} W and was normalized."
        ));
    }
    if let SparseOverride::Value(pl2) = profile.cpu_pl2_watts
        && pl2 > USER_POWER_LIMIT_MAX_WATTS
    {
        profile.cpu_pl2_watts = SparseOverride::Value(USER_POWER_LIMIT_MAX_WATTS);
        warnings.push(format!(
            "Profiles.{mode_name}.Tuning.CpuPl2Watts {pl2} W exceeded {USER_POWER_LIMIT_MAX_WATTS} W and was normalized."
        ));
    }
    if let SparseOverride::Value(cap) = profile.gpu_power_cap_watts
        && (1..5).contains(&cap)
    {
        profile.gpu_power_cap_watts = SparseOverride::Value(5);
    }
}

fn validate_tuning_profile(
    section: &'static str,
    profile: &ModeTuningProfile,
    allow_measured_limits: bool,
) -> Result<(), ConfigError> {
    let max_w = if allow_measured_limits {
        FACTORY_POWER_LIMIT_MAX_WATTS
    } else {
        USER_POWER_LIMIT_MAX_WATTS
    };
    if let SparseOverride::Value(pl1) = profile.cpu_pl1_watts
        && !(USER_POWER_LIMIT_MIN_WATTS..=max_w).contains(&pl1)
    {
        return Err(validation(
            section,
            format!("CpuPl1Watts must be {USER_POWER_LIMIT_MIN_WATTS}..={max_w}"),
        ));
    }
    if let SparseOverride::Value(pl2) = profile.cpu_pl2_watts
        && !(USER_POWER_LIMIT_MIN_WATTS..=max_w).contains(&pl2)
    {
        return Err(validation(
            section,
            format!("CpuPl2Watts must be {USER_POWER_LIMIT_MIN_WATTS}..={max_w}"),
        ));
    }
    if let SparseOverride::Value(tau) = profile.tau_seconds
        && tau > MAX_TAU_SECONDS
    {
        return Err(validation(
            section,
            format!("TauSeconds must be 0..={MAX_TAU_SECONDS}"),
        ));
    }
    if let SparseOverride::Value(b) = profile.cpu_boost_mode
        && b > 6
    {
        return Err(validation(section, "CpuBoostMode must be 0..=6"));
    }
    if let SparseOverride::Value(mhz) = profile.cpu_p_core_max_frequency_mhz
        && mhz > 10_000
    {
        return Err(validation(
            section,
            "CpuPCoreMaxFrequencyMhz must be 0..=10000",
        ));
    }
    if let SparseOverride::Value(mhz) = profile.cpu_e_core_max_frequency_mhz
        && mhz > 10_000
    {
        return Err(validation(
            section,
            "CpuECoreMaxFrequencyMhz must be 0..=10000",
        ));
    }
    if let SparseOverride::Value(cap) = profile.gpu_power_cap_watts
        && !(5..=999).contains(&cap)
    {
        return Err(validation(section, "GpuPowerCapWatts must be 5..=999"));
    }
    if let SparseField::Value(nom) = profile.gpu_nominal_power_watts
        && !(1..=999).contains(&nom)
    {
        return Err(validation(section, "GpuNominalPowerWatts must be 1..=999"));
    }
    Ok(())
}

fn validate_factory_mode_record(entry: &FactoryModeRecord) -> Result<(), ConfigError> {
    let pl1_ok = entry.cpu_pl1_watts.is_some_and(|w| {
        (FACTORY_POWER_LIMIT_MIN_WATTS..=FACTORY_POWER_LIMIT_MAX_WATTS).contains(&w)
    });
    let pl2_ok = entry.cpu_pl2_watts.is_some_and(|w| {
        (FACTORY_POWER_LIMIT_MIN_WATTS..=FACTORY_POWER_LIMIT_MAX_WATTS).contains(&w)
    });
    let tau_ok = entry.tau_seconds.is_some_and(|t| t <= MAX_TAU_SECONDS);
    if !pl1_ok || !pl2_ok || !tau_ok {
        return Err(validation(
            "Calibration.FactoryDefaults",
            "factory mode requires PL1/PL2 in 5..=1000 W and Tau in 0..=449 s",
        ));
    }
    Ok(())
}

fn validate_compact_fan_curve(table: &CompactFanCurveTable) -> Result<(), ConfigError> {
    if table.rows.is_empty() {
        return Err(ConfigError::CompactTable(
            "CompactFanCurveTable has no rows".to_owned(),
        ));
    }
    let mut prev_cpu: Option<u16> = None;
    let mut prev_gpu: Option<u16> = None;
    for row in &table.rows {
        let [cpu_t, gpu_t, cpu_val, gpu_val] = *row;
        if prev_cpu.is_some_and(|p| cpu_t <= p) || cpu_t >= DISABLED_TRIP_CELSIUS {
            return Err(ConfigError::CompactTable(
                "CPU temperatures must strictly increase below 127°C".to_owned(),
            ));
        }
        if prev_gpu.is_some_and(|p| gpu_t <= p) || gpu_t >= DISABLED_TRIP_CELSIUS {
            return Err(ConfigError::CompactTable(
                "GPU temperatures must strictly increase below 127°C".to_owned(),
            ));
        }
        if table.unit == FanTargetUnit::BoostPercent && (cpu_val > 100 || gpu_val > 100) {
            return Err(ConfigError::CompactTable(
                "boost percentages must be 0..=100".to_owned(),
            ));
        }
        prev_cpu = Some(cpu_t);
        prev_gpu = Some(gpu_t);
    }
    Ok(())
}

fn validate_compact_native_stages(table: &CompactNativeStageTable) -> Result<(), ConfigError> {
    if table.columns.len() != 8 {
        return Err(ConfigError::CompactTable(
            "CompactNativeStageTable requires exactly 8 columns".to_owned(),
        ));
    }
    for row in &table.rows {
        if row.len() != 8 {
            return Err(ConfigError::CompactTable(
                "CompactNativeStageTable row must have exactly 8 values".to_owned(),
            ));
        }
    }
    Ok(())
}

fn validate_device_lighting(dev: &DeviceLightingConfig) -> Result<(), ConfigError> {
    if dev
        .animation_speed_level
        .is_some_and(|v| !(0..=65535).contains(&v))
    {
        return Err(validation(
            "Lighting.Devices.AnimationSpeedLevel",
            "must be 0..=65535",
        ));
    }
    if dev.direction.is_some_and(|v| !(0..=5).contains(&v)) {
        return Err(validation("Lighting.Devices.Direction", "must be 0..=5"));
    }
    if dev.brightness > 100 || dev.speed > 100 || dev.led_colors.len() > 1024 {
        return Err(validation(
            "Lighting.Devices",
            "invalid brightness, speed, or LED color count",
        ));
    }
    for color in [
        &dev.color_hex,
        &dev.secondary_color_hex,
        &dev.third_color_hex,
        &dev.fourth_color_hex,
    ] {
        if !themes::is_rgb_hex(color) {
            return Err(validation("Lighting.Devices", "colors must be #RRGGBB"));
        }
    }
    for (&led_idx, color) in &dev.led_colors {
        if !(0..=4095).contains(&led_idx) || !themes::is_rgb_hex(color) {
            return Err(validation(
                "Lighting.Devices.LedColors",
                "LED index must be 0..=4095 and color must be #RRGGBB",
            ));
        }
    }
    Ok(())
}

fn validate_game_profile(p: &GameProfile) -> Result<(), ConfigError> {
    validate_power_mode("Games.Profiles.PowerMode", p.power_mode)?;
    if let Some(pl1) = p.cpu_pl1_watts
        && !(USER_POWER_LIMIT_MIN_WATTS..=USER_POWER_LIMIT_MAX_WATTS).contains(&pl1)
    {
        return Err(validation(
            "Games.Profiles.CpuPl1Watts",
            "must be 5..=250 W",
        ));
    }
    if let Some(pl2) = p.cpu_pl2_watts
        && !(USER_POWER_LIMIT_MIN_WATTS..=USER_POWER_LIMIT_MAX_WATTS).contains(&pl2)
    {
        return Err(validation(
            "Games.Profiles.CpuPl2Watts",
            "must be 5..=250 W",
        ));
    }
    if p.tau_seconds.is_some_and(|t| t > MAX_TAU_SECONDS) {
        return Err(validation("Games.Profiles.TauSeconds", "must be 0..=449"));
    }
    if p.cpu_boost_mode.is_some_and(|b| b > 6) {
        return Err(validation("Games.Profiles.CpuBoostMode", "must be 0..=6"));
    }
    if p.cpu_p_core_max_frequency_mhz.is_some_and(|m| m > 10_000)
        || p.cpu_e_core_max_frequency_mhz.is_some_and(|m| m > 10_000)
    {
        return Err(validation(
            "Games.Profiles.FrequencyMhz",
            "must be 0..=10000",
        ));
    }
    if p.gpu_power_cap_watts
        .is_some_and(|w| !(5..=999).contains(&w))
    {
        return Err(validation(
            "Games.Profiles.GpuPowerCapWatts",
            "must be 5..=999",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Parsing / lookup / conversion helpers
// ---------------------------------------------------------------------------

fn get_ci<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    map.get(key).or_else(|| {
        map.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    })
}

fn get_ci_obj<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a Map<String, Value>> {
    get_ci(map, key).and_then(Value::as_object)
}

fn get_ci_str<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    get_ci(map, key).and_then(Value::as_str)
}

fn checked_u8_ci(
    map: &Map<String, Value>,
    key: &str,
    field: &'static str,
) -> Result<Option<u8>, ConfigError> {
    let Some(v) = get_ci_u64(map, key) else {
        return Ok(None);
    };
    u8::try_from(v)
        .map(Some)
        .map_err(|_| validation(field, "integer exceeds u8 range"))
}

fn checked_u32_ci(
    map: &Map<String, Value>,
    key: &str,
    field: &'static str,
) -> Result<Option<u32>, ConfigError> {
    let Some(v) = get_ci_u64(map, key) else {
        return Ok(None);
    };
    u32::try_from(v)
        .map(Some)
        .map_err(|_| validation(field, "integer exceeds u32 range"))
}

fn checked_i32_ci(
    map: &Map<String, Value>,
    key: &str,
    field: &'static str,
) -> Result<Option<i32>, ConfigError> {
    let Some(v) = get_ci_i64(map, key) else {
        return Ok(None);
    };
    i32::try_from(v)
        .map(Some)
        .map_err(|_| validation(field, "integer exceeds i32 range"))
}

fn assign_sparse_override_checked<T>(
    target: &mut SparseOverride<T>,
    map: &Map<String, Value>,
    key: &str,
    field: &'static str,
    cast: impl FnOnce(u64) -> Option<T>,
) -> Result<(), ConfigError> {
    if let Some(val) = get_ci(map, key) {
        *target = match val {
            Value::Null => SparseOverride::ExplicitNull,
            Value::String(s) if s.eq_ignore_ascii_case("disabled") => SparseOverride::Disabled,
            Value::Number(n) => match n.as_u64() {
                Some(v) => SparseOverride::Value(
                    cast(v).ok_or_else(|| validation(field, "integer out of range"))?,
                ),
                None => SparseOverride::Inherit,
            },
            _ => SparseOverride::Inherit,
        };
    }
    Ok(())
}

fn assign_sparse_override_saturating_u32(
    target: &mut SparseOverride<u32>,
    map: &Map<String, Value>,
    key: &str,
) {
    if let Some(val) = get_ci(map, key) {
        *target = match val {
            Value::Null => SparseOverride::ExplicitNull,
            Value::String(s) if s.eq_ignore_ascii_case("disabled") => SparseOverride::Disabled,
            Value::Number(n) => n.as_u64().map_or(SparseOverride::Inherit, |v| {
                SparseOverride::Value(u32::try_from(v).unwrap_or(u32::MAX))
            }),
            _ => SparseOverride::Inherit,
        };
    }
}

fn merge_configs_three_way(
    base: &PreySenseConfigV5,
    ours: &PreySenseConfigV5,
    theirs: &PreySenseConfigV5,
) -> Option<PreySenseConfigV5> {
    let base_val = serde_json::to_value(base).ok()?;
    let ours_val = serde_json::to_value(ours).ok()?;
    let theirs_val = serde_json::to_value(theirs).ok()?;
    let merged_val = merge_json_three_way(&base_val, &ours_val, &theirs_val);
    let mut merged: PreySenseConfigV5 = serde_json::from_value(merged_val).ok()?;
    merged.schema_version = CONFIG_SCHEMA_VERSION;
    merged.normalize_and_validate().ok()?;
    Some(merged)
}

fn merge_json_three_way(base: &Value, ours: &Value, theirs: &Value) -> Value {
    if ours == base {
        return theirs.clone();
    }
    if theirs == base {
        return ours.clone();
    }
    if let (Value::Object(b), Value::Object(o), Value::Object(t)) = (base, ours, theirs) {
        let mut out = Map::new();
        for (k, bv) in b {
            match (o.get(k), t.get(k)) {
                (Some(ov), Some(tv)) => {
                    out.insert(k.clone(), merge_json_three_way(bv, ov, tv));
                }
                (None, Some(tv)) => {
                    if tv != bv {
                        if bv.is_object() && tv.is_object() {
                            let empty_obj = Value::Object(Map::new());
                            out.insert(k.clone(), merge_json_three_way(bv, &empty_obj, tv));
                        } else {
                            out.insert(k.clone(), tv.clone());
                        }
                    }
                }
                (Some(ov), None) => {
                    if ov != bv && bv.is_object() && ov.is_object() {
                        let empty_obj = Value::Object(Map::new());
                        let merged = merge_json_three_way(bv, ov, &empty_obj);
                        if merged.as_object().is_some_and(|m| !m.is_empty()) {
                            out.insert(k.clone(), merged);
                        }
                    }
                }
                (None, None) => {}
            }
        }
        for (k, ov) in o {
            if !b.contains_key(k) {
                match t.get(k) {
                    None => {
                        out.insert(k.clone(), ov.clone());
                    }
                    Some(tv) => {
                        let empty_obj = Value::Object(Map::new());
                        if ov.is_object() && tv.is_object() {
                            out.insert(k.clone(), merge_json_three_way(&empty_obj, ov, tv));
                        }
                    }
                }
            }
        }
        for (k, tv) in t {
            if !b.contains_key(k) && !out.contains_key(k) {
                out.insert(k.clone(), tv.clone());
            }
        }
        return Value::Object(out);
    }
    theirs.clone()
}

fn get_ci_bool(map: &Map<String, Value>, key: &str) -> Option<bool> {
    get_ci(map, key).and_then(Value::as_bool)
}

fn get_ci_u64(map: &Map<String, Value>, key: &str) -> Option<u64> {
    get_ci(map, key).and_then(Value::as_u64)
}

fn get_ci_i64(map: &Map<String, Value>, key: &str) -> Option<i64> {
    get_ci(map, key).and_then(Value::as_i64)
}

fn copy_unknown_fields(
    src: &Map<String, Value>,
    known: &[&str],
    dst: &mut Map<String, Value>,
    unknown_count: &mut usize,
) {
    for (k, v) in src {
        if !known
            .iter()
            .any(|known_key| known_key.eq_ignore_ascii_case(k))
        {
            dst.insert(k.clone(), v.clone());
            *unknown_count += 1;
        }
    }
}

fn merge_extra(target: &mut Map<String, Value>, extra: &Map<String, Value>) {
    merge_v4_extra(target, extra, &[]);
}

fn merge_v4_extra(target: &mut Map<String, Value>, extra: &Map<String, Value>, reserved: &[&str]) {
    for (k, v) in extra {
        if !target.contains_key(k) && !reserved.iter().any(|name| k.eq_ignore_ascii_case(name)) {
            target.insert(k.clone(), v.clone());
        }
    }
}

fn assign_sparse_string(target: &mut SparseField<String>, map: &Map<String, Value>, key: &str) {
    if let Some(val) = get_ci(map, key) {
        *target = match val {
            Value::Null => SparseField::Null,
            Value::String(s) => SparseField::Value(s.clone()),
            _ => SparseField::Absent,
        };
    }
}

fn sparse_string_to_json(field: &SparseField<String>) -> Value {
    match field {
        SparseField::Value(s) => Value::from(s.clone()),
        SparseField::Absent | SparseField::Null => Value::Null,
    }
}

fn override_to_json<T: Into<Value>>(field: SparseOverride<T>) -> Value {
    match field {
        SparseOverride::Value(v) => v.into(),
        _ => Value::Null,
    }
}

fn opt_num_to_json<T: Into<Number>>(v: Option<T>) -> Value {
    v.map_or(Value::Null, |n| Value::Number(n.into()))
}

fn opt_str_to_json(v: &Option<String>) -> Value {
    v.as_ref().map_or(Value::Null, |s| Value::from(s.clone()))
}

fn parse_named_enum_with_warnings<T: Copy>(
    val: &Value,
    table: &[(&str, T)],
    fallback: T,
    reject_comma: bool,
    field: &str,
    fallback_label: &str,
    warnings: &mut Vec<String>,
) -> T {
    match val {
        Value::Number(n) => {
            if let Some(idx) = n.as_u64()
                && let Some(&(_, item)) = table.get(idx as usize)
            {
                return item;
            }
            warnings.push(format!(
                "Unknown numeric {field} fell back to {fallback_label}."
            ));
            fallback
        }
        Value::String(s) if !(reject_comma && s.contains(',')) => {
            let trimmed = s.trim();
            for &(name, item) in table {
                if name.eq_ignore_ascii_case(trimmed) {
                    return item;
                }
            }
            warnings.push(format!(
                "Unknown {field} '{s}' fell back to {fallback_label}."
            ));
            fallback
        }
        _ => {
            warnings.push(format!("Invalid {field} fell back to {fallback_label}."));
            fallback
        }
    }
}

fn parse_enum_or_default<T: Copy>(
    val: &Value,
    table: &[(&str, T)],
    fallback: T,
    invalid_msg: &str,
    warnings: &mut Vec<String>,
) -> T {
    match val {
        Value::Number(n) => n
            .as_u64()
            .and_then(|idx| table.get(idx as usize).map(|&(_, item)| item))
            .unwrap_or_else(|| {
                warnings.push(invalid_msg.to_owned());
                fallback
            }),
        Value::String(s) => {
            let trimmed = s.trim();
            table
                .iter()
                .find(|&&(name, _)| name.eq_ignore_ascii_case(trimmed))
                .map(|&(_, item)| item)
                .unwrap_or_else(|| {
                    warnings.push(invalid_msg.to_owned());
                    fallback
                })
        }
        _ => fallback,
    }
}

fn parse_enum_opt<T: Copy>(val: &Value, table: &[(&str, T)]) -> Option<T> {
    match val {
        Value::Number(n) => n
            .as_u64()
            .and_then(|idx| table.get(idx as usize).map(|&(_, item)| item)),
        Value::String(s) => {
            let trimmed = s.trim();
            table
                .iter()
                .find(|&&(name, _)| name.eq_ignore_ascii_case(trimmed))
                .map(|&(_, item)| item)
        }
        _ => None,
    }
}

/// Keep v4 numeric slots separate from the v5 theme order.
fn parse_v4_app_theme_value(val: &Value, warnings: &mut Vec<String>) -> ApplicationTheme {
    const V4_ALL: [(&str, ApplicationTheme); 15] = [
        ("Dark", ApplicationTheme::Dark),
        ("Light", ApplicationTheme::Light),
        ("Glass", ApplicationTheme::Glass),
        ("Charcoal", ApplicationTheme::Charcoal),
        ("Graphite", ApplicationTheme::Graphite),
        ("Midnight", ApplicationTheme::Midnight),
        ("Predator", ApplicationTheme::Predator),
        ("Nord", ApplicationTheme::Nord),
        ("Mocha", ApplicationTheme::Mocha),
        ("Dusk", ApplicationTheme::Dusk),
        ("Obsidian", ApplicationTheme::Obsidian),
        ("Ember", ApplicationTheme::Ember),
        ("Forest", ApplicationTheme::Forest),
        ("Paper", ApplicationTheme::Paper),
        ("Custom", ApplicationTheme::Custom),
    ];
    parse_named_enum_with_warnings(
        val,
        &V4_ALL,
        ApplicationTheme::Dark,
        false,
        "General.Theme",
        "Dark",
        warnings,
    )
}

fn parse_app_theme_value(val: &Value, warnings: &mut Vec<String>) -> ApplicationTheme {
    const ALL: [(&str, ApplicationTheme); 15] = [
        ("Dark", ApplicationTheme::Dark),
        ("Light", ApplicationTheme::Light),
        ("Glass", ApplicationTheme::Glass),
        ("Charcoal", ApplicationTheme::Charcoal),
        ("Graphite", ApplicationTheme::Graphite),
        ("Midnight", ApplicationTheme::Midnight),
        ("Predator", ApplicationTheme::Predator),
        ("Nord", ApplicationTheme::Nord),
        ("Mocha", ApplicationTheme::Mocha),
        ("Obsidian", ApplicationTheme::Obsidian),
        ("Ember", ApplicationTheme::Ember),
        ("Forest", ApplicationTheme::Forest),
        ("Paper", ApplicationTheme::Paper),
        ("Custom", ApplicationTheme::Custom),
        ("Dusk", ApplicationTheme::Dusk),
    ];
    parse_named_enum_with_warnings(
        val,
        &ALL,
        ApplicationTheme::Dark,
        false,
        "General.Theme",
        "Dark",
        warnings,
    )
}

fn parse_overlay_theme(val: &Value, warnings: &mut Vec<String>) -> OverlayTheme {
    const ALL: [(&str, OverlayTheme); 12] = [
        ("MatchApplication", OverlayTheme::MatchApplication),
        ("Dark", OverlayTheme::Dark),
        ("Light", OverlayTheme::Light),
        ("Grey", OverlayTheme::Grey),
        ("Predator", OverlayTheme::Predator),
        ("Cyberpunk", OverlayTheme::Cyberpunk),
        ("Terminal", OverlayTheme::Terminal),
        ("Nord", OverlayTheme::Nord),
        ("Mocha", OverlayTheme::Mocha),
        ("Amber", OverlayTheme::Amber),
        ("Ice", OverlayTheme::Ice),
        ("Minimal", OverlayTheme::Minimal),
    ];
    parse_named_enum_with_warnings(
        val,
        &ALL,
        OverlayTheme::MatchApplication,
        true,
        "Overlay.Theme",
        "MatchApplication",
        warnings,
    )
}

fn parse_accent_mode_value(val: &Value, warnings: &mut Vec<String>) -> AccentColorMode {
    const ALL: [(&str, AccentColorMode); 3] = [
        ("themedefault", AccentColorMode::ThemeDefault),
        ("windows", AccentColorMode::Windows),
        ("custom", AccentColorMode::Custom),
    ];
    parse_enum_or_default(
        val,
        &ALL,
        AccentColorMode::ThemeDefault,
        "Invalid AccentMode fell back to ThemeDefault.",
        warnings,
    )
}

fn parse_mode_key_behavior(val: &Value, warnings: &mut Vec<String>) -> ModeKeyBehaviorConfig {
    const ALL: [(&str, ModeKeyBehaviorConfig); 3] = [
        ("cycle", ModeKeyBehaviorConfig::Cycle),
        ("toggleturbo", ModeKeyBehaviorConfig::ToggleTurbo),
        (
            "toggleperformance",
            ModeKeyBehaviorConfig::TogglePerformance,
        ),
    ];
    parse_enum_or_default(
        val,
        &ALL,
        ModeKeyBehaviorConfig::Cycle,
        "Invalid ModeKeyBehavior fell back to Cycle.",
        warnings,
    )
}

fn parse_update_freq(val: &Value, warnings: &mut Vec<String>) -> UpdateCheckFrequency {
    const ALL: [(&str, UpdateCheckFrequency); 4] = [
        ("onstartup", UpdateCheckFrequency::OnStartup),
        ("daily", UpdateCheckFrequency::Daily),
        ("weekly", UpdateCheckFrequency::Weekly),
        ("never", UpdateCheckFrequency::Never),
    ];
    parse_enum_or_default(
        val,
        &ALL,
        UpdateCheckFrequency::Daily,
        "Invalid UpdateCheckFrequency fell back to Daily.",
        warnings,
    )
}

fn parse_windows_power_mode(val: &Value) -> Option<WindowsPowerMode> {
    const ALL: [(&str, WindowsPowerMode); 4] = [
        ("efficiency", WindowsPowerMode::Efficiency),
        ("balanced", WindowsPowerMode::Balanced),
        ("performance", WindowsPowerMode::Performance),
        ("unchanged", WindowsPowerMode::Unchanged),
    ];
    parse_enum_opt(val, &ALL)
}

fn parse_store_platform(val: &Value) -> Option<GameStorePlatform> {
    const ALL: [(&str, GameStorePlatform); 5] = [
        ("epic", GameStorePlatform::Epic),
        ("gog", GameStorePlatform::Gog),
        ("xbox", GameStorePlatform::Xbox),
        ("steam", GameStorePlatform::Steam),
        ("standalone", GameStorePlatform::Standalone),
    ];
    parse_enum_opt(val, &ALL)
}

fn merge_power_mode_colors(target: &mut BTreeMap<String, String>, src: &Map<String, Value>) {
    for (k, v) in src {
        let Some(hex) = v.as_str() else {
            continue;
        };
        let Ok(mode) = u8::from_str_radix(k.trim(), 16) else {
            continue;
        };
        let Some(default_hex) = themes::default_power_mode_color(mode) else {
            continue;
        };
        let Some(norm) = themes::normalize_hex_color(hex) else {
            continue;
        };
        if norm.eq_ignore_ascii_case(default_hex) {
            continue;
        }
        let key = format!("{mode:02X}");
        target.entry(key).or_insert(norm);
    }
}

fn is_already_custom_mode_colors(src: &BTreeMap<String, String>) -> bool {
    if src.is_empty() {
        return true;
    }
    for (k, v) in src {
        let kb = k.as_bytes();
        if kb.len() != 2 || !kb.iter().all(|&b| matches!(b, b'0'..=b'9' | b'A'..=b'F')) {
            return false;
        }
        let Ok(mode) = u8::from_str_radix(k, 16) else {
            return false;
        };
        let Some(default_hex) = themes::default_power_mode_color(mode) else {
            return false;
        };
        let vb = v.as_bytes();
        if vb.len() != 7
            || vb[0] != b'#'
            || !vb[1..]
                .iter()
                .all(|&b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
        {
            return false;
        }
        if v.eq_ignore_ascii_case(default_hex) {
            return false;
        }
    }
    true
}

fn only_custom_mode_colors(src: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (k, v) in src {
        let Ok(mode) = u8::from_str_radix(k.trim(), 16) else {
            continue;
        };
        let Some(default_hex) = themes::default_power_mode_color(mode) else {
            continue;
        };
        let Some(norm) = themes::normalize_hex_color(v) else {
            continue;
        };
        if !norm.eq_ignore_ascii_case(default_hex) {
            out.insert(format!("{mode:02X}"), norm);
        }
    }
    out
}

fn is_empty_provenance(p: &CalibrationProvenance) -> bool {
    p.model.is_none()
        && p.board_product.is_none()
        && p.bios_version.is_none()
        && p.ec_version.is_none()
        && p.measured_at_utc.is_none()
}

fn couple_overlay_metrics<'a>(cpu: &'a str, gpu: &'a str) -> (&'a str, &'a str) {
    let cpu = if cpu.trim().is_empty() { "None" } else { cpu };
    let gpu = if gpu.trim().is_empty() { "None" } else { gpu };
    if cpu == "None" && gpu == "None" {
        return ("None", "None");
    }
    const COUPLES: [(&str, &str); 10] = [
        ("Usage", "Usage"),
        ("Temperature", "Temperature"),
        ("Effective Clock", "Clock"),
        ("Voltage", "Voltage"),
        ("Power", "Power"),
        ("Power Limit", "Power Limit"),
        ("Throttle Reason", "PerfCap Reason"),
        ("Memory", "Memory"),
        ("Memory Speed", "Memory Speed"),
        ("Fan Speed", "Fan Speed"),
    ];
    for pair in COUPLES {
        if pair.0 == cpu && pair.1 == gpu {
            return pair;
        }
    }
    for pair in COUPLES {
        if (gpu == "Power Limit" || gpu == "PerfCap Reason" || gpu == "Clock") && pair.1 == gpu {
            return pair;
        }
        if (cpu == "Effective Clock" || cpu == "Throttle Reason" || cpu == "Power Limit")
            && pair.0 == cpu
        {
            return pair;
        }
    }
    if cpu != "None" {
        return COUPLES
            .into_iter()
            .find(|p| p.0 == cpu)
            .unwrap_or(("None", "None"));
    }
    COUPLES
        .into_iter()
        .find(|p| p.1 == gpu)
        .unwrap_or(("None", "None"))
}

fn normalize_cpu_metric(metric: &str) -> &str {
    match metric {
        "Temperature" | "Fan Speed" | "Usage" | "Effective Clock" | "Voltage" | "Power"
        | "Power Limit" | "PerfCap Reason" | "Throttle Reason" | "Memory" | "Memory Speed" => {
            metric
        }
        _ => "None",
    }
}

fn normalize_gpu_metric(metric: &str) -> &str {
    match metric {
        "Temperature" | "Fan Speed" | "Usage" | "Clock" | "Voltage" | "Power" | "Power Limit"
        | "PerfCap Reason" | "Memory" | "Memory Speed" => metric,
        _ => "None",
    }
}

fn is_supported_vk(vk: u32) -> bool {
    matches!(
        vk,
        0x30..=0x39
            | 0x41..=0x5A
            | 0x60..=0x6F
            | 0x70..=0x87
            | 0x08
            | 0x09
            | 0x0D
            | 0x13
            | 0x14
            | 0x1B
            | 0x20..=0x28
            | 0x2C..=0x2E
            | 0x5D
            | 0x90
            | 0x91
            | 0xA6..=0xB7
            | 0xBA..=0xC0
            | 0xDB..=0xDE
            | 0xE2
    )
}

fn normalize_shortcut(raw: &str) -> Option<String> {
    let mut parts = [""; 5];
    let mut count = 0usize;
    for part in raw.split('+') {
        if count >= parts.len() {
            return None;
        }
        parts[count] = part.trim();
        count += 1;
    }
    if !(2..=5).contains(&count) {
        return None;
    }
    let mut mods = 0u32;
    for part in &parts[..count - 1] {
        let flag = if part.eq_ignore_ascii_case("ALT") {
            1
        } else if part.eq_ignore_ascii_case("CTRL") {
            2
        } else if part.eq_ignore_ascii_case("SHIFT") {
            4
        } else if part.eq_ignore_ascii_case("WIN") {
            8
        } else {
            return None;
        };
        if mods & flag != 0 {
            return None;
        }
        mods |= flag;
    }
    let key = parts[count - 1];
    let key_upper = key.to_ascii_uppercase();
    let vk = if key_upper.len() == 1 {
        let b = key_upper.as_bytes()[0];
        if b.is_ascii_alphanumeric() {
            u32::from(b)
        } else {
            return None;
        }
    } else if let Some(rest) = key_upper.strip_prefix('F')
        && let Ok(n) = rest.parse::<u32>()
        && (1..=24).contains(&n)
    {
        0x6F + n
    } else if let Some(rest) = key_upper.strip_prefix("NUM")
        && rest.len() == 1
        && rest.as_bytes()[0].is_ascii_digit()
    {
        0x60 + u32::from(rest.as_bytes()[0] - b'0')
    } else {
        named_vk(&key_upper)?
    };

    // Match C# KeyboardShortcut.IsValid: disallow F12 and Win+G.
    if vk == 0x7B || (mods == 8 && vk == 0x47) || !is_supported_vk(vk) {
        return None;
    }
    let is_text = matches!(
        vk,
        0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0xBA..=0xC0 | 0xDB..=0xDE | 0xE2 | 0x20 | 0x08 | 0x09 | 0x0D
    );
    if is_text && (mods & 11) == 0 {
        return None;
    }

    let key_label = key_name(vk)?;
    let mut out = String::with_capacity(24);
    let mut push_part = |s: &str| {
        if !out.is_empty() {
            out.push('+');
        }
        out.push_str(s);
    };
    if mods & 8 != 0 {
        push_part("Win");
    }
    if mods & 2 != 0 {
        push_part("Ctrl");
    }
    if mods & 1 != 0 {
        push_part("Alt");
    }
    if mods & 4 != 0 {
        push_part("Shift");
    }
    push_part(&key_label);
    Some(out)
}

fn named_vk(upper: &str) -> Option<u32> {
    Some(match upper {
        "BACKSPACE" => 0x08,
        "TAB" => 0x09,
        "ENTER" => 0x0D,
        "ESC" => 0x1B,
        "SPACE" => 0x20,
        "PAGEUP" => 0x21,
        "PAGEDOWN" => 0x22,
        "END" => 0x23,
        "HOME" => 0x24,
        "LEFT" => 0x25,
        "UP" => 0x26,
        "RIGHT" => 0x27,
        "DOWN" => 0x28,
        "INSERT" => 0x2D,
        "DELETE" => 0x2E,
        "PAUSE" => 0x13,
        "NUMMULTIPLY" => 0x6A,
        "NUMADD" => 0x6B,
        "NUMSUBTRACT" => 0x6D,
        "NUMDECIMAL" => 0x6E,
        "NUMDIVIDE" => 0x6F,
        "SEMICOLON" => 0xBA,
        "EQUALS" => 0xBB,
        "COMMA" => 0xBC,
        "MINUS" => 0xBD,
        "PERIOD" => 0xBE,
        "SLASH" => 0xBF,
        "GRAVE" => 0xC0,
        "LEFTBRACKET" => 0xDB,
        "BACKSLASH" => 0xDC,
        "RIGHTBRACKET" => 0xDD,
        "QUOTE" => 0xDE,
        "CAPSLOCK" => 0x14,
        "PRINTSCREEN" => 0x2C,
        "MENU" => 0x5D,
        "NUMLOCK" => 0x90,
        "SCROLLLOCK" => 0x91,
        "OEM102" => 0xE2,
        "BROWSERBACK" => 0xA6,
        "BROWSERFORWARD" => 0xA7,
        "BROWSERREFRESH" => 0xA8,
        "BROWSERSTOP" => 0xA9,
        "BROWSERSEARCH" => 0xAA,
        "BROWSERFAVORITES" => 0xAB,
        "BROWSERHOME" => 0xAC,
        "MUTE" => 0xAD,
        "VOLUMEDOWN" => 0xAE,
        "VOLUMEUP" => 0xAF,
        "MEDIANEXT" => 0xB0,
        "MEDIAPREVIOUS" => 0xB1,
        "MEDIASTOP" => 0xB2,
        "MEDIAPLAYPAUSE" => 0xB3,
        "LAUNCHMAIL" => 0xB4,
        "LAUNCHMEDIA" => 0xB5,
        "LAUNCHAPP1" => 0xB6,
        "LAUNCHAPP2" => 0xB7,
        _ => return None,
    })
}

fn key_name(vk: u32) -> Option<String> {
    if matches!(vk, 0x30..=0x39 | 0x41..=0x5A) {
        return Some((vk as u8 as char).to_string());
    }
    if matches!(vk, 0x60..=0x69) {
        return Some(format!("Num{}", vk - 0x60));
    }
    if matches!(vk, 0x70..=0x87) {
        return Some(format!("F{}", vk - 0x6F));
    }
    Some(
        match vk {
            0x08 => "Backspace",
            0x09 => "Tab",
            0x0D => "Enter",
            0x13 => "Pause",
            0x14 => "CapsLock",
            0x1B => "Esc",
            0x20 => "Space",
            0x21 => "PageUp",
            0x22 => "PageDown",
            0x23 => "End",
            0x24 => "Home",
            0x25 => "Left",
            0x26 => "Up",
            0x27 => "Right",
            0x28 => "Down",
            0x2C => "PrintScreen",
            0x2D => "Insert",
            0x2E => "Delete",
            0x5D => "Menu",
            0x6A => "NumMultiply",
            0x6B => "NumAdd",
            0x6D => "NumSubtract",
            0x6E => "NumDecimal",
            0x6F => "NumDivide",
            0x90 => "NumLock",
            0x91 => "ScrollLock",
            0xA6 => "BrowserBack",
            0xA7 => "BrowserForward",
            0xA8 => "BrowserRefresh",
            0xA9 => "BrowserStop",
            0xAA => "BrowserSearch",
            0xAB => "BrowserFavorites",
            0xAC => "BrowserHome",
            0xAD => "Mute",
            0xAE => "VolumeDown",
            0xAF => "VolumeUp",
            0xB0 => "MediaNext",
            0xB1 => "MediaPrevious",
            0xB2 => "MediaStop",
            0xB3 => "MediaPlayPause",
            0xB4 => "LaunchMail",
            0xB5 => "LaunchMedia",
            0xB6 => "LaunchApp1",
            0xB7 => "LaunchApp2",
            0xBA => "Semicolon",
            0xBB => "Equals",
            0xBC => "Comma",
            0xBD => "Minus",
            0xBE => "Period",
            0xBF => "Slash",
            0xC0 => "Grave",
            0xDB => "LeftBracket",
            0xDC => "Backslash",
            0xDD => "RightBracket",
            0xDE => "Quote",
            0xE2 => "Oem102",
            _ => return None,
        }
        .to_owned(),
    )
}

fn generate_profile_id() -> String {
    let seq = FALLBACK_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    format!("{pid:08x}-0000-4000-8000-{seq:012x}")
}

// ---------------------------------------------------------------------------
// Serde default/skip predicates
// ---------------------------------------------------------------------------

macro_rules! num_default_pred {
    ($($def_fn:ident, $pred_fn:ident : $ty:ty = $val:expr;)+) => {
        $(
            fn $def_fn() -> $ty { $val }
            fn $pred_fn(v: &$ty) -> bool { *v == $val }
        )+
    };
}

macro_rules! str_default_pred {
    ($($def_fn:ident, $pred_fn:ident = $val:expr;)+) => {
        $(
            fn $def_fn() -> String { $val.to_owned() }
            fn $pred_fn(s: &str) -> bool { s == $val }
        )+
    };
}

macro_rules! hex_default_pred {
    ($($def_fn:ident, $pred_fn:ident = $val:expr;)+) => {
        $(
            fn $def_fn() -> String { $val.to_owned() }
            fn $pred_fn(s: &str) -> bool { s.eq_ignore_ascii_case($val) }
        )+
    };
}

macro_rules! is_default_pred {
    ($($pred_fn:ident : $ty:ty = $val:expr;)+) => {
        $(
            fn $pred_fn(v: &$ty) -> bool { *v == $val }
        )+
    };
}

fn default_true() -> bool {
    true
}
fn is_true(v: &bool) -> bool {
    *v
}
fn is_false(v: &bool) -> bool {
    !*v
}
fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}
fn default_app_theme() -> ApplicationTheme {
    DEFAULT_APPLICATION_THEME
}
fn default_none_metric() -> String {
    "None".to_owned()
}

num_default_pred! {
    default_1, is_1_u8: u8 = 1;
    default_1_u32, is_1_u32: u32 = 1;
    default_2, is_2: u32 = 2;
    default_3, is_3: u32 = 3;
    default_4, is_4: i32 = 4;
    default_5_u8, is_5_u8: u8 = 5;
    default_6, is_6: u32 = 6;
    default_6_u8, is_6_u8: u8 = 6;
    default_8, is_8: u32 = 8;
    default_10, is_10: i32 = 10;
    default_30, is_30: u32 = 30;
    default_50, is_50: u32 = 50;
    default_100, is_100: u32 = 100;
    default_neg1, is_neg1: i32 = -1;
    default_0xff, is_0xff: u32 = 0xFF;
    default_follow_mode, is_follow_mode: i32 = -2;
}

is_default_pred! {
    is_default_app_theme: ApplicationTheme = DEFAULT_APPLICATION_THEME;
    is_default_temp_unit: TemperatureUnit = TemperatureUnit::Celsius;
    is_default_accent_mode: AccentColorMode = AccentColorMode::ThemeDefault;
    is_default_mode_key_behavior: ModeKeyBehaviorConfig = ModeKeyBehaviorConfig::Cycle;
    is_default_update_freq: UpdateCheckFrequency = UpdateCheckFrequency::Daily;
    is_default_overlay_theme: OverlayTheme = OverlayTheme::MatchApplication;
    is_default_orientation: OverlayOrientation = OverlayOrientation::Horizontal;
    is_default_fan_method: FanControlMethod = FanControlMethod::Software;
    is_default_fan_mode: FanControlMode = FanControlMode::Auto;
    is_default_response_mode: SoftwareFanResponseMode = SoftwareFanResponseMode::Balanced;
}

str_default_pred! {
    default_language, is_default_language = "en-US";
    default_effect_tag, is_default_effect_tag = "MODE";
    default_preset_theme, is_default_preset_theme = "Mode";
    default_left, is_left = "Left";
    default_top, is_top = "Top";
}

hex_default_pred! {
    default_accent_hex, is_default_accent_hex = DEFAULT_ACCENT_HEX;
    default_black_hex, is_black_hex = "#000000";
    default_overlay_text_hex, is_overlay_text_hex = "#F5F5F7";
    default_cyan_hex, is_cyan_hex = "#00E5FF";
    default_secondary_hex, is_secondary_hex = "#FF0080";
    default_third_hex, is_third_hex = "#8C00FF";
    default_fourth_hex, is_fourth_hex = "#00FF3C";
}

const DEFAULT_OVERLAY_SLOTS: [(i32, &str, &str, bool); 8] = [
    (0, "Usage", "Usage", false),
    (1, "Temperature", "Temperature", false),
    (2, "Effective Clock", "Clock", false),
    (3, "Voltage", "Voltage", false),
    (4, "Power", "Power", true),
    (5, "Memory", "Memory", false),
    (6, "Memory Speed", "Memory Speed", false),
    (7, "Fan Speed", "Fan Speed", false),
];

fn is_default_overlay_slots(slots: &[OverlaySlot]) -> bool {
    slots.len() == DEFAULT_OVERLAY_SLOTS.len()
        && slots
            .iter()
            .zip(DEFAULT_OVERLAY_SLOTS)
            .all(|(s, (col, cpu, gpu, show_graph))| {
                s.row == Some(0)
                    && s.column == Some(col)
                    && s.cpu_metric == cpu
                    && s.gpu_metric == gpu
                    && s.show_graph == show_graph
            })
}
fn pk_games() -> u32 {
    u32::from(b'G')
}
fn pk_overlay() -> u32 {
    u32::from(b'R')
}
fn pk_eco() -> u32 {
    u32::from(b'1')
}
fn pk_quiet() -> u32 {
    u32::from(b'2')
}
fn pk_balanced() -> u32 {
    u32::from(b'3')
}
fn pk_performance() -> u32 {
    u32::from(b'4')
}
fn pk_turbo() -> u32 {
    u32::from(b'5')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    #[test]
    fn zero_alloc_is_default_matches_structural_equality() {
        assert!(GeneralPreferences::default().is_default());
        assert!(DisplayPreferences::default().is_default());
        assert!(BatteryPreferences::default().is_default());
        assert!(PredatorShortcutKeys::default().is_default());
        assert!(HotkeyPreferences::default().is_default());
        assert!(OverlayPreferences::default().is_default());
        assert!(ProfilesSection::default().is_default());
        assert!(ModeProfile::default().is_default());
        assert!(ModeTuningProfile::default().is_default());
        assert!(ModeFanProfile::default().is_default());
        assert!(SessionSection::default().is_default());
        assert!(LightingSection::default().is_default());
        assert!(KeyboardLightingConfig::default().is_default());
        assert!(CoverLightingConfig::default().is_default());

        let g = GeneralPreferences {
            debug_logging: true,
            ..Default::default()
        };
        assert!(!g.is_default());

        let mut o = OverlayPreferences::default();
        o.slots[0].show_graph = true;
        assert!(!o.is_default());
        assert!(o.slots[4].cpu_metric == "Power" && o.slots[4].show_graph);

        let k = KeyboardLightingConfig {
            zone4_color_hex: "#112233".to_owned(),
            ..Default::default()
        };
        assert!(!k.is_default());

        let mut l = LightingSection::default();
        l.cover.sync_with_keyboard = true;
        assert!(!l.is_default());

        let mut p = ProfilesSection::default();
        p.turbo.fan.native_filter_enabled = false;
        assert!(!p.is_default());
    }

    #[test]
    fn failed_flush_defers_retries_and_retains_latest_changes() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("preysense-retry-{}-{nanos}", std::process::id()));
        let path = dir.join(CONFIG_FILE_NAME);
        let (store, _) = ConfigurationStore::open(&path).unwrap();
        // Make the parent a file so even an elevated test process cannot write.
        fs::write(&dir, b"block").unwrap();
        let now = Instant::now();
        store.mark_dirty_update(now, |cfg| cfg.overlay.enabled = true).unwrap();
        let due = store.next_flush_deadline().unwrap();
        assert!(store.flush_if_due(due).is_err());
        let retry = store.next_flush_deadline().unwrap();
        assert!(retry >= due + std::time::Duration::from_secs(5));
        store.mark_dirty_update(due, |cfg| cfg.overlay.scale_percent = 120).unwrap();
        assert_eq!(store.next_flush_deadline(), Some(retry));
        assert_eq!(store.flush_if_due(due).unwrap(), AtomicWriteOutcome::SkippedUnchanged);
        fs::remove_file(&dir).unwrap();
        assert_eq!(store.flush_if_due(retry).unwrap(), AtomicWriteOutcome::Written);
        assert_eq!(store.next_flush_deadline(), None);
        let (saved, _) = parse_config_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(saved.overlay.enabled);
        assert_eq!(saved.overlay.scale_percent, 120);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn signed_position_adjustments_round_trip_independently_of_drag_offsets() {
        let mut cfg = PreySenseConfigV5::default();
        cfg.overlay.position_offset_x = -52;
        cfg.overlay.position_offset_y = 23;
        let saved = cfg.to_pretty_json().unwrap();
        let restored = parse_config_str(&saved).unwrap().0.overlay;
        assert_eq!(restored, cfg.overlay);
        assert_eq!((restored.offset_x, restored.offset_y), (10, 10));
    }

    #[test]
    fn v5_overlay_theme_falls_back_and_sparse_designs_round_trip() {
        let (cfg, report) = parse_config_str(r#"{"SchemaVersion":5,"Overlay":{
            "Theme":"FutureTheme", "ActivePreset":"my_panel",
            "PresetOverrides":{"empty":{}, "panel":{"ShowLabels":false,"Theme":"FutureTheme"}},
            "CustomPresets":[{"Id":"my_panel","Name":"My Panel","BasePreset":"panel","Overrides":{"EntryGapPixels":0}}]
        }}"#).unwrap();
        assert!(report.is_none());
        assert_eq!(cfg.overlay.theme, OverlayTheme::MatchApplication);
        let value = serde_json::to_value(&cfg).unwrap();
        assert_eq!(value["Overlay"]["PresetOverrides"], serde_json::json!({
            "panel":{"ShowLabels":false,"Theme":"MatchApplication"}
        }));
        assert_eq!(value["Overlay"]["CustomPresets"][0]["Overrides"], serde_json::json!({"EntryGapPixels":0}));
        assert_eq!(parse_config_str(&cfg.to_pretty_json().unwrap()).unwrap().0, cfg);
        assert!(serde_json::to_value(PreySenseConfigV5::default()).unwrap().get("Overlay").is_none());
        assert!(parse_config_str(r#"{"SchemaVersion":5,"Overlay":{"PresetOverrides":{"panel":{"ScalePercent":49}}}}"#).is_err());
        assert!(parse_config_str(r#"{"SchemaVersion":5,"Overlay":{"CustomPresets":[{"Id":"id","Name":"name","BasePreset":"panel","Overrides":{"Slots":[]}}]}}"#).is_err());
    }

    #[test]
    fn rollback_strips_reserved_extensions_case_insensitively() {
        let mut cfg = PreySenseConfigV5::default();
        cfg.extra.insert("discoveryHints".into(), Value::Null);
        cfg.extra.insert("Hotkeys".into(), serde_json::json!({"Lighting":{}}));
        cfg.general.extra.insert("ReducedMotion".into(), Value::Bool(true));
        cfg.hotkeys.extra.insert("LIGHTING".into(), Value::Null);
        cfg.overlay.active_preset = Some("panel".into());
        for key in ["activePreset", "PresetOverrides", "CustomPresets", "Other"] {
            cfg.overlay.extra.insert(key.into(), Value::Bool(true));
        }
        let v4 = cfg.to_v4_value().unwrap();
        assert!(v4.get("discoveryHints").is_none());
        assert!(v4.get("Hotkeys").is_none());
        assert!(v4["General"].get("ReducedMotion").is_none());
        assert!(v4["General"]["Hotkeys"].get("LIGHTING").is_none());
        for key in ["ActivePreset", "activePreset", "PresetOverrides", "CustomPresets"] {
            assert!(v4["Overlay"].get(key).is_none());
        }
        assert_eq!(v4["Overlay"]["Other"], true);
    }

    #[test]
    fn coalesced_store_skips_noop_and_reverted_preference_updates() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "preysense-cfg-unit-{}-{nanos:x}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join(CONFIG_FILE_NAME);

        let (store, _) = ConfigurationStore::open(&path).expect("open store");
        let t0 = Instant::now();
        store
            .mark_dirty_update(t0, |cfg| {
                cfg.general.theme = ApplicationTheme::Midnight;
            })
            .expect("initial dirty update");
        assert_eq!(
            store.flush().expect("flush initial"),
            AtomicWriteOutcome::Written
        );
        let rev_after_flush = store.revision();
        assert_eq!(rev_after_flush, store.persisted_revision());
        assert_eq!(store.read(|c| c.general.theme), ApplicationTheme::Midnight);

        // No-op preference update must not dirty the coalescer or write to disk.
        store
            .mark_dirty_update(t0, |cfg| {
                cfg.general.theme = ApplicationTheme::Midnight;
            })
            .expect("noop dirty update");
        assert_eq!(store.revision(), rev_after_flush);
        assert_eq!(
            store.flush().expect("noop flush"),
            AtomicWriteOutcome::SkippedUnchanged
        );

        // A -> B -> A before flush must produce byte-identical JSON and skip disk write.
        store
            .mark_dirty_update(t0, |cfg| {
                cfg.general.theme = ApplicationTheme::Nord;
            })
            .expect("change to Nord");
        store
            .mark_dirty_update(t0, |cfg| {
                cfg.general.theme = ApplicationTheme::Midnight;
            })
            .expect("revert to Midnight");
        assert_eq!(
            store.flush().expect("reverted flush"),
            AtomicWriteOutcome::SkippedUnchanged
        );

        // Direct no-op update() also reuses cached JSON and skips writing to disk.
        assert_eq!(
            store
                .update(|cfg| {
                    cfg.general.theme = ApplicationTheme::Midnight;
                })
                .expect("noop update"),
            AtomicWriteOutcome::SkippedUnchanged
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_snapshot_reuses_allocation_and_isolates_stale_readers() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("preysense-shared-{}-{nanos}", std::process::id()));
        let path = dir.join(CONFIG_FILE_NAME);
        let (store, _) = ConfigurationStore::open(&path).unwrap();
        store.update(|cfg| cfg.general.theme = ApplicationTheme::Midnight).unwrap();

        let first = store.shared_snapshot();
        assert!(Arc::ptr_eq(&first, &store.shared_snapshot()));
        assert_eq!(*first, store.snapshot());

        // No-op writes and flushes keep the same allocation.
        store.update(|cfg| cfg.general.theme = ApplicationTheme::Midnight).unwrap();
        store.mark_dirty_update(Instant::now(), |_| {}).unwrap();
        store.set_steam_grid_db_api_key(None).unwrap();
        assert!(Arc::ptr_eq(&first, &store.shared_snapshot()));

        store.update(|cfg| cfg.general.theme = ApplicationTheme::Nord).unwrap();
        let second = store.shared_snapshot();
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(first.general.theme, ApplicationTheme::Midnight);
        assert_eq!(second.general.theme, ApplicationTheme::Nord);

        store
            .mark_dirty_update(Instant::now(), |cfg| cfg.general.theme = ApplicationTheme::Midnight)
            .unwrap();
        let third = store.shared_snapshot();
        assert_eq!(second.general.theme, ApplicationTheme::Nord);
        assert_eq!(third.general.theme, ApplicationTheme::Midnight);
        store.flush().unwrap();
        assert!(Arc::ptr_eq(&third, &store.shared_snapshot()));

        store.set_steam_grid_db_api_key(Some("synthetic-key")).unwrap();
        let sealed = store.shared_snapshot();
        assert!(third.games.steam_grid_db_api_key_protected.is_none());
        assert!(sealed.games.steam_grid_db_api_key_protected.is_some());
        store.set_steam_grid_db_api_key(None).unwrap();
        let cleared = store.shared_snapshot();
        assert!(sealed.games.steam_grid_db_api_key_protected.is_some());
        assert!(cleared.games.steam_grid_db_api_key_protected.is_none());
        assert_eq!(*cleared, store.snapshot());

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn discovery_hints_omitted_when_empty_fingerprinted_and_excluded_from_v4_export() {
        let empty = PreySenseConfigV5::default();
        let json = empty.to_pretty_json().expect("serialize empty");
        assert!(!json.contains("DiscoveryHints"));
        assert!(
            !empty
                .discovery_hints
                .matches_fingerprint("PHN16S-71|1.0|1.08")
        );

        let cfg = PreySenseConfigV5 {
            discovery_hints: DiscoveryHintsSection {
                firmware_fingerprint: "PHN16S-71|V1.12|1.08".to_owned(),
                lighting_device_tabs: vec!["Keyboard".to_owned(), "CoverLogo".to_owned()],
                keyboard_zone_count: Some(4),
                supported_power_modes: vec![0, 1, 4, 5, 6],
            },
            ..Default::default()
        };
        assert!(
            cfg.discovery_hints
                .matches_fingerprint("PHN16S-71|V1.12|1.08")
        );
        assert!(
            !cfg.discovery_hints
                .matches_fingerprint("PHN16S-71|V1.13|1.08")
        );
        let pretty = cfg.to_pretty_json().expect("serialize with hints");
        assert!(pretty.contains("\"DiscoveryHints\""));
        let parsed: PreySenseConfigV5 =
            serde_json::from_str(&pretty).expect("deserialize with hints");
        assert_eq!(parsed.discovery_hints, cfg.discovery_hints);
        let v4 = cfg.export_to_v4_json().expect("export v4");
        assert!(!v4.contains("DiscoveryHints"));
        let err = parse_config_str(r#"{"SchemaVersion":0}"#).unwrap_err();
        assert!(matches!(err, ConfigError::UnsupportedOlderSchema(0)));
    }

    #[test]
    fn lighting_hotkeys_omitted_when_default_preserved_when_disabled_and_deduped_when_active() {
        let empty = PreySenseConfigV5::default();
        let json = empty.to_pretty_json().expect("serialize empty");
        assert!(!json.contains("Hotkeys"));
        assert!(!json.contains("CustomEnabled"));

        let mut cfg = PreySenseConfigV5::default();
        cfg.hotkeys.overlay = SparseField::Value("Ctrl+Alt+O".to_owned());
        cfg.hotkeys.lighting.set_device_shortcut(
            "light_bar",
            false,
            SparseField::Value("Ctrl+Alt+O".to_owned()),
        );
        cfg.hotkeys.lighting.set_device_shortcut(
            "light_bar",
            true,
            SparseField::Value("Ctrl+Alt+Home".to_owned()),
        );
        cfg.hotkeys.lighting.mode = BrightnessShortcutMode::Independent;
        // Disabled: duplicate stays preserved without stripping.
        cfg.hotkeys.normalize();
        assert_eq!(
            cfg.hotkeys
                .lighting
                .pair_for_device("light_bar")
                .unwrap()
                .decrease,
            SparseField::Value("Ctrl+Alt+O".to_owned())
        );

        // Enabled: conflict against active global shortcut is stripped.
        cfg.hotkeys.lighting.custom_enabled = true;
        cfg.hotkeys.normalize();
        let bar = cfg.hotkeys.lighting.pair_for_device("light_bar").unwrap();
        assert!(bar.decrease.is_absent());
        assert_eq!(
            bar.increase,
            SparseField::Value("Ctrl+Alt+Home".to_owned())
        );

        // Round-trips cleanly in SchemaVersion 5 JSON.
        let pretty = cfg.to_pretty_json().expect("serialize lighting hotkeys");
        let parsed: PreySenseConfigV5 =
            serde_json::from_str(&pretty).expect("deserialize lighting hotkeys");
        assert_eq!(parsed.hotkeys.lighting, cfg.hotkeys.lighting);
    }

    #[test]
    fn dusk_round_trips_without_renumbering_existing_v5_themes() {
        for (idx, expected) in [
            (9, ApplicationTheme::Obsidian),
            (12, ApplicationTheme::Paper),
            (14, ApplicationTheme::Dusk),
        ] {
            let raw = format!(r#"{{"SchemaVersion":5,"General":{{"Theme":{idx}}}}}"#);
            let (cfg, _) = parse_config_str(&raw).unwrap();
            assert_eq!(cfg.general.theme, expected);
            let saved = serde_json::to_string(&cfg).unwrap();
            assert_eq!(parse_config_str(&saved).unwrap().0.general.theme, expected);
        }
    }

    #[test]
    fn v4_theme_migration_preserves_numeric_indices_9_to_14() {
        for (idx, expected) in [
            (9, ApplicationTheme::Dusk),
            (10, ApplicationTheme::Obsidian),
            (11, ApplicationTheme::Ember),
            (12, ApplicationTheme::Forest),
            (13, ApplicationTheme::Paper),
        ] {
            let raw = format!(r#"{{"SchemaVersion":4,"General":{{"Theme":{idx}}}}}"#);
            let (cfg, _) = parse_config_str(&raw).unwrap();
            assert_eq!(cfg.general.theme, expected, "v4 theme index {idx}");
        }

        let custom_v4 = r##"{
            "SchemaVersion": 4,
            "General": {
                "Theme": 14,
                "CustomTheme": {
                    "Background": "#101010",
                    "Surface": "#181818",
                    "Control": "#202020",
                    "Text": "#F5F5F5",
                    "Secondary": "#C0C0C0",
                    "Border": "#333333",
                    "Accent": "#00AEC7"
                }
            }
        }"##;
        let (custom_cfg, _) = parse_config_str(custom_v4).unwrap();
        assert_eq!(custom_cfg.general.theme, ApplicationTheme::Custom);
        assert!(custom_cfg.general.custom_theme.is_some());
    }

    #[test]
    fn v4_migration_rejects_truncating_integers_and_normalizes_fan_bounds() {
        assert!(parse_config_str(r#"{"SchemaVersion":4,"Session":{"ActivePowerMode":256}}"#).is_err());
        assert!(
            parse_config_str(
                r#"{"SchemaVersion":4,"Games":{"Profiles":[{"Id":"1","PowerMode":256}]}}"#
            )
            .is_err()
        );
        assert!(
            parse_config_str(r#"{"SchemaVersion":4,"Tuning":{"Balanced":{"CpuBoostMode":256}}}"#)
                .is_err()
        );
        assert!(
            parse_config_str(
                r#"{"SchemaVersion":4,"Fans":{"Calibration":{"CpuMeasuredMaxRpm":4294970000}}}"#
            )
            .is_err()
        );

        let (sat_cfg, _) = parse_config_str(
            r#"{"SchemaVersion":4,"Tuning":{"Balanced":{"CpuPl1Watts":4294967306}}}"#,
        )
        .unwrap();
        assert_eq!(
            sat_cfg.profiles.balanced.tuning.cpu_pl1_watts,
            SparseOverride::Value(USER_POWER_LIMIT_MAX_WATTS)
        );

        let bad_fan = r#"{
            "SchemaVersion": 4,
            "Fans": {
                "Balanced": {
                    "NativeLeadInPercent": 150,
                    "NativeTransitionCounter": 0,
                    "NativeStages": [{
                        "CpuRiseC": 50, "CpuFallC": 45, "GpuRiseC": 50, "GpuFallC": 45,
                        "CpuTargetRpm": 2500, "GpuTargetRpm": 2500,
                        "TransitionCounter": 3, "FilterEnabled": true
                    }],
                    "SoftwareCoolingPoints": [{
                        "CpuTempC": 65540, "GpuTempC": 60,
                        "CpuTargetRpm": 70000, "GpuTargetRpm": 3000
                    }]
                }
            }
        }"#;
        let (fan_cfg, report) = parse_config_str(bad_fan).unwrap();
        assert!(fan_cfg.profiles.balanced.fan.software_curve.is_none());
        assert_eq!(fan_cfg.profiles.balanced.fan.native_lead_in_percent, 100);
        assert_eq!(fan_cfg.profiles.balanced.fan.native_transition_counter, 1);
        assert!(
            report
                .unwrap()
                .warnings
                .iter()
                .any(|w| w.contains("SoftwareCoolingPoints was invalid"))
        );
    }

    #[test]
    fn v4_rollback_export_unwraps_fans_extra_and_raw_tuning_fallbacks() {
        let v4_in = r#"{
            "SchemaVersion": 4,
            "Tuning": {
                "CpuThermalLimit": "not-an-object",
                "ProcessorPolicySnapshot": "not-an-object",
                "IntelEpoOverride": "not-an-object",
                "KeepTuning": true
            },
            "Fans": {
                "FutureFanFlag": "keep-in-fans",
                "Calibration": {
                    "CpuMeasuredMaxRpm": 5200,
                    "FutureCalFlag": 7
                }
            }
        }"#;
        let (v5, _) = parse_config_str(v4_in).unwrap();
        let exported = v5.export_to_v4_json().unwrap();
        let val: Value = serde_json::from_str(&exported).unwrap();

        assert_eq!(val["Fans"]["FutureFanFlag"], "keep-in-fans");
        assert_eq!(val["Fans"]["Calibration"]["FutureCalFlag"], 7);
        assert!(val["Tuning"].get("_v4FansExtra").is_none());
        assert!(val["Tuning"].get("_v4FansCalibrationExtra").is_none());
        assert!(val["Tuning"].get("_v4RawCpuThermalLimit").is_none());
        assert_eq!(val["Tuning"]["CpuThermalLimit"], "not-an-object");
        assert_eq!(val["Tuning"]["ProcessorPolicySnapshot"], "not-an-object");
        assert_eq!(val["Tuning"]["IntelEpoOverride"], "not-an-object");
        assert_eq!(val["Tuning"]["KeepTuning"], true);
        assert!(val["Session"].get("_v4RawProcessorPolicySnapshot").is_none());
        assert!(val["Session"].get("_v4RawIntelEpoOverride").is_none());
    }

    #[test]
    fn durable_update_and_api_key_leave_memory_unchanged_on_io_failure() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("preysense-durable-fail-{}-{nanos}", std::process::id()));
        let path = dir.join(CONFIG_FILE_NAME);
        let (store, _) = ConfigurationStore::open(&path).unwrap();
        // Make parent a regular file so atomic writes fail deterministically even when elevated.
        fs::write(&dir, b"block").unwrap();

        let before = store.shared_snapshot();
        let before_rev = store.revision();
        let before_persisted = store.persisted_revision();

        assert!(store.update(|cfg| cfg.general.theme = ApplicationTheme::Ember).is_err());
        assert!(Arc::ptr_eq(&before, &store.shared_snapshot()));
        assert_eq!(store.read(|c| c.general.theme), DEFAULT_APPLICATION_THEME);
        assert_eq!(store.revision(), before_rev);
        assert_eq!(store.persisted_revision(), before_persisted);
        assert_eq!(store.next_flush_deadline(), None);

        assert!(store.set_steam_grid_db_api_key(Some("fail-secret-123")).is_err());
        assert!(store.read(|c| c.games.steam_grid_db_api_key_protected.is_none()));
        assert_eq!(store.read_steam_grid_db_api_key().unwrap(), None);
        assert_eq!(store.next_flush_deadline(), None);

        // Once writable again, a flush must NOT persist the previously failed updates.
        fs::remove_file(&dir).unwrap();
        assert_eq!(store.flush().unwrap(), AtomicWriteOutcome::SkippedUnchanged);
        assert!(!path.exists());

        // Succeed once, then ensure a failed clear preserves the existing encrypted key & cache.
        store.set_steam_grid_db_api_key(Some("saved-secret-456")).unwrap();
        assert_eq!(
            store.read_steam_grid_db_api_key().unwrap().as_deref(),
            Some("saved-secret-456")
        );
        let saved_blob = store.read(|c| c.games.steam_grid_db_api_key_protected.clone());
        let saved_cfg = store.shared_snapshot();

        fs::remove_dir_all(&dir).unwrap();
        fs::write(&dir, b"block").unwrap();
        assert!(store.set_steam_grid_db_api_key(None).is_err());
        assert!(Arc::ptr_eq(&saved_cfg, &store.shared_snapshot()));
        assert_eq!(
            store.read(|c| c.games.steam_grid_db_api_key_protected.clone()),
            saved_blob
        );
        assert_eq!(
            store.read_steam_grid_db_api_key().unwrap().as_deref(),
            Some("saved-secret-456")
        );

        let _ = fs::remove_file(&dir);
    }

    #[test]
    fn mark_dirty_update_seals_plaintext_api_key_and_never_persists_plaintext() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("preysense-dirty-key-{}-{nanos}", std::process::id()));
        let path = dir.join(CONFIG_FILE_NAME);
        let (store, _) = ConfigurationStore::open(&path).unwrap();

        store
            .mark_dirty_update(Instant::now(), |cfg| {
                cfg.games
                    .extra
                    .insert("SteamGridDbApiKey".to_owned(), Value::from("dirty-secret-789"));
            })
            .unwrap();
        assert_eq!(store.flush().unwrap(), AtomicWriteOutcome::Written);

        let on_disk = fs::read_to_string(&path).unwrap();
        assert!(!on_disk.contains("dirty-secret-789"));
        assert!(on_disk.contains("SteamGridDbApiKeyProtected"));
        assert_eq!(
            store.read_steam_grid_db_api_key().unwrap().as_deref(),
            Some("dirty-secret-789")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn three_way_merge_preserves_concurrent_update_and_dirty_edits() {
        let base = PreySenseConfigV5::default();
        let mut ours = base.clone();
        ours.general.theme = ApplicationTheme::Midnight;
        ours.overlay.active_preset = Some("compact".to_owned());

        let mut theirs = base.clone();
        theirs.display.auto_refresh_rate = true;
        theirs.overlay.enabled = true;

        let merged = merge_configs_three_way(&base, &ours, &theirs).expect("merge succeeds");
        assert_eq!(merged.general.theme, ApplicationTheme::Midnight);
        assert_eq!(merged.overlay.active_preset.as_deref(), Some("compact"));
        assert!(merged.display.auto_refresh_rate);
        assert!(merged.overlay.enabled);
    }
}
