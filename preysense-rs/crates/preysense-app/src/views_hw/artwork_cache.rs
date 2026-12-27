//! Lazy bounded WIC 2:3 portrait bitmap decoder and LRU cache.
//!
//! Contracts enforced (`DESIGN.md` §4 + AGENTS.md):
//! - ZERO decoding and ZERO retained bitmaps while tray-idle (`active == false`).
//! - Decodes images scaled down to display pixel dimensions (never upscales small icons).
//! - Bounded entry count and byte budget with deterministic LRU eviction.
//! - Selective path invalidation when artwork is refreshed/replaced.

use std::collections::{HashMap, VecDeque};
use std::marker::PhantomData;
use std::path::Path;

use preysense_platform::windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeHighQualityCubic,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use preysense_platform::windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use preysense_platform::windows_core::HSTRING;
use preysense_ui::dpi::DpiScale;

/// Default maximum cached portrait bitmaps (enough for 3–4 visible Games screens).
pub const DEFAULT_MAX_CACHE_ENTRIES: usize = 48;
/// Default memory ceiling for decoded premultiplied BGRA32 bitmaps (32 MiB).
pub const DEFAULT_MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
/// Win32 `GENERIC_READ` access mask for WIC file decoding.
const GENERIC_READ_ACCESS: u32 = 0x8000_0000;

/// Decoded premultiplied BGRA32 bitmap sized to display pixel dimensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedPortraitBitmap {
    pub width_px: u32,
    pub height_px: u32,
    pub pixels_pbgra: Vec<u8>,
}

impl DecodedPortraitBitmap {
    pub fn byte_len(&self) -> usize {
        self.pixels_pbgra.len()
    }
}

/// Decoder seam allowing deterministic offline testing without disk images or COM.
pub trait PortraitBitmapDecoder {
    fn decode_scaled(
        &mut self,
        path: &str,
        target_w_px: u32,
        target_h_px: u32,
    ) -> Option<DecodedPortraitBitmap>;
}

/// Production Windows Imaging Component (WIC) decoder.
#[derive(Debug, Default)]
pub struct WicBitmapDecoder;

struct ComApartmentGuard {
    should_uninit: bool,
    // `CoUninitialize` must execute on the same thread as `CoInitializeEx`.
    _not_send_sync: PhantomData<*mut ()>,
}

impl ComApartmentGuard {
    fn enter() -> Self {
        // SAFETY: `CoInitializeEx` with null reserved pointer initializes COM on the calling thread.
        // `S_OK` (0) or `S_FALSE` (1) must be paired with `CoUninitialize`; `RPC_E_CHANGED_MODE` must not.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            should_uninit: hr.0 == 0 || hr.0 == 1,
            _not_send_sync: PhantomData,
        }
    }
}

impl Drop for ComApartmentGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Balances a successful `CoInitializeEx` on this same thread.
            unsafe { CoUninitialize() };
        }
    }
}

impl PortraitBitmapDecoder for WicBitmapDecoder {
    fn decode_scaled(
        &mut self,
        path: &str,
        target_w_px: u32,
        target_h_px: u32,
    ) -> Option<DecodedPortraitBitmap> {
        if path.trim().is_empty() || !Path::new(path).is_file() {
            return None;
        }
        let target_w = target_w_px.max(1);
        let target_h = target_h_px.max(1);
        let _com = ComApartmentGuard::enter();
        let wide_path = HSTRING::from(path);

        // SAFETY: All COM calls use valid stack handles, initialized `IWICImagingFactory`,
        // exact stride/buffer sizes, and checked HRESULT returns.
        unsafe {
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let decoder = factory
                .CreateDecoderFromFilename(
                    &wide_path,
                    None,
                    preysense_platform::windows::Win32::Foundation::GENERIC_ACCESS_RIGHTS(
                        GENERIC_READ_ACCESS,
                    ),
                    WICDecodeMetadataCacheOnLoad,
                )
                .ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let mut src_w = 0u32;
            let mut src_h = 0u32;
            frame.GetSize(&mut src_w, &mut src_h).ok()?;
            if src_w == 0 || src_h == 0 {
                return None;
            }
            let (out_w, out_h) = compute_target_decode_size(src_w, src_h, target_w, target_h);

            let scaler = factory.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(
                    &frame,
                    out_w,
                    out_h,
                    WICBitmapInterpolationModeHighQualityCubic,
                )
                .ok()?;

            let converter = factory.CreateFormatConverter().ok()?;
            converter
                .Initialize(
                    &scaler,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;

            let mut conv_w = 0u32;
            let mut conv_h = 0u32;
            converter.GetSize(&mut conv_w, &mut conv_h).ok()?;
            if conv_w != out_w || conv_h != out_h {
                return None;
            }

            let stride = out_w.checked_mul(4)?;
            let buf_len = stride.checked_mul(out_h)? as usize;
            if buf_len > DEFAULT_MAX_CACHE_BYTES {
                return None;
            }
            let mut pixels_pbgra = Vec::new();
            pixels_pbgra.try_reserve_exact(buf_len).ok()?;
            pixels_pbgra.resize(buf_len, 0u8);
            converter
                .CopyPixels(core::ptr::null(), stride, &mut pixels_pbgra)
                .ok()?;

            Some(DecodedPortraitBitmap {
                width_px: out_w,
                height_px: out_h,
                pixels_pbgra,
            })
        }
    }
}

/// Computes display-sized decode dimensions preserving aspect ratio without
/// upscaling small fallback icons above their native resolution.
pub fn compute_target_decode_size(
    src_w: u32,
    src_h: u32,
    target_w_px: u32,
    target_h_px: u32,
) -> (u32, u32) {
    if src_w == 0 || src_h == 0 || target_w_px == 0 || target_h_px == 0 {
        return (1, 1);
    }
    if src_w <= target_w_px && src_h <= target_h_px {
        return (src_w, src_h);
    }
    let scale_w = target_w_px as f64 / src_w as f64;
    let scale_h = target_h_px as f64 / src_h as f64;
    // Uniform "cover" ratio downscale for portrait covers while capping both axes proportionally.
    let max_w = target_w_px.saturating_mul(2).max(1) as f64;
    let max_h = target_h_px.saturating_mul(2).max(1) as f64;
    let cap_scale = (max_w / src_w as f64).min(max_h / src_h as f64);
    let scale = scale_w.max(scale_h).min(1.0).min(cap_scale);
    let w = ((src_w as f64 * scale).round() as u32)
        .max(1)
        .min(max_w as u32);
    let h = ((src_h as f64 * scale).round() as u32)
        .max(1)
        .min(max_h as u32);
    (w, h)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    path_lower: String,
    target_w_px: u32,
    target_h_px: u32,
}

/// Lazy bounded LRU cache for decoded portrait bitmaps.
#[derive(Debug)]
pub struct PortraitArtworkCache {
    active: bool,
    max_entries: usize,
    max_bytes: usize,
    total_bytes: usize,
    decode_count: u64,
    entries: HashMap<CacheKey, DecodedPortraitBitmap>,
    lru_order: VecDeque<CacheKey>,
}

impl Default for PortraitArtworkCache {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_CACHE_ENTRIES, DEFAULT_MAX_CACHE_BYTES)
    }
}

impl PortraitArtworkCache {
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            active: false,
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1),
            total_bytes: 0,
            decode_count: 0,
            entries: HashMap::new(),
            lru_order: VecDeque::new(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn decode_count(&self) -> u64 {
        self.decode_count
    }

    /// Activates caching while a Games/Launcher/Config view is visible, or
    /// immediately releases all decoded bitmaps when transitioning inactive.
    pub fn set_active(&mut self, active: bool) {
        self.active = active;
        if !active {
            self.clear();
        }
    }

    /// Requests a display-sized decoded bitmap.
    /// Returns `None` with ZERO decoding when inactive (tray-idle safety).
    pub fn request_bitmap<D: PortraitBitmapDecoder>(
        &mut self,
        decoder: &mut D,
        path: &str,
        target_w_dip: f32,
        target_h_dip: f32,
        dpi: DpiScale,
    ) -> Option<&DecodedPortraitBitmap> {
        if !self.active || path.trim().is_empty() {
            return None;
        }
        let target_w_px = dpi.dip_to_px_x(target_w_dip).max(1) as u32;
        let target_h_px = dpi.dip_to_px_y(target_h_dip).max(1) as u32;
        let key = CacheKey {
            path_lower: path.trim().to_ascii_lowercase(),
            target_w_px,
            target_h_px,
        };

        if self.entries.contains_key(&key) {
            self.touch_key(&key);
            return self.entries.get(&key);
        }

        let bitmap = decoder.decode_scaled(path, target_w_px, target_h_px)?;
        self.decode_count += 1;
        let byte_len = bitmap.byte_len();
        if byte_len > self.max_bytes {
            return None;
        }

        while self.entries.len() >= self.max_entries
            || self.total_bytes.saturating_add(byte_len) > self.max_bytes
        {
            if !self.evict_oldest() {
                break;
            }
        }

        self.total_bytes = self.total_bytes.saturating_add(byte_len);
        self.lru_order.push_back(key.clone());
        self.entries.insert(key.clone(), bitmap);
        self.entries.get(&key)
    }

    /// Selectively removes cached entries for a replaced/refreshed artwork file.
    pub fn invalidate_path(&mut self, path: &str) {
        let lower = path.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return;
        }
        self.lru_order.retain(|k| k.path_lower != lower);
        let removed: Vec<CacheKey> = self
            .entries
            .keys()
            .filter(|k| k.path_lower == lower)
            .cloned()
            .collect();
        for key in removed {
            if let Some(bmp) = self.entries.remove(&key) {
                self.total_bytes = self.total_bytes.saturating_sub(bmp.byte_len());
            }
        }
    }

    /// Drops all cached bitmaps immediately.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.lru_order.clear();
        self.total_bytes = 0;
    }

    fn touch_key(&mut self, key: &CacheKey) {
        if let Some(pos) = self.lru_order.iter().position(|k| k == key) {
            self.lru_order.remove(pos);
            self.lru_order.push_back(key.clone());
        }
    }

    fn evict_oldest(&mut self) -> bool {
        let Some(oldest) = self.lru_order.pop_front() else {
            return false;
        };
        if let Some(bmp) = self.entries.remove(&oldest) {
            self.total_bytes = self.total_bytes.saturating_sub(bmp.byte_len());
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CountingDecoder {
        calls: u32,
        src_w: u32,
        src_h: u32,
    }

    impl PortraitBitmapDecoder for CountingDecoder {
        fn decode_scaled(
            &mut self,
            _path: &str,
            target_w_px: u32,
            target_h_px: u32,
        ) -> Option<DecodedPortraitBitmap> {
            self.calls += 1;
            let (w, h) =
                compute_target_decode_size(self.src_w, self.src_h, target_w_px, target_h_px);
            Some(DecodedPortraitBitmap {
                width_px: w,
                height_px: h,
                pixels_pbgra: vec![0xAA; (w * h * 4) as usize],
            })
        }
    }

    #[test]
    fn zero_decode_while_inactive_and_releases_on_hide() {
        let mut cache = PortraitArtworkCache::new(4, 1024 * 1024);
        let mut dec = CountingDecoder {
            calls: 0,
            src_w: 600,
            src_h: 900,
        };
        assert!(!cache.is_active());
        assert!(
            cache
                .request_bitmap(&mut dec, "D:\\art\\a.jpg", 165.0, 248.0, DpiScale::STANDARD)
                .is_none()
        );
        assert_eq!(dec.calls, 0);
        assert_eq!(cache.decode_count(), 0);

        cache.set_active(true);
        let bmp = cache
            .request_bitmap(&mut dec, "D:\\art\\a.jpg", 165.0, 248.0, DpiScale::STANDARD)
            .expect("bitmap decoded when active");
        assert_eq!((bmp.width_px, bmp.height_px), (165, 248));
        assert_eq!(dec.calls, 1);

        // Cache hit does not re-decode.
        let _ = cache.request_bitmap(&mut dec, "D:\\art\\a.jpg", 165.0, 248.0, DpiScale::STANDARD);
        assert_eq!(dec.calls, 1);

        // Deactivating clears retained bitmaps immediately.
        cache.set_active(false);
        assert!(cache.is_empty());
        assert_eq!(cache.total_bytes(), 0);
    }

    #[test]
    fn never_upscales_small_fallback_icons_and_evicts_lru() {
        assert_eq!(compute_target_decode_size(32, 32, 165, 248), (32, 32));
        assert_eq!(compute_target_decode_size(600, 900, 165, 248), (165, 248));
        // Extreme panorama preserves aspect ratio while respecting the 2x target bound.
        assert_eq!(compute_target_decode_size(16_000, 100, 165, 248), (330, 2));

        let mut cache = PortraitArtworkCache::new(2, 1024 * 1024);
        cache.set_active(true);
        let mut dec = CountingDecoder {
            calls: 0,
            src_w: 32,
            src_h: 32,
        };
        let _ = cache.request_bitmap(&mut dec, "a.png", 165.0, 248.0, DpiScale::STANDARD);
        let _ = cache.request_bitmap(&mut dec, "b.png", 165.0, 248.0, DpiScale::STANDARD);
        // Touch a.png so b.png becomes oldest.
        let _ = cache.request_bitmap(&mut dec, "a.png", 165.0, 248.0, DpiScale::STANDARD);
        let _ = cache.request_bitmap(&mut dec, "c.png", 165.0, 248.0, DpiScale::STANDARD);
        assert_eq!(cache.len(), 2);

        // a.png should still hit cache; b.png was evicted.
        let before = dec.calls;
        let _ = cache.request_bitmap(&mut dec, "a.png", 165.0, 248.0, DpiScale::STANDARD);
        assert_eq!(dec.calls, before);
        let _ = cache.request_bitmap(&mut dec, "b.png", 165.0, 248.0, DpiScale::STANDARD);
        assert_eq!(dec.calls, before + 1);

        // Selective invalidation removes only target path.
        cache.invalidate_path("B.PNG");
        assert_eq!(cache.len(), 1);
    }
}
