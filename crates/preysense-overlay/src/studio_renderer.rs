//! Dedicated Direct2D + DirectWrite renderer for Overlay Studio v1 declarative presets.
//!
//! Renders all 6 `StudioElement` primitives (`Panel`, `Line`, `Bar`, `Graph`, `Text`,
//! `Metric`) into an isolated premultiplied 32-bpp BGRA `DibSurface` with:
//! - `D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE` (never corrupting layered-window alpha)
//! - OpenType tabular numerals (`tnum`) via DirectWrite `IDWriteTypography`
//! - System font resolution honoring `preset.font_family` + `preset.font_fallback`
//! - Pixel-snapped hairline dividers, rounded progress tracks/bars, and rolling
//!   history graphs with translucent area fill + dashed target reference lines
//! - Exact `StudioTelemetry::format_metric` output (`—` em dash when unavailable;
//!   never synthetic placeholder numbers)

use std::cell::Cell;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use preysense_contracts::TemperatureUnit;
use preysense_platform::windows::Foundation::Numerics::{Matrix3x2, Vector2};
use preysense_platform::windows::Win32::Foundation::RECT;
use preysense_platform::windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN,
    D2D1_FILL_MODE_WINDING, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use preysense_platform::windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_CAP_STYLE_FLAT,
    D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_CUSTOM, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_GAMMA_2_2, D2D1_LAYER_PARAMETERS, D2D1_LINE_JOIN_ROUND,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory,
    ID2D1DCRenderTarget, ID2D1Factory, ID2D1Geometry, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use preysense_platform::windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_PIXEL_GEOMETRY_FLAT,
    DWRITE_RENDERING_MODE_NATURAL, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection,
    IDWriteTextFormat, IDWriteTextLayout, IDWriteTypography,
};
use preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use preysense_platform::windows_core::{BOOL, HSTRING, w};

use crate::layout::{BASE_SCALE, SizeI, effective_scale};
use crate::native::DibSurface;
use crate::studio::{
    STUDIO_HISTORY_CAPACITY, StudioElement, StudioMetricId, StudioPalette, StudioPreset,
    StudioTelemetry, StudioTelemetryHistory, StudioTextAlign, StudioTextWeight, StudioThemeId,
    compute_auto_graph_bounds, studio_palette,
};
use crate::themes::RgbaColor;

const MAX_CACHED_FORMATS: usize = 64;
const MAX_CACHED_MASK_GEOMS: usize = 32;
const MAX_CACHED_TEXT_LAYOUTS: usize = 256;
const REFERENCE_DASHES: [f32; 2] = [4.0, 3.0];
const TEXT_GAMMA: f32 = 2.0;
const TEXT_ENHANCED_CONTRAST: f32 = 1.0;

#[inline]
const fn is_studio_device_lost(hr: i32) -> bool {
    // D2DERR_RECREATE_TARGET, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET
    matches!(hr as u32, 0x8899_000C | 0x887A_0005 | 0x887A_0007)
}

#[inline]
fn snap_stroke_coord(coord: f32, stroke_w: f32) -> f32 {
    if (stroke_w.round() as i32) & 1 == 1 {
        coord.floor() + 0.5
    } else {
        coord.round()
    }
}

#[inline]
fn snap_rect(rect: D2D_RECT_F) -> D2D_RECT_F {
    let left = rect.left.round();
    let top = rect.top.round();
    let right = rect.right.round().max(left + 1.0);
    let bottom = rect.bottom.round().max(top + 1.0);
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

/// Computes the DIP-to-pixel scale factor for a Studio preset derived cleanly from
/// `effective_scale(scale_percent, dpi_scale)` (so `100%` at `96 DPI` maps `1 DIP -> 1 px`).
pub fn studio_dip_scale(scale_percent: i32, dpi_scale: f32) -> f32 {
    effective_scale(scale_percent, dpi_scale) / BASE_SCALE
}

/// Computes the rendered pixel dimensions of `preset` at `scale`.
pub fn studio_pixel_size(preset: &StudioPreset, scale: f32) -> SizeI {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let width = (preset.size_dip.width * s).round().max(1.0) as i32;
    let height = (preset.size_dip.height * s).round().max(1.0) as i32;
    SizeI::new(width, height)
}

/// Per-frame rendering options for [`StudioOverlayRenderer`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StudioRenderOptions {
    pub theme_id: StudioThemeId,
    /// DIP-to-pixel scale factor (`studio_dip_scale(scale_percent, dpi_scale)`).
    pub scale: f32,
    /// Background opacity multiplier in `0..=100` (`100` preserves the palette's native alpha).
    pub background_opacity_percent: u32,
    /// Text opacity multiplier in `0..=100` (`100` preserves the palette's native text alpha).
    pub text_opacity_percent: u32,
    /// Optional corner radius override in DIPs (`None` uses `preset.corner_radius_dip`).
    pub corner_radius_override_dip: Option<f32>,
    /// Transparent-background mode (preserves saved opacity in config while drawing zero bg alpha).
    pub transparent_background: bool,
    pub temp_unit: TemperatureUnit,
}

impl Default for StudioRenderOptions {
    fn default() -> Self {
        Self {
            theme_id: StudioThemeId::Carbon,
            scale: 1.0,
            background_opacity_percent: 100,
            text_opacity_percent: 100,
            corner_radius_override_dip: None,
            transparent_background: false,
            temp_unit: TemperatureUnit::Celsius,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FormatCacheKey {
    family: String,
    weight_rank: u8,
    size_bits: u32,
}

struct CachedStudioTextLayout {
    family: String,
    weight_rank: u8,
    size_bits: u32,
    text: String,
    layout: IDWriteTextLayout,
    metrics: DWRITE_TEXT_METRICS,
    last_used: u64,
}

#[inline]
fn text_layout_cache_hash(family: &str, weight_rank: u8, size_bits: u32, text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    family.hash(&mut hasher);
    weight_rank.hash(&mut hasher);
    size_bits.hash(&mut hasher);
    text.hash(&mut hasher);
    hasher.finish()
}

#[inline]
fn studio_weight_rank(_weight: StudioTextWeight, _hero_bold: bool) -> u8 {
    2
}

/// Independent Direct2D + DirectWrite renderer dedicated to Overlay Studio v1 presets.
pub struct StudioOverlayRenderer {
    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    system_fonts: Option<IDWriteFontCollection>,
    tabular_typography: IDWriteTypography,
    render_target: ID2D1DCRenderTarget,
    dashed_stroke: ID2D1StrokeStyle,
    graph_stroke: ID2D1StrokeStyle,
    solid_brush: ID2D1SolidColorBrush,
    last_brush_color: Cell<Option<RgbaColor>>,
    surface: Option<DibSurface>,
    font_availability: HashMap<String, bool>,
    format_cache: HashMap<FormatCacheKey, IDWriteTextFormat>,
    text_layout_cache: HashMap<u64, CachedStudioTextLayout>,
    text_layout_tick: u64,
    metric_text_buf: String,
    mask_geom_cache: HashMap<([u32; 4], u32), ID2D1Geometry>,
}

impl std::fmt::Debug for StudioOverlayRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StudioOverlayRenderer")
            .field("has_surface", &self.surface.is_some())
            .field("cached_formats", &self.format_cache.len())
            .finish()
    }
}

impl StudioOverlayRenderer {
    /// Creates an isolated Direct2D/DirectWrite device for Studio overlay rendering.
    pub fn new() -> Option<Self> {
        // SAFETY: Creates dedicated single-threaded D2D factory, DC render target,
        // DirectWrite factory, tabular-figure typography, dashed stroke style, and
        // reusable solid color brush.
        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            let dwrite_factory: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;

            let mut system_fonts: Option<IDWriteFontCollection> = None;
            let _ = dwrite_factory.GetSystemFontCollection(&mut system_fonts, false);

            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let render_target = d2d_factory.CreateDCRenderTarget(&rt_props).ok()?;
            render_target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            if let Ok(params) = dwrite_factory.CreateCustomRenderingParams(
                TEXT_GAMMA,
                TEXT_ENHANCED_CONTRAST,
                0.0,
                DWRITE_PIXEL_GEOMETRY_FLAT,
                DWRITE_RENDERING_MODE_NATURAL,
            ) {
                render_target.SetTextRenderingParams(Some(&params));
            }

            let tabular_typography = dwrite_factory.CreateTypography().ok()?;
            tabular_typography
                .AddFontFeature(DWRITE_FONT_FEATURE {
                    nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                    parameter: 1,
                })
                .ok()?;

            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                dashStyle: D2D1_DASH_STYLE_CUSTOM,
                dashCap: D2D1_CAP_STYLE_FLAT,
                startCap: D2D1_CAP_STYLE_FLAT,
                endCap: D2D1_CAP_STYLE_FLAT,
                ..Default::default()
            };
            let dashed_stroke = d2d_factory
                .CreateStrokeStyle(&stroke_props, Some(&REFERENCE_DASHES))
                .ok()?;

            let graph_stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            };
            let graph_stroke = d2d_factory
                .CreateStrokeStyle(&graph_stroke_props, None)
                .ok()?;

            let initial_color = D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            };
            let solid_brush = render_target
                .CreateSolidColorBrush(&initial_color, None)
                .ok()?;

            Some(Self {
                d2d_factory,
                dwrite_factory,
                system_fonts,
                tabular_typography,
                render_target,
                dashed_stroke,
                graph_stroke,
                solid_brush,
                last_brush_color: Cell::new(Some(RgbaColor::new(255, 255, 255, 255))),
                surface: None,
                font_availability: HashMap::new(),
                format_cache: HashMap::new(),
                text_layout_cache: HashMap::new(),
                text_layout_tick: 0,
                metric_text_buf: String::with_capacity(24),
                mask_geom_cache: HashMap::new(),
            })
        }
    }

    pub fn surface(&self) -> Option<&DibSurface> {
        self.surface.as_ref()
    }

    pub fn clear_caches(&mut self) {
        self.font_availability.clear();
        self.format_cache.clear();
        self.text_layout_cache.clear();
        self.text_layout_tick = 0;
        self.mask_geom_cache.clear();
    }

    fn ensure_surface(&mut self, width: i32, height: i32) -> Option<&mut DibSurface> {
        let needs_new = self
            .surface
            .as_ref()
            .is_none_or(|s| s.width() != width || s.height() != height);
        if needs_new {
            self.surface = DibSurface::new(width, height);
        }
        self.surface.as_mut()
    }

    // Borrow the preset's font names. A warm frame needs no owned keys or
    // cloned family name, even when the primary font is unavailable.
    fn resolve_font_family<'a>(&mut self, primary: &'a str, fallback: &'a str) -> &'a str {
        for family in [primary, fallback] {
            let available = if let Some(&available) = self.font_availability.get(family) {
                available
            } else {
                let available = self.has_system_font(family);
                if self.font_availability.len() >= MAX_CACHED_FORMATS {
                    self.font_availability.clear();
                }
                self.font_availability.insert(family.into(), available);
                available
            };
            if available {
                return family;
            }
        }
        "Segoe UI"
    }

    fn has_system_font(&self, family: &str) -> bool {
        let Some(ref collection) = self.system_fonts else {
            return true;
        };
        let wide = HSTRING::from(family);
        let mut index = 0u32;
        let mut exists = BOOL(0);
        // SAFETY: Queries DirectWrite's read-only system font collection for `wide`.
        unsafe {
            collection
                .FindFamilyName(&wide, &mut index, &mut exists)
                .is_ok()
                && exists.as_bool()
        }
    }

    fn get_or_create_format(
        &mut self,
        family: &str,
        weight: StudioTextWeight,
        hero_bold: bool,
        size_px: f32,
    ) -> Option<IDWriteTextFormat> {
        let clamped_size = size_px.max(4.0);
        let weight_rank = studio_weight_rank(weight, hero_bold);
        let dwrite_weight = DWRITE_FONT_WEIGHT_BOLD;
        let key = FormatCacheKey {
            family: family.to_owned(),
            weight_rank,
            size_bits: clamped_size.to_bits(),
        };
        if let Some(cached) = self.format_cache.get(&key) {
            return Some(cached.clone());
        }
        let family_w = HSTRING::from(family);
        // SAFETY: Creates a DirectWrite text format on our owned factory.
        let format = unsafe {
            let fmt = self
                .dwrite_factory
                .CreateTextFormat(
                    &family_w,
                    None,
                    dwrite_weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    clamped_size,
                    w!(""),
                )
                .ok()?;
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            fmt
        };
        if self.format_cache.len() >= MAX_CACHED_FORMATS {
            self.format_cache.clear();
        }
        self.format_cache.insert(key, format.clone());
        Some(format)
    }

    fn get_or_create_mask_geometry(
        &mut self,
        rect: D2D_RECT_F,
        radius: f32,
    ) -> Option<ID2D1Geometry> {
        let key = (
            [
                rect.left.to_bits(),
                rect.top.to_bits(),
                rect.right.to_bits(),
                rect.bottom.to_bits(),
            ],
            radius.to_bits(),
        );
        if let Some(cached) = self.mask_geom_cache.get(&key) {
            return Some(cached.clone());
        }
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: Creates a device-independent rounded-rect geometry on our D2D factory.
        let geom: ID2D1Geometry = unsafe {
            self.d2d_factory
                .CreateRoundedRectangleGeometry(&rr)
                .ok()?
                .into()
        };
        if self.mask_geom_cache.len() >= MAX_CACHED_MASK_GEOMS {
            self.mask_geom_cache.clear();
        }
        self.mask_geom_cache.insert(key, geom.clone());
        Some(geom)
    }

    /// Renders one complete Studio HUD frame into the owned premultiplied DIB surface.
    /// Recovers once from recoverable D2D/DXGI device-loss HRESULTs by rebuilding
    /// the isolated render target and caches.
    pub fn render_frame(
        &mut self,
        preset: &StudioPreset,
        telemetry: &StudioTelemetry,
        history: &StudioTelemetryHistory,
        opts: StudioRenderOptions,
    ) -> Option<&DibSurface> {
        match self.render_frame_once(preset, telemetry, history, opts) {
            Ok(()) => self.surface.as_ref(),
            Err(Some(hr)) if is_studio_device_lost(hr) => {
                *self = Self::new()?;
                self.render_frame_once(preset, telemetry, history, opts)
                    .ok()?;
                self.surface.as_ref()
            }
            Err(_) => None,
        }
    }

    fn render_frame_once(
        &mut self,
        preset: &StudioPreset,
        telemetry: &StudioTelemetry,
        history: &StudioTelemetryHistory,
        opts: StudioRenderOptions,
    ) -> Result<(), Option<i32>> {
        let scale = if opts.scale.is_finite() && opts.scale > 0.0 {
            opts.scale
        } else {
            1.0
        };
        let size = studio_pixel_size(preset, scale);
        let width = size.width;
        let height = size.height;
        let palette = studio_palette(opts.theme_id);
        let resolved_font = self.resolve_font_family(&preset.font_family, &preset.font_fallback);

        let surface_hdc = self.ensure_surface(width, height).ok_or(None)?.hdc();
        let sub_rect = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };

        let opacity_pct = if opts.transparent_background {
            0
        } else {
            opts.background_opacity_percent.min(100)
        };
        let text_opacity_pct = opts.text_opacity_percent.min(100);

        let outer_radius_dip = opts
            .corner_radius_override_dip
            .unwrap_or(preset.corner_radius_dip)
            .clamp(0.0, 64.0);
        let outer_radius = (outer_radius_dip * scale)
            .min(width.min(height) as f32 * 0.5)
            .max(0.0);

        let outer_bg = scale_bg_alpha(palette.bg, opacity_pct);
        let outline_text = (opts.transparent_background || outer_bg.a < 150) && text_opacity_pct > 0;
        let outline_color = scale_alpha(palette.bg.with_alpha(165), text_opacity_pct);

        // SAFETY: Binds the owned premultiplied DIB DC to our private DC render target,
        // clears to transparent, draws outer background + every `StudioElement`, and balances
        // `BeginDraw` / `EndDraw`.
        unsafe {
            self.render_target
                .BindDC(surface_hdc, &sub_rect)
                .map_err(|e| Some(e.code().0))?;
            self.render_target.BeginDraw();
            self.render_target.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            // 1. Outer Studio canvas background (if enabled by preset).
            if preset.background && outer_bg.a > 0 {
                let outer_rect = D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: width as f32,
                    bottom: height as f32,
                };
                self.draw_rounded_panel(
                    outer_rect,
                    outer_bg,
                    outer_radius,
                );
            }

            // 2. Render every declarative StudioElement in exact z-order.
            for el in &preset.elements {
                match el {
                    StudioElement::Panel {
                        x,
                        y,
                        color,
                        w,
                        h,
                        radius,
                    } => {
                        let fill = scale_bg_alpha(palette.color(*color), opacity_pct);
                        if fill.a == 0 || *w <= 0.0 || *h <= 0.0 {
                            continue;
                        }
                        let rect = snap_rect(D2D_RECT_F {
                            left: *x * scale,
                            top: *y * scale,
                            right: (*x + *w) * scale,
                            bottom: (*y + *h) * scale,
                        });
                        let rw = rect.right - rect.left;
                        let rh = rect.bottom - rect.top;
                        let r = (*radius * scale).min(rw.min(rh) * 0.5).max(0.0);
                        self.draw_rounded_panel(
                            rect,
                            fill,
                            r,
                        );
                    }
                    StudioElement::Line {
                        x,
                        y,
                        color,
                        x2,
                        y2,
                    } => {
                        let stroke_color = scale_alpha(palette.color(*color), text_opacity_pct);
                        if stroke_color.a == 0 {
                            continue;
                        }
                        let stroke_w = if scale >= 1.75 { 2.0 } else { 1.0 };
                        let (mut sx1, mut sy1, mut sx2, mut sy2) =
                            (*x * scale, *y * scale, *x2 * scale, *y2 * scale);
                        let vertical = (*x - *x2).abs() < 0.01;
                        let horizontal = (*y - *y2).abs() < 0.01;
                        if vertical {
                            let snapped = snap_stroke_coord(sx1, stroke_w);
                            sx1 = snapped;
                            sx2 = snapped;
                            sy1 = sy1.round();
                            sy2 = sy2.round();
                        }
                        if horizontal {
                            let snapped = snap_stroke_coord(sy1, stroke_w);
                            sy1 = snapped;
                            sy2 = snapped;
                            sx1 = sx1.round();
                            sx2 = sx2.round();
                        }
                        let axis_aligned = vertical || horizontal;
                        if axis_aligned {
                            self.render_target
                                .SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
                        }
                        self.set_brush(stroke_color);
                        self.render_target.DrawLine(
                            Vector2 { x: sx1, y: sy1 },
                            Vector2 { x: sx2, y: sy2 },
                            &self.solid_brush,
                            stroke_w,
                            None,
                        );
                        if axis_aligned {
                            self.render_target
                                .SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        }
                    }
                    StudioElement::Bar {
                        x,
                        y,
                        color,
                        w,
                        h,
                        metric,
                        max,
                    } => {
                        self.draw_bar(
                            *x * scale,
                            *y * scale,
                            *w * scale,
                            *h * scale,
                            palette,
                            scale_alpha(palette.color(*color), text_opacity_pct),
                            telemetry.value_for(*metric),
                            *max,
                            opacity_pct,
                        );
                    }
                    StudioElement::Ring {
                        x,
                        y,
                        color,
                        radius,
                        thickness,
                        metric,
                        max,
                    } => {
                        self.draw_ring(
                            *x * scale,
                            *y * scale,
                            *radius * scale,
                            (*thickness * scale).max(1.5),
                            palette,
                            scale_alpha(palette.color(*color), text_opacity_pct),
                            telemetry.value_for(*metric),
                            *max,
                            opacity_pct,
                        );
                    }
                    StudioElement::Graph {
                        x,
                        y,
                        color,
                        w,
                        h,
                        metric,
                        min,
                        max,
                        target,
                        history_seconds,
                    } => {
                        self.draw_graph(
                            snap_rect(D2D_RECT_F {
                                left: *x * scale,
                                top: *y * scale,
                                right: (*x + *w) * scale,
                                bottom: (*y + *h) * scale,
                            }),
                            scale,
                            resolved_font,
                            palette,
                            scale_alpha(palette.color(*color), text_opacity_pct),
                            *metric,
                            *min,
                            *max,
                            *target,
                            *history_seconds,
                            history,
                            opacity_pct,
                            text_opacity_pct,
                        );
                    }
                    StudioElement::Text {
                        x,
                        y,
                        color,
                        text,
                        size,
                        weight,
                        align,
                    } => {
                        if text_opacity_pct == 0 {
                            continue;
                        }
                        self.draw_studio_text(
                            text,
                            resolved_font,
                            *weight,
                            false,
                            *size * scale,
                            *x * scale,
                            *y * scale,
                            *align,
                            scale_alpha(palette.color(*color), text_opacity_pct),
                            outline_color,
                            outline_text,
                        );
                    }
                    StudioElement::Metric {
                        x,
                        y,
                        color,
                        metric,
                        size,
                        weight,
                        align,
                        show_unit,
                        unit_size,
                    } => {
                        if text_opacity_pct == 0 {
                            continue;
                        }
                        let mut formatted = std::mem::take(&mut self.metric_text_buf);
                        telemetry.format_metric_into(
                            *metric,
                            *show_unit,
                            opts.temp_unit,
                            &mut formatted,
                        );
                        let text_color = scale_alpha(palette.color(*color), text_opacity_pct);
                        let value = if let Some(unit_size) = unit_size
                            && let Some((value, unit)) = split_value_and_unit(&formatted)
                        {
                            self.draw_studio_text(
                                unit, resolved_font, *weight, false, unit_size * scale,
                                (x + 1.0) * scale, (y + 1.5) * scale, StudioTextAlign::Left,
                                text_color, outline_color, outline_text,
                            );
                            value
                        } else {
                            &formatted
                        };
                        self.draw_studio_text(
                            value,
                            resolved_font,
                            *weight,
                            *size >= 24.0,
                            *size * scale,
                            *x * scale,
                            *y * scale,
                            *align,
                            text_color,
                            outline_color,
                            outline_text,
                        );
                        self.metric_text_buf = formatted;
                    }
                }
            }

            self.render_target
                .EndDraw(None, None)
                .map_err(|e| Some(e.code().0))?;
        }

        Ok(())
    }

    unsafe fn set_brush(&self, color: RgbaColor) {
        if self.last_brush_color.get() == Some(color) {
            return;
        }
        self.last_brush_color.set(Some(color));
        // SAFETY: Updates the reusable D2D solid color brush owned by this renderer.
        unsafe {
            self.solid_brush.SetColor(&color.to_d2d_color_f());
        }
    }

    unsafe fn draw_rounded_panel(
        &mut self,
        rect: D2D_RECT_F,
        fill: RgbaColor,
        radius: f32,
    ) {
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w <= 0.0 || h <= 0.0 || fill.a == 0 {
            return;
        }
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: Called inside an active `BeginDraw`/`EndDraw` pair.
        unsafe {
            self.set_brush(fill);
            self.render_target
                .FillRoundedRectangle(&rr, &self.solid_brush);
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_bar(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        palette: StudioPalette,
        fill_color: RgbaColor,
        value: Option<f64>,
        max_val: f32,
        opacity_pct: u32,
    ) {
        if w <= 0.0 || h <= 0.0 || max_val <= 0.0 {
            return;
        }
        let track_rect = snap_rect(D2D_RECT_F {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        });
        let snapped_w = track_rect.right - track_rect.left;
        let snapped_h = track_rect.bottom - track_rect.top;
        let radius = (snapped_h * 0.5).max(1.0);
        let track_rr = D2D1_ROUNDED_RECT {
            rect: track_rect,
            radiusX: radius,
            radiusY: radius,
        };
        // Use `line` at translucent alpha so the track stays legible both directly on `bg`
        // (Thermal Watch, Portable Power) and nested inside a `panel` (Dual Grid).
        let track_alpha = ((124 * opacity_pct.max(40)) / 100).min(255) as u8;
        let track_color = palette.line.with_alpha(track_alpha);

        // SAFETY: Called inside an active `BeginDraw`/`EndDraw` pair.
        unsafe {
            self.set_brush(track_color);
            self.render_target
                .FillRoundedRectangle(&track_rr, &self.solid_brush);

            let Some(raw) = value.filter(|v| v.is_finite() && *v > 0.0) else {
                return;
            };
            let frac = ((raw as f32) / max_val).clamp(0.0, 1.0);
            let fill_w = (snapped_w * frac).round();
            if fill_w <= 0.5 || fill_color.a == 0 {
                return;
            }
            if let Some(mask_geom) = self.get_or_create_mask_geometry(track_rect, radius) {
                let layer_params = D2D1_LAYER_PARAMETERS {
                    contentBounds: track_rect,
                    geometricMask: std::mem::ManuallyDrop::new(Some(mask_geom)),
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    ..Default::default()
                };
                self.render_target.PushLayer(&layer_params, None);
                let fill_rect = D2D_RECT_F {
                    left: track_rect.left,
                    top: track_rect.top,
                    right: (track_rect.left + fill_w).min(track_rect.right),
                    bottom: track_rect.bottom,
                };
                let fill_rr = D2D1_ROUNDED_RECT {
                    rect: fill_rect,
                    radiusX: radius.min(fill_w * 0.5),
                    radiusY: radius,
                };
                self.set_brush(fill_color);
                self.render_target
                    .FillRoundedRectangle(&fill_rr, &self.solid_brush);
                self.render_target.PopLayer();
                drop(std::mem::ManuallyDrop::into_inner(
                    layer_params.geometricMask,
                ));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_ring(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        thickness: f32,
        palette: StudioPalette,
        fill_color: RgbaColor,
        value: Option<f64>,
        max_val: f32,
        opacity_pct: u32,
    ) {
        if radius <= 2.0 || thickness <= 0.5 || max_val <= 0.0 {
            return;
        }
        let track_alpha = ((110 * opacity_pct.max(40)) / 100).min(255) as u8;
        let track_color = palette.line.with_alpha(track_alpha);
        let ellipse = D2D1_ELLIPSE {
            point: Vector2 { x: cx, y: cy },
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: Called inside an active `BeginDraw`/`EndDraw` pair.
        unsafe {
            self.set_brush(track_color);
            self.render_target
                .DrawEllipse(&ellipse, &self.solid_brush, thickness, None);
            let Some(raw) = value.filter(|v| v.is_finite() && *v > 0.0) else {
                return;
            };
            let frac = ((raw as f32) / max_val).clamp(0.0, 1.0);
            if frac <= 0.005 || fill_color.a == 0 {
                return;
            }
            if frac >= 0.999 {
                self.set_brush(fill_color);
                self.render_target
                    .DrawEllipse(&ellipse, &self.solid_brush, thickness, None);
                return;
            }
            let Ok(geom) = self.d2d_factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geom.Open() else {
                return;
            };
            const SEGMENTS: usize = 48;
            let steps = ((frac * SEGMENTS as f32).ceil() as usize).clamp(2, SEGMENTS);
            let start = -std::f32::consts::FRAC_PI_2;
            let sweep = frac * std::f32::consts::TAU;
            let mut pts = [Vector2 { x: 0.0, y: 0.0 }; SEGMENTS + 1];
            for (i, slot) in pts.iter_mut().enumerate().take(steps + 1) {
                let a = start + sweep * (i as f32 / steps as f32);
                *slot = Vector2 {
                    x: cx + a.cos() * radius,
                    y: cy + a.sin() * radius,
                };
            }
            sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLines(&pts[1..=steps]);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.set_brush(fill_color);
                self.render_target.DrawGeometry(
                    &geom,
                    &self.solid_brush,
                    thickness,
                    &self.graph_stroke,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_graph(
        &mut self,
        rect: D2D_RECT_F,
        scale: f32,
        resolved_font: &str,
        palette: StudioPalette,
        series_color: RgbaColor,
        metric: StudioMetricId,
        _min_val: f32,
        max_val: f32,
        target: f32,
        history_seconds: f32,
        history: &StudioTelemetryHistory,
        opacity_pct: u32,
        text_opacity_pct: u32,
    ) {
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w <= 1.0 || h <= 1.0 {
            return;
        }

        // Copy rolling history into zero-allocation stack buffer before computing dynamic bounds.
        let max_points = (history_seconds.round() as usize).clamp(2, STUDIO_HISTORY_CAPACITY);
        let mut scratch = [f32::NAN; STUDIO_HISTORY_CAPACITY];
        let count = history.copy_recent(metric, max_points, &mut scratch);
        let (g_min, g_max) = compute_auto_graph_bounds(&scratch[..count], max_val);
        let span = g_max - g_min;
        if !span.is_finite() || span <= 0.0 {
            return;
        }

        // A narrow strip has room for the trace only. Avoid the gradient,
        // clipping layer, grid and axis labels for these compact graphs.
        if h <= 16.0 * scale + 0.5 {
            let step = w / count.saturating_sub(1).max(1) as f32;
            let point = |i: usize, v: f32| Vector2 {
                x: rect.left + i as f32 * step,
                y: rect.bottom - ((v - g_min) / span).clamp(0.0, 1.0) * h,
            };
            // SAFETY: This brush belongs to the active render target.
            unsafe { self.set_brush(series_color) };
            for (i, pair) in scratch[..count].windows(2).enumerate() {
                if pair[0].is_finite() && pair[1].is_finite() {
                    // SAFETY: Both endpoints are bounded by the graph rectangle.
                    unsafe {
                        self.render_target.DrawLine(
                            point(i, pair[0]), point(i + 1, pair[1]), &self.solid_brush,
                            scale.max(1.0), None,
                        );
                    }
                }
            }
            return;
        }

        let radius = (4.0 * scale).min(w.min(h) * 0.5);
        let bg_fill = scale_bg_alpha(palette.panel, opacity_pct);

        // SAFETY: Draws rounded clipped graph panel, quartile gridlines, optional dashed target
        // line, vertical linear-gradient area fill, anti-aliased curve, glowing tip dot, and
        // live Y-axis scale labels inside an active `BeginDraw`/`EndDraw` pair.
        unsafe {
            if bg_fill.a > 0 {
                let rr = D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: radius,
                    radiusY: radius,
                };
                self.set_brush(bg_fill);
                self.render_target
                    .FillRoundedRectangle(&rr, &self.solid_brush);
            }

            let Some(mask_geom) = self.get_or_create_mask_geometry(rect, radius) else {
                return;
            };
            let layer_params = D2D1_LAYER_PARAMETERS {
                contentBounds: rect,
                geometricMask: std::mem::ManuallyDrop::new(Some(mask_geom)),
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                ..Default::default()
            };
            self.render_target.PushLayer(&layer_params, None);

            let pad_x = (2.5 * scale).min(w * 0.05);
            let pad_y = (1.5 * scale).min(h * 0.15);
            let plot_w = (w - pad_x * 2.0).max(1.0);
            let plot_h = (h - pad_y * 2.0).max(1.0);
            let map_y = |v: f32| -> f32 {
                let norm = ((v - g_min) / span).clamp(0.0, 1.0);
                rect.bottom - pad_y - norm * plot_h
            };

            // Subtle horizontal quartile grid lines (0.25, 0.50, 0.75 of height).
            let grid_alpha = ((45u32 * opacity_pct.max(35)) / 100).min(255) as u8;
            if grid_alpha > 0 {
                self.render_target
                    .SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
                self.set_brush(palette.line.with_alpha(grid_alpha));
                for frac in [0.25f32, 0.50, 0.75] {
                    let gy = snap_stroke_coord(rect.bottom - pad_y - frac * plot_h, 1.0);
                    self.render_target.DrawLine(
                        Vector2 {
                            x: rect.left,
                            y: gy,
                        },
                        Vector2 {
                            x: rect.right,
                            y: gy,
                        },
                        &self.solid_brush,
                        1.0,
                        None,
                    );
                }
                self.render_target
                    .SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }

            // Dashed reference line: explicit target on non-frametime graphs, or live mean on
            // frametime graphs (omitted whenever the graph is empty).
            let dash_value = if metric == StudioMetricId::FrameMs {
                if count > 0 {
                    StudioTelemetryHistory::finite_mean(&scratch[..count])
                } else {
                    None
                }
            } else {
                Some(target)
            };
            if let Some(ref_val) = dash_value
                && ref_val > g_min
                && ref_val < g_max
                && text_opacity_pct > 0
            {
                let ty = snap_stroke_coord(map_y(ref_val), 1.0);
                self.render_target
                    .SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
                self.set_brush(scale_alpha(palette.muted.with_alpha(150), text_opacity_pct));
                self.render_target.DrawLine(
                    Vector2 {
                        x: rect.left,
                        y: ty,
                    },
                    Vector2 {
                        x: rect.right,
                        y: ty,
                    },
                    &self.solid_brush,
                    1.0,
                    Some(&self.dashed_stroke),
                );
                self.render_target
                    .SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }

            if count > 0 && series_color.a > 0 {
                let denom = (max_points.saturating_sub(1)).max(1) as f32;
                let step_x = plot_w / denom;
                let x_start = rect.right - pad_x - (count.saturating_sub(1) as f32) * step_x;
                let stroke_w = (1.6 * scale).max(1.25);

                let area_brush = {
                    let top_a = ((u32::from(series_color.a) * 76 + 127) / 255).min(255) as u8;
                    let bot_a = ((u32::from(series_color.a) * 5 + 127) / 255).min(255) as u8;
                    let stops = [
                        D2D1_GRADIENT_STOP {
                            position: 0.0,
                            color: series_color.with_alpha(top_a).to_d2d_color_f(),
                        },
                        D2D1_GRADIENT_STOP {
                            position: 1.0,
                            color: series_color.with_alpha(bot_a).to_d2d_color_f(),
                        },
                    ];
                    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: Vector2 {
                            x: rect.left,
                            y: rect.top,
                        },
                        endPoint: Vector2 {
                            x: rect.left,
                            y: rect.bottom,
                        },
                    };
                    self.render_target
                        .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                        .ok()
                        .and_then(|collection| {
                            self.render_target
                                .CreateLinearGradientBrush(&props, None, &collection)
                                .ok()
                        })
                };

                let mut seg_start = 0usize;
                while seg_start < count {
                    while seg_start < count && !scratch[seg_start].is_finite() {
                        seg_start += 1;
                    }
                    if seg_start >= count {
                        break;
                    }
                    let mut seg_end = seg_start;
                    while seg_end < count && scratch[seg_end].is_finite() {
                        seg_end += 1;
                    }
                    let seg_len = seg_end - seg_start;
                    if seg_len == 1 {
                        let px = x_start + seg_start as f32 * step_x;
                        let py = map_y(scratch[seg_start]);
                        let dot_r = (1.8 * scale).max(1.4);
                        let dot = D2D1_ELLIPSE {
                            point: Vector2 { x: px, y: py },
                            radiusX: dot_r,
                            radiusY: dot_r,
                        };
                        self.set_brush(series_color);
                        self.render_target.FillEllipse(&dot, &self.solid_brush);
                    } else if seg_len >= 2 {
                        let outline = self
                            .d2d_factory
                            .CreatePathGeometry()
                            .ok()
                            .and_then(|g| g.Open().ok().map(|s| (g, s)));
                        let area = self
                            .d2d_factory
                            .CreatePathGeometry()
                            .ok()
                            .and_then(|g| g.Open().ok().map(|s| (g, s)));
                        if let Some((_, ref area_sink)) = area {
                            area_sink.SetFillMode(D2D1_FILL_MODE_WINDING);
                        }
                        let first_x = x_start + seg_start as f32 * step_x;
                        let first_pt = Vector2 {
                            x: first_x,
                            y: map_y(scratch[seg_start]),
                        };
                        let last_x = x_start + (seg_end - 1) as f32 * step_x;

                        if let Some((_, ref sink)) = outline {
                            sink.BeginFigure(first_pt, D2D1_FIGURE_BEGIN_HOLLOW);
                        }
                        if let Some((_, ref sink)) = area {
                            sink.BeginFigure(first_pt, D2D1_FIGURE_BEGIN_FILLED);
                        }
                        for (idx, &val) in scratch
                            .iter()
                            .enumerate()
                            .take(seg_end)
                            .skip(seg_start + 1)
                        {
                            let pt = Vector2 {
                                x: x_start + idx as f32 * step_x,
                                y: map_y(val),
                            };
                            if let Some((_, ref sink)) = outline {
                                sink.AddLine(pt);
                            }
                            if let Some((_, ref sink)) = area {
                                sink.AddLine(pt);
                            }
                        }
                        if let Some((area_geom, sink)) = area {
                            sink.AddLine(Vector2 {
                                x: last_x,
                                y: rect.bottom,
                            });
                            sink.AddLine(Vector2 {
                                x: first_x,
                                y: rect.bottom,
                            });
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            let _ = sink.Close();
                            if let Some(ref grad_brush) = area_brush {
                                self.render_target
                                    .FillGeometry(&area_geom, grad_brush, None);
                            } else {
                                self.set_brush(series_color.with_alpha(52));
                                self.render_target
                                    .FillGeometry(&area_geom, &self.solid_brush, None);
                            }
                        }
                        if let Some((outline_geom, sink)) = outline {
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            let _ = sink.Close();
                            self.set_brush(series_color);
                            self.render_target.DrawGeometry(
                                &outline_geom,
                                &self.solid_brush,
                                stroke_w,
                                Some(&self.graph_stroke),
                            );
                        }
                    }
                    seg_start = seg_end;
                }

                // Subtle glowing tip dot at the newest finite sample.
                if let Some((tip_idx, &tip_val)) = scratch[..count]
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, v)| v.is_finite())
                {
                    let tx = x_start + tip_idx as f32 * step_x;
                    let ty = map_y(tip_val);
                    let glow_r = (4.2 * scale).max(3.0);
                    let glow = D2D1_ELLIPSE {
                        point: Vector2 { x: tx, y: ty },
                        radiusX: glow_r,
                        radiusY: glow_r,
                    };
                    let glow_a = ((u32::from(series_color.a) * 64 + 127) / 255).min(255) as u8;
                    self.set_brush(series_color.with_alpha(glow_a));
                    self.render_target.FillEllipse(&glow, &self.solid_brush);

                    let core_r = (2.1 * scale).max(1.5);
                    let core = D2D1_ELLIPSE {
                        point: Vector2 { x: tx, y: ty },
                        radiusX: core_r,
                        radiusY: core_r,
                    };
                    self.set_brush(series_color);
                    self.render_target.FillEllipse(&core, &self.solid_brush);
                }
            }

            // Auto-updating live Y-axis scale labels tucked inside the right edge (wide graphs only).
            let label_size = (8.0 * scale).max(6.0);
            if h >= label_size * 2.6 && w >= 100.0 * scale && text_opacity_pct > 0 {
                let mut label_buf = [0u8; 32];
                let max_label = {
                    use std::io::Write as _;
                    let mut cursor = std::io::Cursor::new(&mut label_buf[..]);
                    let _ = match metric {
                        StudioMetricId::FrameMs => write!(cursor, "{g_max:.0}ms"),
                        _ => write!(cursor, "{g_max:.0}"),
                    };
                    let n = cursor.position() as usize;
                    std::str::from_utf8(&label_buf[..n]).unwrap_or("")
                };
                let label_color = scale_alpha(palette.muted.with_alpha(190), text_opacity_pct);
                let label_x = (rect.right - 4.0 * scale).round();
                let top_label_y = (rect.top + 2.0 * scale).round();
                let bot_label_y = (rect.bottom - label_size - 3.5 * scale).round();
                self.draw_studio_text(
                    max_label,
                    resolved_font,
                    StudioTextWeight::Regular,
                    false,
                    label_size,
                    label_x,
                    top_label_y,
                    StudioTextAlign::Right,
                    label_color,
                    palette.bg.with_alpha(165),
                    false,
                );
                self.draw_studio_text(
                    "0",
                    resolved_font,
                    StudioTextWeight::Regular,
                    false,
                    label_size,
                    label_x,
                    bot_label_y,
                    StudioTextAlign::Right,
                    label_color,
                    palette.bg.with_alpha(165),
                    false,
                );
            }

            self.render_target.PopLayer();
            drop(std::mem::ManuallyDrop::into_inner(
                layer_params.geometricMask,
            ));

            // Crisp outer hairline around the graph frame.
            let border_alpha = scale_alpha(palette.line, opacity_pct.max(35)).a / 2;
            if border_alpha > 0 {
                let inset = D2D_RECT_F {
                    left: rect.left + 0.5,
                    top: rect.top + 0.5,
                    right: (rect.right - 0.5).max(rect.left + 0.5),
                    bottom: (rect.bottom - 0.5).max(rect.top + 0.5),
                };
                let rr = D2D1_ROUNDED_RECT {
                    rect: inset,
                    radiusX: (radius - 0.5).max(0.0),
                    radiusY: (radius - 0.5).max(0.0),
                };
                self.set_brush(palette.line.with_alpha(border_alpha));
                self.render_target
                    .DrawRoundedRectangle(&rr, &self.solid_brush, 1.0, None);
            }
        }
    }

    fn get_or_create_text_layout(
        &mut self,
        text: &str,
        family: &str,
        weight: StudioTextWeight,
        hero_bold: bool,
        size_px: f32,
    ) -> Option<(IDWriteTextLayout, DWRITE_TEXT_METRICS)> {
        let clamped_size = size_px.max(4.0);
        let size_bits = clamped_size.to_bits();
        let weight_rank = studio_weight_rank(weight, hero_bold);
        let hash = text_layout_cache_hash(family, weight_rank, size_bits, text);
        self.text_layout_tick = self.text_layout_tick.wrapping_add(1);
        let tick = self.text_layout_tick;

        if let Some(entry) = self.text_layout_cache.get_mut(&hash)
            && entry.weight_rank == weight_rank
            && entry.size_bits == size_bits
            && entry.text == text
            && entry.family == family
        {
            entry.last_used = tick;
            return Some((entry.layout.clone(), entry.metrics));
        }

        let format = self.get_or_create_format(family, weight, hero_bold, clamped_size)?;

        let mut stack_wide = [0u16; 96];
        let mut heap_wide = Vec::new();
        let wide: &[u16] = if text.len() <= stack_wide.len() {
            let mut n = 0usize;
            for code in text.encode_utf16() {
                stack_wide[n] = code;
                n += 1;
            }
            &stack_wide[..n]
        } else {
            heap_wide.extend(text.encode_utf16());
            &heap_wide
        };

        // SAFETY: Creates a DirectWrite text layout with tabular figures applied.
        let (layout, metrics) = unsafe {
            let layout = self
                .dwrite_factory
                .CreateTextLayout(wide, &format, 4096.0, 1024.0)
                .ok()?;
            if !wide.is_empty() {
                let _ = layout.SetTypography(
                    &self.tabular_typography,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: wide.len() as u32,
                    },
                );
            }
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics).ok()?;
            (layout, metrics)
        };

        if !self.text_layout_cache.contains_key(&hash)
            && self.text_layout_cache.len() >= MAX_CACHED_TEXT_LAYOUTS
            && let Some(&evict_key) = self
                .text_layout_cache
                .iter()
                .min_by_key(|(_, v)| v.last_used)
                .map(|(k, _)| k)
        {
            self.text_layout_cache.remove(&evict_key);
        }

        self.text_layout_cache.insert(
            hash,
            CachedStudioTextLayout {
                family: family.to_owned(),
                weight_rank,
                size_bits,
                text: text.to_owned(),
                layout: layout.clone(),
                metrics,
                last_used: tick,
            },
        );
        Some((layout, metrics))
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_studio_text(
        &mut self,
        text: &str,
        family: &str,
        weight: StudioTextWeight,
        hero_bold: bool,
        size_px: f32,
        x: f32,
        y: f32,
        align: StudioTextAlign,
        color: RgbaColor,
        outline_color: RgbaColor,
        outline: bool,
    ) {
        if text.is_empty() || color.a == 0 {
            return;
        }
        let Some((layout, metrics)) =
            self.get_or_create_text_layout(text, family, weight, hero_bold, size_px)
        else {
            return;
        };

        // SAFETY: Draws a cached DirectWrite text layout inside an active `BeginDraw`/`EndDraw` pair.
        unsafe {
            let draw_x = match align {
                StudioTextAlign::Left => (x - metrics.left).round(),
                StudioTextAlign::Center => {
                    (x - metrics.widthIncludingTrailingWhitespace * 0.5 - metrics.left).round()
                }
                StudioTextAlign::Right => {
                    (x - metrics.widthIncludingTrailingWhitespace - metrics.left).round()
                }
            };
            let draw_y = if align == StudioTextAlign::Center {
                (y - metrics.height * 0.5 - metrics.top).round()
            } else {
                y.round()
            };

            if outline {
                self.set_brush(outline_color);
                for (ox, oy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
                    self.render_target.DrawTextLayout(
                        Vector2 {
                            x: draw_x + ox,
                            y: draw_y + oy,
                        },
                        &layout,
                        &self.solid_brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
            }
            self.set_brush(color);
            self.render_target.DrawTextLayout(
                Vector2 {
                    x: draw_x,
                    y: draw_y,
                },
                &layout,
                &self.solid_brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
    }
}

#[inline]
pub fn split_value_and_unit(s: &str) -> Option<(&str, &str)> {
    let idx = s.find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')?;
    if idx == 0 {
        return None;
    }
    let (val, unit) = s.split_at(idx);
    let unit = unit.trim_start();
    (!unit.is_empty()).then_some((val, unit))
}

#[inline]
fn scale_alpha(color: RgbaColor, opacity_pct: u32) -> RgbaColor {
    let scaled = ((u32::from(color.a) * opacity_pct.min(100) + 50) / 100).min(255) as u8;
    color.with_alpha(scaled)
}

/// Scales background/panel opacity so 100% is truly opaque (`alpha = 255`) on every
/// Studio palette — including `Obsidian`, `Carbon`, and `Clear` — while still scaling
/// smoothly downward when the user lowers Background Opacity.
#[inline]
fn scale_bg_alpha(color: RgbaColor, opacity_pct: u32) -> RgbaColor {
    if color.a == 0 {
        return color;
    }
    let pct = opacity_pct.min(100);
    if pct >= 100 {
        color.with_alpha(255)
    } else {
        scale_alpha(color, pct)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::studio::{builtin_studio_preset, builtin_studio_presets};

    fn fnv1a_64(bytes: &[u8]) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }

    #[test]
    fn all_studio_presets_render_valid_distinct_premultiplied_frames() {
        let Some(mut renderer) = StudioOverlayRenderer::new() else {
            return;
        };
        let telemetry = StudioTelemetry::preview_sample();
        let history = StudioTelemetryHistory::preview_sample();

        let mut dims = HashSet::new();
        let mut hashes = HashSet::new();

        for preset in builtin_studio_presets() {
            let opts = StudioRenderOptions {
                theme_id: preset.theme_id,
                scale: studio_dip_scale(100, 1.0),
                ..Default::default()
            };
            let surface = renderer
                .render_frame(preset, &telemetry, &history, opts)
                .unwrap_or_else(|| panic!("preset {} failed to render", preset.id));

            assert_eq!(surface.width(), preset.size_dip.width.round() as i32);
            assert_eq!(surface.height(), preset.size_dip.height.round() as i32);

            let pixels = surface.pixels_bgra();
            let opaque_count = pixels.as_chunks::<4>().0.iter().filter(|px| px[3] > 0).count();
            assert!(
                opaque_count > 100,
                "preset {} rendered nearly empty frame",
                preset.id
            );

            // Outer rounded corner pixel (0, 0) must remain cleanly transparent.
            if preset.corner_radius_dip >= 4.0 {
                assert_eq!(
                    surface.pixel_bgra(0, 0).unwrap().3,
                    0,
                    "preset {} leaked alpha into rounded corner",
                    preset.id
                );
            }

            dims.insert((surface.width(), surface.height()));
            assert!(
                hashes.insert(fnv1a_64(pixels)),
                "preset {} collided with another preset's rendered pixels",
                preset.id
            );
        }

        // Every built-in layout has its own unique dimensions and pixel hash.
        assert_eq!(dims.len(), builtin_studio_presets().len());
        assert_eq!(hashes.len(), builtin_studio_presets().len());

        // Verify different palettes on the same layout produce distinct pixel hashes.
        let bench = builtin_studio_preset("03-benchmark-stack").unwrap();
        let mut palette_hashes = HashSet::new();
        for theme_id in StudioThemeId::ALL {
            let surf = renderer
                .render_frame(
                    bench,
                    &telemetry,
                    &history,
                    StudioRenderOptions {
                        theme_id,
                        ..Default::default()
                    },
                )
                .expect("palette render");
            assert!(
                palette_hashes.insert(fnv1a_64(surf.pixels_bgra())),
                "palette {theme_id:?} collided with another palette"
            );
        }
        assert_eq!(palette_hashes.len(), StudioThemeId::ALL.len());
    }

    #[test]
    fn unavailable_telemetry_draws_empty_bar_tracks_and_minimal_mode_keeps_transparent_bg() {
        let Some(mut renderer) = StudioOverlayRenderer::new() else {
            return;
        };
        let dual = builtin_studio_preset("06-dual-grid").unwrap();
        let empty = StudioTelemetry::default();
        let history = StudioTelemetryHistory::new();

        let empty_hash = fnv1a_64(
            renderer
                .render_frame(dual, &empty, &history, StudioRenderOptions::default())
                .expect("empty render")
                .pixels_bgra(),
        );
        let filled_hash = fnv1a_64(
            renderer
                .render_frame(
                    dual,
                    &StudioTelemetry::preview_sample(),
                    &history,
                    StudioRenderOptions::default(),
                )
                .expect("filled render")
                .pixels_bgra(),
        );
        assert_ne!(empty_hash, filled_hash);

        // Transparent mode draws zero background alpha in empty interior space.
        let fps_lite = builtin_studio_preset("01-fps-lite").unwrap();
        let transparent_surf = renderer
            .render_frame(
                fps_lite,
                &StudioTelemetry::preview_sample(),
                &history,
                StudioRenderOptions {
                    transparent_background: true,
                    ..Default::default()
                },
            )
            .expect("transparent render");
        assert_eq!(transparent_surf.pixel_bgra(2, 58).unwrap().3, 0);
    }

    #[test]
    fn frametime_lab_graph_renders_distinct_curve_pixels_when_history_populated() {
        let Some(mut renderer) = StudioOverlayRenderer::new() else {
            return;
        };
        let lab = builtin_studio_preset("04-frametime-lab").unwrap();
        let telemetry = StudioTelemetry::preview_sample();

        let no_hist = fnv1a_64(
            renderer
                .render_frame(
                    lab,
                    &telemetry,
                    &StudioTelemetryHistory::new(),
                    StudioRenderOptions::default(),
                )
                .expect("no-history render")
                .pixels_bgra(),
        );
        let with_hist = fnv1a_64(
            renderer
                .render_frame(
                    lab,
                    &telemetry,
                    &StudioTelemetryHistory::preview_sample(),
                    StudioRenderOptions::default(),
                )
                .expect("history render")
                .pixels_bgra(),
        );
        assert_ne!(no_hist, with_hist);
        assert_eq!(StudioTelemetryHistory::finite_mean(&[]), None);
        assert_eq!(
            StudioTelemetryHistory::finite_mean(&[f32::NAN, -1.0]),
            None
        );
        assert_eq!(StudioTelemetryHistory::finite_mean(&[6.0, 8.0]), Some(7.0));
        assert!(lab.elements.iter().any(|el| matches!(
            el,
            StudioElement::Metric {
                metric: StudioMetricId::FrameMsAvg,
                ..
            }
        )));
    }

    #[test]
    fn fractional_scale_divider_lines_stay_single_pixel_sharp() {
        let Some(mut renderer) = StudioOverlayRenderer::new() else {
            return;
        };
        let preset = StudioPreset {
            preset_version: 1,
            id: "test-divider".to_owned(),
            name: "Test Divider".to_owned(),
            category: "Test".to_owned(),
            description: "Crisp hairline check".to_owned(),
            size_dip: crate::studio::StudioSizeDip {
                width: 80.0,
                height: 40.0,
            },
            anchor: crate::studio::StudioAnchor::TopLeft,
            margin_dip: 0.0,
            theme_id: StudioThemeId::Contrast,
            font_family: "Segoe UI".to_owned(),
            font_fallback: "Arial".to_owned(),
            background: false,
            corner_radius_dip: 0.0,
            unavailable_policy: crate::studio::StudioUnavailablePolicy::Dash,
            elements: vec![StudioElement::Line {
                x: 10.0,
                y: 20.0,
                color: crate::studio::StudioColorRole::Line,
                x2: 70.0,
                y2: 20.0,
            }],
        };
        let surf = renderer
            .render_frame(
                &preset,
                &StudioTelemetry::default(),
                &StudioTelemetryHistory::new(),
                StudioRenderOptions {
                    theme_id: StudioThemeId::Contrast,
                    scale: 1.5,
                    ..Default::default()
                },
            )
            .expect("divider render");
        let mid_x = surf.width() / 2;
        let nonzero_rows: Vec<i32> = (0..surf.height())
            .filter(|&y| surf.pixel_bgra(mid_x, y).unwrap().3 > 0)
            .collect();
        assert_eq!(
            nonzero_rows.len(),
            1,
            "expected razor-sharp 1px horizontal divider at 1.5x scale, got rows {nonzero_rows:?}"
        );
        assert_eq!(surf.pixel_bgra(mid_x, nonzero_rows[0]).unwrap().3, 255);
        assert_eq!(snap_stroke_coord(10.3, 1.0), 10.5);
        assert_eq!(snap_stroke_coord(10.3, 2.0), 10.0);
    }

    #[test]
    fn studio_background_100_is_fully_opaque_and_text_opacity_scales_graphs() {
        let mut renderer = StudioOverlayRenderer::new().expect("studio renderer");
        let preset = StudioPreset {
            preset_version: 1,
            id: "test-opacity".to_owned(),
            name: "Test Opacity".to_owned(),
            category: "Test".to_owned(),
            description: "Opacity check".to_owned(),
            size_dip: crate::studio::StudioSizeDip {
                width: 80.0,
                height: 40.0,
            },
            anchor: crate::studio::StudioAnchor::TopLeft,
            margin_dip: 0.0,
            theme_id: StudioThemeId::Obsidian,
            font_family: "Segoe UI".to_owned(),
            font_fallback: "Arial".to_owned(),
            background: true,
            corner_radius_dip: 0.0,
            unavailable_policy: crate::studio::StudioUnavailablePolicy::Dash,
            elements: vec![StudioElement::Line {
                x: 10.0,
                y: 20.0,
                color: crate::studio::StudioColorRole::Accent,
                x2: 70.0,
                y2: 20.0,
            }],
        };
        for theme_id in [StudioThemeId::Obsidian, StudioThemeId::Carbon, StudioThemeId::Clear] {
            let surf = renderer
                .render_frame(
                    &preset,
                    &StudioTelemetry::default(),
                    &StudioTelemetryHistory::new(),
                    StudioRenderOptions {
                        theme_id,
                        background_opacity_percent: 100,
                        text_opacity_percent: 0,
                        ..Default::default()
                    },
                )
                .expect("bg render");
            assert_eq!(
                surf.pixel_bgra(2, 2).unwrap().3,
                255,
                "{theme_id:?} background at 100% must be opaque"
            );
        }

        let bar_preset = StudioPreset {
            background: false,
            elements: vec![StudioElement::Bar {
                x: 0.0,
                y: 10.0,
                color: crate::studio::StudioColorRole::Cpu,
                w: 80.0,
                h: 20.0,
                metric: StudioMetricId::CpuLoad,
                max: 100.0,
            }],
            ..preset
        };
        let tel = StudioTelemetry {
            cpu_load: Some(100.0),
            ..Default::default()
        };
        let full = renderer
            .render_frame(
                &bar_preset,
                &tel,
                &StudioTelemetryHistory::new(),
                StudioRenderOptions {
                    theme_id: StudioThemeId::Obsidian,
                    transparent_background: true,
                    background_opacity_percent: 0,
                    text_opacity_percent: 100,
                    ..Default::default()
                },
            )
            .expect("full bar");
        let a_full = full.pixel_bgra(40, 20).unwrap().3;
        let dim = renderer
            .render_frame(
                &bar_preset,
                &tel,
                &StudioTelemetryHistory::new(),
                StudioRenderOptions {
                    theme_id: StudioThemeId::Obsidian,
                    transparent_background: true,
                    background_opacity_percent: 0,
                    text_opacity_percent: 10,
                    ..Default::default()
                },
            )
            .expect("dim bar");
        let a_dim = dim.pixel_bgra(40, 20).unwrap().3;
        assert!(
            a_full > 200 && a_dim < a_full / 2,
            "expected text opacity 10% to dim bar fill: full={a_full}, dim={a_dim}"
        );
    }
}
