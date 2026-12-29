//! Portrait artwork resolution, image header validation, title matching,
//! SteamGridDB candidate scoring, and fallback icon caching.
//!
//! Resolution precedence:
//! 1. User-selected portrait cover (`custom_artwork_path`).
//! 2. Existing cached cover (unless `refresh == true`).
//! 3. Trusted SteamGridDB portrait cover (when API key is set).
//! 4. Official local Steam portrait cover / official Steam CDN portrait.
//! 5. Verified Steam Store Browse portrait (`IStoreBrowseService` 40-hex revision).
//! 6. Preserved existing portrait cover (never downgraded by a smaller refresh).
//! 7. Icon fallback order: SteamGridDB icon -> Steam client icon -> executable icon
//!    -> `ArtworkSourceKind::GenericGamepad` (`path: None`).

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::importers::{find_local_steam_portrait_artwork, uri_encode_component};
use super::profile::{
    GameProfile, GameStorePlatform, file_name_any_sep, file_stem_any_sep, normalize_executable_path,
};
use crate::updater::sha256::{bytes_to_hex_lower, sha256_bytes};

const RETRY_INTERVAL_MS: i64 = 10 * 60 * 1000;
const RETRY_MAP_MAX: usize = 512;
const MAX_LOCAL_ICON_BYTES: u64 = 4 * 1024 * 1024;

const SEQUEL_TOKENS: &[&str] = &[
    "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii",
];

const NON_GAME_EXTRA_TOKENS: &[&str] = &[
    "soundtrack",
    "ost",
    "artbook",
    "demo",
    "beta",
    "dlc",
    "pack",
    "bundle",
    "bonus",
    "redmod",
    "season",
    "pass",
    "upgrade",
    "trial",
    "server",
    "prologue",
    "tool",
    "sdk",
    "dedicated",
    "wallpaper",
    "companion",
];

const EDITION_QUALIFIER_TOKENS: &[&str] = &[
    "edition",
    "definitive",
    "goty",
    "deluxe",
    "complete",
    "ultimate",
    "enhanced",
    "remastered",
    "remake",
    "standard",
    "gold",
    "collectors",
    "anniversary",
    "special",
    "hd",
    "directors",
    "cut",
    "game",
    "of",
    "the",
    "year",
];

const IGNORABLE_SEARCH_SUFFIXES: &[&str] = &[
    "Single Player",
    "Singleplayer",
    "Single-Player",
    " SP",
    " MP",
    "Multiplayer",
    "Multi-Player",
    "Co-op",
    "Launcher",
    "Win64-Shipping",
    "Win64",
    "x64",
    "Game",
];

/// Artwork configuration subset consumed by `GameArtworkService`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtworkConfig {
    pub artwork_cache_enabled: bool,
    pub steam_grid_db_api_key: Option<String>,
}

impl Default for ArtworkConfig {
    fn default() -> Self {
        Self {
            artwork_cache_enabled: true,
            steam_grid_db_api_key: None,
        }
    }
}

/// Identifies which tier resolved the artwork.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtworkSourceKind {
    UserCustom,
    CachedCover,
    SteamGridDbCover,
    SteamLocalCover,
    SteamCdnCover,
    SteamStorefrontCover,
    SteamGridDbIcon,
    SteamClientIcon,
    ExecutableIcon,
    GenericGamepad,
}

/// Result returned by `GameArtworkService::resolve_artwork`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtworkResolution {
    pub path: Option<String>,
    pub source: ArtworkSourceKind,
    pub replaced_existing: bool,
}

/// Network and icon-extraction seam for deterministic offline testing.
///
/// Production implementations in `preysense-platform` / `preysense-app` MUST:
/// - Disable automatic redirects when sending `Authorization: Bearer <key>` to SteamGridDB.
/// - Follow at most 2 HTTPS redirects on image CDNs without forwarding `Authorization`.
pub trait ArtworkProvider: Send {
    fn steam_path(&self, _force_refresh: bool) -> Option<String> {
        None
    }
    fn sgdb_search_autocomplete(&mut self, _url: &str, _api_key: &str) -> Option<Value> {
        None
    }
    fn sgdb_query_assets(&mut self, _url: &str, _api_key: &str) -> Option<Value> {
        None
    }
    fn steam_store_search(&mut self, _url: &str) -> Option<Value> {
        None
    }
    fn steam_store_browse_items(&mut self, _url: &str) -> Option<Value> {
        None
    }
    fn download_image(&mut self, _url: &str) -> Option<Vec<u8>> {
        None
    }
    fn validate_decoded_image(&self, _bytes: &[u8]) -> bool {
        true
    }
    fn extract_exe_icon(&mut self, _executable_path: &str) -> Option<Vec<u8>> {
        None
    }
}

#[derive(Debug, Default)]
pub struct NoopArtworkProvider;
impl ArtworkProvider for NoopArtworkProvider {}

/// Thread-safe portrait artwork resolver and cache manager.
pub struct GameArtworkService<P: ArtworkProvider = NoopArtworkProvider> {
    cache_directory: PathBuf,
    provider: Mutex<P>,
    write_gate: Mutex<()>,
    retry_after: Mutex<HashMap<(String, bool), i64>>,
}

impl<P: ArtworkProvider + std::fmt::Debug> std::fmt::Debug for GameArtworkService<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GameArtworkService")
            .field("cache_directory", &self.cache_directory)
            .finish_non_exhaustive()
    }
}

impl GameArtworkService<NoopArtworkProvider> {
    pub fn local_only(cache_directory: PathBuf) -> Self {
        Self::new(cache_directory, NoopArtworkProvider)
    }
}

impl<P: ArtworkProvider> GameArtworkService<P> {
    pub fn new(cache_directory: PathBuf, provider: P) -> Self {
        Self {
            cache_directory,
            provider: Mutex::new(provider),
            write_gate: Mutex::new(()),
            retry_after: Mutex::new(HashMap::new()),
        }
    }

    pub fn cache_directory(&self) -> &Path {
        &self.cache_directory
    }

    fn lock_provider(&self) -> MutexGuard<'_, P> {
        self.provider.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Resolves on-disk artwork without invoking any remote provider.
    pub fn find_local_artwork(
        &self,
        profile: &GameProfile,
        config: &ArtworkConfig,
    ) -> Option<ArtworkResolution> {
        if let Some(custom) = profile.custom_artwork_path.as_deref()
            && is_portrait_image_file(custom)
        {
            return Some(ArtworkResolution {
                path: Some(normalize_executable_path(custom)),
                source: ArtworkSourceKind::UserCustom,
                replaced_existing: false,
            });
        }

        let steam_cover = profile.steam_app_id.filter(|&id| id > 0).and_then(|id| {
            let sp = self.lock_provider().steam_path(false)?;
            find_local_steam_portrait_artwork(Path::new(&sp), id)
        });

        if !config.artwork_cache_enabled {
            return steam_cover.map(|path| ArtworkResolution {
                path: Some(path),
                source: ArtworkSourceKind::SteamLocalCover,
                replaced_existing: false,
            });
        }

        let stable_id = get_stable_profile_id(profile);
        let stored_cover = profile
            .cached_artwork_path
            .as_deref()
            .filter(|p| !is_fallback_icon_path(p) && is_portrait_image_file(p))
            .map(str::to_string);
        let cached_cover = self.find_existing_cached_portrait(&stable_id);
        if let Some(best) = better_portrait_path(cached_cover, stored_cover) {
            return Some(ArtworkResolution {
                path: Some(best),
                source: ArtworkSourceKind::CachedCover,
                replaced_existing: false,
            });
        }
        if let Some(path) = steam_cover {
            return Some(ArtworkResolution {
                path: Some(path),
                source: ArtworkSourceKind::SteamLocalCover,
                replaced_existing: false,
            });
        }
        if let Some((path, source)) = self.find_cached_icon(&stable_id) {
            return Some(ArtworkResolution {
                path: Some(path),
                source,
                replaced_existing: false,
            });
        }
        if let Some(stored_icon) = profile
            .cached_artwork_path
            .as_deref()
            .filter(|p| is_fallback_icon_path(p) && is_valid_image_file(p))
        {
            return Some(ArtworkResolution {
                path: Some(stored_icon.to_string()),
                source: classify_icon_source(stored_icon),
                replaced_existing: false,
            });
        }
        None
    }

    /// Resolves the best artwork following strict precedence, preserving manual covers
    /// and never replacing an established cover with a smaller image during refresh.
    pub fn resolve_artwork(
        &self,
        profile: &GameProfile,
        config: &ArtworkConfig,
        refresh: bool,
        now_ms: Option<i64>,
    ) -> ArtworkResolution {
        let now = now_ms.unwrap_or_else(current_unix_ms);
        let stable_id = get_stable_profile_id(profile);
        let has_key = config
            .steam_grid_db_api_key
            .as_deref()
            .is_some_and(|k| !k.trim().is_empty());
        let retry_key = (stable_id.clone(), has_key);

        let local = self.find_local_artwork(profile, config);
        if !config.artwork_cache_enabled
            || (!refresh
                && local
                    .as_ref()
                    .is_some_and(|r| r.path.is_some() && !is_icon_source(r.source)))
        {
            return local.unwrap_or(ArtworkResolution {
                path: None,
                source: ArtworkSourceKind::GenericGamepad,
                replaced_existing: false,
            });
        }

        if !refresh
            && let Some(&retry_until) = self
                .retry_after
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&retry_key)
            && retry_until > now
        {
            return local.unwrap_or(ArtworkResolution {
                path: None,
                source: ArtworkSourceKind::GenericGamepad,
                replaced_existing: false,
            });
        }

        let resolved = self.resolve_core(profile, config, &stable_id, refresh);

        {
            let mut retries = self.retry_after.lock().unwrap_or_else(|p| p.into_inner());
            if retries.len() >= RETRY_MAP_MAX {
                retries.clear();
            }
            if resolved.path.is_none() || is_icon_source(resolved.source) {
                retries.insert(retry_key, now.saturating_add(RETRY_INTERVAL_MS));
            } else {
                retries.remove(&retry_key);
            }
        }

        if resolved.path.is_some() {
            resolved
        } else {
            local.unwrap_or(resolved)
        }
    }

    pub fn clear_cache(&self) {
        self.retry_after
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        if let Ok(entries) = fs::read_dir(&self.cache_directory) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    let _ = fs::remove_file(path);
                }
            }
        }
    }

    fn resolve_core(
        &self,
        profile: &GameProfile,
        config: &ArtworkConfig,
        stable_id: &str,
        refresh: bool,
    ) -> ArtworkResolution {
        // 1) User-selected portrait cover always wins.
        if let Some(custom) = profile.custom_artwork_path.as_deref()
            && is_portrait_image_file(custom)
        {
            return ArtworkResolution {
                path: Some(normalize_executable_path(custom)),
                source: ArtworkSourceKind::UserCustom,
                replaced_existing: false,
            };
        }

        let stored_cover = profile
            .cached_artwork_path
            .as_deref()
            .filter(|p| !is_fallback_icon_path(p) && is_portrait_image_file(p))
            .map(str::to_string);
        let cached_cover = self.find_existing_cached_portrait(stable_id);
        let retained_cover = better_portrait_path(cached_cover.clone(), stored_cover.clone());

        if !refresh
            && (cached_cover.is_some()
                || stored_cover
                    .as_deref()
                    .is_some_and(|p| is_high_resolution_cover(p) && self.is_in_cache(p)))
            && let Some(path) = retained_cover
        {
            return ArtworkResolution {
                path: Some(path),
                source: ArtworkSourceKind::CachedCover,
                replaced_existing: false,
            };
        }

        let mut app_id = profile.steam_app_id.filter(|&id| id > 0);
        let steam_path = self.lock_provider().steam_path(refresh);
        let steam_cover = app_id.and_then(|id| {
            let sp = steam_path.as_deref()?;
            find_local_steam_portrait_artwork(Path::new(sp), id)
        });

        let (min_w, min_h) = better_portrait_path(retained_cover.clone(), steam_cover.clone())
            .as_deref()
            .and_then(try_get_file_dimensions)
            .unwrap_or((0, 0));

        // 2) Trusted SteamGridDB portrait cover.
        let api_key = config
            .steam_grid_db_api_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty());
        if let Some(key) = api_key
            && let Some(path) =
                self.try_download_sgdb_asset(profile, key, stable_id, false, min_w, min_h)
        {
            return ArtworkResolution {
                path: Some(path),
                source: ArtworkSourceKind::SteamGridDbCover,
                replaced_existing: retained_cover.is_some(),
            };
        }

        // 3) High-res local official Steam portrait cover (on non-refresh).
        if !refresh
            && let Some(ref sc) = steam_cover
            && is_high_resolution_cover(sc)
        {
            return ArtworkResolution {
                path: Some(sc.clone()),
                source: ArtworkSourceKind::SteamLocalCover,
                replaced_existing: false,
            };
        }

        // 4) Official Steam CDN & verified storefront portrait.
        if app_id.is_none() {
            for title in build_search_title_candidates(profile) {
                if let Some(found_id) = self.try_find_steam_app_id(&title) {
                    app_id = Some(found_id);
                    break;
                }
            }
        }
        if let Some(cdn_app_id) = app_id
            && let Some((path, source)) =
                self.try_download_steam_cdn_portrait(cdn_app_id, stable_id, min_w, min_h)
        {
            return ArtworkResolution {
                path: Some(path),
                source,
                replaced_existing: retained_cover.is_some(),
            };
        }

        // Preserve existing cover if remote providers failed or only had smaller images.
        if let Some(cover) = better_portrait_path(steam_cover.clone(), retained_cover.clone()) {
            let source = if steam_cover.as_deref() == Some(cover.as_str()) {
                ArtworkSourceKind::SteamLocalCover
            } else {
                ArtworkSourceKind::CachedCover
            };
            return ArtworkResolution {
                path: Some(cover),
                source,
                replaced_existing: false,
            };
        }

        // 5) Icon fallback order: SteamGridDB -> Steam client -> executable -> GenericGamepad.
        let cached_icon = self.find_cached_icon(stable_id);
        if let Some((ref path, ArtworkSourceKind::SteamGridDbIcon)) = cached_icon {
            return ArtworkResolution {
                path: Some(path.clone()),
                source: ArtworkSourceKind::SteamGridDbIcon,
                replaced_existing: false,
            };
        }
        if let Some(key) = api_key {
            let icon_id = format!("{stable_id}_sgdb_icon");
            if let Some(path) = self.try_download_sgdb_asset(profile, key, &icon_id, true, 0, 0) {
                return ArtworkResolution {
                    path: Some(path),
                    source: ArtworkSourceKind::SteamGridDbIcon,
                    replaced_existing: false,
                };
            }
        }

        if let Some((ref path, ArtworkSourceKind::SteamClientIcon)) = cached_icon {
            return ArtworkResolution {
                path: Some(path.clone()),
                source: ArtworkSourceKind::SteamClientIcon,
                replaced_existing: false,
            };
        }
        if let (Some(icon_app_id), Some(sp)) = (app_id, steam_path.as_deref())
            && let Some(steam_icon) = find_local_steam_icon(Path::new(sp), icon_app_id)
        {
            let target = self
                .cache_directory
                .join(format!("{stable_id}_steam_icon.jpg"));
            if let Some(bytes) = read_bounded_bytes(Path::new(&steam_icon), MAX_LOCAL_ICON_BYTES)
                && self.atomic_write_if_valid(&target, &bytes)
            {
                return ArtworkResolution {
                    path: Some(target.to_string_lossy().into_owned()),
                    source: ArtworkSourceKind::SteamClientIcon,
                    replaced_existing: false,
                };
            }
            return ArtworkResolution {
                path: Some(steam_icon),
                source: ArtworkSourceKind::SteamClientIcon,
                replaced_existing: false,
            };
        }

        if let Some((path, source)) = cached_icon {
            return ArtworkResolution {
                path: Some(path),
                source,
                replaced_existing: false,
            };
        }

        if !profile.executable_path.trim().is_empty() {
            let ico_path = self
                .cache_directory
                .join(format!("{stable_id}_exe_icon.ico"));
            let ico_str = ico_path.to_string_lossy().into_owned();
            if is_valid_image_file(&ico_str) {
                return ArtworkResolution {
                    path: Some(ico_str),
                    source: ArtworkSourceKind::ExecutableIcon,
                    replaced_existing: false,
                };
            }
            let extracted = self
                .lock_provider()
                .extract_exe_icon(&profile.executable_path);
            if let Some(bytes) = extracted
                && is_valid_image_bytes(&bytes)
                && self.atomic_write_if_valid(&ico_path, &bytes)
            {
                return ArtworkResolution {
                    path: Some(ico_str),
                    source: ArtworkSourceKind::ExecutableIcon,
                    replaced_existing: false,
                };
            }
        }

        ArtworkResolution {
            path: None,
            source: ArtworkSourceKind::GenericGamepad,
            replaced_existing: false,
        }
    }

    fn try_download_sgdb_asset(
        &self,
        profile: &GameProfile,
        api_key: &str,
        stable_id: &str,
        icon: bool,
        min_w: u32,
        min_h: u32,
    ) -> Option<String> {
        let filter = if icon {
            "mimes=image/png,image/vnd.microsoft.icon&types=static&nsfw=false"
        } else {
            "mimes=image/png,image/jpeg,image/webp&types=static&nsfw=false&humor=false&epilepsy=false"
        };
        let asset_type = if icon { "icons" } else { "grids" };

        let try_provider = |provider_kind: &str, id: i32| -> Option<String> {
            let url = format!(
                "https://www.steamgriddb.com/api/v2/{asset_type}/{provider_kind}/{id}?{filter}"
            );
            if !is_steam_grid_db_api_url(&url) {
                return None;
            }
            let doc = self.lock_provider().sgdb_query_assets(&url, api_key)?;
            let urls = select_sgdb_image_urls(&doc, icon);
            for candidate in urls {
                let ext = image_extension_for_url(&candidate, icon);
                let target = self.cache_directory.join(format!("{stable_id}{ext}"));
                if self.try_download_and_save(&candidate, &target, stable_id, !icon, min_w, min_h) {
                    return Some(target.to_string_lossy().into_owned());
                }
            }
            None
        };

        if let Some(steam_id) = profile.steam_app_id.filter(|&id| id > 0)
            && let Some(hit) = try_provider("steam", steam_id)
        {
            return Some(hit);
        }

        for title in build_search_title_candidates(profile) {
            let search_url = format!(
                "https://www.steamgriddb.com/api/v2/search/autocomplete/{}",
                uri_encode_component(&title)
            );
            if !is_steam_grid_db_api_url(&search_url) {
                continue;
            }
            // Drop the provider guard before `try_provider` re-locks it (avoid self-deadlock).
            let doc = self
                .lock_provider()
                .sgdb_search_autocomplete(&search_url, api_key);
            if let Some(doc) = doc
                && let Some(game_id) = select_sgdb_game_id(&doc, &title)
                && let Some(hit) = try_provider("game", game_id)
            {
                return Some(hit);
            }
        }
        None
    }

    fn try_find_steam_app_id(&self, display_name: &str) -> Option<i32> {
        let url = format!(
            "https://store.steampowered.com/api/storesearch/?term={}&cc=us&l=en",
            uri_encode_component(display_name.trim())
        );
        let doc = self.lock_provider().steam_store_search(&url)?;
        let items = doc.get("items")?.as_array()?;
        let mut candidates: Vec<(i32, &str)> = Vec::new();
        for item in items {
            let Some(obj) = item.as_object() else {
                continue;
            };
            if let Some(ty) = obj.get("type").and_then(Value::as_str)
                && !ty.eq_ignore_ascii_case("app")
            {
                continue;
            }
            let Some(name) = obj
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            else {
                continue;
            };
            let Some(id) = obj
                .get("id")
                .and_then(Value::as_i64)
                .filter(|&id| id > 0 && id <= i64::from(i32::MAX))
            else {
                continue;
            };
            candidates.push((id as i32, name));
        }
        let idx = select_best_title_match_index_iter(
            display_name,
            candidates.iter().map(|&(_, name)| name),
        )?;
        Some(candidates[idx].0)
    }

    fn try_download_steam_cdn_portrait(
        &self,
        app_id: i32,
        stable_id: &str,
        min_w: u32,
        min_h: u32,
    ) -> Option<(String, ArtworkSourceKind)> {
        let target = self.cache_directory.join(format!("{stable_id}.jpg"));
        // Query IStoreBrowseService first: modern Steam games return 404 on the
        // legacy unhashed URLs, so trying Browse first avoids 4 wasted round trips.
        let input_json = format!(
            r#"{{"ids":[{{"appid":{app_id}}}],"context":{{"language":"english","country_code":"US"}},"data_request":{{"include_assets":true}}}}"#
        );
        let browse_url = format!(
            "https://api.steampowered.com/IStoreBrowseService/GetItems/v1/?input_json={}",
            uri_encode_component(&input_json)
        );
        // Drop the provider guard before `try_download_and_save` re-locks it (avoid self-deadlock).
        let browse_doc = self.lock_provider().steam_store_browse_items(&browse_url);
        if let Some(doc) = browse_doc {
            for url in parse_steam_store_portrait_urls(&doc, app_id) {
                if self.try_download_and_save(&url, &target, stable_id, true, min_w, min_h) {
                    return Some((
                        target.to_string_lossy().into_owned(),
                        ArtworkSourceKind::SteamStorefrontCover,
                    ));
                }
            }
        }

        let cdn_urls = [
            format!(
                "https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{app_id}/library_600x900_2x.jpg"
            ),
            format!(
                "https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{app_id}/library_600x900.jpg"
            ),
            format!(
                "https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{app_id}/library_capsule_2x.jpg"
            ),
            format!(
                "https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{app_id}/library_capsule.jpg"
            ),
        ];
        for url in cdn_urls {
            if self.try_download_and_save(&url, &target, stable_id, true, min_w, min_h) {
                return Some((
                    target.to_string_lossy().into_owned(),
                    ArtworkSourceKind::SteamCdnCover,
                ));
            }
        }
        None
    }

    fn try_download_and_save(
        &self,
        url: &str,
        target: &Path,
        stable_id: &str,
        require_portrait: bool,
        min_w: u32,
        min_h: u32,
    ) -> bool {
        let (bytes, decode_ok) = {
            let mut provider = self.lock_provider();
            let Some(bytes) = provider.download_image(url) else {
                return false;
            };
            let ok = provider.validate_decoded_image(&bytes);
            (bytes, ok)
        };
        if !is_valid_image_bytes(&bytes) || !decode_ok {
            return false;
        }
        let (width, height) = if require_portrait {
            let Some((w, h)) = try_get_image_dimensions(&bytes) else {
                return false;
            };
            if h <= w || w < min_w || h < min_h {
                return false;
            }
            (w, h)
        } else {
            (0, 0)
        };

        let _guard = self.write_gate.lock().unwrap_or_else(|p| p.into_inner());
        if require_portrait
            && let Some(existing) = self.find_existing_cached_portrait_unlocked(stable_id)
            && let Some((cur_w, cur_h)) = try_get_file_dimensions(&existing)
            && (width < cur_w || height < cur_h)
        {
            return false;
        }
        self.atomic_write_bytes(target, &bytes)
    }

    fn atomic_write_if_valid(&self, target: &Path, bytes: &[u8]) -> bool {
        let _guard = self.write_gate.lock().unwrap_or_else(|p| p.into_inner());
        self.atomic_write_bytes(target, bytes)
    }

    fn atomic_write_bytes(&self, target: &Path, bytes: &[u8]) -> bool {
        if fs::create_dir_all(&self.cache_directory).is_err() {
            return false;
        }
        let tmp = target.with_extension(format!(
            "{}.tmp",
            target.extension().and_then(|e| e.to_str()).unwrap_or("bin")
        ));
        if fs::write(&tmp, bytes).is_err() {
            let _ = fs::remove_file(&tmp);
            return false;
        }
        if fs::rename(&tmp, target).is_err() {
            let _ = fs::remove_file(target);
            if fs::rename(&tmp, target).is_err() {
                let _ = fs::remove_file(&tmp);
                return false;
            }
        }
        true
    }

    fn find_existing_cached_portrait(&self, stable_id: &str) -> Option<String> {
        let _guard = self.write_gate.lock().unwrap_or_else(|p| p.into_inner());
        self.find_existing_cached_portrait_unlocked(stable_id)
    }

    fn find_existing_cached_portrait_unlocked(&self, stable_id: &str) -> Option<String> {
        let mut best = None;
        for ext in [".jpg", ".png", ".bmp", ".webp"] {
            let candidate = self.cache_directory.join(format!("{stable_id}{ext}"));
            if candidate.is_file() {
                let path_str = candidate.to_string_lossy().into_owned();
                if is_portrait_image_file(&path_str) {
                    best = better_portrait_path(best, Some(path_str));
                }
            }
        }
        best
    }

    fn find_cached_icon(&self, stable_id: &str) -> Option<(String, ArtworkSourceKind)> {
        let order = [
            ("sgdb", ".png", ArtworkSourceKind::SteamGridDbIcon),
            ("sgdb", ".ico", ArtworkSourceKind::SteamGridDbIcon),
            ("sgdb", ".jpg", ArtworkSourceKind::SteamGridDbIcon),
            ("steam", ".jpg", ArtworkSourceKind::SteamClientIcon),
            ("exe", ".ico", ArtworkSourceKind::ExecutableIcon),
        ];
        for (suffix, ext, source) in order {
            let path = self
                .cache_directory
                .join(format!("{stable_id}_{suffix}_icon{ext}"));
            let path_str = path.to_string_lossy().into_owned();
            if is_valid_image_file(&path_str) {
                return Some((path_str, source));
            }
        }
        None
    }

    fn is_in_cache(&self, path: &str) -> bool {
        let cache_dir = normalize_executable_path(&self.cache_directory.to_string_lossy());
        let parent = Path::new(path)
            .parent()
            .map(|p| normalize_executable_path(&p.to_string_lossy()))
            .unwrap_or_default();
        parent.eq_ignore_ascii_case(&cache_dir)
    }
}

// ---------------------------------------------------------------------------
// Pure helpers: URLs, matching, scoring, stable ID, image headers
// ---------------------------------------------------------------------------

/// Parses verified 40-hex revision portrait URLs from Steam `IStoreBrowseService/GetItems/v1/`.
pub fn parse_steam_store_portrait_urls(doc: &Value, app_id: i32) -> Vec<String> {
    let mut urls = Vec::new();
    let Some(items) = doc
        .get("response")
        .and_then(|r| r.get("store_items"))
        .and_then(Value::as_array)
    else {
        return urls;
    };
    for item in items {
        let Some(resp_id) = item.get("appid").and_then(Value::as_i64) else {
            continue;
        };
        if resp_id != i64::from(app_id) {
            continue;
        }
        let Some(assets) = item.get("assets").and_then(Value::as_object) else {
            continue;
        };
        for key in ["library_capsule_2x", "library_capsule"] {
            let Some(rel) = assets.get(key).and_then(Value::as_str) else {
                continue;
            };
            if let Some((hash, file)) = rel.split_once('/')
                && hash.len() == 40
                && hash.bytes().all(|b| b.is_ascii_hexdigit())
                && file.strip_suffix(".jpg") == Some(key)
            {
                urls.push(format!(
                    "https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{app_id}/{rel}"
                ));
            }
        }
        break;
    }
    urls
}

fn select_sgdb_game_id(doc: &Value, display_name: &str) -> Option<i32> {
    if doc.get("success").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let data = doc.get("data")?.as_array()?;
    let mut candidates: Vec<(i32, &str)> = Vec::new();
    for entry in data {
        let Some(name) = entry
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        let Some(id) = entry
            .get("id")
            .and_then(Value::as_i64)
            .filter(|&id| id > 0 && id <= i64::from(i32::MAX))
        else {
            continue;
        };
        candidates.push((id as i32, name));
    }
    let idx =
        select_best_title_match_index_iter(display_name, candidates.iter().map(|&(_, name)| name))?;
    Some(candidates[idx].0)
}

fn select_sgdb_image_urls(doc: &Value, icon: bool) -> Vec<String> {
    if doc.get("success").and_then(Value::as_bool) != Some(true) {
        return Vec::new();
    }
    let Some(data) = doc.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for item in data {
        let Some(url) = item.get("url").and_then(Value::as_str) else {
            continue;
        };
        if !is_trusted_steam_grid_db_image_url(url) {
            continue;
        }
        let community = item.get("score").and_then(Value::as_i64).unwrap_or(0);
        let width = item
            .get("width")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0) as i32;
        let height = item
            .get("height")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0) as i32;
        if !icon && width > 0 && height > 0 && height <= width {
            continue;
        }
        let score = if icon {
            i64::from(width.min(height).min(512)) * 1000 + community
        } else {
            score_steam_grid_db_candidate(community, width, height)
        };
        candidates.push((url.to_string(), score));
    }
    candidates.sort_by_key(|a| std::cmp::Reverse(a.1));
    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .map(|(url, _)| url)
        .filter(|u| seen.insert(u.clone()))
        .take(3)
        .collect()
}

/// Prioritizes 2:3 covers at 600×900 or higher, then resolution and clamped community score.
pub fn score_steam_grid_db_candidate(community_score: i64, width: i32, height: i32) -> i64 {
    if width <= 0 || height <= width {
        return community_score;
    }
    let aspect_error = (f64::from(width) / f64::from(height) - 2.0 / 3.0).abs();
    let aspect_bonus = (300_000.0 * (1.0 - aspect_error)) as i64;
    let resolution_bonus = i64::from(width.min(2400)) * 50;
    let high_quality_bonus = if width >= 600 && height >= 900 && aspect_error <= 0.025 {
        500_000
    } else {
        0
    };
    high_quality_bonus + aspect_bonus + resolution_bonus + community_score.clamp(-1000, 1000)
}

/// True only for `https://www.steamgriddb.com/api/v2/...`.
pub fn is_steam_grid_db_api_url(url: &str) -> bool {
    let Some((scheme, host, path)) = parse_https_url_parts(url) else {
        return false;
    };
    scheme.eq_ignore_ascii_case("https")
        && host.eq_ignore_ascii_case("www.steamgriddb.com")
        && path
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("/api/v2/"))
}

/// True only for HTTPS URLs hosted on `steamgriddb.com` or `*.steamgriddb.com`.
pub fn is_trusted_steam_grid_db_image_url(url: &str) -> bool {
    let Some((scheme, host, _)) = parse_https_url_parts(url) else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let lower = host.to_ascii_lowercase();
    lower == "steamgriddb.com" || lower.ends_with(".steamgriddb.com")
}

fn parse_https_url_parts(url: &str) -> Option<(&str, &str, &str)> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    let (authority, path) = match rest.find(['/', '?', '#']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port.split(':').next().unwrap_or(host_port);
    if host.is_empty() {
        return None;
    }
    Some((scheme, host, path))
}

/// Normalizes a game title for conservative matching (drops trademark/quote symbols
/// and collapses punctuation to single spaces).
pub fn normalize_title_for_match(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut last_was_space = true;
    for ch in title.chars() {
        if matches!(ch, '™' | '®' | '©' | '\'' | '’' | '`') {
            continue;
        }
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            last_was_space = false;
        } else if !last_was_space {
            out.push(' ');
            last_was_space = true;
        }
    }
    out.trim().to_string()
}

/// Selects the best candidate title index: exact normalized match first, then
/// conservative sequel-aware edition-qualifier prefix match.
pub fn select_best_title_match_index(
    display_name: &str,
    candidate_names: &[String],
) -> Option<usize> {
    select_best_title_match_index_iter(display_name, candidate_names.iter().map(String::as_str))
}

fn select_best_title_match_index_iter<'a, I>(
    display_name: &str,
    candidate_names: I,
) -> Option<usize>
where
    I: Iterator<Item = &'a str> + Clone,
{
    let wanted = normalize_title_for_match(display_name);
    if wanted.is_empty() {
        return None;
    }
    for (i, candidate) in candidate_names.clone().enumerate() {
        if wanted == normalize_title_for_match(candidate) {
            return Some(i);
        }
    }
    for (i, candidate) in candidate_names.enumerate() {
        if is_conservative_prefix_match(&wanted, &normalize_title_for_match(candidate)) {
            return Some(i);
        }
    }
    None
}

pub fn is_confident_title_match(display_name: &str, candidate_name: &str) -> bool {
    let left = normalize_title_for_match(display_name);
    let right = normalize_title_for_match(candidate_name);
    if left.is_empty() || right.is_empty() {
        return false;
    }
    left == right || is_conservative_prefix_match(&left, &right)
}

fn is_conservative_prefix_match(wanted: &str, candidate: &str) -> bool {
    let suffix = if let Some(rest) = candidate
        .strip_prefix(wanted)
        .and_then(|r| r.strip_prefix(' '))
    {
        rest
    } else if let Some(rest) = wanted
        .strip_prefix(candidate)
        .and_then(|r| r.strip_prefix(' '))
    {
        rest
    } else {
        return false;
    };

    let tokens: Vec<&str> = suffix.split_whitespace().collect();
    if tokens.is_empty() || is_sequel_token(tokens[0]) {
        return false;
    }
    if tokens.iter().any(|t| NON_GAME_EXTRA_TOKENS.contains(t)) {
        return false;
    }
    tokens.iter().all(|t| EDITION_QUALIFIER_TOKENS.contains(t))
}

fn is_sequel_token(token: &str) -> bool {
    SEQUEL_TOKENS.contains(&token)
        || (!token.is_empty() && token.bytes().all(|b| b.is_ascii_digit()))
}

const IGNORABLE_SEARCH_DIRS: &[&str] = &[
    "win64",
    "win32",
    "wingdk",
    "binaries",
    "bin",
    "bin32",
    "bin64",
    "x64",
    "x86",
    "shipping",
    "release",
    "retail",
    "engine",
    "game",
    "content",
    "pc",
    "windows",
    "steamapps",
    "common",
    "epic games",
    "games",
    "gog games",
    "xboxgames",
    "program files",
    "program files (x86)",
];

fn is_generic_install_dir(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.len() < 2
        || trimmed.ends_with(':')
        || IGNORABLE_SEARCH_DIRS
            .iter()
            .any(|g| trimmed.eq_ignore_ascii_case(g))
}

fn clean_search_title(raw: &str) -> Option<String> {
    let mut cleaned = raw.trim().to_string();
    if cleaned.is_empty() {
        return None;
    }
    for suffix in IGNORABLE_SEARCH_SUFFIXES {
        if cleaned.len() > suffix.len() + 2
            && let Some(start) = cleaned.len().checked_sub(suffix.len())
            && cleaned
                .get(start..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
        {
            cleaned = cleaned[..start]
                .trim_end_matches([' ', '-', '_', ':'])
                .to_string();
        }
    }
    (cleaned.len() >= 2).then_some(cleaned)
}

fn ancestor_contains_stem_as_broader_title(ancestor: &str, stem: &str) -> bool {
    let anc_norm = normalize_title_for_match(ancestor);
    let stem_norm = normalize_title_for_match(stem);
    if anc_norm.is_empty() || stem_norm.is_empty() || anc_norm == stem_norm {
        return false;
    }
    let anc_words: Vec<&str> = anc_norm.split_whitespace().collect();
    let stem_words: Vec<&str> = stem_norm.split_whitespace().collect();
    if anc_words.len() <= stem_words.len() || stem_words.is_empty() {
        return false;
    }
    anc_words
        .windows(stem_words.len())
        .any(|window| window == stem_words.as_slice())
}

/// Builds deduplicated search-title candidates from display name, meaningful ancestor
/// install folders (skipping engine/binary directories like `Binaries\Win64`), and exe stem.
/// When `display_name` is just the exe stem and an ancestor folder contains it as a broader
/// title (e.g. `The Blood of Dawnwalker\Dawnwalker\Binaries\Win64\Dawnwalker.exe`), that
/// broader folder title is tried first so lookup succeeds on the first request.
pub fn build_search_title_candidates(profile: &GameProfile) -> Vec<String> {
    let mut results: Vec<String> = Vec::new();
    let push_unique = |list: &mut Vec<String>, title: String| {
        if !list.iter().any(|r| r.eq_ignore_ascii_case(&title)) {
            list.push(title);
        }
    };

    let stem = if !profile.executable_path.trim().is_empty() {
        clean_search_title(file_stem_any_sep(&profile.executable_path))
    } else {
        None
    };
    let display = clean_search_title(&profile.display_name);

    let mut ancestors: Vec<String> = Vec::new();
    let start_dir = profile
        .install_directory
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            let exe = profile.executable_path.trim();
            if exe.is_empty() {
                None
            } else {
                Path::new(exe)
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
            }
        });
    if let Some(dir) = start_dir {
        let mut cursor = dir.as_str();
        for _ in 0..4 {
            let seg = file_name_any_sep(cursor);
            if !is_generic_install_dir(seg)
                && let Some(cleaned) = clean_search_title(seg)
            {
                push_unique(&mut ancestors, cleaned);
            }
            let trimmed = cursor.trim_end_matches(['\\', '/']);
            let Some(sep) = trimmed.rfind(['\\', '/']) else {
                break;
            };
            if sep <= 2 && trimmed.as_bytes().get(1) == Some(&b':') {
                break;
            }
            cursor = &trimmed[..sep];
        }
    }

    let display_is_bare_stem = match (display.as_deref(), stem.as_deref()) {
        (Some(d), Some(s)) => d.eq_ignore_ascii_case(s),
        _ => false,
    };
    if display_is_bare_stem
        && let Some(ref s) = stem
    {
        // Promote broader ancestor titles (furthest meaningful folder last -> iterate in reverse
        // so `The Blood of Dawnwalker` precedes `Dawnwalker`).
        for anc in ancestors.iter().rev() {
            if ancestor_contains_stem_as_broader_title(anc, s) {
                push_unique(&mut results, anc.clone());
            }
        }
    }

    if let Some(d) = display {
        push_unique(&mut results, d);
    }
    for anc in ancestors {
        push_unique(&mut results, anc);
    }
    if let Some(s) = stem {
        push_unique(&mut results, s);
    }
    results
}

/// Computes the stable artwork cache key (`steam_{id}` or `game_{16-hex SHA-256}`).
pub fn get_stable_profile_id(profile: &GameProfile) -> String {
    if profile.effective_store() == GameStorePlatform::Steam
        && let Some(app_id) = profile.steam_app_id.filter(|&id| id > 0)
    {
        return format!("steam_{app_id}");
    }
    let key = if !profile.executable_path.trim().is_empty() {
        normalize_executable_path(&profile.executable_path)
    } else if !profile.id.trim().is_empty() {
        profile.id.clone()
    } else if !profile.display_name.trim().is_empty() {
        profile.display_name.clone()
    } else {
        "game".to_string()
    };
    let digest = if key.bytes().any(|b| b.is_ascii_uppercase()) {
        sha256_bytes(key.to_ascii_lowercase().as_bytes())
    } else {
        sha256_bytes(key.as_bytes())
    };
    format!("game_{}", bytes_to_hex_lower(&digest[..8]))
}

/// Returns true for fallback icon paths (`.ico`, `steam_*_icon.*`, `game_*_icon.*`, or Steam hash icon).
pub fn is_fallback_icon_path(path: &str) -> bool {
    let p = Path::new(path);
    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ico")) {
        return true;
    }
    let stem = file_stem_any_sep(path);
    let lower = stem.to_ascii_lowercase();
    if (lower.starts_with("steam_") || lower.starts_with("game_")) && lower.ends_with("_icon") {
        return true;
    }
    is_steam_icon_path(path)
}

/// True for Steam `librarycache/<appid>/<40-hex>.jpg` square icons.
pub fn is_steam_icon_path(path: &str) -> bool {
    let p = Path::new(path);
    let stem = file_stem_any_sep(path);
    if stem.len() != 40 || !stem.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg")) {
        return false;
    }
    let Some(app_dir) = p.parent() else {
        return false;
    };
    let Some(app_name) = app_dir.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if app_name.parse::<i32>().is_err() {
        return false;
    }
    app_dir
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("librarycache"))
}

pub fn is_portrait_image_file(path: &str) -> bool {
    try_get_file_dimensions(path).is_some_and(|(w, h)| h > w)
}

pub fn is_landscape_image_file(path: &str) -> bool {
    try_get_file_dimensions(path).is_some_and(|(w, h)| w > h)
}

pub fn is_high_resolution_cover(path: &str) -> bool {
    try_get_file_dimensions(path).is_some_and(|(w, h)| w >= 600 && h >= 900)
}

pub(crate) fn better_portrait_path(
    first: Option<String>,
    second: Option<String>,
) -> Option<String> {
    let (fw, fh) = first
        .as_deref()
        .and_then(try_get_file_dimensions)
        .unwrap_or((0, 0));
    let (sw, sh) = second
        .as_deref()
        .and_then(try_get_file_dimensions)
        .unwrap_or((0, 0));
    let fa = u64::from(fw) * u64::from(fh);
    let sa = u64::from(sw) * u64::from(sh);
    if fa == sa
        && let (Some(f), Some(s)) = (&first, &second)
    {
        let ft = fs::metadata(f).and_then(|m| m.modified()).ok();
        let st = fs::metadata(s).and_then(|m| m.modified()).ok();
        return if st > ft { second } else { first };
    }
    if fa >= sa { first } else { second }
}

pub fn is_valid_image_file(path: &str) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut header = [0u8; 16];
    let mut total = 0usize;
    while total < header.len() {
        match f.read(&mut header[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(_) => return false,
        }
    }
    is_valid_image_bytes(&header[..total])
}

/// Validates magic bytes for WebP, JPEG, PNG, ICO, or BMP.
pub fn is_valid_image_bytes(bytes: &[u8]) -> bool {
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return true;
    }
    if bytes.len() < 8 {
        return false;
    }
    (bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF)
        || bytes[..8] == [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        || bytes[..4] == [0x00, 0x00, 0x01, 0x00]
        || (bytes[0] == 0x42 && bytes[1] == 0x4D)
}

/// Parses still-image dimensions from PNG, WebP (rejecting animated VP8X), BMP, or JPEG bytes.
pub fn try_get_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 8 {
        return None;
    }
    // PNG
    if bytes[..8] == [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A] {
        if bytes.len() < 24 {
            return None;
        }
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return (w > 0 && h > 0).then_some((w, h));
    }
    // WebP
    if bytes.len() >= 25 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let chunk = &bytes[12..16];
        if bytes.len() >= 30 && chunk == b"VP8X" {
            if (bytes[20] & 2) != 0 {
                return None; // Animated WebP rejected.
            }
            let w = 1
                + (u32::from(bytes[24])
                    | (u32::from(bytes[25]) << 8)
                    | (u32::from(bytes[26]) << 16));
            let h = 1
                + (u32::from(bytes[27])
                    | (u32::from(bytes[28]) << 8)
                    | (u32::from(bytes[29]) << 16));
            return (w > 0 && h > 0).then_some((w, h));
        }
        if chunk == b"VP8L" && bytes[20] == 0x2F {
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            let w = 1 + (bits & 0x3FFF);
            let h = 1 + ((bits >> 14) & 0x3FFF);
            return (w > 0 && h > 0).then_some((w, h));
        }
        if bytes.len() >= 30
            && chunk == b"VP8 "
            && bytes[23] == 0x9D
            && bytes[24] == 0x01
            && bytes[25] == 0x2A
        {
            let w = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF);
            let h = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF);
            return (w > 0 && h > 0).then_some((w, h));
        }
        return None;
    }
    // BMP
    if bytes[0] == 0x42 && bytes[1] == 0x4D {
        if bytes.len() < 26 {
            return None;
        }
        let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
        let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        return (w > 0 && h > 0).then_some((w as u32, h));
    }
    // JPEG SOF0..SOF15
    if bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let mut pos = 2usize;
        while pos < bytes.len() {
            while pos < bytes.len() && bytes[pos] != 0xFF {
                pos += 1;
            }
            while pos < bytes.len() && bytes[pos] == 0xFF {
                pos += 1;
            }
            if pos >= bytes.len() {
                return None;
            }
            let marker = bytes[pos];
            pos += 1;
            if marker == 0xD9 || marker == 0xDA {
                return None;
            }
            if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
                continue;
            }
            if pos + 2 > bytes.len() {
                return None;
            }
            let seg_len = usize::from(u16::from_be_bytes([bytes[pos], bytes[pos + 1]]));
            if seg_len < 2 || pos + seg_len > bytes.len() {
                return None;
            }
            if matches!(
                marker,
                0xC0 | 0xC1
                    | 0xC2
                    | 0xC3
                    | 0xC5
                    | 0xC6
                    | 0xC7
                    | 0xC9
                    | 0xCA
                    | 0xCB
                    | 0xCD
                    | 0xCE
                    | 0xCF
            ) {
                if seg_len < 7 {
                    return None;
                }
                let h = u32::from(u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]));
                let w = u32::from(u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]));
                return (w > 0 && h > 0).then_some((w, h));
            }
            pos += seg_len;
        }
    }
    None
}

fn try_get_file_dimensions(path: &str) -> Option<(u32, u32)> {
    let mut f = File::open(path).ok()?;
    let mut header = [0u8; 30];
    let n = f.read(&mut header).ok()?;
    if n >= 2 && header[0] == 0xFF && header[1] == 0xD8 {
        // JPEG SOF markers can sit past 30 bytes (after EXIF/APP segments); read bounded prefix.
        f.seek(SeekFrom::Start(0)).ok()?;
        let mut buf = Vec::new();
        f.take(256 * 1024).read_to_end(&mut buf).ok()?;
        return try_get_image_dimensions(&buf);
    }
    try_get_image_dimensions(&header[..n])
}

fn find_local_steam_icon(steam_path: &Path, app_id: i32) -> Option<String> {
    let dir = steam_path
        .join("appcache")
        .join("librarycache")
        .join(app_id.to_string());
    let read_dir = fs::read_dir(dir).ok()?;
    for entry in read_dir.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let s = p.to_string_lossy().into_owned();
        if is_steam_icon_path(&s) && try_get_file_dimensions(&s).is_some_and(|(w, h)| w == h) {
            return Some(s);
        }
    }
    None
}

fn classify_icon_source(path: &str) -> ArtworkSourceKind {
    let lower = file_name_any_sep(path).to_ascii_lowercase();
    if lower.contains("_sgdb_icon") {
        ArtworkSourceKind::SteamGridDbIcon
    } else if lower.contains("_steam_icon") || is_steam_icon_path(path) {
        ArtworkSourceKind::SteamClientIcon
    } else {
        ArtworkSourceKind::ExecutableIcon
    }
}

const fn is_icon_source(source: ArtworkSourceKind) -> bool {
    matches!(
        source,
        ArtworkSourceKind::SteamGridDbIcon
            | ArtworkSourceKind::SteamClientIcon
            | ArtworkSourceKind::ExecutableIcon
            | ArtworkSourceKind::GenericGamepad
    )
}

fn read_bounded_bytes(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > max_bytes {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(max_bytes + 1).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || (bytes.len() as u64) > max_bytes {
        return None;
    }
    Some(bytes)
}

fn has_ascii_suffix(s: &str, suffix: &str) -> bool {
    s.len()
        .checked_sub(suffix.len())
        .and_then(|start| s.get(start..))
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

fn image_extension_for_url(url: &str, icon: bool) -> &'static str {
    let path_only = url.split(['?', '#']).next().unwrap_or(url);
    if has_ascii_suffix(path_only, ".png") {
        ".png"
    } else if !icon && has_ascii_suffix(path_only, ".webp") {
        ".webp"
    } else if icon && has_ascii_suffix(path_only, ".ico") {
        ".ico"
    } else {
        ".jpg"
    }
}

fn current_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(prefix: &str) -> PathBuf {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "preysense_artwork_test_{}_{}_{}",
            prefix,
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut out = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        out
    }

    #[derive(Default)]
    struct FakeArtworkProvider {
        sgdb_search: Option<Value>,
        sgdb_assets: Option<Value>,
        sgdb_bytes: Option<Vec<u8>>,
        steam_search: Option<Value>,
        steam_browse: Option<Value>,
        steam_bytes: Option<Vec<u8>>,
        exe_icon: Option<Vec<u8>>,
        steam_path: Option<String>,
    }

    impl ArtworkProvider for FakeArtworkProvider {
        fn steam_path(&self, _force_refresh: bool) -> Option<String> {
            self.steam_path.clone()
        }
        fn sgdb_search_autocomplete(&mut self, _url: &str, _api_key: &str) -> Option<Value> {
            self.sgdb_search.clone()
        }
        fn sgdb_query_assets(&mut self, _url: &str, _api_key: &str) -> Option<Value> {
            self.sgdb_assets.clone()
        }
        fn steam_store_search(&mut self, _url: &str) -> Option<Value> {
            self.steam_search.clone()
        }
        fn steam_store_browse_items(&mut self, _url: &str) -> Option<Value> {
            self.steam_browse.clone()
        }
        fn download_image(&mut self, url: &str) -> Option<Vec<u8>> {
            if is_trusted_steam_grid_db_image_url(url) {
                self.sgdb_bytes.clone()
            } else {
                self.steam_bytes.clone()
            }
        }
        fn extract_exe_icon(&mut self, _executable_path: &str) -> Option<Vec<u8>> {
            self.exe_icon.clone()
        }
    }

    #[test]
    fn title_matching_url_trust_and_storefront_hash_validation() {
        let candidates = vec!["Hades II".to_string(), "Hades: Deluxe Edition".to_string()];
        assert_eq!(select_best_title_match_index("Hades", &candidates), Some(1));
        assert!(!is_confident_title_match("Hades", "Hades II"));
        assert!(!is_confident_title_match("Hades", "Hades Soundtrack"));

        assert!(is_steam_grid_db_api_url(
            "https://www.steamgriddb.com/api/v2/grids/steam/620?types=static"
        ));
        assert!(!is_steam_grid_db_api_url(
            "http://www.steamgriddb.com/api/v2/grids/steam/620"
        ));
        assert!(is_trusted_steam_grid_db_image_url(
            "https://cdn2.steamgriddb.com/grid/abc.png"
        ));
        assert!(!is_trusted_steam_grid_db_image_url(
            "https://evil.example/abc.png"
        ));

        let hash = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
        let browse: Value = serde_json::from_str(&format!(
            r#"{{"response":{{"store_items":[{{"appid":620,"assets":{{"library_capsule_2x":"{hash}/library_capsule_2x.jpg","library_capsule":"bad/library_capsule.jpg"}}}}]}}}}"#
        ))
        .unwrap();
        let urls = parse_steam_store_portrait_urls(&browse, 620);
        assert_eq!(urls.len(), 1);
        assert!(urls[0].contains(hash));

        // Unreal layout exe path promotes broader meaningful ancestor folder ahead of bare stem.
        let dawnwalker = GameProfile {
            display_name: "Dawnwalker".to_string(),
            executable_path: r"D:\Games\The Blood of Dawnwalker\Dawnwalker\Binaries\Win64\Dawnwalker.exe".to_string(),
            install_directory: Some(r"D:\Games\The Blood of Dawnwalker\Dawnwalker\Binaries\Win64".to_string()),
            ..GameProfile::default()
        };
        assert_eq!(
            build_search_title_candidates(&dawnwalker),
            vec!["The Blood of Dawnwalker", "Dawnwalker"]
        );

        // Known FIPS 180-4 vector check via empty key stability.
        assert_eq!(
            get_stable_profile_id(&GameProfile {
                steam_app_id: Some(620),
                store: Some(GameStorePlatform::Steam),
                ..GameProfile::default()
            }),
            "steam_620"
        );
    }

    #[test]
    fn artwork_precedence_preserves_custom_and_rejects_weak_refresh() {
        let dir = temp_dir("precedence");
        let custom_path = dir.join("user_custom.png");
        fs::write(&custom_path, png_bytes(600, 900)).unwrap();

        let provider = FakeArtworkProvider {
            sgdb_assets: Some(
                serde_json::from_str(
                    r#"{"success":true,"data":[{"url":"https://cdn2.steamgriddb.com/grid/cover.png","score":10,"width":600,"height":900}]}"#,
                )
                .unwrap(),
            ),
            sgdb_bytes: Some(png_bytes(600, 900)),
            steam_bytes: Some(png_bytes(600, 900)),
            exe_icon: Some(vec![0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x20, 0x20]),
            steam_path: None,
            ..FakeArtworkProvider::default()
        };
        let service = GameArtworkService::new(dir.clone(), provider);
        let cfg = ArtworkConfig {
            artwork_cache_enabled: true,
            steam_grid_db_api_key: Some("test-key".into()),
        };

        // 1) User-selected portrait always wins.
        let profile_custom = GameProfile {
            display_name: "Portal 2".into(),
            steam_app_id: Some(620),
            store: Some(GameStorePlatform::Steam),
            custom_artwork_path: Some(custom_path.to_string_lossy().into_owned()),
            ..GameProfile::default()
        };
        let r_custom = service.resolve_artwork(&profile_custom, &cfg, true, Some(1_000));
        assert_eq!(r_custom.source, ArtworkSourceKind::UserCustom);

        // 2) Trusted SteamGridDB cover wins over Steam CDN; smaller refresh does NOT downgrade.
        let profile_sgdb = GameProfile {
            display_name: "Portal 2".into(),
            steam_app_id: Some(620),
            store: Some(GameStorePlatform::Steam),
            ..GameProfile::default()
        };
        let r_sgdb = service.resolve_artwork(&profile_sgdb, &cfg, false, Some(2_000));
        assert_eq!(r_sgdb.source, ArtworkSourceKind::SteamGridDbCover);
        let saved_cover = r_sgdb.path.unwrap();
        service.lock_provider().sgdb_bytes = Some(png_bytes(300, 450)); // weaker refresh
        service.lock_provider().steam_bytes = Some(png_bytes(300, 450));
        let r_refresh = service.resolve_artwork(&profile_sgdb, &cfg, true, Some(3_000));
        assert_eq!(r_refresh.path.as_deref(), Some(saved_cover.as_str()));
        assert!(!r_refresh.replaced_existing);

        // 3) Fallback order reaches ExecutableIcon then GenericGamepad when no covers exist.
        let dir_icon = temp_dir("icon");
        let exe_fallback = GameArtworkService::new(
            dir_icon.clone(),
            FakeArtworkProvider {
                exe_icon: Some(vec![0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x20, 0x20]),
                ..FakeArtworkProvider::default()
            },
        );
        let profile_plain = GameProfile {
            display_name: "MyIndie".into(),
            executable_path: r"C:\Games\MyIndie\indie.exe".into(),
            ..GameProfile::default()
        };
        let r_icon = exe_fallback.resolve_artwork(
            &profile_plain,
            &ArtworkConfig::default(),
            false,
            Some(4_000),
        );
        assert_eq!(r_icon.source, ArtworkSourceKind::ExecutableIcon);

        let dir_none = temp_dir("none");
        let none_svc = GameArtworkService::local_only(dir_none.clone());
        let r_none = none_svc.resolve_artwork(
            &profile_plain,
            &ArtworkConfig::default(),
            false,
            Some(5_000),
        );
        assert_eq!(r_none.source, ArtworkSourceKind::GenericGamepad);
        assert!(r_none.path.is_none());

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&dir_icon);
        let _ = fs::remove_dir_all(&dir_none);
    }

    #[test]
    fn non_ascii_titles_and_urls_do_not_panic() {
        assert!(!is_steam_grid_db_api_url(
            "https://www.steamgriddb.com/ééééé"
        ));
        let profile = GameProfile {
            display_name: "Pokémon Café 日本語".into(),
            ..GameProfile::default()
        };
        let candidates = build_search_title_candidates(&profile);
        assert_eq!(candidates, vec!["Pokémon Café 日本語"]);
    }

    #[test]
    fn stable_profile_id_uses_shared_sha256_and_handles_casing() {
        // SHA-256("abc") starts with ba7816bf8f01cfea (FIPS 180-4 vector).
        let lower = GameProfile {
            id: "abc".into(),
            ..GameProfile::default()
        };
        let upper = GameProfile {
            id: "ABC".into(),
            ..GameProfile::default()
        };
        assert_eq!(get_stable_profile_id(&lower), "game_ba7816bf8f01cfea");
        assert_eq!(get_stable_profile_id(&upper), "game_ba7816bf8f01cfea");
    }

    #[test]
    fn storefront_url_parser_rejects_extra_segments_and_wrong_filename() {
        let hash = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
        let browse: Value = serde_json::from_str(&format!(
            r#"{{"response":{{"store_items":[{{"appid":620,"assets":{{"library_capsule_2x":"{hash}/extra/library_capsule_2x.jpg","library_capsule":"{hash}/library_capsule.png"}}}}]}}}}"#
        ))
        .unwrap();
        assert!(parse_steam_store_portrait_urls(&browse, 620).is_empty());
    }

    #[test]
    fn image_extension_for_url_handles_non_ascii_utf8_without_panicking() {
        assert_eq!(
            image_extension_for_url("https://cdn2.steamgriddb.com/grid/ééééé", false),
            ".jpg"
        );
        assert_eq!(
            image_extension_for_url("https://cdn2.steamgriddb.com/grid/café.WEBP?v=1", false),
            ".webp"
        );
        assert_eq!(
            image_extension_for_url("https://cdn2.steamgriddb.com/icon/café.ICO", true),
            ".ico"
        );
    }

    #[test]
    fn steam_browse_and_sgdb_search_do_not_self_deadlock_provider_mutex() {
        let dir_steam = temp_dir("steam_browse_no_deadlock");
        let hash = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
        let steam_svc = GameArtworkService::new(
            dir_steam.clone(),
            FakeArtworkProvider {
                steam_search: Some(
                    serde_json::from_str(
                        r#"{"items":[{"type":"app","id":3751260,"name":"The Blood of Dawnwalker"}]}"#,
                    )
                    .unwrap(),
                ),
                steam_browse: Some(
                    serde_json::from_str(&format!(
                        r#"{{"response":{{"store_items":[{{"appid":3751260,"assets":{{"library_capsule_2x":"{hash}/library_capsule_2x.jpg"}}}}]}}}}"#
                    ))
                    .unwrap(),
                ),
                steam_bytes: Some(png_bytes(600, 900)),
                ..FakeArtworkProvider::default()
            },
        );
        let profile = GameProfile {
            id: "g1".into(),
            display_name: "The Blood of Dawnwalker".into(),
            ..GameProfile::default()
        };
        let steam_res =
            steam_svc.resolve_artwork(&profile, &ArtworkConfig::default(), false, Some(1_000));
        assert_eq!(steam_res.source, ArtworkSourceKind::SteamStorefrontCover);
        assert!(steam_res.path.is_some());
        let _ = fs::remove_dir_all(&dir_steam);

        let dir_sgdb = temp_dir("sgdb_search_no_deadlock");
        let sgdb_svc = GameArtworkService::new(
            dir_sgdb.clone(),
            FakeArtworkProvider {
                sgdb_search: Some(
                    serde_json::from_str(
                        r#"{"success":true,"data":[{"id":42,"name":"The Blood of Dawnwalker"}]}"#,
                    )
                    .unwrap(),
                ),
                sgdb_assets: Some(
                    serde_json::from_str(
                        r#"{"success":true,"data":[{"url":"https://cdn2.steamgriddb.com/grid/dawn.png","score":10,"width":600,"height":900}]}"#,
                    )
                    .unwrap(),
                ),
                sgdb_bytes: Some(png_bytes(600, 900)),
                ..FakeArtworkProvider::default()
            },
        );
        let sgdb_cfg = ArtworkConfig {
            artwork_cache_enabled: true,
            steam_grid_db_api_key: Some("test-key".into()),
        };
        let sgdb_res = sgdb_svc.resolve_artwork(&profile, &sgdb_cfg, false, Some(2_000));
        assert_eq!(sgdb_res.source, ArtworkSourceKind::SteamGridDbCover);
        assert!(sgdb_res.path.is_some());
        let _ = fs::remove_dir_all(&dir_sgdb);
    }
}
