//! Shared compact hardware preview for secondary lighting devices:
//! Turbo / Mode Key button, Cover Logo on a laptop lid, Base Logo emblem,
//! and multi-segment Dynamic Light Bar (Continuous Helios, PH16-71 top-down,
//! and Neo rear exhaust wing blades) with interactive LED hit-testing.
//!
//! Port of `PreySense.Frontend/Controls/Lighting/SecondaryDevicePreview.cs`.

use std::f64::consts::PI;
use std::fmt;
use std::sync::OnceLock;

use preysense_contracts::LightingRgb;
use preysense_contracts::lighting::LightingSinkKind;
use preysense_lighting::audio::{AudioSpectrum, DemoAudio};
use preysense_lighting::effects::{
    Effect, EffectContext, EffectRegistry, EffectSettings, Frame, RGB_BLACK, rgb_from_hsv,
    rgb_parse_hex,
};
use preysense_lighting::engine::FrameProjection;
use preysense_lighting::layouts::{FRAME_CELL_COUNT, ZoneLayout};
use preysense_ui::dpi::{DipPoint, DipRect};
use preysense_ui::icons;
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::svg_path::{FillRule, PathCommand, parse_svg_path};
use preysense_ui::theme::{Rgba, TypographyTokens};

use super::light_bar_artwork::{
    ContinuousHeliosLightBarArtwork, LIGHT_BAR_HEIGHT, LIGHT_BAR_WIDTH, LightBarTransform, SvgSpan,
    build_path_spans, contours_to_spans, draw_span_with_gradient, mix_rgb, parse_svg_contours,
    sample_stop_color,
};

pub const SECONDARY_PREVIEW_DEFAULT_WIDTH_DIP: f32 = 600.0;
pub const SECONDARY_PREVIEW_MIN_WIDTH_DIP: f32 = 320.0;
pub const SECONDARY_PREVIEW_HEIGHT_DIP: f32 = 168.0;
const PH1671_SVG_W: f32 = 1200.0;
const PH1671_SVG_H: f32 = 100.0;
const PH1671_SCANLINE_STEP: f32 = 1.0;

const SELECTED_SEGMENT_COLOR: Rgba = Rgba::WHITE;
const HOVERED_SEGMENT_COLOR: Rgba = Rgba::from_rgba(255, 255, 255, 180);
const PH1671_UNLIT_MOTIF_COLOR: Rgba = Rgba::from_rgb(0x2B, 0x31, 0x3D);
const PH1671_HELIOS_LIT_COLOR: Rgba = Rgba::from_rgba(0x07, 0x3D, 0x3B, 0xA3);
const PH1671_HELIOS_UNLIT_COLOR: Rgba = Rgba::from_rgba(0x16, 0x1A, 0x22, 0x88);

const PH1671_OUTER_TRAPEZOID: &str = "M0 5H1200L1180 93H20Z";
const PH1671_BEZEL_TRAPEZOID: &str = "M9 10H1191L1175 85H25Z";
const PH1671_INNER_DECK: &str = "M17 15H1183L1169 79H31Z";
const PH1671_BOTTOM_LINE_P0: DipPoint = DipPoint::new(25.0, 86.0);
const PH1671_BOTTOM_LINE_P1: DipPoint = DipPoint::new(1175.0, 86.0);

const PH1671_HOUSING_RECESSES: [&str; 7] = [
    "M23 19H134L179 75H35Z",
    "M152 19H312L357 75H197Z",
    "M330 19H468L543 90H405Z",
    "M1048 19H888L843 75H1003Z",
    "M1177 19H1066L1021 75H1165Z",
    "M870 19H732L657 90H795Z",
    "M482 19H718L666 78H534Z",
];

const PH1671_HELIOS_MARK: [&str; 6] = [
    "M577 58V65M583 58V65M577 61.5H583",
    "M592 58H586V65H592M586 61.5H591",
    "M595 58V65H601",
    "M604.5 58V65",
    "M610 58H614L615 59V64L614 65H610L609 64V59Z",
    "M623 58H618V61.5H623V65H618",
];

const PH1671_MOTIFS: [&str; 35] = [
    // motif-left-outer
    "M34 23H44L76 57H139L151 69H44L43.4 66H69L35 27Z",
    "M39 28H44L77 61H143L146 64H75Z",
    "M36.6 35H49L52 38H37.3ZM38.3 43H57L60 46H39ZM40.1 51H65L68 54H40.7ZM41.8 59H71L74 62H42.5Z",
    "M72 51H98L102 55H76Z",
    "M111 47H127Q132 47 134 50Q136 53 130 53H113Q108 53 108 50Q108 47 111 47ZM113 49Q111 49 111 50Q111 51 114 51H130Q132 51 131 50Q130 49 127 49Z",
    // motif-left-middle
    "M170 23H175L205 54H318L330 66H211L169 25Z",
    "M178 23H181L211 51H315L317 53H209Z",
    "M184 23H187L216 47H313L315 49H214Z",
    "M215 44H248L253 48H219Z",
    "M279 43H304Q309 43 310 46Q311 49 306 49H280Q275 49 275 46Q275 43 279 43ZM281 45Q278 45 278 46Q278 47 281 47H305Q308 47 307 46Q307 45 304 45Z",
    // motif-left-inner
    "M343 23H348L378 54H479L515 85H502L474 66H383L343 25Z",
    "M351 23H354L383 51H480L483 53H381Z",
    "M357 23H360L388 47H476L479 49H386Z",
    "M386 44H419L424 48H390Z",
    "M443 43H469Q474 43 475 46Q476 49 471 49H444Q439 49 439 46Q439 43 443 43ZM445 45Q442 45 442 46Q442 47 445 47H470Q473 47 472 46Q472 45 469 45Z",
    "M444 72H448L461 85H457ZM451 72H455L468 85H464ZM458 72H462L475 85H471ZM465 72H469L482 85H478ZM472 72H476L489 85H485ZM479 72H483L496 85H492Z",
    // motif-center
    "M489 30H504L535 55H665L696 30H711L674 68H526Z",
    "M539 49H661Q666 49 666 52Q666 54 661 54H539Q534 54 534 52Q534 49 539 49ZM539 51Q537 51 537 52H663Q663 51 661 51Z",
    "M600 74L605 81H595Z",
    // motif-right-inner
    "M857 23H852L822 54H721L685 85H698L726 66H817L857 25Z",
    "M849 23H846L817 51H720L717 53H819Z",
    "M843 23H840L812 47H724L721 49H814Z",
    "M814 44H781L776 48H810Z",
    "M757 43H731Q726 43 725 46Q724 49 729 49H756Q761 49 761 46Q761 43 757 43ZM755 45Q758 45 758 46Q758 47 755 47H730Q727 47 728 46Q728 45 731 45Z",
    "M756 72H752L739 85H743ZM749 72H745L732 85H736ZM742 72H738L725 85H729ZM735 72H731L718 85H722ZM728 72H724L711 85H715ZM721 72H717L704 85H708Z",
    // motif-right-middle
    "M1030 23H1025L995 54H882L870 66H989L1031 25Z",
    "M1022 23H1019L989 51H885L883 53H991Z",
    "M1016 23H1013L984 47H887L885 49H986Z",
    "M985 44H952L947 48H981Z",
    "M921 43H896Q891 43 890 46Q889 49 894 49H920Q925 49 925 46Q925 43 921 43ZM919 45Q922 45 922 46Q922 47 919 47H895Q892 47 893 46Q893 45 896 45Z",
    // motif-right-outer
    "M1166 23H1156L1124 57H1061L1049 69H1156L1156.6 66H1131L1165 27Z",
    "M1161 28H1156L1123 61H1057L1054 64H1125Z",
    "M1163.4 35H1151L1148 38H1162.7ZM1161.7 43H1143L1140 46H1161ZM1159.9 51H1135L1132 54H1159.3ZM1158.2 59H1129L1126 62H1157.5Z",
    "M1128 51H1102L1098 55H1124Z",
    "M1089 47H1073Q1068 47 1066 50Q1064 53 1070 53H1087Q1092 53 1092 50Q1092 47 1089 47ZM1087 49Q1089 49 1089 50Q1089 51 1086 51H1070Q1068 51 1069 50Q1070 49 1073 49Z",
];

struct Ph1671Geometry {
    outer_spans: Vec<SvgSpan>,
    bezel_spans: Vec<SvgSpan>,
    bezel_outline: Vec<DipPoint>,
    inner_deck_spans: Vec<SvgSpan>,
    recess_spans: Vec<SvgSpan>,
    recess_outlines: Vec<Vec<DipPoint>>,
    motif_spans: Vec<SvgSpan>,
    helios_polylines: Vec<Vec<DipPoint>>,
}

fn ph1671_geometry() -> &'static Ph1671Geometry {
    static GEO: OnceLock<Ph1671Geometry> = OnceLock::new();
    GEO.get_or_init(|| {
        let outer_spans = build_path_spans(PH1671_OUTER_TRAPEZOID, 0.0, PH1671_SCANLINE_STEP, true);
        let (_, bezel_contours) = parse_svg_contours(PH1671_BEZEL_TRAPEZOID, 0.0);
        let bezel_spans = contours_to_spans(
            FillRule::EvenOdd,
            &bezel_contours,
            PH1671_SCANLINE_STEP,
            true,
        );
        let mut bezel_outline = bezel_contours.into_iter().next().unwrap_or_default();
        if let Some(&first) = bezel_outline.first() {
            bezel_outline.push(first);
        }
        let inner_deck_spans = build_path_spans(PH1671_INNER_DECK, 0.0, PH1671_SCANLINE_STEP, true);

        let mut recess_spans = Vec::new();
        let mut recess_outlines = Vec::with_capacity(PH1671_HOUSING_RECESSES.len());
        for path in PH1671_HOUSING_RECESSES {
            let (_, contours) = parse_svg_contours(path, 0.0);
            recess_spans.extend(contours_to_spans(
                FillRule::EvenOdd,
                &contours,
                PH1671_SCANLINE_STEP,
                true,
            ));
            for mut c in contours {
                if let Some(&first) = c.first() {
                    c.push(first);
                }
                recess_outlines.push(c);
            }
        }

        let mut motif_spans = Vec::new();
        for path in PH1671_MOTIFS {
            motif_spans.extend(build_path_spans(path, 0.0, PH1671_SCANLINE_STEP, true));
        }

        let mut helios_polylines = Vec::new();
        for path in PH1671_HELIOS_MARK {
            if let Ok(parsed) = parse_svg_path(path) {
                let mut cur = Vec::new();
                let mut start = DipPoint::new(0.0, 0.0);
                for cmd in parsed.commands {
                    match cmd {
                        PathCommand::MoveTo(x, y) => {
                            if cur.len() >= 2 {
                                helios_polylines.push(std::mem::take(&mut cur));
                            } else {
                                cur.clear();
                            }
                            start = DipPoint::new(x, y);
                            cur.push(start);
                        }
                        PathCommand::LineTo(x, y) => cur.push(DipPoint::new(x, y)),
                        PathCommand::Close => {
                            cur.push(start);
                            if cur.len() >= 2 {
                                helios_polylines.push(std::mem::take(&mut cur));
                            } else {
                                cur.clear();
                            }
                        }
                        PathCommand::CubicTo { x, y, .. } => cur.push(DipPoint::new(x, y)),
                    }
                }
                if cur.len() >= 2 {
                    helios_polylines.push(cur);
                }
            }
        }

        Ph1671Geometry {
            outer_spans,
            bezel_spans,
            bezel_outline,
            inner_deck_spans,
            recess_spans,
            recess_outlines,
            motif_spans,
            helios_polylines,
        }
    })
}

/// Secondary device preview target matching C# `SecondaryDevicePreviewKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SecondaryDevicePreviewKind {
    TurboKey,
    #[default]
    CoverLogo,
    BaseLogo,
    LightBar,
}

/// Secondary device preview animation mode matching C# `SecondaryPreviewEffectKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SecondaryPreviewEffectKind {
    #[default]
    Static,
    Breathing,
    Neon,
    Animated,
    Off,
}

/// Compact hardware preview control for Turbo/Mode key, Cover/Base logo, and Dynamic Light Bar.
pub struct SecondaryDevicePreview {
    pub device_kind: SecondaryDevicePreviewKind,
    pub color_hex: String,
    pub color2_hex: String,
    pub color3_hex: String,
    pub color4_hex: String,
    pub brightness: i32,
    pub effect_mode: SecondaryPreviewEffectKind,
    pub speed: f64,
    pub led_colors: Vec<String>,
    pub selected_led_index: Option<usize>,
    pub hovered_segment: Option<usize>,
    pub sync_all_leds: bool,
    pub show_interactive_leds: bool,
    pub is_neo_logo: bool,
    pub is_continuous_light_bar: bool,
    pub auto_color: bool,
    pub uses_color: bool,

    software_effect_id: Option<String>,
    cached_effect_id: Option<String>,
    cached_effect: Option<Box<dyn Effect>>,
    preview_frame: Option<Frame>,
    preview_zones: Vec<LightingRgb>,
    live_projected_leds: Vec<LightingRgb>,
    preview_audio: Option<DemoAudio>,
    last_frame_time: f64,
    last_elapsed_seconds: f64,
    last_segment_colors: Vec<Rgba>,
    last_display_color: Rgba,
    last_display_level: f64,
    has_cached_frame_state: bool,

    live_synced_cells: [LightingRgb; FRAME_CELL_COUNT],
    has_live_synced_frame: bool,

    segment_hit_rects: Vec<DipRect>,
    continuous_artwork: ContinuousHeliosLightBarArtwork,
}

impl fmt::Debug for SecondaryDevicePreview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecondaryDevicePreview")
            .field("device_kind", &self.device_kind)
            .field("effect_mode", &self.effect_mode)
            .field("brightness", &self.brightness)
            .field("is_neo_logo", &self.is_neo_logo)
            .field("is_continuous_light_bar", &self.is_continuous_light_bar)
            .field("show_interactive_leds", &self.show_interactive_leds)
            .field("selected_led_index", &self.selected_led_index)
            .field("hovered_segment", &self.hovered_segment)
            .field("has_live_synced_frame", &self.has_live_synced_frame)
            .field("software_effect_id", &self.software_effect_id)
            .finish_non_exhaustive()
    }
}

impl Default for SecondaryDevicePreview {
    fn default() -> Self {
        Self::new()
    }
}

impl SecondaryDevicePreview {
    pub fn new() -> Self {
        Self {
            device_kind: SecondaryDevicePreviewKind::CoverLogo,
            color_hex: "#00AEC7".to_string(),
            color2_hex: "#FF0080".to_string(),
            color3_hex: "#8C00FF".to_string(),
            color4_hex: "#00FF3C".to_string(),
            brightness: 100,
            effect_mode: SecondaryPreviewEffectKind::Static,
            speed: 1.0,
            led_colors: Vec::new(),
            selected_led_index: None,
            hovered_segment: None,
            sync_all_leds: false,
            show_interactive_leds: false,
            is_neo_logo: false,
            is_continuous_light_bar: false,
            auto_color: false,
            uses_color: false,
            software_effect_id: None,
            cached_effect_id: None,
            cached_effect: None,
            preview_frame: None,
            preview_zones: Vec::new(),
            live_projected_leds: Vec::new(),
            preview_audio: None,
            last_frame_time: 0.0,
            last_elapsed_seconds: 0.0,
            last_segment_colors: Vec::new(),
            last_display_color: rgba_from_lighting(LightingRgb::PREDATOR_TEAL),
            last_display_level: 1.0,
            has_cached_frame_state: false,
            live_synced_cells: [RGB_BLACK; FRAME_CELL_COUNT],
            has_live_synced_frame: false,
            segment_hit_rects: Vec::new(),
            continuous_artwork: ContinuousHeliosLightBarArtwork::new(),
        }
    }

    pub fn software_effect_id(&self) -> Option<&str> {
        self.software_effect_id.as_deref()
    }

    pub fn set_software_effect_id(&mut self, id: Option<String>) {
        if self.software_effect_id != id {
            self.software_effect_id = id;
            self.cached_effect_id = None;
            self.cached_effect = None;
            self.preview_audio = None;
            self.has_cached_frame_state = false;
        }
    }

    pub fn has_live_synced_frame(&self) -> bool {
        self.has_live_synced_frame
    }

    pub fn holds_preview_state(&self) -> bool {
        self.cached_effect.is_some()
            || self.preview_frame.is_some()
            || self.preview_audio.is_some()
            || self.has_cached_frame_state
    }

    pub fn segment_hit_rects(&self) -> &[DipRect] {
        &self.segment_hit_rects
    }

    pub fn continuous_light_bar_artwork(&self) -> &ContinuousHeliosLightBarArtwork {
        &self.continuous_artwork
    }

    /// Releases cached software effect buffers and audio state on hide/close.
    pub fn release_preview_state(&mut self) {
        self.cached_effect_id = None;
        self.cached_effect = None;
        self.preview_frame = None;
        self.preview_zones.clear();
        self.live_projected_leds.clear();
        self.preview_audio = None;
        self.last_frame_time = 0.0;
        self.last_segment_colors.clear();
        self.segment_hit_rects.clear();
        self.has_cached_frame_state = false;
        self.hovered_segment = None;
    }

    pub fn update_live_synced_frame(&mut self, frame_cells: &[LightingRgb]) {
        let copy_count = frame_cells.len().min(FRAME_CELL_COUNT);
        self.live_synced_cells[..copy_count].copy_from_slice(&frame_cells[..copy_count]);
        if copy_count < FRAME_CELL_COUNT {
            self.live_synced_cells[copy_count..].fill(RGB_BLACK);
        }
        self.has_live_synced_frame = true;
    }

    pub fn clear_live_synced_frame(&mut self) {
        if !self.has_live_synced_frame {
            return;
        }
        self.has_live_synced_frame = false;
        self.live_synced_cells.fill(RGB_BLACK);
    }

    /// Returns whether the preview animation timer should run.
    pub fn should_animate(&self, is_visible: bool, window_active: bool) -> bool {
        is_visible
            && window_active
            && self.brightness > 0
            && !self.has_live_synced_frame
            && matches!(
                self.effect_mode,
                SecondaryPreviewEffectKind::Breathing
                    | SecondaryPreviewEffectKind::Neon
                    | SecondaryPreviewEffectKind::Animated
            )
    }

    pub fn measure_height_dip(&self) -> f32 {
        SECONDARY_PREVIEW_HEIGHT_DIP
    }

    pub fn measure_width_dip(&self, available_width: f32) -> f32 {
        if !available_width.is_finite() {
            SECONDARY_PREVIEW_DEFAULT_WIDTH_DIP
        } else {
            SECONDARY_PREVIEW_MIN_WIDTH_DIP.max(available_width)
        }
    }

    pub fn led_count(&self) -> usize {
        if self.led_colors.is_empty() {
            8
        } else {
            self.led_colors.len()
        }
    }

    /// Computes exact hit-test rects for `LightBar` segments inside `bounds`.
    pub fn compute_segment_hit_rects(&self, bounds: DipRect) -> Vec<DipRect> {
        if self.device_kind != SecondaryDevicePreviewKind::LightBar {
            return Vec::new();
        }
        let count = self.led_count();
        if !self.is_neo_logo && self.is_continuous_light_bar {
            ContinuousHeliosLightBarArtwork::segment_hit_rects(bounds, count)
        } else if !self.is_neo_logo {
            let transform = LightBarTransform::fit_svg(bounds, PH1671_SVG_W, PH1671_SVG_H);
            let seg_w = transform.draw_width / count as f32;
            (0..count)
                .map(|i| {
                    DipRect::new(
                        transform.origin_x + i as f32 * seg_w,
                        transform.origin_y,
                        seg_w,
                        transform.draw_height,
                    )
                })
                .collect()
        } else {
            let cx = bounds.center_x();
            let cy = bounds.center_y() + 10.0;
            let housing_w = 560.0_f32.min((bounds.width - 44.0).max(1.0));
            let housing_h = 54.0_f32;
            let glass_left = cx - housing_w * 0.5 + 6.0;
            let glass_top = cy - housing_h * 0.5 + 6.0;
            let glass_w = (housing_w - 12.0).max(1.0);
            let glass_h = housing_h - 12.0;
            let seg_w = glass_w / count as f32;
            (0..count)
                .map(|i| DipRect::new(glass_left + i as f32 * seg_w, glass_top, seg_w, glass_h))
                .collect()
        }
    }

    pub fn hit_test_segment(&self, bounds: DipRect, pt: DipPoint) -> Option<usize> {
        let rects = self.compute_segment_hit_rects(bounds);
        rects.iter().position(|r| r.contains(pt))
    }

    pub fn on_mouse_move(&mut self, bounds: DipRect, pt: DipPoint) -> bool {
        if !self.show_interactive_leds || self.device_kind != SecondaryDevicePreviewKind::LightBar {
            return false;
        }
        let hovered = self.hit_test_segment(bounds, pt);
        if hovered != self.hovered_segment {
            self.hovered_segment = hovered;
            true
        } else {
            false
        }
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        self.hovered_segment.take().is_some()
    }

    pub fn on_mouse_down(&mut self, bounds: DipRect, pt: DipPoint) -> Option<usize> {
        if !self.show_interactive_leds
            || self.device_kind != SecondaryDevicePreviewKind::LightBar
            || self.led_colors.is_empty()
        {
            return None;
        }
        let idx = self.hit_test_segment(bounds, pt)?;
        if idx < self.led_colors.len() {
            self.selected_led_index = Some(idx);
            Some(idx)
        } else {
            None
        }
    }

    /// Evaluates display color and normalized `[0, 1]` level at `elapsed_seconds`
    /// matching C# `ResolveDisplayColorAndLevelAt`.
    pub fn resolve_display_color_and_level_at(&mut self, elapsed_seconds: f64) -> (Rgba, f64) {
        self.last_elapsed_seconds = elapsed_seconds.max(0.0);
        let bri = (self.brightness.clamp(0, 100) as f64) / 100.0;
        if self.effect_mode == SecondaryPreviewEffectKind::Off || bri <= 0.0 {
            return (Rgba::BLACK, 0.0);
        }
        let parsed = parse_hex_or_default(&self.color_hex, LightingRgb::PREDATOR_TEAL);
        let t = self.last_elapsed_seconds * self.speed.clamp(0.25, 3.0);

        match self.effect_mode {
            SecondaryPreviewEffectKind::Breathing
                if self.device_kind == SecondaryDevicePreviewKind::CoverLogo =>
            {
                resolve_cycling_breath(t, bri)
            }
            SecondaryPreviewEffectKind::Breathing => (
                rgba_from_lighting(parsed),
                bri * (0.14 + 0.86 * (0.5 - 0.5 * (t * 2.2).cos())),
            ),
            SecondaryPreviewEffectKind::Neon => (
                rgba_from_lighting(rgb_from_hsv((t * 72.0) % 360.0, 1.0, 1.0)),
                bri,
            ),
            SecondaryPreviewEffectKind::Animated => {
                if self.has_live_synced_frame {
                    let avg = FrameProjection::average_active_color(&self.live_synced_cells);
                    return (rgba_from_lighting(avg), bri);
                }
                if self.try_render_cached_software_effect(self.last_elapsed_seconds, 4)
                    && let Some(frame) = &self.preview_frame
                {
                    let avg = FrameProjection::average_active_color(frame.cells());
                    return (rgba_from_lighting(avg), bri);
                }
                if self.uses_color {
                    let wave = 0.25 + 0.75 * (0.5 - 0.5 * (t * 2.2).cos());
                    (rgba_from_lighting(parsed), bri * wave)
                } else {
                    (
                        rgba_from_lighting(rgb_from_hsv((t * 72.0) % 360.0, 1.0, 1.0)),
                        bri,
                    )
                }
            }
            _ => (rgba_from_lighting(parsed), bri),
        }
    }

    /// Advances software effect state, updates cached hit-rects, and draws inside `bounds`.
    pub fn advance_and_draw(
        &mut self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        elapsed_seconds: f64,
        locale: &str,
    ) -> Result<(), RenderError> {
        let (color, level) = self.resolve_display_color_and_level_at(elapsed_seconds);
        self.last_display_color = color;
        self.last_display_level = level;
        self.segment_hit_rects = self.compute_segment_hit_rects(bounds);

        if self.device_kind == SecondaryDevicePreviewKind::LightBar {
            let count = self.led_count();
            let mut seg_colors = Vec::with_capacity(count);
            self.fill_segment_colors(elapsed_seconds, color, level, count, &mut seg_colors);
            self.last_segment_colors = seg_colors;
        } else {
            self.last_segment_colors.clear();
        }
        self.has_cached_frame_state = true;
        self.draw(canvas, bounds, locale)
    }

    /// Stateless `&self` draw path compatible with `HwViewSurface::draw(&self, ...)`.
    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        locale: &str,
    ) -> Result<(), RenderError> {
        let (color, level) = if self.has_cached_frame_state {
            (self.last_display_color, self.last_display_level)
        } else {
            self.resolve_static_display_color_and_level()
        };

        match self.device_kind {
            SecondaryDevicePreviewKind::TurboKey => render_turbo_key(canvas, bounds, color, level),
            SecondaryDevicePreviewKind::CoverLogo => {
                render_cover_logo(canvas, bounds, color, level)
            }
            SecondaryDevicePreviewKind::BaseLogo => render_base_logo(canvas, bounds, color, level),
            SecondaryDevicePreviewKind::LightBar => {
                let count = self.led_count();
                let seg_rects = self.compute_segment_hit_rects(bounds);
                let mut fallback_colors = Vec::new();
                let seg_colors: &[Rgba] =
                    if self.has_cached_frame_state && self.last_segment_colors.len() == count {
                        &self.last_segment_colors
                    } else {
                        self.compute_stateless_segment_colors(
                            self.last_elapsed_seconds,
                            color,
                            level,
                            count,
                            &mut fallback_colors,
                        );
                        &fallback_colors
                    };

                if !self.is_neo_logo && self.is_continuous_light_bar {
                    let transform =
                        LightBarTransform::fit_svg(bounds, LIGHT_BAR_WIDTH, LIGHT_BAR_HEIGHT);
                    self.continuous_artwork.draw_snapshot(
                        canvas,
                        transform,
                        level,
                        count,
                        |u| sample_stop_color(seg_colors, u),
                    )?;
                    self.draw_interactive_segment_outlines(canvas, &seg_rects)?;
                } else if !self.is_neo_logo {
                    render_ph1671_top_down_light_bar(canvas, bounds, level, seg_colors)?;
                    self.draw_interactive_segment_outlines(canvas, &seg_rects)?;
                } else {
                    render_neo_light_bar(canvas, bounds, level, seg_colors, &seg_rects, locale)?;
                    self.draw_interactive_segment_outlines(canvas, &seg_rects)?;
                }
                Ok(())
            }
        }
    }

    fn resolve_static_display_color_and_level(&self) -> (Rgba, f64) {
        let bri = (self.brightness.clamp(0, 100) as f64) / 100.0;
        if self.effect_mode == SecondaryPreviewEffectKind::Off || bri <= 0.0 {
            return (Rgba::BLACK, 0.0);
        }
        let parsed = parse_hex_or_default(&self.color_hex, LightingRgb::PREDATOR_TEAL);
        let t = self.last_elapsed_seconds.max(0.0) * self.speed.clamp(0.25, 3.0);
        match self.effect_mode {
            SecondaryPreviewEffectKind::Breathing
                if self.device_kind == SecondaryDevicePreviewKind::CoverLogo =>
            {
                resolve_cycling_breath(t, bri)
            }
            SecondaryPreviewEffectKind::Breathing => (
                rgba_from_lighting(parsed),
                bri * (0.14 + 0.86 * (0.5 - 0.5 * (t * 2.2).cos())),
            ),
            SecondaryPreviewEffectKind::Neon => (
                rgba_from_lighting(rgb_from_hsv((t * 72.0) % 360.0, 1.0, 1.0)),
                bri,
            ),
            SecondaryPreviewEffectKind::Animated if self.has_live_synced_frame => (
                rgba_from_lighting(FrameProjection::average_active_color(
                    &self.live_synced_cells,
                )),
                bri,
            ),
            SecondaryPreviewEffectKind::Animated if self.uses_color => {
                let wave = 0.25 + 0.75 * (0.5 - 0.5 * (t * 2.2).cos());
                (rgba_from_lighting(parsed), bri * wave)
            }
            SecondaryPreviewEffectKind::Animated => (
                rgba_from_lighting(rgb_from_hsv((t * 72.0) % 360.0, 1.0, 1.0)),
                bri,
            ),
            _ => (rgba_from_lighting(parsed), bri),
        }
    }

    fn fill_segment_colors(
        &mut self,
        elapsed_seconds: f64,
        color: Rgba,
        level: f64,
        count: usize,
        out: &mut Vec<Rgba>,
    ) {
        out.clear();
        let mut rendered_software = false;
        if level > 0.01 && self.effect_mode == SecondaryPreviewEffectKind::Animated {
            if self.has_live_synced_frame {
                self.live_projected_leds.resize(count, RGB_BLACK);
                FrameProjection::project_to_leds(
                    &self.live_synced_cells,
                    LightingSinkKind::LightBar,
                    &mut self.live_projected_leds,
                );
                for &z in &self.live_projected_leds {
                    out.push(rgba_from_lighting(z));
                }
                rendered_software = true;
            } else if self.try_render_cached_software_effect(elapsed_seconds, count)
                && let Some(frame) = &self.preview_frame
            {
                self.preview_zones.resize(count, RGB_BLACK);
                ZoneLayout::average_into(frame.cells(), count, &mut self.preview_zones);
                for &z in &self.preview_zones {
                    out.push(rgba_from_lighting(z));
                }
                rendered_software = true;
            }
        }
        if !rendered_software {
            self.compute_stateless_segment_colors(elapsed_seconds, color, level, count, out);
        }
    }

    fn compute_stateless_segment_colors(
        &self,
        elapsed_seconds: f64,
        color: Rgba,
        level: f64,
        count: usize,
        out: &mut Vec<Rgba>,
    ) {
        out.clear();
        if level > 0.01
            && self.effect_mode == SecondaryPreviewEffectKind::Animated
            && self.has_live_synced_frame
        {
            let mut proj = vec![RGB_BLACK; count];
            FrameProjection::project_to_leds(
                &self.live_synced_cells,
                LightingSinkKind::LightBar,
                &mut proj,
            );
            for z in proj {
                out.push(rgba_from_lighting(z));
            }
            return;
        }
        let base_color = parse_hex_or_default(&self.color_hex, LightingRgb::PREDATOR_TEAL);
        let t = elapsed_seconds.max(0.0) * self.speed.clamp(0.25, 3.0);
        for i in 0..count {
            let mut seg = color;
            if level > 0.01 {
                if self.effect_mode == SecondaryPreviewEffectKind::Animated {
                    if self.uses_color {
                        let phase = (t * 0.8 + i as f64 / count.max(1) as f64) % 1.0;
                        let wave = 0.25 + 0.75 * (0.5 - 0.5 * (phase * 2.0 * PI).cos());
                        seg = Rgba::from_rgb(
                            (base_color.r as f64 * wave)
                                .round_ties_even()
                                .clamp(0.0, 255.0) as u8,
                            (base_color.g as f64 * wave)
                                .round_ties_even()
                                .clamp(0.0, 255.0) as u8,
                            (base_color.b as f64 * wave)
                                .round_ties_even()
                                .clamp(0.0, 255.0) as u8,
                        );
                    } else {
                        let hue = (t * 72.0 + (i as f64 / count.max(1) as f64) * 180.0) % 360.0;
                        seg = rgba_from_lighting(rgb_from_hsv(hue, 1.0, 1.0));
                    }
                } else if self.effect_mode == SecondaryPreviewEffectKind::Static
                    && !self.led_colors.is_empty()
                    && !self.sync_all_leds
                    && let Some(hex) = self.led_colors.get(i)
                {
                    seg = rgba_from_lighting(parse_hex_or_default(hex, LightingRgb::PREDATOR_TEAL));
                }
            }
            out.push(seg);
        }
    }

    fn try_render_cached_software_effect(
        &mut self,
        elapsed_seconds: f64,
        zone_count: usize,
    ) -> bool {
        let Some(effect_id) = self.software_effect_id.as_deref() else {
            return false;
        };
        if effect_id.trim().is_empty() {
            return false;
        }
        if self
            .cached_effect_id
            .as_deref()
            .is_none_or(|cached| !cached.eq_ignore_ascii_case(effect_id))
        {
            self.cached_effect_id = Some(effect_id.to_string());
            self.cached_effect = EffectRegistry::create(effect_id);
        }
        let Some(effect) = self.cached_effect.as_deref_mut() else {
            return false;
        };

        let zones = zone_count.clamp(1, 16);
        let frame = self.preview_frame.get_or_insert_with(Frame::new);
        if self.preview_zones.len() != zones {
            self.preview_zones.resize(zones, RGB_BLACK);
        }

        let now = elapsed_seconds.max(0.0);
        let dt = (now - self.last_frame_time).clamp(0.0, 0.1);
        self.last_frame_time = now;
        let speed = self.speed.clamp(0.25, 3.0);
        let settings = EffectSettings {
            color: parse_hex_or_default(&self.color_hex, LightingRgb::PREDATOR_TEAL),
            color2: parse_hex_or_default(&self.color2_hex, LightingRgb::new(255, 0, 128)),
            color3: parse_hex_or_default(&self.color3_hex, LightingRgb::new(140, 0, 255)),
            color4: parse_hex_or_default(&self.color4_hex, LightingRgb::new(0, 255, 60)),
            speed,
            auto_color: self.auto_color,
            zone_count: zones,
        };
        let audio: Option<&mut dyn AudioSpectrum> = if effect.uses_audio() {
            let demo = self.preview_audio.get_or_insert_with(DemoAudio::new);
            demo.time = now;
            Some(demo)
        } else {
            None
        };
        frame.fill(RGB_BLACK);
        let mut ctx = EffectContext {
            time: now * speed,
            real_time: now,
            delta_time: dt,
            settings: &settings,
            audio,
            presses: &[],
            screen: None,
        };
        effect.render(frame, &mut ctx);
        true
    }

    fn draw_interactive_segment_outlines(
        &self,
        canvas: &mut Canvas<'_>,
        seg_rects: &[DipRect],
    ) -> Result<(), RenderError> {
        if !self.show_interactive_leds || self.led_colors.is_empty() {
            return Ok(());
        }
        let max_count = seg_rects.len().min(self.led_colors.len());
        for (i, &seg) in seg_rects.iter().enumerate().take(max_count) {
            let inset = DipRect::new(
                seg.x + 1.0,
                seg.y + 1.0,
                (seg.width - 2.0).max(0.0),
                (seg.height - 2.0).max(0.0),
            );
            if self.selected_led_index == Some(i) {
                canvas.stroke_rounded_rect(inset, 3.0, SELECTED_SEGMENT_COLOR, 1.8)?;
            } else if self.hovered_segment == Some(i) {
                canvas.stroke_rounded_rect(inset, 3.0, HOVERED_SEGMENT_COLOR, 1.2)?;
            }
        }
        Ok(())
    }
}

fn resolve_cycling_breath(t: f64, bri: f64) -> (Rgba, f64) {
    const PERIOD: f64 = 3.0;
    let cycle = (t / PERIOD).floor();
    let phase = (t / PERIOD) - cycle;
    let wave = 0.5 - 0.5 * (phase * 2.0 * PI).cos();
    let color = rgb_from_hsv((185.0 + cycle * 137.508) % 360.0, 1.0, 1.0);
    (rgba_from_lighting(color), bri * wave)
}

fn render_turbo_key(
    canvas: &mut Canvas<'_>,
    bounds: DipRect,
    color: Rgba,
    level: f64,
) -> Result<(), RenderError> {
    let cx = bounds.center_x();
    let cy = bounds.center_y();

    let deck = DipRect::new(cx - 170.0, cy - 48.0, 340.0, 96.0);
    canvas.fill_vertical_gradient_rounded_rect(
        deck,
        10.0,
        &[
            (0.0, Rgba::from_rgb(26, 30, 38)),
            (1.0, Rgba::from_rgb(18, 21, 27)),
        ],
    )?;
    canvas.stroke_rounded_rect(deck, 10.0, Rgba::from_rgb(40, 45, 56), 1.0)?;

    let vent_color = Rgba::from_rgb(11, 13, 17);
    for row in 0..4 {
        let dy = cy - 16.5 + row as f32 * 11.0;
        for col in 0..7 {
            let dx_left = cx - 150.0 + col as f32 * 10.0;
            let dx_right = cx + 90.0 + col as f32 * 10.0;
            canvas.fill_ellipse(DipPoint::new(dx_left, dy), 1.25, 1.25, vent_color)?;
            canvas.fill_ellipse(DipPoint::new(dx_right, dy), 1.25, 1.25, vent_color)?;
        }
    }

    let well = DipRect::new(cx - 72.0, cy - 19.0, 144.0, 38.0);
    canvas.fill_rounded_rect(well, 5.0, Rgba::from_rgb(9, 11, 15))?;
    canvas.stroke_rounded_rect(well, 5.0, Rgba::from_rgb(36, 41, 51), 1.1)?;

    let key = DipRect::new(cx - 67.0, cy - 14.5, 134.0, 29.0);
    canvas.fill_vertical_gradient_rounded_rect(
        key,
        3.5,
        &[
            (0.0, Rgba::from_rgb(37, 42, 51)),
            (1.0, Rgba::from_rgb(23, 27, 34)),
        ],
    )?;
    canvas.stroke_rounded_rect(key, 3.5, Rgba::from_rgb(50, 56, 68), 1.2)?;

    canvas.draw_line(
        DipPoint::new(key.x + 5.0, key.y + 1.4),
        DipPoint::new(key.right() - 5.0, key.y + 1.4),
        Rgba::from_rgba(255, 255, 255, 26),
        0.9,
        false,
    )?;

    let led = DipRect::new(cx - 32.0, cy - 2.2, 64.0, 4.4);
    let is_lit = level > 0.01 && (color.r > 0 || color.g > 0 || color.b > 0);
    if is_lit {
        let led_fill = mix_rgb(
            Rgba::from_rgb(28, 32, 40),
            brighten(color, level),
            (0.28 + level * 0.72).clamp(0.0, 1.0),
        );
        canvas.fill_rounded_rect(led, 2.2, led_fill)?;
        let core = DipRect::new(led.x + 5.0, cy - 1.0, led.width - 10.0, 2.0);
        let core_color = mix_rgb(led_fill, Rgba::WHITE, 0.35 * level);
        canvas.fill_rounded_rect(core, 1.0, core_color)?;
    } else {
        canvas.fill_rounded_rect(led, 2.2, Rgba::from_rgb(42, 47, 57))?;
    }
    Ok(())
}

fn render_cover_logo(
    canvas: &mut Canvas<'_>,
    bounds: DipRect,
    color: Rgba,
    level: f64,
) -> Result<(), RenderError> {
    let cx = bounds.center_x();
    let cy = bounds.center_y();
    let lid = DipRect::new(cx - 124.0, cy - 71.0, 248.0, 142.0);
    canvas.fill_vertical_gradient_rounded_rect(
        lid,
        10.0,
        &[
            (0.0, Rgba::from_rgb(30, 34, 42)),
            (1.0, Rgba::from_rgb(18, 21, 27)),
        ],
    )?;
    canvas.stroke_rounded_rect(lid, 10.0, Rgba::from_rgb(49, 55, 68), 1.2)?;

    let inner = DipRect::new(lid.x + 3.0, lid.y + 3.0, lid.width - 6.0, lid.height - 6.0);
    canvas.stroke_rounded_rect(inner, 8.0, Rgba::from_rgba(255, 255, 255, 20), 0.8)?;

    let hinge = DipRect::new(cx - 56.0, lid.bottom() - 5.0, 112.0, 5.0);
    canvas.fill_rounded_rect(hinge, 2.0, Rgba::from_rgb(13, 15, 20))?;
    canvas.stroke_rounded_rect(hinge, 2.0, Rgba::from_rgb(40, 45, 56), 0.8)?;

    render_emblem(
        canvas,
        "Brand.PredatorNeoLogo",
        DipPoint::new(cx, cy - 4.0),
        62.0,
        color,
        level,
    )
}

fn render_base_logo(
    canvas: &mut Canvas<'_>,
    bounds: DipRect,
    color: Rgba,
    level: f64,
) -> Result<(), RenderError> {
    let target_size = (bounds.width.min(bounds.height) * 0.72).clamp(48.0, 96.0);
    render_emblem(
        canvas,
        "Brand.PredatorLogo",
        DipPoint::new(bounds.center_x(), bounds.center_y()),
        target_size,
        color,
        level,
    )
}

fn render_emblem(
    canvas: &mut Canvas<'_>,
    icon_key: &str,
    center: DipPoint,
    target_size: f32,
    color: Rgba,
    level: f64,
) -> Result<(), RenderError> {
    let Some(icon) = icons::lookup(icon_key) else {
        return Ok(());
    };
    let (min_x, min_y, max_x, max_y) = icon.bounds();
    let bw = (max_x - min_x).max(0.001);
    let bh = (max_y - min_y).max(0.001);
    let scale = (target_size / bw.max(bh)).max(0.001);
    let bcx = (min_x + max_x) * 0.5;
    let bcy = (min_y + max_y) * 0.5;
    let draw_dim = icons::LUCIDE_VIEWBOX_SIZE * scale;
    let icon_rect = DipRect::new(
        center.x - bcx * scale,
        center.y - bcy * scale,
        draw_dim,
        draw_dim,
    );

    let is_lit = level > 0.01 && (color.r > 0 || color.g > 0 || color.b > 0);
    let fill = if is_lit {
        mix_rgb(
            Rgba::from_rgb(42, 47, 58),
            brighten(color, level),
            (0.28 + level * 0.72).clamp(0.0, 1.0),
        )
    } else {
        Rgba::from_rgb(46, 52, 63)
    };
    let rim = if is_lit {
        mix_rgb(fill, Rgba::WHITE, 0.25 * level)
    } else {
        Rgba::from_rgb(64, 71, 84)
    };
    canvas.draw_icon(icon_key, icon_rect, fill, 0.0, true)?;
    canvas.draw_icon(icon_key, icon_rect, rim, 0.5 / scale, false)?;
    Ok(())
}

fn render_ph1671_top_down_light_bar(
    canvas: &mut Canvas<'_>,
    bounds: DipRect,
    level: f64,
    seg_colors: &[Rgba],
) -> Result<(), RenderError> {
    let transform = LightBarTransform::fit_svg(bounds, PH1671_SVG_W, PH1671_SVG_H);
    let geo = ph1671_geometry();
    let map_pt = |pt: DipPoint| -> DipPoint {
        DipPoint::new(
            transform.origin_x + pt.x * transform.scale,
            transform.origin_y + pt.y * transform.scale,
        )
    };

    fill_svg_spans(
        canvas,
        transform,
        &geo.outer_spans,
        Rgba::from_rgb(0x30, 0x35, 0x3E),
    )?;
    fill_svg_spans(
        canvas,
        transform,
        &geo.bezel_spans,
        Rgba::from_rgb(0x20, 0x25, 0x2E),
    )?;
    let bezel_pts: Vec<DipPoint> = geo.bezel_outline.iter().copied().map(map_pt).collect();
    canvas.draw_polyline(
        &bezel_pts,
        Rgba::from_rgb(0x43, 0x4A, 0x54),
        (1.5 * transform.scale).max(0.6),
        false,
    )?;

    fill_svg_spans(
        canvas,
        transform,
        &geo.inner_deck_spans,
        Rgba::from_rgb(0x18, 0x1C, 0x24),
    )?;
    fill_svg_spans(
        canvas,
        transform,
        &geo.recess_spans,
        Rgba::from_rgb(0x22, 0x28, 0x32),
    )?;
    let recess_stroke = (1.5 * transform.scale).max(0.5);
    let mut line_buf = Vec::new();
    for outline in &geo.recess_outlines {
        line_buf.clear();
        line_buf.extend(outline.iter().copied().map(map_pt));
        canvas.draw_polyline(
            &line_buf,
            Rgba::from_rgb(0x36, 0x3E, 0x49),
            recess_stroke,
            false,
        )?;
    }

    canvas.draw_line(
        map_pt(PH1671_BOTTOM_LINE_P0),
        map_pt(PH1671_BOTTOM_LINE_P1),
        Rgba::from_rgb(0x46, 0x4E, 0x5A),
        (1.5 * transform.scale).max(0.6),
        false,
    )?;

    if level > 0.01 {
        let stop_count = (seg_colors.len() * 2).max(8);
        let mut core_stops = Vec::with_capacity(stop_count + 1);
        for s in 0..=stop_count {
            let u = s as f64 / stop_count as f64;
            core_stops.push(brighten(sample_stop_color(seg_colors, u), level));
        }
        let mut scratch = Vec::new();
        for &span in &geo.motif_spans {
            draw_span_with_gradient(
                canvas,
                transform,
                span,
                0.0,
                PH1671_SVG_W,
                &core_stops,
                &mut scratch,
            )?;
        }
    } else {
        fill_svg_spans(
            canvas,
            transform,
            &geo.motif_spans,
            PH1671_UNLIT_MOTIF_COLOR,
        )?;
    }

    let helios_color = if level > 0.01 {
        PH1671_HELIOS_LIT_COLOR
    } else {
        PH1671_HELIOS_UNLIT_COLOR
    };
    let helios_stroke = (1.15 * transform.scale).max(0.5);
    for poly in &geo.helios_polylines {
        line_buf.clear();
        line_buf.extend(poly.iter().copied().map(map_pt));
        canvas.draw_polyline(&line_buf, helios_color, helios_stroke, false)?;
    }
    Ok(())
}

fn render_neo_light_bar(
    canvas: &mut Canvas<'_>,
    bounds: DipRect,
    level: f64,
    seg_colors: &[Rgba],
    seg_rects: &[DipRect],
    locale: &str,
) -> Result<(), RenderError> {
    let cx = bounds.center_x();
    let cy = bounds.center_y() + 10.0;
    let housing_w = 560.0_f32.min((bounds.width - 44.0).max(1.0));
    let housing_h = 54.0_f32;
    let housing = DipRect::new(
        cx - housing_w * 0.5,
        cy - housing_h * 0.5,
        housing_w,
        housing_h,
    );

    let lid_backdrop = DipRect::new(housing.x + 18.0, housing.y - 32.0, housing_w - 36.0, 34.0);
    canvas.fill_vertical_gradient_rounded_rect(
        lid_backdrop,
        4.0,
        &[
            (0.0, Rgba::from_rgba(14, 17, 22, 0)),
            (1.0, Rgba::from_rgb(17, 20, 26)),
        ],
    )?;

    let hinge_fill = Rgba::from_rgb(26, 30, 38);
    let hinge_rim = Rgba::from_rgb(44, 50, 62);
    for hx in [housing.x + 52.0, housing.right() - 88.0] {
        let hinge = DipRect::new(hx, housing.y - 7.0, 36.0, 7.0);
        canvas.fill_rounded_rect(hinge, 2.0, hinge_fill)?;
        canvas.stroke_rounded_rect(hinge, 2.0, hinge_rim, 0.8)?;
    }

    if level > 0.01 && !seg_colors.is_empty() {
        let spill_step = (housing_w - 40.0) / seg_colors.len() as f32;
        let spill_alpha = (level * 62.0).round_ties_even().clamp(0.0, 75.0) as u8;
        for (i, &sc) in seg_colors.iter().enumerate() {
            let center = DipPoint::new(
                housing.x + 20.0 + (i as f32 + 0.5) * spill_step,
                housing.y - 2.0,
            );
            draw_layered_glow_ellipse(canvas, center, spill_step * 0.95, 24.0, sc, spill_alpha)?;
        }
    }

    canvas.fill_vertical_gradient_rounded_rect(
        housing,
        7.0,
        &[
            (0.0, Rgba::from_rgb(28, 32, 40)),
            (1.0, Rgba::from_rgb(14, 17, 22)),
        ],
    )?;
    canvas.stroke_rounded_rect(housing, 7.0, Rgba::from_rgb(50, 56, 68), 1.1)?;

    let glass = DipRect::new(
        housing.x + 6.0,
        housing.y + 6.0,
        (housing_w - 12.0).max(1.0),
        housing_h - 12.0,
    );
    canvas.fill_vertical_gradient_rounded_rect(
        glass,
        4.0,
        &[
            (0.0, Rgba::from_rgb(16, 19, 25)),
            (1.0, Rgba::from_rgb(11, 13, 18)),
        ],
    )?;
    canvas.stroke_rounded_rect(glass, 4.0, Rgba::from_rgb(38, 44, 55), 0.9)?;

    canvas.push_clip(glass);
    if level > 0.01 {
        let under_alpha = (level * 75.0).round_ties_even().clamp(0.0, 110.0) as u8;
        for (i, &seg) in seg_rects.iter().enumerate() {
            if let Some(&sc) = seg_colors.get(i) {
                draw_layered_glow_ellipse(
                    canvas,
                    DipPoint::new(seg.center_x(), seg.center_y()),
                    seg.width * 0.9,
                    glass.height * 0.78,
                    sc,
                    under_alpha,
                )?;
            }
        }
    }

    let draw_wing = |canvas: &mut Canvas<'_>, right_side: bool| -> Result<(), RenderError> {
        let x_at = |u: f32| -> f32 {
            if right_side {
                glass.right() - u * glass.width
            } else {
                glass.x + u * glass.width
            }
        };
        let u_mid = if right_side { 0.80 } else { 0.20 };
        let c = sample_stop_color(seg_colors, u_mid);
        let core = if level > 0.01 {
            mix_rgb(brighten(c, level), Rgba::WHITE, 0.45 * level)
        } else {
            Rgba::from_rgb(44, 50, 62)
        };
        let halo_alpha = (level * 120.0).round_ties_even().clamp(0.0, 140.0) as u8;
        let halo = (level > 0.01).then_some(c.with_alpha(halo_alpha));

        let blade_contour = vec![
            DipPoint::new(x_at(0.016), glass.y + 6.0),
            DipPoint::new(x_at(0.325), glass.y + 6.0),
            DipPoint::new(x_at(0.392), glass.y + 17.0),
            DipPoint::new(x_at(0.285), glass.y + 14.0),
            DipPoint::new(x_at(0.016), glass.y + 13.0),
        ];
        let blade_spans = contours_to_spans(
            FillRule::EvenOdd,
            std::slice::from_ref(&blade_contour),
            1.0,
            true,
        );
        if let Some(h) = halo {
            let mut closed = blade_contour;
            closed.push(closed[0]);
            canvas.draw_polyline(&closed, h, 4.5, false)?;
        }
        for span in blade_spans {
            canvas.fill_rect(
                DipRect::new(span.x0, span.y0, span.x1 - span.x0, span.y1 - span.y0 + 0.2),
                core,
            )?;
        }

        let cap_x0 = x_at(0.016).min(x_at(0.025));
        let cap_w = (x_at(0.025) - x_at(0.016)).abs();
        canvas.fill_rounded_rect(
            DipRect::new(cap_x0, glass.y + 6.0, cap_w, glass.height - 13.0),
            1.2,
            core,
        )?;

        let lx0 = x_at(0.022).min(x_at(0.265));
        let lw = (x_at(0.265) - x_at(0.022)).abs();
        let lower = DipRect::new(lx0, glass.bottom() - 10.0, lw, 3.2);
        if let Some(h) = halo {
            canvas.fill_rounded_rect(
                DipRect::new(
                    lower.x - 1.5,
                    lower.y - 1.5,
                    lower.width + 3.0,
                    lower.height + 3.0,
                ),
                2.0,
                h,
            )?;
        }
        canvas.fill_rounded_rect(lower, 1.6, core)?;
        Ok(())
    };

    draw_wing(canvas, false)?;
    draw_wing(canvas, true)?;

    let wordmark = ["H", "E", "L", "I", "O", "S"];
    let fmt = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        8.5,
        TextWeight::SemiBold,
        locale,
    )
    .with_align(TextAlign::Center, VerticalAlign::Center);
    for (li, ch) in wordmark.iter().enumerate() {
        let u = 0.415 + (li as f64 / (wordmark.len() - 1) as f64) * 0.17;
        let c = sample_stop_color(seg_colors, u);
        let fg = if level > 0.01 {
            mix_rgb(brighten(c, level), Rgba::WHITE, 0.52 * level)
        } else {
            Rgba::from_rgb(56, 62, 74)
        };
        let lx = glass.x + u as f32 * glass.width - 8.0;
        canvas.draw_text(ch, DipRect::new(lx, cy - 5.0, 16.0, 16.0), &fmt, fg, None)?;
    }

    canvas.pop_clip();
    Ok(())
}

fn fill_svg_spans(
    canvas: &mut Canvas<'_>,
    transform: LightBarTransform,
    spans: &[SvgSpan],
    color: Rgba,
) -> Result<(), RenderError> {
    for span in spans {
        let y1 = if span.extend_bottom {
            span.y1 + 0.25
        } else {
            span.y1
        };
        canvas.fill_rect(
            DipRect::new(
                transform.origin_x + span.x0 * transform.scale,
                transform.origin_y + span.y0 * transform.scale,
                (span.x1 - span.x0).max(0.0) * transform.scale,
                (y1 - span.y0).max(0.0) * transform.scale,
            ),
            color,
        )?;
    }
    Ok(())
}

fn draw_layered_glow_ellipse(
    canvas: &mut Canvas<'_>,
    center: DipPoint,
    rx: f32,
    ry: f32,
    color: Rgba,
    peak_alpha: u8,
) -> Result<(), RenderError> {
    if peak_alpha == 0 || rx <= 0.0 || ry <= 0.0 {
        return Ok(());
    }
    // 3 concentric translucent layers approximating a soft radial falloff on `Canvas`.
    for (scale, weight) in [(1.0_f32, 0.28_f32), (0.68, 0.40), (0.38, 0.52)] {
        let a = (peak_alpha as f32 * weight)
            .round_ties_even()
            .clamp(0.0, 255.0) as u8;
        canvas.fill_ellipse(center, rx * scale, ry * scale, color.with_alpha(a))?;
    }
    Ok(())
}

fn brighten(c: Rgba, level: f64) -> Rgba {
    let f = (0.35 + level * 0.65).clamp(0.0, 1.0);
    Rgba::from_rgb(
        (c.r as f64 * f).round_ties_even().clamp(0.0, 255.0) as u8,
        (c.g as f64 * f).round_ties_even().clamp(0.0, 255.0) as u8,
        (c.b as f64 * f).round_ties_even().clamp(0.0, 255.0) as u8,
    )
}

fn parse_hex_or_default(hex: &str, fallback: LightingRgb) -> LightingRgb {
    rgb_parse_hex(hex).unwrap_or(fallback)
}

fn rgba_from_lighting(rgb: LightingRgb) -> Rgba {
    Rgba::from_rgb(rgb.r, rgb.g, rgb.b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ph1671_geometry_parses_all_contours_and_wordmark_strokes() {
        let geo = ph1671_geometry();
        assert!(!geo.outer_spans.is_empty());
        assert!(!geo.bezel_spans.is_empty());
        assert!(!geo.inner_deck_spans.is_empty());
        assert!(!geo.recess_spans.is_empty());
        assert_eq!(geo.recess_outlines.len(), 7);
        assert!(!geo.motif_spans.is_empty());
        assert!(geo.helios_polylines.len() >= 6);
    }

    #[test]
    fn animation_predicate_and_color_resolution_match_contract() {
        let mut preview = SecondaryDevicePreview::new();
        preview.effect_mode = SecondaryPreviewEffectKind::Static;
        assert!(!preview.should_animate(true, true));

        preview.effect_mode = SecondaryPreviewEffectKind::Breathing;
        assert!(preview.should_animate(true, true));
        assert!(!preview.should_animate(false, true));
        assert!(!preview.should_animate(true, false));

        preview.brightness = 0;
        assert!(!preview.should_animate(true, true));
        assert_eq!(
            preview.resolve_display_color_and_level_at(1.0),
            (Rgba::BLACK, 0.0)
        );

        preview.brightness = 100;
        preview.device_kind = SecondaryDevicePreviewKind::CoverLogo;
        let (c0, l0) = preview.resolve_display_color_and_level_at(0.0);
        let (c1, l1) = preview.resolve_display_color_and_level_at(1.5);
        assert!(l0 < 0.01);
        assert!(l1 > 0.99);
        assert_eq!(c0, c1); // same 3-second cycle

        preview.effect_mode = SecondaryPreviewEffectKind::Animated;
        preview.set_software_effect_id(Some("rainbow".to_string()));
        let (_, l_anim) = preview.resolve_display_color_and_level_at(0.5);
        assert!((l_anim - 1.0).abs() < 1e-6);
        assert!(preview.holds_preview_state());

        preview.release_preview_state();
        assert!(!preview.holds_preview_state());
    }

    #[test]
    fn light_bar_hit_testing_and_selection_work_for_all_three_variants() {
        let bounds = DipRect::new(0.0, 0.0, 600.0, SECONDARY_PREVIEW_HEIGHT_DIP);
        for (is_neo, is_cont) in [(false, true), (false, false), (true, false)] {
            let mut preview = SecondaryDevicePreview::new();
            preview.device_kind = SecondaryDevicePreviewKind::LightBar;
            preview.is_neo_logo = is_neo;
            preview.is_continuous_light_bar = is_cont;
            preview.show_interactive_leds = true;
            preview.led_colors = (0..8).map(|_| "#00AEC7".to_string()).collect();

            let rects = preview.compute_segment_hit_rects(bounds);
            assert_eq!(rects.len(), 8);
            for (i, rect) in rects.iter().enumerate() {
                let center = DipPoint::new(rect.center_x(), rect.center_y());
                assert_eq!(preview.hit_test_segment(bounds, center), Some(i));
            }
            let target = DipPoint::new(rects[3].center_x(), rects[3].center_y());
            assert!(preview.on_mouse_move(bounds, target));
            assert_eq!(preview.hovered_segment, Some(3));
            assert_eq!(preview.on_mouse_down(bounds, target), Some(3));
            assert_eq!(preview.selected_led_index, Some(3));
            assert!(preview.on_mouse_leave());
            assert_eq!(preview.hovered_segment, None);
        }
    }

    #[test]
    fn live_synced_frame_disables_timer_and_projects_colors() {
        let mut preview = SecondaryDevicePreview::new();
        preview.device_kind = SecondaryDevicePreviewKind::LightBar;
        preview.effect_mode = SecondaryPreviewEffectKind::Animated;
        let frame = [LightingRgb::new(0, 200, 120); FRAME_CELL_COUNT];
        preview.update_live_synced_frame(&frame);
        assert!(preview.has_live_synced_frame());
        assert!(!preview.should_animate(true, true));
        let (c, l) = preview.resolve_display_color_and_level_at(0.5);
        assert_eq!(c, Rgba::from_rgb(0, 200, 120));
        assert!((l - 1.0).abs() < 1e-6);

        preview.clear_live_synced_frame();
        assert!(!preview.has_live_synced_frame());
        assert!(preview.should_animate(true, true));
    }

    #[test]
    fn software_d2d_draws_all_device_kinds_and_light_bar_variants_without_panic() {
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
                height_dip: SECONDARY_PREVIEW_HEIGHT_DIP,
                show_in_taskbar: false,
                ..Default::default()
            },
            RendererBackendMode::Software,
            Box::new(NoopHandler),
        )
        .expect("create hidden software test HWND");
        let mut renderer = DashboardRenderer::new(RendererBackendMode::Software);
        let bounds = DipRect::new(0.0, 0.0, 600.0, SECONDARY_PREVIEW_HEIGHT_DIP);

        let configs = [
            (SecondaryDevicePreviewKind::TurboKey, false, false),
            (SecondaryDevicePreviewKind::CoverLogo, false, false),
            (SecondaryDevicePreviewKind::BaseLogo, false, false),
            (SecondaryDevicePreviewKind::LightBar, false, true),
            (SecondaryDevicePreviewKind::LightBar, false, false),
            (SecondaryDevicePreviewKind::LightBar, true, false),
        ];

        for (kind, is_neo, is_cont) in configs {
            let mut preview = SecondaryDevicePreview::new();
            preview.device_kind = kind;
            preview.is_neo_logo = is_neo;
            preview.is_continuous_light_bar = is_cont;
            preview.show_interactive_leds = true;
            preview.led_colors = vec![
                "#00AEC7".into(),
                "#3B82F6".into(),
                "#A78BFA".into(),
                "#EC4899".into(),
                "#F97316".into(),
                "#EAB308".into(),
                "#22C55E".into(),
                "#14B8A6".into(),
            ];
            preview.selected_led_index = Some(2);
            preview.hovered_segment = Some(4);

            for effect_mode in [
                SecondaryPreviewEffectKind::Off,
                SecondaryPreviewEffectKind::Static,
                SecondaryPreviewEffectKind::Animated,
            ] {
                preview.effect_mode = effect_mode;
                if effect_mode == SecondaryPreviewEffectKind::Animated {
                    preview.set_software_effect_id(Some("rainbow".into()));
                }
                let res = renderer.render_frame(
                    hwnd,
                    PxSize {
                        width: 600,
                        height: SECONDARY_PREVIEW_HEIGHT_DIP as i32,
                    },
                    DpiScale::STANDARD,
                    false,
                    Rgba::from_rgb(0x10, 0x12, 0x18),
                    |canvas| preview.advance_and_draw(canvas, bounds, 0.35, "en-US"),
                );
                assert!(
                    res.is_ok(),
                    "draw failed for {kind:?} neo={is_neo} cont={is_cont} fx={effect_mode:?}: {res:?}"
                );
            }
            preview.release_preview_state();
            assert!(!preview.holds_preview_state());
        }

        renderer.release_all();
        // SAFETY: Destroys the test-owned hidden window handle created above.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn keyboard_view_secondary_tabs_sync_draw_and_release_on_hide() {
        use crate::lighting_editor_state::LightingDeviceTab;
        use crate::views_hw::{HwViewContext, HwViewSurface, KeyboardLightingView};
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

        let mut view = KeyboardLightingView::new(4, true);
        let ctx = HwViewContext::default();
        let hwnd = create_window(
            WindowConfig {
                width_dip: 940.0,
                height_dip: 600.0,
                show_in_taskbar: false,
                ..Default::default()
            },
            RendererBackendMode::Software,
            Box::new(NoopHandler),
        )
        .expect("create hidden software test HWND");
        let mut renderer = DashboardRenderer::new(RendererBackendMode::Software);

        for (tab, expected_kind) in [
            (
                LightingDeviceTab::TurboKey,
                SecondaryDevicePreviewKind::TurboKey,
            ),
            (
                LightingDeviceTab::CoverLogo,
                SecondaryDevicePreviewKind::CoverLogo,
            ),
            (
                LightingDeviceTab::LightBar,
                SecondaryDevicePreviewKind::LightBar,
            ),
        ] {
            view.select_device_tab(tab);
            assert_eq!(view.secondary_preview.device_kind, expected_kind);
            view.secondary_preview.effect_mode = SecondaryPreviewEffectKind::Animated;
            view.secondary_preview
                .set_software_effect_id(Some("rainbow".into()));
            let _ = view
                .secondary_preview
                .resolve_display_color_and_level_at(0.25);
            assert!(view.secondary_preview.holds_preview_state());

            let bounds = DipRect::new(0.0, 0.0, 940.0, view.measure_height_dip(&ctx));
            let res = renderer.render_frame(
                hwnd,
                PxSize {
                    width: 940,
                    height: bounds.height as i32,
                },
                DpiScale::STANDARD,
                false,
                ctx.theme.window_shell_bg.with_alpha(255),
                |canvas| view.draw(canvas, bounds, &ctx),
            );
            assert!(res.is_ok(), "secondary tab {tab:?} draw failed: {res:?}");
            view.on_hidden();
            assert!(!view.secondary_preview.holds_preview_state());
        }

        renderer.release_all();
        // SAFETY: Destroys the test-owned hidden window handle created above.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
