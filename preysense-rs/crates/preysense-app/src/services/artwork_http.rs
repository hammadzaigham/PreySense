//! Concrete `preysense_core::games::artwork::ArtworkProvider` over native
//! WinHTTP (`http_client.rs`), enforcing:
//! - Zero automatic redirects on authenticated SteamGridDB API calls (never leaks Bearer token).
//! - At most 2 HTTPS redirects on trusted Steam / SteamGridDB image CDNs without Authorization.
//! - Bounded JSON (2 MB) and image (12 MB) downloads.

use std::sync::Arc;

use preysense_config::logger::BoundedFileLogger;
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
    allowed.iter().any(|&h| {
        parsed.host == h
            || parsed
                .host
                .strip_suffix(h)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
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

/// Discovers the Steam installation directory from the Windows registry,
/// matching `SteamLibraryImporter.DiscoverSteamPath()` in the C# core.
fn discover_steam_path() -> Option<String> {
    use preysense_platform::windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
    };
    use preysense_platform::windows_core::PCWSTR;

    let read_reg_sz = |root: HKEY, subkey: &str, value_name: &str| -> Option<String> {
        let sub_w = preysense_platform::windows_core::HSTRING::from(subkey);
        let val_w = preysense_platform::windows_core::HSTRING::from(value_name);
        let mut buf = [0u16; 520];
        let mut bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
        // SAFETY: Reads a bounded UTF-16 registry string value.
        let status = unsafe {
            RegGetValueW(
                root,
                PCWSTR(sub_w.as_ptr()),
                PCWSTR(val_w.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if status.is_err() || bytes < 2 {
            return None;
        }
        let len = (bytes as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..len])
            .trim_end_matches('\0')
            .trim()
            .to_owned();
        (!s.is_empty() && std::path::Path::new(&s).is_dir()).then_some(s)
    };

    read_reg_sz(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath")
        .or_else(|| {
            read_reg_sz(
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\WOW6432Node\Valve\Steam",
                "InstallPath",
            )
        })
        .or_else(|| read_reg_sz(HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"))
}

/// Native WinHTTP artwork provider for `GameArtworkService`.
#[derive(Debug, Default)]
pub struct WinHttpArtworkProvider {
    logger: Option<Arc<BoundedFileLogger>>,
    steam_path_resolved: std::cell::Cell<bool>,
    cached_steam_path: std::cell::RefCell<Option<String>>,
}

impl WinHttpArtworkProvider {
    pub fn with_logger(logger: Arc<BoundedFileLogger>) -> Self {
        Self {
            logger: Some(logger),
            steam_path_resolved: std::cell::Cell::new(false),
            cached_steam_path: std::cell::RefCell::new(None),
        }
    }

    fn log_error(&self, stage: &str, err: impl std::fmt::Display) {
        if let Some(logger) = self.logger.as_ref() {
            logger.warn(&format!("Artwork {stage} failed: {err}"));
        }
    }
}

impl ArtworkProvider for WinHttpArtworkProvider {
    fn steam_path(&self, force_refresh: bool) -> Option<String> {
        if !force_refresh && self.steam_path_resolved.get() {
            let cached = self.cached_steam_path.borrow().clone();
            if cached
                .as_deref()
                .is_none_or(|p| std::path::Path::new(p).is_dir())
            {
                return cached;
            }
        }
        let discovered = discover_steam_path();
        *self.cached_steam_path.borrow_mut() = discovered.clone();
        self.steam_path_resolved.set(true);
        discovered
    }

    fn sgdb_search_autocomplete(&mut self, url: &str, api_key: &str) -> Option<Value> {
        let bytes = match https_get_bytes_with_options(
            url,
            MAX_ARTWORK_JSON_BYTES,
            0, // Never redirect authenticated Bearer request.
            "application/json",
            Some(api_key),
            is_trusted_sgdb_api_url,
        ) {
            Ok(b) => b,
            Err(err) => {
                self.log_error("SteamGridDB autocomplete", err);
                return None;
            }
        };
        match serde_json::from_slice(&bytes) {
            Ok(v) => Some(v),
            Err(err) => {
                self.log_error("SteamGridDB autocomplete JSON parse", err);
                None
            }
        }
    }

    fn sgdb_query_assets(&mut self, url: &str, api_key: &str) -> Option<Value> {
        let bytes = match https_get_bytes_with_options(
            url,
            MAX_ARTWORK_JSON_BYTES,
            0, // Never redirect authenticated Bearer request.
            "application/json",
            Some(api_key),
            is_trusted_sgdb_api_url,
        ) {
            Ok(b) => b,
            Err(err) => {
                self.log_error("SteamGridDB asset query", err);
                return None;
            }
        };
        match serde_json::from_slice(&bytes) {
            Ok(v) => Some(v),
            Err(err) => {
                self.log_error("SteamGridDB asset JSON parse", err);
                None
            }
        }
    }

    fn steam_store_search(&mut self, url: &str) -> Option<Value> {
        let bytes = match https_get_bytes_with_options(
            url,
            MAX_ARTWORK_JSON_BYTES,
            MAX_IMAGE_REDIRECTS,
            "application/json",
            None,
            is_trusted_steam_api_url,
        ) {
            Ok(b) => b,
            Err(err) => {
                self.log_error("Steam store search", err);
                return None;
            }
        };
        match serde_json::from_slice(&bytes) {
            Ok(v) => Some(v),
            Err(err) => {
                self.log_error("Steam store search JSON parse", err);
                None
            }
        }
    }

    fn steam_store_browse_items(&mut self, url: &str) -> Option<Value> {
        let bytes = match https_get_bytes_with_options(
            url,
            MAX_ARTWORK_JSON_BYTES,
            MAX_IMAGE_REDIRECTS,
            "application/json",
            None,
            is_trusted_steam_api_url,
        ) {
            Ok(b) => b,
            Err(err) => {
                self.log_error("Steam store browse", err);
                return None;
            }
        };
        match serde_json::from_slice(&bytes) {
            Ok(v) => Some(v),
            Err(err) => {
                self.log_error("Steam store browse JSON parse", err);
                None
            }
        }
    }

    fn download_image(&mut self, url: &str) -> Option<Vec<u8>> {
        match https_get_bytes_with_options(
            url,
            MAX_ARTWORK_IMAGE_BYTES,
            MAX_IMAGE_REDIRECTS,
            "image/*",
            None, // Never send Authorization to image CDNs.
            is_trusted_artwork_image_url,
        ) {
            Ok(b) => Some(b),
            Err(err) => {
                self.log_error("image download", err);
                None
            }
        }
    }

    fn extract_exe_icon(&mut self, executable_path: &str) -> Option<Vec<u8>> {
        extract_exe_icon_ico_bytes(executable_path)
    }
}

/// Extracts the primary icon from a Windows executable and encodes it as a valid
/// single-entry 32-bpp BGRA `.ico` byte buffer (zero extra crate dependencies).
pub(crate) fn extract_exe_icon_ico_bytes(executable_path: &str) -> Option<Vec<u8>> {
    use std::ffi::c_void;
    use preysense_platform::windows_core::{HSTRING, PCWSTR};

    #[repr(C)]
    #[derive(Default)]
    struct IconInfo {
        f_icon: i32,
        x_hotspot: u32,
        y_hotspot: u32,
        hbm_mask: *mut c_void,
        hbm_color: *mut c_void,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Bitmap {
        bm_type: i32,
        bm_width: i32,
        bm_height: i32,
        bm_width_bytes: i32,
        bm_planes: u16,
        bm_bits_pixel: u16,
        bm_bits: *mut c_void,
    }

    #[repr(C)]
    #[derive(Default)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ExtractIconExW(
            lpsz_file: PCWSTR,
            n_icon_index: i32,
            phicon_large: *mut *mut c_void,
            phicon_small: *mut *mut c_void,
            n_icons: u32,
        ) -> u32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn PrivateExtractIconsW(
            lpsz_file: PCWSTR,
            n_icon_index: i32,
            cx_icon: i32,
            cy_icon: i32,
            phicon: *mut *mut c_void,
            piconid: *mut u32,
            n_icons: u32,
            flags: u32,
        ) -> u32;
        fn GetIconInfo(hicon: *mut c_void, piconinfo: *mut IconInfo) -> i32;
        fn DestroyIcon(hicon: *mut c_void) -> i32;
        fn GetDC(hwnd: *mut c_void) -> *mut c_void;
        fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn GetObjectW(h: *mut c_void, c: i32, pv: *mut c_void) -> i32;
        fn DeleteObject(ho: *mut c_void) -> i32;
        fn GetDIBits(
            hdc: *mut c_void,
            hbm: *mut c_void,
            start: u32,
            c_lines: u32,
            lpv_bits: *mut c_void,
            lpbmi: *mut BitmapInfoHeader,
            usage: u32,
        ) -> i32;
    }

    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;

    let trimmed = executable_path.trim();
    if trimmed.is_empty() || !std::path::Path::new(trimmed).is_file() {
        return None;
    }
    let path_w = HSTRING::from(trimmed);
    let mut large_icon: *mut c_void = std::ptr::null_mut();
    let mut icon_id: u32 = 0;
    // Prefer 48x48 icon via PrivateExtractIconsW (matching C# GameMetadataHelper),
    // falling back to ExtractIconExW when unavailable.
    // SAFETY: Extracts the primary icon from the verified executable path.
    let extracted_private = unsafe {
        PrivateExtractIconsW(
            PCWSTR(path_w.as_ptr()),
            0,
            48,
            48,
            &mut large_icon,
            &mut icon_id,
            1,
            0,
        )
    };
    if extracted_private == 0 || extracted_private == u32::MAX || large_icon.is_null() {
        large_icon = std::ptr::null_mut();
        // SAFETY: Fallback extraction of the first large icon from the verified executable path.
        let count = unsafe {
            ExtractIconExW(
                PCWSTR(path_w.as_ptr()),
                0,
                &mut large_icon,
                std::ptr::null_mut(),
                1,
            )
        };
        if count == 0 || large_icon.is_null() {
            return None;
        }
    }

    let result = (|| {
        let mut info = IconInfo::default();
        // SAFETY: `large_icon` is a valid HICON owned by this function.
        if unsafe { GetIconInfo(large_icon, &mut info) } == 0 {
            return None;
        }
        let icon_res = (|| {
            let is_monochrome = info.hbm_color.is_null();
            let bitmap_handle = if is_monochrome {
                info.hbm_mask
            } else {
                info.hbm_color
            };
            if bitmap_handle.is_null() {
                return None;
            }
            let mut bm = Bitmap::default();
            // SAFETY: Queries dimensions of the owned icon bitmap.
            if unsafe {
                GetObjectW(
                    bitmap_handle,
                    std::mem::size_of::<Bitmap>() as i32,
                    (&mut bm as *mut Bitmap).cast(),
                )
            } == 0
            {
                return None;
            }
            let w = bm.bm_width;
            let h = if is_monochrome {
                bm.bm_height.abs() / 2
            } else {
                bm.bm_height.abs()
            };
            if !(1..=256).contains(&w) || !(1..=256).contains(&h) {
                return None;
            }
            let mut bmi = BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: w,
                bi_height: h, // Bottom-up DIB matching `.ico` layout.
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: BI_RGB,
                ..Default::default()
            };
            let pixel_bytes = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
            let mut pixels = vec![0u8; pixel_bytes];
            // SAFETY: Acquires screen DC solely for `GetDIBits`, always released below.
            let hdc = unsafe { GetDC(std::ptr::null_mut()) };
            if hdc.is_null() {
                return None;
            }
            // SAFETY: `hdc`, `bitmap_handle`, `pixels`, and `bmi` are valid and properly sized.
            let lines = unsafe {
                GetDIBits(
                    hdc,
                    bitmap_handle,
                    0,
                    h as u32,
                    pixels.as_mut_ptr().cast(),
                    &mut bmi,
                    DIB_RGB_COLORS,
                )
            };
            // Build 1-bpp AND mask / reconstruct alpha for legacy non-32bpp icons.
            let has_alpha = pixels.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
            if lines == h && !has_alpha {
                if !info.hbm_mask.is_null() {
                    let mut mask_pixels = vec![0u8; pixel_bytes];
                    // SAFETY: `hdc`, `info.hbm_mask`, `mask_pixels`, and `bmi` match color dimensions.
                    let mask_lines = unsafe {
                        GetDIBits(
                            hdc,
                            info.hbm_mask,
                            0,
                            h as u32,
                            mask_pixels.as_mut_ptr().cast(),
                            &mut bmi,
                            DIB_RGB_COLORS,
                        )
                    };
                    if mask_lines == h {
                        for (px, m) in pixels
                            .as_chunks_mut::<4>()
                            .0
                            .iter_mut()
                            .zip(mask_pixels.as_chunks::<4>().0.iter())
                        {
                            px[3] = if m[0] == 0 { 255 } else { 0 };
                        }
                    } else {
                        for p in pixels.as_chunks_mut::<4>().0 {
                            p[3] = 255;
                        }
                    }
                } else {
                    for p in pixels.as_chunks_mut::<4>().0 {
                        p[3] = 255;
                    }
                }
            }
            // SAFETY: Releases the screen DC acquired above.
            unsafe {
                let _ = ReleaseDC(std::ptr::null_mut(), hdc);
            }
            if lines != h {
                return None;
            }
            let mask_stride = ((w as usize).div_ceil(32)) * 4;
            let mask_bytes = mask_stride * h as usize;
            let dib_size = (40 + pixel_bytes + mask_bytes) as u32;
            let mut ico = Vec::with_capacity(22 + dib_size as usize);
            // ICONDIR header (6 bytes)
            ico.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
            // ICONDIRENTRY (16 bytes)
            ico.push(if w >= 256 { 0 } else { w as u8 });
            ico.push(if h >= 256 { 0 } else { h as u8 });
            ico.push(0); // color count
            ico.push(0); // reserved
            ico.extend_from_slice(&1u16.to_le_bytes()); // planes
            ico.extend_from_slice(&32u16.to_le_bytes()); // bpp
            ico.extend_from_slice(&dib_size.to_le_bytes());
            ico.extend_from_slice(&22u32.to_le_bytes()); // offset
            // BITMAPINFOHEADER (40 bytes, height = h * 2 per ICO spec)
            ico.extend_from_slice(&40u32.to_le_bytes());
            ico.extend_from_slice(&w.to_le_bytes());
            ico.extend_from_slice(&(h * 2).to_le_bytes());
            ico.extend_from_slice(&1u16.to_le_bytes());
            ico.extend_from_slice(&32u16.to_le_bytes());
            ico.extend_from_slice(&BI_RGB.to_le_bytes());
            ico.extend_from_slice(&((pixel_bytes + mask_bytes) as u32).to_le_bytes());
            ico.extend_from_slice(&0i32.to_le_bytes());
            ico.extend_from_slice(&0i32.to_le_bytes());
            ico.extend_from_slice(&0u32.to_le_bytes());
            ico.extend_from_slice(&0u32.to_le_bytes());
            ico.extend_from_slice(&pixels);
            ico.resize(ico.len() + mask_bytes, 0);
            Some(ico)
        })();
        // SAFETY: Always releases bitmaps returned by `GetIconInfo`.
        unsafe {
            if !info.hbm_color.is_null() {
                let _ = DeleteObject(info.hbm_color);
            }
            if !info.hbm_mask.is_null() {
                let _ = DeleteObject(info.hbm_mask);
            }
        }
        icon_res
    })();

    // SAFETY: Destroys the HICON returned by `ExtractIconExW`.
    unsafe {
        let _ = DestroyIcon(large_icon);
    }
    result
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

    #[test]
    fn extracts_valid_ico_from_windows_executable() {
        let exe = r"C:\Windows\System32\notepad.exe";
        if std::path::Path::new(exe).is_file() {
            let ico = extract_exe_icon_ico_bytes(exe).expect("notepad.exe has icon");
            assert!(ico.len() > 64);
            assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        }
    }
}
