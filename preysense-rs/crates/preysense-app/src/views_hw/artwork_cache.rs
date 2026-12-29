//! Lazy bounded WIC 2:3 portrait bitmap decoder and LRU cache.
//!
//! Contracts enforced (`DESIGN.md` §4 + AGENTS.md):
//! - ZERO decoding and ZERO retained bitmaps while tray-idle (`active == false`).
//! - Decodes images scaled down to display pixel dimensions (never upscales small icons).
//! - Bounded entry count and byte budget with deterministic LRU eviction.
//! - Selective path invalidation when artwork is refreshed/replaced.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::marker::PhantomData;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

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

/// Repaint cadence while background artwork decodes are outstanding.
const DECODE_POLL_INTERVAL: Duration = Duration::from_millis(33);

/// Process-wide serial so a renderer bitmap key is never reused for new pixels.
static NEXT_ARTWORK_SERIAL: AtomicU64 = AtomicU64::new(1);

fn next_serial() -> u64 {
    NEXT_ARTWORK_SERIAL.fetch_add(1, Ordering::Relaxed)
}

/// Converts a decoded source into a cover-cropped, rounded display bitmap.
pub(super) type PrepareCoverFn = fn(&DecodedPortraitBitmap, u32, u32, f32, bool) -> Option<Vec<u8>>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct RoundedCacheKey {
    pub path_lower: String,
    pub target_w_px: u32,
    pub target_h_px: u32,
    pub radius_x10: u32,
    pub title_gradient: bool,
}

#[derive(Debug)]
pub(super) struct SharedArtworkBitmap {
    pub serial: u64,
    pub width_px: u32,
    pub height_px: u32,
    pub pixels_pbgra: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
}

fn file_stamp(path: &str) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    meta.is_file().then(|| FileStamp {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

type StampFn = Arc<dyn Fn(&str) -> Option<FileStamp> + Send + Sync>;
type DecodeFn = Arc<dyn Fn(&str, u32, u32) -> Option<DecodedPortraitBitmap> + Send + Sync>;

#[derive(Clone)]
struct ArtworkLoader {
    stamp: StampFn,
    decode: DecodeFn,
    prepare: PrepareCoverFn,
}

struct ArtworkJob {
    key: RoundedCacheKey,
    path: String,
    radius_px: f32,
    token: u64,
    epoch: u64,
    /// Stamp of the currently cached result when revalidating.
    known: Option<Option<FileStamp>>,
}

enum ArtworkOutcome {
    Unchanged,
    Ready(Vec<u8>, FileStamp),
    Failed(Option<FileStamp>),
}

struct ArtworkResult {
    key: RoundedCacheKey,
    token: u64,
    epoch: u64,
    outcome: ArtworkOutcome,
}

impl ArtworkLoader {
    fn run(&self, job: ArtworkJob) -> ArtworkResult {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let stamp = (self.stamp)(&job.path);
            if job.known == Some(stamp) {
                return ArtworkOutcome::Unchanged;
            }
            let Some(current) = stamp else {
                return ArtworkOutcome::Failed(None);
            };
            let key = &job.key;
            (self.decode)(&job.path, key.target_w_px, key.target_h_px)
                .and_then(|src| {
                    (self.prepare)(
                        &src,
                        key.target_w_px,
                        key.target_h_px,
                        job.radius_px,
                        key.title_gradient,
                    )
                })
                .map_or(ArtworkOutcome::Failed(stamp), |pixels| {
                    ArtworkOutcome::Ready(pixels, current)
                })
        }))
        .unwrap_or(ArtworkOutcome::Failed(None));
        ArtworkResult {
            key: job.key,
            token: job.token,
            epoch: job.epoch,
            outcome,
        }
    }
}

#[derive(Default)]
struct WorkerQueue {
    jobs: VecDeque<ArtworkJob>,
    done: Vec<ArtworkResult>,
    running: bool,
    closed: bool,
}

fn lock_queue(queue: &Mutex<WorkerQueue>) -> MutexGuard<'_, WorkerQueue> {
    queue.lock().unwrap_or_else(|e| e.into_inner())
}

fn drain_worker(queue: &Mutex<WorkerQueue>, loader: &ArtworkLoader) {
    loop {
        let job = {
            let mut q = lock_queue(queue);
            match q.jobs.pop_front() {
                Some(job) if !q.closed => job,
                _ => {
                    q.running = false;
                    return;
                }
            }
        };
        let result = loader.run(job);
        let mut q = lock_queue(queue);
        if !q.closed {
            q.done.push(result);
        }
    }
}

struct StoreEntry {
    bitmap: Arc<SharedArtworkBitmap>,
    stamp: FileStamp,
    checked_epoch: u64,
}

struct FailedEntry {
    stamp: Option<FileStamp>,
    checked_epoch: u64,
}

/// Shared bounded LRU store backing every active game artwork view on the UI thread.
pub(super) struct SharedArtworkStore {
    active_views: usize,
    max_entries: usize,
    max_bytes: usize,
    total_bytes: usize,
    epoch: u64,
    entries: HashMap<RoundedCacheKey, StoreEntry>,
    lru_order: VecDeque<RoundedCacheKey>,
    failed: HashMap<RoundedCacheKey, FailedEntry>,
    /// Token of the only result allowed to land for each key.
    pending: HashMap<RoundedCacheKey, u64>,
    queue: Arc<Mutex<WorkerQueue>>,
    loader: ArtworkLoader,
    manual: bool,
}

impl std::fmt::Debug for SharedArtworkStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedArtworkStore")
            .field("active_views", &self.active_views)
            .field("entries", &self.entries.len())
            .field("total_bytes", &self.total_bytes)
            .field("pending", &self.pending.len())
            .finish()
    }
}

thread_local! {
    static SHARED_ARTWORK: RefCell<Option<Rc<RefCell<SharedArtworkStore>>>> =
        const { RefCell::new(None) };
}

impl SharedArtworkStore {
    pub(super) fn shared(prepare: PrepareCoverFn) -> Rc<RefCell<Self>> {
        SHARED_ARTWORK.with(|slot| {
            slot.borrow_mut()
                .get_or_insert_with(|| {
                    let loader = ArtworkLoader {
                        stamp: Arc::new(file_stamp),
                        decode: Arc::new(|p, w, h| WicBitmapDecoder.decode_scaled(p, w, h)),
                        prepare,
                    };
                    Rc::new(RefCell::new(Self::new(
                        DEFAULT_MAX_CACHE_ENTRIES,
                        DEFAULT_MAX_CACHE_BYTES,
                        loader,
                    )))
                })
                .clone()
        })
    }

    fn new(max_entries: usize, max_bytes: usize, loader: ArtworkLoader) -> Self {
        Self {
            active_views: 0,
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1),
            total_bytes: 0,
            epoch: 0,
            entries: HashMap::new(),
            lru_order: VecDeque::new(),
            failed: HashMap::new(),
            pending: HashMap::new(),
            queue: Arc::default(),
            loader,
            manual: false,
        }
    }

    pub(super) fn attach(&mut self) {
        if self.active_views > 0 {
            self.revalidate();
        }
        self.active_views += 1;
    }

    /// Releases every bitmap and abandons in-flight work once no view is active.
    pub(super) fn detach(&mut self) {
        self.active_views = self.active_views.saturating_sub(1);
        if self.active_views == 0 {
            self.clear();
        }
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.lru_order.clear();
        self.failed.clear();
        self.pending.clear();
        self.total_bytes = 0;
        let old = std::mem::take(&mut self.queue);
        let mut q = lock_queue(&old);
        q.closed = true;
        q.jobs.clear();
        q.done.clear();
    }

    pub(super) fn invalidate_path(&mut self, path: &str) {
        let lower = path.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return;
        }
        let mut freed = 0usize;
        self.entries.retain(|k, e| {
            let keep = k.path_lower != lower;
            if !keep {
                freed += e.bitmap.pixels_pbgra.len();
            }
            keep
        });
        self.total_bytes = self.total_bytes.saturating_sub(freed);
        self.lru_order.retain(|k| k.path_lower != lower);
        self.failed.retain(|k, _| k.path_lower != lower);
        self.pending.retain(|k, _| k.path_lower != lower);
        let mut q = lock_queue(&self.queue);
        q.jobs.retain(|j| j.key.path_lower != lower);
        q.done.retain(|r| r.key.path_lower != lower);
    }

    /// Marks cached artwork for an off-thread file change check on its next draw.
    pub(super) fn revalidate(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// Applies finished background results whose token is still current.
    pub(super) fn poll(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let done = std::mem::take(&mut lock_queue(&self.queue).done);
        for result in done {
            if self.pending.get(&result.key) != Some(&result.token) {
                continue;
            }
            self.pending.remove(&result.key);
            match result.outcome {
                ArtworkOutcome::Unchanged => {
                    if let Some(e) = self.entries.get_mut(&result.key) {
                        e.checked_epoch = result.epoch;
                    }
                    if let Some(f) = self.failed.get_mut(&result.key) {
                        f.checked_epoch = result.epoch;
                    }
                }
                ArtworkOutcome::Failed(stamp) => {
                    self.remove_entry(&result.key);
                    self.record_failure(result.key, stamp, result.epoch);
                }
                ArtworkOutcome::Ready(pixels_pbgra, stamp) => {
                    self.remove_entry(&result.key);
                    self.failed.remove(&result.key);
                    let byte_len = pixels_pbgra.len();
                    if byte_len > self.max_bytes {
                        self.record_failure(result.key, Some(stamp), result.epoch);
                        continue;
                    }
                    while self.entries.len() >= self.max_entries
                        || self.total_bytes.saturating_add(byte_len) > self.max_bytes
                    {
                        let Some(oldest) = self.lru_order.pop_front() else {
                            break;
                        };
                        if let Some(evicted) = self.entries.remove(&oldest) {
                            self.total_bytes = self
                                .total_bytes
                                .saturating_sub(evicted.bitmap.pixels_pbgra.len());
                        }
                    }
                    let bitmap = Arc::new(SharedArtworkBitmap {
                        serial: result.token,
                        width_px: result.key.target_w_px,
                        height_px: result.key.target_h_px,
                        pixels_pbgra,
                    });
                    self.total_bytes += byte_len;
                    self.lru_order.push_back(result.key.clone());
                    self.entries.insert(
                        result.key,
                        StoreEntry {
                            bitmap,
                            stamp,
                            checked_epoch: result.epoch,
                        },
                    );
                }
            }
        }
    }

    fn remove_entry(&mut self, key: &RoundedCacheKey) {
        if let Some(e) = self.entries.remove(key) {
            self.total_bytes = self.total_bytes.saturating_sub(e.bitmap.pixels_pbgra.len());
            self.lru_order.retain(|k| k != key);
        }
    }

    fn record_failure(&mut self, key: RoundedCacheKey, stamp: Option<FileStamp>, epoch: u64) {
        if self.failed.len() >= self.max_entries && !self.failed.contains_key(&key) {
            self.failed.clear();
        }
        self.failed.insert(
            key,
            FailedEntry {
                stamp,
                checked_epoch: epoch,
            },
        );
    }

    /// Returns a cached bitmap immediately, queueing a background load or
    /// revalidation when needed. The flag reports whether work is outstanding.
    pub(super) fn lookup(
        &mut self,
        key: &RoundedCacheKey,
        path: &str,
        radius_px: f32,
    ) -> (Option<Arc<SharedArtworkBitmap>>, bool) {
        self.poll();
        let bytes = (key.target_w_px as usize)
            .saturating_mul(key.target_h_px as usize)
            .saturating_mul(4);
        if bytes > self.max_bytes {
            return (None, false);
        }
        let (bitmap, known) = if let Some(entry) = self.entries.get(key) {
            let bitmap = entry.bitmap.clone();
            let known = (entry.checked_epoch != self.epoch).then_some(Some(entry.stamp));
            if let Some(pos) = self.lru_order.iter().position(|k| k == key)
                && let Some(k) = self.lru_order.remove(pos)
            {
                self.lru_order.push_back(k);
            }
            (Some(bitmap), known)
        } else if let Some(failed) = self.failed.get(key) {
            (
                None,
                (failed.checked_epoch != self.epoch).then_some(failed.stamp),
            )
        } else {
            return (None, self.enqueue(key, path, radius_px, None));
        };
        let busy = match known {
            Some(stamp) => self.enqueue(key, path, radius_px, Some(stamp)),
            None => self.pending.contains_key(key),
        };
        (bitmap, busy)
    }

    fn enqueue(
        &mut self,
        key: &RoundedCacheKey,
        path: &str,
        radius_px: f32,
        known: Option<Option<FileStamp>>,
    ) -> bool {
        if self.pending.contains_key(key) {
            return true;
        }
        if self.pending.len() >= self.max_entries {
            // Queue is saturated; avoid inserting an unqueued key into `waiting`
            // (which would spin `poll()` every 33 ms). Completing pending jobs will repaint.
            return false;
        }
        let token = next_serial();
        self.pending.insert(key.clone(), token);
        let job = ArtworkJob {
            key: key.clone(),
            path: path.to_owned(),
            radius_px,
            token,
            epoch: self.epoch,
            known,
        };
        let mut q = lock_queue(&self.queue);
        q.jobs.push_back(job);
        if q.running || self.manual {
            return true;
        }
        q.running = true;
        drop(q);
        let queue = self.queue.clone();
        let loader = self.loader.clone();
        let spawned = std::thread::Builder::new()
            .name("preysense-artwork".into())
            .spawn(move || {
                let _com = ComApartmentGuard::enter();
                drain_worker(&queue, &loader);
            });
        if spawned.is_err() {
            drain_worker(&self.queue, &self.loader);
        }
        true
    }

    pub(super) fn is_pending(&self, key: &RoundedCacheKey) -> bool {
        self.pending.contains_key(key)
    }
}

/// Per-view handle onto the shared artwork store.
#[derive(Debug)]
pub(super) struct ArtworkViewHandle {
    active: bool,
    store: Rc<RefCell<SharedArtworkStore>>,
    current: Option<Arc<SharedArtworkBitmap>>,
    waiting: HashSet<RoundedCacheKey>,
}

impl ArtworkViewHandle {
    pub(super) fn new(store: Rc<RefCell<SharedArtworkStore>>) -> Self {
        Self {
            active: false,
            store,
            current: None,
            waiting: HashSet::new(),
        }
    }

    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    pub(super) fn set_active(&mut self, active: bool) {
        if self.active == active {
            return;
        }
        self.active = active;
        if active {
            self.store.borrow_mut().attach();
        } else {
            self.current = None;
            self.waiting.clear();
            self.store.borrow_mut().detach();
        }
    }

    pub(super) fn invalidate_path(&mut self, path: &str) {
        self.current = None;
        self.store.borrow_mut().invalidate_path(path);
    }

    pub(super) fn clear(&mut self) {
        self.current = None;
        self.store.borrow_mut().clear();
    }

    pub(super) fn revalidate(&mut self) {
        if self.active {
            self.store.borrow_mut().revalidate();
        }
    }

    pub(super) fn get(
        &mut self,
        key: RoundedCacheKey,
        path: &str,
        radius_px: f32,
    ) -> Option<&SharedArtworkBitmap> {
        if !self.active {
            return None;
        }
        let (bitmap, busy) = self.store.borrow_mut().lookup(&key, path, radius_px);
        if busy {
            self.waiting.insert(key);
        } else if !self.waiting.is_empty() {
            self.waiting.remove(&key);
        }
        self.current = bitmap;
        self.current.as_deref()
    }

    /// Returns `true` when artwork this view waited for has settled.
    pub(super) fn poll(&mut self) -> bool {
        if self.waiting.is_empty() {
            return false;
        }
        let mut store = self.store.borrow_mut();
        store.poll();
        let before = self.waiting.len();
        self.waiting.retain(|k| store.is_pending(k));
        self.waiting.len() != before
    }

    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        (!self.waiting.is_empty()).then(|| now + DECODE_POLL_INTERVAL)
    }
}

impl Drop for ArtworkViewHandle {
    fn drop(&mut self) {
        self.set_active(false);
    }
}

pub(super) fn earliest_deadline(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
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

    struct FakeFiles {
        version: AtomicU64,
        decodes: AtomicU64,
    }

    fn fake_store(max_entries: usize) -> (Rc<RefCell<SharedArtworkStore>>, Arc<FakeFiles>) {
        let files = Arc::new(FakeFiles {
            version: AtomicU64::new(1),
            decodes: AtomicU64::new(0),
        });
        let (s, d) = (files.clone(), files.clone());
        let loader = ArtworkLoader {
            stamp: Arc::new(move |_| {
                let len = s.version.load(Ordering::SeqCst);
                (len > 0).then_some(FileStamp {
                    len,
                    modified: None,
                })
            }),
            decode: Arc::new(move |_, w, h| {
                d.decodes.fetch_add(1, Ordering::SeqCst);
                let v = d.version.load(Ordering::SeqCst) as u8;
                Some(DecodedPortraitBitmap {
                    width_px: w,
                    height_px: h,
                    pixels_pbgra: vec![v; (w * h * 4) as usize],
                })
            }),
            prepare: |src, _, _, _, _| Some(src.pixels_pbgra.clone()),
        };
        let mut store = SharedArtworkStore::new(max_entries, 1024 * 1024, loader);
        store.manual = true;
        (Rc::new(RefCell::new(store)), files)
    }

    fn run_jobs(store: &Rc<RefCell<SharedArtworkStore>>) {
        let store = store.borrow();
        drain_worker(&store.queue, &store.loader);
    }

    fn key(path: &str) -> RoundedCacheKey {
        RoundedCacheKey {
            path_lower: path.to_owned(),
            target_w_px: 4,
            target_h_px: 6,
            radius_x10: 10,
            title_gradient: true,
        }
    }

    fn view(store: &Rc<RefCell<SharedArtworkStore>>) -> ArtworkViewHandle {
        let mut v = ArtworkViewHandle::new(store.clone());
        v.set_active(true);
        v
    }

    #[test]
    fn shared_store_decodes_once_off_the_render_path_and_releases_when_idle() {
        let (store, files) = fake_store(4);
        let mut idle = ArtworkViewHandle::new(store.clone());
        assert!(idle.get(key("a"), "a", 1.0).is_none());
        assert!(store.borrow().pending.is_empty());

        let mut a = view(&store);
        let mut b = view(&store);
        assert!(a.get(key("a"), "a", 1.0).is_none());
        assert!(b.get(key("a"), "a", 1.0).is_none());
        assert_eq!(files.decodes.load(Ordering::SeqCst), 0);
        assert_eq!(store.borrow().pending.len(), 1);
        assert!(a.next_deadline(Instant::now()).is_some());
        assert!(!a.poll());

        run_jobs(&store);
        assert!(a.poll());
        assert!(b.poll());
        assert!(a.next_deadline(Instant::now()).is_none());
        let first = a.get(key("a"), "a", 1.0).unwrap().serial;
        assert_eq!(b.get(key("a"), "a", 1.0).unwrap().serial, first);
        assert_eq!(files.decodes.load(Ordering::SeqCst), 1);

        a.set_active(false);
        assert_eq!(store.borrow().entries.len(), 1);
        drop(b);
        assert!(store.borrow().entries.is_empty());
        assert_eq!(store.borrow().total_bytes, 0);
    }

    #[test]
    fn invalidation_discards_in_flight_results_and_revalidation_detects_changes() {
        let (store, files) = fake_store(4);
        let mut v = view(&store);
        assert!(v.get(key("a"), "a", 1.0).is_none());
        // Simulate a decode already running on the worker when the path is replaced.
        let (queue, loader) = {
            let s = store.borrow();
            (s.queue.clone(), s.loader.clone())
        };
        let job = lock_queue(&queue).jobs.pop_front().unwrap();
        let stale = loader.run(job);
        v.invalidate_path("A");
        files.version.store(2, Ordering::SeqCst);
        assert!(v.get(key("a"), "a", 1.0).is_none());
        lock_queue(&queue).done.push(stale);
        assert!(v.get(key("a"), "a", 1.0).is_none());
        run_jobs(&store);
        let bmp = v.get(key("a"), "a", 1.0).unwrap();
        assert_eq!(bmp.pixels_pbgra[0], 2);
        let serial = bmp.serial;

        // Unchanged files keep their bitmap without decoding again.
        let before = files.decodes.load(Ordering::SeqCst);
        v.revalidate();
        assert_eq!(v.get(key("a"), "a", 1.0).unwrap().serial, serial);
        run_jobs(&store);
        assert_eq!(v.get(key("a"), "a", 1.0).unwrap().serial, serial);
        assert_eq!(files.decodes.load(Ordering::SeqCst), before);

        // A changed file stays visible while the replacement loads.
        files.version.store(3, Ordering::SeqCst);
        v.revalidate();
        assert_eq!(v.get(key("a"), "a", 1.0).unwrap().serial, serial);
        run_jobs(&store);
        let bmp = v.get(key("a"), "a", 1.0).unwrap();
        assert_eq!(bmp.pixels_pbgra[0], 3);
        assert_ne!(bmp.serial, serial);
    }

    #[test]
    fn shared_store_bounds_entries_and_retries_missing_files_on_refresh() {
        let (store, files) = fake_store(2);
        let mut v = view(&store);
        for p in ["a", "b", "c"] {
            v.get(key(p), p, 1.0);
            run_jobs(&store);
            assert!(v.get(key(p), p, 1.0).is_some());
        }
        assert_eq!(store.borrow().entries.len(), 2);
        assert!(!store.borrow().entries.contains_key(&key("a")));

        files.version.store(0, Ordering::SeqCst);
        assert!(v.get(key("m"), "m", 1.0).is_none());
        run_jobs(&store);
        assert!(v.get(key("m"), "m", 1.0).is_none());
        assert!(store.borrow().pending.is_empty());
        files.version.store(1, Ordering::SeqCst);
        v.revalidate();
        assert!(v.get(key("m"), "m", 1.0).is_none());
        run_jobs(&store);
        assert!(v.get(key("m"), "m", 1.0).is_some());
    }
}
