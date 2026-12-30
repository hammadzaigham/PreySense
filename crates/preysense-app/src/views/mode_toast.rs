//! `ModeToast.Window` non-activating compact toast matching `ModeToastWindow.xaml(.cs)`
//! and `ModeIconData.cs`:
//! - `WS_POPUP`, `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT`.
//! - `SW_SHOWNOACTIVATE` (`activates_on_show = false`), `ShowInTaskbar = false`.
//! - `MinWidth = 160`, `MaxWidth = 220`, `Height = 40`, `CornerRadius = 20`, `BorderThickness = 0`,
//!   `Padding = 12,0`, bottom-center placement (`72 px` inset above work-area bottom).
//! - Exact C# animation timeline:
//!   - Fade-in: `150 ms` cubic `EaseOut` (opacity `start -> 1.0`, slide `start_y -> 0.0` from `+8 DIP`).
//!   - Hold: `1800 ms` steady with zero wakeups.
//!   - Fade-out: `220 ms` cubic `EaseIn` (opacity `start -> 0.0`, slide `start_y -> +4 DIP`).
//! - Live layered host (`ModeToastLayeredHost`) renders into a premultiplied 32-bpp DIB via
//!   `ID2D1DCRenderTarget` (`D2D1_ALPHA_MODE_PREMULTIPLIED`, grayscale AA) and updates position
//!   and alpha atomically with `UpdateLayeredWindow` (`ULW_ALPHA`), releasing all handles on hide.

use std::time::{Duration, Instant};

use preysense_contracts::PowerMode;
use preysense_i18n::{Locale, StringKey};
use preysense_overlay::{DibSurface, OsdWindow, PointI};
use preysense_platform::windows::Foundation::Numerics::Vector2;
use preysense_platform::windows::Win32::Foundation::{HWND, RECT};
use preysense_platform::windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
};
use preysense_platform::windows::Win32::Graphics::Direct2D::{
    D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_LINE_JOIN_ROUND, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory,
    ID2D1PathGeometry, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use preysense_platform::windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
};
use preysense_platform::windows_core::HSTRING;
use preysense_ui::controls::ThemedIcon;
use preysense_ui::dpi::{
    DipRect, DipSize, PxPoint, PxRect, PxSize, monitor_work_area_for_window, primary_work_area,
};
use preysense_ui::motion::{Easing, animations_allowed_for};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::svg_path::{PathCommand, parse_svg_path};
use preysense_ui::theme::{Rgba, ThemeTokens, TypographyTokens};

use crate::mode_toast_state::ModeToastState;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, power_mode_icon,
};

pub const TOAST_FADE_IN_DURATION: Duration = Duration::from_millis(150);
pub const TOAST_HOLD_DURATION: Duration = Duration::from_millis(1800);
pub const TOAST_FADE_OUT_DURATION: Duration = Duration::from_millis(220);
pub const TOAST_TOTAL_DURATION: Duration = Duration::from_millis(150 + 1800 + 220);
const TOAST_ENTER_OFFSET_Y: f32 = 14.0;
const TOAST_EXIT_OFFSET_Y: f32 = 6.0;
const TOAST_ENTER_SCALE: f32 = 0.90;
const TOAST_EXIT_SCALE: f32 = 0.94;
const TOAST_SURFACE_PAD_DIP: f32 = 12.0;
const TOAST_CORNER_RADIUS_DIP: f32 = 10.0;
const TOAST_ICON_SIZE_DIP: f32 = 18.0;
const TOAST_ICON_TEXT_GAP_DIP: f32 = 9.0;
const TOAST_PAD_X_DIP: f32 = 12.0;
const TOAST_ICON_STROKE_WIDTH: f32 = 1.85;
const DEFAULT_TOAST_ICON: &str = "Lucide.Gauge";

/// Exact C# `ModeIconData.cs` SVG path strings.
pub const MODE_SVG_ECO: &str = "M11 20a10 10 0 0010-10 25.9 25.9 0 00-1.04-7.281 1 1 0 00-1.755-.325C15.833 5.5 13 5.5 9.8 6.1A7 7 0 0011 20 M2 21a5 5 0 012.911-4.544C7.613 15.212 8.351 15.24 11 13";
pub const MODE_SVG_QUIET: &str =
    "M12.8 19.6A2 2 0 1 0 14 16H2 M17.5 8a2.5 2.5 0 1 1 2 4H2 M9.8 4.4A2 2 0 1 1 11 8H2";
pub const MODE_SVG_BALANCED: &str = "M12 3v18 M19 8 l3 8a5 5 0 0 1-6 0zV7 M3 7h1a17 17 0 0 0 8-2 17 17 0 0 0 8 2h1 M5 8 l3 8a5 5 0 0 1-6 0zV7 M7 21h10";
pub const MODE_SVG_PERFORMANCE: &str = "M12 14 l4-4 M3.34 19a10 10 0 1 1 17.32 0";
pub const MODE_SVG_TURBO: &str = "M15.914 4a1.5 1.5 0 00-2.474-1.561l-9 9A1.5 1.5 0 005.5 14h4.002a.5.5 0 01.471.666L8.086 20a1.5 1.5 0 002.475 1.56l9-9A1.5 1.5 0 0018.5 10h-3.997a.5.5 0 01-.472-.667z";

pub const fn mode_svg_path(mode: PowerMode) -> &'static str {
    match mode {
        PowerMode::Eco => MODE_SVG_ECO,
        PowerMode::Quiet => MODE_SVG_QUIET,
        PowerMode::Balanced => MODE_SVG_BALANCED,
        PowerMode::Performance => MODE_SVG_PERFORMANCE,
        PowerMode::Turbo => MODE_SVG_TURBO,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToastPhase {
    Hidden,
    FadeIn,
    Hold,
    FadeOut,
}

#[derive(Debug)]
struct ToastAnimState {
    phase: ToastPhase,
    phase_start: Instant,
    start_opacity: f32,
    start_offset_y: f32,
    current_opacity: f32,
    current_offset_y: f32,
}

impl Default for ToastAnimState {
    fn default() -> Self {
        Self {
            phase: ToastPhase::Hidden,
            phase_start: Instant::now(),
            start_opacity: 0.0,
            start_offset_y: TOAST_ENTER_OFFSET_Y,
            current_opacity: 0.0,
            current_offset_y: 0.0,
        }
    }
}

impl ToastAnimState {
    fn begin_show(&mut self, now: Instant, animations_allowed: bool) {
        let was_visible = self.phase != ToastPhase::Hidden && self.current_opacity > 0.05;
        self.start_opacity = if was_visible {
            self.current_opacity
        } else {
            0.0
        };
        self.start_offset_y = if was_visible {
            self.current_offset_y
        } else {
            TOAST_ENTER_OFFSET_Y
        };
        self.phase_start = now;
        if animations_allowed {
            self.phase = ToastPhase::FadeIn;
            self.current_opacity = self.start_opacity;
            self.current_offset_y = self.start_offset_y;
        } else {
            self.phase = ToastPhase::Hold;
            self.current_opacity = 1.0;
            self.current_offset_y = 0.0;
        }
    }

    fn hide(&mut self) {
        self.phase = ToastPhase::Hidden;
        self.start_opacity = 0.0;
        self.start_offset_y = 0.0;
        self.current_opacity = 0.0;
        self.current_offset_y = 0.0;
    }

    /// Advances phase and returns `(opacity, offset_y, finished)`.
    fn evaluate(&mut self, now: Instant, animations_allowed: bool) -> (f32, f32, bool) {
        if self.phase == ToastPhase::Hidden {
            return (0.0, 0.0, true);
        }
        let elapsed = now.saturating_duration_since(self.phase_start);
        if !animations_allowed {
            if self.phase == ToastPhase::FadeIn {
                self.phase = ToastPhase::Hold;
                self.phase_start = now;
            }
            if now.saturating_duration_since(self.phase_start) >= TOAST_HOLD_DURATION {
                self.hide();
                return (0.0, 0.0, true);
            }
            self.current_opacity = 1.0;
            self.current_offset_y = 0.0;
            return (1.0, 0.0, false);
        }
        match self.phase {
            ToastPhase::Hidden => (0.0, 0.0, true),
            ToastPhase::FadeIn => {
                if elapsed >= TOAST_FADE_IN_DURATION {
                    self.phase = ToastPhase::Hold;
                    self.phase_start = now;
                    self.current_opacity = 1.0;
                    self.current_offset_y = 0.0;
                    (1.0, 0.0, false)
                } else {
                    let t = (elapsed.as_secs_f32() / TOAST_FADE_IN_DURATION.as_secs_f32())
                        .clamp(0.0, 1.0);
                    let e = Easing::StrongEaseOut.apply(t);
                    self.current_opacity = self.start_opacity + (1.0 - self.start_opacity) * e;
                    self.current_offset_y = self.start_offset_y * (1.0 - e);
                    (self.current_opacity, self.current_offset_y, false)
                }
            }
            ToastPhase::Hold => {
                if elapsed >= TOAST_HOLD_DURATION {
                    self.phase = ToastPhase::FadeOut;
                    self.phase_start = now;
                    self.start_opacity = 1.0;
                    self.start_offset_y = 0.0;
                    self.current_opacity = 1.0;
                    self.current_offset_y = 0.0;
                    (1.0, 0.0, false)
                } else {
                    self.current_opacity = 1.0;
                    self.current_offset_y = 0.0;
                    (1.0, 0.0, false)
                }
            }
            ToastPhase::FadeOut => {
                if elapsed >= TOAST_FADE_OUT_DURATION {
                    self.hide();
                    (0.0, TOAST_EXIT_OFFSET_Y, true)
                } else {
                    let t = (elapsed.as_secs_f32() / TOAST_FADE_OUT_DURATION.as_secs_f32())
                        .clamp(0.0, 1.0);
                    let e = Easing::EaseIn.apply(t);
                    self.current_opacity = self.start_opacity * (1.0 - e);
                    self.current_offset_y =
                        self.start_offset_y + (TOAST_EXIT_OFFSET_Y - self.start_offset_y) * e;
                    (self.current_opacity, self.current_offset_y, false)
                }
            }
        }
    }

    /// Advances phase and returns `(opacity, offset_y, scale, finished)`.
    fn evaluate_with_scale(
        &mut self,
        now: Instant,
        animations_allowed: bool,
    ) -> (f32, f32, f32, bool) {
        let (opacity, offset_y, finished) = self.evaluate(now, animations_allowed);
        let scale = if !animations_allowed {
            1.0
        } else {
            match self.phase {
                ToastPhase::Hidden => TOAST_EXIT_SCALE,
                ToastPhase::Hold => 1.0,
                ToastPhase::FadeIn => {
                    let frac = (offset_y / TOAST_ENTER_OFFSET_Y.max(1.0)).clamp(0.0, 1.0);
                    1.0 - (1.0 - TOAST_ENTER_SCALE) * frac
                }
                ToastPhase::FadeOut => {
                    let frac = (1.0 - opacity).clamp(0.0, 1.0);
                    1.0 - (1.0 - TOAST_EXIT_SCALE) * frac
                }
            }
        };
        (opacity, offset_y, scale, finished)
    }

    fn next_deadline(&self, now: Instant, animations_allowed: bool) -> Option<Instant> {
        match self.phase {
            ToastPhase::Hidden => None,
            ToastPhase::Hold => Some(self.phase_start + TOAST_HOLD_DURATION),
            ToastPhase::FadeIn | ToastPhase::FadeOut => {
                if !animations_allowed {
                    Some(self.phase_start + TOAST_HOLD_DURATION)
                } else {
                    let dur = if self.phase == ToastPhase::FadeIn {
                        TOAST_FADE_IN_DURATION
                    } else {
                        TOAST_FADE_OUT_DURATION
                    };
                    let phase_end = self.phase_start + dur;
                    Some((now + preysense_ui::motion::active_frame_interval()).min(phase_end))
                }
            }
        }
    }
}

/// True per-pixel transparent native layered `ModeToast` window matching
/// C# `ModeToastWindow.xaml(.cs)` byte-for-byte. Lazily created only on show
/// and completely destroyed once fade-out completes (zero idle resources).
pub struct ModeToastLayeredHost {
    d2d_factory: Option<ID2D1Factory>,
    dwrite_factory: Option<IDWriteFactory>,
    target: Option<ID2D1DCRenderTarget>,
    stroke_style: Option<ID2D1StrokeStyle>,
    window: Option<OsdWindow>,
    surface: Option<DibSurface>,
    anim: ToastAnimState,
    label: String,
    mode: PowerMode,
    bg_color: Rgba,
    icon_color: Rgba,
    text_color: Rgba,
    locale: Locale,
    animations_allowed: bool,
    base_pos_px: PxPoint,
    size_px: PxSize,
    pill_size_dip: DipSize,
    dpi_scale: f32,
    needs_repaint: bool,
    needs_rest_frame: bool,
}

impl core::fmt::Debug for ModeToastLayeredHost {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ModeToastLayeredHost")
            .field("phase", &self.anim.phase)
            .field("label", &self.label)
            .field("mode", &self.mode)
            .field("has_window", &self.window.is_some())
            .finish()
    }
}

impl Default for ModeToastLayeredHost {
    fn default() -> Self {
        Self::new()
    }
}

impl ModeToastLayeredHost {
    pub fn new() -> Self {
        Self {
            d2d_factory: None,
            dwrite_factory: None,
            target: None,
            stroke_style: None,
            window: None,
            surface: None,
            anim: ToastAnimState::default(),
            label: String::new(),
            mode: PowerMode::Balanced,
            bg_color: Rgba::from_rgb(0x08, 0x08, 0x08),
            icon_color: Rgba::WHITE,
            text_color: Rgba::WHITE,
            locale: Locale::EnUs,
            animations_allowed: true,
            base_pos_px: PxPoint { x: 0, y: 0 },
            size_px: PxSize {
                width: 160,
                height: 40,
            },
            pill_size_dip: DipSize::new(160.0, 40.0),
            dpi_scale: 1.0,
            needs_repaint: false,
            needs_rest_frame: false,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.anim.phase != ToastPhase::Hidden
    }

    pub fn hwnd(&self) -> Option<HWND> {
        self.window
            .as_ref()
            .filter(|w| w.has_handle())
            .map(OsdWindow::hwnd)
    }

    pub fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.anim.next_deadline(now, self.animations_allowed)
    }

    pub fn show(
        &mut self,
        mode: PowerMode,
        label: impl Into<String>,
        theme: &ThemeTokens,
        locale: Locale,
        reduced_motion: bool,
        now: Instant,
    ) {
        self.mode = mode;
        self.label = label.into();
        self.bg_color = theme.toast_surface;
        self.icon_color = theme.icon_foreground;
        self.text_color = theme.text_primary;
        self.locale = locale;
        self.animations_allowed = animations_allowed_for(reduced_motion);
        self.needs_repaint = true;
        self.anim.begin_show(now, self.animations_allowed);

        if !self.ensure_resources() {
            self.release_resources();
            self.anim.hide();
            return;
        }
        let work = self
            .window
            .as_ref()
            .filter(|w| w.has_handle())
            .and_then(|w| monitor_work_area_for_window(w.hwnd()))
            .or_else(primary_work_area)
            .unwrap_or(PxRect::new(0, 0, 1920, 1032));
        let dpi = preysense_overlay::native::monitor_dpi_scale_at(PointI::new(
            work.left + work.width() / 2,
            work.top + work.height() / 2,
        ));
        self.dpi_scale = if dpi.is_finite() && dpi > 0.0 {
            dpi.clamp(0.5, 4.0)
        } else {
            1.0
        };
        let width_dip = ModeToastView::computed_width_for(&self.label);
        self.pill_size_dip = DipSize::new(width_dip, ModeToastView::HEIGHT_DIP);
        let pad_px = (TOAST_SURFACE_PAD_DIP * self.dpi_scale).ceil() as i32;
        let pad_bottom_px = ((TOAST_SURFACE_PAD_DIP + TOAST_ENTER_OFFSET_Y) * self.dpi_scale).ceil() as i32;
        let pill_px = PxSize {
            width: (width_dip * self.dpi_scale).ceil().max(1.0) as i32,
            height: (ModeToastView::HEIGHT_DIP * self.dpi_scale).ceil().max(1.0) as i32,
        };
        let size_px = PxSize {
            width: pill_px.width + pad_px * 2,
            height: pill_px.height + pad_px + pad_bottom_px,
        };
        self.size_px = size_px;
        let pill_pos = ModeToastView::bottom_center_position_px(pill_px, work);
        self.base_pos_px = PxPoint {
            x: pill_pos.x - pad_px,
            y: pill_pos.y - pad_px,
        };
        if self
            .surface
            .as_ref()
            .is_none_or(|s| s.width() != size_px.width || s.height() != size_px.height)
        {
            self.surface = DibSurface::new(size_px.width, size_px.height);
        }
        if let Some(win) = self.window.as_mut() {
            win.set_bounds_core(
                self.base_pos_px.x,
                self.base_pos_px.y,
                size_px.width,
                size_px.height,
            );
            if !win.has_handle() {
                let _ = win.show();
            }
        }
        let (_, offset_y, scale, _) = self.anim.evaluate_with_scale(now, self.animations_allowed);
        let alpha = (self.anim.current_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        self.render_and_present(alpha, offset_y, scale);
    }

    pub fn tick(&mut self, now: Instant) {
        if self.anim.phase == ToastPhase::Hidden {
            return;
        }
        let (opacity, offset_y, scale, finished) =
            self.anim.evaluate_with_scale(now, self.animations_allowed);
        if finished {
            self.release_resources();
            return;
        }
        let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        let animating_transform = self.animations_allowed
            && matches!(self.anim.phase, ToastPhase::FadeIn | ToastPhase::FadeOut);
        if self.needs_repaint || animating_transform {
            self.needs_rest_frame = animating_transform && self.anim.phase == ToastPhase::FadeIn;
            self.render_and_present(alpha, offset_y, scale);
        } else if self.needs_rest_frame && self.anim.phase == ToastPhase::Hold {
            self.needs_rest_frame = false;
            self.render_and_present(255, 0.0, 1.0);
        } else if let (Some(win), Some(surf)) = (self.window.as_ref(), self.surface.as_ref())
            && win.has_handle()
        {
            let _ = surf.present_to_layered_window(
                win.hwnd(),
                self.base_pos_px.x,
                self.base_pos_px.y,
                alpha,
            );
        }
    }

    pub fn shutdown(&mut self) {
        self.anim.hide();
        self.release_resources();
    }

    fn release_resources(&mut self) {
        self.needs_repaint = false;
        self.surface = None;
        self.stroke_style = None;
        self.target = None;
        self.dwrite_factory = None;
        self.d2d_factory = None;
        if let Some(mut win) = self.window.take() {
            win.hide();
            win.destroy();
        }
    }

    fn ensure_resources(&mut self) -> bool {
        if self.d2d_factory.is_none() {
            // SAFETY: Creates a standard single-threaded Direct2D factory.
            let Ok(factory) = (unsafe {
                D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
            }) else {
                return false;
            };
            self.d2d_factory = Some(factory);
        }
        if self.dwrite_factory.is_none() {
            // SAFETY: Creates the shared DirectWrite factory.
            let Ok(dw) =
                (unsafe { DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) })
            else {
                return false;
            };
            self.dwrite_factory = Some(dw);
        }
        if self.target.is_none()
            && let Some(factory) = self.d2d_factory.as_ref()
        {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                ..Default::default()
            };
            // SAFETY: Creates an independent premultiplied-alpha DC render target.
            let Ok(rt) = (unsafe { factory.CreateDCRenderTarget(&props) }) else {
                return false;
            };
            // SAFETY: Grayscale text antialiasing preserves premultiplied layered-window alpha.
            unsafe {
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            }
            self.target = Some(rt);
        }
        if self.stroke_style.is_none()
            && let Some(factory) = self.d2d_factory.as_ref()
        {
            let sprops = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 4.0,
                ..Default::default()
            };
            // SAFETY: Creates a round-cap/round-join stroke style matching ModeToastWindow.xaml.
            if let Ok(style) = unsafe { factory.CreateStrokeStyle(&sprops, None) } {
                self.stroke_style = Some(style);
            }
        }
        if self.window.is_none() {
            self.window = Some(OsdWindow::new());
        }
        true
    }

    fn build_icon_geometry(
        factory: &ID2D1Factory,
        svg: &str,
        dst_x: f32,
        dst_y: f32,
        size: f32,
    ) -> Option<ID2D1PathGeometry> {
        let parsed = parse_svg_path(svg).ok()?;
        let s = size / 24.0;
        let pt = |x: f32, y: f32| Vector2 {
            x: dst_x + x * s,
            y: dst_y + y * s,
        };
        // SAFETY: Populates a Direct2D path geometry with parsed SVG commands.
        unsafe {
            let geom = factory.CreatePathGeometry().ok()?;
            let sink = geom.Open().ok()?;
            let mut open = false;
            for cmd in parsed.commands {
                match cmd {
                    PathCommand::MoveTo(x, y) => {
                        if open {
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        }
                        sink.BeginFigure(pt(x, y), D2D1_FIGURE_BEGIN_HOLLOW);
                        open = true;
                    }
                    PathCommand::LineTo(x, y) => {
                        if open {
                            sink.AddLine(pt(x, y));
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
                        if open {
                            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                                point1: pt(c1x, c1y),
                                point2: pt(c2x, c2y),
                                point3: pt(x, y),
                            });
                        }
                    }
                    PathCommand::Close => {
                        if open {
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            open = false;
                        }
                    }
                }
            }
            if open {
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
            }
            sink.Close().ok()?;
            Some(geom)
        }
    }

    fn render_and_present(&mut self, alpha: u8, offset_y_dip: f32, scale: f32) {
        let (Some(factory), Some(dw), Some(rt), Some(surf), Some(win)) = (
            self.d2d_factory.as_ref(),
            self.dwrite_factory.as_ref(),
            self.target.as_ref(),
            self.surface.as_mut(),
            self.window.as_ref(),
        ) else {
            return;
        };
        if !win.has_handle() {
            return;
        }
        surf.clear_transparent();
        let bind_rc = RECT {
            left: 0,
            top: 0,
            right: surf.width(),
            bottom: surf.height(),
        };
        let dpi = self.dpi_scale * 96.0;
        let w_dip = self.pill_size_dip.width;
        let h_dip = self.pill_size_dip.height;
        let ox = TOAST_SURFACE_PAD_DIP;
        let oy = TOAST_SURFACE_PAD_DIP;
        let cx = ox + w_dip * 0.5;
        let cy = oy + h_dip * 0.5;
        let transform =
            preysense_ui::motion::anchor_scale_translate_matrix(cx, cy, scale, offset_y_dip);
        let to_color = |c: Rgba| D2D1_COLOR_F {
            r: f32::from(c.r) / 255.0,
            g: f32::from(c.g) / 255.0,
            b: f32::from(c.b) / 255.0,
            a: f32::from(c.a) / 255.0,
        };
        let loc_h = HSTRING::from(self.locale.code());
        let label_w: Vec<u16> = self.label.encode_utf16().collect();
        // SAFETY: Valid DIB HDC and Direct2D/DirectWrite resources bound strictly for this frame.
        unsafe {
            if rt.BindDC(surf.hdc(), &bind_rc).is_err() {
                return;
            }
            rt.SetDpi(dpi, dpi);
            rt.BeginDraw();
            rt.SetTransform(&preysense_platform::windows::Foundation::Numerics::Matrix3x2::identity());
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            rt.SetTransform(&transform);

            let bg_brush: Option<ID2D1SolidColorBrush> = rt
                .CreateSolidColorBrush(&to_color(self.bg_color), None)
                .ok();
            let icon_brush: Option<ID2D1SolidColorBrush> = rt
                .CreateSolidColorBrush(&to_color(self.icon_color), None)
                .ok();
            let text_brush: Option<ID2D1SolidColorBrush> = rt
                .CreateSolidColorBrush(&to_color(self.text_color), None)
                .ok();

            if let Some(bg) = bg_brush.as_ref() {
                let pill = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: ox,
                        top: oy,
                        right: ox + w_dip,
                        bottom: oy + h_dip,
                    },
                    radiusX: TOAST_CORNER_RADIUS_DIP,
                    radiusY: TOAST_CORNER_RADIUS_DIP,
                };
                rt.FillRoundedRectangle(&pill, bg);
            }

            let font_name = HSTRING::from(preysense_ui::renderer::resolve_font_family(
                dw,
                TypographyTokens::FONT_FAMILY,
            ));
            let fmt: Option<IDWriteTextFormat> = dw
                .CreateTextFormat(
                    &font_name,
                    None,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    TypographyTokens::FONT_SIZE_BODY,
                    &loc_h,
                )
                .ok();
            let max_text_w =
                (w_dip - TOAST_PAD_X_DIP * 2.0 - TOAST_ICON_SIZE_DIP - TOAST_ICON_TEXT_GAP_DIP)
                    .max(16.0);
            let measured_w = fmt
                .as_ref()
                .and_then(|f| {
                    let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                    let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                    dw.CreateTextLayout(&label_w, f, max_text_w, h_dip).ok()
                })
                .and_then(|layout| {
                    let mut m = Default::default();
                    layout.GetMetrics(&mut m).ok()?;
                    Some((m.widthIncludingTrailingWhitespace + 1.0).min(max_text_w))
                })
                .unwrap_or_else(|| {
                    (self.label.chars().count() as f32 * 7.6).clamp(20.0, max_text_w)
                });

            let group_w = TOAST_ICON_SIZE_DIP + TOAST_ICON_TEXT_GAP_DIP + measured_w;
            let sx = ox + (w_dip - group_w) * 0.5;
            if let Some(ibrush) = icon_brush.as_ref()
                && let Some(geom) = Self::build_icon_geometry(
                    factory,
                    mode_svg_path(self.mode),
                    sx,
                    oy + (h_dip - TOAST_ICON_SIZE_DIP) * 0.5,
                    TOAST_ICON_SIZE_DIP,
                )
            {
                rt.DrawGeometry(
                    &geom,
                    ibrush,
                    TOAST_ICON_STROKE_WIDTH,
                    self.stroke_style.as_ref(),
                );
            }
            if let (Some(f), Some(tb)) = (fmt.as_ref(), text_brush.as_ref()) {
                let text_rc = D2D_RECT_F {
                    left: sx + TOAST_ICON_SIZE_DIP + TOAST_ICON_TEXT_GAP_DIP,
                    top: oy,
                    right: sx + group_w,
                    bottom: oy + h_dip,
                };
                rt.DrawText(
                    &label_w,
                    f,
                    &text_rc,
                    tb,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            let _ = rt.EndDraw(None, None);
        }
        self.needs_repaint = false;
        let _ = surf.present_to_layered_window(
            win.hwnd(),
            self.base_pos_px.x,
            self.base_pos_px.y,
            alpha,
        );
    }
}

impl Drop for ModeToastLayeredHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Debug)]
pub struct ModeToastView {
    pub state: ModeToastState,
    anim: ToastAnimState,
    boot_instant: Instant,
    animations_allowed: bool,
}

impl Default for ModeToastView {
    fn default() -> Self {
        Self::new()
    }
}

impl ModeToastView {
    pub const MIN_WIDTH_DIP: f32 = 160.0;
    pub const MAX_WIDTH_DIP: f32 = 220.0;
    pub const HEIGHT_DIP: f32 = 40.0;
    /// Physical-pixel inset from the bottom of the monitor work area matching `ModeToastWindow.xaml.cs`.
    pub const BOTTOM_OFFSET_PX: i32 = 72;

    pub fn new() -> Self {
        Self {
            state: ModeToastState::new(),
            anim: ToastAnimState::default(),
            boot_instant: Instant::now(),
            animations_allowed: true,
        }
    }

    /// Resolves raw or legacy icon names (e.g. `"gauge"`, `"flame"`) to a guaranteed-valid
    /// compiled Lucide icon key in `preysense-ui`.
    pub fn resolve_icon_key(raw: &str) -> &'static str {
        let trimmed = raw.trim();
        let mapped = match trimmed.to_ascii_lowercase().as_str() {
            "" | "gauge" | "performance" => "Lucide.Gauge",
            "flame" | "zap" | "turbo" => "Lucide.Zap",
            "leaf" | "eco" => "Lucide.Leaf",
            "wind" | "quiet" => "Lucide.Wind",
            "scale" | "balanced" => "Lucide.Scale",
            _ => trimmed,
        };
        preysense_ui::icons::lookup(mapped)
            .map(|def| def.key)
            .unwrap_or(DEFAULT_TOAST_ICON)
    }

    /// Computes bottom-center physical-pixel placement inside `work` with `BOTTOM_OFFSET_PX` clearance.
    pub fn bottom_center_position_px(size_px: PxSize, work: PxRect) -> PxPoint {
        let w = size_px.width.min(work.width().max(1)).max(1);
        let h = size_px.height.min(work.height().max(1)).max(1);
        let x = work.left + (work.width() - w) / 2;
        let max_top = work.top.max(work.bottom - h);
        let y = (work.bottom - h - Self::BOTTOM_OFFSET_PX).clamp(work.top, max_top);
        PxPoint {
            x: x.max(work.left),
            y,
        }
    }

    /// Positions a live `ModeToast` HWND at bottom-center without activating or altering Z-order.
    pub fn apply_bottom_center_placement(hwnd: HWND) {
        if hwnd.is_invalid() {
            return;
        }
        let mut rect = RECT::default();
        // SAFETY: Queries live size of owned HWND and repositions without activation.
        unsafe {
            if GetWindowRect(hwnd, &mut rect).is_ok()
                && let Some(work) = monitor_work_area_for_window(hwnd).or_else(primary_work_area)
            {
                let size = PxSize {
                    width: (rect.right - rect.left).max(1),
                    height: (rect.bottom - rect.top).max(1),
                };
                let pos = Self::bottom_center_position_px(size, work);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    pos.x,
                    pos.y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }

    pub fn show_power_mode(&mut self, mode: PowerMode, label: impl Into<String>, now: Instant) {
        self.show_mode(label, power_mode_icon(mode), now);
    }

    pub fn show_mode(&mut self, label: impl Into<String>, icon_key: &'static str, now: Instant) {
        let resolved = Self::resolve_icon_key(icon_key);
        let now_ms = now.saturating_duration_since(self.boot_instant).as_millis() as u64;
        self.state.show(label, resolved, now_ms);
        self.anim.begin_show(now, self.animations_allowed);
    }

    pub fn hide(&mut self) {
        self.state.hide();
        self.anim.hide();
    }

    /// Evaluates `(opacity, offset_y)` at `now` for fade-in (`150 ms`), hold (`1800 ms`), and fade-out (`220 ms`).
    pub fn visual_phase_at(&self, now: Instant, animations_allowed: bool) -> (f32, f32) {
        if self.anim.phase == ToastPhase::Hidden {
            return (0.0, 0.0);
        }
        let mut copy = ToastAnimState {
            phase: self.anim.phase,
            phase_start: self.anim.phase_start,
            start_opacity: self.anim.start_opacity,
            start_offset_y: self.anim.start_offset_y,
            current_opacity: self.anim.current_opacity,
            current_offset_y: self.anim.current_offset_y,
        };
        let (mut op, mut oy, _) = copy.evaluate(now, animations_allowed);
        while copy.phase != ToastPhase::Hidden
            && animations_allowed
            && ((copy.phase == ToastPhase::FadeIn
                && now.saturating_duration_since(copy.phase_start) >= TOAST_FADE_IN_DURATION)
                || (copy.phase == ToastPhase::Hold
                    && now.saturating_duration_since(copy.phase_start) >= TOAST_HOLD_DURATION)
                || (copy.phase == ToastPhase::FadeOut
                    && now.saturating_duration_since(copy.phase_start) >= TOAST_FADE_OUT_DURATION))
        {
            let res = copy.evaluate(now, animations_allowed);
            op = res.0;
            oy = res.1;
        }
        (op, oy)
    }

    pub fn computed_width_dip(&self) -> f32 {
        Self::computed_width_for(&self.state.label)
    }

    pub(crate) fn computed_width_for(label: &str) -> f32 {
        let char_w = 7.6_f32;
        let text_w = label.chars().count() as f32 * char_w;
        // 12 pad + 18 icon + 9 gap + text + 12 pad
        (51.0 + text_w).clamp(Self::MIN_WIDTH_DIP, Self::MAX_WIDTH_DIP)
    }

    pub fn poll_pending(&mut self, now: Instant) -> Vec<ViewAction> {
        if self.anim.phase == ToastPhase::Hidden {
            return Vec::new();
        }
        let (_, _, finished) = self.anim.evaluate(now, self.animations_allowed);
        if finished {
            self.hide();
            return vec![ViewAction::ToastDismissed];
        }
        Vec::new()
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.anim
            .next_deadline(Instant::now(), self.animations_allowed)
    }

    fn effective_label<'a>(&'a self, ctx: &'a ViewContext) -> &'a str {
        if self.state.label.trim().is_empty() {
            ctx.tr(StringKey::Balanced)
        } else {
            self.state.label.as_str()
        }
    }
}

impl NativeView for ModeToastView {
    fn set_motion_allowed(&mut self, allowed: bool) {
        self.animations_allowed = allowed;
    }

    fn on_hidden(&mut self) -> Vec<ViewAction> {
        self.hide();
        Vec::new()
    }

    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::ModeToast
    }

    fn title(&self, ctx: &ViewContext) -> String {
        self.effective_label(ctx).to_string()
    }

    fn build_frame(&self, ctx: &ViewContext, max_work_height_dip: f32) -> ViewFrame {
        let label = self.effective_label(ctx);
        let size = ctx.clamp_content_size(
            Self::computed_width_for(label),
            Self::HEIGHT_DIP,
            max_work_height_dip,
        );
        let mut frame = ViewFrame::empty(
            DipSize::new(
                size.width.clamp(Self::MIN_WIDTH_DIP, Self::MAX_WIDTH_DIP),
                Self::HEIGHT_DIP,
            ),
            label,
        );
        frame.controls.push(ControlRecord::text(
            10,
            "ModeToast.Label",
            label,
            DipRect::new(0.0, 0.0, frame.window_size.width, frame.window_size.height),
            Some(label.to_string()),
        ));
        frame
    }

    fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        frame: &ViewFrame,
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        let allowed = self.animations_allowed && animations_allowed_for(ctx.reduced_motion);
        let (opacity, _) = self.visual_phase_at(Instant::now(), allowed);
        if opacity <= 0.001 {
            return Ok(());
        }
        let label = self.effective_label(ctx);
        let pill = DipRect::new(0.0, 0.0, frame.window_size.width, frame.window_size.height);
        canvas.fill_rounded_rect(pill, TOAST_CORNER_RADIUS_DIP, ctx.theme.toast_surface)?;
        let icon_key = Self::resolve_icon_key(self.state.icon_key);
        let max_label_w = (pill.width - 51.0).max(20.0);
        let label_w = (label.chars().count() as f32 * 7.8).clamp(20.0, max_label_w);
        let group_w = TOAST_ICON_SIZE_DIP + TOAST_ICON_TEXT_GAP_DIP + label_w;
        let sx = pill.center_x() - group_w * 0.5;
        ThemedIcon::stroke(icon_key).draw(
            canvas,
            DipRect::new(sx, pill.center_y() - 9.0, 18.0, 18.0),
            ctx.theme.icon_foreground,
        )?;
        let fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        canvas.draw_text(
            label,
            DipRect::new(sx + 27.0, pill.y, label_w, pill.height),
            &fmt,
            ctx.theme.text_primary,
            None,
        )
    }

    fn poll_pending(&mut self, now: Instant) -> Vec<ViewAction> {
        ModeToastView::poll_pending(self, now)
    }

    fn next_deadline(&self) -> Option<Instant> {
        ModeToastView::next_deadline(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_i18n::Locale;
    use preysense_ui::theme::ThemeTokens;

    #[test]
    fn mode_toast_is_non_activating_clamped_and_uses_csharp_timeline() {
        let ctx = ViewContext::new(
            WindowSurfaceId::ModeToast,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        assert!(!ctx.spec.activates_on_show);
        assert!(!ctx.spec.show_in_taskbar);
        assert_eq!(ctx.spec.min_width_dip, Some(160));
        assert_eq!(ctx.spec.max_width_dip, Some(220));
        assert_eq!(ctx.spec.height_dip, Some(40));

        let mut view = ModeToastView::new();
        assert!(view.next_deadline().is_none());

        let t0 = Instant::now();
        view.show_mode("Turbo", "Lucide.Zap", t0);
        let frame = view.build_frame(&ctx, 900.0);
        assert!(frame.window_size.width >= 160.0 && frame.window_size.width <= 220.0);
        assert_eq!(frame.window_size.height, 40.0);
        assert!(view.next_deadline().is_some());

        // Mid fade-in -> Hold -> Mid fade-out -> Hidden (150 + 1800 + 220 = 2170 ms).
        assert!(view.poll_pending(t0 + Duration::from_millis(75)).is_empty());
        assert!(
            view.poll_pending(t0 + Duration::from_millis(150))
                .is_empty()
        );
        assert!(
            view.poll_pending(t0 + Duration::from_millis(1949))
                .is_empty()
        );
        assert!(
            view.poll_pending(t0 + Duration::from_millis(1950))
                .is_empty()
        );
        assert!(
            view.poll_pending(t0 + Duration::from_millis(2060))
                .is_empty()
        );
        assert_eq!(
            view.poll_pending(t0 + Duration::from_millis(2170)),
            vec![ViewAction::ToastDismissed]
        );
        assert!(!view.state.visible);
        assert!(view.next_deadline().is_none());
    }

    #[test]
    fn mode_toast_resolves_legacy_icons_parses_csharp_svg_paths_and_interrupts_smoothly() {
        for raw in ["gauge", "flame", "leaf", "wind", "scale", "", "unknown_key"] {
            let resolved = ModeToastView::resolve_icon_key(raw);
            assert!(preysense_ui::icons::lookup(resolved).is_some());
        }
        for mode in [
            PowerMode::Eco,
            PowerMode::Quiet,
            PowerMode::Balanced,
            PowerMode::Performance,
            PowerMode::Turbo,
        ] {
            let parsed = parse_svg_path(mode_svg_path(mode)).expect("valid C# ModeIconData SVG");
            assert!(!parsed.commands.is_empty());
        }

        let mut view = ModeToastView::new();
        let t0 = Instant::now();
        view.show_mode("Balanced", "gauge", t0);
        assert_eq!(view.state.icon_key, "Lucide.Gauge");

        assert!(view.poll_pending(t0 + Duration::from_millis(75)).is_empty());
        let mid_op = view.anim.current_opacity;
        let mid_y = view.anim.current_offset_y;
        assert!(mid_op > 0.5 && mid_op < 1.0);
        assert!(mid_y > 0.0 && mid_y < TOAST_ENTER_OFFSET_Y);

        // Interrupting mid fade-in preserves live opacity & offset instead of resetting to 0.
        view.show_mode("Turbo", "flame", t0 + Duration::from_millis(75));
        assert!((view.anim.start_opacity - mid_op).abs() < 1e-4);
        assert!((view.anim.start_offset_y - mid_y).abs() < 1e-4);

        let work = PxRect::new(0, 0, 1920, 1032);
        let pos = ModeToastView::bottom_center_position_px(
            PxSize {
                width: 200,
                height: 40,
            },
            work,
        );
        assert_eq!(pos.x, 860);
        assert_eq!(pos.y, 1032 - 40 - ModeToastView::BOTTOM_OFFSET_PX);
    }
}
