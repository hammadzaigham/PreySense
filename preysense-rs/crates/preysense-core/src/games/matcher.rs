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

        for profile in profiles {
            if !include_untuned
                && (!profile.enabled || !is_supported_power_mode(profile.power_mode))
            {
                continue;
            }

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
                if !normalized_dir.is_empty() {
                    let key = normalized_dir.to_ascii_lowercase();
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
        if !normalized.is_empty()
            && let Some(full_match) = self.by_full_path.get(&normalized.to_ascii_lowercase())
        {
            return Some(full_match);
        }

        let file_name = file_name_any_sep(raw);
        if !file_name.is_empty()
            && let Some(name_match) = self.by_file_name.get(&file_name.to_ascii_lowercase())
        {
            return Some(name_match);
        }

        if !self.by_install_dir.is_empty() && !normalized.is_empty() {
            let stem = file_stem_any_sep(raw);
            if is_ignored_executable(stem) {
                return None;
            }
            let lower = normalized.to_ascii_lowercase();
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
                .entry(normalized.to_ascii_lowercase())
                .or_insert_with(|| profile.clone());
        }
        let file_name = file_name_any_sep(trimmed);
        if !file_name.is_empty() {
            by_file_name
                .entry(file_name.to_ascii_lowercase())
                .or_insert_with(|| profile.clone());
        }
    }
}
