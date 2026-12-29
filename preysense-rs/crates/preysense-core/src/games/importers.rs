//! Local game store importers: Steam (VDF/ACF), Epic (JSON `.item`), GOG
//! (`goggame-*.info` + registry seam), and Xbox (`.GamingRoot` + `MicrosoftGame.Config` XML).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Maximum size for game manifest files (VDF, ACF, Epic `.item`, GOG `.info`, Xbox config).
const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;

use serde_json::Value;

use super::metadata::get_working_directory;
use super::profile::{
    GameProfile, GameStorePlatform, file_name_any_sep, is_fully_qualified_path,
    normalize_executable_path,
};
use super::scanner::{GameDirectoryScanner, is_ignored_executable};

/// Steam AppIDs excluded during import (common redistributables).
pub const IGNORED_STEAM_APP_IDS: &[i32] = &[
    228_980, // Steamworks Common Redistributables
];

/// Represents an installed game discovered from Epic, GOG, or Xbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreGameEntry {
    pub platform: GameStorePlatform,
    pub store_id: String,
    pub name: String,
    pub install_directory: String,
    pub launch_target: String,
    pub launch_arguments: Option<String>,
    pub working_directory: Option<String>,
    pub primary_executable_path: Option<String>,
    pub candidate_executables: Vec<String>,
    pub local_artwork_path: Option<String>,
    pub already_exists: bool,
    pub existing_profile_id: Option<String>,
}

impl StoreGameEntry {
    pub fn to_game_profile(&self) -> GameProfile {
        let launch_target = if !self.launch_target.trim().is_empty() {
            Some(self.launch_target.clone())
        } else {
            self.primary_executable_path.clone()
        };
        let working_directory = self
            .working_directory
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                self.primary_executable_path
                    .as_deref()
                    .and_then(get_working_directory)
            })
            .or_else(|| Some(self.install_directory.clone()));
        GameProfile {
            store: Some(self.platform),
            store_id: Some(self.store_id.clone()),
            display_name: self.name.clone(),
            executable_path: self.primary_executable_path.clone().unwrap_or_default(),
            launch_target,
            launch_arguments: self.launch_arguments.clone(),
            working_directory,
            install_directory: Some(self.install_directory.clone()),
            cached_artwork_path: self.local_artwork_path.clone(),
            ..GameProfile::default()
        }
    }
}

// ---------------------------------------------------------------------------
// Shared importer helpers
// ---------------------------------------------------------------------------

struct ExistingLookups {
    by_dir: HashMap<String, String>,
    by_target: HashMap<String, String>,
    by_exe: HashMap<String, String>,
}

impl ExistingLookups {
    fn from_profiles(profiles: &[GameProfile]) -> Self {
        let mut by_dir = HashMap::new();
        let mut by_target = HashMap::new();
        let mut by_exe = HashMap::new();
        for p in profiles {
            if let Some(dir) = p.install_directory.as_deref() {
                let norm = normalize_executable_path(dir);
                if !norm.is_empty() {
                    by_dir
                        .entry(norm.to_ascii_lowercase())
                        .or_insert_with(|| p.id.clone());
                }
            }
            if let Some(target) = p
                .launch_target
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                by_target
                    .entry(target.to_ascii_lowercase())
                    .or_insert_with(|| p.id.clone());
            }
            let exe = normalize_executable_path(&p.executable_path);
            if !exe.is_empty() {
                by_exe
                    .entry(exe.to_ascii_lowercase())
                    .or_insert_with(|| p.id.clone());
            }
        }
        Self {
            by_dir,
            by_target,
            by_exe,
        }
    }

    fn find(
        &self,
        install_dir: &str,
        launch_target: Option<&str>,
        primary_exe: Option<&str>,
    ) -> Option<String> {
        if let Some(target) = launch_target.map(str::trim).filter(|s| !s.is_empty())
            && let Some(id) = self.by_target.get(&target.to_ascii_lowercase())
        {
            return Some(id.clone());
        }
        if let Some(exe) = primary_exe {
            let norm = normalize_executable_path(exe);
            if !norm.is_empty()
                && let Some(id) = self.by_exe.get(&norm.to_ascii_lowercase())
            {
                return Some(id.clone());
            }
        }
        let norm_dir = normalize_executable_path(install_dir);
        if !norm_dir.is_empty() {
            return self.by_dir.get(&norm_dir.to_ascii_lowercase()).cloned();
        }
        None
    }
}

fn read_bounded_utf8(path: &Path, max_bytes: u64) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > max_bytes {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut content = String::new();
    file.take(max_bytes + 1).read_to_string(&mut content).ok()?;
    if content.is_empty() || (content.len() as u64) > max_bytes {
        return None;
    }
    Some(content)
}

fn discover_executables_in_dir(
    install_dir: &Path,
    preferred_exe: Option<&str>,
    cancel: Option<&AtomicBool>,
) -> Vec<String> {
    let mut results = Vec::new();
    let mut seen = HashSet::new();

    if let Some(pref) = preferred_exe {
        let norm = normalize_executable_path(pref);
        if !norm.is_empty() && seen.insert(norm.to_ascii_lowercase()) {
            results.push(norm);
        }
    }
    if !install_dir.is_dir() {
        return results;
    }

    let mut stack = vec![(install_dir.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return results;
            }
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if (meta.file_attributes() & 0x0400) != 0 {
                    continue;
                }
            }
            if meta.is_file() {
                if path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                {
                    let stem = path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if !is_ignored_executable(&stem) {
                        let norm = normalize_executable_path(&path.to_string_lossy());
                        if !norm.is_empty() && seen.insert(norm.to_ascii_lowercase()) {
                            results.push(norm);
                        }
                    }
                }
            } else if meta.is_dir() && depth < 3 {
                stack.push((path, depth + 1));
            }
        }
    }
    results
}

// ---------------------------------------------------------------------------
// Steam (VDF / ACF)
// ---------------------------------------------------------------------------

/// Parsed Steam `appmanifest_*.acf` metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamAppManifest {
    pub steam_app_id: i32,
    pub name: String,
    pub install_directory: String,
}

/// Discovered installed Steam game entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamGameEntry {
    pub steam_app_id: i32,
    pub name: String,
    pub install_directory: String,
    pub local_artwork_path: Option<String>,
    pub primary_executable_path: Option<String>,
    pub candidate_executables: Vec<String>,
    pub already_exists: bool,
    pub existing_profile_id: Option<String>,
}

impl SteamGameEntry {
    pub fn launch_uri(&self) -> String {
        format!("steam://rungameid/{}", self.steam_app_id)
    }

    pub fn to_game_profile(&self) -> GameProfile {
        let working_directory = self
            .primary_executable_path
            .as_deref()
            .and_then(get_working_directory)
            .or_else(|| Some(self.install_directory.clone()));
        GameProfile {
            store: Some(GameStorePlatform::Steam),
            store_id: Some(self.steam_app_id.to_string()),
            display_name: self.name.clone(),
            executable_path: self.primary_executable_path.clone().unwrap_or_default(),
            launch_target: Some(self.launch_uri()),
            working_directory,
            install_directory: Some(self.install_directory.clone()),
            steam_app_id: Some(self.steam_app_id),
            cached_artwork_path: self.local_artwork_path.clone(),
            ..GameProfile::default()
        }
    }
}

/// Node in a parsed Valve KeyValues (VDF/ACF) document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VdfValue {
    String(String),
    Object(BTreeMap<String, VdfValue>),
}

/// Parses a Valve VDF/ACF text document into a case-insensitive (lowercased key) map.
pub fn parse_vdf_object(content: &str) -> BTreeMap<String, VdfValue> {
    let chars: Vec<char> = content.chars().collect();
    let mut index = 0usize;
    parse_vdf_block(&chars, &mut index)
}

fn parse_vdf_block(chars: &[char], index: &mut usize) -> BTreeMap<String, VdfValue> {
    let mut result = BTreeMap::new();
    while *index < chars.len() {
        skip_ws_and_comments(chars, index);
        if *index >= chars.len() {
            break;
        }
        if chars[*index] == '}' {
            *index += 1;
            break;
        }
        let Some(key) = read_vdf_token(chars, index) else {
            break;
        };
        skip_ws_and_comments(chars, index);
        if *index >= chars.len() {
            break;
        }
        if chars[*index] == '{' {
            *index += 1;
            let child = parse_vdf_block(chars, index);
            result.insert(key.to_ascii_lowercase(), VdfValue::Object(child));
        } else if chars[*index] == '}' {
            *index += 1;
            break;
        } else if let Some(value) = read_vdf_token(chars, index) {
            result.insert(key.to_ascii_lowercase(), VdfValue::String(value));
        }
    }
    result
}

fn skip_ws_and_comments(chars: &[char], index: &mut usize) {
    while *index < chars.len() {
        let c = chars[*index];
        if c.is_whitespace() {
            *index += 1;
            continue;
        }
        if c == '/' && *index + 1 < chars.len() && chars[*index + 1] == '/' {
            *index += 2;
            while *index < chars.len() && chars[*index] != '\n' {
                *index += 1;
            }
            continue;
        }
        break;
    }
}

fn read_vdf_token(chars: &[char], index: &mut usize) -> Option<String> {
    skip_ws_and_comments(chars, index);
    if *index >= chars.len() {
        return None;
    }
    if chars[*index] == '"' {
        *index += 1;
        let mut out = String::new();
        while *index < chars.len() {
            let c = chars[*index];
            *index += 1;
            if c == '\\' && *index < chars.len() {
                out.push(chars[*index]);
                *index += 1;
            } else if c == '"' {
                break;
            } else {
                out.push(c);
            }
        }
        return Some(out);
    }
    let start = *index;
    while *index < chars.len()
        && !chars[*index].is_whitespace()
        && chars[*index] != '{'
        && chars[*index] != '}'
    {
        *index += 1;
    }
    if *index > start {
        Some(chars[start..*index].iter().collect())
    } else {
        None
    }
}

fn unescape_vdf_string(s: &str) -> String {
    s.replace("\\\\", "\\")
}

/// Parses Steam's `libraryfolders.vdf` and returns all distinct configured library root paths.
pub fn parse_library_folders_vdf(content: &str) -> Vec<String> {
    if content.trim().is_empty() {
        return Vec::new();
    }
    let root = parse_vdf_object(content);
    let folders_obj = match root.get("libraryfolders") {
        Some(VdfValue::Object(child)) => child,
        _ => &root,
    };

    let mut seen = HashSet::new();
    let mut paths = Vec::new();
    for (key, value) in folders_obj {
        let candidate = match value {
            VdfValue::String(direct) if key.parse::<usize>().is_ok() => {
                Some(unescape_vdf_string(direct))
            }
            VdfValue::Object(entry) => match entry.get("path") {
                Some(VdfValue::String(path)) => Some(unescape_vdf_string(path)),
                _ => None,
            },
            _ => None,
        };
        if let Some(p) = candidate {
            let trimmed = p.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_ascii_lowercase()) {
                paths.push(trimmed.to_string());
            }
        }
    }
    paths
}

/// Parses a Steam `appmanifest_*.acf` manifest.
pub fn parse_app_manifest_acf(
    content: &str,
    library_root: Option<&str>,
) -> Option<SteamAppManifest> {
    if content.trim().is_empty() {
        return None;
    }
    let root = parse_vdf_object(content);
    let app_state = match root.get("appstate") {
        Some(VdfValue::Object(child)) => child,
        _ => &root,
    };

    let app_id = match app_state.get("appid") {
        Some(VdfValue::String(s)) => s.trim().parse::<i32>().ok().filter(|&id| id > 0)?,
        _ => return None,
    };
    let name = match app_state.get("name") {
        Some(VdfValue::String(s)) => {
            let trimmed = unescape_vdf_string(s).trim().to_string();
            if trimmed.is_empty() {
                format!("Steam App {app_id}")
            } else {
                trimmed
            }
        }
        _ => format!("Steam App {app_id}"),
    };
    let install_dir_name = match app_state.get("installdir") {
        Some(VdfValue::String(s)) => unescape_vdf_string(s).trim().to_string(),
        _ => return None,
    };
    if install_dir_name.is_empty() {
        return None;
    }
    let install_directory = match library_root.map(str::trim).filter(|s| !s.is_empty()) {
        Some(root_path) => Path::new(root_path)
            .join("steamapps")
            .join("common")
            .join(&install_dir_name)
            .to_string_lossy()
            .into_owned(),
        None => install_dir_name,
    };
    Some(SteamAppManifest {
        steam_app_id: app_id,
        name,
        install_directory,
    })
}

/// Checks Steam's `appcache/librarycache` for local cover/header artwork.
pub fn find_local_library_cache_artwork(steam_path: &Path, steam_app_id: i32) -> Option<String> {
    if steam_app_id <= 0 {
        return None;
    }
    let cache_dir = steam_path.join("appcache").join("librarycache");
    if !cache_dir.is_dir() {
        return None;
    }
    let app_sub = cache_dir.join(steam_app_id.to_string());
    let mut candidates = vec![
        app_sub.join("library_header_2x.jpg"),
        app_sub.join("header_2x.jpg"),
        app_sub.join("capsule_616x353.jpg"),
        app_sub.join("library_header.jpg"),
        app_sub.join("header.jpg"),
        cache_dir.join(format!("{steam_app_id}_header.jpg")),
    ];

    if let Ok(entries) = fs::read_dir(&app_sub) {
        let mut hash_dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        hash_dirs.sort_by(|a, b| {
            a.to_string_lossy()
                .to_ascii_lowercase()
                .cmp(&b.to_string_lossy().to_ascii_lowercase())
        });
        for hd in hash_dirs {
            candidates.push(hd.join("library_header_2x.jpg"));
            candidates.push(hd.join("header_2x.jpg"));
            candidates.push(hd.join("capsule_616x353.jpg"));
            candidates.push(hd.join("library_header.jpg"));
            candidates.push(hd.join("header.jpg"));
            candidates.push(hd.join("library_600x900_2x.jpg"));
            candidates.push(hd.join("library_600x900.jpg"));
            candidates.push(hd.join("library_capsule.jpg"));
        }
    }

    candidates.extend([
        app_sub.join("library_600x900_2x.jpg"),
        app_sub.join("library_600x900.jpg"),
        app_sub.join("library_capsule.jpg"),
        cache_dir.join(format!("{steam_app_id}_library_600x900.jpg")),
        cache_dir.join(format!("{steam_app_id}_icon.jpg")),
    ]);

    candidates.into_iter().find_map(|p| {
        let meta = fs::metadata(&p).ok()?;
        if meta.is_file() && meta.len() > 0 {
            Some(p.to_string_lossy().into_owned())
        } else {
            None
        }
    })
}

/// Checks Steam's `appcache/librarycache` strictly for portrait cover images.
pub fn find_local_steam_portrait_artwork(steam_path: &Path, steam_app_id: i32) -> Option<String> {
    if steam_app_id <= 0 {
        return None;
    }
    let cache_dir = steam_path.join("appcache").join("librarycache");
    if !cache_dir.is_dir() {
        return None;
    }
    let app_sub = cache_dir.join(steam_app_id.to_string());
    let mut candidates = vec![
        app_sub.join("library_600x900_2x.jpg"),
        app_sub.join("library_600x900.jpg"),
        app_sub.join("library_capsule_2x.jpg"),
        app_sub.join("library_capsule.jpg"),
        cache_dir.join(format!("{steam_app_id}_library_600x900.jpg")),
    ];
    if let Ok(entries) = fs::read_dir(&app_sub) {
        let mut hash_dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        hash_dirs.sort_by(|a, b| {
            a.to_string_lossy()
                .to_ascii_lowercase()
                .cmp(&b.to_string_lossy().to_ascii_lowercase())
        });
        for hd in hash_dirs {
            candidates.push(hd.join("library_600x900_2x.jpg"));
            candidates.push(hd.join("library_600x900.jpg"));
            candidates.push(hd.join("library_capsule_2x.jpg"));
            candidates.push(hd.join("library_capsule.jpg"));
        }
    }

    let mut best: Option<String> = None;
    for candidate in candidates {
        let path_str = candidate.to_string_lossy().into_owned();
        if super::artwork::is_portrait_image_file(&path_str) {
            best = super::artwork::better_portrait_path(best, Some(path_str));
        }
    }
    best
}

/// Imports installed Steam games from `steam_path` (including all libraries listed in
/// `steamapps/libraryfolders.vdf`).
pub fn import_steam_games(
    steam_path: &Path,
    existing_profiles: &[GameProfile],
    cancel: Option<&AtomicBool>,
) -> Vec<SteamGameEntry> {
    if !steam_path.is_dir() {
        return Vec::new();
    }

    let mut seen_libs = HashSet::new();
    let mut library_paths = Vec::new();
    let root_norm = normalize_executable_path(&steam_path.to_string_lossy());
    if seen_libs.insert(root_norm.to_ascii_lowercase()) {
        library_paths.push(steam_path.to_path_buf());
    }

    let vdf_path = steam_path.join("steamapps").join("libraryfolders.vdf");
    if let Some(vdf) = read_bounded_utf8(&vdf_path, MAX_MANIFEST_BYTES) {
        for lib in parse_library_folders_vdf(&vdf) {
            let p = PathBuf::from(&lib);
            if p.is_dir() && seen_libs.insert(normalize_executable_path(&lib).to_ascii_lowercase())
            {
                library_paths.push(p);
            }
        }
    }

    let mut existing_by_app_id = HashMap::new();
    let mut existing_by_dir = HashMap::new();
    for p in existing_profiles {
        if let Some(id) = p.steam_app_id {
            existing_by_app_id.entry(id).or_insert_with(|| p.id.clone());
        }
        if let Some(dir) = p.install_directory.as_deref() {
            let norm = normalize_executable_path(dir);
            if !norm.is_empty() {
                existing_by_dir
                    .entry(norm.to_ascii_lowercase())
                    .or_insert_with(|| p.id.clone());
            }
        }
    }

    let mut seen_app_ids = HashSet::new();
    let mut entries = Vec::new();
    let scanner = GameDirectoryScanner;

    for lib_root in library_paths {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        let steamapps = lib_root.join("steamapps");
        let Ok(read_dir) = fs::read_dir(&steamapps) else {
            continue;
        };
        let lib_str = lib_root.to_string_lossy().into_owned();

        for item in read_dir.flatten() {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                break;
            }
            let path = item.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !has_ascii_prefix_and_suffix(name, "appmanifest_", ".acf") {
                continue;
            }
            let Some(acf) = read_bounded_utf8(&path, MAX_MANIFEST_BYTES) else {
                continue;
            };
            let Some(parsed) = parse_app_manifest_acf(&acf, Some(&lib_str)) else {
                continue;
            };
            if IGNORED_STEAM_APP_IDS.contains(&parsed.steam_app_id)
                || !seen_app_ids.insert(parsed.steam_app_id)
            {
                continue;
            }

            let artwork = find_local_library_cache_artwork(steam_path, parsed.steam_app_id);
            let install_path = PathBuf::from(&parsed.install_directory);
            let mut candidates = Vec::new();
            let mut seen_exes = HashSet::new();
            if install_path.is_dir() {
                for scanned in scanner.scan(&[install_path], &[], 3, cancel) {
                    for exe in scanned.executable_paths {
                        if seen_exes.insert(exe.to_ascii_lowercase()) {
                            candidates.push(exe);
                        }
                    }
                }
            }
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                break;
            }
            let primary_executable_path = candidates.first().cloned();
            let existing_id = existing_by_app_id
                .get(&parsed.steam_app_id)
                .cloned()
                .or_else(|| {
                    let norm_dir = normalize_executable_path(&parsed.install_directory);
                    existing_by_dir.get(&norm_dir.to_ascii_lowercase()).cloned()
                });

            entries.push(SteamGameEntry {
                steam_app_id: parsed.steam_app_id,
                name: parsed.name,
                install_directory: parsed.install_directory,
                local_artwork_path: artwork,
                primary_executable_path,
                candidate_executables: candidates,
                already_exists: existing_id.is_some(),
                existing_profile_id: existing_id,
            });
        }
    }

    entries.sort_by_key(|a| a.name.to_ascii_lowercase());
    entries
}

// ---------------------------------------------------------------------------
// Epic Games Launcher (JSON `.item`)
// ---------------------------------------------------------------------------

/// Parsed Epic Games Launcher `*.item` manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpicGameManifest {
    pub app_name: String,
    pub display_name: String,
    pub install_location: String,
    pub launch_executable: Option<String>,
    pub launch_command: Option<String>,
    pub catalog_namespace: Option<String>,
    pub catalog_item_id: Option<String>,
    pub launch_uri: String,
}

/// Parses an Epic `*.item` JSON manifest, rejecting incomplete installs.
pub fn parse_epic_manifest_item(json_content: &str) -> Option<EpicGameManifest> {
    if json_content.trim().is_empty() {
        return None;
    }
    let root: Value = serde_json::from_str(json_content).ok()?;
    let obj = root.as_object()?;
    if obj.get("bIsIncompleteInstall").and_then(Value::as_bool) == Some(true) {
        return None;
    }

    let app_name = json_non_empty_str(obj.get("AppName"))?;
    let display_name = json_non_empty_str(obj.get("DisplayName"))?;
    let install_location_raw = json_non_empty_str(obj.get("InstallLocation"))?;
    let install_location = normalize_executable_path(&install_location_raw);
    if install_location.is_empty() {
        return None;
    }

    let launch_executable = json_non_empty_str(obj.get("LaunchExecutable"));
    let launch_command = json_non_empty_str(obj.get("LaunchCommand"));
    let catalog_namespace = json_non_empty_str(obj.get("CatalogNamespace"));
    let catalog_item_id = json_non_empty_str(obj.get("CatalogItemId"));
    let launch_uri = build_epic_launch_uri(
        catalog_namespace.as_deref(),
        catalog_item_id.as_deref(),
        &app_name,
    );

    Some(EpicGameManifest {
        app_name,
        display_name,
        install_location,
        launch_executable,
        launch_command,
        catalog_namespace,
        catalog_item_id,
        launch_uri,
    })
}

/// Builds the Epic Games Launcher silent-launch URI.
pub fn build_epic_launch_uri(
    catalog_namespace: Option<&str>,
    catalog_item_id: Option<&str>,
    app_name: &str,
) -> String {
    let app = uri_encode_component(app_name.trim());
    if let (Some(ns), Some(item)) = (
        catalog_namespace.map(str::trim).filter(|s| !s.is_empty()),
        catalog_item_id.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        format!(
            "com.epicgames.launcher://apps/{}%3A{}%3A{app}?action=launch&silent=true",
            uri_encode_component(ns),
            uri_encode_component(item),
        )
    } else {
        format!("com.epicgames.launcher://apps/{app}?action=launch&silent=true")
    }
}

/// Imports installed Epic games from `manifests_dir`.
pub fn import_epic_games(
    manifests_dir: &Path,
    existing_profiles: &[GameProfile],
    cancel: Option<&AtomicBool>,
) -> Vec<StoreGameEntry> {
    let Ok(read_dir) = fs::read_dir(manifests_dir) else {
        return Vec::new();
    };
    let lookups = ExistingLookups::from_profiles(existing_profiles);
    let mut seen_app_names = HashSet::new();
    let mut entries = Vec::new();

    for item in read_dir.flatten() {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        let path = item.path();
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("item"))
        {
            continue;
        }
        let Some(json) = read_bounded_utf8(&path, MAX_MANIFEST_BYTES) else {
            continue;
        };
        let Some(parsed) = parse_epic_manifest_item(&json) else {
            continue;
        };
        if !seen_app_names.insert(parsed.app_name.to_ascii_lowercase()) {
            continue;
        }

        let preferred_exe = parsed.launch_executable.as_deref().and_then(|rel| {
            let combined = Path::new(&parsed.install_location).join(rel);
            combined
                .is_file()
                .then(|| normalize_executable_path(&combined.to_string_lossy()))
        });
        let candidates = discover_executables_in_dir(
            Path::new(&parsed.install_location),
            preferred_exe.as_deref(),
            cancel,
        );
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        let primary_exe = preferred_exe.or_else(|| candidates.first().cloned());
        let existing_id = lookups.find(
            &parsed.install_location,
            Some(&parsed.launch_uri),
            primary_exe.as_deref(),
        );
        let working_directory = primary_exe
            .as_deref()
            .and_then(get_working_directory)
            .or_else(|| Some(parsed.install_location.clone()));

        entries.push(StoreGameEntry {
            platform: GameStorePlatform::Epic,
            store_id: parsed.app_name,
            name: parsed.display_name,
            install_directory: parsed.install_location,
            launch_target: parsed.launch_uri,
            launch_arguments: parsed.launch_command,
            working_directory,
            primary_executable_path: primary_exe,
            candidate_executables: candidates,
            local_artwork_path: None,
            already_exists: existing_id.is_some(),
            existing_profile_id: existing_id,
        });
    }

    entries.sort_by_key(|a| a.name.to_ascii_lowercase());
    entries
}

// ---------------------------------------------------------------------------
// GOG Galaxy / standalone (`goggame-*.info` + registry seam)
// ---------------------------------------------------------------------------

/// Parsed `goggame-*.info` metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GogGameInfo {
    pub game_id: String,
    pub name: String,
    pub relative_executable_path: Option<String>,
    pub launch_arguments: Option<String>,
    pub working_directory: Option<String>,
}

/// Raw registry row returned by `GogRegistryReader`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GogRegistryRecord {
    pub subkey_name: String,
    pub game_id: Option<String>,
    pub game_name: Option<String>,
    pub install_path: Option<String>,
    pub exe_path: Option<String>,
    pub launch_param: Option<String>,
    pub working_dir: Option<String>,
}

/// Platform seam for reading `HKLM\SOFTWARE\{WOW6432Node\,}GOG.com\Games\*`.
pub trait GogRegistryReader: Send {
    fn read_games(&self) -> Vec<GogRegistryRecord>;
}

/// Parses a `goggame-*.info` JSON file, preferring primary `FileTask` entries.
pub fn parse_gog_info_json(json_content: &str) -> Option<GogGameInfo> {
    if json_content.trim().is_empty() {
        return None;
    }
    let root: Value = serde_json::from_str(json_content).ok()?;
    let obj = root.as_object()?;
    let game_id = json_non_empty_str(obj.get("gameId"))?;
    let name = json_non_empty_str(obj.get("name"))?;

    let mut rel_exe = None;
    let mut args = None;
    let mut working_dir = None;

    if let Some(tasks) = obj.get("playTasks").and_then(Value::as_array) {
        let mut selected = None;
        for task in tasks {
            let Some(t) = task.as_object() else {
                continue;
            };
            let is_primary = t.get("isPrimary").and_then(Value::as_bool) == Some(true);
            let task_type = t.get("type").and_then(Value::as_str);
            if task_type.is_none()
                || task_type.is_some_and(|ty| ty.eq_ignore_ascii_case("FileTask"))
            {
                if is_primary {
                    selected = Some(t);
                    break;
                }
                if selected.is_none() {
                    selected = Some(t);
                }
            }
        }
        if let Some(chosen) = selected {
            rel_exe = json_non_empty_str(chosen.get("path"));
            args = json_non_empty_str(chosen.get("arguments"));
            working_dir = json_non_empty_str(chosen.get("workingDir"));
        }
    }

    Some(GogGameInfo {
        game_id,
        name,
        relative_executable_path: rel_exe,
        launch_arguments: args,
        working_directory: working_dir,
    })
}

/// Imports GOG games from explicit install directories containing `goggame-*.info`.
pub fn import_gog_from_directories(
    game_directories: &[PathBuf],
    existing_profiles: &[GameProfile],
    cancel: Option<&AtomicBool>,
) -> Vec<StoreGameEntry> {
    let lookups = ExistingLookups::from_profiles(existing_profiles);
    let mut seen = HashSet::new();
    let mut entries = Vec::new();

    for dir in game_directories {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        if !dir.is_dir() {
            continue;
        }
        let norm_dir = normalize_executable_path(&dir.to_string_lossy());
        if norm_dir.is_empty() || !seen.insert(norm_dir.to_ascii_lowercase()) {
            continue;
        }
        let Some(info) = find_and_parse_gog_info(dir, None, cancel) else {
            continue;
        };
        let resolved_exe =
            resolve_gog_exe_path(dir, None, info.relative_executable_path.as_deref());
        let candidates = discover_executables_in_dir(dir, resolved_exe.as_deref(), cancel);
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        let primary_exe = resolved_exe.or_else(|| candidates.first().cloned());
        let icon_path = find_gog_icon(dir, Some(&info.game_id));
        let launch_target = primary_exe.clone().unwrap_or_default();
        let working_directory = info
            .working_directory
            .as_deref()
            .map(|w| dir.join(w).to_string_lossy().into_owned())
            .or_else(|| primary_exe.as_deref().and_then(get_working_directory))
            .or_else(|| Some(norm_dir.clone()));
        let existing_id = lookups.find(
            &norm_dir,
            (!launch_target.is_empty()).then_some(launch_target.as_str()),
            primary_exe.as_deref(),
        );

        entries.push(StoreGameEntry {
            platform: GameStorePlatform::Gog,
            store_id: info.game_id,
            name: info.name,
            install_directory: norm_dir,
            launch_target,
            launch_arguments: info.launch_arguments,
            working_directory,
            primary_executable_path: primary_exe,
            candidate_executables: candidates,
            local_artwork_path: icon_path,
            already_exists: existing_id.is_some(),
            existing_profile_id: existing_id,
        });
    }

    entries.sort_by_key(|a| a.name.to_ascii_lowercase());
    entries
}

/// Imports GOG games supplied by a `GogRegistryReader`.
pub fn import_gog_from_registry(
    reader: &dyn GogRegistryReader,
    existing_profiles: &[GameProfile],
    cancel: Option<&AtomicBool>,
) -> Vec<StoreGameEntry> {
    let lookups = ExistingLookups::from_profiles(existing_profiles);
    let mut seen_ids = HashSet::new();
    let mut entries = Vec::new();

    for rec in reader.read_games() {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        let Some(install_raw) = rec
            .install_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let install_path = Path::new(install_raw);
        if !install_path.is_dir() {
            continue;
        }
        let game_id = rec
            .game_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| rec.subkey_name.trim())
            .to_string();
        if game_id.is_empty() || !seen_ids.insert(game_id.to_ascii_lowercase()) {
            continue;
        }

        let norm_dir = normalize_executable_path(install_raw);
        let info = find_and_parse_gog_info(install_path, Some(&game_id), cancel);
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        let name = rec
            .game_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| info.as_ref().map(|i| i.name.clone()))
            .unwrap_or_else(|| file_name_any_sep(&norm_dir).to_string());
        let resolved_exe = resolve_gog_exe_path(
            install_path,
            rec.exe_path.as_deref(),
            info.as_ref()
                .and_then(|i| i.relative_executable_path.as_deref()),
        );
        let args = rec
            .launch_param
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| info.as_ref().and_then(|i| i.launch_arguments.clone()));
        let working_directory = rec
            .working_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                info.as_ref()
                    .and_then(|i| i.working_directory.as_deref())
                    .map(|w| install_path.join(w).to_string_lossy().into_owned())
            })
            .or_else(|| resolved_exe.as_deref().and_then(get_working_directory))
            .or_else(|| Some(norm_dir.clone()));

        let candidates = discover_executables_in_dir(install_path, resolved_exe.as_deref(), cancel);
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        let primary_exe = resolved_exe.or_else(|| candidates.first().cloned());
        let icon_path = find_gog_icon(install_path, Some(&game_id));
        let launch_target = primary_exe.clone().unwrap_or_default();
        let existing_id = lookups.find(
            &norm_dir,
            (!launch_target.is_empty()).then_some(launch_target.as_str()),
            primary_exe.as_deref(),
        );

        entries.push(StoreGameEntry {
            platform: GameStorePlatform::Gog,
            store_id: game_id,
            name,
            install_directory: norm_dir,
            launch_target,
            launch_arguments: args,
            working_directory,
            primary_executable_path: primary_exe,
            candidate_executables: candidates,
            local_artwork_path: icon_path,
            already_exists: existing_id.is_some(),
            existing_profile_id: existing_id,
        });
    }

    entries.sort_by_key(|a| a.name.to_ascii_lowercase());
    entries
}

/// Recovers `Store = Gog` and `StoreId` for legacy GOG profiles lacking explicit identity.
/// Refuses to guess if multiple distinct `goggame-*.info` files match.
pub fn recover_legacy_gog_store_identity(profile: &mut GameProfile) {
    if profile.store.is_some() || profile.effective_store() != GameStorePlatform::Standalone {
        return;
    }
    let Some(install_dir) = profile.install_directory.as_deref() else {
        return;
    };
    let Some(launch_target) = profile
        .launch_target
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    else {
        return;
    };
    if !is_fully_qualified_path(install_dir)
        || profile.executable_path.is_empty()
        || !is_fully_qualified_path(&profile.executable_path)
    {
        return;
    }
    let executable = normalize_executable_path(&profile.executable_path);
    if executable.is_empty()
        || !executable.eq_ignore_ascii_case(&normalize_executable_path(launch_target))
    {
        return;
    }

    let install_path = Path::new(install_dir);
    let Ok(read_dir) = fs::read_dir(install_path) else {
        return;
    };
    let mut matched_id: Option<String> = None;
    for entry in read_dir.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !has_ascii_prefix_and_suffix(fname, "goggame-", ".info") {
            continue;
        }
        let Some(json) = read_bounded_utf8(&path, MAX_MANIFEST_BYTES) else {
            continue;
        };
        let Some(info) = parse_gog_info_json(&json) else {
            continue;
        };
        let expected_name = format!("goggame-{}.info", info.game_id);
        if !fname.eq_ignore_ascii_case(&expected_name) {
            continue;
        }
        let Some(info_exe) =
            resolve_gog_exe_path(install_path, None, info.relative_executable_path.as_deref())
        else {
            continue;
        };
        if !executable.eq_ignore_ascii_case(&info_exe) {
            continue;
        }
        if let Some(existing) = matched_id.as_deref()
            && !existing.eq_ignore_ascii_case(&info.game_id)
        {
            return;
        }
        matched_id = Some(info.game_id);
    }

    if let Some(id) = matched_id {
        profile.store = Some(GameStorePlatform::Gog);
        profile.store_id = Some(id);
    }
}

fn resolve_gog_exe_path(
    install_dir: &Path,
    reg_exe: Option<&str>,
    info_rel_exe: Option<&str>,
) -> Option<String> {
    for raw in [reg_exe, info_rel_exe].into_iter().flatten() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let candidate = if is_fully_qualified_path(trimmed) {
            PathBuf::from(trimmed)
        } else {
            install_dir.join(trimmed)
        };
        if candidate.is_file() {
            return Some(normalize_executable_path(&candidate.to_string_lossy()));
        }
    }
    None
}

fn find_and_parse_gog_info(
    install_dir: &Path,
    game_id: Option<&str>,
    cancel: Option<&AtomicBool>,
) -> Option<GogGameInfo> {
    if let Some(id) = game_id.map(str::trim).filter(|s| !s.is_empty()) {
        let exact = install_dir.join(format!("goggame-{id}.info"));
        if let Some(json) = read_bounded_utf8(&exact, MAX_MANIFEST_BYTES)
            && let Some(parsed) = parse_gog_info_json(&json)
        {
            return Some(parsed);
        }
    }
    let read_dir = fs::read_dir(install_dir).ok()?;
    for entry in read_dir.flatten() {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return None;
        }
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if has_ascii_prefix_and_suffix(fname, "goggame-", ".info")
            && let Some(json) = read_bounded_utf8(&path, MAX_MANIFEST_BYTES)
            && let Some(parsed) = parse_gog_info_json(&json)
        {
            return Some(parsed);
        }
    }
    None
}

fn find_gog_icon(install_dir: &Path, game_id: Option<&str>) -> Option<String> {
    let is_non_empty_file = |p: &Path| {
        fs::metadata(p).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
    };
    if let Some(id) = game_id.map(str::trim).filter(|s| !s.is_empty()) {
        let exact = install_dir.join(format!("goggame-{id}.ico"));
        if is_non_empty_file(&exact) {
            return Some(normalize_executable_path(&exact.to_string_lossy()));
        }
    }
    let read_dir = fs::read_dir(install_dir).ok()?;
    for entry in read_dir.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if has_ascii_prefix_and_suffix(fname, "goggame-", ".ico") && is_non_empty_file(&path) {
            return Some(normalize_executable_path(&path.to_string_lossy()));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Xbox / Microsoft Store (`.GamingRoot` + `MicrosoftGame.Config`)
// ---------------------------------------------------------------------------

/// Parsed Xbox `MicrosoftGame.Config` XML metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XboxGameConfig {
    pub display_name: String,
    pub identity_name: Option<String>,
    pub executable_name: Option<String>,
    pub application_id: String,
    pub logo_relative_path: Option<String>,
}

/// Platform seam mapping installed AppModel package root folders to family names.
pub trait XboxPackageLookup: Send {
    fn package_family_names_by_dir(&self) -> HashMap<String, String>;
}

/// Parses a Windows `.GamingRoot` file (`"RGBX"` + u32 version + UTF-16LE path, with UTF-8 fallback).
pub fn parse_gaming_root(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    if bytes.len() > 8 && &bytes[..4] == b"RGBX" {
        let payload = &bytes[8..];
        let units: Vec<u16> = payload
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        let decoded = String::from_utf16_lossy(&units);
        let trimmed = decoded.trim().trim_start_matches(['\\', '/']);
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    let text = String::from_utf8_lossy(bytes);
    let trimmed = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Extracts `<Name>_<PublisherId>` from `<Name>_<Version>_<Arch>_<ResourceId>_<PublisherId>`.
pub fn extract_package_family_name_from_full_name(package_full_name: &str) -> Option<String> {
    let trimmed = package_full_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('_').collect();
    if parts.len() < 5 {
        return None;
    }
    Some(format!("{}_{}", parts[0], parts[parts.len() - 1]))
}

/// Parses `MicrosoftGame.Config` XML without external XML dependencies.
pub fn parse_microsoft_game_config(xml_content: &str) -> Option<XboxGameConfig> {
    if xml_content.trim().is_empty() {
        return None;
    }
    let tags = scan_xml_start_tags(xml_content);
    let root = tags.first()?;
    if !root.local_name.eq_ignore_ascii_case("Game") {
        return None;
    }

    let identity = tags
        .iter()
        .find(|t| t.depth == 1 && t.local_name == "Identity");
    let identity_name = identity.and_then(|t| t.attr("Name"));

    let visuals = tags
        .iter()
        .find(|t| t.depth == 1 && t.local_name == "ShellVisuals");
    let display_name = visuals
        .and_then(|t| t.attr("DefaultDisplayName"))
        .or_else(|| identity_name.clone())?;
    let logo_relative_path = visuals.and_then(|t| {
        t.attr("Square150x150Logo")
            .or_else(|| t.attr("StoreLogo"))
            .or_else(|| t.attr("Square44x44Logo"))
    });

    let exe_tag = tags
        .iter()
        .find(|t| t.depth == 2 && t.local_name == "Executable" && t.parent_is_exe_list);
    let executable_name = exe_tag.and_then(|t| t.attr("Name"));
    let application_id = exe_tag
        .and_then(|t| t.attr("Id"))
        .unwrap_or_else(|| "App".to_string());

    Some(XboxGameConfig {
        display_name,
        identity_name,
        executable_name,
        application_id,
        logo_relative_path,
    })
}

/// Imports installed Xbox / Microsoft Store games from explicit root folders.
pub fn import_xbox_games(
    roots: &[PathBuf],
    package_lookup: Option<&dyn XboxPackageLookup>,
    existing_profiles: &[GameProfile],
    cancel: Option<&AtomicBool>,
) -> Vec<StoreGameEntry> {
    let family_by_dir: HashMap<String, String> = package_lookup
        .map(|l| {
            l.package_family_names_by_dir()
                .into_iter()
                .map(|(k, v)| (normalize_executable_path(&k).to_ascii_lowercase(), v))
                .collect()
        })
        .unwrap_or_default();

    let lookups = ExistingLookups::from_profiles(existing_profiles);
    let mut seen_dirs = HashSet::new();
    let mut entries = Vec::new();

    for root in roots {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        let Ok(read_dir) = fs::read_dir(root) else {
            continue;
        };
        for item in read_dir.flatten() {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                break;
            }
            let game_dir = item.path();
            if !game_dir.is_dir() {
                continue;
            }
            let norm_game_dir = normalize_executable_path(&game_dir.to_string_lossy());
            if norm_game_dir.is_empty() || !seen_dirs.insert(norm_game_dir.to_ascii_lowercase()) {
                continue;
            }
            let Some(config_path) = find_microsoft_game_config(&game_dir) else {
                continue;
            };
            let Some(xml) = read_bounded_utf8(&config_path, MAX_MANIFEST_BYTES) else {
                continue;
            };
            let Some(parsed) = parse_microsoft_game_config(&xml) else {
                continue;
            };
            let config_dir = config_path.parent().unwrap_or(&game_dir);
            let config_dir_str = normalize_executable_path(&config_dir.to_string_lossy());
            let preferred_exe = parsed.executable_name.as_deref().and_then(|rel| {
                let candidate = config_dir.join(rel);
                candidate
                    .is_file()
                    .then(|| normalize_executable_path(&candidate.to_string_lossy()))
            });
            let candidates =
                discover_executables_in_dir(config_dir, preferred_exe.as_deref(), cancel);
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                break;
            }
            let primary_exe = preferred_exe.or_else(|| candidates.first().cloned());

            let family_name = resolve_package_family_name(
                &norm_game_dir,
                &config_dir_str,
                parsed.identity_name.as_deref(),
                &family_by_dir,
            );
            let launch_target = if let Some(ref fam) = family_name {
                format!("shell:AppsFolder\\{fam}!{}", parsed.application_id)
            } else {
                primary_exe.clone().unwrap_or_default()
            };
            let artwork_path = parsed.logo_relative_path.as_deref().and_then(|rel| {
                let candidate = config_dir.join(rel);
                candidate
                    .is_file()
                    .then(|| normalize_executable_path(&candidate.to_string_lossy()))
            });
            let existing_id = lookups.find(
                &norm_game_dir,
                (!launch_target.is_empty()).then_some(launch_target.as_str()),
                primary_exe.as_deref(),
            );
            let working_directory = primary_exe
                .as_deref()
                .and_then(get_working_directory)
                .or_else(|| Some(config_dir_str.clone()));
            let store_id = family_name
                .or(parsed.identity_name)
                .unwrap_or_else(|| file_name_any_sep(&norm_game_dir).to_string());

            entries.push(StoreGameEntry {
                platform: GameStorePlatform::Xbox,
                store_id,
                name: parsed.display_name,
                install_directory: config_dir_str,
                launch_target,
                launch_arguments: None,
                working_directory,
                primary_executable_path: primary_exe,
                candidate_executables: candidates,
                local_artwork_path: artwork_path,
                already_exists: existing_id.is_some(),
                existing_profile_id: existing_id,
            });
        }
    }

    entries.sort_by_key(|a| a.name.to_ascii_lowercase());
    entries
}

fn find_microsoft_game_config(game_dir: &Path) -> Option<PathBuf> {
    let content = game_dir.join("Content").join("MicrosoftGame.Config");
    if content.is_file() {
        return Some(content);
    }
    let direct = game_dir.join("MicrosoftGame.Config");
    if direct.is_file() {
        return Some(direct);
    }
    None
}

fn resolve_package_family_name(
    game_dir: &str,
    config_dir: &str,
    identity_name: Option<&str>,
    by_dir: &HashMap<String, String>,
) -> Option<String> {
    if let Some(f) = by_dir.get(&config_dir.to_ascii_lowercase()) {
        return Some(f.clone());
    }
    if let Some(f) = by_dir.get(&game_dir.to_ascii_lowercase()) {
        return Some(f.clone());
    }
    if let Some(identity) = identity_name.map(str::trim).filter(|s| !s.is_empty()) {
        let prefix = format!("{}_", identity.to_ascii_lowercase());
        return by_dir
            .values()
            .find(|fam| fam.to_ascii_lowercase().starts_with(&prefix))
            .cloned();
    }
    None
}

// ---------------------------------------------------------------------------
// Minimal XML start-tag scanner for MicrosoftGame.Config
// ---------------------------------------------------------------------------

struct XmlTagInfo {
    local_name: String,
    depth: usize,
    parent_is_exe_list: bool,
    attrs: Vec<(String, String)>,
}

impl XmlTagInfo {
    fn attr(&self, name: &str) -> Option<String> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }
}

fn scan_xml_start_tags(xml: &str) -> Vec<XmlTagInfo> {
    let bytes = xml.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<String> = Vec::new();
    let mut tags = Vec::new();

    while i < bytes.len() {
        let Some(rel_lt) = xml[i..].find('<') else {
            break;
        };
        i += rel_lt;
        if xml[i..].starts_with("<!--") {
            match xml[i + 4..].find("-->") {
                Some(end) => i += 4 + end + 3,
                None => break,
            }
            continue;
        }
        if xml[i..].starts_with("<?") {
            match xml[i + 2..].find("?>") {
                Some(end) => i += 2 + end + 2,
                None => break,
            }
            continue;
        }
        if xml[i..].starts_with("<![CDATA[") {
            match xml[i + 9..].find("]]>") {
                Some(end) => i += 9 + end + 3,
                None => break,
            }
            continue;
        }
        if xml[i..].starts_with("</") {
            stack.pop();
            match xml[i + 2..].find('>') {
                Some(end) => i += 2 + end + 1,
                None => break,
            }
            continue;
        }
        i += 1; // skip '<'
        let Some((raw_tag, consumed)) = extract_xml_tag_contents(&xml[i..]) else {
            break;
        };
        i += consumed;
        let trimmed = raw_tag.trim();
        let self_closing = trimmed.ends_with('/');
        let inner = trimmed.trim_end_matches('/').trim();
        if inner.is_empty() {
            continue;
        }
        let name_end = inner
            .find(|c: char| c.is_whitespace())
            .unwrap_or(inner.len());
        let raw_name = &inner[..name_end];
        let local_name = raw_name.rsplit(':').next().unwrap_or(raw_name).to_string();
        let attrs = parse_xml_attributes(&inner[name_end..]);
        let depth = stack.len();
        let parent_is_exe_list = stack.last().is_some_and(|p| p == "ExecutableList");
        tags.push(XmlTagInfo {
            local_name: local_name.clone(),
            depth,
            parent_is_exe_list,
            attrs,
        });
        if !self_closing {
            stack.push(local_name);
        }
    }
    tags
}

fn extract_xml_tag_contents(s: &str) -> Option<(&str, usize)> {
    let mut quote: Option<char> = None;
    for (idx, ch) in s.char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '>' => return Some((&s[..idx], idx + 1)),
            None => {}
        }
    }
    None
}

fn parse_xml_attributes(src: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let mut rest = src.trim_start();
    while !rest.is_empty() {
        let Some(eq_idx) = rest.find('=') else {
            break;
        };
        let key = rest[..eq_idx].trim();
        let after_eq = rest[eq_idx + 1..].trim_start();
        let Some(quote) = after_eq.chars().next().filter(|&c| c == '"' || c == '\'') else {
            break;
        };
        let val_start = quote.len_utf8();
        let Some(val_end) = after_eq[val_start..].find(quote) else {
            break;
        };
        let raw_val = &after_eq[val_start..val_start + val_end];
        if !key.is_empty() {
            attrs.push((key.to_string(), decode_xml_entities(raw_val)));
        }
        rest = after_eq[val_start + val_end + val_start..].trim_start();
    }
    attrs
}

fn has_ascii_prefix_and_suffix(name: &str, prefix: &str, suffix: &str) -> bool {
    name.len() > prefix.len() + suffix.len()
        && name
            .get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        && name
            .len()
            .checked_sub(suffix.len())
            .and_then(|start| name.get(start..))
            .is_some_and(|s| s.eq_ignore_ascii_case(suffix))
}

fn decode_xml_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

// ---------------------------------------------------------------------------
// JSON & URI helpers
// ---------------------------------------------------------------------------

fn json_non_empty_str(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(crate) fn uri_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_vdf_and_acf_parsing() {
        let vdf = r#"
        "libraryfolders"
        {
            // comment
            "0"
            {
                "path" "C:\\Program Files (x86)\\Steam"
            }
            "1"
            {
                "path" "D:\\SteamLibrary"
            }
            "2" "E:\\ExtraSteam"
        }
        "#;
        let libs = parse_library_folders_vdf(vdf);
        assert_eq!(
            libs,
            vec![
                r"C:\Program Files (x86)\Steam",
                r"D:\SteamLibrary",
                r"E:\ExtraSteam"
            ]
        );

        let acf = r#"
        "AppState"
        {
            "appid" "1245620"
            "name" "ELDEN RING"
            "installdir" "ELDEN RING"
        }
        "#;
        let parsed = parse_app_manifest_acf(acf, Some(r"D:\SteamLibrary")).unwrap();
        assert_eq!(parsed.steam_app_id, 1_245_620);
        assert_eq!(parsed.name, "ELDEN RING");
        assert!(parsed.install_directory.ends_with("ELDEN RING"));
    }

    #[test]
    fn epic_gog_and_xbox_manifest_parsing() {
        let epic_incomplete = r#"{"bIsIncompleteInstall":true,"AppName":"Foo","DisplayName":"Foo","InstallLocation":"C:\\Foo"}"#;
        assert!(parse_epic_manifest_item(epic_incomplete).is_none());

        let epic = r#"{
            "bIsIncompleteInstall": false,
            "AppName": "Sugar",
            "DisplayName": "Rocket League",
            "InstallLocation": "C:\\Games\\RocketLeague",
            "LaunchExecutable": "Binaries/Win64/RocketLeague.exe",
            "CatalogNamespace": "9773aa1aa54f4f7b80e44bef04986cea",
            "CatalogItemId": "530145df28a24424923f5828cc9031a1"
        }"#;
        let parsed_epic = parse_epic_manifest_item(epic).unwrap();
        assert_eq!(parsed_epic.app_name, "Sugar");
        assert!(
            parsed_epic
                .launch_uri
                .contains("%3ASugar?action=launch&silent=true")
        );

        let gog = r#"{
            "gameId": "1207658924",
            "name": "The Witcher 3",
            "playTasks": [
                { "type": "URLTask", "path": "https://example.com" },
                { "type": "FileTask", "isPrimary": true, "path": "bin\\x64\\witcher3.exe", "arguments": "-dx12" }
            ]
        }"#;
        let parsed_gog = parse_gog_info_json(gog).unwrap();
        assert_eq!(parsed_gog.game_id, "1207658924");
        assert_eq!(
            parsed_gog.relative_executable_path.as_deref(),
            Some(r"bin\x64\witcher3.exe")
        );
        assert_eq!(parsed_gog.launch_arguments.as_deref(), Some("-dx12"));

        let mut gaming_root = b"RGBX\x01\x00\x00\x00".to_vec();
        for ch in "XboxGames\\\0".encode_utf16() {
            gaming_root.extend_from_slice(&ch.to_le_bytes());
        }
        assert_eq!(
            parse_gaming_root(&gaming_root).as_deref(),
            Some("XboxGames\\")
        );

        let xbox_xml = r#"<?xml version="1.0" encoding="utf-8"?>
        <Game configVersion="1">
            <Identity Name="Microsoft.HaloInfinite" Publisher="CN=Microsoft" />
            <ShellVisuals DefaultDisplayName="Halo &amp; Friends" Square150x150Logo="Assets\Logo.png" />
            <ExecutableList>
                <Executable Name="game\HaloInfinite.exe" Id="Game" />
            </ExecutableList>
        </Game>"#;
        let parsed_xbox = parse_microsoft_game_config(xbox_xml).unwrap();
        assert_eq!(parsed_xbox.display_name, "Halo & Friends");
        assert_eq!(parsed_xbox.application_id, "Game");
        assert_eq!(
            parsed_xbox.executable_name.as_deref(),
            Some(r"game\HaloInfinite.exe")
        );
        assert_eq!(
            extract_package_family_name_from_full_name("Microsoft.Halo_1.0.0.0_x64__8wekyb3d8bbwe")
                .as_deref(),
            Some("Microsoft.Halo_8wekyb3d8bbwe")
        );
    }

    #[test]
    fn filename_prefix_suffix_check_handles_non_ascii_without_panicking() {
        assert!(!has_ascii_prefix_and_suffix(
            "éééééééééé",
            "appmanifest_",
            ".acf"
        ));
        assert!(!has_ascii_prefix_and_suffix(
            "goggame-éééé",
            "goggame-",
            ".info"
        ));
        assert!(has_ascii_prefix_and_suffix(
            "AppManifest_12345.ACF",
            "appmanifest_",
            ".acf"
        ));
    }

    #[test]
    fn bounded_read_rejects_empty_and_oversized_files_and_gog_identity_is_exact() {
        let dir = std::env::temp_dir().join(format!(
            "preysense_importers_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let empty = dir.join("empty.info");
        fs::write(&empty, b"").unwrap();
        assert_eq!(read_bounded_utf8(&empty, 64), None);

        let large = dir.join("large.info");
        fs::write(&large, vec![b'a'; 65]).unwrap();
        assert_eq!(read_bounded_utf8(&large, 64), None);

        let ok_file = dir.join("ok.info");
        fs::write(&ok_file, "hello").unwrap();
        assert_eq!(read_bounded_utf8(&ok_file, 64).as_deref(), Some("hello"));

        // Exact executable GOG legacy recovery and 0-byte icon skip.
        let exe_dir = dir.join("bin");
        fs::create_dir_all(&exe_dir).unwrap();
        let exe_path = exe_dir.join("game.exe");
        fs::write(&exe_path, b"mz").unwrap();
        fs::write(dir.join("goggame-42.ico"), b"").unwrap();
        fs::write(
            dir.join("goggame-42.info"),
            r#"{"gameId":"42","name":"Test","playTasks":[{"type":"FileTask","isPrimary":true,"path":"bin\\game.exe"}]}"#,
        )
        .unwrap();
        assert_eq!(find_gog_icon(&dir, Some("42")), None);

        let mut profile = GameProfile {
            executable_path: exe_path.to_string_lossy().into_owned(),
            launch_target: Some(exe_path.to_string_lossy().into_owned()),
            install_directory: Some(dir.to_string_lossy().into_owned()),
            ..GameProfile::default()
        };
        recover_legacy_gog_store_identity(&mut profile);
        assert_eq!(profile.store, Some(GameStorePlatform::Gog));
        assert_eq!(profile.store_id.as_deref(), Some("42"));

        // Cancellation returns no entries when already cancelled.
        let cancelled = AtomicBool::new(true);
        assert!(import_gog_from_directories(std::slice::from_ref(&dir), &[], Some(&cancelled)).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
