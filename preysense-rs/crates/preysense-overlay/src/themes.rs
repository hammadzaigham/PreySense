//! All 12 overlay appearance presets reusing `preysense_config::themes`.
//!
//! Guarantees:
//! - `MatchApplication` is the default; unknown names/numbers fall back to it.
//! - `Dark` resolves to true black (`#000000`).
//! - `Minimal` sets only the effective panel background opacity to 0 while
//!   preserving the user's saved `background_opacity_percent`.
//! - Every theme provides distinct CPU (cyan-family) and GPU (violet-family)
//!   graph colors matching `preysense-config::themes`.

use preysense_config::schema::OverlayPreferences;
use preysense_config::themes as config_themes;
use preysense_config::themes::ApplicationPalette;
use preysense_contracts::{ApplicationTheme, OverlayTheme};
use preysense_platform::windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

/// Minimum background alpha enforced while Ctrl+Shift+Alt drag mode is active.
pub const DRAG_MIN_ALPHA: u8 = 110;

/// Top specular edge glow for shaded overlay panels (`Color.FromArgb(8, 255, 255, 255)`).
pub const OVERLAY_TOP_GLOW_COLOR: RgbaColor = RgbaColor::new(255, 255, 255, 8);

/// Bottom shade for shaded overlay panels (`Color.FromArgb(20, 0, 0, 0)`).
pub const OVERLAY_BOTTOM_GLOW_COLOR: RgbaColor = RgbaColor::new(0, 0, 0, 20);

/// All 12 supported overlay appearance presets in canonical order.
pub const ALL_OVERLAY_THEMES: [OverlayTheme; 12] = [
    OverlayTheme::MatchApplication,
    OverlayTheme::Dark,
    OverlayTheme::Light,
    OverlayTheme::Grey,
    OverlayTheme::Predator,
    OverlayTheme::Cyberpunk,
    OverlayTheme::Terminal,
    OverlayTheme::Nord,
    OverlayTheme::Mocha,
    OverlayTheme::Amber,
    OverlayTheme::Ice,
    OverlayTheme::Minimal,
];

/// Straight-alpha RGBA color in sRGB 8-bit channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RgbaColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl RgbaColor {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self {
            r: self.r,
            g: self.g,
            b: self.b,
            a,
        }
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        let (r, g, b) = config_themes::parse_rgb_hex(hex)?;
        Some(Self::rgb(r, g, b))
    }

    pub fn to_argb_u32(self) -> u32 {
        (u32::from(self.a) << 24)
            | (u32::from(self.r) << 16)
            | (u32::from(self.g) << 8)
            | u32::from(self.b)
    }

    /// Converts to `D2D1_COLOR_F` (straight normalized 0.0..=1.0 channels; Direct2D
    /// premultiplies internally when rendering to a `D2D1_ALPHA_MODE_PREMULTIPLIED` target).
    pub fn to_d2d_color_f(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: f32::from(self.r) / 255.0,
            g: f32::from(self.g) / 255.0,
            b: f32::from(self.b) / 255.0,
            a: f32::from(self.a) / 255.0,
        }
    }
}

/// Resolves an overlay theme name case-insensitively. Unknown or compound strings
/// fall back to `OverlayTheme::MatchApplication`.
pub fn resolve_overlay_theme(name: &str) -> OverlayTheme {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.contains(',') {
        return OverlayTheme::MatchApplication;
    }
    if let Ok(numeric) = trimmed.parse::<i64>() {
        return resolve_overlay_theme_numeric(numeric);
    }
    if trimmed.eq_ignore_ascii_case("matchapplication") {
        OverlayTheme::MatchApplication
    } else if trimmed.eq_ignore_ascii_case("dark") {
        OverlayTheme::Dark
    } else if trimmed.eq_ignore_ascii_case("light") {
        OverlayTheme::Light
    } else if trimmed.eq_ignore_ascii_case("grey") {
        OverlayTheme::Grey
    } else if trimmed.eq_ignore_ascii_case("predator") {
        OverlayTheme::Predator
    } else if trimmed.eq_ignore_ascii_case("cyberpunk") {
        OverlayTheme::Cyberpunk
    } else if trimmed.eq_ignore_ascii_case("terminal") {
        OverlayTheme::Terminal
    } else if trimmed.eq_ignore_ascii_case("nord") {
        OverlayTheme::Nord
    } else if trimmed.eq_ignore_ascii_case("mocha") {
        OverlayTheme::Mocha
    } else if trimmed.eq_ignore_ascii_case("amber") {
        OverlayTheme::Amber
    } else if trimmed.eq_ignore_ascii_case("ice") {
        OverlayTheme::Ice
    } else if trimmed.eq_ignore_ascii_case("minimal") {
        OverlayTheme::Minimal
    } else {
        OverlayTheme::MatchApplication
    }
}

/// Resolves an overlay theme from its legacy numeric enum index; out-of-range
/// values fall back to `OverlayTheme::MatchApplication`.
pub const fn resolve_overlay_theme_numeric(value: i64) -> OverlayTheme {
    match value {
        0 => OverlayTheme::MatchApplication,
        1 => OverlayTheme::Dark,
        2 => OverlayTheme::Light,
        3 => OverlayTheme::Grey,
        4 => OverlayTheme::Predator,
        5 => OverlayTheme::Cyberpunk,
        6 => OverlayTheme::Terminal,
        7 => OverlayTheme::Nord,
        8 => OverlayTheme::Mocha,
        9 => OverlayTheme::Amber,
        10 => OverlayTheme::Ice,
        11 => OverlayTheme::Minimal,
        _ => OverlayTheme::MatchApplication,
    }
}

/// Effective panel background opacity percent. `Minimal` makes only the panel
/// background transparent without mutating the user's saved opacity.
pub fn effective_background_alpha_percent(theme: OverlayTheme, saved_percent: u32) -> u32 {
    if theme == OverlayTheme::Minimal {
        0
    } else {
        saved_percent.min(100)
    }
}

/// Applies an overlay theme preset without modifying metrics, layout, enabled state,
/// FPS toggle, or saved background opacity.
pub fn apply_overlay_theme(prefs: &mut OverlayPreferences, theme: OverlayTheme) {
    prefs.theme = theme;
    match theme {
        OverlayTheme::Dark => {
            prefs.background_color_hex = "#000000".to_owned();
            prefs.cpu_text_color_hex = "#F5F5F7".to_owned();
            prefs.gpu_text_color_hex = "#F5F5F7".to_owned();
        }
        OverlayTheme::Light => {
            prefs.background_color_hex = "#F5F5F7".to_owned();
            prefs.cpu_text_color_hex = "#17191C".to_owned();
            prefs.gpu_text_color_hex = "#17191C".to_owned();
        }
        OverlayTheme::Grey => {
            prefs.background_color_hex = "#161616".to_owned();
            prefs.cpu_text_color_hex = "#F5F5F7".to_owned();
            prefs.gpu_text_color_hex = "#F5F5F7".to_owned();
        }
        _ => {}
    }
}

/// Resolved graph stroke colors for an overlay theme.
pub fn overlay_graph_colors(
    theme: OverlayTheme,
    app_theme: ApplicationTheme,
    custom_app_palette: Option<&ApplicationPalette>,
) -> (RgbaColor, RgbaColor) {
    if let Some(palette) = config_themes::overlay_palette(theme, app_theme, custom_app_palette)
        && let (Some(cpu), Some(gpu)) = (
            RgbaColor::from_hex(&palette.cpu_graph),
            RgbaColor::from_hex(&palette.gpu_graph),
        )
    {
        return (cpu, gpu);
    }
    if theme == OverlayTheme::Light {
        (
            RgbaColor::rgb(0x00, 0x6C, 0x80),
            RgbaColor::rgb(0x69, 0x41, 0xB5),
        )
    } else {
        (
            RgbaColor::rgb(0x00, 0xAE, 0xC7),
            RgbaColor::rgb(0xA7, 0x8B, 0xFA),
        )
    }
}

/// Fully resolved rendering colors and style flags derived from `OverlayPreferences`
/// and the active application theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedOverlayAppearance {
    pub theme: OverlayTheme,
    pub bg_alpha: u8,
    pub text_alpha: u8,
    pub background: RgbaColor,
    pub drag_background: RgbaColor,
    pub text: RgbaColor,
    pub outline: RgbaColor,
    pub cpu_graph: RgbaColor,
    pub gpu_graph: RgbaColor,
    pub outline_text: bool,
    pub corner_radius_px: u32,
    pub show_background_shading: bool,
}

impl ResolvedOverlayAppearance {
    pub fn resolve(
        prefs: &OverlayPreferences,
        app_theme: ApplicationTheme,
        custom_app_palette: Option<&ApplicationPalette>,
    ) -> Self {
        let effective_bg_pct =
            effective_background_alpha_percent(prefs.theme, prefs.background_opacity_percent);
        let bg_alpha = (f64::from(effective_bg_pct) * 2.55)
            .round()
            .clamp(0.0, 255.0) as u8;
        let text_alpha = (f64::from(prefs.text_opacity_percent.min(100)) * 2.55)
            .round()
            .clamp(0.0, 255.0) as u8;
        let corner_radius_px = prefs.corner_radius_pixels.min(16);
        let show_background_shading =
            prefs.theme != OverlayTheme::Minimal && prefs.show_background_shading;

        let palette = config_themes::overlay_palette(prefs.theme, app_theme, custom_app_palette);
        let has_palette = palette.is_some();

        let fallback_bg = RgbaColor::from_hex(&prefs.background_color_hex)
            .unwrap_or(RgbaColor::rgb(0x00, 0x00, 0x00));
        let fallback_text = RgbaColor::from_hex(&prefs.cpu_text_color_hex)
            .unwrap_or(RgbaColor::rgb(0xF5, 0xF5, 0xF7));

        let (base_bg, base_text, base_outline, base_cpu_graph, base_gpu_graph) =
            if let Some(pal) = palette {
                (
                    RgbaColor::from_hex(&pal.background).unwrap_or(fallback_bg),
                    RgbaColor::from_hex(&pal.text).unwrap_or(fallback_text),
                    RgbaColor::from_hex(&pal.outline).unwrap_or(RgbaColor::rgb(0, 0, 0)),
                    RgbaColor::from_hex(&pal.cpu_graph).unwrap_or(RgbaColor::rgb(0x00, 0xAE, 0xC7)),
                    RgbaColor::from_hex(&pal.gpu_graph).unwrap_or(RgbaColor::rgb(0xA7, 0x8B, 0xFA)),
                )
            } else {
                let (cpu, gpu) = overlay_graph_colors(prefs.theme, app_theme, custom_app_palette);
                (
                    fallback_bg,
                    fallback_text,
                    RgbaColor::rgb(0, 0, 0),
                    cpu,
                    gpu,
                )
            };

        Self {
            theme: prefs.theme,
            bg_alpha,
            text_alpha,
            background: base_bg.with_alpha(bg_alpha),
            drag_background: base_bg.with_alpha(DRAG_MIN_ALPHA),
            text: base_text.with_alpha(text_alpha),
            outline: base_outline.with_alpha(text_alpha),
            cpu_graph: base_cpu_graph.with_alpha(text_alpha),
            gpu_graph: base_gpu_graph.with_alpha(text_alpha),
            outline_text: has_palette && bg_alpha < 210,
            corner_radius_px,
            show_background_shading,
        }
    }

    pub const fn panel_fill(&self, drag_mode_active: bool) -> RgbaColor {
        if drag_mode_active && self.bg_alpha < DRAG_MIN_ALPHA {
            self.drag_background
        } else {
            self.background
        }
    }
}
