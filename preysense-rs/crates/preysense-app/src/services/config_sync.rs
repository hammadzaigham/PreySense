//! Bridge between `preysense_config::schema::PreySenseConfigV5` /
//! `ConfigurationStore` and `crate::app_state::AppState`.
//! Keeps configuration persistence sparse (`SchemaVersion = 5`), coalesced,
//! and strictly separated from live runtime telemetry.

use std::path::{Path, PathBuf};
use std::time::Instant;

use preysense_config::atomic::AtomicWriteOutcome;
use preysense_config::schema::{
    CONFIG_FILE_NAME, ConfigError, ConfigurationStore, PreySenseConfigV5,
};
use preysense_contracts::{ConfigMigrationReport, PowerMode, PowerSourceKind};
use preysense_defs::CONFIG_SCHEMA_VERSION;

use crate::app_state::{AppState, DirtySections};

/// Resolves the canonical portable `preysense.json` path beside `PreySense.exe`.
pub fn portable_config_path_for_exe(exe_path: &Path) -> PathBuf {
    exe_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map_or_else(
            || PathBuf::from(CONFIG_FILE_NAME),
            |dir| dir.join(CONFIG_FILE_NAME),
        )
}

/// Converts a config mode byte (`0/1/4/5/6`) to `PowerMode`, falling back to `Balanced`.
pub fn power_mode_from_byte(raw: u8) -> PowerMode {
    PowerMode::from_wmi_byte(raw).unwrap_or(PowerMode::Balanced)
}

/// Applies persisted `PreySenseConfigV5` fields into `AppState` without triggering
/// hardware writes or serializing runtime telemetry.
pub fn apply_config_to_app_state(cfg: &PreySenseConfigV5, state: &mut AppState) {
    state.theme = cfg.general.theme;
    state.temperature_unit = cfg.general.temperature_unit;
    state.active_mode = power_mode_from_byte(cfg.session.active_power_mode);
    state.dashboard_model.active_mode = state.active_mode;
    state.overlay_appearance.theme = cfg.overlay.theme;
    state.dirty = state
        .dirty
        .union(DirtySections::DASHBOARD_HEADER)
        .union(DirtySections::DASHBOARD_MODE_TILES)
        .union(DirtySections::SETTINGS_WINDOW)
        .union(DirtySections::OVERLAY_WINDOW);
}

/// Writes persistent user preferences and session selections from `AppState`
/// into a `PreySenseConfigV5` draft, leaving hardware calibration, unknown fields,
/// and inactive per-mode settings completely untouched.
pub fn sync_app_state_to_config(state: &AppState, cfg: &mut PreySenseConfigV5) {
    cfg.schema_version = CONFIG_SCHEMA_VERSION;
    cfg.general.theme = state.theme;
    cfg.general.temperature_unit = state.temperature_unit;
    cfg.session.active_power_mode = state.active_mode.to_wmi_byte();
    match state.power_source {
        PowerSourceKind::Ac => {
            cfg.session.ac_power_mode = state.active_mode.to_wmi_byte();
        }
        PowerSourceKind::Battery => {
            cfg.session.battery_power_mode = state.active_mode.to_wmi_byte();
        }
        PowerSourceKind::Unknown => {}
    }
    cfg.overlay.theme = state.overlay_appearance.theme;
}

/// Managed session wrapper owning `ConfigurationStore` and recording any
/// one-time `SchemaVersion = 4 -> 5` migration report for logging/UI display.
#[derive(Debug)]
pub struct ConfigSession {
    store: ConfigurationStore,
    migration_report: Option<ConfigMigrationReport>,
}

impl ConfigSession {
    /// Opens `preysense.json`, preserving unknown/older/future schemas untouched on error.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, ConfigError> {
        let (store, migration_report) = ConfigurationStore::open(path)?;
        Ok(Self {
            store,
            migration_report,
        })
    }

    pub fn store(&self) -> &ConfigurationStore {
        &self.store
    }

    pub fn migration_report(&self) -> Option<&ConfigMigrationReport> {
        self.migration_report.as_ref()
    }

    /// Loads the current sparse v5 snapshot into `state`.
    pub fn hydrate(&self, state: &mut AppState) {
        let snapshot = self.store.snapshot();
        apply_config_to_app_state(&snapshot, state);
    }

    /// Records user/session edits in memory for scheduler-driven coalesced flushing.
    pub fn mark_dirty_from_state(&self, state: &AppState, now: Instant) -> Result<(), ConfigError> {
        self.store.mark_dirty_update(now, |cfg| {
            sync_app_state_to_config(state, cfg);
        })
    }

    /// Durably flushes any pending coalesced changes to disk.
    pub fn flush(&self) -> Result<AtomicWriteOutcome, ConfigError> {
        self.store.flush()
    }

    /// Exports representable settings back to C#-compatible `SchemaVersion = 4` JSON.
    pub fn export_v4_rollback(
        &self,
        destination: &Path,
    ) -> Result<AtomicWriteOutcome, ConfigError> {
        self.store.export_v4(destination)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_contracts::{ApplicationTheme, OverlayTheme, TemperatureUnit};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("preysense_cfg_sync_{tag}_{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn hydrates_coalesces_persists_and_exports_v4_without_mutating_calibration() {
        let dir = temp_dir("roundtrip");
        let cfg_path = dir.join("preysense.json");
        let session = ConfigSession::open(&cfg_path).expect("open fresh v5 store");

        // Seed calibration data to ensure AppState sync never wipes it.
        session
            .store()
            .update(|cfg| {
                cfg.calibration.gpu_base_power_watts = Some(115);
            })
            .expect("seed calibration");

        let mut state = AppState::new();
        state.theme = ApplicationTheme::Midnight;
        state.temperature_unit = TemperatureUnit::Fahrenheit;
        state.active_mode = PowerMode::Turbo;
        state.power_source = PowerSourceKind::Ac;
        state.overlay_appearance.theme = OverlayTheme::Amber;

        session
            .mark_dirty_from_state(&state, Instant::now())
            .expect("mark dirty");
        let outcome = session.flush().expect("flush");
        assert_eq!(outcome, AtomicWriteOutcome::Written);

        let reloaded = ConfigSession::open(&cfg_path).expect("reload v5 store");
        let snap = reloaded.store().snapshot();
        assert_eq!(snap.schema_version, CONFIG_SCHEMA_VERSION);
        assert_eq!(snap.general.theme, ApplicationTheme::Midnight);
        assert_eq!(snap.general.temperature_unit, TemperatureUnit::Fahrenheit);
        assert_eq!(
            snap.session.active_power_mode,
            PowerMode::Turbo.to_wmi_byte()
        );
        assert_eq!(snap.session.ac_power_mode, PowerMode::Turbo.to_wmi_byte());
        assert_eq!(snap.overlay.theme, OverlayTheme::Amber);
        assert_eq!(snap.calibration.gpu_base_power_watts, Some(115));

        let v4_path = dir.join("rollback.v4.json");
        reloaded
            .export_v4_rollback(&v4_path)
            .expect("export v4 rollback");
        let v4_text = fs::read_to_string(&v4_path).expect("read v4");
        assert!(v4_text.contains("\"SchemaVersion\": 4"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_future_schema_without_modifying_file() {
        let dir = temp_dir("future");
        let cfg_path = dir.join("preysense.json");
        let raw = r#"{"SchemaVersion": 99, "FutureField": true}"#;
        fs::write(&cfg_path, raw).expect("write future config");

        assert!(ConfigSession::open(&cfg_path).is_err());
        assert_eq!(fs::read_to_string(&cfg_path).expect("read back"), raw);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_portable_config_next_to_exe() {
        assert_eq!(
            portable_config_path_for_exe(Path::new(r"D:\Apps\PreySense\PreySense.exe")),
            PathBuf::from(r"D:\Apps\PreySense\preysense.json")
        );
    }
}
