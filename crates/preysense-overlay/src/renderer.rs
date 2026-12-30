//! Independent Direct2D + DirectWrite overlay renderer using a dedicated
//! `ID2D1DCRenderTarget` bound to a premultiplied 32-bpp DIB surface.
//!
//! Guarantees:
//! - Never shares a D2D/D3D device with the Dashboard renderer.
//! - Lazily created only when the overlay actually renders and torn down cleanly
//!   when stopped or disposed (zero idle graphics resources).
//! - Uses `D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE` so ClearType never corrupts
//!   layered-window alpha transparency.
//! - Enables OpenType tabular numerals (`tnum`) via DirectWrite `IDWriteTypography`
//!   so live values keep crisp aligned digits without horizontal jitter.
//! - Renders GPU traces dashed (`D2D1_DASH_STYLE_DASH`) when sharing a plot with
//!   a CPU trace in both horizontal and vertical orientations.

use std::cell::Cell;
use std::collections::HashMap;

use preysense_platform::windows::Foundation::Numerics::{Matrix3x2, Vector2};
use preysense_platform::windows::Win32::Foundation::RECT;
use preysense_platform::windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_FILL_MODE_WINDING,
    D2D1_PIXEL_FORMAT,
};
use preysense_platform::windows::Win32::Graphics::Direct2D::{
    D2D1_CAP_STYLE_FLAT, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_CUSTOM, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_LAYER_PARAMETERS,
    D2D1_LINE_JOIN_ROUND, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory,
    ID2D1Geometry, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use preysense_platform::windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_METRICS, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_LINE_METRICS, DWRITE_PIXEL_GEOMETRY_FLAT, DWRITE_RENDERING_MODE_NATURAL,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWriteCreateFactory, IDWriteFactory,
    IDWriteFontCollection, IDWriteTextFormat, IDWriteTextLayout, IDWriteTypography,
};
use preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use preysense_platform::windows_core::{BOOL, w};

use crate::graphs::{
    GRAPH_HEIGHT, GRAPH_WIDTH, GraphPlotStyle, GraphStore, INLINE_GRAPH_HEIGHT, PlotScratch,
    TraceDashStyle, effective_corner_radius,
};
use crate::layout::{
    BASE_FONT_SIZE, BASE_LINE_HEIGHT, BASE_LINE_SPACING, BASE_PAD_X, BASE_RPM_FONT_SIZE, CROSS_GAP,
    OverlayFontKind, OverlayLayoutMetrics, RectI, TextMeasurer, descriptive_label,
    format_nonneg_i32, resolve_slot_metric, scale_px,
};
use crate::native::DibSurface;
use crate::themes::{
    ResolvedOverlayAppearance, RgbaColor,
};

const MAX_TEXT_LAYOUTS_PER_KIND: usize = 64;
const MAX_CACHED_MASK_GEOMS: usize = 32;
const GPU_TRACE_DASHES: [f32; 2] = [4.0, 3.0];
const TEXT_GAMMA: f32 = 2.0;
const TEXT_ENHANCED_CONTRAST: f32 = 1.0;

#[inline]
const fn is_overlay_device_lost(hr: i32) -> bool {
    // D2DERR_RECREATE_TARGET, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET
    matches!(hr as u32, 0x8899_000C | 0x887A_0005 | 0x887A_0007)
}

struct FontSet {
    scale_bits: u32,
    fps_size_px: f32,
    fps_cap_height_ratio: f32,
    value_cap_height: f32,
    value: IDWriteTextFormat,
    unit: IDWriteTextFormat,
    rpm_unit: IDWriteTextFormat,
    fps: IDWriteTextFormat,
}

struct CachedTextLayout {
    layout: IDWriteTextLayout,
    last_used: u64,
    left: f32,
    width: f32,
    height: f32,
    baseline: f32,
}

const fn font_kind_index(kind: OverlayFontKind) -> usize {
    match kind {
        OverlayFontKind::Value => 0,
        OverlayFontKind::Unit => 1,
        OverlayFontKind::RpmUnit => 2,
        OverlayFontKind::Fps => 3,
    }
}

/// Separate text-cache owner so `OverlayRenderer` can borrow cached DirectWrite
/// layouts without COM `AddRef`/`Release` cloning while drawing into `render_target`.
struct OverlayTextCache {
    dwrite_factory: IDWriteFactory,
    tabular_typography: IDWriteTypography,
    fonts: Option<FontSet>,
    layout_caches: [HashMap<String, CachedTextLayout>; 4],
    layout_tick: u64,
    /// Dedicated non-evicting cache for static headers (`"CPU"`, `"GPU"`) and
    /// short vertical metric labels (`"Usg"`, `"Tmp"`, etc.), immune to dynamic
    /// value churn.
    static_label_cache: HashMap<&'static str, CachedTextLayout>,
    cached_fps_value: i32,
    cached_fps_scale_bits: u32,
    cached_fps_layout: Option<CachedTextLayout>,
}

impl OverlayTextCache {
    fn new(dwrite_factory: IDWriteFactory, tabular_typography: IDWriteTypography) -> Self {
        Self {
            dwrite_factory,
            tabular_typography,
            fonts: None,
            layout_caches: std::array::from_fn(|_| HashMap::new()),
            layout_tick: 0,
            static_label_cache: HashMap::new(),
            cached_fps_value: i32::MIN,
            cached_fps_scale_bits: 0,
            cached_fps_layout: None,
        }
    }

    fn clear_all(&mut self) {
        self.clear_layouts();
        self.cached_fps_scale_bits = 0;
        self.fonts = None;
    }

    fn clear_layouts(&mut self) {
        for cache in &mut self.layout_caches {
            cache.clear();
        }
        self.static_label_cache.clear();
        self.cached_fps_layout = None;
        self.cached_fps_value = i32::MIN;
    }

    fn ensure_fonts(&mut self, scale: f32) -> Option<&FontSet> {
        let bits = scale.to_bits();
        if self.fonts.as_ref().is_none_or(|f| f.scale_bits != bits) {
            self.clear_layouts();
            let value = create_text_format(
                &self.dwrite_factory,
                DWRITE_FONT_WEIGHT_BOLD,
                BASE_FONT_SIZE * scale,
            )?;
            let unit = create_text_format(
                &self.dwrite_factory,
                DWRITE_FONT_WEIGHT_BOLD,
                (BASE_FONT_SIZE - 1.0) * scale,
            )?;
            let rpm_unit = create_text_format(
                &self.dwrite_factory,
                DWRITE_FONT_WEIGHT_BOLD,
                BASE_RPM_FONT_SIZE * scale,
            )?;
            let fps_px = (BASE_LINE_HEIGHT * 2 + BASE_LINE_SPACING) as f32 * scale / 1.15;
            let fps = create_text_format(&self.dwrite_factory, DWRITE_FONT_WEIGHT_BOLD, fps_px)?;
            let cap_height_ratio =
                query_cap_height_ratio(&self.dwrite_factory, DWRITE_FONT_WEIGHT_BOLD);
            self.fonts = Some(FontSet {
                scale_bits: bits,
                fps_size_px: fps_px,
                fps_cap_height_ratio: cap_height_ratio,
                value_cap_height: BASE_FONT_SIZE * scale * cap_height_ratio,
                value,
                unit,
                rpm_unit,
                fps,
            });
        }
        self.fonts.as_ref()
    }

    fn make_tabular_layout(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
    ) -> Option<CachedTextLayout> {
        let mut stack_wide = [0u16; 64];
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
        // SAFETY: Creates a DirectWrite text layout with tabular numerals applied over the full range.
        unsafe {
            let layout = self
                .dwrite_factory
                .CreateTextLayout(wide, format, 4096.0, 1024.0)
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
            let mut line_metrics = [DWRITE_LINE_METRICS::default(); 1];
            let mut line_count = 0u32;
            let baseline = if layout
                .GetLineMetrics(Some(&mut line_metrics), &mut line_count)
                .is_ok()
                && line_count > 0
            {
                line_metrics[0].baseline
            } else {
                metrics.height * 0.78
            };
            Some(CachedTextLayout {
                layout,
                last_used: 0,
                left: metrics.left,
                width: metrics.widthIncludingTrailingWhitespace,
                height: metrics.height,
                baseline,
            })
        }
    }

    fn get_or_create_static_label(
        &mut self,
        label: &'static str,
        scale: f32,
    ) -> Option<&CachedTextLayout> {
        let _ = self.ensure_fonts(scale)?;
        if !self.static_label_cache.contains_key(label) {
            let format = &self.fonts.as_ref()?.value;
            let created = self.make_tabular_layout(label, format)?;
            self.static_label_cache.insert(label, created);
        }
        self.static_label_cache.get(label)
    }

    fn get_or_create_layout(
        &mut self,
        text: &str,
        kind: OverlayFontKind,
        scale: f32,
    ) -> Option<&CachedTextLayout> {
        let _ = self.ensure_fonts(scale)?;
        let bucket = font_kind_index(kind);
        if !self.layout_caches[bucket].contains_key(text) {
            let format = match kind {
                OverlayFontKind::Value => &self.fonts.as_ref()?.value,
                OverlayFontKind::Unit => &self.fonts.as_ref()?.unit,
                OverlayFontKind::RpmUnit => &self.fonts.as_ref()?.rpm_unit,
                OverlayFontKind::Fps => &self.fonts.as_ref()?.fps,
            };
            let created = self.make_tabular_layout(text, format)?;
            // A single new telemetry value must not invalidate every other visible value.
            let cache = &mut self.layout_caches[bucket];
            if cache.len() >= MAX_TEXT_LAYOUTS_PER_KIND
                && let Some(oldest) = cache.values().map(|entry| entry.last_used).min()
            {
                cache.retain(|_, entry| entry.last_used != oldest);
            }
            cache.insert(text.to_owned(), created);
        }
        self.layout_tick = self.layout_tick.wrapping_add(1);
        let entry = self.layout_caches[bucket].get_mut(text)?;
        entry.last_used = self.layout_tick;
        Some(entry)
    }

    fn ensure_fps_layout(&mut self, fps_value: i32, scale: f32) -> Option<&CachedTextLayout> {
        let bits = scale.to_bits();
        if self.cached_fps_layout.is_some()
            && self.cached_fps_value == fps_value
            && self.cached_fps_scale_bits == bits
        {
            return self.cached_fps_layout.as_ref();
        }
        let _ = self.ensure_fonts(scale)?;
        let mut num_buf = [0u8; 16];
        let text = format_nonneg_i32(fps_value, &mut num_buf);
        let format = &self.fonts.as_ref()?.fps;
        let cached = self.make_tabular_layout(text, format)?;
        self.cached_fps_value = fps_value;
        self.cached_fps_scale_bits = bits;
        self.cached_fps_layout = Some(cached);
        self.cached_fps_layout.as_ref()
    }
}

#[cfg(test)]
#[test]
fn dynamic_value_churn_keeps_hot_layouts_and_evicts_only_the_oldest() {
    let mut cache = OverlayRenderer::new().unwrap().text_cache;
    let mut value = |i: usize| {
        cache.get_or_create_layout(&i.to_string(), OverlayFontKind::Value, 1.0)
            .unwrap().layout.clone()
    };
    let hot = value(0);
    let cold = value(1);
    for i in 2..MAX_TEXT_LAYOUTS_PER_KIND {
        value(i);
    }
    assert_eq!(value(0), hot);
    value(MAX_TEXT_LAYOUTS_PER_KIND);
    assert_eq!(value(0), hot);
    assert_ne!(value(1), cold);
    assert_eq!(cache.layout_caches[font_kind_index(OverlayFontKind::Value)].len(), MAX_TEXT_LAYOUTS_PER_KIND);
}

/// Independent Direct2D + DirectWrite renderer dedicated strictly to the native HUD overlay.
pub struct OverlayRenderer {
    d2d_factory: ID2D1Factory,
    render_target: ID2D1DCRenderTarget,
    dashed_stroke: ID2D1StrokeStyle,
    solid_graph_stroke: ID2D1StrokeStyle,
    solid_brush: ID2D1SolidColorBrush,
    last_brush_color: Cell<Option<RgbaColor>>,
    surface: Option<DibSurface>,
    text_cache: OverlayTextCache,
    mask_geom_cache: HashMap<([i32; 4], u32), ID2D1Geometry>,
    col_x_offsets: Vec<i32>,
    plot_scratch: PlotScratch,
}

impl std::fmt::Debug for OverlayRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OverlayRenderer")
            .field("has_surface", &self.surface.is_some())
            .field("has_fonts", &self.text_cache.fonts.is_some())
            .finish()
    }
}

impl OverlayRenderer {
    /// Creates an isolated Direct2D/DirectWrite device for the overlay HUD.
    pub fn new() -> Option<Self> {
        // SAFETY: Creates dedicated single-threaded D2D factory, DC render target,
        // DirectWrite factory, tabular-figure typography, dashed stroke style, and
        // reusable solid color brush.
        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            let dwrite_factory: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;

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
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            };
            let dashed_stroke = d2d_factory
                .CreateStrokeStyle(&stroke_props, Some(&GPU_TRACE_DASHES))
                .ok()?;

            let solid_graph_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            };
            let solid_graph_stroke = d2d_factory
                .CreateStrokeStyle(&solid_graph_props, None)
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
                render_target,
                dashed_stroke,
                solid_graph_stroke,
                solid_brush,
                last_brush_color: Cell::new(Some(RgbaColor::new(255, 255, 255, 255))),
                surface: None,
                text_cache: OverlayTextCache::new(dwrite_factory, tabular_typography),
                mask_geom_cache: HashMap::new(),
                col_x_offsets: Vec::new(),
                plot_scratch: PlotScratch::default(),
            })
        }
    }

    pub fn surface(&self) -> Option<&DibSurface> {
        self.surface.as_ref()
    }

    pub fn clear_caches(&mut self) {
        self.text_cache.clear_all();
        self.mask_geom_cache.clear();
        self.col_x_offsets.clear();
        self.plot_scratch.clear();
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

    fn get_or_create_mask_geometry(
        &mut self,
        rect: RectI,
        radius: f32,
        d2d_rect: &D2D_RECT_F,
    ) -> Option<ID2D1Geometry> {
        let key = ([rect.x, rect.y, rect.width, rect.height], radius.to_bits());
        if let Some(cached) = self.mask_geom_cache.get(&key) {
            return Some(cached.clone());
        }
        let rr = D2D1_ROUNDED_RECT {
            rect: *d2d_rect,
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: `CreateRoundedRectangleGeometry` creates a device-independent geometry
        // on this renderer's single-threaded D2D factory.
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

    /// Renders one complete overlay frame into the owned premultiplied DIB surface.
    /// Returns `Some(&DibSurface)` ready to present via `UpdateLayeredWindow`.
    /// Recovers once from recoverable D2D/DXGI device-loss HRESULTs by rebuilding
    /// the isolated render target and caches.
    pub fn render_frame(
        &mut self,
        layout: &OverlayLayoutMetrics,
        appearance: &ResolvedOverlayAppearance,
        fps_value: i32,
        column_cpu: &[String],
        column_gpu: &[String],
        graphs: &GraphStore,
    ) -> Option<&DibSurface> {
        let first = self.render_frame_once(
            layout,
            appearance,
            fps_value,
            column_cpu,
            column_gpu,
            graphs,
        );
        match first {
            Ok(()) => self.surface.as_ref(),
            Err(Some(hr)) if is_overlay_device_lost(hr) => {
                *self = Self::new()?;
                self.render_frame_once(
                    layout,
                    appearance,
                    fps_value,
                    column_cpu,
                    column_gpu,
                    graphs,
                )
                .ok()?;
                self.surface.as_ref()
            }
            Err(_) => None,
        }
    }

    fn render_frame_once(
        &mut self,
        layout: &OverlayLayoutMetrics,
        appearance: &ResolvedOverlayAppearance,
        fps_value: i32,
        column_cpu: &[String],
        column_gpu: &[String],
        graphs: &GraphStore,
    ) -> Result<(), Option<i32>> {
        let width = layout.width.max(1);
        let height = layout.height.max(1);
        let sc = layout.scale;

        // Center the caps on the same line as the inline graph. The line already
        // includes its padding, and smaller units share the value's baseline.
        let cap_height = self.text_cache.ensure_fonts(sc).ok_or(None)?.value_cap_height;
        let baseline = self.text_cache.get_or_create_static_label("CPU", sc).ok_or(None)?.baseline;
        let text_y = layout.metrics_origin_y + layout.pad_y
            + ((scale_px(sc, BASE_LINE_HEIGHT) as f32 + cap_height) * 0.5 - baseline).round() as i32;
        if layout.show_fps {
            let _ = self.text_cache.ensure_fps_layout(fps_value, sc);
        }
        let surface_hdc = self.ensure_surface(width, height).ok_or(None)?.hdc();

        let sub_rect = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let panel_fill = appearance.background;
        let corner_radius = effective_corner_radius(
            width,
            height,
            scale_px(sc, appearance.corner_radius_px as i32),
        );

        // SAFETY: Binds the owned premultiplied DIB DC to the overlay's private
        // `ID2D1DCRenderTarget`, draws rounded panels, text, FPS glyphs, and traces,
        // and balances `BeginDraw`/`EndDraw`.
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

            // 1. Panel backgrounds (borderless).
            let chip_border = RgbaColor::new(0, 0, 0, 0);
            if layout.separate_fps_panel() {
                self.fill_rounded_panel(
                    layout.fps_panel_rect,
                    panel_fill,
                    chip_border,
                    corner_radius,
                );
            }
            for &rect in &layout.text_panel_rects {
                self.fill_rounded_panel(
                    rect,
                    panel_fill,
                    chip_border,
                    corner_radius,
                );
            }

            // 2. FPS readout optically centered in its panel using font cap height.
            if layout.show_fps
                && let Some(ref fonts) = self.text_cache.fonts
                && let Some(ref fps_cached) = self.text_cache.cached_fps_layout
            {
                let panel = layout.fps_panel_rect;
                let cap_h = fonts.fps_size_px * fonts.fps_cap_height_ratio;
                let dx = (panel.x as f32 + (panel.width as f32 - fps_cached.width) * 0.5
                    - fps_cached.left)
                    .round();
                let dy = (panel.y as f32 + panel.height as f32 * 0.5
                    - (fps_cached.baseline - cap_h * 0.5))
                    .round();
                draw_text_layout(
                    &self.render_target,
                    &self.solid_brush,
                    &self.last_brush_color,
                    &fps_cached.layout,
                    dx,
                    dy,
                    appearance.text,
                    appearance.outline,
                    appearance.outline_text,
                );
            }

            // 3. Column X offsets (reused scratch buffer).
            self.col_x_offsets.clear();
            let mut cur_x = layout.columns_start_x;
            for &cw in &layout.col_widths {
                self.col_x_offsets.push(cur_x);
                cur_x += cw;
            }


            // 4. Device headers (vertical header chips).
            if layout.show_headers && layout.vertical_layout {
                for c in 0..self.col_x_offsets.len() {
                    let col_x = self.col_x_offsets[c];
                    let (has_cpu, has_gpu) =
                        device_presence(layout, column_cpu, column_gpu, true, c as i32);
                    let header = match (has_cpu, has_gpu) {
                        (true, false) => "CPU",
                        (false, true) => "GPU",
                        _ => continue,
                    };
                    if let Some(tl) = self.text_cache.get_or_create_static_label(header, sc) {
                        let header_x = (col_x as f32
                            + (layout.value_widths[c] as f32 - tl.width) * 0.5)
                            .round();
                        draw_text_layout(
                            &self.render_target,
                            &self.solid_brush,
                            &self.last_brush_color,
                            &tl.layout,
                            header_x,
                            text_y as f32,
                            if has_cpu { appearance.cpu_graph } else { appearance.gpu_graph },
                            appearance.outline,
                            appearance.outline_text,
                        );
                    }
                }
            }

            // 5. Metric labels (vertical) or device row prefixes (horizontal).
            if layout.show_labels {
                for r in 0..layout.row_count {
                    let Some(label) =
                        layout
                            .cells
                            .iter()
                            .find(|c| c.row == r as i32)
                            .and_then(|c| {
                                let (m, is_gpu) =
                                    resolve_slot_metric(column_cpu, column_gpu, c.slot);
                                (m != "None").then(|| descriptive_label(m, is_gpu))
                            })
                    else {
                        continue;
                    };
                    if label.is_empty() {
                        continue;
                    }
                    let band_y = text_y + layout.row_offsets[r];
                    if let Some(tl) = self.text_cache.get_or_create_static_label(label, sc) {
                        let pads_x = scale_px(sc, BASE_PAD_X) + layout.inner_pad_x;
                        let label_w = tl.width;
                        let content_w = label_w.max(
                            (layout.columns_start_x
                                - layout.left_x
                                - 2 * pads_x
                                - scale_px(sc, CROSS_GAP)) as f32,
                        );
                        let label_x =
                            (layout.left_x as f32 + (content_w - label_w) * 0.5).round();
                        draw_text_layout(
                            &self.render_target,
                            &self.solid_brush,
                            &self.last_brush_color,
                            &tl.layout,
                            label_x,
                            band_y as f32,
                            appearance.text,
                            appearance.outline,
                            appearance.outline_text,
                        );
                    }
                }
            } else if layout.show_headers && !layout.vertical_layout {
                for r in 0..layout.row_count {
                    let (has_cpu, has_gpu) =
                        device_presence(layout, column_cpu, column_gpu, false, r as i32);
                    let header = match (has_cpu, has_gpu) {
                        (true, false) => "CPU",
                        (false, true) => "GPU",
                        _ => continue,
                    };
                    let band_y = text_y + layout.row_offsets[r];
                    if let Some(tl) = self.text_cache.get_or_create_static_label(header, sc) {
                        draw_text_layout(
                            &self.render_target,
                            &self.solid_brush,
                            &self.last_brush_color,
                            &tl.layout,
                            layout.left_x as f32,
                            band_y as f32,
                            if has_cpu { appearance.cpu_graph } else { appearance.gpu_graph },
                            appearance.outline,
                            appearance.outline_text,
                        );
                    }
                }
            }

            // 6. Metric values + baseline-aligned units + inline horizontal graphs.
            let plot_style = GraphPlotStyle {
                panel_fill,
                cpu_color: appearance.cpu_graph,
                gpu_color: appearance.gpu_graph,
                scale: sc,
            };
            for (i, cell) in layout.cells.iter().enumerate() {
                let band_offset_y = layout.row_offsets[cell.row as usize];
                let band_y = text_y + band_offset_y;
                let cell_x = self.col_x_offsets[cell.col as usize];
                let metric_text = &layout.cell_texts[i];
                let draw_x = (cell_x as f32
                    + (layout.value_widths[cell.col as usize] as f32 - metric_text.total_width)
                        * 0.5)
                    .round();

                let mut value_baseline: Option<f32> = None;
                if let Some(tl) = self.text_cache.get_or_create_layout(
                    &metric_text.value,
                    OverlayFontKind::Value,
                    sc,
                ) {
                    value_baseline = Some(tl.baseline);
                    draw_text_layout(
                        &self.render_target,
                        &self.solid_brush,
                        &self.last_brush_color,
                        &tl.layout,
                        draw_x,
                        band_y as f32,
                        appearance.text,
                        appearance.outline,
                        appearance.outline_text,
                    );
                }
                if !metric_text.unit.is_empty() {
                    let unit_kind = if metric_text.unit == "RPM" {
                        OverlayFontKind::RpmUnit
                    } else {
                        OverlayFontKind::Unit
                    };
                    if let Some(tl) =
                        self.text_cache
                            .get_or_create_layout(metric_text.unit, unit_kind, sc)
                    {
                        let unit_y = match value_baseline {
                            Some(val_base) => (band_y as f32 + val_base - tl.baseline).round(),
                            None => band_y as f32,
                        };
                        draw_text_layout(
                            &self.render_target,
                            &self.solid_brush,
                            &self.last_brush_color,
                            &tl.layout,
                            (draw_x + metric_text.unit_offset).round(),
                            unit_y,
                            appearance.text,
                            appearance.outline,
                            appearance.outline_text,
                        );
                    }
                }

                if !layout.vertical_layout && graphs.has_graph(cell.slot) {
                    let graph_x =
                        cell_x + layout.value_widths[cell.col as usize] + layout.entry_gap;
                    let graph_h = scale_px(sc, INLINE_GRAPH_HEIGHT);
                    let graph_y = layout.metrics_origin_y
                        + band_offset_y
                        + layout.pad_y
                        + (scale_px(sc, BASE_LINE_HEIGHT) - graph_h) / 2;
                    let bounds = RectI::new(graph_x, graph_y, scale_px(sc, GRAPH_WIDTH), graph_h);
                    if self
                        .plot_scratch
                        .build(graphs, bounds, &[*cell], None, plot_style)
                    {
                        self.draw_graph_plot_scratch(chip_border);
                    }
                }
            }

            // 7. Full-width vertical row graphs (CPU solid cyan + GPU dashed violet on shared plots).
            if layout.vertical_layout {
                for r in 0..layout.row_count {
                    if !graphs.has_graph_in_row(&layout.cells, r as i32) {
                        continue;
                    }
                    let graph_y = layout.metrics_origin_y
                        + layout.row_offsets[r]
                        + scale_px(sc, BASE_LINE_HEIGHT)
                        + 2 * layout.pad_y
                        + layout.entry_gap;
                    let bounds = RectI::new(
                        layout.text_panel_rect.left(),
                        graph_y,
                        layout.text_panel_rect.width,
                        scale_px(sc, GRAPH_HEIGHT),
                    );
                    if self.plot_scratch.build(
                        graphs,
                        bounds,
                        &layout.cells,
                        Some(r as i32),
                        plot_style,
                    ) {
                        self.draw_graph_plot_scratch(chip_border);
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
        // SAFETY: Updates the reusable D2D solid color brush owned by this renderer.
        unsafe {
            set_brush_color(&self.solid_brush, &self.last_brush_color, color);
        }
    }

    unsafe fn fill_rounded_panel(
        &mut self,
        rect: RectI,
        fill: RgbaColor,
        border: RgbaColor,
        corner_radius: f32,
    ) {
        if rect.is_empty() {
            return;
        }
        let radius = corner_radius.min(rect.width.min(rect.height) as f32 / 2.0);
        let d2d_rect = D2D_RECT_F {
            left: rect.x as f32,
            top: rect.y as f32,
            right: rect.right() as f32,
            bottom: rect.bottom() as f32,
        };
        let rr = D2D1_ROUNDED_RECT {
            rect: d2d_rect,
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: Draws within an active `BeginDraw`/`EndDraw` pair on our DC render target.
        unsafe {
            if fill.a > 0 {
                self.set_brush(fill);
                self.render_target
                    .FillRoundedRectangle(&rr, &self.solid_brush);
            }
            if border.a > 0 && rect.width >= 3 && rect.height >= 3 {
                let inset = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: d2d_rect.left + 0.5,
                        top: d2d_rect.top + 0.5,
                        right: (d2d_rect.right - 0.5).max(d2d_rect.left + 0.5),
                        bottom: (d2d_rect.bottom - 0.5).max(d2d_rect.top + 0.5),
                    },
                    radiusX: (radius - 0.5).max(0.0),
                    radiusY: (radius - 0.5).max(0.0),
                };
                self.set_brush(border);
                self.render_target
                    .DrawRoundedRectangle(&inset, &self.solid_brush, 1.0, None);
            }
        }
    }

    unsafe fn draw_graph_plot_scratch(&mut self, border: RgbaColor) {
        let bounds = self.plot_scratch.bounds;
        let corner_radius = self.plot_scratch.corner_radius;
        let panel_fill = self.plot_scratch.panel_fill;
        let d2d_rect = D2D_RECT_F {
            left: bounds.x as f32,
            top: bounds.y as f32,
            right: bounds.right() as f32,
            bottom: bounds.bottom() as f32,
        };
        let rr = D2D1_ROUNDED_RECT {
            rect: d2d_rect,
            radiusX: corner_radius,
            radiusY: corner_radius,
        };
        let baseline = bounds.bottom() as f32;

        // SAFETY: Draws rounded plot clipped strictly to its border geometry inside `BeginDraw`.
        unsafe {
            let Some(mask_geom) =
                self.get_or_create_mask_geometry(bounds, corner_radius, &d2d_rect)
            else {
                return;
            };
            if panel_fill.a > 0 {
                self.set_brush(panel_fill);
                self.render_target
                    .FillRoundedRectangle(&rr, &self.solid_brush);
            }

            let layer_params = D2D1_LAYER_PARAMETERS {
                contentBounds: d2d_rect,
                geometricMask: std::mem::ManuallyDrop::new(Some(mask_geom)),
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                ..Default::default()
            };
            self.render_target.PushLayer(&layer_params, None);

            for trace in &self.plot_scratch.traces {
                if trace.segment_start >= trace.segment_end
                    || (trace.fill_color.a == 0 && trace.stroke_color.a == 0)
                {
                    continue;
                }
                let need_fill = trace.fill_color.a > 0;
                let need_stroke = trace.stroke_color.a > 0;
                let outline = if need_stroke {
                    self.d2d_factory
                        .CreatePathGeometry()
                        .ok()
                        .and_then(|g| g.Open().ok().map(|s| (g, s)))
                } else {
                    None
                };
                let area = if need_fill {
                    self.d2d_factory
                        .CreatePathGeometry()
                        .ok()
                        .and_then(|g| g.Open().ok().map(|s| (g, s)))
                } else {
                    None
                };
                if outline.is_none() && area.is_none() {
                    continue;
                }
                if let Some((_, ref area_sink)) = area {
                    area_sink.SetFillMode(D2D1_FILL_MODE_WINDING);
                }
                for (pt_range, first_x) in
                    &self.plot_scratch.segments[trace.segment_start..trace.segment_end]
                {
                    let pts = &self.plot_scratch.points[pt_range.clone()];
                    let Some(&first) = pts.first() else {
                        continue;
                    };
                    let Some(&last) = pts.last() else {
                        continue;
                    };
                    let start = Vector2 {
                        x: first.x,
                        y: first.y,
                    };
                    if let Some((_, ref outline_sink)) = outline {
                        outline_sink.BeginFigure(start, D2D1_FIGURE_BEGIN_HOLLOW);
                    }
                    if let Some((_, ref area_sink)) = area {
                        area_sink.BeginFigure(start, D2D1_FIGURE_BEGIN_FILLED);
                    }
                    for pt in &pts[1..] {
                        let v = Vector2 { x: pt.x, y: pt.y };
                        if let Some((_, ref outline_sink)) = outline {
                            outline_sink.AddLine(v);
                        }
                        if let Some((_, ref area_sink)) = area {
                            area_sink.AddLine(v);
                        }
                    }
                    if let Some((_, ref outline_sink)) = outline {
                        outline_sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                    if let Some((_, ref area_sink)) = area {
                        area_sink.AddLine(Vector2 {
                            x: last.x,
                            y: baseline,
                        });
                        area_sink.AddLine(Vector2 {
                            x: *first_x,
                            y: baseline,
                        });
                        area_sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    }
                }
                if let Some((area_geom, area_sink)) = area {
                    let _ = area_sink.Close();
                    self.set_brush(trace.fill_color);
                    self.render_target
                        .FillGeometry(&area_geom, &self.solid_brush, None);
                }
                if let Some((outline_geom, outline_sink)) = outline {
                    let _ = outline_sink.Close();
                    self.set_brush(trace.stroke_color);
                    let stroke_style = match trace.dash_style {
                        TraceDashStyle::Solid => Some(&self.solid_graph_stroke),
                        TraceDashStyle::Dashed => Some(&self.dashed_stroke),
                    };
                    self.render_target.DrawGeometry(
                        &outline_geom,
                        &self.solid_brush,
                        trace.stroke_width,
                        stroke_style,
                    );
                }
            }

            self.render_target.PopLayer();
            drop(std::mem::ManuallyDrop::into_inner(
                layer_params.geometricMask,
            ));

            if border.a > 0 && bounds.width >= 3 && bounds.height >= 3 {
                let inset = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: d2d_rect.left + 0.5,
                        top: d2d_rect.top + 0.5,
                        right: (d2d_rect.right - 0.5).max(d2d_rect.left + 0.5),
                        bottom: (d2d_rect.bottom - 0.5).max(d2d_rect.top + 0.5),
                    },
                    radiusX: (corner_radius - 0.5).max(0.0),
                    radiusY: (corner_radius - 0.5).max(0.0),
                };
                self.set_brush(border);
                self.render_target
                    .DrawRoundedRectangle(&inset, &self.solid_brush, 1.0, None);
            }
        }
    }
}

unsafe fn set_brush_color(
    brush: &ID2D1SolidColorBrush,
    last_color: &Cell<Option<RgbaColor>>,
    color: RgbaColor,
) {
    if last_color.get() == Some(color) {
        return;
    }
    last_color.set(Some(color));
    // SAFETY: Updates the reusable D2D solid color brush owned by this renderer.
    unsafe {
        brush.SetColor(&color.to_d2d_color_f());
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_text_layout(
    render_target: &ID2D1DCRenderTarget,
    brush: &ID2D1SolidColorBrush,
    last_color: &Cell<Option<RgbaColor>>,
    layout: &IDWriteTextLayout,
    x: f32,
    y: f32,
    text_color: RgbaColor,
    outline_color: RgbaColor,
    outline: bool,
) {
    // SAFETY: Called inside an active `BeginDraw`/`EndDraw` pair.
    unsafe {
        if outline {
            set_brush_color(
                brush,
                last_color,
                outline_color.with_alpha(outline_color.a.min(165)),
            );
            for (ox, oy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
                render_target.DrawTextLayout(
                    Vector2 {
                        x: x + ox,
                        y: y + oy,
                    },
                    layout,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
        }
        set_brush_color(brush, last_color, text_color);
        render_target.DrawTextLayout(Vector2 { x, y }, layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
    }
}

impl TextMeasurer for OverlayRenderer {
    fn measure_text(&mut self, text: &str, kind: OverlayFontKind, scale: f32) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        self.text_cache
            .get_or_create_layout(text, kind, scale)
            .map_or(0.0, |tl| tl.width)
    }

    fn measure_fps_bounds(&mut self, fps_value: i32, scale: f32) -> (f32, f32) {
        self.text_cache
            .ensure_fps_layout(fps_value, scale)
            .map_or((0.0, 0.0), |tl| (tl.width, tl.height))
    }
}

fn query_cap_height_ratio(
    factory: &IDWriteFactory,
    weight: preysense_platform::windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
) -> f32 {
    // SAFETY: Queries read-only system font metrics for `Bahnschrift` once per scale change.
    unsafe {
        let mut collection: Option<IDWriteFontCollection> = None;
        if factory
            .GetSystemFontCollection(&mut collection, false)
            .is_err()
        {
            return 0.70;
        }
        let Some(collection) = collection else {
            return 0.70;
        };
        let mut index = 0u32;
        let mut exists = BOOL(0);
        if collection
            .FindFamilyName(w!("Bahnschrift"), &mut index, &mut exists)
            .is_err()
            || !exists.as_bool()
        {
            return 0.70;
        }
        let Ok(family) = collection.GetFontFamily(index) else {
            return 0.70;
        };
        let Ok(font) = family.GetFirstMatchingFont(
            weight,
            DWRITE_FONT_STRETCH_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
        ) else {
            return 0.70;
        };
        let mut metrics = DWRITE_FONT_METRICS::default();
        font.GetMetrics(&mut metrics);
        if metrics.designUnitsPerEm == 0 || metrics.capHeight == 0 {
            0.70
        } else {
            (metrics.capHeight as f32 / metrics.designUnitsPerEm as f32).clamp(0.5, 0.9)
        }
    }
}

fn create_text_format(
    factory: &IDWriteFactory,
    weight: preysense_platform::windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    size_px: f32,
) -> Option<IDWriteTextFormat> {
    // SAFETY: Creates a DirectWrite text format using Bahnschrift (exact match to C# overlay).
    unsafe {
        factory
            .CreateTextFormat(
                w!("Bahnschrift"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_px.max(1.0),
                w!(""),
            )
            .ok()
    }
}

fn device_presence(
    layout: &OverlayLayoutMetrics,
    column_cpu: &[String],
    column_gpu: &[String],
    by_col: bool,
    index: i32,
) -> (bool, bool) {
    let mut has_cpu = false;
    let mut has_gpu = false;
    for cell in &layout.cells {
        let cell_idx = if by_col { cell.col } else { cell.row };
        if cell_idx != index {
            continue;
        }
        let (m, is_gpu) = resolve_slot_metric(column_cpu, column_gpu, cell.slot);
        if m == "None" {
            continue;
        }
        if is_gpu {
            has_gpu = true;
        } else {
            has_cpu = true;
        }
    }
    (has_cpu, has_gpu)
}
