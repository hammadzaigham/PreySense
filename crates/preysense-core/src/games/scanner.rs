//! On-demand, cancellable game directory scanner with junction/symlink loop
//! safety, utility executable filtering, folder grouping, and duplicate detection.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::metadata::{ExecutableMetadataReader, extract_metadata, get_working_directory};
use super::profile::{GameProfile, normalize_executable_path};

const EXCLUDED_DIRECTORY_NAMES: &[&str] = &[
    "_commonredist",
    "__installer",
    "anticheat",
    "battleye",
    "crashhandler",
    "crashreport",
    "crashreporter",
    "directx",
    "dotnet",
    "easyanticheat",
    "installer",
    "prerequisites",
    "redist",
    "redistributables",
    "support",
    "vcredist",
];

const IGNORED_EXECUTABLE_SUBSTRINGS: &[&str] = &[
    "unins",
    "uninstall",
    "setup",
    "redist",
    "vcredist",
    "vc_redist",
    "dxsetup",
    "dotnetfx",
    "crashreport",
    "crashhandler",
    "crashpad",
    "unitycrashhandler",
    "ue4prereq",
    "ueprereq",
    "prereq",
    "easyanticheat",
    "eac_",
    "battleye",
    "beservice",
    "updater",
    "autoupdate",
    "configtool",
    "webhelper",
    "cefprocess",
    "telemetry",
    "diagnostics",
    "installer",
    "downloader",
    "bootstrapper",
    "crashreporter",
    "crash_reporter",
    "subprocess",
    "webview",
    "cefsharp",
    "eula",
];

const DEPRIORITIZED_EXECUTABLE_SUBSTRINGS: &[&str] = &[
    "launcher",
    "settings",
    "config",
    "helper",
    "update",
    "server",
    "dedicated",
    "benchmark",
    "editor",
];

/// Grouped game candidate discovered by `GameDirectoryScanner`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedGameCandidate {
    pub display_name: String,
    pub primary_executable_path: String,
    pub install_directory: String,
    pub working_directory: Option<String>,
    pub executable_paths: Vec<String>,
    pub already_exists: bool,
    pub existing_profile_id: Option<String>,
}

/// Scans game root directories synchronously on the caller's thread.
#[derive(Debug, Default, Clone, Copy)]
pub struct GameDirectoryScanner;

impl GameDirectoryScanner {
    pub fn scan(
        &self,
        root_directories: &[PathBuf],
        existing_profiles: &[GameProfile],
        max_depth: usize,
        cancel: Option<&AtomicBool>,
    ) -> Vec<ScannedGameCandidate> {
        self.scan_with_metadata(root_directories, existing_profiles, max_depth, cancel, None)
    }

    /// Scans game root directories and resolves display names via `metadata_reader`
    /// (`ProductName` -> `FileDescription` -> stem -> folder name), matching C#.
    pub fn scan_with_metadata(
        &self,
        root_directories: &[PathBuf],
        existing_profiles: &[GameProfile],
        max_depth: usize,
        cancel: Option<&AtomicBool>,
        metadata_reader: Option<&dyn ExecutableMetadataReader>,
    ) -> Vec<ScannedGameCandidate> {
        let clamped_depth = max_depth.clamp(1, 10);
        let mut seen_roots = HashSet::new();
        let mut roots = Vec::new();
        for root in root_directories {
            let text = root.to_string_lossy();
            let norm = normalize_executable_path(&text);
            if norm.is_empty() || !root.is_dir() {
                continue;
            }
            if seen_roots.insert(norm.to_ascii_lowercase()) {
                roots.push(root.clone());
            }
        }
        if roots.is_empty() {
            return Vec::new();
        }

        let mut visited_dirs = HashSet::new();
        let mut grouped_exes: HashMap<String, Vec<ExeEntry>> = HashMap::new();
        for root in &roots {
            if is_cancelled(cancel) {
                break;
            }
            if non_reparse_metadata(root).is_none() {
                continue;
            }
            scan_recursive(
                root,
                root,
                0,
                clamped_depth,
                &mut visited_dirs,
                &mut grouped_exes,
                cancel,
            );
        }

        let existing_by_exe = build_existing_exe_lookup(existing_profiles);
        let existing_by_dir = build_existing_dir_lookup(existing_profiles);

        let mut results = Vec::with_capacity(grouped_exes.len());
        for (game_folder, entries) in grouped_exes {
            if is_cancelled(cancel) {
                break;
            }
            if entries.is_empty() {
                continue;
            }
            let folder_name = Path::new(&game_folder)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();

            let mut ranked: Vec<(i32, String, ExeEntry)> = entries
                .into_iter()
                .map(|entry| {
                    let score = score_executable(&entry, &folder_name);
                    let lower_path = entry.full_path.to_ascii_lowercase();
                    (score, lower_path, entry)
                })
                .collect();
            ranked.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| b.2.file_size.cmp(&a.2.file_size))
                    .then_with(|| a.1.cmp(&b.1))
            });

            let primary = ranked[0].2.clone();
            let mut seen_paths = HashSet::new();
            let mut all_paths = Vec::with_capacity(ranked.len());
            for (_, lower_path, entry) in ranked {
                if seen_paths.insert(lower_path) {
                    all_paths.push(entry.full_path);
                }
            }

            let existing_id = find_existing_profile_id(
                &all_paths,
                &game_folder,
                &existing_by_exe,
                &existing_by_dir,
            );
            let display_name = if let Some(reader) = metadata_reader {
                let meta = extract_metadata(&primary.full_path, None, Some(reader));
                let name = meta.display_name.trim();
                if !name.is_empty() {
                    name.to_owned()
                } else {
                    folder_name
                }
            } else if !primary.stem.trim().is_empty() {
                primary.stem.clone()
            } else {
                folder_name
            };

            results.push(ScannedGameCandidate {
                display_name,
                working_directory: get_working_directory(&primary.full_path),
                primary_executable_path: primary.full_path,
                install_directory: game_folder,
                executable_paths: all_paths,
                already_exists: existing_id.is_some(),
                existing_profile_id: existing_id,
            });
        }

        results.sort_by(|a, b| {
            a.display_name
                .to_ascii_lowercase()
                .cmp(&b.display_name.to_ascii_lowercase())
        });
        results
    }
}

/// True for installer, crash handler, anti-cheat, updater, and runtime helper executables.
pub fn is_ignored_executable(file_name_without_extension: &str) -> bool {
    let trimmed = file_name_without_extension.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    IGNORED_EXECUTABLE_SUBSTRINGS
        .iter()
        .any(|token| lower.contains(token))
}

fn is_excluded_directory(directory_name: &str) -> bool {
    let trimmed = directory_name.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    EXCLUDED_DIRECTORY_NAMES
        .iter()
        .any(|excluded| lower == *excluded || lower.contains(excluded))
}

fn non_reparse_metadata(path: &Path) -> Option<fs::Metadata> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return None;
        }
    }
    Some(meta)
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

#[derive(Debug, Clone)]
struct ExeEntry {
    full_path: String,
    stem: String,
    file_size: u64,
}

fn scan_recursive(
    root: &Path,
    current_dir: &Path,
    depth: usize,
    max_depth: usize,
    visited_dirs: &mut HashSet<String>,
    grouped_exes: &mut HashMap<String, Vec<ExeEntry>>,
    cancel: Option<&AtomicBool>,
) {
    if is_cancelled(cancel) {
        return;
    }
    let norm = normalize_executable_path(&current_dir.to_string_lossy());
    if norm.is_empty() || !visited_dirs.insert(norm.to_ascii_lowercase()) {
        return;
    }

    let Ok(read_dir) = fs::read_dir(current_dir) else {
        return;
    };

    let mut sub_dirs = Vec::new();
    let group_folder = resolve_game_group_folder(root, current_dir);

    for entry in read_dir.flatten() {
        if is_cancelled(cancel) {
            return;
        }
        let path = entry.path();
        let Some(meta) = non_reparse_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if depth < max_depth {
                let dir_name = entry.file_name().to_string_lossy().into_owned();
                if !is_excluded_directory(&dir_name) {
                    sub_dirs.push(path);
                }
            }
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let is_exe = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
        if !is_exe {
            continue;
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if is_ignored_executable(&stem) {
            continue;
        }
        let full_path = normalize_executable_path(&path.to_string_lossy());
        grouped_exes
            .entry(group_folder.clone())
            .or_default()
            .push(ExeEntry {
                full_path,
                stem,
                file_size: meta.len(),
            });
    }

    for sub_dir in sub_dirs {
        scan_recursive(
            root,
            &sub_dir,
            depth + 1,
            max_depth,
            visited_dirs,
            grouped_exes,
            cancel,
        );
    }
}

fn resolve_game_group_folder(root: &Path, current_dir: &Path) -> String {
    if let Ok(rel) = current_dir.strip_prefix(root)
        && let Some(first) = rel.components().next()
    {
        return normalize_executable_path(&root.join(first.as_os_str()).to_string_lossy());
    }
    normalize_executable_path(&current_dir.to_string_lossy())
}

fn score_executable(entry: &ExeEntry, game_folder_name: &str) -> i32 {
    let mut score = 0;
    let lower = entry.stem.to_ascii_lowercase();
    let folder_compact = game_folder_name.replace(' ', "").to_ascii_lowercase();
    if !folder_compact.is_empty() && lower.contains(&folder_compact) {
        score += 50;
    }
    if lower.contains("shipping") {
        score += 30;
    }
    for deprio in DEPRIORITIZED_EXECUTABLE_SUBSTRINGS {
        if lower.contains(deprio) {
            score -= 40;
        }
    }
    score
}

fn build_existing_exe_lookup(profiles: &[GameProfile]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for profile in profiles {
        let norm = normalize_executable_path(&profile.executable_path);
        if !norm.is_empty() {
            map.entry(norm.to_ascii_lowercase())
                .or_insert_with(|| profile.id.clone());
        }
        for rt in &profile.runtime_executables {
            let norm_rt = normalize_executable_path(rt);
            if !norm_rt.is_empty() {
                map.entry(norm_rt.to_ascii_lowercase())
                    .or_insert_with(|| profile.id.clone());
            }
        }
    }
    map
}

fn build_existing_dir_lookup(profiles: &[GameProfile]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for profile in profiles {
        if let Some(dir) = profile.install_directory.as_deref() {
            let norm = normalize_executable_path(dir);
            if !norm.is_empty() {
                map.entry(norm.to_ascii_lowercase())
                    .or_insert_with(|| profile.id.clone());
            }
        }
    }
    map
}

fn find_existing_profile_id(
    candidate_exes: &[String],
    install_dir: &str,
    existing_by_exe: &HashMap<String, String>,
    existing_by_dir: &HashMap<String, String>,
) -> Option<String> {
    for exe in candidate_exes {
        if let Some(id) = existing_by_exe.get(&exe.to_ascii_lowercase()) {
            return Some(id.clone());
        }
    }
    existing_by_dir
        .get(&install_dir.to_ascii_lowercase())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeMetaReader;

    impl ExecutableMetadataReader for FakeMetaReader {
        fn read_version_strings(
            &self,
            executable_path: &str,
        ) -> Option<(Option<String>, Option<String>, Option<String>)> {
            if executable_path.to_ascii_lowercase().contains("mygame.exe") {
                Some((Some("My Real Game Title".into()), None, None))
            } else {
                None
            }
        }

        fn extract_icon_bytes(&self, _executable_path: &str, _desired_size: u32) -> Option<Vec<u8>> {
            None
        }
    }

    #[test]
    fn scan_with_metadata_uses_pe_title_scores_primary_and_skips_utilities() {
        let dir = std::env::temp_dir().join(format!(
            "preysense_scanner_meta_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let game_dir = dir.join("MyGame");
        let redist_dir = game_dir.join("_CommonRedist");
        fs::create_dir_all(&redist_dir).unwrap();
        fs::write(game_dir.join("unins000.exe"), vec![0u8; 500]).unwrap();
        fs::write(game_dir.join("CrashReportClient.exe"), vec![0u8; 500]).unwrap();
        fs::write(game_dir.join("MyGameLauncher.exe"), vec![0u8; 600]).unwrap();
        fs::write(game_dir.join("MyGame.exe"), vec![0u8; 100]).unwrap();
        fs::write(redist_dir.join("vc_redist.x64.exe"), vec![0u8; 800]).unwrap();

        let results = GameDirectoryScanner.scan_with_metadata(
            std::slice::from_ref(&dir),
            &[],
            4,
            None,
            Some(&FakeMetaReader),
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].display_name, "My Real Game Title");
        assert!(results[0].primary_executable_path.ends_with("MyGame.exe"));
        assert_eq!(results[0].executable_paths.len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }
}
