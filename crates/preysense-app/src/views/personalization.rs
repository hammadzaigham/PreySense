//! `Personalization.Window` native view (`Width=460`, `SizeToContent="Height"`, `ShowInTaskbar=true`)
//! matching `PersonalizationWindow.xaml` and Worker E2 requirements:
//! - Language selector (all 7 autonyms).
//! - Temperature unit toggle (°C / °F).
//! - All built-in themes plus `Custom`.
//! - Window Backdrop selector (Acrylic / Mica / Mica Alt) and Accent Color control shown only for `Glass`,
//!   with Windows 11 22H2+ availability fallback note.
//! - Inline animated `CustomThemeView` editor revealed below the theme selector only when `Custom` is selected.
//! - Collapsible Boot section with custom boot logo WIC first-frame preview.

use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use preysense_config::themes::{
    ApplicationPalette, DEFAULT_APPLICATION_THEME, application_palette, is_rgb_hex,
};
use preysense_contracts::{ApplicationTheme, RuntimeCapabilityState, TemperatureUnit};
use preysense_i18n::StringKey;
use preysense_platform::windows::Win32::Foundation::GENERIC_ACCESS_RIGHTS;
use preysense_platform::windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapDecoder, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeHighQualityCubic,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use preysense_platform::windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use preysense_platform::windows_core::HSTRING;
use preysense_ui::controls::{
    Button, ButtonVariant, DropdownPopup, DropdownPopupState, InteractionState, RectangularSwitch,
    ScrollViewState, SettingDropdownRow, SettingSwitchRow, TextBox, ThemedIcon, Tooltip,
    TooltipMotionState,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::motion::{MotionEngine, animations_allowed_for};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{BUILTIN_THEMES, RadiiTokens, Rgba, SpacingTokens, TypographyTokens};
use preysense_ui::window::{BackdropMode, MouseButton};

use crate::automation_ids::personalization as ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, all_locale_autonyms,
    draw_color_swatch, draw_scrollbar_if_needed, draw_section_header, draw_title_bar,
    draw_wrapped_text, title_bar_close_record, vk,
};
use super::custom_theme::{CustomThemeView, EmbeddedCustomThemeLayout};

/// All built-in themes plus `Custom`.
pub const PERSONALIZATION_THEME_CHOICES: [ApplicationTheme; BUILTIN_THEMES.len() + 1] = {
    let mut arr = [ApplicationTheme::Graphite; BUILTIN_THEMES.len() + 1];
    let mut i = 0;
    while i < BUILTIN_THEMES.len() {
        arr[i] = BUILTIN_THEMES[i];
        i += 1;
    }
    arr[BUILTIN_THEMES.len()] = ApplicationTheme::Custom;
    arr
};

pub const fn theme_label_key(theme: ApplicationTheme) -> StringKey {
    match theme {
        ApplicationTheme::Dark => StringKey::Dark,
        ApplicationTheme::Light => StringKey::Light,
        ApplicationTheme::Glass => StringKey::Glass,
        ApplicationTheme::Charcoal => StringKey::Charcoal,
        ApplicationTheme::Graphite => StringKey::Graphite,
        ApplicationTheme::Midnight => StringKey::Midnight,
        ApplicationTheme::Predator => StringKey::Predator,
        ApplicationTheme::Nord => StringKey::Nord,
        ApplicationTheme::Mocha => StringKey::Mocha,
        ApplicationTheme::Dusk => StringKey::Dusk,
        ApplicationTheme::Obsidian => StringKey::Obsidian,
        ApplicationTheme::Ember => StringKey::Ember,
        ApplicationTheme::Forest => StringKey::Forest,
        ApplicationTheme::Paper => StringKey::Paper,
        ApplicationTheme::Custom => StringKey::Custom,
    }
}

pub const fn theme_display_name(theme: ApplicationTheme) -> &'static str {
    match theme {
        ApplicationTheme::Dark => "Dark",
        ApplicationTheme::Light => "Light",
        ApplicationTheme::Glass => "Glass",
        ApplicationTheme::Charcoal => "Charcoal",
        ApplicationTheme::Graphite => "Graphite",
        ApplicationTheme::Midnight => "Midnight",
        ApplicationTheme::Predator => "Predator",
        ApplicationTheme::Nord => "Nord",
        ApplicationTheme::Mocha => "Mocha",
        ApplicationTheme::Dusk => "Dusk",
        ApplicationTheme::Obsidian => "Obsidian",
        ApplicationTheme::Ember => "Ember",
        ApplicationTheme::Forest => "Forest",
        ApplicationTheme::Paper => "Paper",
        ApplicationTheme::Custom => "Custom",
    }
}

pub const DEFAULT_GLASS_ACCENT_HEX: &str = "#00AEC7";

#[derive(Debug, Clone)]
pub struct PersonalizationSnapshot {
    pub theme: ApplicationTheme,
    pub custom_palette: Option<ApplicationPalette>,
    pub temperature_unit: TemperatureUnit,
    pub backdrop_mode: BackdropMode,
    pub glass_accent_hex: String,
    pub glass_supported: bool,
    /// Retained for snapshot compatibility; animations always follow Windows `SPI_GETCLIENTAREAANIMATION`.
    pub reduced_motion: bool,
    /// Authoritative firmware readback state (NOT persisted in `preysense.json`).
    pub boot_animation_enabled: Option<bool>,
    pub boot_animation_capability: RuntimeCapabilityState,
    /// Verified SMBIOS Type 172 (0x0D == 1) + ESP `\EFI\OEM` capability.
    pub boot_logo_capability: RuntimeCapabilityState,
    /// Active custom logo format label (`"GIF"` / `"JPG"`), if present on ESP.
    pub boot_logo_format: Option<String>,
    /// Full path to the active custom boot logo file (`AcerLogo.gif` / `AcerLogo.jpg`) for preview decode.
    pub boot_logo_path: Option<PathBuf>,
    /// Concise status badge (e.g. `"Restart to apply"` or short validation error).
    pub boot_logo_status: Option<String>,
    /// Maximum allowed boot logo dimensions `(width, height)` (`0.4 * screen.{width,height}`).
    pub boot_logo_max_dimensions: Option<(u32, u32)>,
}

impl Default for PersonalizationSnapshot {
    fn default() -> Self {
        Self {
            theme: ApplicationTheme::Graphite,
            custom_palette: None,
            temperature_unit: TemperatureUnit::Celsius,
            backdrop_mode: BackdropMode::GlassAcrylic,
            glass_accent_hex: DEFAULT_GLASS_ACCENT_HEX.to_string(),
            glass_supported: true,
            reduced_motion: false,
            boot_animation_enabled: None,
            boot_animation_capability: RuntimeCapabilityState::Unavailable,
            boot_logo_capability: RuntimeCapabilityState::Unavailable,
            boot_logo_format: None,
            boot_logo_path: None,
            boot_logo_status: None,
            boot_logo_max_dimensions: None,
        }
    }
}

#[derive(Debug)]
struct PersonalizationLayout {
    scroll_viewport: DipRect,
    content_height: f32,
    main_card: DipRect,
    language_row: DipRect,
    temp_unit_row: DipRect,
    theme_row: DipRect,
    backdrop_row: Option<DipRect>,
    accent_row: Option<DipRect>,
    accent_swatch_rect: Option<DipRect>,
    accent_box_rect: Option<DipRect>,
    accent_reset_rect: Option<DipRect>,
    backdrop_note_rect: Option<DipRect>,
    custom_theme_clip: Option<DipRect>,
    custom_theme_layout: Option<EmbeddedCustomThemeLayout>,
    boot_card: DipRect,
    boot_header: DipRect,
    boot_toggle_row: DipRect,
    boot_logo_preview_rect: DipRect,
    boot_logo_text_rect: DipRect,
    boot_logo_info_rect: DipRect,
    boot_logo_status_rect: DipRect,
    boot_logo_browse_btn: DipRect,
    boot_logo_restore_btn: DipRect,
}

const PERS_POPUP_NODE_BASE: u64 = 0x2200;
const PERS_POPUP_LANGUAGE: usize = 0;
const PERS_POPUP_THEME: usize = 1;
const PERS_POPUP_BACKDROP: usize = 2;
const PERS_CUSTOM_THEME_NODE_ID: u64 = 0x2240;
const PERS_BOOT_SWITCH_NODE_ID: u64 = 0x2252;
const PERS_BOOT_BROWSE_NODE_ID: u64 = 0x2253;
const PERS_BOOT_RESTORE_NODE_ID: u64 = 0x2254;
const PERS_BOOT_TOOLTIP_NODE_ID: u64 = 0x2255;

const BOOT_HEADER_H: f32 = 24.0;
const BOOT_BODY_TOP_GAP: f32 = 8.0;
const BOOT_ROW_H: f32 = 34.0;
const BOOT_ROW_GAP: f32 = 6.0;
const BOOT_PREVIEW_W: f32 = 152.0;
const BOOT_PREVIEW_H: f32 = 86.0;
const BOOT_PREVIEW_INSET_DIP: f32 = 4.0;
const BOOT_BODY_H: f32 = BOOT_ROW_H + BOOT_ROW_GAP + BOOT_PREVIEW_H;

const BOOT_LOGO_CACHE_KEY_TAG: u64 = 0xB007_1060_0000_0000;
const MAX_BOOT_LOGO_BITMAP_BYTES: usize = 4 * 1024 * 1024;
const GENERIC_READ_ACCESS: u32 = 0x8000_0000;
const BOOT_LOGO_POLL_INTERVAL: Duration = Duration::from_millis(16);

#[derive(Debug, Clone, PartialEq, Eq)]
struct BootLogoFileStamp {
    path: PathBuf,
    file_len: u64,
    mtime: Option<SystemTime>,
    target_w_px: u32,
    target_h_px: u32,
}

#[derive(Debug, Clone)]
struct DecodedRawBitmap {
    width_px: u32,
    height_px: u32,
    pixels_pbgra: Vec<u8>,
}

#[derive(Debug, Clone)]
struct DecodedBootLogoBitmap {
    cache_key: u64,
    width_px: u32,
    height_px: u32,
    pixels_pbgra: Vec<u8>,
}

#[derive(Debug)]
enum BootLogoDecodeSlot {
    Empty,
    Decoding {
        stamp: BootLogoFileStamp,
        generation: u64,
        result: Arc<Mutex<Option<Option<DecodedRawBitmap>>>>,
    },
    Ready {
        stamp: BootLogoFileStamp,
        bitmap: DecodedBootLogoBitmap,
    },
    Failed {
        stamp: BootLogoFileStamp,
    },
}

#[derive(Debug)]
struct BootLogoPreviewCache {
    next_generation: u64,
    slot: BootLogoDecodeSlot,
}

impl Default for BootLogoPreviewCache {
    fn default() -> Self {
        Self {
            next_generation: 1,
            slot: BootLogoDecodeSlot::Empty,
        }
    }
}

impl BootLogoPreviewCache {
    fn clear_pixels(&mut self) {
        self.slot = BootLogoDecodeSlot::Empty;
    }

    fn is_decoding(&self) -> bool {
        matches!(self.slot, BootLogoDecodeSlot::Decoding { .. })
    }

    fn bump_generation(&mut self) -> u64 {
        let generation = self.next_generation.max(1);
        self.next_generation = generation.wrapping_add(1).max(1);
        generation
    }

    fn poll_completed(&mut self) -> bool {
        let outcome = match &self.slot {
            BootLogoDecodeSlot::Decoding { result, .. } => {
                let Ok(mut guard) = result.try_lock() else {
                    return false;
                };
                guard.take()
            }
            _ => return false,
        };
        let Some(decoded_opt) = outcome else {
            return false;
        };
        let old = std::mem::replace(&mut self.slot, BootLogoDecodeSlot::Empty);
        if let BootLogoDecodeSlot::Decoding {
            stamp, generation, ..
        } = old
        {
            self.slot = match decoded_opt {
                Some(raw) => BootLogoDecodeSlot::Ready {
                    stamp,
                    bitmap: DecodedBootLogoBitmap {
                        cache_key: BOOT_LOGO_CACHE_KEY_TAG | generation,
                        width_px: raw.width_px,
                        height_px: raw.height_px,
                        pixels_pbgra: raw.pixels_pbgra,
                    },
                },
                None => BootLogoDecodeSlot::Failed { stamp },
            };
        }
        true
    }

    fn current_bitmap(&self) -> Option<DecodedBootLogoBitmap> {
        match &self.slot {
            BootLogoDecodeSlot::Ready { bitmap, .. } => Some(bitmap.clone()),
            _ => None,
        }
    }

    fn ensure_requested(&mut self, path: Option<&Path>, target_w_px: u32, target_h_px: u32) {
        let _ = self.poll_completed();
        let Some(path) = path.filter(|p| !p.as_os_str().is_empty()) else {
            self.clear_pixels();
            return;
        };
        let target_w_px = target_w_px.max(1);
        let target_h_px = target_h_px.max(1);
        let stamp = match std::fs::metadata(path) {
            Ok(meta) if meta.is_file() => BootLogoFileStamp {
                path: path.to_path_buf(),
                file_len: meta.len(),
                mtime: meta.modified().ok(),
                target_w_px,
                target_h_px,
            },
            _ => {
                let missing = BootLogoFileStamp {
                    path: path.to_path_buf(),
                    file_len: 0,
                    mtime: None,
                    target_w_px,
                    target_h_px,
                };
                self.slot = BootLogoDecodeSlot::Failed { stamp: missing };
                return;
            }
        };
        let matches_current = match &self.slot {
            BootLogoDecodeSlot::Empty => false,
            BootLogoDecodeSlot::Decoding { stamp: cur, .. }
            | BootLogoDecodeSlot::Ready { stamp: cur, .. }
            | BootLogoDecodeSlot::Failed { stamp: cur } => cur == &stamp,
        };
        if matches_current {
            return;
        }
        if !is_supported_boot_logo_extension(path) {
            self.slot = BootLogoDecodeSlot::Failed { stamp };
            return;
        }
        let generation = self.bump_generation();
        let result = Arc::new(Mutex::new(None));
        let worker_result = Arc::clone(&result);
        let worker_path = stamp.path.clone();
        self.slot = BootLogoDecodeSlot::Decoding {
            stamp,
            generation,
            result,
        };
        let spawn_res = std::thread::Builder::new()
            .name("boot-logo-preview".to_owned())
            .spawn(move || {
                let decoded = decode_boot_logo_frame(&worker_path, target_w_px, target_h_px);
                if let Ok(mut guard) = worker_result.lock() {
                    *guard = Some(decoded);
                }
            });
        if spawn_res.is_err()
            && let BootLogoDecodeSlot::Decoding { stamp, .. } =
                std::mem::replace(&mut self.slot, BootLogoDecodeSlot::Empty)
        {
            self.slot = BootLogoDecodeSlot::Failed { stamp };
        }
    }
}

fn is_supported_boot_logo_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("gif")
        })
}

struct ComApartmentGuard {
    should_uninit: bool,
    _not_send_sync: PhantomData<*mut ()>,
}

impl ComApartmentGuard {
    fn enter() -> Self {
        // SAFETY: `CoInitializeEx` with null reserved pointer initializes COM on the calling thread.
        // Only `S_OK` (0) / `S_FALSE` (1) are balanced with `CoUninitialize`.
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

fn compute_uniform_fit_decode_size(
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
    let scale = (target_w_px as f64 / src_w as f64)
        .min(target_h_px as f64 / src_h as f64)
        .min(1.0);
    let w = ((src_w as f64 * scale).round() as u32).clamp(1, target_w_px);
    let h = ((src_h as f64 * scale).round() as u32).clamp(1, target_h_px);
    (w, h)
}

fn compute_uniform_fit_rect(src_w: u32, src_h: u32, bounds: DipRect) -> DipRect {
    if src_w == 0 || src_h == 0 || bounds.is_empty() {
        return DipRect::ZERO;
    }
    let scale = (bounds.width / src_w as f32).min(bounds.height / src_h as f32);
    let w = (src_w as f32 * scale).max(1.0).min(bounds.width);
    let h = (src_h as f32 * scale).max(1.0).min(bounds.height);
    DipRect::new(
        bounds.x + (bounds.width - w) * 0.5,
        bounds.y + (bounds.height - h) * 0.5,
        w,
        h,
    )
}

/// Embedded PredatorSense default boot logo (`PredatorLogo.jpeg`), used when no custom
/// logo is installed on the EFI System Partition.
const DEFAULT_BOOT_LOGO_JPEG: &[u8] = include_bytes!("../../assets/default_boot_logo.jpeg");

fn default_boot_logo_bitmap() -> Option<&'static DecodedBootLogoBitmap> {
    static CACHE: OnceLock<Option<DecodedBootLogoBitmap>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let raw = decode_boot_logo_bytes(DEFAULT_BOOT_LOGO_JPEG, 320, 180)?;
            Some(DecodedBootLogoBitmap {
                cache_key: BOOT_LOGO_CACHE_KEY_TAG,
                width_px: raw.width_px,
                height_px: raw.height_px,
                pixels_pbgra: raw.pixels_pbgra,
            })
        })
        .as_ref()
}

/// Decodes frame 0 of an in-memory JPG/JPEG/GIF boot logo using WIC into premultiplied BGRA32.
fn decode_boot_logo_bytes(
    bytes: &[u8],
    target_w_px: u32,
    target_h_px: u32,
) -> Option<DecodedRawBitmap> {
    if bytes.is_empty() {
        return None;
    }
    let target_w = target_w_px.max(1);
    let target_h = target_h_px.max(1);
    let _com = ComApartmentGuard::enter();

    // SAFETY: All COM calls use valid initialized interfaces, bounded memory slice,
    // and checked HRESULT returns.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, core::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .ok()?;
        decode_wic_decoder_frame(&factory, &decoder, target_w, target_h)
    }
}

/// Decodes frame 0 of a JPG/JPEG/GIF boot logo using WIC into premultiplied BGRA32.
fn decode_boot_logo_frame(
    path: &Path,
    target_w_px: u32,
    target_h_px: u32,
) -> Option<DecodedRawBitmap> {
    if !is_supported_boot_logo_extension(path) || !path.is_file() {
        return None;
    }
    let target_w = target_w_px.max(1);
    let target_h = target_h_px.max(1);
    let _com = ComApartmentGuard::enter();
    let wide_path = HSTRING::from(path.as_os_str());

    // SAFETY: All COM calls use valid initialized interfaces, exact stride/buffer sizes,
    // and checked HRESULT returns.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = factory
            .CreateDecoderFromFilename(
                &wide_path,
                None,
                GENERIC_ACCESS_RIGHTS(GENERIC_READ_ACCESS),
                WICDecodeMetadataCacheOnLoad,
            )
            .ok()?;
        decode_wic_decoder_frame(&factory, &decoder, target_w, target_h)
    }
}

unsafe fn decode_wic_decoder_frame(
    factory: &IWICImagingFactory,
    decoder: &IWICBitmapDecoder,
    target_w: u32,
    target_h: u32,
) -> Option<DecodedRawBitmap> {
    // SAFETY: Caller ensures COM is initialized and `factory`/`decoder` are valid WIC objects.
    unsafe {
        let frame = decoder.GetFrame(0).ok()?;
        let mut src_w = 0u32;
        let mut src_h = 0u32;
        frame.GetSize(&mut src_w, &mut src_h).ok()?;
        if src_w == 0 || src_h == 0 {
            return None;
        }
        let (out_w, out_h) = compute_uniform_fit_decode_size(src_w, src_h, target_w, target_h);

        let converter = factory.CreateFormatConverter().ok()?;
        if out_w == src_w && out_h == src_h {
            converter
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;
        } else {
            let scaler = factory.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(
                    &frame,
                    out_w,
                    out_h,
                    WICBitmapInterpolationModeHighQualityCubic,
                )
                .ok()?;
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
        }

        let mut conv_w = 0u32;
        let mut conv_h = 0u32;
        converter.GetSize(&mut conv_w, &mut conv_h).ok()?;
        if conv_w != out_w || conv_h != out_h {
            return None;
        }

        let stride = out_w.checked_mul(4)?;
        let buf_len = stride.checked_mul(out_h)? as usize;
        if buf_len == 0 || buf_len > MAX_BOOT_LOGO_BITMAP_BYTES {
            return None;
        }
        let mut pixels_pbgra = Vec::new();
        pixels_pbgra.try_reserve_exact(buf_len).ok()?;
        pixels_pbgra.resize(buf_len, 0u8);
        converter
            .CopyPixels(core::ptr::null(), stride, &mut pixels_pbgra)
            .ok()?;

        Some(DecodedRawBitmap {
            width_px: out_w,
            height_px: out_h,
            pixels_pbgra,
        })
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct BootMotionState {
    switch: InteractionState,
    switch_checked: Option<bool>,
    browse: InteractionState,
    restore: InteractionState,
}

#[derive(Debug)]
pub struct PersonalizationView {
    pub snapshot: PersonalizationSnapshot,
    custom_theme: CustomThemeView,
    glass_accent_box: TextBox,
    dragging_glass_accent: bool,
    boot_logo_info_hovered: bool,
    tooltip_motion: TooltipMotionState,
    boot_motion: BootMotionState,
    boot_logo_cache: Mutex<BootLogoPreviewCache>,
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
    popup: DropdownPopupState,
    motion: MotionEngine,
}

impl Default for PersonalizationView {
    fn default() -> Self {
        Self::new(PersonalizationSnapshot::default())
    }
}

impl PersonalizationView {
    pub fn new(snapshot: PersonalizationSnapshot) -> Self {
        let initial_palette = snapshot
            .custom_palette
            .clone()
            .unwrap_or_else(|| application_palette(DEFAULT_APPLICATION_THEME, None));
        let mut glass_accent_box = TextBox::new(DEFAULT_GLASS_ACCENT_HEX);
        let init_hex = if is_rgb_hex(snapshot.glass_accent_hex.trim()) {
            snapshot.glass_accent_hex.trim().to_ascii_uppercase()
        } else {
            DEFAULT_GLASS_ACCENT_HEX.to_string()
        };
        glass_accent_box.set_text(init_hex);
        glass_accent_box.automation_id = "Personalization.GlassAccentHex".to_string();
        Self {
            snapshot,
            custom_theme: CustomThemeView::new(initial_palette),
            glass_accent_box,
            dragging_glass_accent: false,
            boot_logo_info_hovered: false,
            tooltip_motion: TooltipMotionState::new(PERS_BOOT_TOOLTIP_NODE_ID),
            boot_motion: BootMotionState::default(),
            boot_logo_cache: Mutex::new(BootLogoPreviewCache::default()),
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
            popup: DropdownPopupState::default(),
            motion: MotionEngine::default(),
        }
    }

    pub fn sync_glass_accent_from_snapshot(&mut self) {
        if self.glass_accent_box.focused {
            return;
        }
        let hex = if is_rgb_hex(self.snapshot.glass_accent_hex.trim()) {
            self.snapshot.glass_accent_hex.trim().to_ascii_uppercase()
        } else {
            DEFAULT_GLASS_ACCENT_HEX.to_string()
        };
        self.glass_accent_box.set_text(hex);
    }

    fn ensure_boot_logo_decoded(&self, ctx: &ViewContext) {
        let target_w_px = ctx
            .dpi
            .dip_to_px_x((BOOT_PREVIEW_W - BOOT_PREVIEW_INSET_DIP * 2.0).max(1.0))
            .max(1) as u32;
        let target_h_px = ctx
            .dpi
            .dip_to_px_y((BOOT_PREVIEW_H - BOOT_PREVIEW_INSET_DIP * 2.0).max(1.0))
            .max(1) as u32;
        if let Ok(mut cache) = self.boot_logo_cache.lock() {
            cache.ensure_requested(
                self.snapshot.boot_logo_path.as_deref(),
                target_w_px,
                target_h_px,
            );
        }
    }

    fn sync_motion_allowed(&mut self, ctx: &ViewContext) {
        self.motion
            .set_animations_allowed(animations_allowed_for(ctx.reduced_motion));
    }

    fn compute_popup(
        &self,
        key: usize,
        l: &PersonalizationLayout,
        win_size: DipSize,
        ctx: &ViewContext,
        scroll_y: f32,
    ) -> (DropdownPopup, Vec<String>, usize) {
        let combo = |row: DipRect, min_w: f32| {
            let w = min_w.max(110.0).min((row.width * 0.55).max(110.0));
            DipRect::new(
                row.right() - w,
                row.center_y() - SpacingTokens::DROPDOWN_HEIGHT * 0.5,
                w,
                SpacingTokens::DROPDOWN_HEIGHT,
            )
        };
        let (anchor, min_w, items, sel) = match key {
            PERS_POPUP_LANGUAGE => (
                combo(l.language_row, 155.0),
                155.0,
                all_locale_autonyms(),
                ctx.locale.index(),
            ),
            PERS_POPUP_THEME => (
                combo(l.theme_row, 150.0),
                150.0,
                PERSONALIZATION_THEME_CHOICES
                    .iter()
                    .map(|&t| ctx.tr(theme_label_key(t)).to_string())
                    .collect(),
                Self::theme_index(self.snapshot.theme),
            ),
            _ => (
                combo(l.backdrop_row.unwrap_or(l.theme_row), 150.0),
                150.0,
                Self::backdrop_items(ctx),
                Self::backdrop_index(self.snapshot.backdrop_mode),
            ),
        };
        let popup = DropdownPopup::compute(
            anchor,
            DipRect::new(0.0, 0.0, win_size.width, win_size.height),
            SpacingTokens::TITLE_BAR_HEIGHT,
            min_w,
            items.len(),
            scroll_y,
        );
        (popup, items, sel)
    }

    const BACKDROPS: [(BackdropMode, StringKey); 3] = [
        (
            BackdropMode::GlassAcrylic,
            StringKey::Personalization_Backdrop_Acrylic,
        ),
        (BackdropMode::Mica, StringKey::Personalization_Backdrop_Mica),
        (
            BackdropMode::MicaAlt,
            StringKey::Personalization_Backdrop_MicaAlt,
        ),
    ];

    fn backdrop_items(ctx: &ViewContext) -> Vec<String> {
        Self::BACKDROPS
            .iter()
            .map(|&(_, key)| ctx.tr(key).to_owned())
            .collect()
    }

    fn boot_capabilities(&self) -> (bool, bool, bool) {
        let boot_avail =
            self.snapshot.boot_animation_capability == RuntimeCapabilityState::Available;
        let logo_avail = self.snapshot.boot_logo_capability == RuntimeCapabilityState::Available;
        let can_browse = logo_avail && self.snapshot.boot_animation_enabled == Some(true);
        let can_restore = logo_avail && self.snapshot.boot_logo_format.is_some();
        (boot_avail, can_browse, can_restore)
    }

    fn sync_boot_motion(&mut self, ctx: &ViewContext, now: Instant) {
        let (boot_avail, can_browse, can_restore) = self.boot_capabilities();
        let next_switch = self.state_for("Personalization.BootAnimationAndSound", boot_avail);
        let next_checked = self.snapshot.boot_animation_enabled.unwrap_or(false);
        let prev_checked = self.boot_motion.switch_checked.unwrap_or(next_checked);
        if self.boot_motion.switch != next_switch || prev_checked != next_checked {
            let row = SettingSwitchRow {
                title: ctx.tr(StringKey::Personalization_Boot_Animation_Sound).to_string(),
                icon_key: None,
                warning_tooltip: None,
                switch: RectangularSwitch {
                    checked: next_checked,
                    on_text: None,
                    off_text: None,
                    state: next_switch,
                    automation_id: "Personalization.BootAnimationAndSound".to_string(),
                },
            };
            row.animate_interaction(
                &mut self.motion,
                PERS_BOOT_SWITCH_NODE_ID,
                prev_checked,
                self.boot_motion.switch,
                &ctx.theme,
                now,
            );
            self.boot_motion.switch = next_switch;
        }
        self.boot_motion.switch_checked = Some(next_checked);

        let next_browse = self.state_for("Personalization.BootLogoBrowse", can_browse);
        if self.boot_motion.browse != next_browse {
            let mut btn = Button::new(ctx.tr(StringKey::Browse), ButtonVariant::Standard);
            btn.state = next_browse;
            btn.animate_interaction(
                &mut self.motion,
                PERS_BOOT_BROWSE_NODE_ID,
                self.boot_motion.browse,
                &ctx.theme,
                now,
            );
            self.boot_motion.browse = next_browse;
        }

        let next_restore = self.state_for("Personalization.BootLogoRestore", can_restore);
        if self.boot_motion.restore != next_restore {
            let mut btn = Button::new(ctx.tr(StringKey::Reset), ButtonVariant::Standard);
            btn.state = next_restore;
            btn.animate_interaction(
                &mut self.motion,
                PERS_BOOT_RESTORE_NODE_ID,
                self.boot_motion.restore,
                &ctx.theme,
                now,
            );
            self.boot_motion.restore = next_restore;
        }
    }

    fn apply_popup_selection(&mut self, key: usize, idx: usize) -> Vec<ViewAction> {
        match key {
            PERS_POPUP_LANGUAGE => preysense_i18n::Locale::ALL
                .get(idx)
                .copied()
                .map(ViewAction::SetLanguage)
                .into_iter()
                .collect(),
            PERS_POPUP_THEME => {
                let Some(&next) = PERSONALIZATION_THEME_CHOICES.get(idx) else {
                    return Vec::new();
                };
                let mut actions = Vec::new();
                let was_custom = self.snapshot.theme == ApplicationTheme::Custom;
                let is_custom = next == ApplicationTheme::Custom;
                if next == ApplicationTheme::Glass
                    && self.snapshot.glass_supported
                    && self.snapshot.backdrop_mode == BackdropMode::Solid
                {
                    self.snapshot.backdrop_mode = BackdropMode::GlassAcrylic;
                    actions.push(ViewAction::SetBackdropMode(BackdropMode::GlassAcrylic));
                }
                if self.snapshot.theme != next {
                    self.snapshot.theme = next;
                    if next != ApplicationTheme::Glass {
                        self.glass_accent_box.focused = false;
                    }
                    if !was_custom && is_custom {
                        let initial = self.snapshot.custom_palette.clone().unwrap_or_else(|| {
                            application_palette(DEFAULT_APPLICATION_THEME, None)
                        });
                        self.custom_theme.load_palette(&initial);
                    } else if was_custom && !is_custom {
                        self.custom_theme.clear_interaction_state();
                    }
                    if was_custom != is_custom {
                        self.motion.trigger_content_reveal(
                            PERS_CUSTOM_THEME_NODE_ID,
                            is_custom,
                            Instant::now(),
                        );
                    }
                    actions.push(ViewAction::SetApplicationTheme(next));
                }
                actions
            }
            PERS_POPUP_BACKDROP => {
                if self.snapshot.theme != ApplicationTheme::Glass {
                    return Vec::new();
                }
                let Some(&(next, _)) = Self::BACKDROPS.get(idx) else {
                    return Vec::new();
                };
                if self.snapshot.backdrop_mode != next {
                    self.snapshot.backdrop_mode = next;
                    vec![ViewAction::SetBackdropMode(next)]
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: enabled && self.hovered_id.as_deref() == Some(id),
            pressed: enabled && self.pressed_id.as_deref() == Some(id),
            disabled: !enabled,
            keyboard_focused: false,
        }
    }

    fn theme_index(theme: ApplicationTheme) -> usize {
        PERSONALIZATION_THEME_CHOICES
            .iter()
            .position(|&t| t == theme)
            .unwrap_or(4) // Graphite
    }

    fn backdrop_index(mode: BackdropMode) -> usize {
        Self::BACKDROPS
            .iter()
            .position(|&(m, _)| m == mode)
            .unwrap_or(0)
    }

    fn compute_layout(
        &self,
        ctx: &ViewContext,
        max_work_height_dip: f32,
    ) -> (DipSize, PersonalizationLayout) {
        let win_w = ctx.spec.width_dip as f32;
        let pad_x = 14.0_f32;
        let card_w = win_w - pad_x * 2.0;
        let cp = SpacingTokens::CARD_PADDING;
        let inner_w = card_w - cp * 2.0;
        let row_h = 34.0_f32;
        let row_gap = SpacingTokens::STANDARD_ROW_MARGIN_V;

        let show_backdrop = self.snapshot.theme == ApplicationTheme::Glass;
        let show_fallback_note = show_backdrop && !self.snapshot.glass_supported;
        let note_h = if show_fallback_note { 34.0 } else { 0.0 };

        let main_row_count = if show_backdrop { 5.0 } else { 3.0 };
        let main_h = cp * 2.0 + row_h * main_row_count + row_gap * (main_row_count - 1.0) + note_h;

        let custom_p = self
            .motion
            .reveal_progress(
                PERS_CUSTOM_THEME_NODE_ID,
                self.snapshot.theme == ApplicationTheme::Custom,
            )
            .clamp(0.0, 1.0);
        let custom_full_h = self.custom_theme.embedded_height_current();
        let custom_h = if custom_p <= 0.001 {
            0.0
        } else if custom_p >= 0.999 {
            custom_full_h
        } else {
            custom_full_h * custom_p
        };
        let mid_gap = if custom_h > 0.5 {
            SpacingTokens::MAIN_SECTION_MARGIN
        } else {
            0.0
        };

        let boot_h = cp * 2.0 + BOOT_HEADER_H + BOOT_BODY_TOP_GAP + BOOT_BODY_H;
        let content_height =
            8.0 + main_h + mid_gap + custom_h + SpacingTokens::MAIN_SECTION_MARGIN + boot_h + 12.0;

        let win_size = ctx.clamp_content_size(
            win_w,
            SpacingTokens::TITLE_BAR_HEIGHT + content_height,
            max_work_height_dip,
        );
        let scroll_viewport = DipRect::new(
            0.0,
            SpacingTokens::TITLE_BAR_HEIGHT,
            win_w,
            (win_size.height - SpacingTokens::TITLE_BAR_HEIGHT).max(0.0),
        );

        let offset = self
            .scroll
            .scroll_y
            .min((content_height - scroll_viewport.height).max(0.0));
        let oy = SpacingTokens::TITLE_BAR_HEIGHT - offset;
        let main_card = DipRect::new(pad_x, 8.0 + oy, card_w, main_h);
        let mut y = main_card.y + cp;
        let language_row = DipRect::new(main_card.x + cp, y, inner_w, row_h);
        y += row_h + row_gap;
        let temp_unit_row = DipRect::new(main_card.x + cp, y, inner_w, row_h);
        y += row_h + row_gap;
        let theme_row = DipRect::new(main_card.x + cp, y, inner_w, row_h);
        y += row_h;
        let (
            backdrop_row,
            accent_row,
            accent_swatch_rect,
            accent_box_rect,
            accent_reset_rect,
            backdrop_note_rect,
        ) = if show_backdrop {
            y += row_gap;
            let br = DipRect::new(main_card.x + cp, y, inner_w, row_h);
            y += row_h + row_gap;
            let ar = DipRect::new(main_card.x + cp, y, inner_w, row_h);
            let show_reset = !self
                .glass_accent_box
                .text()
                .trim()
                .eq_ignore_ascii_case(DEFAULT_GLASS_ACCENT_HEX);
            let reset_rect = show_reset
                .then(|| DipRect::new(ar.right() - 28.0, ar.center_y() - 14.0, 28.0, 28.0));
            let box_right = reset_rect.map_or(ar.right(), |r| r.x - 6.0);
            let box_rect = DipRect::new(box_right - 102.0, ar.center_y() - 15.0, 102.0, 30.0);
            let swatch_rect = DipRect::new(box_rect.x - 28.0, ar.center_y() - 11.0, 22.0, 22.0);
            y += row_h;
            let note = if show_fallback_note {
                let r = DipRect::new(main_card.x + cp, y + row_gap + 2.0, inner_w, 30.0);
                Some(r)
            } else {
                None
            };
            (
                Some(br),
                Some(ar),
                Some(swatch_rect),
                Some(box_rect),
                reset_rect,
                note,
            )
        } else {
            (None, None, None, None, None, None)
        };

        let custom_y = main_card.bottom() + mid_gap;
        let (custom_theme_clip, custom_theme_layout) = if custom_h > 0.5 {
            (
                Some(DipRect::new(pad_x, custom_y, card_w, custom_h)),
                Some(
                    self.custom_theme
                        .compute_embedded_layout(pad_x, custom_y, card_w),
                ),
            )
        } else {
            (None, None)
        };

        let boot_card = DipRect::new(
            pad_x,
            custom_y + custom_h + SpacingTokens::MAIN_SECTION_MARGIN,
            card_w,
            boot_h,
        );
        let boot_header = DipRect::new(boot_card.x + cp, boot_card.y + cp, inner_w, BOOT_HEADER_H);
        let boot_toggle_row = DipRect::new(
            boot_card.x + cp,
            boot_header.bottom() + BOOT_BODY_TOP_GAP,
            inner_w,
            BOOT_ROW_H,
        );
        let block_y = boot_toggle_row.bottom() + BOOT_ROW_GAP;
        let preview_w = BOOT_PREVIEW_W.min(inner_w * 0.45);
        let boot_logo_preview_rect = DipRect::new(
            boot_card.x + cp + inner_w - preview_w,
            block_y,
            preview_w,
            BOOT_PREVIEW_H,
        );
        let col_gap = 12.0_f32;
        let col_x = boot_card.x + cp;
        let col_w = (boot_logo_preview_rect.x - col_gap - col_x).max(0.0);
        let has_status =
            self.snapshot.boot_logo_status.is_some() || self.snapshot.boot_logo_format.is_some();
        let title_y = if has_status {
            block_y + 4.0
        } else {
            block_y + 12.0
        };
        let boot_logo_text_rect = DipRect::new(col_x, title_y, (col_w - 22.0).max(0.0), 20.0);
        let boot_logo_info_rect = DipRect::new(
            (col_x + col_w - 16.0).max(col_x),
            title_y,
            16.0,
            20.0,
        );
        let boot_logo_status_rect =
            DipRect::new(col_x, boot_logo_text_rect.bottom() + 2.0, col_w, 18.0);
        let btn_h = 30.0_f32;
        let btn_y = boot_logo_preview_rect.bottom() - btn_h - 2.0;
        let btn_gap = 8.0_f32;
        let btn_w = ((col_w - btn_gap) * 0.5).max(0.0);
        let boot_logo_browse_btn = DipRect::new(col_x, btn_y, btn_w, btn_h);
        let boot_logo_restore_btn =
            DipRect::new(boot_logo_browse_btn.right() + btn_gap, btn_y, btn_w, btn_h);

        (
            win_size,
            PersonalizationLayout {
                scroll_viewport,
                content_height,
                main_card,
                language_row,
                temp_unit_row,
                theme_row,
                backdrop_row,
                accent_row,
                accent_swatch_rect,
                accent_box_rect,
                accent_reset_rect,
                backdrop_note_rect,
                custom_theme_clip,
                custom_theme_layout,
                boot_card,
                boot_header,
                boot_toggle_row,
                boot_logo_preview_rect,
                boot_logo_text_rect,
                boot_logo_info_rect,
                boot_logo_status_rect,
                boot_logo_browse_btn,
                boot_logo_restore_btn,
            },
        )
    }
}

impl NativeView for PersonalizationView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Personalization
    }

    fn title(&self, ctx: &ViewContext) -> String {
        ctx.tr(StringKey::Personalization).to_string()
    }

    fn build_frame(&self, ctx: &ViewContext, max_work_height_dip: f32) -> ViewFrame {
        self.ensure_boot_logo_decoded(ctx);
        let (win_size, l) = self.compute_layout(ctx, max_work_height_dip);
        let mut frame = ViewFrame::empty(win_size, ctx.tr(StringKey::Personalization));
        frame.scroll_viewport = Some(l.scroll_viewport);
        frame.content_height = l.content_height;

        let mut id = 10u64;
        frame
            .controls
            .push(title_bar_close_record(id, frame.title_bar_rect, ctx));
        id += 1;

        frame.controls.push(ControlRecord::combo(
            id,
            ids::LANGUAGE,
            ctx.tr(StringKey::Language),
            l.language_row,
            ctx.locale.display_name(),
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::toggle(
            id,
            ids::TEMPERATURE_UNIT,
            ctx.tr(StringKey::Temperature_Unit),
            l.temp_unit_row,
            self.snapshot.temperature_unit == TemperatureUnit::Fahrenheit,
            true,
        ));
        id += 1;
        frame.controls.push(ControlRecord::combo(
            id,
            ids::THEME,
            ctx.tr(StringKey::Theme),
            l.theme_row,
            ctx.tr(theme_label_key(self.snapshot.theme)),
            true,
        ));
        id += 1;
        if let Some(backdrop_row) = l.backdrop_row {
            frame.controls.push(ControlRecord::combo(
                id,
                "Personalization.Backdrop",
                ctx.tr(StringKey::Personalization_Window_Backdrop),
                backdrop_row,
                ctx.tr(Self::BACKDROPS[Self::backdrop_index(self.snapshot.backdrop_mode)].1),
                true,
            ));
            id += 1;
        }
        if let Some(box_rect) = l.accent_box_rect {
            frame.controls.push(ControlRecord::edit(
                id,
                "Personalization.GlassAccentHex",
                ctx.tr(StringKey::Accent_Color),
                box_rect,
                self.glass_accent_box.text(),
                self.glass_accent_box.focused,
            ));
            id += 1;
        }
        if let Some(reset_rect) = l.accent_reset_rect {
            frame.controls.push(ControlRecord::button(
                id,
                "Personalization.GlassAccentReset",
                ctx.tr(StringKey::Reset),
                reset_rect,
                true,
            ));
            id += 1;
        }
        if let (Some(custom_clip), Some(custom_l)) =
            (l.custom_theme_clip, l.custom_theme_layout.as_ref())
        {
            let start = frame.controls.len();
            self.custom_theme
                .push_embedded_controls(&mut id, &mut frame.controls, custom_l, ctx);
            for ctrl in &mut frame.controls[start..] {
                ctrl.rect = ctrl.rect.intersect(custom_clip).unwrap_or(DipRect::ZERO);
                ctrl.is_offscreen |= ctrl.rect.is_empty();
            }
        }
        let (boot_avail, can_browse, can_restore) = self.boot_capabilities();
        id += 1;
        frame.controls.push(ControlRecord::toggle(
            id,
            "Personalization.BootAnimationAndSound",
            ctx.tr(StringKey::Personalization_Boot_Animation_Sound),
            l.boot_toggle_row,
            self.snapshot.boot_animation_enabled.unwrap_or(false),
            boot_avail,
        ));
        id += 1;
        let preview_name = match self.snapshot.boot_logo_format.as_deref() {
            Some(fmt) => format!("{} ({fmt})", ctx.tr(StringKey::Personalization_Boot_Logo)),
            None => ctx.tr(StringKey::Personalization_Boot_Logo).to_string(),
        };
        frame.controls.push(ControlRecord::text(
            id,
            "Personalization.BootLogoPreview",
            preview_name,
            l.boot_logo_preview_rect,
            self.snapshot.boot_logo_format.clone(),
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            "Personalization.BootLogoBrowse",
            ctx.tr(StringKey::Browse),
            l.boot_logo_browse_btn,
            can_browse,
        ));
        id += 1;
        frame.controls.push(ControlRecord::button(
            id,
            "Personalization.BootLogoRestore",
            ctx.tr(StringKey::Reset),
            l.boot_logo_restore_btn,
            can_restore,
        ));

        frame.clip_content_controls(l.scroll_viewport);
        frame
    }

    fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        frame: &ViewFrame,
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        let (_, l) = self.compute_layout(ctx, frame.window_size.height);
        draw_title_bar(
            canvas,
            frame.title_bar_rect,
            ctx.tr(StringKey::Personalization),
            "",
            self.state_for("BtnClose", true),
            ctx,
        )?;

        canvas.push_clip(l.scroll_viewport);

        canvas.fill_rounded_rect(l.main_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        SettingDropdownRow {
            title: ctx.tr(StringKey::Language).to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: all_locale_autonyms(),
            selected_index: ctx.locale.index(),
            min_dropdown_width: 155.0,
            popup_open: self.popup.is_open(PERS_POPUP_LANGUAGE),
            can_reset: false,
            state: self.state_for(ids::LANGUAGE, true),
            automation_id: ids::LANGUAGE.to_string(),
        }
        .draw(canvas, l.language_row, &ctx.theme, ctx.locale.code())?;

        SettingSwitchRow {
            title: ctx.tr(StringKey::Temperature_Unit).to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.snapshot.temperature_unit == TemperatureUnit::Fahrenheit,
                on_text: Some("°F".to_string()),
                off_text: Some("°C".to_string()),
                state: self.state_for(ids::TEMPERATURE_UNIT, true),
                automation_id: ids::TEMPERATURE_UNIT.to_string(),
            },
        }
        .draw(canvas, l.temp_unit_row, &ctx.theme, ctx.locale.code())?;

        let theme_items: Vec<String> = PERSONALIZATION_THEME_CHOICES
            .iter()
            .map(|&t| ctx.tr(theme_label_key(t)).to_string())
            .collect();
        SettingDropdownRow {
            title: ctx.tr(StringKey::Theme).to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: theme_items,
            selected_index: Self::theme_index(self.snapshot.theme),
            min_dropdown_width: 150.0,
            popup_open: self.popup.is_open(PERS_POPUP_THEME),
            can_reset: false,
            state: self.state_for(ids::THEME, true),
            automation_id: ids::THEME.to_string(),
        }
        .draw(canvas, l.theme_row, &ctx.theme, ctx.locale.code())?;

        if let Some(backdrop_row) = l.backdrop_row {
            SettingDropdownRow {
                title: ctx.tr(StringKey::Personalization_Window_Backdrop).to_string(),
                state_text: String::new(),
                is_overridden: false,
                items: Self::backdrop_items(ctx),
                selected_index: Self::backdrop_index(self.snapshot.backdrop_mode),
                min_dropdown_width: 150.0,
                popup_open: self.popup.is_open(PERS_POPUP_BACKDROP),
                can_reset: false,
                state: self.state_for("Personalization.Backdrop", true),
                automation_id: "Personalization.Backdrop".to_string(),
            }
            .draw(canvas, backdrop_row, &ctx.theme, ctx.locale.code())?;
        }

        if let (Some(ar), Some(sw_r), Some(box_r)) =
            (l.accent_row, l.accent_swatch_rect, l.accent_box_rect)
        {
            let lbl_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_BODY,
                TextWeight::Medium,
                ctx.locale.code(),
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
            canvas.draw_text(
                ctx.tr(StringKey::Accent_Color),
                DipRect::new(ar.x, ar.y, (sw_r.x - ar.x - 10.0).max(0.0), ar.height),
                &lbl_fmt,
                ctx.theme.text_primary,
                None,
            )?;
            let hex = self.glass_accent_box.text();
            let sw_color = if is_rgb_hex(hex.trim()) {
                Rgba::from_hex(hex).unwrap_or(ctx.theme.accent)
            } else {
                ctx.theme.danger
            };
            draw_color_swatch(canvas, sw_r, sw_color, ctx)?;
            self.glass_accent_box
                .draw(canvas, box_r, &ctx.theme, ctx.locale.code())?;
            if let Some(rst_r) = l.accent_reset_rect {
                let mut rst = Button::new("", ButtonVariant::Standard);
                rst.icon_key = Some("Lucide.RotateCcw");
                rst.automation_id = "Personalization.GlassAccentReset".to_string();
                rst.state = self.state_for("Personalization.GlassAccentReset", true);
                rst.draw(canvas, rst_r, &ctx.theme, ctx.locale.code())?;
            }
        }

        if let Some(nr) = l.backdrop_note_rect {
            draw_wrapped_text(
                canvas,
                nr,
                ctx.tr(StringKey::Personalization_Backdrop_Fallback),
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::Normal,
                ctx.theme.warning_text,
                ctx,
            )?;
        }

        // Inline Custom Theme editor revealed only when `Custom` is selected.
        if let (Some(custom_clip), Some(custom_l)) =
            (l.custom_theme_clip, l.custom_theme_layout.as_ref())
        {
            let custom_p = self
                .motion
                .reveal_progress(PERS_CUSTOM_THEME_NODE_ID, self.snapshot.theme == ApplicationTheme::Custom);
            let tx = preysense_ui::controls::CollapsibleSection::push_body_transition(
                canvas,
                custom_clip,
                custom_p,
            );
            self.custom_theme.paint_embedded(canvas, custom_l, ctx)?;
            preysense_ui::controls::CollapsibleSection::pop_body_transition(canvas, tx);
        }

        // Always-visible Boot section (firmware readback authoritative).
        canvas.fill_rounded_rect(l.boot_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        draw_section_header(
            canvas,
            l.boot_header,
            None,
            ctx.tr(StringKey::Personalization_Boot),
            None,
            None,
            ctx,
        )?;
        let (boot_avail, can_browse, can_restore) = self.boot_capabilities();
        SettingSwitchRow {
            title: ctx.tr(StringKey::Personalization_Boot_Animation_Sound).to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.snapshot.boot_animation_enabled.unwrap_or(false),
                on_text: None,
                off_text: None,
                state: self.state_for("Personalization.BootAnimationAndSound", boot_avail),
                automation_id: "Personalization.BootAnimationAndSound".to_string(),
            },
        }
        .draw_with_motion(
            canvas,
            l.boot_toggle_row,
            &ctx.theme,
            ctx.locale.code(),
            &self.motion,
            PERS_BOOT_SWITCH_NODE_ID,
        )?;

        let decoded = self
            .boot_logo_cache
            .try_lock()
            .ok()
            .and_then(|cache| cache.current_bitmap());
        draw_boot_logo_preview(canvas, l.boot_logo_preview_rect, decoded.as_ref(), ctx)?;

        let title_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        canvas.draw_text(
            ctx.tr(StringKey::Personalization_Boot_Logo),
            l.boot_logo_text_rect,
            &title_fmt,
            ctx.theme.text_primary,
            None,
        )?;
        let info_icon_rect = DipRect::new(
            l.boot_logo_info_rect.center_x() - 7.0,
            l.boot_logo_info_rect.center_y() - 7.0,
            14.0,
            14.0,
        );
        let info_color = if self.boot_logo_info_hovered {
            ctx.theme.accent
        } else {
            ctx.theme.text_muted
        };
        ThemedIcon::stroke("Lucide.Info").draw(canvas, info_icon_rect, info_color)?;

        if let Some(status_text) = self
            .snapshot
            .boot_logo_status
            .as_deref()
            .or(self.snapshot.boot_logo_format.as_deref())
        {
            let status_color = if self.snapshot.boot_logo_status.is_some() {
                ctx.theme.warning_text
            } else {
                ctx.theme.accent
            };
            let status_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::Normal,
                ctx.locale.code(),
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
            canvas.draw_text(
                status_text,
                l.boot_logo_status_rect,
                &status_fmt,
                status_color,
                None,
            )?;
        }

        let mut browse_btn = Button::new(ctx.tr(StringKey::Browse), ButtonVariant::Standard);
        browse_btn.state = self.state_for("Personalization.BootLogoBrowse", can_browse);
        browse_btn.draw_with_motion(
            canvas,
            l.boot_logo_browse_btn,
            &ctx.theme,
            ctx.locale.code(),
            &self.motion,
            PERS_BOOT_BROWSE_NODE_ID,
        )?;
        let mut restore_btn = Button::new(ctx.tr(StringKey::Reset), ButtonVariant::Standard);
        restore_btn.state = self.state_for("Personalization.BootLogoRestore", can_restore);
        restore_btn.draw_with_motion(
            canvas,
            l.boot_logo_restore_btn,
            &ctx.theme,
            ctx.locale.code(),
            &self.motion,
            PERS_BOOT_RESTORE_NODE_ID,
        )?;

        canvas.pop_clip();
        let mut sc = self.scroll;
        sc.viewport_height = l.scroll_viewport.height;
        sc.content_height = l.content_height;
        sc.scroll_by(0.0);
        draw_scrollbar_if_needed(canvas, l.scroll_viewport, sc, ctx)?;

        let tip_p = self.tooltip_motion.progress(&self.motion);
        if tip_p > 0.005 && self.popup.open_key().is_none() {
            let (max_w, max_h) = self
                .snapshot
                .boot_logo_max_dimensions
                .unwrap_or((1024, 576));
            let tip_text = ctx.tr_fmt(
                StringKey::Personalization_Boot_Logo_Tooltip_Format,
                &[&max_w.to_string(), &max_h.to_string()],
            );
            let tip_max_w = (frame.window_size.width - 32.0).clamp(180.0, 290.0);
            let mut tip = Tooltip {
                text: tip_text,
                anchor: DipPoint::default(),
            };
            let tip_size = tip.measure_size(canvas, tip_max_w, ctx.locale.code())?;
            tip.anchor =
                boot_logo_tooltip_anchor(l.boot_logo_info_rect, tip_size, frame.window_size);
            tip.draw_animated(canvas, tip_max_w, &ctx.theme, ctx.locale.code(), tip_p)?;
        }

        if let Some((key, progress, _)) =
            self.popup.render_target(&self.motion, PERS_POPUP_NODE_BASE)
            && (key != PERS_POPUP_BACKDROP || l.backdrop_row.is_some())
        {
            let (popup, items, sel) =
                self.compute_popup(key, &l, frame.window_size, ctx, self.popup.scroll_y);
            popup.draw_animated(
                canvas,
                &ctx.theme,
                ctx.locale.code(),
                &items,
                Some(sel),
                self.popup.hovered_index,
                progress,
            )?;
        }
        Ok(())
    }

    fn has_open_popup(&self) -> bool {
        self.popup.open_key().is_some()
    }

    fn is_popup_item_hovered(&self) -> bool {
        self.popup.hovered_index.is_some()
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
    }

    fn cancel_pointer(&mut self) {
        self.hovered_id = None;
        self.pressed_id = None;
        self.dragging_glass_accent = false;
        self.boot_logo_info_hovered = false;
        self.tooltip_motion = TooltipMotionState::new(PERS_BOOT_TOOLTIP_NODE_ID);
        self.boot_motion = BootMotionState::default();
        self.custom_theme.clear_interaction_state();
        self.popup = DropdownPopupState::default();
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        self.sync_motion_allowed(ctx);
        if let Some(key) = self.popup.open_key() {
            self.boot_logo_info_hovered = false;
            self.tooltip_motion
                .set_target(&mut self.motion, None, Instant::now());
            let (win_size, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let (popup, _, _) = self.compute_popup(key, &l, win_size, ctx, self.popup.scroll_y);
            let next_h = popup.hit(pt);
            if next_h != self.popup.hovered_index {
                self.popup.hovered_index = next_h;
                return true;
            }
            return false;
        }
        let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
        if self.dragging_glass_accent
            && self.snapshot.theme == ApplicationTheme::Glass
            && let Some(box_r) = l.accent_box_rect
        {
            return self.glass_accent_box.handle_pointer_drag(box_r, pt);
        }
        let next_info_hover = l.scroll_viewport.contains(pt) && l.boot_logo_info_rect.contains(pt);
        let info_changed =
            std::mem::replace(&mut self.boot_logo_info_hovered, next_info_hover) != next_info_hover;
        if info_changed {
            self.tooltip_motion.set_target(
                &mut self.motion,
                next_info_hover.then_some(1),
                Instant::now(),
            );
        }
        let mut emb_changed = info_changed;
        let mut inside_custom = false;
        if let (Some(custom_clip), Some(custom_l)) =
            (l.custom_theme_clip, l.custom_theme_layout.as_ref())
        {
            let eff_clip = custom_clip
                .intersect(l.scroll_viewport)
                .unwrap_or(DipRect::ZERO);
            emb_changed |= self
                .custom_theme
                .handle_embedded_pointer_move(pt, custom_l, eff_clip);
            inside_custom = eff_clip.contains(pt);
        }
        let next = if inside_custom {
            None
        } else {
            let frame = self.build_frame(ctx, ctx.max_work_height_dip);
            frame
                .hit_control(pt)
                .filter(|c| c.is_enabled && !c.automation_id.starts_with("CustomTheme."))
                .map(|c| c.automation_id.clone())
        };
        if next != self.hovered_id {
            self.hovered_id = next;
            self.sync_boot_motion(ctx, Instant::now());
            true
        } else {
            emb_changed
        }
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        self.sync_motion_allowed(ctx);
        if button == MouseButton::Left {
            if let Some(key) = self.popup.open_key() {
                let (win_size, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
                let (popup, _, _) = self.compute_popup(key, &l, win_size, ctx, self.popup.scroll_y);
                let now = Instant::now();
                self.popup.last_popup = Some((key, popup));
                if let Some(idx) = popup.hit(pt) {
                    self.popup
                        .dismiss(&mut self.motion, PERS_POPUP_NODE_BASE, now);
                    return self.apply_popup_selection(key, idx);
                }
                self.popup
                    .dismiss(&mut self.motion, PERS_POPUP_NODE_BASE, now);
                return Vec::new();
            }
            let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            if self.snapshot.theme == ApplicationTheme::Glass
                && let Some(box_r) = l.accent_box_rect.filter(|r| r.contains(pt))
            {
                let _ = self.glass_accent_box.handle_hex_pointer_down(
                    box_r,
                    pt,
                    preysense_ui::controls::is_shift_held(),
                );
                self.dragging_glass_accent = true;
            } else {
                self.glass_accent_box.focused = false;
                self.glass_accent_box.collapse_selection();
                self.dragging_glass_accent = false;
            }
            if self.snapshot.theme == ApplicationTheme::Custom
                && let (Some(custom_clip), Some(custom_l)) =
                    (l.custom_theme_clip, l.custom_theme_layout.as_ref())
            {
                let eff_clip = custom_clip
                    .intersect(l.scroll_viewport)
                    .unwrap_or(DipRect::ZERO);
                if self
                    .custom_theme
                    .handle_embedded_pointer_down(pt, button, custom_l, eff_clip)
                {
                    self.pressed_id = None;
                    return Vec::new();
                }
            } else {
                self.custom_theme.clear_interaction_state();
            }
            let frame = self.build_frame(ctx, ctx.max_work_height_dip);
            self.pressed_id = frame
                .hit_control(pt)
                .filter(|c| c.is_enabled)
                .map(|c| c.automation_id.clone());
            self.sync_boot_motion(ctx, Instant::now());
        }
        Vec::new()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        self.sync_motion_allowed(ctx);
        let now = Instant::now();
        if button == MouseButton::Left {
            self.dragging_glass_accent = false;
            let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            if let (Some(custom_clip), Some(custom_l)) =
                (l.custom_theme_clip, l.custom_theme_layout.as_ref())
            {
                let eff_clip = custom_clip
                    .intersect(l.scroll_viewport)
                    .unwrap_or(DipRect::ZERO);
                let (handled, actions) = self
                    .custom_theme
                    .handle_embedded_pointer_up(pt, button, custom_l, eff_clip);
                if handled {
                    self.pressed_id = None;
                    for action in &actions {
                        if let ViewAction::ApplyCustomTheme(pal) = action {
                            self.snapshot.custom_palette = Some(pal.clone());
                        }
                    }
                    return actions;
                }
            }
        }
        let pressed = self.pressed_id.take();
        self.sync_boot_motion(ctx, now);
        if button != MouseButton::Left {
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let Some(hit) = frame.hit_control(pt) else {
            return Vec::new();
        };
        if pressed.as_deref() != Some(hit.automation_id.as_str()) || !hit.is_enabled {
            return Vec::new();
        }
        match hit.automation_id.as_str() {
            "BtnClose" => vec![ViewAction::CloseWindow(WindowSurfaceId::Personalization)],
            ids::LANGUAGE => {
                self.popup.toggle(
                    &mut self.motion,
                    PERS_POPUP_NODE_BASE,
                    PERS_POPUP_LANGUAGE,
                    now,
                );
                Vec::new()
            }
            ids::TEMPERATURE_UNIT => {
                let next = if self.snapshot.temperature_unit == TemperatureUnit::Celsius {
                    TemperatureUnit::Fahrenheit
                } else {
                    TemperatureUnit::Celsius
                };
                self.snapshot.temperature_unit = next;
                vec![ViewAction::SetTemperatureUnit(next)]
            }
            ids::THEME => {
                self.popup.toggle(
                    &mut self.motion,
                    PERS_POPUP_NODE_BASE,
                    PERS_POPUP_THEME,
                    now,
                );
                Vec::new()
            }
            "Personalization.Backdrop" if self.snapshot.theme == ApplicationTheme::Glass => {
                self.popup.toggle(
                    &mut self.motion,
                    PERS_POPUP_NODE_BASE,
                    PERS_POPUP_BACKDROP,
                    now,
                );
                Vec::new()
            }
            "Personalization.GlassAccentReset"
                if self.snapshot.theme == ApplicationTheme::Glass =>
            {
                self.glass_accent_box
                    .set_text(DEFAULT_GLASS_ACCENT_HEX.to_string());
                self.snapshot.glass_accent_hex = DEFAULT_GLASS_ACCENT_HEX.to_string();
                vec![ViewAction::SetGlassAccentHex(
                    DEFAULT_GLASS_ACCENT_HEX.to_string(),
                )]
            }
            "Personalization.BootAnimationAndSound" => {
                if self.snapshot.boot_animation_capability != RuntimeCapabilityState::Available {
                    return Vec::new();
                }
                let next = !self.snapshot.boot_animation_enabled.unwrap_or(false);
                vec![ViewAction::SetBootAnimationAndSound(next)]
            }
            "Personalization.BootLogoBrowse" => {
                if self.snapshot.boot_logo_capability != RuntimeCapabilityState::Available
                    || self.snapshot.boot_animation_enabled != Some(true)
                {
                    return Vec::new();
                }
                vec![ViewAction::ChooseCustomBootLogo]
            }
            "Personalization.BootLogoRestore" => {
                if self.snapshot.boot_logo_capability != RuntimeCapabilityState::Available
                    || self.snapshot.boot_logo_format.is_none()
                {
                    return Vec::new();
                }
                vec![ViewAction::RestoreCustomBootLogo]
            }
            _ => Vec::new(),
        }
    }

    fn handle_mouse_wheel(&mut self, pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        if let Some(key) = self.popup.open_key() {
            let (win_size, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let (popup, _, _) = self.compute_popup(key, &l, win_size, ctx, self.popup.scroll_y);
            if popup.rect.contains(pt) && popup.max_scroll() > 0.5 {
                return self.popup.scroll_by(&popup, delta_notches);
            }
            self.sync_motion_allowed(ctx);
            self.popup
                .dismiss(&mut self.motion, PERS_POPUP_NODE_BASE, Instant::now());
            return true;
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        frame.scroll_by_wheel(&mut self.scroll, pt, delta_notches)
    }

    fn handle_key_down(&mut self, key: u16, ctx: &ViewContext) -> Vec<ViewAction> {
        self.sync_motion_allowed(ctx);
        if let Some(pkey) = self.popup.open_key() {
            let (win_size, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let (_, items, sel) = self.compute_popup(pkey, &l, win_size, ctx, self.popup.scroll_y);
            let cur = self.popup.hovered_index.unwrap_or(sel);
            match key {
                vk::ESCAPE => {
                    self.popup
                        .dismiss(&mut self.motion, PERS_POPUP_NODE_BASE, Instant::now());
                    return Vec::new();
                }
                vk::UP => {
                    self.popup.hovered_index = Some(cur.saturating_sub(1));
                    return Vec::new();
                }
                vk::DOWN => {
                    self.popup.hovered_index = Some((cur + 1).min(items.len().saturating_sub(1)));
                    return Vec::new();
                }
                vk::RETURN => {
                    self.popup
                        .dismiss(&mut self.motion, PERS_POPUP_NODE_BASE, Instant::now());
                    return self.apply_popup_selection(pkey, cur);
                }
                _ => return Vec::new(),
            }
        }
        if self.snapshot.theme == ApplicationTheme::Glass && self.glass_accent_box.focused {
            if key == vk::ESCAPE {
                self.glass_accent_box.focused = false;
                self.glass_accent_box.collapse_selection();
                return Vec::new();
            }
            let prev = self.glass_accent_box.text().to_string();
            if self.glass_accent_box.handle_hex_key_down(
                key,
                preysense_ui::controls::is_ctrl_held(),
                preysense_ui::controls::is_shift_held(),
            ) {
                if self.glass_accent_box.text() != prev {
                    let hex = self.glass_accent_box.text().trim().to_ascii_uppercase();
                    if is_rgb_hex(&hex) {
                        self.snapshot.glass_accent_hex = hex.clone();
                        return vec![ViewAction::SetGlassAccentHex(hex)];
                    }
                }
                return Vec::new();
            }
        }
        if self.snapshot.theme == ApplicationTheme::Custom
            && let Some(actions) = self.custom_theme.handle_embedded_key_down(key)
        {
            return actions;
        }
        if key == vk::ESCAPE {
            vec![ViewAction::CloseWindow(WindowSurfaceId::Personalization)]
        } else {
            Vec::new()
        }
    }

    fn handle_text_char(&mut self, ch: char, _ctx: &ViewContext) -> Vec<ViewAction> {
        if self.snapshot.theme == ApplicationTheme::Glass
            && self.glass_accent_box.focused
            && self.glass_accent_box.handle_hex_char(ch)
        {
            let hex = self.glass_accent_box.text().trim().to_ascii_uppercase();
            if is_rgb_hex(&hex) {
                self.snapshot.glass_accent_hex = hex.clone();
                return vec![ViewAction::SetGlassAccentHex(hex)];
            }
            return Vec::new();
        }
        if self.snapshot.theme == ApplicationTheme::Custom {
            let _ = self.custom_theme.handle_embedded_text_char(ch);
        }
        Vec::new()
    }

    fn ime_caret_rect(&self, ctx: &ViewContext) -> Option<DipRect> {
        let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
        if self.snapshot.theme == ApplicationTheme::Glass
            && self.glass_accent_box.focused
            && let Some(box_r) = l.accent_box_rect
        {
            return Some(self.glass_accent_box.ime_caret_rect(box_r));
        }
        let custom_l = l.custom_theme_layout.as_ref()?;
        let caret = self.custom_theme.embedded_ime_caret_rect(custom_l)?;
        l.custom_theme_clip
            .and_then(|c| c.intersect(l.scroll_viewport))
            .filter(|clip| clip.contains(DipPoint::new(caret.center_x(), caret.center_y())))
            .map(|_| caret)
    }

    fn poll_pending(&mut self, now: Instant) -> Vec<ViewAction> {
        let _ = self.motion.tick(now);
        self.popup.clear_settled(&self.motion, PERS_POPUP_NODE_BASE);
        if self.snapshot.theme != ApplicationTheme::Custom
            && self
                .motion
                .reveal_progress(PERS_CUSTOM_THEME_NODE_ID, false)
                <= 0.001
        {
            self.custom_theme.clear_interaction_state();
        }
        if let Ok(mut cache) = self.boot_logo_cache.lock() {
            let _ = cache.poll_completed();
        }
        Vec::new()
    }

    fn next_deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        let motion_dl = self.motion.next_deadline(now);
        let decode_dl = self
            .boot_logo_cache
            .try_lock()
            .ok()
            .is_some_and(|c| c.is_decoding())
            .then_some(now + BOOT_LOGO_POLL_INTERVAL);
        match (motion_dl, decode_dl) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    fn has_resizing_motion(&self) -> bool {
        self.motion.next_deadline(Instant::now()).is_some()
    }

    fn on_hidden(&mut self) -> Vec<ViewAction> {
        self.cancel_pointer();
        self.motion.clear_all();
        self.glass_accent_box.focused = false;
        if let Ok(mut cache) = self.boot_logo_cache.lock() {
            cache.clear_pixels();
        }
        Vec::new()
    }
}

/// Draws the dark framed `16:9` boot logo preview card using the decoded first
/// frame of the custom GIF/JPG boot logo when available, or falling back to the
/// PredatorSense default boot logo (`PredatorLogo.jpeg`) when unset or decode fails.
/// Positions the Boot Logo `(i)` tooltip right-aligned to `info_rect.right()` with a
/// `6 DIP` gap directly below `info_rect` so it never covers the `Boot Animation & Sound`
/// toggle row immediately above it (flipping above only if it would clip past the bottom).
fn boot_logo_tooltip_anchor(
    info_rect: DipRect,
    tip_size: DipSize,
    window_size: DipSize,
) -> DipPoint {
    Tooltip::anchor_below_or_above(
        info_rect,
        tip_size,
        DipRect::new(0.0, 0.0, window_size.width, window_size.height),
        SpacingTokens::TITLE_BAR_HEIGHT + 6.0,
    )
}

fn draw_boot_logo_preview(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    decoded: Option<&DecodedBootLogoBitmap>,
    ctx: &ViewContext,
) -> Result<(), RenderError> {
    canvas.fill_rounded_rect(rect, RadiiTokens::CARD, Rgba::from_rgb(0, 0, 0))?;
    let border = if ctx.theme.is_light {
        ctx.theme.border_main
    } else {
        Rgba::from_rgb(52, 59, 72)
    };
    canvas.stroke_rounded_rect(rect, RadiiTokens::CARD, border, 1.0)?;
    let inner_bevel = DipRect::new(
        rect.x + 2.0,
        rect.y + 2.0,
        (rect.width - 4.0).max(0.0),
        (rect.height - 4.0).max(0.0),
    );
    canvas.stroke_rounded_rect(
        inner_bevel,
        (RadiiTokens::CARD - 2.0).max(0.0),
        Rgba::from_rgba(255, 255, 255, 18),
        0.8,
    )?;

    let effective_bmp: Option<&DecodedBootLogoBitmap> = match decoded {
        Some(b) => Some(b),
        None => default_boot_logo_bitmap(),
    };
    if let Some(bmp) = effective_bmp {
        let inner_bounds = DipRect::new(
            rect.x + BOOT_PREVIEW_INSET_DIP,
            rect.y + BOOT_PREVIEW_INSET_DIP,
            (rect.width - BOOT_PREVIEW_INSET_DIP * 2.0).max(0.0),
            (rect.height - BOOT_PREVIEW_INSET_DIP * 2.0).max(0.0),
        );
        let dst = compute_uniform_fit_rect(bmp.width_px, bmp.height_px, inner_bounds);
        if !dst.is_empty()
            && canvas.draw_pbgra_bitmap(
                bmp.cache_key,
                bmp.width_px,
                bmp.height_px,
                &bmp.pixels_pbgra,
                dst,
            )?
        {
            return Ok(());
        }
    }

    let emblem_rect = DipRect::new(
        rect.x + 14.0,
        rect.y + 12.0,
        (rect.width - 28.0).max(0.0),
        (rect.height - 24.0).max(0.0),
    );
    canvas.draw_icon(
        "Brand.PredatorLogo",
        emblem_rect,
        Rgba::from_rgb(224, 232, 240),
        0.0,
        true,
    )?;
    canvas.draw_icon(
        "Brand.PredatorLogo",
        emblem_rect,
        Rgba::from_rgba(140, 165, 190, 96),
        0.5,
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_i18n::Locale;
    use preysense_ui::theme::ThemeTokens;
    use std::collections::HashSet;

    #[test]
    fn exposes_all_builtin_themes_plus_custom_and_glass_only_backdrop() {
        assert_eq!(PERSONALIZATION_THEME_CHOICES.len(), 15);
        let uniq: HashSet<_> = PERSONALIZATION_THEME_CHOICES.iter().copied().collect();
        assert_eq!(uniq.len(), 15);
        assert!(uniq.contains(&ApplicationTheme::Dusk));
        assert!(uniq.contains(&ApplicationTheme::Obsidian));
        assert!(uniq.contains(&ApplicationTheme::Custom));

        let ctx = ViewContext::new(
            WindowSurfaceId::Personalization,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        assert_eq!(ctx.spec.width_dip, 460);
        assert!(ctx.spec.show_in_taskbar);

        // Non-Glass themes hide Window Backdrop and fallback warning, and Reduced Motion is removed.
        let non_glass = PersonalizationView::new(PersonalizationSnapshot {
            theme: ApplicationTheme::Graphite,
            glass_supported: false,
            ..Default::default()
        });
        let ng_frame = non_glass.build_frame(&ctx, 900.0);
        assert!(ng_frame.find_control("Personalization.Backdrop").is_none());
        assert!(
            ng_frame
                .find_control("Personalization.ReducedMotion")
                .is_none()
        );
        assert!(
            ng_frame
                .find_control("Personalization.OpenCustomTheme")
                .is_none()
        );
        assert!(ng_frame.find_control("CustomTheme.ColorWheel").is_none());
        let (_, ng_l) = non_glass.compute_layout(&ctx, 900.0);
        assert!(ng_l.backdrop_row.is_none());
        assert!(ng_l.accent_row.is_none());
        assert!(ng_l.backdrop_note_rect.is_none());
        assert!(ng_l.custom_theme_layout.is_none());

        assert_eq!(
            PersonalizationView::backdrop_items(&ctx),
            vec!["Acrylic", "Mica", "Mica Alt"]
        );
        assert_eq!(PersonalizationView::backdrop_index(BackdropMode::Solid), 0);
        for (idx, &(mode, _)) in PersonalizationView::BACKDROPS.iter().enumerate() {
            assert_eq!(PersonalizationView::backdrop_index(mode), idx);
        }

        let view = PersonalizationView::new(PersonalizationSnapshot {
            theme: ApplicationTheme::Glass,
            glass_supported: false,
            backdrop_mode: BackdropMode::MicaAlt,
            ..Default::default()
        });
        let (_, l) = view.compute_layout(&ctx, 900.0);
        let backdrop = l.backdrop_row.expect("Glass backdrop row");
        let accent = l.accent_row.expect("Glass accent row");
        let note = l.backdrop_note_rect.expect("Glass fallback warning");
        assert!(accent.y >= backdrop.bottom());
        assert!(note.y >= accent.bottom());
        assert!(note.bottom() <= l.main_card.bottom());
        let gframe = view.build_frame(&ctx, 900.0);
        assert_eq!(
            gframe
                .find_control("Personalization.Backdrop")
                .unwrap()
                .value
                .as_deref(),
            Some("Mica Alt")
        );
        assert!(
            gframe
                .find_control("Personalization.GlassAccentHex")
                .is_some()
        );

        let supported = PersonalizationView::new(PersonalizationSnapshot {
            glass_supported: true,
            ..view.snapshot.clone()
        });
        let (_, no_note) = supported.compute_layout(&ctx, 900.0);
        assert!(no_note.backdrop_row.is_some());
        assert!(no_note.accent_row.is_some());
        assert!(no_note.backdrop_note_rect.is_none());
        for theme in PERSONALIZATION_THEME_CHOICES {
            assert_eq!(
                preysense_i18n::get(Locale::EnUs, theme_label_key(theme)),
                theme_display_name(theme)
            );
        }
    }

    #[test]
    fn boot_section_is_always_visible_and_gates_controls_on_hardware_capability() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Personalization,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = PersonalizationView::default();
        let (_, l) = view.compute_layout(&ctx, 900.0);
        let rpt = DipPoint::new(l.boot_toggle_row.center_x(), l.boot_toggle_row.center_y());

        // Unavailable capability emits nothing.
        let _ = view.handle_pointer_down(rpt, MouseButton::Left, &ctx);
        assert!(
            view.handle_pointer_up(rpt, MouseButton::Left, &ctx)
                .is_empty()
        );

        // Available capability emits SetBootAnimationAndSound without mutating optimistic state.
        view.snapshot.boot_animation_capability = RuntimeCapabilityState::Available;
        view.snapshot.boot_animation_enabled = Some(false);
        let _ = view.handle_pointer_down(rpt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(rpt, MouseButton::Left, &ctx),
            vec![ViewAction::SetBootAnimationAndSound(true)]
        );
        assert_eq!(view.snapshot.boot_animation_enabled, Some(false));

        // Custom boot logo Browse stays disabled while 0x06 is OFF even when ESP/SMBIOS is Available.
        view.snapshot.boot_logo_capability = RuntimeCapabilityState::Available;
        for locale in Locale::ALL {
            let localized = ViewContext::new(
                WindowSurfaceId::Personalization,
                ThemeTokens::default(),
                locale,
            );
            let frame = view.build_frame(&localized, 900.0);
            let browse = frame
                .find_control("Personalization.BootLogoBrowse")
                .unwrap();
            assert_eq!(browse.name, localized.tr(StringKey::Browse));
            assert!(!browse.is_enabled);
            assert!(!browse.is_offscreen);
            assert!(
                browse.rect.right()
                    <= frame
                        .find_control("Personalization.BootLogoRestore")
                        .unwrap()
                        .rect
                        .x
            );
        }
        let bpt = DipPoint::new(
            l.boot_logo_browse_btn.center_x(),
            l.boot_logo_browse_btn.center_y(),
        );
        let rst_pt = DipPoint::new(
            l.boot_logo_restore_btn.center_x(),
            l.boot_logo_restore_btn.center_y(),
        );
        let _ = view.handle_pointer_down(bpt, MouseButton::Left, &ctx);
        assert!(
            view.handle_pointer_up(bpt, MouseButton::Left, &ctx)
                .is_empty()
        );
        // Once 0x06 is ON, Browse emits ChooseCustomBootLogo; Restore requires an active logo.
        view.snapshot.boot_animation_enabled = Some(true);
        let _ = view.handle_pointer_down(bpt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(bpt, MouseButton::Left, &ctx),
            vec![ViewAction::ChooseCustomBootLogo]
        );
        let _ = view.handle_pointer_down(rst_pt, MouseButton::Left, &ctx);
        assert!(
            view.handle_pointer_up(rst_pt, MouseButton::Left, &ctx)
                .is_empty()
        );
        view.snapshot.boot_logo_format = Some("GIF".to_owned());
        let _ = view.handle_pointer_down(rst_pt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(rst_pt, MouseButton::Left, &ctx),
            vec![ViewAction::RestoreCustomBootLogo]
        );
    }

    #[test]
    fn selecting_preset_theme_and_glass_emits_theme_and_backdrop_actions() {
        let mut view = PersonalizationView::new(PersonalizationSnapshot {
            backdrop_mode: BackdropMode::Solid,
            ..Default::default()
        });

        // Picking Nord emits SetApplicationTheme(Nord).
        let nord_idx = PERSONALIZATION_THEME_CHOICES
            .iter()
            .position(|&t| t == ApplicationTheme::Nord)
            .unwrap();
        assert_eq!(
            view.apply_popup_selection(PERS_POPUP_THEME, nord_idx),
            vec![ViewAction::SetApplicationTheme(ApplicationTheme::Nord)]
        );
        assert_eq!(view.snapshot.theme, ApplicationTheme::Nord);

        // Picking Glass while Solid with glass_supported emits GlassAcrylic backdrop + Glass theme.
        let glass_idx = PERSONALIZATION_THEME_CHOICES
            .iter()
            .position(|&t| t == ApplicationTheme::Glass)
            .unwrap();
        assert_eq!(
            view.apply_popup_selection(PERS_POPUP_THEME, glass_idx),
            vec![
                ViewAction::SetBackdropMode(BackdropMode::GlassAcrylic),
                ViewAction::SetApplicationTheme(ApplicationTheme::Glass),
            ]
        );
        assert_eq!(view.snapshot.backdrop_mode, BackdropMode::GlassAcrylic);

        // Selecting Mica via backdrop popup while on Glass emits SetBackdropMode(Mica).
        assert_eq!(
            view.apply_popup_selection(PERS_POPUP_BACKDROP, 1),
            vec![ViewAction::SetBackdropMode(BackdropMode::Mica)]
        );
        assert_eq!(view.snapshot.backdrop_mode, BackdropMode::Mica);
        assert_eq!(
            view.apply_popup_selection(PERS_POPUP_BACKDROP, 2),
            vec![ViewAction::SetBackdropMode(BackdropMode::MicaAlt)]
        );
        assert!(view.apply_popup_selection(PERS_POPUP_BACKDROP, 3).is_empty());
        assert_eq!(view.snapshot.backdrop_mode, BackdropMode::MicaAlt);

        // Editing Glass accent hex emits SetGlassAccentHex immediately on valid #RRGGBB;
        // reset restores default #00AEC7.
        let ctx_g = ViewContext::new(
            WindowSurfaceId::Personalization,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let f_g = view.build_frame(&ctx_g, 900.0);
        let hex_r = f_g
            .find_control("Personalization.GlassAccentHex")
            .unwrap()
            .rect;
        let hpt = DipPoint::new(hex_r.center_x(), hex_r.center_y());
        let _ = view.handle_pointer_down(hpt, MouseButton::Left, &ctx_g);
        view.glass_accent_box.set_text("#FF00A");
        assert_eq!(
            view.handle_text_char('A', &ctx_g),
            vec![ViewAction::SetGlassAccentHex("#FF00AA".to_string())]
        );
        let f_rst = view.build_frame(&ctx_g, 900.0);
        let rst_r = f_rst
            .find_control("Personalization.GlassAccentReset")
            .unwrap()
            .rect;
        let rpt = DipPoint::new(rst_r.center_x(), rst_r.center_y());
        let _ = view.handle_pointer_down(rpt, MouseButton::Left, &ctx_g);
        assert_eq!(
            view.handle_pointer_up(rpt, MouseButton::Left, &ctx_g),
            vec![ViewAction::SetGlassAccentHex("#00AEC7".to_string())]
        );

        // Verify localized Reset label on BootLogoRestore across all 7 locales.
        for locale in Locale::ALL {
            let mut ctx = ViewContext::new(
                WindowSurfaceId::Personalization,
                ThemeTokens::default(),
                locale,
            );
            ctx.reduced_motion = true;
            let frame = view.build_frame(&ctx, 900.0);
            assert_eq!(
                frame
                    .find_control("Personalization.BootLogoRestore")
                    .unwrap()
                    .name,
                ctx.tr(StringKey::Reset)
            );
        }
    }

    #[test]
    fn custom_theme_embeds_inline_with_reveal_animation_and_no_wcag_or_cancel() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Personalization,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = PersonalizationView::default();
        view.motion.set_animations_allowed(true);

        let closed_frame = view.build_frame(&ctx, 1200.0);
        assert!(closed_frame.find_control("CustomTheme.AccentHex").is_none());

        let custom_idx = PERSONALIZATION_THEME_CHOICES
            .iter()
            .position(|&t| t == ApplicationTheme::Custom)
            .unwrap();
        let actions = view.apply_popup_selection(PERS_POPUP_THEME, custom_idx);
        assert_eq!(
            actions,
            vec![ViewAction::SetApplicationTheme(ApplicationTheme::Custom)]
        );
        assert!(view.next_deadline().is_some());

        // Mid-transition reveals partial inline Custom Theme editor height.
        let t0 = Instant::now();
        let _ = view.poll_pending(t0 + Duration::from_millis(82));
        let (_, mid_l) = view.compute_layout(&ctx, 1200.0);
        assert!(mid_l.custom_theme_layout.is_some());

        // Settle expanded at 165 ms.
        let _ = view.poll_pending(t0 + preysense_ui::motion::DURATION_REVEAL_EXPAND);
        let open_frame = view.build_frame(&ctx, 1200.0);
        assert!(open_frame.find_control("CustomTheme.AccentHex").is_some());
        assert!(open_frame.find_control("CustomTheme.ColorWheel").is_none());
        assert!(
            open_frame
                .find_control("CustomTheme.BrightnessSlider")
                .is_none()
        );
        assert!(open_frame.find_control("CustomTheme.Reset").is_some());
        assert!(open_frame.find_control("CustomTheme.Apply").is_some());
        assert!(open_frame.find_control("CustomTheme.Cancel").is_none());
        assert!(open_frame.find_control("CustomTheme.WcagStatus").is_none());

        // Clicking inline Apply emits ApplyCustomTheme without opening a second window.
        let apply_rect = open_frame.find_control("CustomTheme.Apply").unwrap().rect;
        let apt = DipPoint::new(apply_rect.center_x(), apply_rect.center_y());
        assert!(
            view.handle_pointer_down(apt, MouseButton::Left, &ctx)
                .is_empty()
        );
        assert_eq!(
            view.handle_pointer_up(apt, MouseButton::Left, &ctx),
            vec![ViewAction::ApplyCustomTheme(
                view.custom_theme.current_palette()
            )]
        );

        // Switching back to Graphite collapses the inline editor.
        let graphite_idx = PERSONALIZATION_THEME_CHOICES
            .iter()
            .position(|&t| t == ApplicationTheme::Graphite)
            .unwrap();
        let _ = view.apply_popup_selection(PERS_POPUP_THEME, graphite_idx);
        let _ = view.poll_pending(
            Instant::now()
                + preysense_ui::motion::DURATION_REVEAL_COLLAPSE
                + Duration::from_millis(5),
        );
        let reclosed = view.build_frame(&ctx, 1200.0);
        assert!(reclosed.find_control("CustomTheme.AccentHex").is_none());
    }

    #[test]
    fn boot_logo_fit_math_and_generation_bump_work_deterministically() {
        assert_eq!(
            compute_uniform_fit_decode_size(1920, 1080, 144, 78),
            (139, 78)
        );
        assert_eq!(compute_uniform_fit_decode_size(400, 800, 144, 78), (39, 78));
        assert_eq!(compute_uniform_fit_decode_size(64, 64, 144, 78), (64, 64));

        let bounds = DipRect::new(4.0, 4.0, 144.0, 78.0);
        let fit = compute_uniform_fit_rect(640, 360, bounds);
        assert!((fit.height - 78.0).abs() < 0.01);
        assert!(fit.width < 144.0 && fit.width > 138.0);
        assert!((fit.center_x() - bounds.center_x()).abs() < 0.01);
        assert!((fit.center_y() - bounds.center_y()).abs() < 0.01);

        let mut cache = BootLogoPreviewCache::default();
        let g1 = cache.bump_generation();
        let g2 = cache.bump_generation();
        assert_ne!(g1, g2);
        assert_ne!(BOOT_LOGO_CACHE_KEY_TAG | g1, BOOT_LOGO_CACHE_KEY_TAG | g2);
        assert!(!is_supported_boot_logo_extension(Path::new("logo.bmp")));
        assert!(is_supported_boot_logo_extension(Path::new("AcerLogo.GIF")));
        assert!(is_supported_boot_logo_extension(Path::new("AcerLogo.jpg")));
        assert!(is_supported_boot_logo_extension(Path::new("AcerLogo.JPEG")));
    }

    #[test]
    fn boot_logo_preview_control_built_on_right_and_non_overlapping_across_all_locales() {
        let mut view = PersonalizationView::default();

        for locale in Locale::ALL {
            let ctx = ViewContext::new(
                WindowSurfaceId::Personalization,
                ThemeTokens::default(),
                locale,
            );
            let frame = view.build_frame(&ctx, 900.0);
            let (_, l) = view.compute_layout(&ctx, 900.0);
            let preview = frame
                .find_control("Personalization.BootLogoPreview")
                .expect("preview control built");
            assert_eq!(preview.name, ctx.tr(StringKey::Personalization_Boot_Logo));
            assert!(preview.value.is_none());
            assert!(!preview.is_offscreen);
            assert!(preview.rect.width > 120.0 && preview.rect.height > 60.0);

            let browse = frame
                .find_control("Personalization.BootLogoBrowse")
                .expect("browse btn");
            let restore = frame
                .find_control("Personalization.BootLogoRestore")
                .expect("restore btn");
            assert!(browse.rect.right() < restore.rect.x);
            assert!(restore.rect.right() < preview.rect.x);
            assert!(preview.rect.right() <= l.boot_card.right());
            assert!(preview.rect.bottom() <= l.boot_card.bottom());
            assert!(
                l.boot_toggle_row.bottom() <= preview.rect.y,
                "preview must sit cleanly below toggle row"
            );
        }

        // Custom format updates preview label and value metadata.
        view.snapshot.boot_logo_format = Some("GIF".to_owned());
        let ctx = ViewContext::new(
            WindowSurfaceId::Personalization,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let frame = view.build_frame(&ctx, 900.0);
        let preview = frame
            .find_control("Personalization.BootLogoPreview")
            .expect("custom preview control");
        assert_eq!(preview.name, "Boot Logo (GIF)");
        assert_eq!(preview.value.as_deref(), Some("GIF"));
    }

    #[test]
    fn boot_controls_drive_shared_motion_tracks_and_settle_idle() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Personalization,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = PersonalizationView::default();
        view.snapshot.boot_animation_capability = RuntimeCapabilityState::Available;
        view.snapshot.boot_animation_enabled = Some(false);
        view.snapshot.boot_logo_capability = RuntimeCapabilityState::Available;
        view.snapshot.boot_logo_format = Some("JPG".to_owned());
        view.motion.set_animations_allowed(true);

        let t0 = Instant::now();
        view.snapshot.boot_animation_enabled = Some(true);
        view.hovered_id = Some("Personalization.BootLogoBrowse".to_owned());
        view.pressed_id = Some("Personalization.BootLogoBrowse".to_owned());
        view.sync_boot_motion(&ctx, t0);
        assert!(view.next_deadline().is_some());

        let _ = view.poll_pending(t0 + preysense_ui::motion::DURATION_SELECTION);
        assert_eq!(
            view.motion.switch_progress(PERS_BOOT_SWITCH_NODE_ID, true),
            1.0
        );
        assert_eq!(
            view.motion
                .press_scale(PERS_BOOT_BROWSE_NODE_ID, true, false),
            preysense_ui::motion::PRESS_SCALE
        );
        assert!(view.next_deadline().is_none());
    }

    #[test]
    fn boot_logo_tooltip_anchors_to_info_icon_and_avoids_boot_toggle_row() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Personalization,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let tip_size = DipSize::new(196.0, 42.0);
        for theme in [ApplicationTheme::Graphite, ApplicationTheme::Glass] {
            for has_status in [false, true] {
                let mut view = PersonalizationView::default();
                view.snapshot.theme = theme;
                if has_status {
                    view.snapshot.boot_logo_status = Some("Restart to apply".to_owned());
                }
                let (win_size, l) = view.compute_layout(&ctx, 900.0);
                let anchor = boot_logo_tooltip_anchor(l.boot_logo_info_rect, tip_size, win_size);
                let tip_rect = DipRect::new(anchor.x, anchor.y, tip_size.width, tip_size.height);

                assert!(
                    (tip_rect.right() - l.boot_logo_info_rect.right()).abs() < 0.01,
                    "tooltip right edge must align to info icon right edge"
                );
                assert!(
                    (tip_rect.y - (l.boot_logo_info_rect.bottom() + Tooltip::TARGET_GAP)).abs()
                        < 0.01,
                    "tooltip must sit 6 DIP below info icon"
                );
                assert!(
                    tip_rect.intersect(l.boot_toggle_row).is_none(),
                    "tooltip {tip_rect:?} must not overlap boot_toggle_row {:?}",
                    l.boot_toggle_row
                );
                assert!(tip_rect.x >= Tooltip::VIEWPORT_MARGIN);
                assert!(tip_rect.right() <= win_size.width - Tooltip::VIEWPORT_MARGIN);
                assert!(tip_rect.bottom() <= win_size.height - Tooltip::VIEWPORT_MARGIN);
            }
        }
    }
}
