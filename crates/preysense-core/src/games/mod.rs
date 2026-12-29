//! Game library discovery, profile matching, directory scanning, metadata
//! helpers, de-elevated launch planning, exclusive session coordination, and
//! portrait artwork resolution.

pub mod artwork;
pub mod importers;
pub mod launcher;
pub mod matcher;
pub mod metadata;
pub mod profile;
pub mod scanner;
pub mod session;
pub mod store_discovery;

pub use artwork::{
    ArtworkConfig, ArtworkProvider, ArtworkResolution, ArtworkSourceKind, GameArtworkService,
    NoopArtworkProvider, build_search_title_candidates, get_stable_profile_id,
    is_confident_title_match, is_fallback_icon_path, is_high_resolution_cover,
    is_landscape_image_file, is_portrait_image_file, is_steam_grid_db_api_url, is_steam_icon_path,
    is_trusted_steam_grid_db_image_url, is_valid_image_bytes, is_valid_image_file,
    normalize_title_for_match, parse_steam_store_portrait_urls, score_steam_grid_db_candidate,
    select_best_title_match_index, try_get_image_dimensions,
};
pub use importers::{
    EpicGameManifest, GogGameInfo, GogRegistryReader, IGNORED_STEAM_APP_IDS, SteamAppManifest,
    SteamGameEntry, StoreGameEntry, XboxGameConfig, XboxPackageLookup, build_epic_launch_uri,
    extract_package_family_name_from_full_name, find_local_library_cache_artwork,
    find_local_steam_portrait_artwork, import_epic_games, import_gog_from_directories,
    import_gog_from_registry, import_steam_games, import_xbox_games, parse_app_manifest_acf,
    parse_epic_manifest_item, parse_gaming_root, parse_gog_info_json, parse_library_folders_vdf,
    parse_microsoft_game_config, parse_vdf_object, recover_legacy_gog_store_identity,
};
pub use launcher::{
    GameLaunchPlan, GameLaunchRequest, GameLaunchResult, GameLauncher, GameProcessLauncher,
    LaunchPrivilegeStrategy, build_launch_request, is_apps_folder_target,
    is_internet_shortcut_target, is_uri_target, plan_launch, try_extract_apps_folder_aumid,
};
pub use matcher::GameProfileMatcher;
pub use metadata::{
    ExecutableMetadataReader, GameExecutableMetadata, ShortcutResolver, ShortcutTargetInfo,
    extract_display_name, extract_metadata, get_working_directory,
};
pub use profile::{
    GameModeSession, GameProfile, GameStorePlatform, find_matching_profile_exact,
    is_supported_power_mode, normalize_executable_path, parse_iso_utc_unix_ms,
};
pub use scanner::{GameDirectoryScanner, ScannedGameCandidate, is_ignored_executable};
pub use session::{GameSessionCoordinator, GameSessionPhase, GlobalTuningSnapshot};
pub use store_discovery::{
    GameImportIdentity, GameStoreDiscovery, GameStoreDiscoveryResult, StoreSourceEntry,
    StoreSourceFn,
};
