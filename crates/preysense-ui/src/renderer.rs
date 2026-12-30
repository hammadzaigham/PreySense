//! Direct2D 1.1 + DirectWrite renderer with software-capable safe baseline,
//! positively qualified integrated-GPU selection only (zero silent dGPU fallback),
//! cached formats/layouts/brushes/SVG icon geometries, device-loss recovery,
//! dirty-rect invalidation, and zero graphics device allocation in tray-only mode.

use std::collections::{HashMap, VecDeque};

use preysense_platform::windows::Foundation::Numerics::{Matrix3x2, Vector2 as D2D_POINT_2F};
use preysense_platform::windows::Win32::Foundation::{E_FAIL, HWND, RECT};
use preysense_platform::windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2U, D2D_RECT_F, D2D_RECT_U, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE,
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BORDER_MODE_HARD, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_FILL_MODE_ALTERNATE,
    D2D1_FILL_MODE_WINDING, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
#[cfg(any(debug_assertions, feature = "d2d-debug"))]
use preysense_platform::windows::Win32::Graphics::Direct2D::D2D1_DEBUG_LEVEL_INFORMATION;
use preysense_platform::windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_BRUSH_PROPERTIES,
    D2D1_CAP_STYLE_FLAT, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_DASH, D2D1_DASH_STYLE_SOLID,
    D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED,
    D2D1_GAUSSIANBLUR_PROP_BORDER_MODE, D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION,
    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_IMAGE_BRUSH_PROPERTIES, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LAYER_OPTIONS_NONE,
    D2D1_LAYER_PARAMETERS, D2D1_LINE_JOIN_ROUND, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_PRIMITIVE_BLEND_COPY, D2D1_PRIMITIVE_BLEND_SOURCE_OVER,
    D2D1_PROPERTY_TYPE_ENUM, D2D1_PROPERTY_TYPE_FLOAT,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget,
    ID2D1DeviceContext, ID2D1Effect, ID2D1Factory, ID2D1Factory1, ID2D1HwndRenderTarget,
    ID2D1Image, ID2D1Layer, ID2D1LinearGradientBrush, ID2D1PathGeometry, ID2D1RenderTarget,
    ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use preysense_platform::windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_LINE_SPACING_METHOD_UNIFORM,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_FAR,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_TRIMMING_GRANULARITY_NONE,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteFontCollection, IDWriteTextFormat, IDWriteTextLayout, IDWriteTypography,
};
use preysense_platform::windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_DEVICE_REMOVED,
    DXGI_ERROR_DEVICE_RESET, IDXGIFactory1,
};
use preysense_platform::windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits, HDC, InvalidateRect, SRCCOPY, SelectObject,
};
use preysense_platform::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, ICONINFO, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW,
};
use preysense_platform::windows_core::{BOOL, HRESULT, HSTRING, Interface, PCWSTR, w};

use crate::dpi::{DipPoint, DipRect, DipSize, DpiScale, PxRect, PxSize};
use crate::icons::{self, IconDef};
use crate::svg_path::{FillRule, PathCommand};
use crate::theme::Rgba;

/// Direct2D `D2DERR_RECREATE_TARGET` HRESULT (`0x8899000C`).
pub const D2DERR_RECREATE_TARGET: HRESULT = HRESULT(0x8899000Cu32 as i32);

/// Returns opt-in `D2D1_DEBUG_LEVEL_INFORMATION` factory options in debug or
/// `d2d-debug` builds when `PREYSENSE_D2D_DEBUG=1|true|info` is set.
/// Normal release builds compile to `None` with zero runtime overhead.
#[inline]
fn d2d_factory_options() -> Option<*const D2D1_FACTORY_OPTIONS> {
    #[cfg(any(debug_assertions, feature = "d2d-debug"))]
    {
        use std::sync::OnceLock;
        static ENABLED: OnceLock<bool> = OnceLock::new();
        static OPTS: D2D1_FACTORY_OPTIONS = D2D1_FACTORY_OPTIONS {
            debugLevel: D2D1_DEBUG_LEVEL_INFORMATION,
        };
        let on = *ENABLED.get_or_init(|| {
            std::env::var("PREYSENSE_D2D_DEBUG").is_ok_and(|v| {
                let t = v.trim();
                t == "1" || t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("info")
            })
        });
        if on { Some(&OPTS) } else { None }
    }
    #[cfg(not(any(debug_assertions, feature = "d2d-debug")))]
    {
        None
    }
}

/// Overhang metrics returned alongside [`TextMeasurement`] from DirectWrite.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextOverhangMetrics {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// PCI vendor IDs used for positive integrated-adapter qualification.
pub const VENDOR_INTEL: u16 = preysense_defs::pci::INTEL_VENDOR_ID;
pub const VENDOR_AMD: u16 = 0x1002;
pub const VENDOR_NVIDIA: u16 = 0x10DE;
pub const VENDOR_MICROSOFT_WARP: u16 = 0x1414;

/// Maximum cached `IDWriteTextLayout` entries before LRU eviction.
const MAX_TEXT_LAYOUT_CACHE: usize = 256;
const MAX_STYLED_LAYOUT_CACHE: usize = 64;
/// Maximum cached color-wheel BGRA bitmaps (matches `ColorWheelControl.MaxCachedBitmaps`).
const MAX_COLOR_WHEEL_CACHE: usize = 8;
/// Maximum cached linear gradient brushes per attached surface.
const MAX_GRADIENT_BRUSH_CACHE: usize = 8;
/// Maximum cached user-uploaded premultiplied BGRA bitmaps per attached surface (LRU).
const MAX_USER_BITMAP_CACHE: usize = 64;

/// Enumerated DXGI adapter metadata used for integrated-GPU qualification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuAdapterInfo {
    pub adapter_index: u32,
    pub vendor_id: u16,
    pub device_id: u16,
    pub luid: i64,
    pub dedicated_video_memory_bytes: u64,
    pub dedicated_system_memory_bytes: u64,
    pub shared_system_memory_bytes: u64,
    pub description: String,
    pub is_software: bool,
}

impl GpuAdapterInfo {
    /// Positive integrated-adapter qualification rule:
    /// - Rejects software/WARP adapters (`VENDOR_MICROSOFT_WARP` / `DXGI_ADAPTER_FLAG_SOFTWARE`).
    /// - Rejects NVIDIA discrete GPUs (`VENDOR_NVIDIA`).
    /// - Requires known integrated vendor (`VENDOR_INTEL` or `VENDOR_AMD`) AND low dedicated
    ///   VRAM (< 1 GiB — integrated Intel/AMD APUs report tiny carve-out VRAM, whereas discrete
    ///   Intel Arc / AMD Radeon dGPUs report multi-GiB dedicated VRAM!).
    /// - Never relies on `DXGI_GPU_PREFERENCE_MINIMUM_POWER` alone!
    pub fn is_qualified_integrated(&self) -> bool {
        if self.is_software
            || self.vendor_id == VENDOR_MICROSOFT_WARP
            || self.vendor_id == VENDOR_NVIDIA
        {
            return false;
        }
        const MAX_IGPU_DEDICATED_VRAM: u64 = 1024 * 1024 * 1024; // 1 GiB carve-out ceiling
        let known_igpu_vendor = matches!(self.vendor_id, VENDOR_INTEL | VENDOR_AMD);
        if !known_igpu_vendor {
            return false;
        }
        if self.dedicated_video_memory_bytes >= MAX_IGPU_DEDICATED_VRAM {
            return false;
        }
        let lower = self.description.to_ascii_lowercase();
        !(lower.contains("nvidia")
            || lower.contains("geforce")
            || lower.contains("rtx")
            || lower.contains("arc a"))
    }
}

/// Positively selects a qualified integrated adapter, or `None` to stay on software Direct2D.
/// Never falls back silently to a discrete GPU.
pub fn qualify_integrated_adapter(adapters: &[GpuAdapterInfo]) -> Option<&GpuAdapterInfo> {
    adapters.iter().find(|a| a.is_qualified_integrated())
}

/// Returns a qualified integrated adapter ONLY when it is also the primary DXGI adapter
/// (`adapter_index == 0`), because `CreateHwndRenderTarget(D2D1_RENDER_TARGET_TYPE_DEFAULT)`
/// cannot bind explicitly to a non-primary adapter and would otherwise risk waking a dGPU.
pub fn qualify_primary_hwnd_integrated_adapter(
    adapters: &[GpuAdapterInfo],
) -> Option<&GpuAdapterInfo> {
    qualify_integrated_adapter(adapters).filter(|a| a.adapter_index == 0)
}

/// Passive DXGI adapter enumeration (used only when user/policy opts into accelerated mode).
pub fn enumerate_dxgi_adapters() -> Vec<GpuAdapterInfo> {
    let mut out = Vec::new();
    // SAFETY: `CreateDXGIFactory1` creates a standard read-only DXGI enumerator factory.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return out;
    };
    let mut index = 0u32;
    loop {
        // SAFETY: Iterates valid adapter indices until DXGI returns `DXGI_ERROR_NOT_FOUND`.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        // SAFETY: `GetDesc1` reads static metadata without powering up a sleeping dGPU.
        if let Ok(desc) = unsafe { adapter.GetDesc1() } {
            let len = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let description = String::from_utf16_lossy(&desc.Description[..len]);
            let luid =
                ((desc.AdapterLuid.HighPart as i64) << 32) | (desc.AdapterLuid.LowPart as i64);
            let is_software = (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;
            out.push(GpuAdapterInfo {
                adapter_index: index,
                vendor_id: desc.VendorId as u16,
                device_id: desc.DeviceId as u16,
                luid,
                dedicated_video_memory_bytes: desc.DedicatedVideoMemory as u64,
                dedicated_system_memory_bytes: desc.DedicatedSystemMemory as u64,
                shared_system_memory_bytes: desc.SharedSystemMemory as u64,
                description,
                is_software,
            });
        }
        index += 1;
    }
    out
}

/// Active rendering backend selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RendererBackendMode {
    /// Safe baseline: software Direct2D (`D2D1_RENDER_TARGET_TYPE_SOFTWARE`).
    /// Zero D3D11/DXGI device created; zero dGPU wakes.
    #[default]
    Software,
    /// Opt-in hardware acceleration allowed ONLY when a qualified integrated adapter exists.
    QualifiedIntegrated,
}

/// Returns `true` for recoverable Direct2D/DXGI surface or device-loss errors.
pub fn is_device_lost_error(hr: HRESULT) -> bool {
    hr == D2DERR_RECREATE_TARGET || hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET
}

/// Errors produced by `preysense-ui` rendering operations.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("Direct2D/DirectWrite COM error: {0}")]
    Com(#[from] preysense_platform::windows_core::Error),
    #[error("Renderer surface is not attached")]
    NotAttached,
    #[error("Invalid geometry or icon key: {0}")]
    InvalidIcon(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextWeight {
    Normal,
    Medium,
    SemiBold,
    Bold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextAlign {
    Leading,
    Center,
    Trailing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VerticalAlign {
    Top,
    Center,
    Bottom,
}

/// Optional per-range inline formatting applied to a DirectWrite text layout
/// using UTF-16 code-unit offsets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyleSpan {
    pub start_utf16: u32,
    pub length_utf16: u32,
    pub weight: Option<TextWeight>,
    pub italic: bool,
    pub monospace: bool,
    pub font_size: Option<f32>,
    pub color: Option<Rgba>,
}

fn apply_style_spans(layout: &IDWriteTextLayout, total_utf16: u32, spans: &[TextStyleSpan]) {
    static MONO_FAMILY: std::sync::OnceLock<HSTRING> = std::sync::OnceLock::new();
    let mono_family = MONO_FAMILY.get_or_init(|| HSTRING::from("Consolas"));
    for span in spans {
        if span.length_utf16 == 0 || span.start_utf16 >= total_utf16 {
            continue;
        }
        let len = span.length_utf16.min(total_utf16 - span.start_utf16);
        let range = DWRITE_TEXT_RANGE {
            startPosition: span.start_utf16,
            length: len,
        };
        // SAFETY: `range` is clamped within `[0, total_utf16]` of this layout.
        unsafe {
            if let Some(weight) = span.weight {
                let dw_weight = match weight {
                    TextWeight::Normal => DWRITE_FONT_WEIGHT_NORMAL,
                    TextWeight::Medium => DWRITE_FONT_WEIGHT_MEDIUM,
                    TextWeight::SemiBold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    TextWeight::Bold => DWRITE_FONT_WEIGHT_BOLD,
                };
                let _ = layout.SetFontWeight(dw_weight, range);
            }
            if span.italic {
                let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range);
            }
            if span.monospace {
                let _ = layout.SetFontFamilyName(PCWSTR(mono_family.as_ptr()), range);
            }
            if let Some(size) = span.font_size.filter(|s| s.is_finite() && *s > 0.0) {
                let _ = layout.SetFontSize(size, range);
            }
        }
    }
}

/// Resolves `Segoe UI Variable *` to `Segoe UI` on Windows 10 systems where
/// `SegUIVar.ttf` is absent, caching the system font check once per process.
pub fn resolve_font_family<'a>(factory: &IDWriteFactory, requested: &'a str) -> &'a str {
    static HAS_SEGOE_VAR: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if requested.starts_with("Segoe UI Variable") {
        let available = *HAS_SEGOE_VAR.get_or_init(|| {
            let mut collection: Option<IDWriteFontCollection> = None;
            // SAFETY: Queries read-only system font collection for `Segoe UI Variable Text`.
            unsafe {
                if factory
                    .GetSystemFontCollection(&mut collection, false)
                    .is_err()
                {
                    return false;
                }
                let Some(col) = collection else {
                    return false;
                };
                let mut index = 0u32;
                let mut exists = BOOL(0);
                col.FindFamilyName(w!("Segoe UI Variable Text"), &mut index, &mut exists)
                    .is_ok()
                    && exists.as_bool()
            }
        });
        if !available {
            return crate::theme::TypographyTokens::FALLBACK_FONT_FAMILY;
        }
    }
    requested
}

/// Measures wrapped text height with inline DirectWrite style spans using a
/// CPU-only shared DirectWrite factory (no D2D device target required).
pub fn measure_styled_text_height(
    text: &str,
    base_key: &TextFormatKey,
    max_width: f32,
    spans: &[TextStyleSpan],
    line_height: Option<f32>,
) -> Option<f32> {
    if text.is_empty() {
        return Some(0.0);
    }
    // SAFETY: Creates/retrieves a shared stateless DirectWrite factory.
    let factory: IDWriteFactory =
        unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.ok()?;
    let family = HSTRING::from(resolve_font_family(&factory, base_key.family.as_str()));
    let locale = HSTRING::from(base_key.locale.as_str());
    let dw_weight = match base_key.weight {
        TextWeight::Normal => DWRITE_FONT_WEIGHT_NORMAL,
        TextWeight::Medium => DWRITE_FONT_WEIGHT_MEDIUM,
        TextWeight::SemiBold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
        TextWeight::Bold => DWRITE_FONT_WEIGHT_BOLD,
    };
    let wide: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: Strings and buffer remain alive for the DirectWrite calls below.
    let layout = unsafe {
        let format = factory
            .CreateTextFormat(
                PCWSTR(family.as_ptr()),
                None,
                dw_weight,
                if base_key.italic {
                    DWRITE_FONT_STYLE_ITALIC
                } else {
                    DWRITE_FONT_STYLE_NORMAL
                },
                DWRITE_FONT_STRETCH_NORMAL,
                f32::from_bits(base_key.size_dip_bits).max(1.0),
                PCWSTR(locale.as_ptr()),
            )
            .ok()?;
        format
            .SetWordWrapping(if base_key.wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            })
            .ok()?;
        format
            .SetTextAlignment(match base_key.h_align {
                TextAlign::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
                TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextAlign::Trailing => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })
            .ok()?;
        format
            .SetParagraphAlignment(match base_key.v_align {
                VerticalAlign::Top => DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                VerticalAlign::Center => DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                VerticalAlign::Bottom => DWRITE_PARAGRAPH_ALIGNMENT_FAR,
            })
            .ok()?;
        let layout = factory
            .CreateTextLayout(&wide, &format, max_width.max(1.0), 16_384.0)
            .ok()?;
        if let Some(lh) = line_height {
            let _ = layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, lh, lh * 0.8);
        }
        layout
    };
    apply_style_spans(&layout, wide.len() as u32, spans);
    let mut metrics = DWRITE_TEXT_METRICS::default();
    // SAFETY: `metrics` is a valid stack struct receiving layout metrics.
    unsafe { layout.GetMetrics(&mut metrics) }.ok()?;
    Some(metrics.height)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextFormatKey {
    pub family: String,
    pub size_dip_bits: u32,
    pub weight: TextWeight,
    pub italic: bool,
    pub locale: String,
    pub tabular_numerals: bool,
    pub wrap: bool,
    pub h_align: TextAlign,
    pub v_align: VerticalAlign,
    pub ellipsis: bool,
}

impl TextFormatKey {
    pub fn new(family: &str, size_dip: f32, weight: TextWeight, locale: &str) -> Self {
        Self {
            family: family.to_string(),
            size_dip_bits: size_dip.to_bits(),
            weight,
            italic: false,
            locale: locale.to_string(),
            tabular_numerals: false,
            wrap: false,
            h_align: TextAlign::Leading,
            v_align: VerticalAlign::Center,
            ellipsis: false,
        }
    }

    pub fn with_tabular(mut self, enabled: bool) -> Self {
        self.tabular_numerals = enabled;
        self
    }

    pub fn with_wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    pub fn with_align(mut self, h_align: TextAlign, v_align: VerticalAlign) -> Self {
        self.h_align = h_align;
        self.v_align = v_align;
        self
    }

    pub fn with_ellipsis(mut self, ellipsis: bool) -> Self {
        self.ellipsis = ellipsis;
        self
    }

    pub(crate) fn as_spec(&self) -> TextFormatSpec<'_> {
        TextFormatSpec {
            family: self.family.as_str(),
            size_dip_bits: self.size_dip_bits,
            weight: self.weight,
            italic: self.italic,
            locale: self.locale.as_str(),
            tabular_numerals: self.tabular_numerals,
            wrap: self.wrap,
            h_align: self.h_align,
            v_align: self.v_align,
            ellipsis: self.ellipsis,
        }
    }

    fn matches_spec(&self, spec: TextFormatSpec<'_>) -> bool {
        self.size_dip_bits == spec.size_dip_bits
            && self.weight == spec.weight
            && self.italic == spec.italic
            && self.tabular_numerals == spec.tabular_numerals
            && self.wrap == spec.wrap
            && self.h_align == spec.h_align
            && self.v_align == spec.v_align
            && self.ellipsis == spec.ellipsis
            && self.family == spec.family
            && self.locale == spec.locale
    }
}

/// Zero-allocation borrowed text format descriptor used by `preysense-ui` controls
/// during painting and measurement so hot frames perform zero `String` allocations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct TextFormatSpec<'a> {
    pub family: &'a str,
    pub size_dip_bits: u32,
    pub weight: TextWeight,
    pub italic: bool,
    pub locale: &'a str,
    pub tabular_numerals: bool,
    pub wrap: bool,
    pub h_align: TextAlign,
    pub v_align: VerticalAlign,
    pub ellipsis: bool,
}

impl<'a> TextFormatSpec<'a> {
    pub const fn new(family: &'a str, size_dip: f32, weight: TextWeight, locale: &'a str) -> Self {
        Self {
            family,
            size_dip_bits: size_dip.to_bits(),
            weight,
            italic: false,
            locale,
            tabular_numerals: false,
            wrap: false,
            h_align: TextAlign::Leading,
            v_align: VerticalAlign::Center,
            ellipsis: false,
        }
    }

    pub const fn with_tabular(mut self, enabled: bool) -> Self {
        self.tabular_numerals = enabled;
        self
    }

    pub const fn with_wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    pub const fn with_align(mut self, h_align: TextAlign, v_align: VerticalAlign) -> Self {
        self.h_align = h_align;
        self.v_align = v_align;
        self
    }

    pub const fn with_ellipsis(mut self, ellipsis: bool) -> Self {
        self.ellipsis = ellipsis;
        self
    }

    fn to_owned_key(self) -> TextFormatKey {
        TextFormatKey {
            family: self.family.to_string(),
            size_dip_bits: self.size_dip_bits,
            weight: self.weight,
            italic: self.italic,
            locale: self.locale.to_string(),
            tabular_numerals: self.tabular_numerals,
            wrap: self.wrap,
            h_align: self.h_align,
            v_align: self.v_align,
            ellipsis: self.ellipsis,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct TextLayoutKey {
    text: String,
    format: TextFormatKey,
    max_w_bits: u32,
    max_h_bits: u32,
    line_height_bits: Option<u32>,
}

impl TextLayoutKey {
    fn matches_spec(
        &self,
        text: &str,
        spec: TextFormatSpec<'_>,
        max_w_bits: u32,
        max_h_bits: u32,
        line_height_bits: Option<u32>,
    ) -> bool {
        self.max_w_bits == max_w_bits
            && self.max_h_bits == max_h_bits
            && self.line_height_bits == line_height_bits
            && self.text == text
            && self.format.matches_spec(spec)
    }
}

fn hash_text_format_spec(spec: TextFormatSpec<'_>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    spec.hash(&mut hasher);
    hasher.finish()
}

fn hash_text_layout_spec(
    text: &str,
    spec: TextFormatSpec<'_>,
    max_w_bits: u32,
    max_h_bits: u32,
    line_height_bits: Option<u32>,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    spec.hash(&mut hasher);
    max_w_bits.hash(&mut hasher);
    max_h_bits.hash(&mut hasher);
    line_height_bits.hash(&mut hasher);
    hasher.finish()
}

/// Measured text bounds returned by `DirectWriteTextMeasurer`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextMeasurement {
    pub width: f32,
    pub height: f32,
    pub line_count: u32,
}

#[derive(Debug)]
struct CachedLayoutEntry {
    key: TextLayoutKey,
    layout: IDWriteTextLayout,
    measurement: Option<TextMeasurement>,
    last_used: u64,
}

impl CachedLayoutEntry {
    fn measure(&mut self) -> Result<TextMeasurement, RenderError> {
        if let Some(cached) = self.measurement {
            return Ok(cached);
        }
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: `metrics` is a valid mutable stack struct receiving layout metrics.
        unsafe {
            self.layout.GetMetrics(&mut metrics)?;
        }
        let measured = TextMeasurement {
            width: metrics.widthIncludingTrailingWhitespace.max(metrics.width),
            height: metrics.height,
            line_count: metrics.lineCount,
        };
        self.measurement = Some(measured);
        Ok(measured)
    }
}

/// Factory-only DirectWrite helper (creates NO GPU device / HWND surface).
/// Safe for single-pass `SizeToContent="Height"` layout measurement and headless tests.
#[derive(Debug)]
pub struct DirectWriteTextCache {
    factory: IDWriteFactory,
    tabular_typography: IDWriteTypography,
    formats: HashMap<u64, Vec<(TextFormatKey, IDWriteTextFormat)>>,
    format_count: usize,
    layouts: HashMap<u64, Vec<CachedLayoutEntry>>,
    layout_tick: u64,
    layout_count: usize,
    utf16_scratch: Vec<u16>,
}

impl DirectWriteTextCache {
    pub fn new() -> Result<Self, RenderError> {
        // SAFETY: `DWriteCreateFactory` with `DWRITE_FACTORY_TYPE_SHARED` returns a safe COM factory,
        // and we create one reusable `tnum` typography object for all tabular numeric layouts.
        let (factory, tabular_typography) = unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let typo = factory.CreateTypography()?;
            typo.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            (factory, typo)
        };
        Ok(Self {
            factory,
            tabular_typography,
            formats: HashMap::new(),
            format_count: 0,
            layouts: HashMap::new(),
            layout_tick: 0,
            layout_count: 0,
            utf16_scratch: Vec::new(),
        })
    }

    pub fn cached_format_count(&self) -> usize {
        self.format_count
    }

    pub fn cached_layout_count(&self) -> usize {
        self.layout_count
    }

    pub fn clear_layouts(&mut self) {
        self.layouts.clear();
        self.layouts.shrink_to_fit();
        self.layout_tick = 0;
        self.layout_count = 0;
        self.utf16_scratch.clear();
        self.utf16_scratch.shrink_to_fit();
    }

    pub(crate) fn get_or_create_format_spec(
        &mut self,
        spec: TextFormatSpec<'_>,
    ) -> Result<&IDWriteTextFormat, RenderError> {
        let hash = hash_text_format_spec(spec);
        let found_idx = self
            .formats
            .get(&hash)
            .and_then(|bucket| bucket.iter().position(|(k, _)| k.matches_spec(spec)));
        if let Some(idx) = found_idx {
            return Ok(&self.formats.get(&hash).expect("bucket exists")[idx].1);
        }

        let family = HSTRING::from(resolve_font_family(&self.factory, spec.family));
        let locale = HSTRING::from(spec.locale);
        let weight = match spec.weight {
            TextWeight::Normal => DWRITE_FONT_WEIGHT_NORMAL,
            TextWeight::Medium => DWRITE_FONT_WEIGHT_MEDIUM,
            TextWeight::SemiBold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TextWeight::Bold => DWRITE_FONT_WEIGHT_BOLD,
        };
        let style = if spec.italic {
            DWRITE_FONT_STYLE_ITALIC
        } else {
            DWRITE_FONT_STYLE_NORMAL
        };
        let size = f32::from_bits(spec.size_dip_bits).max(1.0);
        // SAFETY: Valid HSTRING pointers live across the call; `None` selects system font collection.
        let format = unsafe {
            self.factory.CreateTextFormat(
                &family,
                None,
                weight,
                style,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                &locale,
            )?
        };
        // SAFETY: Setting alignment/wrapping/trimming flags on a freshly created format is safe.
        unsafe {
            format.SetWordWrapping(if spec.wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            })?;
            format.SetTextAlignment(match spec.h_align {
                TextAlign::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
                TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextAlign::Trailing => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            format.SetParagraphAlignment(match spec.v_align {
                VerticalAlign::Top => DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                VerticalAlign::Center => DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                VerticalAlign::Bottom => DWRITE_PARAGRAPH_ALIGNMENT_FAR,
            })?;
            if spec.ellipsis {
                let sign = self.factory.CreateEllipsisTrimmingSign(&format)?;
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                format.SetTrimming(&trim, &sign)?;
            } else {
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_NONE,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                format.SetTrimming(&trim, None)?;
            }
        }
        let bucket = self.formats.entry(hash).or_default();
        bucket.push((spec.to_owned_key(), format));
        self.format_count += 1;
        Ok(&bucket.last().expect("pushed").1)
    }

    pub fn get_or_create_format(
        &mut self,
        key: &TextFormatKey,
    ) -> Result<IDWriteTextFormat, RenderError> {
        self.get_or_create_format_spec(key.as_spec()).cloned()
    }

    // Styled layouts also need the same UTF-16 scratch space, tabular figures and line
    // spacing. Give them a separate layout so their brushes never affect plain text.
    fn create_layout(
        &mut self,
        text: &str,
        spec: TextFormatSpec<'_>,
        max_width: f32,
        max_height: f32,
        line_height: Option<f32>,
    ) -> Result<(IDWriteTextLayout, u32), RenderError> {
        let format = self.get_or_create_format_spec(spec)?.clone();
        let mut stack_wide = [0u16; 128];
        let wide: &[u16] = if text.len() <= stack_wide.len() {
            let mut n = 0usize;
            for code in text.encode_utf16() {
                stack_wide[n] = code;
                n += 1;
            }
            &stack_wide[..n]
        } else {
            self.utf16_scratch.clear();
            self.utf16_scratch.extend(text.encode_utf16());
            &self.utf16_scratch
        };
        // SAFETY: `wide` slice is valid for the duration of `CreateTextLayout`; DirectWrite copies it.
        let layout = unsafe {
            self.factory
                .CreateTextLayout(wide, &format, max_width.max(0.0), max_height.max(0.0))?
        };
        if spec.tabular_numerals && !wide.is_empty() {
            // SAFETY: Applies cached `tnum` OpenType typography feature over the full string.
            unsafe {
                layout.SetTypography(
                    &self.tabular_typography,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: wide.len() as u32,
                    },
                )?;
            }
        }
        if let Some(lh) = line_height {
            // SAFETY: Sets uniform line spacing once on creation (part of the cache key).
            unsafe {
                layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, lh, lh * 0.8)?;
            }
        }
        Ok((layout, wide.len() as u32))
    }

    fn get_or_create_layout_entry_spec(
        &mut self,
        text: &str,
        spec: TextFormatSpec<'_>,
        max_width: f32,
        max_height: f32,
        line_height: Option<f32>,
    ) -> Result<&mut CachedLayoutEntry, RenderError> {
        let max_w_bits = max_width.to_bits();
        let max_h_bits = max_height.to_bits();
        let line_height_bits = line_height.map(f32::to_bits);
        let hash = hash_text_layout_spec(text, spec, max_w_bits, max_h_bits, line_height_bits);
        self.layout_tick = self.layout_tick.wrapping_add(1);
        let found_idx = self.layouts.get(&hash).and_then(|bucket| {
            bucket.iter().position(|e| {
                e.key
                    .matches_spec(text, spec, max_w_bits, max_h_bits, line_height_bits)
            })
        });
        if let Some(idx) = found_idx {
            let entry = &mut self.layouts.get_mut(&hash).expect("bucket exists")[idx];
            entry.last_used = self.layout_tick;
            return Ok(entry);
        }

        let (layout, _) = self.create_layout(text, spec, max_width, max_height, line_height)?;
        // Search only on a full-cache miss. Hits never scan or shift the LRU list.
        if self.layout_count >= MAX_TEXT_LAYOUT_CACHE
            && let Some((oldest_hash, index, _)) = self.layouts.iter()
                .flat_map(|(&hash, bucket)| bucket.iter().enumerate()
                    .map(move |(i, entry)| (hash, i, entry.last_used)))
                .min_by_key(|&(_, _, tick)| tick)
            && let Some(bucket) = self.layouts.get_mut(&oldest_hash)
        {
            bucket.swap_remove(index);
            self.layout_count -= 1;
            if bucket.is_empty() {
                self.layouts.remove(&oldest_hash);
            }
        }
        let layout_key = TextLayoutKey {
            text: text.to_string(),
            format: spec.to_owned_key(),
            max_w_bits,
            max_h_bits,
            line_height_bits,
        };
        let bucket = self.layouts.entry(hash).or_default();
        bucket.push(CachedLayoutEntry {
            key: layout_key,
            layout,
            measurement: None,
            last_used: self.layout_tick,
        });
        self.layout_count += 1;
        Ok(bucket.last_mut().expect("pushed"))
    }

    pub(crate) fn get_or_create_layout_spec(
        &mut self,
        text: &str,
        spec: TextFormatSpec<'_>,
        max_width: f32,
        max_height: f32,
        line_height: Option<f32>,
    ) -> Result<&IDWriteTextLayout, RenderError> {
        let entry =
            self.get_or_create_layout_entry_spec(text, spec, max_width, max_height, line_height)?;
        Ok(&entry.layout)
    }

    pub fn get_or_create_layout(
        &mut self,
        text: &str,
        key: &TextFormatKey,
        max_width: f32,
        max_height: f32,
    ) -> Result<IDWriteTextLayout, RenderError> {
        self.get_or_create_layout_spec(text, key.as_spec(), max_width, max_height, None)
            .cloned()
    }

    pub(crate) fn measure_text_spec(
        &mut self,
        text: &str,
        spec: TextFormatSpec<'_>,
        max_width: f32,
        max_height: f32,
        line_height: Option<f32>,
    ) -> Result<TextMeasurement, RenderError> {
        let entry =
            self.get_or_create_layout_entry_spec(text, spec, max_width, max_height, line_height)?;
        entry.measure()
    }

    /// Measures text with optional uniform line height (e.g., 20 DIP for `PortraitGameCard`).
    pub fn measure_text(
        &mut self,
        text: &str,
        key: &TextFormatKey,
        max_width: f32,
        max_height: f32,
        line_height: Option<f32>,
    ) -> Result<TextMeasurement, RenderError> {
        self.measure_text_spec(text, key.as_spec(), max_width, max_height, line_height)
    }

    /// Returns exact DirectWrite layout metrics and visible glyph overhang extents.
    pub fn measure_text_with_overhangs(
        &mut self,
        text: &str,
        key: &TextFormatKey,
        max_width: f32,
        max_height: f32,
        line_height: Option<f32>,
    ) -> Result<(TextMeasurement, TextOverhangMetrics), RenderError> {
        let entry = self.get_or_create_layout_entry_spec(
            text,
            key.as_spec(),
            max_width,
            max_height,
            line_height,
        )?;
        let measured = entry.measure()?;
        // SAFETY: The cached DirectWrite layout is valid for this call.
        let overhang = unsafe { entry.layout.GetOverhangMetrics()? };
        Ok((
            measured,
            TextOverhangMetrics {
                left: overhang.left,
                top: overhang.top,
                right: overhang.right,
                bottom: overhang.bottom,
            },
        ))
    }
}

/// Bounded 8-entry BGRA32 HSV color-wheel bitmap cache (matches `ColorWheelControl.cs`).
#[derive(Debug, Default)]
pub struct ColorWheelBitmapCache {
    entries: HashMap<(u32, u32, u32), Vec<u8>>,
    order: VecDeque<(u32, u32, u32)>,
}

impl ColorWheelBitmapCache {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Releases all cached color-wheel bitmaps and shrinks backing allocations.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
        self.order.clear();
        self.order.shrink_to_fit();
    }

    pub fn get_or_render(&mut self, width_px: u32, height_px: u32, radius_px: f32) -> &[u8] {
        let key = (width_px, height_px, (radius_px * 100.0).round() as u32);
        if !self.entries.contains_key(&key) {
            let w = width_px.max(1) as usize;
            let h = height_px.max(1) as usize;
            let cx = w as f64 * 0.5;
            let cy = h as f64 * 0.5;
            let rad = radius_px.max(1.0) as f64;
            let rad_sq = rad * rad;
            let mut pixels = vec![0u8; w * h * 4];
            for y in 0..h {
                let dy = y as f64 - cy;
                let dy_sq = dy * dy;
                for x in 0..w {
                    let dx = x as f64 - cx;
                    let dist_sq = dx * dx + dy_sq;
                    if dist_sq > rad_sq {
                        continue;
                    }
                    let dist = dist_sq.sqrt();
                    let mut angle = dy.atan2(dx);
                    if angle < 0.0 {
                        angle += core::f64::consts::TAU;
                    }
                    let hue = angle * 180.0 / core::f64::consts::PI;
                    let sat = (dist / rad).clamp(0.0, 1.0);
                    let rgb = Rgba::from_hsv(hue, sat, 1.0);
                    let alpha = if dist > rad - 1.5 {
                        (((rad - dist) / 1.5) * 255.0).clamp(0.0, 255.0).round() as u8
                    } else {
                        255
                    };
                    let idx = (y * w + x) * 4;
                    // Premultiplied BGRA for Direct2D bitmap upload.
                    let af = alpha as f32 / 255.0;
                    pixels[idx] = (rgb.b as f32 * af).round() as u8;
                    pixels[idx + 1] = (rgb.g as f32 * af).round() as u8;
                    pixels[idx + 2] = (rgb.r as f32 * af).round() as u8;
                    pixels[idx + 3] = alpha;
                }
            }
            if self.entries.len() >= MAX_COLOR_WHEEL_CACHE
                && let Some(oldest) = self.order.pop_front()
            {
                self.entries.remove(&oldest);
            }
            self.order.push_back(key);
            self.entries.insert(key, pixels);
        }
        self.entries.get(&key).map(Vec::as_slice).unwrap_or(&[])
    }
}

type CachedIconGeometry = (ID2D1PathGeometry, (f32, f32, f32, f32));

// Layout drawing effects own target-specific brushes, so keep them with the surface.
struct StyledLayout {
    key: TextLayoutKey,
    spans: Vec<TextStyleSpan>,
    layout: IDWriteTextLayout,
}

/// Active Direct2D surface attached to a visible HWND.
/// Dropped completely when the window hides/closes so tray mode holds ZERO GPU surfaces.
struct AttachedSurface {
    hwnd: HWND,
    target: ID2D1RenderTarget,
    hwnd_target: Option<ID2D1HwndRenderTarget>,
    transparent: bool,
    pixel_size: PxSize,
    dpi: DpiScale,
    solid_brush: ID2D1SolidColorBrush,
    last_brush_color: Rgba,
    styled_brushes: HashMap<Rgba, ID2D1SolidColorBrush>,
    styled_layouts: VecDeque<StyledLayout>,
    gradient_brushes: Vec<(Vec<(u32, Rgba)>, ID2D1LinearGradientBrush)>,
    geometries: HashMap<&'static str, CachedIconGeometry>,
    wheel_bitmaps: HashMap<(u32, u32, u32), ID2D1Bitmap>,
    shadow_bitmaps: HashMap<(u32, u32, u32, u32), ID2D1Bitmap>,
    user_bitmaps: HashMap<u64, (u32, u32, u64, ID2D1Bitmap)>,
    user_bitmap_tick: u64,
    app_icon_bitmap: Option<Option<ID2D1Bitmap>>,
    round_stroke: ID2D1StrokeStyle,
    dashed_stroke: ID2D1StrokeStyle,
    opacity_layer: Option<ID2D1Layer>,
    blur_effect: Option<Option<ID2D1Effect>>,
    blur_scratch: Option<(u32, u32, bool, u32, u32, ID2D1Bitmap)>,
    active_layer_depth: u32,
}

impl AttachedSurface {
    #[inline]
    fn prepare_brush(&mut self, color: Rgba) {
        if self.last_brush_color != color {
            self.last_brush_color = color;
            let c = d2d_color(color);
            // SAFETY: Updates color on the live reusable solid brush owned by this render target.
            unsafe { self.solid_brush.SetColor(&c) };
        }
    }
}

/// Lazy Direct2D 1.1 + DirectWrite dashboard renderer.
///
/// Constructing `DashboardRenderer::new` allocates NO graphics device, NO render target,
/// NO texture cache, and NO DirectWrite factory — safe during tray-only mode!
pub struct DashboardRenderer {
    backend_mode: RendererBackendMode,
    qualified_adapter: Option<GpuAdapterInfo>,
    d2d_factory: Option<ID2D1Factory1>,
    text_cache: Option<DirectWriteTextCache>,
    surface: Option<AttachedSurface>,
    wheel_cache: ColorWheelBitmapCache,
    transform_stack: Vec<Matrix3x2>,
    print_dc: Option<HDC>,
}

impl core::fmt::Debug for DashboardRenderer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DashboardRenderer")
            .field("backend_mode", &self.backend_mode)
            .field("has_surface", &self.surface.is_some())
            .field("has_d2d_factory", &self.d2d_factory.is_some())
            .field("has_text_cache", &self.text_cache.is_some())
            .finish()
    }
}

impl DashboardRenderer {
    /// Creates a completely dormant renderer (zero GPU/COM allocations until first attach).
    pub fn new(requested_mode: RendererBackendMode) -> Self {
        Self {
            backend_mode: requested_mode,
            qualified_adapter: None,
            d2d_factory: None,
            text_cache: None,
            surface: None,
            wheel_cache: ColorWheelBitmapCache::default(),
            transform_stack: Vec::new(),
            print_dc: None,
        }
    }

    /// Scopes a transient `WM_PRINTCLIENT` GDI DC override for `PrintWindow` captures.
    pub(crate) fn set_print_dc(&mut self, hdc: Option<HDC>) {
        self.print_dc = hdc;
    }

    pub fn backend_mode(&self) -> RendererBackendMode {
        self.backend_mode
    }

    pub fn has_surface(&self) -> bool {
        self.surface.is_some()
    }

    pub fn qualified_adapter(&self) -> Option<&GpuAdapterInfo> {
        self.qualified_adapter.as_ref()
    }

    pub fn wheel_cache_mut(&mut self) -> &mut ColorWheelBitmapCache {
        &mut self.wheel_cache
    }

    /// Lazily initializes the DirectWrite text cache without creating a render target.
    pub fn text_cache_mut(&mut self) -> Result<&mut DirectWriteTextCache, RenderError> {
        if self.text_cache.is_none() {
            self.text_cache = Some(DirectWriteTextCache::new()?);
        }
        Ok(self.text_cache.as_mut().unwrap())
    }

    /// Releases the HWND render target, all device-dependent brushes/geometries,
    /// cached color-wheel bitmaps, and cached DirectWrite text layouts.
    /// Call on window hide/close so tray-only mode retains zero graphics surfaces.
    pub fn release_surface(&mut self) {
        self.surface = None;
        self.wheel_cache.clear();
        if let Some(ref mut tc) = self.text_cache {
            tc.clear_layouts();
        }
        self.transform_stack.clear();
    }

    /// Full teardown releasing factories and caches as well.
    pub fn release_all(&mut self) {
        self.surface = None;
        self.text_cache = None;
        self.d2d_factory = None;
        self.wheel_cache.clear();
        self.transform_stack.clear();
        self.transform_stack.shrink_to_fit();
    }

    /// Ensures factories + HWND render target exist for `hwnd`.
    pub fn attach_window(
        &mut self,
        hwnd: HWND,
        size_px: PxSize,
        dpi: DpiScale,
        transparent: bool,
    ) -> Result<(), RenderError> {
        if self.d2d_factory.is_none() {
            // SAFETY: Creates a standard single-threaded Direct2D 1.1 factory.
            let factory: ID2D1Factory1 = unsafe {
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, d2d_factory_options())?
            };
            self.d2d_factory = Some(factory);
        }
        let _ = self.text_cache_mut()?;

        let rt_type = match self.backend_mode {
            RendererBackendMode::Software => D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            RendererBackendMode::QualifiedIntegrated => {
                if self.qualified_adapter.is_none() {
                    let adapters = enumerate_dxgi_adapters();
                    self.qualified_adapter =
                        qualify_primary_hwnd_integrated_adapter(&adapters).cloned();
                }
                if self.qualified_adapter.is_some() {
                    D2D1_RENDER_TARGET_TYPE_DEFAULT
                } else {
                    // Never fall back silently to a discrete GPU — stay on software baseline.
                    self.backend_mode = RendererBackendMode::Software;
                    D2D1_RENDER_TARGET_TYPE_SOFTWARE
                }
            }
        };

        let factory = self.d2d_factory.as_ref().unwrap();
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: rt_type,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: if transparent {
                    D2D1_ALPHA_MODE_PREMULTIPLIED
                } else {
                    D2D1_ALPHA_MODE_IGNORE
                },
            },
            dpiX: dpi.dpi_x as f32,
            dpiY: dpi.dpi_y as f32,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: size_px.width.max(1) as u32,
                height: size_px.height.max(1) as u32,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        // SAFETY: `hwnd` is a live window handle owned by the caller; props are valid stack structs.
        let target = unsafe { factory.CreateHwndRenderTarget(&props, &hwnd_props)? };
        // SAFETY: ClearType for opaque targets; Grayscale for transparent Glass acrylic surfaces.
        unsafe {
            target.SetTextAntialiasMode(if transparent {
                D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE
            } else {
                D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE
            });
        }

        let round_props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
        };
        let dash_props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_FLAT,
            endCap: D2D1_CAP_STYLE_FLAT,
            dashCap: D2D1_CAP_STYLE_FLAT,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_DASH,
            dashOffset: 0.0,
        };
        // SAFETY: Creating stroke styles on the live Direct2D factory is safe.
        let round_stroke = unsafe { ID2D1Factory::CreateStrokeStyle(factory, &round_props, None)? };
        // SAFETY: Same as above for dashed fan-curve factory reference pen.
        let dashed_stroke = unsafe { ID2D1Factory::CreateStrokeStyle(factory, &dash_props, None)? };
        let init_color = Rgba::WHITE;
        let init_d2d = d2d_color(init_color);
        // SAFETY: Creates one reusable solid-color brush on the live render target.
        let solid_brush = unsafe { target.CreateSolidColorBrush(&init_d2d, None)? };
        let clamped_px = PxSize {
            width: size_px.width.max(1),
            height: size_px.height.max(1),
        };

        let base_target: ID2D1RenderTarget = target.clone().into();
        self.surface = Some(AttachedSurface {
            hwnd,
            target: base_target,
            hwnd_target: Some(target),
            transparent,
            pixel_size: clamped_px,
            dpi,
            solid_brush,
            last_brush_color: init_color,
            styled_brushes: HashMap::new(),
            styled_layouts: VecDeque::new(),
            gradient_brushes: Vec::new(),
            geometries: HashMap::new(),
            wheel_bitmaps: HashMap::new(),
            shadow_bitmaps: HashMap::new(),
            user_bitmaps: HashMap::new(),
            user_bitmap_tick: 0,
            app_icon_bitmap: None,
            round_stroke,
            dashed_stroke,
            opacity_layer: None,
            blur_effect: None,
            blur_scratch: None,
            active_layer_depth: 0,
        });
        Ok(())
    }

    pub fn resize(&mut self, size_px: PxSize, dpi: DpiScale) -> Result<(), RenderError> {
        let Some(surf) = &mut self.surface else {
            return Ok(());
        };
        let clamped_px = PxSize {
            width: size_px.width.max(1),
            height: size_px.height.max(1),
        };
        if surf.pixel_size == clamped_px && surf.dpi == dpi {
            return Ok(());
        }
        let sz = D2D_SIZE_U {
            width: clamped_px.width as u32,
            height: clamped_px.height as u32,
        };
        // SAFETY: Updates DPI and target pixel size on the active `ID2D1HwndRenderTarget`.
        unsafe {
            if surf.dpi != dpi {
                surf.target.SetDpi(dpi.dpi_x as f32, dpi.dpi_y as f32);
            }
            if surf.pixel_size != clamped_px
                && let Some(hwnd_rt) = surf.hwnd_target.as_ref()
            {
                hwnd_rt.Resize(&sz)?;
            }
        }
        surf.pixel_size = clamped_px;
        surf.dpi = dpi;
        Ok(())
    }

    fn render_frame_to_dc<F>(
        &mut self,
        hwnd: HWND,
        hdc: HDC,
        size_px: PxSize,
        dpi: DpiScale,
        clear_color: Rgba,
        draw: &mut F,
    ) -> Result<(), RenderError>
    where
        F: FnMut(&mut Canvas<'_>) -> Result<(), RenderError>,
    {
        if self.d2d_factory.is_none() {
            // SAFETY: Creates a standard single-threaded Direct2D 1.1 factory.
            let factory: ID2D1Factory1 = unsafe {
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, d2d_factory_options())?
            };
            self.d2d_factory = Some(factory);
        }
        let _ = self.text_cache_mut()?;
        let w = size_px.width.max(1);
        let h = size_px.height.max(1);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = core::ptr::null_mut();
        // SAFETY: Creates a temporary 32-bpp BGRA DIB section + memory DC guaranteed
        // compatible with `ID2D1DCRenderTarget::BindDC`, cleaned up before return.
        let (dib_dc, dib_bmp, old_obj) = unsafe {
            let mem_dc = CreateCompatibleDC(Some(hdc));
            if mem_dc.is_invalid() {
                return Err(RenderError::Com(
                    preysense_platform::windows_core::Error::from(E_FAIL),
                ));
            }
            let bmp = match CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                Ok(b) => b,
                Err(err) => {
                    let _ = DeleteDC(mem_dc);
                    return Err(RenderError::Com(err));
                }
            };
            let prev = SelectObject(mem_dc, bmp.into());
            (mem_dc, bmp, prev)
        };

        let render_result = (|| -> Result<(), RenderError> {
            let factory = self.d2d_factory.as_ref().ok_or(RenderError::NotAttached)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: if self.backend_mode == RendererBackendMode::Software {
                    D2D1_RENDER_TARGET_TYPE_SOFTWARE
                } else {
                    D2D1_RENDER_TARGET_TYPE_DEFAULT
                },
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi.dpi_x as f32,
                dpiY: dpi.dpi_y as f32,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            // SAFETY: Creates a transient DC render target bound to our 32-bpp BGRA DIB DC.
            let dc_target: ID2D1DCRenderTarget = unsafe { factory.CreateDCRenderTarget(&props)? };
            let rc = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            // SAFETY: `dib_dc` holds our freshly created `w x h` 32-bpp BGRA DIB section.
            unsafe {
                dc_target.BindDC(dib_dc, &rc)?;
                dc_target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            }
            let round_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                dashStyle: D2D1_DASH_STYLE_SOLID,
                dashOffset: 0.0,
            };
            let dash_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_FLAT,
                endCap: D2D1_CAP_STYLE_FLAT,
                dashCap: D2D1_CAP_STYLE_FLAT,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                dashStyle: D2D1_DASH_STYLE_DASH,
                dashOffset: 0.0,
            };
            // SAFETY: Creates stroke styles and reusable brush on the live DC target.
            let round_stroke =
                unsafe { ID2D1Factory::CreateStrokeStyle(factory, &round_props, None)? };
            // SAFETY: Creates dashed stroke style on the live Direct2D factory.
            let dashed_stroke =
                unsafe { ID2D1Factory::CreateStrokeStyle(factory, &dash_props, None)? };
            let init_color = Rgba::WHITE;
            let init_d2d = d2d_color(init_color);
            // SAFETY: Creates a reusable solid-color brush on the live DC render target.
            let solid_brush = unsafe { dc_target.CreateSolidColorBrush(&init_d2d, None)? };
            let base_target: ID2D1RenderTarget = dc_target.into();
            let mut temp_surface = AttachedSurface {
                hwnd,
                target: base_target,
                hwnd_target: None,
                transparent: false,
                pixel_size: PxSize {
                    width: w,
                    height: h,
                },
                dpi,
                solid_brush,
                last_brush_color: init_color,
                styled_brushes: HashMap::new(),
                styled_layouts: VecDeque::new(),
                gradient_brushes: Vec::new(),
                geometries: HashMap::new(),
                wheel_bitmaps: HashMap::new(),
                shadow_bitmaps: HashMap::new(),
                user_bitmaps: HashMap::new(),
                user_bitmap_tick: 0,
                app_icon_bitmap: None,
                round_stroke,
                dashed_stroke,
                opacity_layer: None,
                blur_effect: None,
                blur_scratch: None,
                active_layer_depth: 0,
            };
            let text_cache = self.text_cache.as_mut().ok_or(RenderError::NotAttached)?;
            self.transform_stack.clear();
            // SAFETY: Paired `BeginDraw` / `EndDraw` on the transient DC render target.
            unsafe {
                temp_surface.target.BeginDraw();
                temp_surface.target.SetTransform(&Matrix3x2::identity());
                let c = d2d_color(clear_color.with_alpha(255));
                temp_surface.target.Clear(Some(&c));
            }
            let mut canvas = Canvas {
                factory,
                surface: &mut temp_surface,
                text_cache,
                wheel_cache: &mut self.wheel_cache,
                transform_stack: &mut self.transform_stack,
            };
            let draw_res = draw(&mut canvas);
            // SAFETY: Always balance `BeginDraw` with `EndDraw`.
            let end_res = unsafe { temp_surface.target.EndDraw(None, None) };
            if let Err(err) = end_res {
                return Err(RenderError::Com(err));
            }
            draw_res
        })();

        if render_result.is_ok() {
            // SAFETY: Copies the finished `w x h` Direct2D DIB frame into the caller's print DC.
            unsafe {
                let _ = BitBlt(hdc, 0, 0, w, h, Some(dib_dc), 0, 0, SRCCOPY);
            }
        }
        // SAFETY: Always restores prior bitmap and frees temporary GDI DIB + memory DC.
        unsafe {
            let _ = SelectObject(dib_dc, old_obj);
            let _ = DeleteObject(dib_bmp.into());
            let _ = DeleteDC(dib_dc);
        }
        render_result
    }

    /// Executes a frame draw closure with automatic `D2DERR_RECREATE_TARGET` /
    /// `DXGI_ERROR_DEVICE_REMOVED` recovery.
    pub fn render_frame<F>(
        &mut self,
        hwnd: HWND,
        size_px: PxSize,
        dpi: DpiScale,
        transparent: bool,
        clear_color: Rgba,
        mut draw: F,
    ) -> Result<(), RenderError>
    where
        F: FnMut(&mut Canvas<'_>) -> Result<(), RenderError>,
    {
        if let Some(hdc) = self.print_dc {
            return self.render_frame_to_dc(hwnd, hdc, size_px, dpi, clear_color, &mut draw);
        }
        if self.surface.is_none()
            || self
                .surface
                .as_ref()
                .is_some_and(|s| s.transparent != transparent || s.hwnd != hwnd)
        {
            self.attach_window(hwnd, size_px, dpi, transparent)?;
        } else {
            // Re-entrant `SetWindowPos` inside `on_event` can skip `WM_SIZE` via `try_borrow_mut`;
            // keep the render target strictly matched to the live client size and DPI before draw.
            self.resize(size_px, dpi)?;
        }

        let hr = self.try_draw_once(clear_color, &mut draw);
        match hr {
            Ok(()) => Ok(()),
            Err(RenderError::Com(err)) if is_device_lost_error(err.code()) => {
                // Device/surface loss recovery: drop brushes/target and recreate once.
                self.release_surface();
                self.attach_window(hwnd, size_px, dpi, transparent)?;
                self.try_draw_once(clear_color, &mut draw)
            }
            Err(e) => Err(e),
        }
    }

    fn try_draw_once<F>(&mut self, clear_color: Rgba, draw: &mut F) -> Result<(), RenderError>
    where
        F: FnMut(&mut Canvas<'_>) -> Result<(), RenderError>,
    {
        let factory = self.d2d_factory.as_ref().ok_or(RenderError::NotAttached)?;
        let surf = self.surface.as_mut().ok_or(RenderError::NotAttached)?;
        let text_cache = self.text_cache.as_mut().ok_or(RenderError::NotAttached)?;
        self.transform_stack.clear();

        // SAFETY: Paired `BeginDraw` / `EndDraw` on the single-threaded render target.
        unsafe {
            surf.target.BeginDraw();
            surf.target.SetTransform(&Matrix3x2::identity());
            let c = d2d_color(clear_color);
            surf.target.Clear(Some(&c));
        }

        let mut canvas = Canvas {
            factory,
            surface: surf,
            text_cache,
            wheel_cache: &mut self.wheel_cache,
            transform_stack: &mut self.transform_stack,
        };
        let draw_res = draw(&mut canvas);

        // SAFETY: Always call `EndDraw` to balance `BeginDraw`, even if `draw` returned an error.
        let end_res = unsafe { surf.target.EndDraw(None, None) };
        if let Err(err) = end_res {
            return Err(RenderError::Com(err));
        }
        draw_res
    }
}

/// Immediate frame drawing surface scoped inside `DashboardRenderer::render_frame`.
pub struct Canvas<'a> {
    factory: &'a ID2D1Factory1,
    surface: &'a mut AttachedSurface,
    text_cache: &'a mut DirectWriteTextCache,
    wheel_cache: &'a mut ColorWheelBitmapCache,
    transform_stack: &'a mut Vec<Matrix3x2>,
}

impl core::fmt::Debug for Canvas<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Canvas").finish_non_exhaustive()
    }
}

impl<'a> Canvas<'a> {
    pub fn text_cache_mut(&mut self) -> &mut DirectWriteTextCache {
        self.text_cache
    }

    pub fn fill_rect(&mut self, rect: DipRect, color: Rgba) -> Result<(), RenderError> {
        if color.a == 0 || rect.is_empty() {
            return Ok(());
        }
        self.surface.prepare_brush(color);
        let r = d2d_rect(rect);
        // SAFETY: Valid rect and live reusable brush inside `BeginDraw`/`EndDraw`.
        unsafe {
            self.surface
                .target
                .FillRectangle(&r, &self.surface.solid_brush)
        };
        Ok(())
    }

    pub fn fill_rounded_rect(
        &mut self,
        rect: DipRect,
        radius: f32,
        color: Rgba,
    ) -> Result<(), RenderError> {
        if color.a == 0 || rect.is_empty() {
            return Ok(());
        }
        self.surface.prepare_brush(color);
        let rr = D2D1_ROUNDED_RECT {
            rect: d2d_rect(rect),
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: Valid rounded rect and reusable brush inside `BeginDraw`/`EndDraw`.
        unsafe {
            self.surface
                .target
                .FillRoundedRectangle(&rr, &self.surface.solid_brush)
        };
        Ok(())
    }

    /// Draws a continuous, zero-banding Gaussian drop shadow for a rounded rectangle using an
    /// analytical SDF `erfc` mask with IGN dithering cached as a premultiplied alpha bitmap.
    /// Works identically across hardware GPU, WARP software, `GlassAcrylic`, `Solid`, and
    /// inside active clips, transforms, or opacity layers (zero `SetTarget` calls).
    pub fn draw_rounded_rect_shadow(
        &mut self,
        rect: DipRect,
        radius: f32,
        offset_y: f32,
        sigma: f32,
        max_alpha: f32,
    ) -> Result<(), RenderError> {
        let opacity = max_alpha.clamp(0.0, 1.0);
        let sigma = sigma.clamp(1.0, 32.0);
        if opacity <= 0.001 || rect.is_empty() {
            return Ok(());
        }
        let pad = (sigma * 3.0).ceil();
        let out_w = (rect.width + pad * 2.0).max(2.0);
        let out_h = (rect.height + pad * 2.0).max(2.0);
        // Half-resolution texture keeps cache tiny (~8 KB/menu) and smooths low-frequency falloff.
        const SCALE: f32 = 0.5;
        let bmp_w = (out_w * SCALE).ceil().clamp(4.0, 512.0) as u32;
        let bmp_h = (out_h * SCALE).ceil().clamp(4.0, 512.0) as u32;
        let r = radius.clamp(0.0, rect.width.min(rect.height) * 0.5);
        let key = (
            bmp_w,
            bmp_h,
            (r * 2.0).round() as u32,
            (sigma * 2.0).round() as u32,
        );

        if !self.surface.shadow_bitmaps.contains_key(&key) {
            let mut pixels = vec![0u8; (bmp_w * bmp_h * 4) as usize];
            let hw = rect.width * 0.5;
            let hh = rect.height * 0.5;
            let cx = out_w * 0.5;
            let cy = out_h * 0.5;
            let inv_denom = 1.0 / (sigma * core::f32::consts::SQRT_2);
            let px_to_dip_x = out_w / bmp_w as f32;
            let px_to_dip_y = out_h / bmp_h as f32;
            for y in 0..bmp_h {
                let dy = ((y as f32 + 0.5) * px_to_dip_y - cy).abs();
                let qy = dy - (hh - r);
                for x in 0..bmp_w {
                    let dx = ((x as f32 + 0.5) * px_to_dip_x - cx).abs();
                    let qx = dx - (hw - r);
                    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
                    let inside = qx.max(qy).min(0.0);
                    let sd = outside + inside - r;
                    let a_f = 0.5 * fast_erfc(sd * inv_denom);
                    // Interleaved gradient noise (+/- 0.5 LSB) eliminates 8-bit contour banding.
                    let ign = (52.982_918_f32
                        * (0.067_110_56_f32 * x as f32 + 0.005_837_15_f32 * y as f32).fract())
                    .fract();
                    let a = (a_f * 255.0 + ign - 0.5).round().clamp(0.0, 255.0) as u8;
                    let off = ((y * bmp_w + x) * 4) as usize;
                    // Premultiplied black: B=0, G=0, R=0, A=a
                    pixels[off + 3] = a;
                }
            }
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            // SAFETY: `pixels` matches `bmp_w * bmp_h * 4` BGRA8 premultiplied layout.
            let bitmap = unsafe {
                self.surface.target.CreateBitmap(
                    D2D_SIZE_U {
                        width: bmp_w,
                        height: bmp_h,
                    },
                    Some(pixels.as_ptr().cast()),
                    bmp_w * 4,
                    &props,
                )?
            };
            if self.surface.shadow_bitmaps.len() >= 32
                && let Some(evict) = self.surface.shadow_bitmaps.keys().next().copied()
            {
                self.surface.shadow_bitmaps.remove(&evict);
            }
            self.surface.shadow_bitmaps.insert(key, bitmap);
        }

        if let Some(bitmap) = self.surface.shadow_bitmaps.get(&key) {
            let dst = d2d_rect(DipRect::new(
                rect.x - pad,
                rect.y - pad + offset_y,
                out_w,
                out_h,
            ));
            // SAFETY: `bitmap` belongs to `self.surface.target` and is drawn inside `BeginDraw`/`EndDraw`.
            unsafe {
                self.surface.target.DrawBitmap(
                    bitmap,
                    Some(&dst),
                    opacity,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        }
        Ok(())
    }

    /// Blurs already-rendered pixels behind `rect` using a cached Direct2D Gaussian blur
    /// effect, clipped to the rounded rectangle, then composites `tint` over the frosted region.
    /// Gracefully falls back to a higher-opacity frosted fill when blur is unavailable (e.g.,
    /// active opacity layer, transformed animation frame, or unsupported target).
    pub fn blur_backdrop_rounded_rect(
        &mut self,
        rect: DipRect,
        radius: f32,
        sigma: f32,
        tint: Rgba,
    ) -> Result<(), RenderError> {
        if tint.a == 0 || rect.is_empty() {
            return Ok(());
        }
        let blurred = if tint.a < 255
            && sigma > 0.25
            && self.surface.active_layer_depth == 0
            && self.transform_stack.is_empty()
        {
            self.try_draw_backdrop_blur(rect, radius, sigma)
        } else {
            false
        };
        let fill = if blurred || tint.a == 255 {
            tint
        } else {
            // Keep frosted translucency consistent during open/close animations while softening text behind.
            tint.with_alpha(tint.a.max(0xB4))
        };
        self.fill_rounded_rect(rect, radius, fill)
    }

    fn try_draw_backdrop_blur(&mut self, rect: DipRect, radius: f32, sigma: f32) -> bool {
        let sx = (self.surface.dpi.dpi_x as f32 / 96.0).max(0.5);
        let sy = (self.surface.dpi.dpi_y as f32 / 96.0).max(0.5);
        let max_w = self.surface.pixel_size.width.max(0) as u32;
        let max_h = self.surface.pixel_size.height.max(0) as u32;
        if max_w == 0 || max_h == 0 {
            return false;
        }
        let pad_px = (sigma.clamp(0.5, 48.0) * 1.5).ceil() as u32;
        let left = ((rect.x * sx).floor() - pad_px as f32).clamp(0.0, max_w as f32) as u32;
        let top = ((rect.y * sy).floor() - pad_px as f32).clamp(0.0, max_h as f32) as u32;
        let right = ((rect.right() * sx).ceil() + pad_px as f32).clamp(0.0, max_w as f32) as u32;
        let bottom =
            ((rect.bottom() * sy).ceil() + pad_px as f32).clamp(0.0, max_h as f32) as u32;
        if right <= left || bottom <= top {
            return false;
        }
        let copy_w = right - left;
        let copy_h = bottom - top;

        let Ok(dc) = self.surface.target.cast::<ID2D1DeviceContext>() else {
            return false;
        };
        if self.surface.blur_effect.is_none() {
            // SAFETY: Creates and caches one Gaussian blur effect per surface when supported.
            let fx = unsafe { dc.CreateEffect(&CLSID_D2D1GaussianBlur).ok() };
            self.surface.blur_effect = Some(fx);
        }
        let Some(Some(effect)) = self.surface.blur_effect.as_ref() else {
            return false;
        };

        let alpha_mode = if self.surface.transparent {
            D2D1_ALPHA_MODE_PREMULTIPLIED
        } else {
            D2D1_ALPHA_MODE_IGNORE
        };
        let dpi_x_bits = (self.surface.dpi.dpi_x as f32).to_bits();
        let dpi_y_bits = (self.surface.dpi.dpi_y as f32).to_bits();
        let transparent = self.surface.transparent;
        let need_new = !matches!(
            self.surface.blur_scratch,
            Some((w, h, tr, dx, dy, _))
                if w >= copy_w && h >= copy_h && tr == transparent && dx == dpi_x_bits && dy == dpi_y_bits
        );
        if need_new {
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: alpha_mode,
                },
                dpiX: self.surface.dpi.dpi_x as f32,
                dpiY: self.surface.dpi.dpi_y as f32,
            };
            let size = D2D_SIZE_U {
                width: copy_w,
                height: copy_h,
            };
            // SAFETY: Allocates/grows a surface-owned scratch bitmap matching target format & DPI.
            let Ok(bmp) = (unsafe { self.surface.target.CreateBitmap(size, None, 0, &props) })
            else {
                return false;
            };
            self.surface.blur_scratch = Some((copy_w, copy_h, transparent, dpi_x_bits, dpi_y_bits, bmp));
        }
        let Some((_, _, _, _, _, snapshot)) = self.surface.blur_scratch.as_ref() else {
            return false;
        };
        let src = D2D_RECT_U {
            left,
            top,
            right,
            bottom,
        };
        let dst_pt = D2D_POINT_2U { x: 0, y: 0 };
        // SAFETY: Flushes pending primitives into target before copying the rect behind `rect`.
        let copy_ok = unsafe {
            let _ = self.surface.target.Flush(None, None);
            snapshot
                .CopyFromRenderTarget(Some(&dst_pt), &self.surface.target, Some(&src))
                .is_ok()
        };
        if !copy_ok {
            return false;
        }

        let rr = D2D1_ROUNDED_RECT {
            rect: d2d_rect(rect),
            radiusX: radius,
            radiusY: radius,
        };
        let sigma_bytes = sigma.clamp(0.5, 48.0).to_ne_bytes();
        let border_mode = (D2D1_BORDER_MODE_HARD.0 as u32).to_ne_bytes();
        let opt_mode = (D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED.0 as u32).to_ne_bytes();
        let img_props = D2D1_IMAGE_BRUSH_PROPERTIES {
            sourceRectangle: D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: copy_w as f32 / sx,
                bottom: copy_h as f32 / sy,
            },
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
        };
        let brush_props = D2D1_BRUSH_PROPERTIES {
            opacity: 1.0,
            transform: Matrix3x2::translation(left as f32 / sx, top as f32 / sy),
        };
        // SAFETY: Configures the cached Gaussian blur effect, wraps its output in an
        // `ID2D1ImageBrush` aligned to `(left, top)`, and fills `rr` directly with
        // `D2D1_PRIMITIVE_BLEND_COPY` (NO intermediate layer!) so sharp underlying pixels
        // inside the anti-aliased rounded rectangle are 100% replaced by blurred pixels.
        unsafe {
            let mut drawn = false;
            let input_ok = effect
                .SetValue(
                    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                    D2D1_PROPERTY_TYPE_FLOAT,
                    &sigma_bytes,
                )
                .is_ok()
                && effect
                    .SetValue(
                        D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                        D2D1_PROPERTY_TYPE_ENUM,
                        &border_mode,
                    )
                    .is_ok()
                && effect
                    .SetValue(
                        D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32,
                        D2D1_PROPERTY_TYPE_ENUM,
                        &opt_mode,
                    )
                    .is_ok();
            if input_ok {
                let snapshot_image: &ID2D1Image = snapshot.into();
                effect.SetInput(0, snapshot_image, true);
                if let Ok(output) = effect.GetOutput()
                    && let Ok(img_brush) =
                        dc.CreateImageBrush(&output, &img_props, Some(&brush_props))
                {
                    dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
                    dc.FillRoundedRectangle(&rr, &img_brush);
                    dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                    drawn = true;
                }
                effect.SetInput(0, None, false);
            }
            drawn
        }
    }

    pub fn stroke_rounded_rect(
        &mut self,
        rect: DipRect,
        radius: f32,
        color: Rgba,
        thickness: f32,
    ) -> Result<(), RenderError> {
        if color.a == 0 || thickness <= 0.0 || rect.is_empty() {
            return Ok(());
        }
        self.surface.prepare_brush(color);
        let rr = D2D1_ROUNDED_RECT {
            rect: d2d_rect(rect),
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: Valid rounded rect, brush, and stroke thickness inside `BeginDraw`/`EndDraw`.
        unsafe {
            self.surface.target.DrawRoundedRectangle(
                &rr,
                &self.surface.solid_brush,
                thickness,
                None,
            )
        };
        Ok(())
    }

    pub fn fill_ellipse(
        &mut self,
        center: DipPoint,
        rx: f32,
        ry: f32,
        color: Rgba,
    ) -> Result<(), RenderError> {
        if color.a == 0 || rx <= 0.0 || ry <= 0.0 {
            return Ok(());
        }
        self.surface.prepare_brush(color);
        let el = D2D1_ELLIPSE {
            point: D2D_POINT_2F {
                x: center.x,
                y: center.y,
            },
            radiusX: rx,
            radiusY: ry,
        };
        // SAFETY: Valid ellipse and reusable brush inside `BeginDraw`/`EndDraw`.
        unsafe {
            self.surface
                .target
                .FillEllipse(&el, &self.surface.solid_brush)
        };
        Ok(())
    }

    pub fn stroke_ellipse(
        &mut self,
        center: DipPoint,
        rx: f32,
        ry: f32,
        color: Rgba,
        thickness: f32,
    ) -> Result<(), RenderError> {
        if color.a == 0 || rx <= 0.0 || ry <= 0.0 || thickness <= 0.0 {
            return Ok(());
        }
        self.surface.prepare_brush(color);
        let el = D2D1_ELLIPSE {
            point: D2D_POINT_2F {
                x: center.x,
                y: center.y,
            },
            radiusX: rx,
            radiusY: ry,
        };
        // SAFETY: Valid ellipse and reusable brush inside `BeginDraw`/`EndDraw`.
        unsafe {
            self.surface
                .target
                .DrawEllipse(&el, &self.surface.solid_brush, thickness, None)
        };
        Ok(())
    }

    pub fn draw_line(
        &mut self,
        p0: DipPoint,
        p1: DipPoint,
        color: Rgba,
        thickness: f32,
        dashed: bool,
    ) -> Result<(), RenderError> {
        if color.a == 0 || thickness <= 0.0 {
            return Ok(());
        }
        self.surface.prepare_brush(color);
        let style = if dashed {
            &self.surface.dashed_stroke
        } else {
            &self.surface.round_stroke
        };
        // SAFETY: Valid endpoints, reusable brush, and borrowed stroke style inside `BeginDraw`/`EndDraw`.
        unsafe {
            self.surface.target.DrawLine(
                D2D_POINT_2F { x: p0.x, y: p0.y },
                D2D_POINT_2F { x: p1.x, y: p1.y },
                &self.surface.solid_brush,
                thickness,
                style,
            );
        }
        Ok(())
    }

    pub fn draw_polyline(
        &mut self,
        points: &[DipPoint],
        color: Rgba,
        thickness: f32,
        dashed: bool,
    ) -> Result<(), RenderError> {
        if points.len() < 2 || color.a == 0 || thickness <= 0.0 {
            return Ok(());
        }
        self.surface.prepare_brush(color);
        let style = if dashed {
            &self.surface.dashed_stroke
        } else {
            &self.surface.round_stroke
        };
        // SAFETY: Builds a transient path geometry from valid points and draws it immediately.
        unsafe {
            let geo = ID2D1Factory::CreatePathGeometry(self.factory)?;
            let sink = geo.Open()?;
            sink.BeginFigure(
                D2D_POINT_2F {
                    x: points[0].x,
                    y: points[0].y,
                },
                D2D1_FIGURE_BEGIN_HOLLOW,
            );
            for pt in &points[1..] {
                sink.AddLine(D2D_POINT_2F { x: pt.x, y: pt.y });
            }
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            self.surface
                .target
                .DrawGeometry(&geo, &self.surface.solid_brush, thickness, style);
        }
        Ok(())
    }

    /// Draws a vertical linear gradient (used for `PortraitGameCard` lower 44% contrast scrim).
    pub fn fill_vertical_gradient_rounded_rect(
        &mut self,
        rect: DipRect,
        radius: f32,
        stops: &[(f32, Rgba)],
    ) -> Result<(), RenderError> {
        if stops.is_empty() || rect.is_empty() {
            return Ok(());
        }
        let start = D2D_POINT_2F {
            x: rect.x,
            y: rect.y,
        };
        let end = D2D_POINT_2F {
            x: rect.x,
            y: rect.bottom(),
        };
        let cached_idx = self.surface.gradient_brushes.iter().position(|(key, _)| {
            key.len() == stops.len()
                && key
                    .iter()
                    .zip(stops)
                    .all(|(&(pb, c), &(p, sc))| pb == p.to_bits() && c == sc)
        });
        let brush_idx = if let Some(idx) = cached_idx {
            // SAFETY: Updates endpoints on the cached `ID2D1LinearGradientBrush` in place.
            unsafe {
                let brush = &self.surface.gradient_brushes[idx].1;
                brush.SetStartPoint(start);
                brush.SetEndPoint(end);
            }
            idx
        } else {
            let mut stack_stops = [D2D1_GRADIENT_STOP::default(); 8];
            let mut heap_stops = Vec::new();
            let d2d_stops: &[D2D1_GRADIENT_STOP] = if stops.len() <= stack_stops.len() {
                for (i, &(pos, c)) in stops.iter().enumerate() {
                    stack_stops[i] = D2D1_GRADIENT_STOP {
                        position: pos,
                        color: d2d_color(c),
                    };
                }
                &stack_stops[..stops.len()]
            } else {
                heap_stops.extend(stops.iter().map(|&(pos, c)| D2D1_GRADIENT_STOP {
                    position: pos,
                    color: d2d_color(c),
                }));
                &heap_stops
            };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: start,
                endPoint: end,
            };
            // SAFETY: `d2d_stops` is valid for the duration of `CreateGradientStopCollection`.
            let brush: ID2D1LinearGradientBrush = unsafe {
                let collection = self.surface.target.CreateGradientStopCollection(
                    d2d_stops,
                    preysense_platform::windows::Win32::Graphics::Direct2D::D2D1_GAMMA_2_2,
                    preysense_platform::windows::Win32::Graphics::Direct2D::D2D1_EXTEND_MODE_CLAMP,
                )?;
                self.surface
                    .target
                    .CreateLinearGradientBrush(&props, None, &collection)?
            };
            if self.surface.gradient_brushes.len() >= MAX_GRADIENT_BRUSH_CACHE {
                self.surface.gradient_brushes.remove(0);
            }
            let key: Vec<(u32, Rgba)> = stops.iter().map(|&(p, c)| (p.to_bits(), c)).collect();
            self.surface.gradient_brushes.push((key, brush));
            self.surface.gradient_brushes.len() - 1
        };
        let rr = D2D1_ROUNDED_RECT {
            rect: d2d_rect(rect),
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: Valid rounded rect and cached gradient brush inside `BeginDraw`/`EndDraw`.
        unsafe {
            self.surface
                .target
                .FillRoundedRectangle(&rr, &self.surface.gradient_brushes[brush_idx].1)
        };
        Ok(())
    }

    /// Measures text using the cached DirectWrite layout so callers can size snug pills/labels.
    pub fn measure_text(
        &mut self,
        text: &str,
        key: &TextFormatKey,
        max_width: f32,
        max_height: f32,
        line_height: Option<f32>,
    ) -> Result<TextMeasurement, RenderError> {
        self.measure_text_spec(text, key.as_spec(), max_width, max_height, line_height)
    }

    pub(crate) fn measure_text_spec(
        &mut self,
        text: &str,
        spec: TextFormatSpec<'_>,
        max_width: f32,
        max_height: f32,
        line_height: Option<f32>,
    ) -> Result<TextMeasurement, RenderError> {
        self.text_cache.measure_text_spec(
            text,
            spec,
            max_width.max(1.0),
            max_height.max(1.0),
            line_height,
        )
    }

    pub(crate) fn draw_text_spec(
        &mut self,
        text: &str,
        rect: DipRect,
        spec: TextFormatSpec<'_>,
        color: Rgba,
        line_height: Option<f32>,
    ) -> Result<(), RenderError> {
        if text.is_empty() || color.a == 0 {
            return Ok(());
        }
        let layout = self.text_cache.get_or_create_layout_spec(
            text,
            spec,
            rect.width.max(1.0),
            rect.height.max(1.0),
            line_height,
        )?;
        self.surface.prepare_brush(color);
        // SAFETY: Valid origin, borrowed layout, and reusable brush inside `BeginDraw`/`EndDraw`.
        unsafe {
            self.surface.target.DrawTextLayout(
                D2D_POINT_2F {
                    x: rect.x,
                    y: rect.y,
                },
                layout,
                &self.surface.solid_brush,
                preysense_platform::windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
        Ok(())
    }

    pub fn draw_text(
        &mut self,
        text: &str,
        rect: DipRect,
        format_key: &TextFormatKey,
        color: Rgba,
        line_height: Option<f32>,
    ) -> Result<(), RenderError> {
        self.draw_text_spec(text, rect, format_key.as_spec(), color, line_height)
    }

    /// Draws text with per-range DirectWrite weight, italic, monospace, font-size, and color spans.
    pub fn draw_styled_text(
        &mut self,
        text: &str,
        rect: DipRect,
        base_key: &TextFormatKey,
        base_color: Rgba,
        spans: &[TextStyleSpan],
        line_height: Option<f32>,
    ) -> Result<(), RenderError> {
        if text.is_empty() || base_color.a == 0 {
            return Ok(());
        }
        if spans.is_empty() {
            return self.draw_text(text, rect, base_key, base_color, line_height);
        }
        let width = rect.width.max(1.0);
        let height = rect.height.max(1.0);
        let spec = base_key.as_spec();
        let line_height_bits = line_height.map(f32::to_bits);
        let cache = &mut self.surface.styled_layouts;
        if let Some(index) = cache.iter().position(|entry| {
            entry.key.matches_spec(text, spec, width.to_bits(), height.to_bits(), line_height_bits)
                && entry.spans == spans
        }) {
            if index + 1 != cache.len() {
                let entry = cache.remove(index).expect("matched styled layout");
                cache.push_back(entry);
            }
        } else {
            let layout = self.create_styled_layout(text, rect, base_key, spans, line_height)?;
            let cache = &mut self.surface.styled_layouts;
            if cache.len() >= MAX_STYLED_LAYOUT_CACHE {
                cache.pop_front();
            }
            cache.push_back(StyledLayout {
                key: TextLayoutKey {
                    text: text.to_owned(),
                    format: base_key.clone(),
                    max_w_bits: width.to_bits(),
                    max_h_bits: height.to_bits(),
                    line_height_bits,
                },
                spans: spans.to_vec(),
                layout,
            });
        }
        self.surface.prepare_brush(base_color);
        let entry = self.surface.styled_layouts.back().expect("styled layout");
        // SAFETY: Valid origin, layout, and brush inside `BeginDraw`/`EndDraw`.
        unsafe {
            self.surface.target.DrawTextLayout(
                D2D_POINT_2F {
                    x: rect.x,
                    y: rect.y,
                },
                &entry.layout,
                &self.surface.solid_brush,
                preysense_platform::windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
        Ok(())
    }

    fn create_styled_layout(
        &mut self,
        text: &str,
        rect: DipRect,
        base_key: &TextFormatKey,
        spans: &[TextStyleSpan],
        line_height: Option<f32>,
    ) -> Result<IDWriteTextLayout, RenderError> {
        let (layout, total_utf16) = self.text_cache.create_layout(
            text, base_key.as_spec(), rect.width.max(1.0), rect.height.max(1.0), line_height,
        )?;
        apply_style_spans(&layout, total_utf16, spans);
        for span in spans {
            let Some(color) = span.color else {
                continue;
            };
            if span.length_utf16 == 0 || span.start_utf16 >= total_utf16 {
                continue;
            }
            let len = span.length_utf16.min(total_utf16 - span.start_utf16);
            let range = DWRITE_TEXT_RANGE {
                startPosition: span.start_utf16,
                length: len,
            };
            if !self.surface.styled_brushes.contains_key(&color) {
                let brush_color = d2d_color(color);
                // SAFETY: Creates a cached solid brush on the active target (dropped with surface).
                let Ok(brush) =
                    (unsafe { self.surface.target.CreateSolidColorBrush(&brush_color, None) })
                else {
                    continue;
                };
                if self.surface.styled_brushes.len() >= 32
                    && let Some(evict) = self.surface.styled_brushes.keys().next().copied()
                {
                    self.surface.styled_brushes.remove(&evict);
                }
                self.surface.styled_brushes.insert(color, brush);
            }
            if let Some(brush) = self.surface.styled_brushes.get(&color) {
                // SAFETY: Binds the cached solid brush as the drawing effect for this range.
                unsafe {
                    let _ = layout.SetDrawingEffect(brush, range);
                }
            }
        }
        Ok(layout)
    }

    /// Draws the cached premultiplied-BGRA HSV color wheel bitmap into `rect`.
    pub fn draw_color_wheel(&mut self, rect: DipRect, radius_dip: f32) -> Result<(), RenderError> {
        if rect.is_empty() || radius_dip <= 0.0 {
            return Ok(());
        }
        let dpi_scale_x = self.surface.dpi.dpi_x as f32 / 96.0;
        let dpi_scale_y = self.surface.dpi.dpi_y as f32 / 96.0;
        let w_px = (rect.width * dpi_scale_x).round().max(1.0) as u32;
        let h_px = (rect.height * dpi_scale_y).round().max(1.0) as u32;
        let r_px = (radius_dip * dpi_scale_x.min(dpi_scale_y)).max(1.0);
        let key = (w_px, h_px, (r_px * 100.0).round() as u32);
        if !self.surface.wheel_bitmaps.contains_key(&key) {
            let pixels = self.wheel_cache.get_or_render(w_px, h_px, r_px);
            if pixels.len() < (w_px as usize) * (h_px as usize) * 4 {
                return Ok(());
            }
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: self.surface.dpi.dpi_x as f32,
                dpiY: self.surface.dpi.dpi_y as f32,
            };
            let size = D2D_SIZE_U {
                width: w_px,
                height: h_px,
            };
            // SAFETY: `pixels` holds `w_px * h_px * 4` premultiplied BGRA bytes with pitch `w_px * 4`.
            let bitmap = unsafe {
                self.surface.target.CreateBitmap(
                    size,
                    Some(pixels.as_ptr().cast()),
                    w_px * 4,
                    &props,
                )?
            };
            if self.surface.wheel_bitmaps.len() >= MAX_COLOR_WHEEL_CACHE
                && let Some(evict) = self.surface.wheel_bitmaps.keys().next().copied()
            {
                self.surface.wheel_bitmaps.remove(&evict);
            }
            self.surface.wheel_bitmaps.insert(key, bitmap);
        }
        if let Some(bitmap) = self.surface.wheel_bitmaps.get(&key) {
            let dst = d2d_rect(rect);
            // SAFETY: `bitmap` belongs to `self.surface.target` and is drawn inside `BeginDraw`/`EndDraw`.
            unsafe {
                self.surface.target.DrawBitmap(
                    bitmap,
                    Some(&dst),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        }
        Ok(())
    }

    /// Draws the embedded color application icon (`appicon.ico`, PE resource ID `1`).
    /// Returns `false` if unavailable (e.g., in a unit test binary without PE resources).
    pub fn draw_app_icon(&mut self, rect: DipRect) -> Result<bool, RenderError> {
        if self.surface.app_icon_bitmap.is_none() {
            self.surface.app_icon_bitmap = Some(load_app_icon_bitmap(&self.surface.target));
        }
        let Some(bmp) = self
            .surface
            .app_icon_bitmap
            .as_ref()
            .and_then(Option::as_ref)
        else {
            return Ok(false);
        };
        let dst = d2d_rect(rect);
        // SAFETY: Valid cached bitmap belonging to this render target inside `BeginDraw`/`EndDraw`.
        unsafe {
            self.surface.target.DrawBitmap(
                bmp,
                Some(&dst),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        Ok(true)
    }

    /// Uploads and caches a premultiplied BGRA bitmap keyed by `cache_key` and draws it
    /// stretched to `dst_rect` (caller computes uniform fit/fill destination rect).
    /// Bounded to `MAX_USER_BITMAP_CACHE` entries with single-entry LRU eviction and
    /// released automatically when the surface hides or drops.
    pub fn draw_pbgra_bitmap(
        &mut self,
        cache_key: u64,
        width: u32,
        height: u32,
        pixels: &[u8],
        dst_rect: DipRect,
    ) -> Result<bool, RenderError> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .unwrap_or(0);
        if width == 0 || height == 0 || expected == 0 || pixels.len() < expected || dst_rect.is_empty()
        {
            return Ok(false);
        }
        self.surface.user_bitmap_tick = self.surface.user_bitmap_tick.wrapping_add(1);
        let tick = self.surface.user_bitmap_tick;
        let needs_upload = match self.surface.user_bitmaps.get_mut(&cache_key) {
            Some(entry) if entry.0 == width && entry.1 == height => {
                entry.2 = tick;
                false
            }
            _ => true,
        };
        if needs_upload {
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: self.surface.dpi.dpi_x as f32,
                dpiY: self.surface.dpi.dpi_y as f32,
            };
            let size = D2D_SIZE_U { width, height };
            // SAFETY: `pixels` holds at least `width * height * 4` premultiplied BGRA bytes with pitch `width * 4`.
            let bitmap = unsafe {
                self.surface.target.CreateBitmap(
                    size,
                    Some(pixels.as_ptr().cast()),
                    width * 4,
                    &props,
                )?
            };
            if self.surface.user_bitmaps.len() >= MAX_USER_BITMAP_CACHE
                && !self.surface.user_bitmaps.contains_key(&cache_key)
                && let Some(oldest_key) = self
                    .surface
                    .user_bitmaps
                    .iter()
                    .min_by_key(|(_, entry)| entry.2)
                    .map(|(&k, _)| k)
            {
                self.surface.user_bitmaps.remove(&oldest_key);
            }
            self.surface
                .user_bitmaps
                .insert(cache_key, (width, height, tick, bitmap));
        }
        let Some((_, _, _, bmp)) = self.surface.user_bitmaps.get(&cache_key) else {
            return Ok(false);
        };
        let dst = d2d_rect(dst_rect);
        // SAFETY: Valid cached bitmap belonging to this render target inside `BeginDraw`/`EndDraw`.
        unsafe {
            self.surface.target.DrawBitmap(
                bmp,
                Some(&dst),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        Ok(true)
    }

    /// Draws a build-time compiled Lucide or emblem icon scaled uniformly into `rect`.
    pub fn draw_icon(
        &mut self,
        icon_key: &str,
        rect: DipRect,
        color: Rgba,
        stroke_thickness: f32,
        filled: bool,
    ) -> Result<(), RenderError> {
        let is_lucide_viewbox = icon_key.starts_with("Lucide.") || icon_key.starts_with("Mode.");
        if !self.surface.geometries.contains_key(icon_key) {
            let icon = icons::lookup(icon_key)
                .ok_or_else(|| RenderError::InvalidIcon(icon_key.to_string()))?;
            let geo = create_icon_geometry(self.factory, icon)?;
            let bounds = if is_lucide_viewbox {
                (
                    0.0,
                    0.0,
                    icons::LUCIDE_VIEWBOX_SIZE,
                    icons::LUCIDE_VIEWBOX_SIZE,
                )
            } else {
                icon.bounds()
            };
            self.surface.geometries.insert(icon.key, (geo, bounds));
        }
        let Some(&(_, (min_x, min_y, max_x, max_y))) = self.surface.geometries.get(icon_key) else {
            return Ok(());
        };
        let bw = (max_x - min_x).max(0.001);
        let bh = (max_y - min_y).max(0.001);
        self.surface.prepare_brush(color);
        let scale = (rect.width / bw).min(rect.height / bh).max(0.0001);
        let ox = rect.x + (rect.width - bw * scale) * 0.5 - min_x * scale;
        let oy = rect.y + (rect.height - bh * scale) * 0.5 - min_y * scale;
        let stroke_w = if is_lucide_viewbox {
            stroke_thickness
        } else {
            stroke_thickness / scale
        };
        let m = Matrix3x2 {
            m11: scale,
            m12: 0.0,
            m21: 0.0,
            m22: scale,
            m31: ox,
            m32: oy,
        };
        self.push_transform(m);
        if let Some((geo, _)) = self.surface.geometries.get(icon_key) {
            // SAFETY: Borrowed cached `ID2D1PathGeometry`, reusable brush, and borrowed stroke
            // style are valid inside `BeginDraw`/`EndDraw`.
            unsafe {
                if filled {
                    self.surface
                        .target
                        .FillGeometry(geo, &self.surface.solid_brush, None);
                }
                if stroke_w > 0.0 {
                    self.surface.target.DrawGeometry(
                        geo,
                        &self.surface.solid_brush,
                        stroke_w,
                        &self.surface.round_stroke,
                    );
                }
            }
        }
        self.pop_transform();
        Ok(())
    }

    pub fn push_clip(&mut self, rect: DipRect) {
        let r = d2d_rect(rect);
        // SAFETY: Paired with `pop_clip`; caller guarantees balanced push/pop.
        unsafe {
            self.surface
                .target
                .PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
    }

    pub fn pop_clip(&mut self) {
        // SAFETY: Balances a matching `push_clip`.
        unsafe { self.surface.target.PopAxisAlignedClip() };
    }

    /// Pushes an offscreen opacity group so composite popups fade as one solid surface
    /// (avoiding overlapping semi-transparent border/row bleed). Returns `true` when
    /// pushed and the caller must balance with `pop_opacity_layer()`.
    pub fn push_opacity_layer(&mut self, rect: DipRect, opacity: f32) -> bool {
        let alpha = opacity.clamp(0.0, 1.0);
        if alpha >= 0.999 || rect.is_empty() {
            return false;
        }
        if self.surface.opacity_layer.is_none() {
            // SAFETY: Creates one reusable layer owned by this render target.
            self.surface.opacity_layer = unsafe { self.surface.target.CreateLayer(None).ok() };
        }
        let Some(layer) = self.surface.opacity_layer.as_ref() else {
            return false;
        };
        let params = D2D1_LAYER_PARAMETERS {
            contentBounds: d2d_rect(rect),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: alpha,
            layerOptions: D2D1_LAYER_OPTIONS_NONE,
            ..Default::default()
        };
        // SAFETY: Valid stack `D2D1_LAYER_PARAMETERS` and live target-owned `ID2D1Layer`
        // inside `BeginDraw`/`EndDraw`, paired with `pop_opacity_layer()`.
        unsafe {
            self.surface.target.PushLayer(&params, layer);
        }
        self.surface.active_layer_depth = self.surface.active_layer_depth.saturating_add(1);
        true
    }

    pub fn pop_opacity_layer(&mut self) {
        self.surface.active_layer_depth = self.surface.active_layer_depth.saturating_sub(1);
        // SAFETY: Balances a matching `push_opacity_layer()` that returned `true`.
        unsafe { self.surface.target.PopLayer() };
    }

    pub fn push_transform(&mut self, local: Matrix3x2) {
        let prev = self
            .transform_stack
            .last()
            .copied()
            .unwrap_or_else(Matrix3x2::identity);
        // Direct2D uses row vectors (v * M): apply `local` first, then outer `prev`.
        let combined = local * prev;
        self.transform_stack.push(combined);
        // SAFETY: Updates transform matrix on active render target.
        unsafe { self.surface.target.SetTransform(&combined) };
    }

    pub fn pop_transform(&mut self) {
        let _ = self.transform_stack.pop();
        let prev = self
            .transform_stack
            .last()
            .copied()
            .unwrap_or_else(Matrix3x2::identity);
        // SAFETY: Restores previous transform matrix on active render target.
        unsafe { self.surface.target.SetTransform(&prev) };
    }

    /// Unused helper guard so `DipSize` / `E_FAIL` remain referenced cleanly if needed.
    #[allow(dead_code)]
    fn _check_size(_sz: DipSize) -> HRESULT {
        E_FAIL
    }
}

fn create_icon_geometry(
    factory: &ID2D1Factory1,
    icon: &IconDef,
) -> Result<ID2D1PathGeometry, RenderError> {
    // SAFETY: Emits pre-validated static path commands into a Direct2D path sink.
    unsafe {
        let geo = ID2D1Factory::CreatePathGeometry(factory)?;
        let sink = geo.Open()?;
        sink.SetFillMode(match icon.fill_rule {
            FillRule::EvenOdd => D2D1_FILL_MODE_ALTERNATE,
            FillRule::NonZero => D2D1_FILL_MODE_WINDING,
        });
        let mut figure_open = false;
        for cmd in icon.commands {
            match *cmd {
                PathCommand::MoveTo(x, y) => {
                    if figure_open {
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                    sink.BeginFigure(D2D_POINT_2F { x, y }, D2D1_FIGURE_BEGIN_FILLED);
                    figure_open = true;
                }
                PathCommand::LineTo(x, y) => {
                    if figure_open {
                        sink.AddLine(D2D_POINT_2F { x, y });
                    }
                }
                PathCommand::CubicTo {
                    c1x,
                    c1y,
                    c2x,
                    c2y,
                    x,
                    y,
                } => {
                    if figure_open {
                        sink.AddBezier(
                            &preysense_platform::windows::Win32::Graphics::Direct2D::Common::D2D1_BEZIER_SEGMENT {
                                point1: D2D_POINT_2F { x: c1x, y: c1y },
                                point2: D2D_POINT_2F { x: c2x, y: c2y },
                                point3: D2D_POINT_2F { x, y },
                            },
                        );
                    }
                }
                PathCommand::Close => {
                    if figure_open {
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        figure_open = false;
                    }
                }
            }
        }
        if figure_open {
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        sink.Close()?;
        Ok(geo)
    }
}

fn d2d_color(c: Rgba) -> D2D1_COLOR_F {
    let (r, g, b, a) = c.to_f32_rgba();
    D2D1_COLOR_F { r, g, b, a }
}

fn load_app_icon_bitmap(target: &ID2D1RenderTarget) -> Option<ID2D1Bitmap> {
    const ICON_PX: i32 = 32;
    let mut info = ICONINFO::default();
    // SAFETY: Loads embedded resource ID `1` (`appicon.ico`) from the current executable module.
    let hicon = unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        let handle = LoadImageW(
            Some(hinst.into()),
            PCWSTR(core::ptr::without_provenance::<u16>(1)),
            IMAGE_ICON,
            ICON_PX,
            ICON_PX,
            LR_DEFAULTCOLOR,
        )
        .ok()?;
        if handle.is_invalid() {
            return None;
        }
        preysense_platform::windows::Win32::UI::WindowsAndMessaging::HICON(handle.0)
    };
    // SAFETY: Retrieves icon bitmaps and guarantees cleanup of `hicon` and owned bitmaps.
    let pixels = unsafe {
        let ok = GetIconInfo(hicon, &mut info).is_ok();
        let out = if ok && !info.hbmColor.is_invalid() {
            extract_icon_bgra(info.hbmColor, info.hbmMask, ICON_PX)
        } else {
            None
        };
        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(info.hbmColor.into());
        }
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(info.hbmMask.into());
        }
        let _ = DestroyIcon(hicon);
        out
    }?;
    let size = D2D_SIZE_U {
        width: ICON_PX as u32,
        height: ICON_PX as u32,
    };
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    // SAFETY: `pixels` holds `ICON_PX * ICON_PX * 4` premultiplied BGRA bytes.
    unsafe {
        target
            .CreateBitmap(
                size,
                Some(pixels.as_ptr().cast()),
                (ICON_PX * 4) as u32,
                &props,
            )
            .ok()
    }
}

unsafe fn extract_icon_bgra(
    hbm_color: preysense_platform::windows::Win32::Graphics::Gdi::HBITMAP,
    hbm_mask: preysense_platform::windows::Win32::Graphics::Gdi::HBITMAP,
    size: i32,
) -> Option<Vec<u8>> {
    // SAFETY: Caller guarantees valid GDI bitmap handles owned by `ICONINFO`.
    unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return None;
        }
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // top-down BGRA
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let byte_len = (size * size * 4) as usize;
        let mut bgra = vec![0u8; byte_len];
        let rows = GetDIBits(
            hdc,
            hbm_color,
            0,
            size as u32,
            Some(bgra.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        if rows == 0 {
            let _ = DeleteDC(hdc);
            return None;
        }
        let has_alpha = bgra.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
        if !has_alpha && !hbm_mask.is_invalid() {
            let mut mask = vec![0u8; byte_len];
            let mask_rows = GetDIBits(
                hdc,
                hbm_mask,
                0,
                size as u32,
                Some(mask.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if mask_rows > 0 {
                for (px, m) in bgra
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(mask.as_chunks::<4>().0)
                {
                    px[3] = if m[0] == 0 { 255 } else { 0 };
                }
            } else {
                for px in bgra.as_chunks_mut::<4>().0 {
                    px[3] = 255;
                }
            }
        }
        let _ = DeleteDC(hdc);
        // Premultiply RGB by alpha for D2D1_ALPHA_MODE_PREMULTIPLIED.
        for px in bgra.as_chunks_mut::<4>().0 {
            let a = px[3] as u16;
            px[0] = ((px[0] as u16 * a + 127) / 255) as u8;
            px[1] = ((px[1] as u16 * a + 127) / 255) as u8;
            px[2] = ((px[2] as u16 * a + 127) / 255) as u8;
        }
        Some(bgra)
    }
}

/// Abramowitz & Stegun 7.1.26 approximation of `erfc(x)` (max abs error < 1.5e-7).
#[inline]
fn fast_erfc(x: f32) -> f32 {
    let ax = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * ax);
    let poly = (((((1.061_405_4 * t - 1.453_152) * t) + 1.421_413_7) * t - 0.284_496_72) * t
        + 0.254_829_6)
        * t;
    let tail = poly * (-ax * ax).exp();
    if x >= 0.0 { tail } else { 2.0 - tail }
}

fn d2d_rect(r: DipRect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}

/// Invalidates only a dirty pixel rectangle (no full-window erase flicker).
pub fn invalidate_dirty_rect(hwnd: HWND, rect_px: PxRect) {
    if hwnd.is_invalid() {
        return;
    }
    let native: RECT = rect_px.to_win32();
    // SAFETY: `hwnd` is checked valid; `native` is a valid stack `RECT` pointer.
    let _ = unsafe { InvalidateRect(Some(hwnd), Some(&native), false) };
}

/// Invalidates the full client area without erasing background.
pub fn invalidate_all(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    // SAFETY: `hwnd` is checked valid; `None` requests full client-area repaint.
    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
}

/// Helper to build a `PCWSTR` from a null-terminated slice (utility for Win32 interop tests).
#[allow(dead_code)]
pub(crate) fn pcwstr_from_slice(buf: &[u16]) -> PCWSTR {
    PCWSTR(buf.as_ptr())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_starts_dormant_with_zero_graphics_objects() {
        let r = DashboardRenderer::new(RendererBackendMode::Software);
        assert!(!r.has_surface());
        assert!(r.d2d_factory.is_none());
        assert!(r.text_cache.is_none());
        assert_eq!(r.backend_mode(), RendererBackendMode::Software);
    }

    #[test]
    fn integrated_adapter_qualification_rejects_dgpu_and_warp() {
        let nvidia = GpuAdapterInfo {
            adapter_index: 0,
            vendor_id: VENDOR_NVIDIA,
            device_id: 0x2860,
            luid: 1,
            dedicated_video_memory_bytes: 8 * 1024 * 1024 * 1024,
            dedicated_system_memory_bytes: 0,
            shared_system_memory_bytes: 8 * 1024 * 1024 * 1024,
            description: "NVIDIA GeForce RTX 4070 Laptop GPU".into(),
            is_software: false,
        };
        let warp = GpuAdapterInfo {
            adapter_index: 1,
            vendor_id: VENDOR_MICROSOFT_WARP,
            device_id: 0x008C,
            luid: 2,
            dedicated_video_memory_bytes: 0,
            dedicated_system_memory_bytes: 0,
            shared_system_memory_bytes: 8 * 1024 * 1024 * 1024,
            description: "Microsoft Basic Render Driver".into(),
            is_software: true,
        };
        let intel_igpu = GpuAdapterInfo {
            adapter_index: 2,
            vendor_id: VENDOR_INTEL,
            device_id: 0xA7A0,
            luid: 3,
            dedicated_video_memory_bytes: 128 * 1024 * 1024,
            dedicated_system_memory_bytes: 0,
            shared_system_memory_bytes: 16 * 1024 * 1024 * 1024,
            description: "Intel(R) Iris(R) Xe Graphics".into(),
            is_software: false,
        };
        let intel_arc_dgpu = GpuAdapterInfo {
            adapter_index: 3,
            vendor_id: VENDOR_INTEL,
            device_id: 0x56A0,
            luid: 4,
            dedicated_video_memory_bytes: 8 * 1024 * 1024 * 1024,
            dedicated_system_memory_bytes: 0,
            shared_system_memory_bytes: 16 * 1024 * 1024 * 1024,
            description: "Intel(R) Arc(TM) A770 Graphics".into(),
            is_software: false,
        };

        assert!(qualify_integrated_adapter(&[nvidia.clone(), warp.clone()]).is_none());
        assert!(qualify_integrated_adapter(&[intel_arc_dgpu]).is_none());
        let candidates = [nvidia, warp, intel_igpu.clone()];
        let chosen = qualify_integrated_adapter(&candidates).unwrap();
        assert_eq!(chosen.luid, intel_igpu.luid);
        // Non-primary iGPU behind a dGPU at adapter 0 must NOT opt into DEFAULT HWND target.
        assert!(qualify_primary_hwnd_integrated_adapter(&candidates).is_none());
        let primary_igpu = GpuAdapterInfo {
            adapter_index: 0,
            ..intel_igpu
        };
        assert_eq!(
            qualify_primary_hwnd_integrated_adapter(std::slice::from_ref(&primary_igpu))
                .unwrap()
                .luid,
            primary_igpu.luid
        );
    }

    #[test]
    fn device_lost_error_detection() {
        assert!(is_device_lost_error(D2DERR_RECREATE_TARGET));
        assert!(is_device_lost_error(DXGI_ERROR_DEVICE_REMOVED));
        assert!(is_device_lost_error(DXGI_ERROR_DEVICE_RESET));
        assert!(!is_device_lost_error(HRESULT(0)));
    }

    #[test]
    fn directwrite_layouts_all_7_supported_locales_succeed_with_nonzero_size() {
        let mut cache = DirectWriteTextCache::new().expect("DirectWrite factory must initialize");
        let samples = [
            ("en-US", "PreySense — Live Power 45.3 W"),
            ("zh-CN", "性能模式 · 实时功耗 45.3 W"),
            ("zh-TW", "效能模式 · 即時功耗 45.3 W"),
            ("hi-IN", "प्रदर्शन मोड · लाइव पावर 45.3 W"),
            ("es-ES", "Modo de rendimiento · 45,3 W"),
            ("fr-FR", "Mode performances · 45,3 W"),
            ("tr-TR", "Performans modu · 45,3 W"),
        ];
        assert_eq!(samples.len(), preysense_i18n::SUPPORTED_LOCALES.len());
        for (locale, text) in samples {
            assert!(preysense_i18n::SUPPORTED_LOCALES.contains(&locale));
            let fmt = TextFormatKey::new("Segoe UI", 13.0, TextWeight::Medium, locale)
                .with_tabular(true)
                .with_wrap(true);
            let m = cache
                .measure_text(text, &fmt, 400.0, 200.0, None)
                .unwrap_or_else(|e| panic!("measure failed for {locale}: {e}"));
            assert!(
                m.width > 0.0 && m.height > 0.0 && m.line_count >= 1,
                "{locale}: {m:?}"
            );
        }
        assert_eq!(cache.cached_format_count(), samples.len());
        assert_eq!(cache.cached_layout_count(), samples.len());
    }

    #[test]
    fn color_wheel_cache_generates_premultiplied_bgra_and_bounds_entries() {
        let mut cache = ColorWheelBitmapCache::default();
        let px = cache.get_or_render(164, 164, 70.0);
        assert_eq!(px.len(), 164 * 164 * 4);
        // Center pixel should be opaque white (saturation = 0, value = 1).
        let center_idx = (82 * 164 + 82) * 4;
        assert_eq!(&px[center_idx..center_idx + 4], &[255, 255, 255, 255]);
        // Corner pixel outside radius should be fully transparent.
        assert_eq!(&px[0..4], &[0, 0, 0, 0]);
        for i in 0..12 {
            let _ = cache.get_or_render(100 + i, 100 + i, 40.0);
        }
        assert!(cache.entries.len() <= MAX_COLOR_WHEEL_CACHE);
    }

    #[test]
    fn release_surface_clears_wheel_bitmaps_and_text_layouts() {
        let mut renderer = DashboardRenderer::new(RendererBackendMode::Software);
        let _ = renderer.wheel_cache_mut().get_or_render(164, 164, 70.0);
        assert_eq!(renderer.wheel_cache_mut().len(), 1);
        let fmt = TextFormatKey::new("Segoe UI", 13.0, TextWeight::Medium, "en-US");
        let _ = renderer
            .text_cache_mut()
            .unwrap()
            .measure_text("Hello", &fmt, 200.0, 40.0, Some(20.0))
            .unwrap();
        assert_eq!(renderer.text_cache_mut().unwrap().cached_layout_count(), 1);

        renderer.release_surface();
        assert!(!renderer.has_surface());
        assert!(renderer.wheel_cache_mut().is_empty());
        assert_eq!(renderer.text_cache_mut().unwrap().cached_layout_count(), 0);
    }

    #[test]
    fn layout_cache_evicts_least_recently_used_after_a_hit() {
        let mut cache = DirectWriteTextCache::new().unwrap();
        let fmt = TextFormatKey::new("Segoe UI", 12.0, TextWeight::Normal, "en-US");
        let mut layout = |n: usize| {
            cache.get_or_create_layout(&n.to_string(), &fmt, 60.0, 20.0).unwrap()
        };
        let first = layout(0);
        let second = layout(1);
        for i in 2..MAX_TEXT_LAYOUT_CACHE {
            layout(i);
        }
        assert_eq!(layout(0), first);
        layout(MAX_TEXT_LAYOUT_CACHE);
        assert_eq!(layout(0), first);
        assert_ne!(layout(1), second);
        assert_eq!(cache.cached_layout_count(), MAX_TEXT_LAYOUT_CACHE);
    }

    #[test]
    fn text_layout_cache_separates_line_height_and_caches_measurements() {
        let mut cache = DirectWriteTextCache::new().expect("DirectWrite factory must initialize");
        let fmt = TextFormatKey::new("Segoe UI", 16.0, TextWeight::SemiBold, "en-US")
            .with_wrap(true)
            .with_ellipsis(true);
        let m_default = cache
            .measure_text("Cyberpunk 2077: Phantom Liberty", &fmt, 141.0, 40.0, None)
            .unwrap();
        let m_uniform = cache
            .measure_text(
                "Cyberpunk 2077: Phantom Liberty",
                &fmt,
                141.0,
                40.0,
                Some(20.0),
            )
            .unwrap();
        assert_eq!(cache.cached_layout_count(), 2);
        // Repeating with identical inputs must hit cache without growing layout count.
        let m_uniform_again = cache
            .measure_text(
                "Cyberpunk 2077: Phantom Liberty",
                &fmt,
                141.0,
                40.0,
                Some(20.0),
            )
            .unwrap();
        assert_eq!(m_uniform, m_uniform_again);
        let (measured, overhangs) = cache
            .measure_text_with_overhangs(
                "Cyberpunk 2077: Phantom Liberty",
                &fmt,
                141.0,
                40.0,
                Some(20.0),
            )
            .unwrap();
        assert_eq!(measured, m_uniform);
        assert!([overhangs.left, overhangs.top, overhangs.right, overhangs.bottom]
            .into_iter().all(f32::is_finite));
        assert_eq!(cache.cached_layout_count(), 2);
        assert!(m_default.width > 0.0 && m_uniform.height > 0.0);
    }

    #[test]
    fn print_dc_renders_non_uniform_direct2d_pixels() {
        use preysense_platform::windows::Win32::Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
        };

        let w = 64i32;
        let h = 64i32;
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = core::ptr::null_mut();
        // SAFETY: Creates a 64x64 32-bpp BGRA memory DIB section and compatible DC for testing.
        let (hdc, hbmp, old) = unsafe {
            let hdc = CreateCompatibleDC(None);
            assert!(!hdc.is_invalid());
            let hbmp =
                CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let old = SelectObject(hdc, hbmp.into());
            (hdc, hbmp, old)
        };

        let mut renderer = DashboardRenderer::new(RendererBackendMode::Software);
        renderer.set_print_dc(Some(hdc));
        let draw_res = renderer.render_frame(
            HWND::default(),
            PxSize {
                width: w,
                height: h,
            },
            DpiScale::STANDARD,
            false,
            Rgba::from_rgb(0x18, 0x1A, 0x1D),
            |canvas| {
                let fmt = TextFormatKey::new("Segoe UI", 12.0, TextWeight::Normal, "en-US");
                let mut span = TextStyleSpan {
                    start_utf16: 0,
                    length_utf16: 2,
                    weight: Some(TextWeight::Bold),
                    italic: false,
                    monospace: false,
                    font_size: None,
                    color: Some(Rgba::WHITE),
                };
                let mut rect = DipRect::new(4.0, 4.0, 50.0, 20.0);
                canvas.draw_styled_text("Hi", rect, &fmt, Rgba::WHITE, &[span], None)?;
                let first = canvas.surface.styled_layouts[0].layout.clone();
                rect.y += 3.0;
                canvas.draw_styled_text("Hi", rect, &fmt, Rgba::WHITE, &[span], None)?;
                assert_eq!(canvas.surface.styled_layouts.len(), 1);
                assert_eq!(canvas.surface.styled_layouts[0].layout, first);
                span.color = None;
                canvas.draw_styled_text("Hi", rect, &fmt, Rgba::WHITE, &[span], None)?;
                assert_eq!(canvas.surface.styled_layouts.len(), 2);
                let cold = canvas.surface.styled_layouts[1].layout.clone();
                let tabular = fmt.clone().with_tabular(true);
                canvas.draw_styled_text("42", rect, &tabular, Rgba::WHITE, &[], None)?;
                assert_eq!(canvas.surface.styled_layouts.len(), 2);
                for i in 2..MAX_STYLED_LAYOUT_CACHE {
                    canvas.draw_styled_text(&i.to_string(), rect, &tabular, Rgba::WHITE, &[span], None)?;
                }
                span.color = Some(Rgba::WHITE);
                canvas.draw_styled_text("Hi", rect, &fmt, Rgba::WHITE, &[span], None)?;
                canvas.draw_styled_text("New", rect, &fmt, Rgba::WHITE, &[span], None)?;
                let cache = &canvas.surface.styled_layouts;
                assert_eq!(cache.len(), MAX_STYLED_LAYOUT_CACHE);
                assert!(cache.iter().any(|entry| entry.layout == first));
                assert!(!cache.iter().any(|entry| entry.layout == cold));
                canvas.fill_rounded_rect(
                    DipRect::new(8.0, 8.0, 48.0, 48.0),
                    6.0,
                    Rgba::from_rgb(0x00, 0xAE, 0xC7),
                )
            },
        );
        renderer.set_print_dc(None);
        assert!(draw_res.is_ok(), "BindDC render failed: {draw_res:?}");

        // SAFETY: `bits` points to `w * h * 4` valid BGRA bytes owned by `hbmp` until deleted.
        let (corner, center) = unsafe {
            let slice = core::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
            let corner = [slice[0], slice[1], slice[2]];
            let mid = ((32 * w + 32) * 4) as usize;
            let center = [slice[mid], slice[mid + 1], slice[mid + 2]];
            let _ = SelectObject(hdc, old);
            let _ = DeleteObject(hbmp.into());
            let _ = DeleteDC(hdc);
            (corner, center)
        };
        assert_ne!(
            corner, center,
            "center cyan rect must differ from background"
        );
        assert_eq!(center, [0xC7, 0xAE, 0x00]); // BGRA for #00AEC7
    }

    #[test]
    fn backdrop_blur_replaces_sharp_pixels_on_premultiplied_hwnd_target() {
        use crate::window::{WindowConfig, WindowEvent, WindowEventHandler, WindowHost, create_window};
        struct Noop;
        impl WindowEventHandler for Noop {
            fn on_event(&mut self, _host: &mut WindowHost, _event: WindowEvent) {}
        }
        let hwnd = create_window(
            WindowConfig {
                title: "blur-test".into(),
                width_dip: 240.0,
                height_dip: 200.0,
                ..Default::default()
            },
            RendererBackendMode::Software,
            Box::new(Noop),
        )
        .expect("win");
        let mut r = DashboardRenderer::new(RendererBackendMode::Software);
        let mut before = Vec::new();
        let mut after = Vec::new();
        let mut blur_ok = false;
        let res = r.render_frame(
            hwnd,
            PxSize {
                width: 240,
                height: 200,
            },
            DpiScale::STANDARD,
            true,
            Rgba::TRANSPARENT,
            |canvas| {
                // Simulate translucent Glass card + razor-sharp white stripe behind popup.
                canvas.fill_rect(
                    DipRect::new(0.0, 0.0, 240.0, 200.0),
                    Rgba::from_rgba(0xFF, 0xFF, 0xFF, 0x20),
                )?;
                canvas.fill_rect(DipRect::new(100.0, 20.0, 8.0, 160.0), Rgba::WHITE)?;
                let dc = canvas.surface.target.cast::<ID2D1DeviceContext>().expect("dc");
                let read_px = |dc: &ID2D1DeviceContext, target: &ID2D1RenderTarget| -> Vec<[u8; 4]> {
                    let bprops = preysense_platform::windows::Win32::Graphics::Direct2D::D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        bitmapOptions: preysense_platform::windows::Win32::Graphics::Direct2D::D2D1_BITMAP_OPTIONS_CPU_READ
                            | preysense_platform::windows::Win32::Graphics::Direct2D::D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                        colorContext: core::mem::ManuallyDrop::new(None),
                    };
                    // SAFETY: Flushes pending commands and copies the target into a CPU-readable staging bitmap.
                    unsafe {
                        let _ = target.Flush(None, None);
                        let cpu_bmp = dc
                            .CreateBitmap(D2D_SIZE_U { width: 240, height: 200 }, None, 0, &bprops)
                            .expect("cpu bmp");
                        let src = D2D_RECT_U {
                            left: 0,
                            top: 0,
                            right: 240,
                            bottom: 200,
                        };
                        let dst = D2D_POINT_2U { x: 0, y: 0 };
                        cpu_bmp
                            .CopyFromRenderTarget(Some(&dst), target, Some(&src))
                            .expect("copy cpu");
                        let mapped = cpu_bmp
                            .Map(preysense_platform::windows::Win32::Graphics::Direct2D::D2D1_MAP_OPTIONS_READ)
                            .expect("map");
                        let sample = |x: i32, y: i32| -> [u8; 4] {
                            let row = mapped.bits.add((y * mapped.pitch as i32) as usize);
                            let p = row.add((x * 4) as usize);
                            [*p, *p.add(1), *p.add(2), *p.add(3)]
                        };
                        let out = vec![
                            sample(104, 30),
                            sample(104, 100),
                            sample(80, 100),
                            sample(120, 100),
                        ];
                        let _ = cpu_bmp.Unmap();
                        let _ = core::mem::ManuallyDrop::into_inner(bprops.colorContext);
                        out
                    }
                };
                before = read_px(&dc, &canvas.surface.target);
                blur_ok = canvas.try_draw_backdrop_blur(
                    DipRect::new(40.0, 40.0, 140.0, 120.0),
                    8.0,
                    20.0,
                );
                after = read_px(&dc, &canvas.surface.target);
                Ok(())
            },
        );
        r.release_surface();
        // SAFETY: Destroys the test window created above.
        let _ = unsafe {
            preysense_platform::windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd)
        };
        assert!(res.is_ok(), "render failed: {res:?}");
        assert!(blur_ok, "backdrop blur must succeed on premultiplied HWND target");
        // Outside popup remains untouched sharp white.
        assert_eq!(after[0], [255, 255, 255, 255]);
        // Inside popup, sharp white stripe MUST be replaced by blurred pixels (not kept at 255!).
        assert_eq!(before[1], [255, 255, 255, 255]);
        assert!(
            after[1][0] < 120 && after[1][3] < 120,
            "sharp stripe must be replaced by Gaussian blur, got {:?}",
            after[1]
        );
        // Neighboring background pixels gain soft blurred energy from the stripe.
        assert!(
            after[2][0] > before[2][0] && after[3][0] > before[3][0],
            "blur must spread horizontally: before={before:?} after={after:?}"
        );
    }

    #[test]
    fn rounded_rect_shadow_only_darkens_premultiplied_glass_target() {
        use crate::window::{WindowConfig, WindowEvent, WindowEventHandler, WindowHost, create_window};
        struct Noop;
        impl WindowEventHandler for Noop {
            fn on_event(&mut self, _host: &mut WindowHost, _event: WindowEvent) {}
        }
        let hwnd = create_window(
            WindowConfig {
                title: "shadow-glass-test".into(),
                width_dip: 240.0,
                height_dip: 200.0,
                ..Default::default()
            },
            RendererBackendMode::Software,
            Box::new(Noop),
        )
        .expect("win");
        let mut r = DashboardRenderer::new(RendererBackendMode::Software);
        let mut before = Vec::new();
        let mut after = Vec::new();
        let res = r.render_frame(
            hwnd,
            PxSize {
                width: 240,
                height: 200,
            },
            DpiScale::STANDARD,
            true,
            Rgba::TRANSPARENT,
            |canvas| {
                canvas.fill_rounded_rect(
                    DipRect::new(10.0, 10.0, 220.0, 180.0),
                    8.0,
                    Rgba::from_rgba(0xFF, 0xFF, 0xFF, 0x15),
                )?;
                let dc = canvas.surface.target.cast::<ID2D1DeviceContext>().expect("dc");
                let read_px = |dc: &ID2D1DeviceContext, target: &ID2D1RenderTarget| -> Vec<[u8; 4]> {
                    let bprops = preysense_platform::windows::Win32::Graphics::Direct2D::D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        bitmapOptions: preysense_platform::windows::Win32::Graphics::Direct2D::D2D1_BITMAP_OPTIONS_CPU_READ
                            | preysense_platform::windows::Win32::Graphics::Direct2D::D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                        colorContext: core::mem::ManuallyDrop::new(None),
                    };
                    // SAFETY: Copies target into CPU staging bitmap for verification.
                    unsafe {
                        let _ = target.Flush(None, None);
                        let cpu_bmp = dc
                            .CreateBitmap(D2D_SIZE_U { width: 240, height: 200 }, None, 0, &bprops)
                            .expect("cpu bmp");
                        let src = D2D_RECT_U { left: 0, top: 0, right: 240, bottom: 200 };
                        let dst = D2D_POINT_2U { x: 0, y: 0 };
                        cpu_bmp.CopyFromRenderTarget(Some(&dst), target, Some(&src)).expect("copy");
                        let mapped = cpu_bmp
                            .Map(preysense_platform::windows::Win32::Graphics::Direct2D::D2D1_MAP_OPTIONS_READ)
                            .expect("map");
                        let sample = |x: i32, y: i32| -> [u8; 4] {
                            let row = mapped.bits.add((y * mapped.pitch as i32) as usize);
                            let p = row.add((x * 4) as usize);
                            [*p, *p.add(1), *p.add(2), *p.add(3)]
                        };
                        let out = vec![
                            sample(120, 42), // +2 above popup? no, rect is 60..180, 50..140 -> 8 above
                            sample(120, 48), // 2 above
                            sample(58, 95),  // 2 left
                            sample(182, 95), // 2 right
                            sample(120, 142),// 2 below
                            sample(120, 148),// 8 below
                            sample(120, 158),// 18 below
                        ];
                        let _ = cpu_bmp.Unmap();
                        let _ = core::mem::ManuallyDrop::into_inner(bprops.colorContext);
                        out
                    }
                };
                before = read_px(&dc, &canvas.surface.target);
                canvas.draw_rounded_rect_shadow(
                    DipRect::new(60.0, 50.0, 120.0, 90.0),
                    8.0,
                    6.0,
                    8.0,
                    0.56,
                )?;
                let _ = canvas.blur_backdrop_rounded_rect(
                    DipRect::new(60.0, 50.0, 120.0, 90.0),
                    8.0,
                    28.0,
                    Rgba::from_rgba(0x42, 0x42, 0x47, 0x80),
                );
                after = read_px(&dc, &canvas.surface.target);
                Ok(())
            },
        );
        r.release_surface();
        // SAFETY: Destroys test window created above.
        let _ = unsafe {
            preysense_platform::windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd)
        };
        assert!(res.is_ok(), "render failed: {res:?}");
        eprintln!("SHADOW_BEFORE={before:?}");
        eprintln!("SHADOW_AFTER ={after:?}");
        for (i, (b, a)) in before.iter().zip(after.iter()).enumerate() {
            assert!(
                a[0] <= b[0] && a[1] <= b[1] && a[2] <= b[2],
                "shadow pixel {i} must darken, never brighten! before={b:?} after={a:?}"
            );
        }
    }
}
