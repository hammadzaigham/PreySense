//! Concrete `preysense_core::games::artwork::ArtworkProvider` over native
//! WinHTTP (`http_client.rs`), enforcing:
//! - Zero automatic redirects on authenticated SteamGridDB API calls (never leaks Bearer token).
//! - At most 2 HTTPS redirects on trusted Steam / SteamGridDB image CDNs without Authorization.
//! - Bounded JSON (2 MB) and image (12 MB) downloads.

use preysense_core::games::artwork::ArtworkProvider;
use serde_json::Value;

use crate::services::http_client::{ParsedHttpsUrl, https_get_bytes_with_options};

const MAX_ARTWORK_JSON_BYTES: usize = 2 * 1024 * 1024;
const MAX_ARTWORK_IMAGE_BYTES: usize = 12 * 1024 * 1024;
const MAX_IMAGE_REDIRECTS: u32 = 2;

const SGDB_API_HOSTS: &[&str] = &["www.steamgriddb.com", "steamgriddb.com"];
const STEAM_API_HOSTS: &[&str] = &["store.steampowered.com", "api.steampowered.com"];
const ARTWORK_IMAGE_HOSTS: &[&str] = &[
    "cdn2.steamgriddb.com",
    "cdn.steamgriddb.com",
    "steamcdn-a.akamaihd.net",
    "cdn.akamai.steamstatic.com",
    "cdn.cloudflare.steamstatic.com",
    "shared.akamai.steamstatic.com",
    "shared.cloudflare.steamstatic.com",
    "shared.fastly.steamstatic.com",
    "media.steampowered.com",
    "avatars.steamstatic.com",
];

fn host_matches(url: &str, allowed: &[&str]) -> bool {
    let Ok(parsed) = ParsedHttpsUrl::parse(url) else {
        return false;
    };
    allowed
        .iter()
        .any(|&h| parsed.host == h || parsed.host.ends_with(&format!(".{h}")))
}

pub fn is_trusted_sgdb_api_url(url: &str) -> bool {
    host_matches(url, SGDB_API_HOSTS)
}

pub fn is_trusted_steam_api_url(url: &str) -> bool {
    host_matches(url, STEAM_API_HOSTS)
}

pub fn is_trusted_artwork_image_url(url: &str) -> bool {
    host_matches(url, ARTWORK_IMAGE_HOSTS)
}

/// Native WinHTTP artwork provider for `GameArtworkService`.
#[derive(Debug, Default)]
pub struct WinHttpArtworkProvider;

impl ArtworkProvider for WinHttpArtworkProvider {
    fn sgdb_search_autocomplete(&mut self, url: &str, api_key: &str) -> Option<Value> {
        let bytes = https_get_bytes_with_options(
            url,
            MAX_ARTWORK_JSON_BYTES,
            0, // Never redirect authenticated Bearer request.
            "application/json",
            Some(api_key),
            is_trusted_sgdb_api_url,
        )
        .ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn sgdb_query_assets(&mut self, url: &str, api_key: &str) -> Option<Value> {
        let bytes = https_get_bytes_with_options(
            url,
            MAX_ARTWORK_JSON_BYTES,
            0, // Never redirect authenticated Bearer request.
            "application/json",
            Some(api_key),
            is_trusted_sgdb_api_url,
        )
        .ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn steam_store_search(&mut self, url: &str) -> Option<Value> {
        let bytes = https_get_bytes_with_options(
            url,
            MAX_ARTWORK_JSON_BYTES,
            MAX_IMAGE_REDIRECTS,
            "application/json",
            None,
            is_trusted_steam_api_url,
        )
        .ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn steam_store_browse_items(&mut self, url: &str) -> Option<Value> {
        let bytes = https_get_bytes_with_options(
            url,
            MAX_ARTWORK_JSON_BYTES,
            MAX_IMAGE_REDIRECTS,
            "application/json",
            None,
            is_trusted_steam_api_url,
        )
        .ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn download_image(&mut self, url: &str) -> Option<Vec<u8>> {
        https_get_bytes_with_options(
            url,
            MAX_ARTWORK_IMAGE_BYTES,
            MAX_IMAGE_REDIRECTS,
            "image/*",
            None, // Never send Authorization to image CDNs.
            is_trusted_artwork_image_url,
        )
        .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_host_allowlists_and_https() {
        assert!(is_trusted_sgdb_api_url(
            "https://www.steamgriddb.com/api/v2/search/autocomplete/portal"
        ));
        assert!(!is_trusted_sgdb_api_url(
            "http://www.steamgriddb.com/api/v2/search/autocomplete/portal"
        ));
        assert!(!is_trusted_sgdb_api_url(
            "https://steamgriddb.com.evil.example/api"
        ));
        assert!(is_trusted_steam_api_url(
            "https://store.steampowered.com/api/storesearch/?term=portal"
        ));
        assert!(is_trusted_artwork_image_url(
            "https://cdn2.steamgriddb.com/grid/abc.png"
        ));
        assert!(is_trusted_artwork_image_url(
            "https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/620/library_600x900.jpg"
        ));
        assert!(!is_trusted_artwork_image_url(
            "https://evil.example/image.png"
        ));
    }
}
