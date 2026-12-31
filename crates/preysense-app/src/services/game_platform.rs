//! Concrete Windows platform adapters for `preysense_core::games`:
//! - `discover_steam_path` (registry + standard Program Files fallbacks).
//! - `discover_epic_manifests_dir` (`%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests`).
//! - `discover_xbox_game_roots` (fixed drives via `GetLogicalDrives`/`GetDriveTypeW`, `.GamingRoot`, `XboxGames`).
//! - `Win32GogRegistryReader` reading `HKLM\SOFTWARE\{WOW6432Node\,}GOG.com\Games\*`.
//! - `Win32XboxPackageLookup` reading `HKCU\...\AppModel\Repository\Packages\*`.
//! - `build_production_store_discovery` assembling Steam, Epic, GOG, and Xbox sources.
//! - `Win32GameProcessLauncher` using `ShellExecuteW` and checking token elevation.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use preysense_config::logger::BoundedFileLogger;
use preysense_core::games::importers::{
    GogRegistryReader, GogRegistryRecord, XboxPackageLookup,
    extract_package_family_name_from_full_name, import_epic_games, import_gog_from_directories,
    import_gog_from_registry, import_steam_games, import_xbox_games, parse_gaming_root,
};
use preysense_core::games::launcher::{
    GameLaunchRequest, GameLaunchResult, GameProcessLauncher, LaunchPrivilegeStrategy,
};
use preysense_core::games::profile::{GameProfile, GameStorePlatform, normalize_executable_path};
use preysense_core::games::store_discovery::{GameStoreDiscovery, StoreSourceEntry};
use preysense_platform::win32::{
    LaunchRequest as PlatformLaunchRequest, is_current_process_elevated, launch_de_elevated,
};
use preysense_platform::windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use preysense_platform::windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IDispatch, IServiceProvider,
};
use preysense_platform::windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    REG_SAM_FLAGS, REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
};
use preysense_platform::windows::Win32::System::Variant::VARIANT;
use preysense_platform::windows::Win32::UI::Shell::{
    AO_NONE, ApplicationActivationManager, IApplicationActivationManager, IShellBrowser,
    IShellDispatch2, IShellFolderViewDual2, IShellWindows, SVGIO_BACKGROUND, SWC_DESKTOP,
    SWFO_NEEDDISPATCH, ShellExecuteW, ShellWindows,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use preysense_platform::windows_core::{BSTR, GUID, HSTRING, Interface, PCWSTR, PWSTR};

struct HkeyGuard(HKEY);

impl Drop for HkeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was opened via `RegOpenKeyExW` and is closed once.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

fn reg_query_string(hkey: HKEY, name: &str) -> Option<String> {
    let name_w = HSTRING::from(name);
    let mut ty = REG_VALUE_TYPE::default();
    let mut byte_len: u32 = 0;
    // SAFETY: Probes required value byte length with null output buffer.
    if unsafe {
        RegQueryValueExW(
            hkey,
            &name_w,
            None,
            Some(&mut ty),
            None,
            Some(&mut byte_len),
        )
    }
    .is_err()
        || byte_len == 0
        || byte_len > 64 * 1024
    {
        return None;
    }
    let mut buf = vec![0u8; byte_len as usize];
    // SAFETY: `buf` holds `byte_len` writable bytes.
    if unsafe {
        RegQueryValueExW(
            hkey,
            &name_w,
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut byte_len),
        )
    }
    .is_err()
        || (byte_len as usize) > buf.len()
    {
        return None;
    }
    let units: Vec<u16> = buf[..byte_len as usize]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    let text = String::from_utf16_lossy(&units);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn reg_read_string_at(
    root: HKEY,
    subkey: &str,
    value_name: &str,
    view_flag: REG_SAM_FLAGS,
) -> Option<String> {
    let sub_w = HSTRING::from(subkey);
    let mut hkey = HKEY::default();
    // SAFETY: Read-only registry key query.
    if unsafe { RegOpenKeyExW(root, &sub_w, Some(0), KEY_READ | view_flag, &mut hkey) }.is_err() {
        return None;
    }
    let _guard = HkeyGuard(hkey);
    reg_query_string(hkey, value_name)
}

/// Discovers the Steam installation directory via HKCU, HKLM (WOW6432Node & native),
/// and standard `Program Files` locations. Shared by store discovery and artwork fetching.
pub fn discover_steam_path() -> Option<String> {
    let reg_candidates = [
        (
            HKEY_CURRENT_USER,
            r"Software\Valve\Steam",
            "SteamPath",
            REG_SAM_FLAGS(0),
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Valve\Steam",
            "InstallPath",
            KEY_WOW64_32KEY,
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Valve\Steam",
            "InstallPath",
            KEY_WOW64_64KEY,
        ),
    ];
    for (hive, subkey, value, flag) in reg_candidates {
        if let Some(raw) = reg_read_string_at(hive, subkey, value, flag) {
            let norm = normalize_executable_path(&raw);
            if !norm.is_empty() && Path::new(&norm).is_dir() {
                return Some(norm);
            }
        }
    }
    for env_var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(base) = std::env::var_os(env_var) {
            let candidate = PathBuf::from(base).join("Steam");
            if candidate.is_dir() {
                let norm = normalize_executable_path(&candidate.to_string_lossy());
                if !norm.is_empty() {
                    return Some(norm);
                }
            }
        }
    }
    None
}

/// Discovers the Epic Games Launcher manifests directory via `%ProgramData%`.
pub fn discover_epic_manifests_dir() -> Option<PathBuf> {
    let program_data = std::env::var_os("ProgramData")?;
    let dir = PathBuf::from(program_data)
        .join("Epic")
        .join("EpicGamesLauncher")
        .join("Data")
        .join("Manifests");
    dir.is_dir().then_some(dir)
}

/// Discovers Xbox / Microsoft Store game roots across all fixed ready drives
/// (reads `.GamingRoot` and `<Drive>\XboxGames` without touching removable or network drives).
pub fn discover_xbox_game_roots() -> Vec<PathBuf> {
    const DRIVE_FIXED: u32 = 3;
    const MAX_GAMING_ROOT_BYTES: u64 = 4096;

    // SAFETY: `GetLogicalDrives` takes no pointers and returns a 26-bit drive mask.
    let mask = unsafe { GetLogicalDrives() };
    let mut seen = HashSet::new();
    let mut roots = Vec::new();
    for bit in 0..26u8 {
        if (mask & (1u32 << bit)) == 0 {
            continue;
        }
        let letter = (b'A' + bit) as char;
        let drive_str = format!("{letter}:\\");
        let drive_w = HSTRING::from(drive_str.as_str());
        // SAFETY: `drive_w` is null-terminated UTF-16 (`X:\`).
        if unsafe { GetDriveTypeW(PCWSTR(drive_w.as_ptr())) } != DRIVE_FIXED {
            continue;
        }
        let drive_path = Path::new(&drive_str);
        let gaming_root_file = drive_path.join(".GamingRoot");
        if let Ok(meta) = fs::metadata(&gaming_root_file)
            && meta.is_file()
            && meta.len() > 0
            && meta.len() <= MAX_GAMING_ROOT_BYTES
            && let Ok(file) = fs::File::open(&gaming_root_file)
        {
            let mut bytes = Vec::with_capacity(meta.len() as usize);
            if file
                .take(MAX_GAMING_ROOT_BYTES + 1)
                .read_to_end(&mut bytes)
                .is_ok()
                && let Some(rel) = parse_gaming_root(&bytes)
            {
                let full = drive_path.join(rel);
                if full.is_dir() {
                    let norm = normalize_executable_path(&full.to_string_lossy());
                    if !norm.is_empty() && seen.insert(norm.to_ascii_lowercase()) {
                        roots.push(PathBuf::from(norm));
                    }
                }
            }
        }
        let default_xbox = drive_path.join("XboxGames");
        if default_xbox.is_dir() {
            let norm = normalize_executable_path(&default_xbox.to_string_lossy());
            if !norm.is_empty() && seen.insert(norm.to_ascii_lowercase()) {
                roots.push(PathBuf::from(norm));
            }
        }
    }
    roots
}

/// Real Windows registry reader for installed GOG games (64-bit & WOW6432Node).
#[derive(Debug, Default)]
pub struct Win32GogRegistryReader;

impl Win32GogRegistryReader {
    fn try_read_games(&self) -> Result<Vec<GogRegistryRecord>, String> {
        let mut records = Vec::new();
        let mut opened_any = false;
        let mut last_err = None;
        for flag in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            match try_read_gog_hive(flag, &mut records) {
                Ok(true) => opened_any = true,
                Ok(false) => {}
                Err(e) => last_err = Some(e),
            }
        }
        if !opened_any
            && let Some(err) = last_err
        {
            return Err(err);
        }
        Ok(records)
    }
}

impl GogRegistryReader for Win32GogRegistryReader {
    fn read_games(&self) -> Vec<GogRegistryRecord> {
        self.try_read_games().unwrap_or_default()
    }
}

struct PreloadedGogReader(Vec<GogRegistryRecord>);

impl GogRegistryReader for PreloadedGogReader {
    fn read_games(&self) -> Vec<GogRegistryRecord> {
        self.0.clone()
    }
}

fn try_read_gog_hive(
    view_flag: REG_SAM_FLAGS,
    out: &mut Vec<GogRegistryRecord>,
) -> Result<bool, String> {
    let subkey = HSTRING::from(r"SOFTWARE\GOG.com\Games");
    let mut root_key = HKEY::default();
    // SAFETY: Read-only registry key query against `HKEY_LOCAL_MACHINE`.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            &subkey,
            Some(0),
            KEY_READ | view_flag,
            &mut root_key,
        )
    };
    if status.is_err() {
        // ERROR_FILE_NOT_FOUND (2) means GOG is not installed in this view.
        if status.0 == 2 {
            return Ok(false);
        }
        return Err(format!("GOG registry open failed: {}", status.0));
    }
    let _root_guard = HkeyGuard(root_key);

    for idx in 0..4096u32 {
        let mut name_buf = [0u16; 260];
        let mut name_len = name_buf.len() as u32;
        // SAFETY: `name_buf` is valid writable UTF-16 storage matching `name_len`.
        if unsafe {
            RegEnumKeyExW(
                root_key,
                idx,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        }
        .is_err()
        {
            break;
        }
        let child_len = (name_len as usize).min(name_buf.len());
        let child_name = String::from_utf16_lossy(&name_buf[..child_len]);
        let child_w = HSTRING::from(child_name.as_str());
        let mut child_key = HKEY::default();
        // SAFETY: Read-only subkey query under `root_key`.
        if unsafe {
            RegOpenKeyExW(
                root_key,
                &child_w,
                Some(0),
                KEY_READ | view_flag,
                &mut child_key,
            )
        }
        .is_err()
        {
            continue;
        }
        let _child_guard = HkeyGuard(child_key);
        out.push(GogRegistryRecord {
            subkey_name: child_name.clone(),
            game_id: reg_query_string(child_key, "gameID").or(Some(child_name)),
            game_name: reg_query_string(child_key, "gameName"),
            install_path: reg_query_string(child_key, "path"),
            exe_path: reg_query_string(child_key, "exe"),
            launch_param: reg_query_string(child_key, "launchParam"),
            working_dir: reg_query_string(child_key, "workingDir"),
        });
    }
    Ok(true)
}

/// Real Windows AppModel registry lookup mapping installed package root folders to family names.
#[derive(Debug, Default)]
pub struct Win32XboxPackageLookup;

impl XboxPackageLookup for Win32XboxPackageLookup {
    fn package_family_names_by_dir(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        let subkey = HSTRING::from(
            r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages",
        );
        let mut root_key = HKEY::default();
        // SAFETY: Read-only registry key query against `HKEY_CURRENT_USER`.
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, Some(0), KEY_READ, &mut root_key) }
            .is_err()
        {
            return map;
        }
        let _root_guard = HkeyGuard(root_key);

        for idx in 0..8192u32 {
            let mut name_buf = [0u16; 512];
            let mut name_len = name_buf.len() as u32;
            // SAFETY: `name_buf` is valid writable UTF-16 storage matching `name_len`.
            if unsafe {
                RegEnumKeyExW(
                    root_key,
                    idx,
                    Some(PWSTR(name_buf.as_mut_ptr())),
                    &mut name_len,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .is_err()
            {
                break;
            }
            let len = (name_len as usize).min(name_buf.len());
            let full_name = String::from_utf16_lossy(&name_buf[..len]);
            let Some(family_name) = extract_package_family_name_from_full_name(&full_name) else {
                continue;
            };
            let child_w = HSTRING::from(full_name.as_str());
            let mut child_key = HKEY::default();
            // SAFETY: Read-only subkey query under `root_key`.
            if unsafe { RegOpenKeyExW(root_key, &child_w, Some(0), KEY_READ, &mut child_key) }
                .is_err()
            {
                continue;
            }
            let _child_guard = HkeyGuard(child_key);
            if let Some(root_folder) = reg_query_string(child_key, "PackageRootFolder") {
                let norm = normalize_executable_path(&root_folder);
                if !norm.is_empty() {
                    map.entry(norm.to_ascii_lowercase()).or_insert(family_name);
                }
            }
        }
        map
    }
}

/// Discovers default `<Drive>\GOG Games` directories (and their immediate subdirectories)
/// across all fixed ready drives so legacy/portable GOG installs without registry keys are found.
pub fn discover_gog_directories(extra_roots: &[String]) -> Vec<PathBuf> {
    const DRIVE_FIXED: u32 = 3;
    let mut seen = HashSet::new();
    let mut dirs = Vec::new();
    let mut push_dir_and_children = |root: &Path| {
        if !root.is_dir() {
            return;
        }
        let norm = normalize_executable_path(&root.to_string_lossy());
        if !norm.is_empty() && seen.insert(norm.to_ascii_lowercase()) {
            dirs.push(PathBuf::from(&norm));
        }
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Ok(meta) = fs::symlink_metadata(&p)
                    && meta.is_dir()
                    && !meta.file_type().is_symlink()
                {
                    let n = normalize_executable_path(&p.to_string_lossy());
                    if !n.is_empty() && seen.insert(n.to_ascii_lowercase()) {
                        dirs.push(PathBuf::from(n));
                    }
                }
            }
        }
    };

    for root in extra_roots {
        let trimmed = root.trim();
        if !trimmed.is_empty() {
            push_dir_and_children(Path::new(trimmed));
        }
    }
    // SAFETY: `GetLogicalDrives` takes no pointers and returns a 26-bit drive mask.
    let mask = unsafe { GetLogicalDrives() };
    for bit in 0..26u8 {
        if (mask & (1u32 << bit)) == 0 {
            continue;
        }
        let drive_str = format!("{}:\\", (b'A' + bit) as char);
        let drive_w = HSTRING::from(drive_str.as_str());
        // SAFETY: `drive_w` is null-terminated UTF-16 (`X:\`).
        if unsafe { GetDriveTypeW(PCWSTR(drive_w.as_ptr())) } != DRIVE_FIXED {
            continue;
        }
        let gog_root = Path::new(&drive_str).join("GOG Games");
        push_dir_and_children(&gog_root);
    }
    dirs
}

/// Builds the production multi-store discovery coordinator (Steam, Epic, GOG, Xbox).
/// Uninstalled stores return `Ok(vec![])`; genuine registry/I/O errors return `Err(...)`.
/// GOG combines registry-based discovery and directory-based scanning (for legacy/custom installs).
pub fn build_production_store_discovery(
    existing_profiles: Vec<GameProfile>,
    extra_gog_roots: Vec<String>,
) -> GameStoreDiscovery {
    let existing = Arc::new(existing_profiles);

    let steam_existing = Arc::clone(&existing);
    let epic_existing = Arc::clone(&existing);
    let gog_existing = Arc::clone(&existing);
    let xbox_existing = Arc::clone(&existing);

    let sources: Vec<StoreSourceEntry> = vec![
        (
            GameStorePlatform::Steam,
            Box::new(move |cancel| {
                let Some(steam_path) = discover_steam_path() else {
                    return Ok(Vec::new());
                };
                Ok(
                    import_steam_games(Path::new(&steam_path), &steam_existing, cancel)
                        .into_iter()
                        .map(|e| e.to_game_profile())
                        .collect(),
                )
            }),
        ),
        (
            GameStorePlatform::Epic,
            Box::new(move |cancel| {
                let Some(manifests_dir) = discover_epic_manifests_dir() else {
                    return Ok(Vec::new());
                };
                if let Err(err) = fs::read_dir(&manifests_dir) {
                    return Err(format!("Epic manifests unreadable: {err}"));
                }
                Ok(import_epic_games(&manifests_dir, &epic_existing, cancel)
                    .into_iter()
                    .map(|e| e.to_game_profile())
                    .collect())
            }),
        ),
        (
            GameStorePlatform::Gog,
            Box::new(move |cancel| {
                let mut seen_ids = HashSet::new();
                let mut results = Vec::new();
                let mut reg_err = None;
                match Win32GogRegistryReader.try_read_games() {
                    Ok(records) if !records.is_empty() => {
                        let reader = PreloadedGogReader(records);
                        for entry in import_gog_from_registry(&reader, &gog_existing, cancel) {
                            seen_ids.insert(entry.store_id.to_ascii_lowercase());
                            results.push(entry.to_game_profile());
                        }
                    }
                    Ok(_) => {}
                    Err(err) => reg_err = Some(err),
                }
                let gog_dirs = discover_gog_directories(&extra_gog_roots);
                if !gog_dirs.is_empty() {
                    for entry in import_gog_from_directories(&gog_dirs, &gog_existing, cancel) {
                        if seen_ids.insert(entry.store_id.to_ascii_lowercase()) {
                            results.push(entry.to_game_profile());
                        }
                    }
                }
                if results.is_empty()
                    && let Some(err) = reg_err
                {
                    return Err(err);
                }
                Ok(results)
            }),
        ),
        (
            GameStorePlatform::Xbox,
            Box::new(move |cancel| {
                let roots = discover_xbox_game_roots();
                if roots.is_empty() {
                    return Ok(Vec::new());
                }
                let lookup = Win32XboxPackageLookup;
                Ok(
                    import_xbox_games(&roots, Some(&lookup), &xbox_existing, cancel)
                        .into_iter()
                        .map(|e| e.to_game_profile())
                        .collect(),
                )
            }),
        ),
    ];

    GameStoreDiscovery::new(sources)
}

/// Real Win32 launcher delegating elevation decisions to `preysense_platform::win32`.
#[derive(Debug, Default)]
pub struct Win32GameProcessLauncher {
    logger: Option<Arc<BoundedFileLogger>>,
}

impl Win32GameProcessLauncher {
    pub fn with_logger(logger: Arc<BoundedFileLogger>) -> Self {
        Self {
            logger: Some(logger),
        }
    }

    fn log_warn(&self, msg: &str) {
        if let Some(logger) = self.logger.as_ref() {
            logger.warn(msg);
        }
    }
}

struct ComApartment {
    uninit: bool,
}

impl ComApartment {
    fn enter() -> Self {
        // SAFETY: Initializes STA COM on the current thread; only uninitializes
        // when this guard successfully increased the COM init refcount.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self { uninit: hr.is_ok() }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.uninit {
            // SAFETY: Paired with a successful `CoInitializeEx` on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Activates a Store / UWP / packaged app through `IApplicationActivationManager`
/// and returns its launched process ID.
fn try_activate_application(aumid: &str, arguments: &str) -> Result<u32, String> {
    let _com = ComApartment::enter();
    // SAFETY: Creates the out-of-proc system `ApplicationActivationManager` COM object.
    let manager: IApplicationActivationManager =
        unsafe { CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER) }
            .map_err(|e| format!("CoCreateInstance(ApplicationActivationManager) failed: {e}"))?;
    let aumid_w = HSTRING::from(aumid);
    let args_w = (!arguments.is_empty()).then(|| HSTRING::from(arguments));
    // SAFETY: `aumid_w` and optional `args_w` outlive the activation call.
    unsafe {
        manager.ActivateApplication(
            &aumid_w,
            args_w.as_ref().map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr())),
            AO_NONE,
        )
    }
    .map_err(|e| format!("ActivateApplication failed: {e}"))
}

/// Launches a URI, shortcut, or executable at Explorer's medium integrity level
/// through `IShellWindows -> IServiceProvider -> IShellBrowser -> IShellView ->
/// IShellFolderViewDual2 -> IShellDispatch2::ShellExecute`.
fn try_launch_via_explorer_shell_com(request: &GameLaunchRequest) -> Result<(), String> {
    let _com = ComApartment::enter();
    // SAFETY: Creates the `ShellWindows` COM proxy backed by Explorer.
    let shell_windows: IShellWindows =
        unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }
            .map_err(|e| format!("CoCreateInstance(ShellWindows) failed: {e}"))?;
    let empty = VARIANT::default();
    let mut hwnd: i32 = 0;
    // SAFETY: Requests Explorer's desktop dispatch object.
    let desktop_dispatch = unsafe {
        shell_windows.FindWindowSW(
            &empty,
            &empty,
            SWC_DESKTOP,
            &mut hwnd,
            SWFO_NEEDDISPATCH,
        )
    }
    .map_err(|e| format!("FindWindowSW(SWC_DESKTOP) failed: {e}"))?;
    let sp: IServiceProvider = desktop_dispatch
        .cast()
        .map_err(|e| format!("Desktop dispatch missing IServiceProvider: {e}"))?;
    // SID_STopLevelBrowser / IID_IShellBrowser (`000214E2-0000-0000-C000-000000000046`).
    let sid_top_level_browser = GUID::from_u128(0x0002_14E2_0000_0000_C000_0000_0000_0046);
    // SAFETY: Queries Explorer's top-level `IShellBrowser` service.
    let browser: IShellBrowser = unsafe { sp.QueryService(&sid_top_level_browser) }
        .map_err(|e| format!("QueryService(IShellBrowser) failed: {e}"))?;
    // SAFETY: Queries the active desktop `IShellView`.
    let shell_view = unsafe { browser.QueryActiveShellView() }
        .map_err(|e| format!("QueryActiveShellView failed: {e}"))?;
    // SAFETY: Explorer's desktop `IShellView` expects `IID_IDispatch` for `SVGIO_BACKGROUND`
    // and then exposes `IShellFolderViewDual2` via `QueryInterface` (matching C# GameLauncher).
    let folder_view_dispatch: IDispatch = unsafe { shell_view.GetItemObject(SVGIO_BACKGROUND) }
        .map_err(|e| format!("GetItemObject(IDispatch) failed: {e}"))?;
    let folder_view: IShellFolderViewDual2 = folder_view_dispatch
        .cast()
        .map_err(|e| format!("Desktop background dispatch missing IShellFolderViewDual2: {e}"))?;
    // SAFETY: Retrieves the Explorer-hosted `Shell.Application` dispatch object.
    let app_dispatch = unsafe { folder_view.Application() }
        .map_err(|e| format!("IShellFolderViewDual2::Application failed: {e}"))?;
    let shell_dispatch: IShellDispatch2 = app_dispatch
        .cast()
        .map_err(|e| format!("Application dispatch missing IShellDispatch2: {e}"))?;
    let file = BSTR::from(request.target.as_str());
    let args = VARIANT::from(request.arguments.as_str());
    let dir = VARIANT::from(request.working_directory.as_deref().unwrap_or(""));
    let op = VARIANT::from("");
    let show = VARIANT::from(SW_SHOWNORMAL.0);
    // SAFETY: All `BSTR`/`VARIANT` arguments outlive `IShellDispatch2::ShellExecute`.
    unsafe { shell_dispatch.ShellExecute(&file, &args, &dir, &op, &show) }
        .map_err(|e| format!("IShellDispatch2::ShellExecute failed: {e}"))
}

impl GameProcessLauncher for Win32GameProcessLauncher {
    fn is_current_process_elevated(&self) -> bool {
        is_current_process_elevated().unwrap_or(false)
    }

    fn execute_strategy(
        &mut self,
        strategy: LaunchPrivilegeStrategy,
        request: &GameLaunchRequest,
        apps_folder_aumid: Option<&str>,
    ) -> GameLaunchResult {
        let is_direct_exe = !request.is_uri_or_shortcut
            && request
                .target
                .len()
                .checked_sub(4)
                .and_then(|start| request.target.get(start..))
                .is_some_and(|s| s.eq_ignore_ascii_case(".exe"));

        if strategy == LaunchPrivilegeStrategy::AppsFolderActivation {
            if let Some(aumid) = apps_folder_aumid.filter(|s| !s.trim().is_empty()) {
                match try_activate_application(aumid, &request.arguments) {
                    Ok(pid) => {
                        return GameLaunchResult {
                            success: true,
                            was_cancelled: false,
                            error_message: None,
                            process_id: (pid != 0).then_some(pid),
                        };
                    }
                    Err(err) if !request.run_as_administrator => {
                        // Fall through to non-elevated shell launch matching `GameLauncher.cs`.
                        self.log_warn(&format!(
                            "AppsFolder activation failed; falling back to shell launch: {err}"
                        ));
                    }
                    Err(err) => {
                        return GameLaunchResult {
                            success: false,
                            was_cancelled: false,
                            error_message: Some(err),
                            process_id: None,
                        };
                    }
                }
            }
            if is_current_process_elevated().unwrap_or(false) {
                match try_launch_via_explorer_shell_com(request) {
                    Ok(()) => {
                        return GameLaunchResult {
                            success: true,
                            was_cancelled: false,
                            error_message: None,
                            process_id: None,
                        };
                    }
                    Err(err) => {
                        self.log_warn(&format!(
                            "Explorer shell COM fallback failed for packaged game: {err}"
                        ));
                        return GameLaunchResult {
                            success: false,
                            was_cancelled: false,
                            error_message: Some(err),
                            process_id: None,
                        };
                    }
                }
            }
        }

        if matches!(
            strategy,
            LaunchPrivilegeStrategy::ExplorerShellCom | LaunchPrivilegeStrategy::ExplorerShellToken
        ) && !request.run_as_administrator
        {
            if strategy == LaunchPrivilegeStrategy::ExplorerShellCom {
                match try_launch_via_explorer_shell_com(request) {
                    Ok(()) => {
                        return GameLaunchResult {
                            success: true,
                            was_cancelled: false,
                            error_message: None,
                            process_id: None,
                        };
                    }
                    Err(err) => {
                        self.log_warn(&format!("Explorer shell COM launch failed: {err}"));
                        // For direct `.exe` launches, `GameLauncher` invokes `ExplorerShellToken`
                        // as the fallback strategy; do not call `launch_de_elevated` twice.
                        if is_direct_exe || request.is_uri_or_shortcut {
                            return GameLaunchResult {
                                success: false,
                                was_cancelled: false,
                                error_message: Some(err),
                                process_id: None,
                            };
                        }
                    }
                }
            }
            if !request.is_uri_or_shortcut {
                let platform_req = PlatformLaunchRequest {
                    executable: PathBuf::from(&request.target),
                    arguments: request.arguments.clone(),
                    working_dir: request.working_directory.as_ref().map(PathBuf::from),
                    allow_elevation: false,
                };
                match launch_de_elevated(&platform_req) {
                    Ok(pid) => {
                        return GameLaunchResult {
                            success: true,
                            was_cancelled: false,
                            error_message: None,
                            process_id: Some(pid),
                        };
                    }
                    Err(err) => {
                        self.log_warn(&format!("De-elevated game launch failed: {err}"));
                        return GameLaunchResult {
                            success: false,
                            was_cancelled: false,
                            error_message: Some(err.to_string()),
                            process_id: None,
                        };
                    }
                }
            }
            return GameLaunchResult {
                success: false,
                was_cancelled: false,
                error_message: Some(
                    "Failed to launch game without elevation (Explorer shell unavailable)."
                        .to_owned(),
                ),
                process_id: None,
            };
        }

        let verb = match strategy {
            LaunchPrivilegeStrategy::ElevatedRunAs => HSTRING::from("runas"),
            _ => HSTRING::from("open"),
        };
        let target = HSTRING::from(request.target.as_str());
        let args = if request.arguments.is_empty() {
            None
        } else {
            Some(HSTRING::from(request.arguments.as_str()))
        };
        let dir = request
            .working_directory
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(HSTRING::from);

        // SAFETY: All `HSTRING` buffers remain alive for the `ShellExecuteW` call.
        let result = unsafe {
            ShellExecuteW(
                None,
                &verb,
                &target,
                args.as_ref().map_or(PCWSTR::null(), |a| PCWSTR(a.as_ptr())),
                dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
                SW_SHOWNORMAL,
            )
        };
        let code = result.0 as isize;
        if code > 32 {
            GameLaunchResult {
                success: true,
                was_cancelled: false,
                error_message: None,
                process_id: None,
            }
        } else {
            GameLaunchResult {
                success: false,
                was_cancelled: code == 1223,
                error_message: Some(format!("ShellExecuteW failed with code {code}.")),
                process_id: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_elevation_query_runs_safely() {
        let launcher = Win32GameProcessLauncher::default();
        let _ = launcher.is_current_process_elevated();
    }

    #[test]
    fn windows_store_discovery_helpers_run_safely_read_only() {
        let _ = discover_steam_path();
        let _ = discover_epic_manifests_dir();
        let _ = discover_xbox_game_roots();
        let _ = Win32XboxPackageLookup.package_family_names_by_dir();
        let discovery = build_production_store_discovery(Vec::new(), Vec::new());
        let res = discovery.discover(None, None);
        // Uninstalled or empty stores must not panic; log count only when inspecting manually.
        let _ = (res.profiles.len(), res.failed_stores.len());
    }
}
