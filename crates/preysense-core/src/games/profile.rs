//! Game profile model, path normalization, and pre-game power-mode session tracker.

use std::path::Path;

use preysense_contracts::{FanControlMode, PowerMode};

/// Storefront/launcher origin for a game profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GameStorePlatform {
    Epic,
    Gog,
    Xbox,
    Steam,
    Standalone,
}

impl GameStorePlatform {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Epic => "Epic",
            Self::Gog => "Gog",
            Self::Xbox => "Xbox",
            Self::Steam => "Steam",
            Self::Standalone => "Standalone",
        }
    }
}

/// Returns true for canonical supported Acer WMI power mode bytes (`0, 1, 4, 5, 6`).
pub const fn is_supported_power_mode(mode: u8) -> bool {
    PowerMode::from_wmi_byte(mode).is_some()
}

/// Per-game operating mode and optional performance tuning profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameProfile {
    pub id: String,
    pub executable_path: String,
    pub display_name: String,
    pub power_mode: u8,
    pub enabled: bool,
    pub is_favorite: bool,
    pub date_added_unix_ms: Option<i64>,
    pub last_played_unix_ms: Option<i64>,
    pub apply_windows_power_mode: bool,
    pub windows_power_mode: Option<u8>,
    pub apply_fan_override: bool,
    pub fan_mode: FanControlMode,
    pub apply_cpu_limits: bool,
    pub cpu_pl1_watts: Option<i32>,
    pub cpu_pl2_watts: Option<i32>,
    pub tau_seconds: Option<i32>,
    pub apply_gpu_limits: bool,
    pub gpu_power_cap_watts: Option<i32>,
    pub apply_cpu_boost: bool,
    pub cpu_boost_mode: Option<i32>,
    pub apply_cpu_processor_policy: bool,
    pub cpu_p_core_max_frequency_mhz: Option<i32>,
    pub cpu_e_core_max_frequency_mhz: Option<i32>,
    pub runtime_executables: Vec<String>,
    pub launch_target: Option<String>,
    pub launch_arguments: Option<String>,
    pub working_directory: Option<String>,
    pub run_as_administrator: bool,
    pub steam_app_id: Option<i32>,
    pub store: Option<GameStorePlatform>,
    pub store_id: Option<String>,
    pub install_directory: Option<String>,
    pub custom_artwork_path: Option<String>,
    pub cached_artwork_path: Option<String>,
    pub cached_landscape_artwork_path: Option<String>,
}

impl Default for GameProfile {
    fn default() -> Self {
        Self {
            id: String::new(),
            executable_path: String::new(),
            display_name: String::new(),
            power_mode: PowerMode::Turbo.to_wmi_byte(),
            enabled: true,
            is_favorite: false,
            date_added_unix_ms: None,
            last_played_unix_ms: None,
            apply_windows_power_mode: false,
            windows_power_mode: None,
            apply_fan_override: false,
            fan_mode: FanControlMode::Auto,
            apply_cpu_limits: false,
            cpu_pl1_watts: None,
            cpu_pl2_watts: None,
            tau_seconds: None,
            apply_gpu_limits: false,
            gpu_power_cap_watts: None,
            apply_cpu_boost: false,
            cpu_boost_mode: None,
            apply_cpu_processor_policy: false,
            cpu_p_core_max_frequency_mhz: None,
            cpu_e_core_max_frequency_mhz: None,
            runtime_executables: Vec::new(),
            launch_target: None,
            launch_arguments: None,
            working_directory: None,
            run_as_administrator: false,
            steam_app_id: None,
            store: None,
            store_id: None,
            install_directory: None,
            custom_artwork_path: None,
            cached_artwork_path: None,
            cached_landscape_artwork_path: None,
        }
    }
}

impl GameProfile {
    /// Returns the explicit store or infers legacy store identity from launch target / Steam AppID.
    pub fn effective_store(&self) -> GameStorePlatform {
        if let Some(store) = self.store {
            return store;
        }
        let target = self.launch_target.as_deref().map(str::trim);
        if target.is_some_and(|t| {
            t.get(..23)
                .is_some_and(|p| p.eq_ignore_ascii_case("com.epicgames.launcher:"))
        }) {
            return GameStorePlatform::Epic;
        }
        if crate::games::launcher::is_apps_folder_target(target) {
            return GameStorePlatform::Xbox;
        }
        if self.steam_app_id.is_some_and(|id| id > 0)
            || target.is_some_and(|t| t.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("steam:")))
        {
            return GameStorePlatform::Steam;
        }
        GameStorePlatform::Standalone
    }

    pub fn exe_name(&self) -> &str {
        file_name_any_sep(&self.executable_path)
    }

    pub fn mode_title(&self) -> &'static str {
        PowerMode::from_wmi_byte(self.power_mode)
            .unwrap_or(PowerMode::Balanced)
            .config_key()
    }
}

/// Normalizes a Windows or POSIX filesystem path lexically (resolving `.` and `..`,
/// collapsing duplicate separators, stripping trailing separators except roots)
/// without performing disk I/O or failing on non-existent test paths.
pub fn normalize_executable_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let unified = trimmed.replace('/', "\\");
    let (prefix, rest) = split_windows_prefix(&unified);
    let mut parts: Vec<&str> = Vec::new();
    for seg in rest.split('\\') {
        match seg {
            "" | "." => {}
            ".." => {
                if !parts.is_empty() {
                    parts.pop();
                }
            }
            other => parts.push(other),
        }
    }

    if let Some(p) = prefix {
        if parts.is_empty() {
            p
        } else if p.ends_with('\\') {
            format!("{p}{}", parts.join("\\"))
        } else {
            format!("{p}\\{}", parts.join("\\"))
        }
    } else if unified.starts_with('\\') {
        if parts.is_empty() {
            "\\".to_string()
        } else {
            format!("\\{}", parts.join("\\"))
        }
    } else {
        parts.join("\\")
    }
}

fn split_windows_prefix(path: &str) -> (Option<String>, &str) {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = &path[..2];
        if bytes.len() >= 3 && bytes[2] == b'\\' {
            (Some(format!("{drive}\\")), &path[3..])
        } else {
            (Some(drive.to_string()), &path[2..])
        }
    } else if let Some(stripped) = path.strip_prefix(r"\\") {
        // UNC prefix \\server\share
        let mut iter = stripped.splitn(3, '\\');
        if let (Some(server), Some(share)) = (iter.next(), iter.next())
            && !server.is_empty()
            && !share.is_empty()
        {
            let rest = iter.next().unwrap_or("");
            return (Some(format!(r"\\{server}\{share}")), rest);
        }
        (Some(r"\\".to_string()), stripped)
    } else {
        (None, path)
    }
}

/// Extracts the filename segment treating both `\` and `/` as separators.
pub(crate) fn file_name_any_sep(path: &str) -> &str {
    let trimmed = path.trim().trim_end_matches(['\\', '/']);
    match trimmed.rfind(['\\', '/']) {
        Some(idx) => &trimmed[idx + 1..],
        None => trimmed,
    }
}

/// Extracts the filename stem (without final extension) treating both `\` and `/` as separators.
pub(crate) fn file_stem_any_sep(path: &str) -> &str {
    let name = file_name_any_sep(path);
    match name.rfind('.') {
        Some(idx) if idx > 0 => &name[..idx],
        _ => name,
    }
}

/// True when `path` appears to be an absolute Windows drive, UNC, or POSIX rooted path.
pub(crate) fn is_fully_qualified_path(path: &str) -> bool {
    let b = path.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || path.starts_with(r"\\")
        || Path::new(path).is_absolute()
}

/// Matches a running executable strictly by full normalized path (never filename only).
pub fn find_matching_profile_exact<'a>(
    executable_path: Option<&str>,
    profiles: &'a [GameProfile],
) -> Option<&'a GameProfile> {
    let path = normalize_executable_path(executable_path?);
    if path.is_empty() {
        return None;
    }
    profiles.iter().find(|p| {
        p.enabled
            && is_supported_power_mode(p.power_mode)
            && !p.executable_path.trim().is_empty()
            && normalize_executable_path(&p.executable_path).eq_ignore_ascii_case(&path)
    })
}

/// Preserves the pre-game power mode while respecting later manual or power-source changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GameModeSession {
    before: Option<u8>,
    applied: Option<u8>,
}

impl GameModeSession {
    pub const fn new() -> Self {
        Self {
            before: None,
            applied: None,
        }
    }

    pub fn begin(&mut self, current_mode: u8, game_mode: u8) -> Result<(), u8> {
        if !is_supported_power_mode(game_mode) {
            return Err(game_mode);
        }
        if self.before.is_none() && is_supported_power_mode(current_mode) {
            self.before = Some(current_mode);
        }
        self.applied = Some(game_mode);
        Ok(())
    }

    pub fn end(&mut self, current_mode: u8) -> Option<u8> {
        let restore = self.restore_mode(current_mode);
        self.before = None;
        self.applied = None;
        restore
    }

    pub const fn restore_mode(&self, current_mode: u8) -> Option<u8> {
        match self.applied {
            Some(applied) if applied == current_mode => self.before,
            _ => None,
        }
    }
}
