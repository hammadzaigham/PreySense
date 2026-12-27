//! Native Direct2D renderer for `Helios-Continuous-Dynamic-Bar.svg` (revision 8).
//!
//! Port of `PreySense.Frontend/Controls/Lighting/ContinuousHeliosLightBarArtwork.cs`.
//! Draws in SVG coordinate space (`1200 x 88`) with precomputed scanline span
//! tables parsed once from the exact SVG path data, reused gradient stop buffers,
//! and zero heap allocations in steady-state hot draw paths (for up to 16 LEDs).

use std::sync::OnceLock;

use preysense_platform::windows::Foundation::Numerics::Matrix3x2;
use preysense_ui::dpi::{DipPoint, DipRect};
use preysense_ui::renderer::{Canvas, RenderError};
use preysense_ui::svg_path::{FillRule, PathCommand, parse_svg_path};
use preysense_ui::theme::Rgba;

/// Canonical SVG canvas width matching `ContinuousHeliosLightBarArtwork.Width`.
pub const LIGHT_BAR_WIDTH: f32 = 1200.0;
/// Canonical SVG canvas height matching `ContinuousHeliosLightBarArtwork.Height`.
pub const LIGHT_BAR_HEIGHT: f32 = 88.0;
/// Left edge of the illuminated LED gradient in SVG units.
pub const LIGHT_BAR_LED_LEFT: f32 = 16.0;
/// Right edge of the illuminated LED gradient in SVG units.
pub const LIGHT_BAR_LED_RIGHT: f32 = 1184.0;
/// Maximum horizontal draw width used by `SecondaryDevicePreview`.
pub const LIGHT_BAR_MAX_TARGET_WIDTH: f32 = 560.0;
/// Horizontal padding subtracted from host bounds when fitting the bar.
pub const LIGHT_BAR_HORIZONTAL_PADDING: f32 = 36.0;
/// Vertical offset matching `SecondaryDevicePreview.RenderContinuousHeliosLightBar`.
pub const LIGHT_BAR_VERTICAL_OFFSET: f32 = 4.0;

pub const UNLIT_COLOR: Rgba = Rgba::from_rgb(0x2B, 0x31, 0x3D);
pub const HOUSING_COLOR: Rgba = Rgba::from_rgb(0x27, 0x2C, 0x35);
pub const DECK_COLOR: Rgba = Rgba::from_rgb(0x15, 0x19, 0x20);
pub const DECK_STROKE_COLOR: Rgba = Rgba::from_rgb(0x3B, 0x42, 0x4C);
pub const DECK_STROKE_WIDTH: f32 = 1.4;
pub const CENTER_OPACITY: f64 = 0.76;
pub const MIRROR_REFLECTION_OPACITY: f64 = 0.46;
const STACK_STOP_CAPACITY: usize = 18;
const SCANLINE_STEP_MIRROR: f32 = 1.0;
const SCANLINE_STEP_SOLID: f32 = 0.5;
const SEAM_OVERLAP_SVG: f32 = 0.25;

const MIRROR_GRADIENT_STOPS: [(f32, Rgba); 4] = [
    (0.0, Rgba::from_rgb(0x65, 0x73, 0x7E)),
    (0.46, Rgba::from_rgb(0x86, 0x94, 0x9F)),
    (0.82, Rgba::from_rgb(0xA9, 0xB6, 0xBF)),
    (1.0, Rgba::from_rgb(0xC0, 0xCA, 0xD0)),
];

const HOUSING_RECT: DipRect = DipRect::new(0.0, 5.0, 1200.0, 77.0);
const DECK_RECT: DipRect = DipRect::new(8.0, 9.0, 1184.0, 68.0);

const MIRROR_PATHS: [&str; 2] = ["M24 17H383L458 42H24Z", "M1176 17H817L742 42H1176Z"];
const CENTER_PATH: &str = "M399 13H801L723 39H477Z";
const OUTLINE_PATH: &str = "F0 M16 12H1184V49H747L717 39H483L453 49H16Z M24 17V42H458L383 17Z M1176 17V42H742L817 17Z M412 16H788L734 34H466Z";
const ACCENT_PATHS: [&str; 8] = [
    "M16 53H26L29 55.5H16Z",
    "M16 57H38L41 59.5H16Z",
    "M16 61H50L53 63.5H16Z",
    "M16 65H358L374 62H391L382 67.5H16Z",
    "M1184 53H1174L1171 55.5H1184Z",
    "M1184 57H1162L1159 59.5H1184Z",
    "M1184 61H1150L1147 63.5H1184Z",
    "M1184 65H842L826 62H809L818 67.5H1184Z",
];
const WORDMARK_PATHS: [&str; 6] = [
    "M488 61H490.5V65H496V61H498.5V71H496V67.5H490.5V71H488Z",
    "M530 61H540V63.2H532.5V65H539V67.2H532.5V68.8H540V71H530Z",
    "M572 61H574.5V68.6H582V71H572Z",
    "M614 61H624V63.2H620.3V68.8H624V71H614V68.8H617.7V63.2H614Z",
    "F0 M656 61H664.5L666 62.5V69.5L664.5 71H656L654.5 69.5V62.5Z M657.3 63.3H663.2V68.7H657.3Z",
    "M698 61H708V63.3H700.5V65H706.5L708 66.5V69.5L706.5 71H698V68.7H705.5V67.3H699.5L698 65.8Z",
];
const WORDMARK_TRANSLATE_Y: f32 = -12.0;

/// Horizontal scanline rectangle in SVG coordinate space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SvgSpan {
    pub x0: f32,
    pub x1: f32,
    pub y0: f32,
    pub y1: f32,
    pub extend_bottom: bool,
}

/// Fitted placement of an SVG canvas inside host DIP bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightBarTransform {
    pub origin_x: f32,
    pub origin_y: f32,
    pub scale: f32,
    pub draw_width: f32,
    pub draw_height: f32,
}

impl LightBarTransform {
    /// Computes the centered fit transform matching `SecondaryDevicePreview`.
    pub fn fit_svg(bounds: DipRect, svg_width: f32, svg_height: f32) -> Self {
        let target_w =
            LIGHT_BAR_MAX_TARGET_WIDTH.min((bounds.width - LIGHT_BAR_HORIZONTAL_PADDING).max(1.0));
        let scale = (target_w / svg_width.max(1.0)).max(0.001);
        let draw_width = svg_width * scale;
        let draw_height = svg_height * scale;
        Self {
            origin_x: bounds.x + (bounds.width - draw_width) * 0.5,
            origin_y: bounds.y + (bounds.height - draw_height) * 0.5 + LIGHT_BAR_VERTICAL_OFFSET,
            scale,
            draw_width,
            draw_height,
        }
    }

    /// Computes LED segment hit-test rectangles inside `[led_left, led_right]`.
    pub fn led_segment_rects(
        self,
        led_left_svg: f32,
        led_right_svg: f32,
        led_count: usize,
    ) -> Vec<DipRect> {
        let count = led_count.max(1);
        let left = self.origin_x + led_left_svg * self.scale;
        let width = ((led_right_svg - led_left_svg) * self.scale).max(0.0);
        let seg_w = width / count as f32;
        (0..count)
            .map(|i| {
                DipRect::new(
                    left + i as f32 * seg_w,
                    self.origin_y,
                    seg_w,
                    self.draw_height,
                )
            })
            .collect()
    }
}

struct CachedGeometry {
    mirrors: Vec<SvgSpan>,
    center: Vec<SvgSpan>,
    outline: Vec<SvgSpan>,
    accents: Vec<SvgSpan>,
    wordmark: Vec<SvgSpan>,
}

fn cached_geometry() -> &'static CachedGeometry {
    static GEO: OnceLock<CachedGeometry> = OnceLock::new();
    GEO.get_or_init(|| {
        let mut mirrors = Vec::new();
        for path in MIRROR_PATHS {
            mirrors.extend(build_path_spans(path, 0.0, SCANLINE_STEP_MIRROR, false));
        }
        let center = build_path_spans(CENTER_PATH, 0.0, SCANLINE_STEP_MIRROR, false);
        let outline = build_path_spans(OUTLINE_PATH, 0.0, SCANLINE_STEP_SOLID, true);
        let mut accents = Vec::new();
        for path in ACCENT_PATHS {
            accents.extend(build_path_spans(path, 0.0, SCANLINE_STEP_SOLID, true));
        }
        let mut wordmark = Vec::new();
        for path in WORDMARK_PATHS {
            wordmark.extend(build_path_spans(
                path,
                WORDMARK_TRANSLATE_Y,
                SCANLINE_STEP_SOLID,
                true,
            ));
        }
        CachedGeometry {
            mirrors,
            center,
            outline,
            accents,
            wordmark,
        }
    })
}

/// Reusable renderer for the continuous Helios dynamic light bar.
#[derive(Debug, Clone, Default)]
pub struct ContinuousHeliosLightBarArtwork {
    core_stops: Vec<Rgba>,
    mirror_tint_stops: Vec<Rgba>,
    scratch_row_stops: Vec<(f32, Rgba)>,
    scratch_row_colors: Vec<Rgba>,
}

impl ContinuousHeliosLightBarArtwork {
    pub fn new() -> Self {
        Self::default()
    }

    /// Cached emissive LED stops (`[LIGHT_BAR_LED_LEFT, LIGHT_BAR_LED_RIGHT]`).
    pub fn core_stops(&self) -> &[Rgba] {
        &self.core_stops
    }

    /// Cached mirror reflection tint stops (alpha scaled by local intensity and brightness).
    pub fn mirror_tint_stops(&self) -> &[Rgba] {
        &self.mirror_tint_stops
    }

    /// Updates reusable stop buffers matching `ContinuousHeliosLightBarArtwork.UpdateColors`.
    pub fn update_colors(
        &mut self,
        level: f64,
        led_count: usize,
        mut sample_at: impl FnMut(f64) -> Rgba,
    ) {
        let level = level.clamp(0.0, 1.0);
        let count = led_count.max(2);
        if self.core_stops.len() != count {
            self.core_stops.resize(count, Rgba::TRANSPARENT);
        }
        if self.mirror_tint_stops.len() != count {
            self.mirror_tint_stops.resize(count, Rgba::TRANSPARENT);
        }
        for i in 0..count {
            let u = i as f64 / (count - 1) as f64;
            let c = sample_at(u);
            self.core_stops[i] = direct_stop_color(c, level);
            self.mirror_tint_stops[i] = mirror_tint_stop_color(c, level);
        }
    }

    /// Updates cached stops and renders the bar fitted into `bounds`.
    pub fn draw_fitted(
        &mut self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        level: f64,
        led_count: usize,
        sample_at: impl FnMut(f64) -> Rgba,
    ) -> Result<LightBarTransform, RenderError> {
        let transform = LightBarTransform::fit_svg(bounds, LIGHT_BAR_WIDTH, LIGHT_BAR_HEIGHT);
        self.draw(canvas, transform, level, led_count, sample_at)?;
        Ok(transform)
    }

    /// Updates cached stops and renders the bar using `transform`.
    pub fn draw(
        &mut self,
        canvas: &mut Canvas<'_>,
        transform: LightBarTransform,
        level: f64,
        led_count: usize,
        sample_at: impl FnMut(f64) -> Rgba,
    ) -> Result<(), RenderError> {
        let level = level.clamp(0.0, 1.0);
        if level > 0.01 {
            self.update_colors(level, led_count, sample_at);
        }
        let geo = cached_geometry();
        draw_housing_and_deck(canvas, transform)?;

        if level > 0.01 {
            self.scratch_row_colors
                .resize(self.mirror_tint_stops.len(), Rgba::TRANSPARENT);
            for span in &geo.mirrors {
                let ym = (span.y0 + span.y1) * 0.5;
                let mirror_bg = mirror_material_at_y(ym);
                for (dst, &tint) in self
                    .scratch_row_colors
                    .iter_mut()
                    .zip(self.mirror_tint_stops.iter())
                {
                    *dst = composite_over(mirror_bg, tint);
                }
                draw_span_with_gradient(
                    canvas,
                    transform,
                    *span,
                    LIGHT_BAR_LED_LEFT,
                    LIGHT_BAR_LED_RIGHT,
                    &self.scratch_row_colors,
                    &mut self.scratch_row_stops,
                )?;
            }

            // Center sits strictly over solid DECK_COLOR (12 SVG units clear of Mirrors).
            self.scratch_row_colors
                .resize(self.core_stops.len(), Rgba::TRANSPARENT);
            for (dst, &core) in self
                .scratch_row_colors
                .iter_mut()
                .zip(self.core_stops.iter())
            {
                *dst = mix_rgb(DECK_COLOR, core, CENTER_OPACITY);
            }
            for span in &geo.center {
                draw_span_with_gradient(
                    canvas,
                    transform,
                    *span,
                    LIGHT_BAR_LED_LEFT,
                    LIGHT_BAR_LED_RIGHT,
                    &self.scratch_row_colors,
                    &mut self.scratch_row_stops,
                )?;
            }

            for group in [&geo.outline, &geo.accents, &geo.wordmark] {
                for span in group {
                    draw_span_with_gradient(
                        canvas,
                        transform,
                        *span,
                        LIGHT_BAR_LED_LEFT,
                        LIGHT_BAR_LED_RIGHT,
                        &self.core_stops,
                        &mut self.scratch_row_stops,
                    )?;
                }
            }
        } else {
            draw_unlit_layers(canvas, transform, geo)?;
        }
        Ok(())
    }

    /// Stateless `&self` draw path for `HwViewSurface::draw(&self, ...)`.
    /// Zero heap allocations when `led_count <= 16`.
    pub fn draw_snapshot(
        &self,
        canvas: &mut Canvas<'_>,
        transform: LightBarTransform,
        level: f64,
        led_count: usize,
        mut sample_at: impl FnMut(f64) -> Rgba,
    ) -> Result<(), RenderError> {
        let level = level.clamp(0.0, 1.0);
        let geo = cached_geometry();
        draw_housing_and_deck(canvas, transform)?;
        if level <= 0.01 {
            return draw_unlit_layers(canvas, transform, geo);
        }

        let count = led_count.max(2);
        let mut core_stack = [Rgba::TRANSPARENT; 16];
        let mut tint_stack = [Rgba::TRANSPARENT; 16];
        let mut center_stack = [Rgba::TRANSPARENT; 16];
        let mut core_heap;
        let mut tint_heap;
        let mut center_heap;

        let (core, tint, center): (&mut [Rgba], &mut [Rgba], &mut [Rgba]) = if count <= 16 {
            (
                &mut core_stack[..count],
                &mut tint_stack[..count],
                &mut center_stack[..count],
            )
        } else {
            core_heap = vec![Rgba::TRANSPARENT; count];
            tint_heap = vec![Rgba::TRANSPARENT; count];
            center_heap = vec![Rgba::TRANSPARENT; count];
            (&mut core_heap, &mut tint_heap, &mut center_heap)
        };

        for i in 0..count {
            let u = i as f64 / (count - 1) as f64;
            let c = sample_at(u);
            let direct = direct_stop_color(c, level);
            core[i] = direct;
            tint[i] = mirror_tint_stop_color(c, level);
            center[i] = mix_rgb(DECK_COLOR, direct, CENTER_OPACITY);
        }

        let mut row_colors_stack = [Rgba::TRANSPARENT; 16];
        let mut row_colors_heap = Vec::new();
        let mut stop_scratch = Vec::new();

        for span in &geo.mirrors {
            let ym = (span.y0 + span.y1) * 0.5;
            let mirror_bg = mirror_material_at_y(ym);
            let row_colors: &mut [Rgba] = if count <= 16 {
                &mut row_colors_stack[..count]
            } else {
                row_colors_heap.resize(count, Rgba::TRANSPARENT);
                &mut row_colors_heap
            };
            for (dst, &t) in row_colors.iter_mut().zip(tint.iter()) {
                *dst = composite_over(mirror_bg, t);
            }
            draw_span_with_gradient_stack(
                canvas,
                transform,
                *span,
                LIGHT_BAR_LED_LEFT,
                LIGHT_BAR_LED_RIGHT,
                row_colors,
                &mut stop_scratch,
            )?;
        }

        for span in &geo.center {
            draw_span_with_gradient_stack(
                canvas,
                transform,
                *span,
                LIGHT_BAR_LED_LEFT,
                LIGHT_BAR_LED_RIGHT,
                center,
                &mut stop_scratch,
            )?;
        }

        for group in [&geo.outline, &geo.accents, &geo.wordmark] {
            for span in group {
                draw_span_with_gradient_stack(
                    canvas,
                    transform,
                    *span,
                    LIGHT_BAR_LED_LEFT,
                    LIGHT_BAR_LED_RIGHT,
                    core,
                    &mut stop_scratch,
                )?;
            }
        }
        Ok(())
    }

    /// Returns segment hit-test rects for `led_count` LEDs under `bounds`.
    pub fn segment_hit_rects(bounds: DipRect, led_count: usize) -> Vec<DipRect> {
        LightBarTransform::fit_svg(bounds, LIGHT_BAR_WIDTH, LIGHT_BAR_HEIGHT).led_segment_rects(
            LIGHT_BAR_LED_LEFT,
            LIGHT_BAR_LED_RIGHT,
            led_count,
        )
    }
}

/// Computes the emissive direct color matching `ContinuousHeliosLightBarArtwork.UpdateColors`.
pub fn direct_stop_color(c: Rgba, level: f64) -> Rgba {
    mix_rgb(UNLIT_COLOR, c, level.clamp(0.0, 1.0))
}

/// Computes the intensity-weighted mirror reflection tint matching C# `UpdateColors`.
pub fn mirror_tint_stop_color(c: Rgba, level: f64) -> Rgba {
    let level = level.clamp(0.0, 1.0);
    let intensity = c.r.max(c.g).max(c.b) as f64 / 255.0;
    let alpha = (255.0 * MIRROR_REFLECTION_OPACITY * level * intensity)
        .round_ties_even()
        .clamp(0.0, 255.0) as u8;
    Rgba::from_rgba(c.r, c.g, c.b, alpha)
}

/// Evaluates the neutral brushed mirror linear gradient at SVG coordinate `y` (`17..=42`).
pub fn mirror_material_at_y(y: f32) -> Rgba {
    let t = ((y - 17.0) / (42.0 - 17.0)).clamp(0.0, 1.0);
    sample_positioned_stops(&MIRROR_GRADIENT_STOPS, t)
}

/// Piecewise-linear sRGB interpolation between evenly spaced stops over `u in [0, 1]`.
pub fn sample_stop_color(stops: &[Rgba], u: f64) -> Rgba {
    if stops.is_empty() {
        return Rgba::TRANSPARENT;
    }
    if stops.len() == 1 {
        return stops[0];
    }
    let scaled = u.clamp(0.0, 1.0) * (stops.len() - 1) as f64;
    let idx0 = scaled.floor() as usize;
    let idx1 = (stops.len() - 1).min(idx0 + 1);
    let frac = scaled - idx0 as f64;
    mix_rgba(stops[idx0], stops[idx1], frac)
}

/// Linear channel mix using banker's rounding (`Math.Round` parity).
pub fn mix_rgb(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba::from_rgb(
        mix_byte(a.r, b.r, t),
        mix_byte(a.g, b.g, t),
        mix_byte(a.b, b.b, t),
    )
}

/// Straight-alpha sRGB composite of `src` over opaque `dst`.
pub fn composite_over(dst: Rgba, src: Rgba) -> Rgba {
    mix_rgb(dst, src, src.a as f64 / 255.0)
}

fn mix_rgba(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba::from_rgba(
        mix_byte(a.r, b.r, t),
        mix_byte(a.g, b.g, t),
        mix_byte(a.b, b.b, t),
        mix_byte(a.a, b.a, t),
    )
}

fn mix_byte(a: u8, b: u8, t: f64) -> u8 {
    (a as f64 + (b as f64 - a as f64) * t)
        .round_ties_even()
        .clamp(0.0, 255.0) as u8
}

fn sample_positioned_stops(stops: &[(f32, Rgba)], t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    for pair in stops.windows(2) {
        let (p0, c0) = pair[0];
        let (p1, c1) = pair[1];
        if t <= p1 {
            let span = (p1 - p0).max(f32::EPSILON);
            return mix_rgb(c0, c1, ((t - p0) / span) as f64);
        }
    }
    stops.last().map(|&(_, c)| c).unwrap_or(Rgba::BLACK)
}

fn draw_housing_and_deck(
    canvas: &mut Canvas<'_>,
    transform: LightBarTransform,
) -> Result<(), RenderError> {
    let housing = svg_rect_to_dip(HOUSING_RECT, transform);
    canvas.fill_rect(housing, HOUSING_COLOR)?;
    let deck = svg_rect_to_dip(DECK_RECT, transform);
    canvas.fill_rect(deck, DECK_COLOR)?;
    canvas.stroke_rounded_rect(
        deck,
        0.0,
        DECK_STROKE_COLOR,
        (DECK_STROKE_WIDTH * transform.scale).max(0.5),
    )?;
    Ok(())
}

fn draw_unlit_layers(
    canvas: &mut Canvas<'_>,
    transform: LightBarTransform,
    geo: &CachedGeometry,
) -> Result<(), RenderError> {
    for span in &geo.mirrors {
        let ym = (span.y0 + span.y1) * 0.5;
        canvas.fill_rect(span_to_dip(*span, transform), mirror_material_at_y(ym))?;
    }
    let center_unlit = mix_rgb(DECK_COLOR, UNLIT_COLOR, CENTER_OPACITY);
    for span in &geo.center {
        canvas.fill_rect(span_to_dip(*span, transform), center_unlit)?;
    }
    for group in [&geo.outline, &geo.accents, &geo.wordmark] {
        for span in group {
            canvas.fill_rect(span_to_dip(*span, transform), UNLIT_COLOR)?;
        }
    }
    Ok(())
}

fn svg_rect_to_dip(r: DipRect, t: LightBarTransform) -> DipRect {
    DipRect::new(
        t.origin_x + r.x * t.scale,
        t.origin_y + r.y * t.scale,
        r.width * t.scale,
        r.height * t.scale,
    )
}

fn span_to_dip(span: SvgSpan, t: LightBarTransform) -> DipRect {
    let y1 = if span.extend_bottom {
        span.y1 + SEAM_OVERLAP_SVG
    } else {
        span.y1
    };
    DipRect::new(
        t.origin_x + span.x0 * t.scale,
        t.origin_y + span.y0 * t.scale,
        (span.x1 - span.x0).max(0.0) * t.scale,
        (y1 - span.y0).max(0.0) * t.scale,
    )
}

pub(crate) fn draw_span_with_gradient(
    canvas: &mut Canvas<'_>,
    transform: LightBarTransform,
    span: SvgSpan,
    grad_left: f32,
    grad_right: f32,
    stops: &[Rgba],
    scratch: &mut Vec<(f32, Rgba)>,
) -> Result<(), RenderError> {
    if stops.is_empty() || span.x1 <= span.x0 {
        return Ok(());
    }
    if stops.len() == 1 || stops.iter().all(|&c| c == stops[0]) {
        return canvas.fill_rect(span_to_dip(span, transform), stops[0]);
    }
    let denom = (grad_right - grad_left).max(f32::EPSILON);
    let u0 = ((span.x0 - grad_left) / denom).clamp(0.0, 1.0) as f64;
    let u1 = ((span.x1 - grad_left) / denom).clamp(0.0, 1.0) as f64;
    if u1 - u0 <= 1e-5 {
        return canvas.fill_rect(span_to_dip(span, transform), sample_stop_color(stops, u0));
    }
    scratch.clear();
    scratch.push((0.0, sample_stop_color(stops, u0)));
    let max_idx = stops.len() - 1;
    for (idx, &color) in stops.iter().enumerate().take(max_idx).skip(1) {
        let uk = idx as f64 / max_idx as f64;
        if uk > u0 + 1e-6 && uk < u1 - 1e-6 {
            scratch.push((((uk - u0) / (u1 - u0)) as f32, color));
        }
    }
    scratch.push((1.0, sample_stop_color(stops, u1)));
    fill_horizontal_gradient_span(canvas, transform, span, scratch)
}

fn draw_span_with_gradient_stack(
    canvas: &mut Canvas<'_>,
    transform: LightBarTransform,
    span: SvgSpan,
    grad_left: f32,
    grad_right: f32,
    stops: &[Rgba],
    heap_scratch: &mut Vec<(f32, Rgba)>,
) -> Result<(), RenderError> {
    if stops.is_empty() || span.x1 <= span.x0 {
        return Ok(());
    }
    if stops.len() == 1 || stops.iter().all(|&c| c == stops[0]) {
        return canvas.fill_rect(span_to_dip(span, transform), stops[0]);
    }
    let denom = (grad_right - grad_left).max(f32::EPSILON);
    let u0 = ((span.x0 - grad_left) / denom).clamp(0.0, 1.0) as f64;
    let u1 = ((span.x1 - grad_left) / denom).clamp(0.0, 1.0) as f64;
    if u1 - u0 <= 1e-5 {
        return canvas.fill_rect(span_to_dip(span, transform), sample_stop_color(stops, u0));
    }
    if stops.len() + 2 <= STACK_STOP_CAPACITY {
        let mut stack = [(0.0_f32, Rgba::TRANSPARENT); STACK_STOP_CAPACITY];
        let mut len = 0usize;
        stack[len] = (0.0, sample_stop_color(stops, u0));
        len += 1;
        let max_idx = stops.len() - 1;
        for (idx, &color) in stops.iter().enumerate().take(max_idx).skip(1) {
            let uk = idx as f64 / max_idx as f64;
            if uk > u0 + 1e-6 && uk < u1 - 1e-6 {
                stack[len] = (((uk - u0) / (u1 - u0)) as f32, color);
                len += 1;
            }
        }
        stack[len] = (1.0, sample_stop_color(stops, u1));
        len += 1;
        fill_horizontal_gradient_span(canvas, transform, span, &stack[..len])
    } else {
        draw_span_with_gradient(
            canvas,
            transform,
            span,
            grad_left,
            grad_right,
            stops,
            heap_scratch,
        )
    }
}

fn fill_horizontal_gradient_span(
    canvas: &mut Canvas<'_>,
    transform: LightBarTransform,
    span: SvgSpan,
    stops: &[(f32, Rgba)],
) -> Result<(), RenderError> {
    let w = (span.x1 - span.x0).max(0.0);
    let y1 = if span.extend_bottom {
        span.y1 + SEAM_OVERLAP_SVG
    } else {
        span.y1
    };
    let h = (y1 - span.y0).max(0.0);
    // Rigid -90° rotation maps local vertical gradient (0..w along +Y) onto world +X (x0..x1).
    let m = Matrix3x2 {
        m11: 0.0,
        m12: -transform.scale,
        m21: transform.scale,
        m22: 0.0,
        m31: transform.origin_x + transform.scale * span.x0,
        m32: transform.origin_y + transform.scale * y1,
    };
    canvas.push_transform(m);
    let res = canvas.fill_vertical_gradient_rounded_rect(DipRect::new(0.0, 0.0, h, w), 0.0, stops);
    canvas.pop_transform();
    res
}

/// Parses an SVG/WPF path string into closed contours (flattening cubics/quads).
pub(crate) fn parse_svg_contours(
    svg_data: &str,
    translate_y: f32,
) -> (FillRule, Vec<Vec<DipPoint>>) {
    let parsed = parse_svg_path(svg_data).unwrap_or_else(|e| {
        panic!("Invalid embedded light bar SVG path '{svg_data}': {e}");
    });
    let mut contours: Vec<Vec<DipPoint>> = Vec::new();
    let mut current: Vec<DipPoint> = Vec::new();
    let mut cur_pt = DipPoint::new(0.0, 0.0);
    let mut start_pt = cur_pt;

    for cmd in parsed.commands {
        match cmd {
            PathCommand::MoveTo(x, y) => {
                if !current.is_empty() {
                    contours.push(std::mem::take(&mut current));
                }
                cur_pt = DipPoint::new(x, y + translate_y);
                start_pt = cur_pt;
                current.push(cur_pt);
            }
            PathCommand::LineTo(x, y) => {
                cur_pt = DipPoint::new(x, y + translate_y);
                current.push(cur_pt);
            }
            PathCommand::CubicTo {
                c1x,
                c1y,
                c2x,
                c2y,
                x,
                y,
            } => {
                let p0 = cur_pt;
                let p1 = DipPoint::new(c1x, c1y + translate_y);
                let p2 = DipPoint::new(c2x, c2y + translate_y);
                let p3 = DipPoint::new(x, y + translate_y);
                const CURVE_STEPS: usize = 10;
                for s in 1..=CURVE_STEPS {
                    let t = s as f32 / CURVE_STEPS as f32;
                    let mt = 1.0 - t;
                    let px = mt * mt * mt * p0.x
                        + 3.0 * mt * mt * t * p1.x
                        + 3.0 * mt * t * t * p2.x
                        + t * t * t * p3.x;
                    let py = mt * mt * mt * p0.y
                        + 3.0 * mt * mt * t * p1.y
                        + 3.0 * mt * t * t * p2.y
                        + t * t * t * p3.y;
                    current.push(DipPoint::new(px, py));
                }
                cur_pt = p3;
            }
            PathCommand::Close => {
                if !current.is_empty() {
                    contours.push(std::mem::take(&mut current));
                }
                cur_pt = start_pt;
            }
        }
    }
    if !current.is_empty() {
        contours.push(current);
    }
    (parsed.fill_rule, contours)
}

/// Converts any straight/curved SVG path string into horizontal scanline rectangles.
pub(crate) fn build_path_spans(
    svg_data: &str,
    translate_y: f32,
    step_y: f32,
    merge_vertical: bool,
) -> Vec<SvgSpan> {
    let (fill_rule, contours) = parse_svg_contours(svg_data, translate_y);
    contours_to_spans(fill_rule, &contours, step_y, merge_vertical)
}

/// Converts closed polygon contours into horizontal scanline rectangles using
/// exact even-odd or non-zero winding intersection rules.
pub(crate) fn contours_to_spans(
    fill_rule: FillRule,
    contours: &[Vec<DipPoint>],
    step_y: f32,
    merge_vertical: bool,
) -> Vec<SvgSpan> {
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for contour in contours {
        for pt in contour {
            min_y = min_y.min(pt.y);
            max_y = max_y.max(pt.y);
        }
    }
    if !min_y.is_finite() || !max_y.is_finite() || max_y <= min_y {
        return Vec::new();
    }

    let step = step_y.max(0.25);
    let mut spans: Vec<SvgSpan> = Vec::new();
    let mut crossings: Vec<(f32, i32)> = Vec::new();
    let mut prev_band_start = 0usize;
    let mut prev_band_end = 0usize;
    let mut y0 = min_y;

    while y0 < max_y - 1e-4 {
        let y1 = (y0 + step).min(max_y);
        let ym = (y0 + y1) * 0.5;
        crossings.clear();

        for contour in contours {
            let n = contour.len();
            if n < 2 {
                continue;
            }
            for i in 0..n {
                let p0 = contour[i];
                let p1 = contour[(i + 1) % n];
                let crosses = (p0.y <= ym && p1.y > ym) || (p1.y <= ym && p0.y > ym);
                if crosses {
                    let frac = (ym - p0.y) / (p1.y - p0.y);
                    let x = p0.x + frac * (p1.x - p0.x);
                    let dir = if p1.y > p0.y { 1 } else { -1 };
                    crossings.push((x, dir));
                }
            }
        }
        crossings.sort_by(|a, b| a.0.total_cmp(&b.0));

        let extend_bottom = y1 < max_y - 1e-4;
        let band_start = spans.len();
        match fill_rule {
            FillRule::EvenOdd => {
                for &[p0, p1] in crossings.as_chunks::<2>().0 {
                    let x0 = p0.0;
                    let x1 = p1.0;
                    if x1 - x0 > 1e-3 {
                        push_or_merge_span(
                            &mut spans,
                            prev_band_start..prev_band_end,
                            SvgSpan {
                                x0,
                                x1,
                                y0,
                                y1,
                                extend_bottom,
                            },
                            merge_vertical,
                        );
                    }
                }
            }
            FillRule::NonZero => {
                let mut winding = 0i32;
                let mut run_start = 0.0_f32;
                for &(x, dir) in &crossings {
                    let prev_w = winding;
                    winding += dir;
                    if prev_w == 0 && winding != 0 {
                        run_start = x;
                    } else if prev_w != 0 && winding == 0 && x - run_start > 1e-3 {
                        push_or_merge_span(
                            &mut spans,
                            prev_band_start..prev_band_end,
                            SvgSpan {
                                x0: run_start,
                                x1: x,
                                y0,
                                y1,
                                extend_bottom,
                            },
                            merge_vertical,
                        );
                    }
                }
            }
        }
        prev_band_start = band_start;
        prev_band_end = spans.len();
        y0 = y1;
    }

    spans
}

fn push_or_merge_span(
    spans: &mut Vec<SvgSpan>,
    prev_range: std::ops::Range<usize>,
    next: SvgSpan,
    merge_vertical: bool,
) {
    if merge_vertical {
        for idx in prev_range {
            let prev = &mut spans[idx];
            if (prev.y1 - next.y0).abs() < 0.05
                && (prev.x0 - next.x0).abs() < 0.05
                && (prev.x1 - next.x1).abs() < 0.05
            {
                prev.y1 = next.y1;
                prev.extend_bottom = next.extend_bottom;
                return;
            }
        }
    }
    spans.push(next);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_svg_geometry_parses_all_layers_and_respects_cutout_holes() {
        let geo = cached_geometry();
        assert!(!geo.mirrors.is_empty());
        assert!(!geo.center.is_empty());
        assert!(!geo.outline.is_empty());
        assert!(!geo.accents.is_empty());
        assert!(!geo.wordmark.is_empty());

        // Center cutout inside Outline (x=600, y=25) must NOT be covered by Outline spans.
        let hits_center_hole = geo
            .outline
            .iter()
            .any(|s| s.y0 <= 25.0 && s.y1 >= 25.0 && s.x0 <= 600.0 && s.x1 >= 600.0);
        assert!(!hits_center_hole, "Outline must leave center hole open");

        // Top bezel strip of Outline (x=600, y=14) MUST be filled.
        let hits_top_bezel = geo
            .outline
            .iter()
            .any(|s| s.y0 <= 14.0 && s.y1 >= 14.0 && s.x0 <= 600.0 && s.x1 >= 600.0);
        assert!(
            hits_top_bezel,
            "Outline must fill top bezel above center hole"
        );

        // Wordmark is translated by -12 (y=61..71 -> y=49..59).
        let min_y = geo
            .wordmark
            .iter()
            .map(|s| s.y0)
            .fold(f32::INFINITY, f32::min);
        let max_y = geo
            .wordmark
            .iter()
            .map(|s| s.y1)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!((min_y - 49.0).abs() <= 0.5, "wordmark min_y={min_y}");
        assert!((max_y - 59.0).abs() <= 0.5, "wordmark max_y={max_y}");
    }

    #[test]
    fn color_update_reuses_buffers_and_preserves_silver_on_black_leds() {
        let mut artwork = ContinuousHeliosLightBarArtwork::new();
        artwork.update_colors(1.0, 4, |u| {
            if u < 0.5 {
                Rgba::BLACK
            } else {
                Rgba::from_rgb(0x00, 0xAE, 0xC7)
            }
        });
        assert_eq!(artwork.core_stops().len(), 4);
        assert_eq!(artwork.mirror_tint_stops().len(), 4);
        assert_eq!(artwork.mirror_tint_stops()[0].a, 0);
        assert_eq!(artwork.core_stops()[0], Rgba::BLACK);
        assert_eq!(artwork.core_stops()[3], Rgba::from_rgb(0x00, 0xAE, 0xC7));
        assert!(artwork.mirror_tint_stops()[3].a > 0);

        let core_ptr = artwork.core_stops().as_ptr();
        let tint_ptr = artwork.mirror_tint_stops().as_ptr();
        artwork.update_colors(0.5, 4, |_| Rgba::from_rgb(255, 0, 128));
        assert_eq!(
            artwork.core_stops()[0],
            direct_stop_color(Rgba::from_rgb(255, 0, 128), 0.5)
        );
        assert_eq!(artwork.core_stops().as_ptr(), core_ptr);
        assert_eq!(artwork.mirror_tint_stops().as_ptr(), tint_ptr);
    }

    #[test]
    fn led_segment_rects_cover_exact_led_span() {
        let bounds = DipRect::new(0.0, 0.0, 600.0, 168.0);
        let rects = ContinuousHeliosLightBarArtwork::segment_hit_rects(bounds, 8);
        assert_eq!(rects.len(), 8);
        let transform = LightBarTransform::fit_svg(bounds, LIGHT_BAR_WIDTH, LIGHT_BAR_HEIGHT);
        let expected_left = transform.origin_x + LIGHT_BAR_LED_LEFT * transform.scale;
        let expected_right = transform.origin_x + LIGHT_BAR_LED_RIGHT * transform.scale;
        assert!((rects[0].x - expected_left).abs() < 1e-3);
        assert!((rects[7].right() - expected_right).abs() < 1e-3);
    }

    #[test]
    fn software_d2d_draws_lit_and_unlit_light_bar_without_panic() {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        use preysense_ui::dpi::{DpiScale, PxSize};
        use preysense_ui::renderer::{DashboardRenderer, RendererBackendMode};
        use preysense_ui::window::{
            WindowConfig, WindowEvent, WindowEventHandler, WindowHost, create_window,
        };

        struct NoopHandler;
        impl WindowEventHandler for NoopHandler {
            fn on_event(&mut self, _host: &mut WindowHost, _event: WindowEvent) {}
        }

        let hwnd = create_window(
            WindowConfig {
                width_dip: 600.0,
                height_dip: 168.0,
                show_in_taskbar: false,
                ..Default::default()
            },
            RendererBackendMode::Software,
            Box::new(NoopHandler),
        )
        .expect("create hidden software test HWND");
        let mut renderer = DashboardRenderer::new(RendererBackendMode::Software);
        let mut artwork = ContinuousHeliosLightBarArtwork::new();
        let bounds = DipRect::new(0.0, 0.0, 600.0, 168.0);
        let transform = LightBarTransform::fit_svg(bounds, LIGHT_BAR_WIDTH, LIGHT_BAR_HEIGHT);

        let res_unlit = renderer.render_frame(
            hwnd,
            PxSize {
                width: 600,
                height: 168,
            },
            DpiScale::STANDARD,
            false,
            Rgba::from_rgb(0x10, 0x12, 0x18),
            |canvas| artwork.draw(canvas, transform, 0.0, 8, |_| Rgba::from_rgb(0, 174, 199)),
        );
        assert!(res_unlit.is_ok(), "unlit draw failed: {res_unlit:?}");

        let res_lit = renderer.render_frame(
            hwnd,
            PxSize {
                width: 600,
                height: 168,
            },
            DpiScale::STANDARD,
            false,
            Rgba::from_rgb(0x10, 0x12, 0x18),
            |canvas| {
                artwork.draw_fitted(canvas, bounds, 0.85, 8, |u| {
                    mix_rgb(
                        Rgba::from_rgb(0x00, 0xAE, 0xC7),
                        Rgba::from_rgb(0xFF, 0x00, 0x80),
                        u,
                    )
                })?;
                artwork.draw_snapshot(canvas, transform, 0.85, 8, |u| {
                    mix_rgb(
                        Rgba::from_rgb(0x00, 0xAE, 0xC7),
                        Rgba::from_rgb(0xFF, 0x00, 0x80),
                        u,
                    )
                })
            },
        );
        assert!(res_lit.is_ok(), "lit draw failed: {res_lit:?}");

        renderer.release_all();
        // SAFETY: Destroys the test-owned hidden window handle created above.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
