//! Deterministic matcher resolving a running executable to a `GameProfile`.
//!
//! Precedence:
//! 1. Full normalized executable path (across `executable_path` and `runtime_executables`).
//! 2. Executable filename (case-insensitive).
//! 3. Longest `install_directory` path-prefix match (excluding ignored utility executables).

use std::collections::{HashMap, HashSet};

use super::profile::{
    GameProfile, file_name_any_sep, file_stem_any_sep, is_supported_power_mode,
    normalize_executable_path,
};
use super::scanner::is_ignored_executable;

#[derive(Debug, Clone)]
struct InstallDirEntry {
    prefix_with_sep_lower: String,
    profile: GameProfile,
}

/// Indexed, case-insensitive game profile matcher.
#[derive(Debug, Clone, Default)]
pub struct GameProfileMatcher {
    by_full_path: HashMap<String, GameProfile>,
    by_file_name: HashMap<String, GameProfile>,
    by_install_dir: Vec<InstallDirEntry>,
}

impl GameProfileMatcher {
    pub fn new(profiles: &[GameProfile], include_untuned: bool) -> Self {
        let mut by_full_path = HashMap::new();
        let mut by_file_name = HashMap::new();
        let mut by_install_dir = Vec::new();
        let mut seen_dirs = HashSet::new();

        let is_eligible =
            |profile: &GameProfile| profile.enabled && is_supported_power_mode(profile.power_mode);

        let mut register = |profile: &GameProfile| {
            Self::register_path(
                &mut by_full_path,
                &mut by_file_name,
                &profile.executable_path,
                profile,
            );
            for runtime_exe in &profile.runtime_executables {
                Self::register_path(&mut by_full_path, &mut by_file_name, runtime_exe, profile);
            }

            if let Some(dir) = profile.install_directory.as_deref() {
                let normalized_dir = normalize_executable_path(dir);
                if !normalized_dir.is_empty() && !is_root_directory(&normalized_dir) {
                    let key = normalized_dir.to_lowercase();
                    if seen_dirs.insert(key.clone()) {
                        let prefix_with_sep_lower = if key.ends_with('\\') {
                            key
                        } else {
                            format!("{key}\\")
                        };
                        by_install_dir.push(InstallDirEntry {
                            prefix_with_sep_lower,
                            profile: profile.clone(),
                        });
                    }
                }
            }
        };

        // Register enabled, supported profiles first so untuned profiles kept for history
        // can never shadow an enabled profile on full-path, filename, or install-dir collisions.
        for profile in profiles.iter().filter(|p| is_eligible(p)) {
            register(profile);
        }
        if include_untuned {
            for profile in profiles.iter().filter(|p| !is_eligible(p)) {
                register(profile);
            }
        }

        // Longest prefix wins for nested install directories.
        if by_install_dir.len() > 1 {
            by_install_dir.sort_by(|a, b| {
                b.prefix_with_sep_lower
                    .len()
                    .cmp(&a.prefix_with_sep_lower.len())
            });
        }

        Self {
            by_full_path,
            by_file_name,
            by_install_dir,
        }
    }

    pub fn match_executable(&self, executable_path: Option<&str>) -> Option<&GameProfile> {
        let raw = executable_path?.trim();
        if raw.is_empty() {
            return None;
        }

        let normalized = normalize_executable_path(raw);
        let lower_norm = (!normalized.is_empty()).then(|| normalized.to_lowercase());
        if let Some(ref lower) = lower_norm
            && let Some(full_match) = self.by_full_path.get(lower)
        {
            return Some(full_match);
        }

        let file_name = file_name_any_sep(raw);
        if !file_name.is_empty()
            && let Some(name_match) = self.by_file_name.get(&file_name.to_lowercase())
        {
            return Some(name_match);
        }

        if !self.by_install_dir.is_empty()
            && let Some(ref lower) = lower_norm
        {
            let stem = file_stem_any_sep(raw);
            if is_ignored_executable(stem) {
                return None;
            }
            for entry in &self.by_install_dir {
                if lower.starts_with(&entry.prefix_with_sep_lower) {
                    return Some(&entry.profile);
                }
            }
        }

        None
    }

    pub fn match_once(
        executable_path: Option<&str>,
        profiles: &[GameProfile],
    ) -> Option<GameProfile> {
        Self::new(profiles, false)
            .match_executable(executable_path)
            .cloned()
    }

    fn register_path(
        by_full_path: &mut HashMap<String, GameProfile>,
        by_file_name: &mut HashMap<String, GameProfile>,
        raw_path: &str,
        profile: &GameProfile,
    ) {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            return;
        }
        let normalized = normalize_executable_path(trimmed);
        if !normalized.is_empty() {
            by_full_path
                .entry(normalized.to_lowercase())
                .or_insert_with(|| profile.clone());
        }
        let file_name = file_name_any_sep(trimmed);
        if !file_name.is_empty() {
            by_file_name
                .entry(file_name.to_lowercase())
                .or_insert_with(|| profile.clone());
        }
    }
}

fn is_root_directory(normalized: &str) -> bool {
    let b = normalized.as_bytes();
    normalized == "\\"
        || normalized == r"\\"
        || (b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        || (b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_profiles_win_collisions_over_untuned_profiles_without_hiding_exact_history() {
        let disabled = GameProfile {
            id: "disabled".into(),
            executable_path: r"C:\Games\Disabled\Game.exe".into(),
            install_directory: Some(r"D:\Games\Shared".into()),
            enabled: false,
            power_mode: 0x05,
            ..GameProfile::default()
        };
        let enabled = GameProfile {
            id: "enabled".into(),
            executable_path: r"D:\Games\Enabled\Game.exe".into(),
            install_directory: Some(r"D:\Games\Shared".into()),
            enabled: true,
            power_mode: 0x05,
            ..GameProfile::default()
        };
        let matcher = GameProfileMatcher::new(&[disabled, enabled], true);

        // Exact path still finds disabled profile for history without cross-matching enabled.
        assert_eq!(
            matcher
                .match_executable(Some(r"C:\Games\Disabled\Game.exe"))
                .map(|p| p.id.as_str()),
            Some("disabled")
        );
        // Filename fallback and shared install_dir prefer enabled profile even when listed later.
        assert_eq!(
            matcher
                .match_executable(Some(r"E:\Portable\Game.exe"))
                .map(|p| p.id.as_str()),
            Some("enabled")
        );
        assert_eq!(
            matcher
                .match_executable(Some(r"D:\Games\Shared\Bin\Child.exe"))
                .map(|p| p.id.as_str()),
            Some("enabled")
        );
    }

    #[test]
    fn matcher_handles_unicode_case_folding_and_skips_drive_root_install_dirs() {
        let unicode = GameProfile {
            id: "cafe".into(),
            executable_path: r"D:\Games\Café\Play.exe".into(),
            install_directory: Some(r"D:\Games\Café".into()),
            enabled: true,
            power_mode: 0x05,
            ..GameProfile::default()
        };
        let root_dir = GameProfile {
            id: "root".into(),
            executable_path: r"C:\Game.exe".into(),
            install_directory: Some(r"C:\".into()),
            enabled: true,
            power_mode: 0x05,
            ..GameProfile::default()
        };
        let matcher = GameProfileMatcher::new(&[unicode, root_dir], false);

        assert_eq!(
            matcher
                .match_executable(Some(r"d:\games\CAFÉ\play.exe"))
                .map(|p| p.id.as_str()),
            Some("cafe")
        );
        assert_eq!(
            matcher
                .match_executable(Some(r"d:\games\CAFÉ\bin\child.exe"))
                .map(|p| p.id.as_str()),
            Some("cafe")
        );
        // Bare drive root install_directory must never match unrelated OS binaries.
        assert!(
            matcher
                .match_executable(Some(r"C:\Windows\explorer.exe"))
                .is_none()
        );
        assert_eq!(
            matcher
                .match_executable(Some(r"C:\Game.exe"))
                .map(|p| p.id.as_str()),
            Some("root")
        );
    }
}
