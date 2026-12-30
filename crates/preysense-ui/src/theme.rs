//! Complete semantic theme token set, typography/radii/spacing constants,
//! all 14 built-in themes + `CustomTheme`, WCAG contrast helpers, and live
//! power-reading formatting matching `DESIGN.md`, `Colors.xaml`, and `ThemeManager.cs`.

use crate::dpi::Thickness;
use preysense_contracts::domain::ApplicationTheme;

/// 8-bit sRGBA color value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const TRANSPARENT: Self = Self::from_rgba(0, 0, 0, 0);
    pub const BLACK: Self = Self::from_rgb(0, 0, 0);
    pub const WHITE: Self = Self::from_rgb(255, 255, 255);

    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn from_rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// Parses `#RRGGBB` or `#AARRGGBB`.
    pub fn from_hex(hex: &str) -> Option<Self> {
        let s = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
        if !s.is_ascii() {
            return None;
        }
        match s.len() {
            6 => {
                let r = u8::from_str_radix(&s[0..2], 16).ok()?;
                let g = u8::from_str_radix(&s[2..4], 16).ok()?;
                let b = u8::from_str_radix(&s[4..6], 16).ok()?;
                Some(Self::from_rgb(r, g, b))
            }
            8 => {
                let a = u8::from_str_radix(&s[0..2], 16).ok()?;
                let r = u8::from_str_radix(&s[2..4], 16).ok()?;
                let g = u8::from_str_radix(&s[4..6], 16).ok()?;
                let b = u8::from_str_radix(&s[6..8], 16).ok()?;
                Some(Self::from_rgba(r, g, b, a))
            }
            _ => None,
        }
    }

    /// Validates `#RRGGBB` strictly (matching `ThemePalettes.IsRgb`).
    pub fn is_valid_rgb_hex(hex: &str) -> bool {
        let bytes = hex.as_bytes();
        bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(|b| b.is_ascii_hexdigit())
    }

    pub fn to_rgb_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// Win32 `COLORREF` (`0x00BBGGRR`).
    pub const fn to_colorref(self) -> u32 {
        (self.r as u32) | ((self.g as u32) << 8) | ((self.b as u32) << 16)
    }

    /// Linearly mixes RGB channels of two opaque colors (matching `ThemeManager.Mix`).
    pub fn mix(self, other: Self, amount: f64) -> Self {
        let t = amount.clamp(0.0, 1.0);
        let blend = |x: u8, y: u8| -> u8 { (x as f64 + (y as f64 - x as f64) * t).round() as u8 };
        Self::from_rgb(
            blend(self.r, other.r),
            blend(self.g, other.g),
            blend(self.b, other.b),
        )
    }

    /// Interpolates RGBA matching `Motion.cs`: preserves visible hue when an endpoint has `a == 0`.
    pub fn lerp_transition(from: Self, to: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let f = if from.a == 0 { to.with_alpha(0) } else { from };
        let dst = if to.a == 0 { f.with_alpha(0) } else { to };
        let ch = |a: u8, b: u8| -> u8 {
            (a as f32 + (b as f32 - a as f32) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Self::from_rgba(
            ch(f.r, dst.r),
            ch(f.g, dst.g),
            ch(f.b, dst.b),
            ch(f.a, dst.a),
        )
    }

    /// WCAG 2.1 relative luminance (0.0 black .. 1.0 white).
    pub fn relative_luminance(self) -> f64 {
        static LUT: std::sync::OnceLock<[f64; 256]> = std::sync::OnceLock::new();
        let lut = LUT.get_or_init(|| {
            core::array::from_fn(|i| {
                let v = i as f64 / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            })
        });
        0.2126 * lut[usize::from(self.r)]
            + 0.7152 * lut[usize::from(self.g)]
            + 0.0722 * lut[usize::from(self.b)]
    }

    /// WCAG 2.1 contrast ratio between two colors (1.0 .. 21.0).
    pub fn contrast_ratio(self, other: Self) -> f64 {
        let a = self.relative_luminance();
        let b = other.relative_luminance();
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Returns true if contrast ratio meets WCAG AA for normal text (>= 4.5:1).
    pub fn meets_wcag_aa(self, other: Self) -> bool {
        self.contrast_ratio(other) >= 4.5
    }

    /// Returns `(r, g, b, a)` normalized to `[0.0, 1.0]` for Direct2D `D2D1_COLOR_F`.
    pub fn to_f32_rgba(self) -> (f32, f32, f32, f32) {
        (
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
            self.a as f32 / 255.0,
        )
    }

    /// Converts HSV (`hue` in `[0, 360)`, `sat` in `[0, 1]`, `val` in `[0, 1]`) to RGB.
    pub fn from_hsv(hue: f64, saturation: f64, value: f64) -> Self {
        let h = ((hue % 360.0) + 360.0) % 360.0;
        let s = saturation.clamp(0.0, 1.0);
        let v = value.clamp(0.0, 1.0);
        let hi = (h / 60.0).floor() as i32 % 6;
        let f = h / 60.0 - (h / 60.0).floor();
        let vb = (v * 255.0).round().clamp(0.0, 255.0) as u8;
        let p = (v * 255.0 * (1.0 - s)).round().clamp(0.0, 255.0) as u8;
        let q = (v * 255.0 * (1.0 - f * s)).round().clamp(0.0, 255.0) as u8;
        let t = (v * 255.0 * (1.0 - (1.0 - f) * s))
            .round()
            .clamp(0.0, 255.0) as u8;
        match hi {
            0 => Self::from_rgb(vb, t, p),
            1 => Self::from_rgb(q, vb, p),
            2 => Self::from_rgb(p, vb, t),
            3 => Self::from_rgb(p, q, vb),
            4 => Self::from_rgb(t, p, vb),
            _ => Self::from_rgb(vb, p, q),
        }
    }

    /// Converts RGB to `(hue_deg, saturation, value)`.
    pub fn to_hsv(self) -> (f64, f64, f64) {
        let r = self.r as f64 / 255.0;
        let g = self.g as f64 / 255.0;
        let b = self.b as f64 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        let mut hue = 0.0;
        if delta > 1e-5 {
            if (max - r).abs() < 1e-12 {
                hue = 60.0 * (((g - b) / delta) % 6.0);
            } else if (max - g).abs() < 1e-12 {
                hue = 60.0 * (((b - r) / delta) + 2.0);
            } else {
                hue = 60.0 * (((r - g) / delta) + 4.0);
            }
            if hue < 0.0 {
                hue += 360.0;
            }
        }
        let sat = if max == 0.0 { 0.0 } else { delta / max };
        (hue, sat, max)
    }
}

/// Editable 7-color custom application theme seed (`General.CustomTheme`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomThemePalette {
    pub background: String,
    pub surface: String,
    pub control: String,
    pub text: String,
    pub secondary: String,
    pub border: String,
    pub accent: String,
}

impl CustomThemePalette {
    pub fn is_valid(&self) -> bool {
        [
            &self.background,
            &self.surface,
            &self.control,
            &self.text,
            &self.secondary,
            &self.border,
            &self.accent,
        ]
        .into_iter()
        .all(|s| Rgba::is_valid_rgb_hex(s))
    }

    /// Mirrors `ThemePalettes.IsReadable`: every `(surface, text)` pair must satisfy WCAG AA 4.5:1.
    pub fn is_readable(&self) -> bool {
        if !self.is_valid() {
            return false;
        }
        let surfaces = [
            Rgba::from_hex(&self.background),
            Rgba::from_hex(&self.surface),
            Rgba::from_hex(&self.control),
        ];
        let texts = [Rgba::from_hex(&self.text), Rgba::from_hex(&self.secondary)];
        for s in surfaces.into_iter().flatten() {
            for t in texts.into_iter().flatten() {
                if !s.meets_wcag_aa(t) {
                    return false;
                }
            }
        }
        true
    }
}

/// Shared typography scale from `DESIGN.md` and `Typography.xaml`.
#[derive(Debug, Clone, Copy)]
pub struct TypographyTokens;

impl TypographyTokens {
    pub const FONT_FAMILY: &'static str = "Segoe UI Variable Text";
    pub const FALLBACK_FONT_FAMILY: &'static str = "Segoe UI";
    pub const DISPLAY_FONT_FAMILY: &'static str = "Segoe UI Variable Display";
    pub const FONT_SIZE_TITLE: f32 = 14.0;
    pub const FONT_SIZE_SECTION: f32 = 13.0;
    pub const FONT_SIZE_BODY: f32 = 13.0;
    pub const FONT_SIZE_CONTROL: f32 = 12.0;
    pub const FONT_SIZE_TILE: f32 = 12.0;
    pub const FONT_SIZE_CAPTION: f32 = 11.5;
    pub const FONT_SIZE_GAME_TITLE: f32 = 16.0;
    pub const FONT_SIZE_CHART_LABEL: f32 = 10.5;
}

/// Shared corner radii (DIPs).
#[derive(Debug, Clone, Copy)]
pub struct RadiiTokens;

impl RadiiTokens {
    pub const CARD: f32 = 8.0;
    pub const CONTROL: f32 = 6.0;
    pub const SWITCH: f32 = 13.0;
    pub const SWITCH_TRACK: f32 = 12.0;
    pub const UNDERLINE: f32 = 1.5;
    pub const CHECKBOX: f32 = 4.0;
    pub const POPUP: f32 = 8.0;
    pub const TOOLTIP: f32 = 6.0;
    pub const PORTRAIT_CARD: f32 = 10.0;
    pub const TELEMETRY_PILL: f32 = 5.0;
    pub const SCROLLBAR_THUMB: f32 = 2.0;
    pub const SLIDER_RAIL: f32 = 2.5;
}

/// Shared spacing and control metric tokens (DIPs) matching `DESIGN.md` and `Spacing.xaml`.
#[derive(Debug, Clone, Copy)]
pub struct SpacingTokens;

impl SpacingTokens {
    pub const WINDOW_CONTENT_MARGIN: Thickness = Thickness::new(14.0, 8.0, 14.0, 12.0);
    pub const WINDOW_CONTENT_ABOVE_FOOTER_MARGIN: Thickness = Thickness::new(14.0, 8.0, 14.0, 0.0);
    pub const WINDOW_FOOTER_MARGIN: Thickness = Thickness::new(14.0, 10.0, 14.0, 14.0);
    pub const MAIN_SECTION_MARGIN: f32 = 10.0;
    pub const STANDARD_ROW_MARGIN_V: f32 = 6.0;
    pub const CONTROL_GAP: f32 = 6.0;
    pub const FOOTER_ACTION_GAP: f32 = 8.0;
    pub const SEGMENTED_TAB_GAP: f32 = 6.0;
    pub const CARD_PADDING: f32 = 12.0;
    pub const FOOTER_PADDING: f32 = 8.0;
    pub const DASHBOARD_NAV_PADDING: Thickness = Thickness::xy(12.0, 8.0);
    pub const DASHBOARD_NAV_GAP: f32 = 6.0;

    pub const STANDARD_ACTION_HEIGHT: f32 = 34.0;
    pub const DASHBOARD_NAV_HEIGHT: f32 = 36.0;
    pub const COMPACT_SELECTION_HEIGHT: f32 = 38.0;
    pub const MODE_TILE_HEIGHT: f32 = 66.0;
    pub const DROPDOWN_HEIGHT: f32 = 30.0;
    pub const TITLE_BAR_HEIGHT: f32 = 32.0;
    pub const CLOSE_BUTTON_WIDTH: f32 = 36.0;

    pub const SWITCH_WIDTH: f32 = 44.0;
    pub const SWITCH_HEIGHT: f32 = 24.0;
    pub const SWITCH_THUMB: f32 = 18.0;
    pub const SWITCH_CLEARANCE: f32 = 3.0;
    pub const SWITCH_TRAVEL: f32 = 20.0;

    pub const CHECKBOX_SIZE: f32 = 18.0;
    pub const SLIDER_RAIL_HEIGHT: f32 = 5.0;
    pub const SLIDER_THUMB_SIZE: f32 = 18.0;
    pub const SLIDER_HIT_TARGET: f32 = 30.0;

    pub const UNDERLINE_WIDTH: f32 = 22.0;
    pub const UNDERLINE_HEIGHT: f32 = 3.0;
    pub const LABELED_SWITCH_UNDERLINE_WIDTH: f32 = 20.0;
    pub const LABELED_SWITCH_UNDERLINE_HEIGHT: f32 = 2.0;
    pub const LIGHTING_DEVICE_TAB_GAP: f32 = 6.0;

    pub const PORTRAIT_CARD_WIDTH: f32 = 165.0;
    pub const PORTRAIT_CARD_HEIGHT: f32 = 248.0;
    pub const GAME_GRID_GAP: f32 = 12.0;
    pub const GAMES_WINDOW_WIDTH: f32 = 920.0;
    pub const LAUNCHER_WINDOW_WIDTH: f32 = 560.0;
    pub const GAME_CONFIG_WIDTH: f32 = 600.0;
    pub const GAME_TUNING_WIDTH: f32 = 500.0;
    pub const COLOR_WHEEL_SIZE: f32 = 164.0;
    pub const MODAL_MIN_WIDTH: f32 = 380.0;
    pub const MODAL_MAX_WIDTH: f32 = 560.0;
}

/// Complete canonical ordering of the 14 built-in themes (excluding `Custom`).
pub const BUILTIN_THEMES: [ApplicationTheme; 14] = [
    ApplicationTheme::Dark,
    ApplicationTheme::Light,
    ApplicationTheme::Glass,
    ApplicationTheme::Charcoal,
    ApplicationTheme::Graphite,
    ApplicationTheme::Midnight,
    ApplicationTheme::Predator,
    ApplicationTheme::Nord,
    ApplicationTheme::Mocha,
    ApplicationTheme::Dusk,
    ApplicationTheme::Obsidian,
    ApplicationTheme::Ember,
    ApplicationTheme::Forest,
    ApplicationTheme::Paper,
];

/// Full semantic palette used across every window and control in `preysense-ui`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeTokens {
    pub theme: ApplicationTheme,
    pub is_light: bool,
    pub is_glass_active: bool,

    // Surfaces
    pub window_shell_bg: Rgba,
    pub window_host_bg: Rgba,
    pub card_bg: Rgba,
    pub elevated_card_bg: Rgba,
    pub toast_surface: Rgba,

    // Text and icons
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub icon_foreground: Rgba,
    pub placeholder_text: Rgba,
    pub text_on_accent: Rgba,

    // Interaction
    pub accent: Rgba,
    pub accent_subtle: Rgba,
    pub accent_muted: Rgba,
    pub control_focused_border: Rgba,
    pub control_active: Rgba,
    pub control_selected: Rgba,
    pub control_selected_border: Rgba,
    pub button_main: Rgba,
    pub button_second: Rgba,
    pub button_hover: Rgba,
    pub disabled_control: Rgba,

    // Sliders & controls
    pub control_track: Rgba,
    pub control_track_fill: Rgba,
    pub control_thumb: Rgba,
    pub control_thumb_hover: Rgba,
    pub control_thumb_pressed: Rgba,
    pub control_thumb_border: Rgba,

    // Boundaries & inputs
    pub separator: Rgba,
    pub border_main: Rgba,
    pub border_subtle: Rgba,
    pub input_bg: Rgba,
    pub input_focus_bg: Rgba,
    pub surface_overlay_light: Rgba,

    // Popups
    pub popup_bg: Rgba,
    pub popup_border: Rgba,
    pub popup_item_hover: Rgba,
    pub popup_item_selected: Rgba,

    // Feedback
    pub success: Rgba,
    pub success_surface: Rgba,
    pub success_text: Rgba,
    pub warning: Rgba,
    pub warning_border: Rgba,
    pub warning_surface: Rgba,
    pub warning_surface_subtle: Rgba,
    pub warning_text: Rgba,
    pub danger: Rgba,
    pub danger_pressed: Rgba,

    // Charts & performance modes (preserved verbatim from Colors.xaml / Themes/*.xaml)
    pub chart_cpu: Rgba,
    pub chart_gpu: Rgba,
    pub mode_eco: Rgba,
    pub mode_quiet: Rgba,
    pub mode_balanced: Rgba,
    pub mode_performance: Rgba,
    pub mode_turbo: Rgba,
    pub mode_custom: Rgba,
}

#[derive(Clone, Copy)]
struct ThemeSeed {
    background: Rgba,
    surface: Rgba,
    control: Rgba,
    text: Rgba,
    secondary: Rgba,
    border: Rgba,
    accent: Rgba,
    chart_cpu: Rgba,
    chart_gpu: Rgba,
}

const fn rgb(v: u32) -> Rgba {
    Rgba::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

const fn argb(v: u32) -> Rgba {
    Rgba::from_rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, (v >> 24) as u8)
}

fn builtin_seed(theme: ApplicationTheme) -> ThemeSeed {
    match theme {
        ApplicationTheme::Light => ThemeSeed {
            background: rgb(0xF3F4F6),
            surface: rgb(0xFFFFFF),
            control: rgb(0xF3F4F6),
            text: rgb(0x111418),
            secondary: rgb(0x4D5562),
            border: rgb(0xE2E6ED),
            accent: rgb(0x007A8C),
            chart_cpu: rgb(0x006C80),
            chart_gpu: rgb(0x6941B5),
        },
        ApplicationTheme::Charcoal => ThemeSeed {
            background: rgb(0x0C0D10),
            surface: rgb(0x14161B),
            control: rgb(0x1B1E25),
            text: rgb(0xF2F4F8),
            secondary: rgb(0xA2AAB8),
            border: rgb(0x2A2E38),
            accent: rgb(0x00AEC7),
            chart_cpu: rgb(0x00AEC7),
            chart_gpu: rgb(0xA78BFA),
        },
        ApplicationTheme::Graphite => ThemeSeed {
            background: rgb(0x181818),
            surface: rgb(0x232323),
            control: rgb(0x2E2E2E),
            text: rgb(0xF6F5F1),
            secondary: rgb(0xC2BFB8),
            border: rgb(0x53514F),
            accent: rgb(0xC8DFC3),
            chart_cpu: rgb(0x90D2CF),
            chart_gpu: rgb(0xCAB5E0),
        },
        ApplicationTheme::Midnight => ThemeSeed {
            background: rgb(0x0B1120),
            surface: rgb(0x111B2E),
            control: rgb(0x1B2941),
            text: rgb(0xEDF3FF),
            secondary: rgb(0xB3C4E2),
            border: rgb(0x3C5276),
            accent: rgb(0x88B6FF),
            chart_cpu: rgb(0x7DD3FC),
            chart_gpu: rgb(0xBEA7F7),
        },
        ApplicationTheme::Predator => ThemeSeed {
            background: rgb(0x100F1B),
            surface: rgb(0x19172A),
            control: rgb(0x25223B),
            text: rgb(0xF3EDFF),
            secondary: rgb(0xC4BAE0),
            border: rgb(0x534A72),
            accent: rgb(0x68E4E5),
            chart_cpu: rgb(0x68E4E5),
            chart_gpu: rgb(0xC4A5FF),
        },
        ApplicationTheme::Nord => ThemeSeed {
            background: rgb(0x252B36),
            surface: rgb(0x2E3440),
            control: rgb(0x3B4252),
            text: rgb(0xECEFF4),
            secondary: rgb(0xC6D0E0),
            border: rgb(0x63738C),
            accent: rgb(0x88C0D0),
            chart_cpu: rgb(0x88C0D0),
            chart_gpu: rgb(0xBBA5DD),
        },
        ApplicationTheme::Mocha => ThemeSeed {
            background: rgb(0x181825),
            surface: rgb(0x1E1E2E),
            control: rgb(0x313244),
            text: rgb(0xCDD6F4),
            secondary: rgb(0xBAC2DE),
            border: rgb(0x585B70),
            accent: rgb(0xF5C2B8),
            chart_cpu: rgb(0x94E2D5),
            chart_gpu: rgb(0xCBA6F7),
        },
        ApplicationTheme::Dusk => ThemeSeed {
            background: rgb(0x19131F),
            surface: rgb(0x251C2E),
            control: rgb(0x34273F),
            text: rgb(0xFAF3FC),
            secondary: rgb(0xD0BCD7),
            border: rgb(0x54405F),
            accent: rgb(0xF49BB6),
            chart_cpu: rgb(0xF49BB6),
            chart_gpu: rgb(0x81D8CF),
        },
        ApplicationTheme::Obsidian => ThemeSeed {
            background: rgb(0x0F1014),
            surface: rgb(0x171920),
            control: rgb(0x222530),
            text: rgb(0xF0F2F7),
            secondary: rgb(0xA9B1C2),
            border: rgb(0x343948),
            accent: rgb(0xA78BFA),
            chart_cpu: rgb(0xA78BFA),
            chart_gpu: rgb(0x38BDF8),
        },
        ApplicationTheme::Ember => ThemeSeed {
            background: rgb(0x171110),
            surface: rgb(0x221917),
            control: rgb(0x2F2320),
            text: rgb(0xFAF1EE),
            secondary: rgb(0xCEB9B2),
            border: rgb(0x4E3A34),
            accent: rgb(0xF97316),
            chart_cpu: rgb(0xFB923C),
            chart_gpu: rgb(0xF472B6),
        },
        ApplicationTheme::Forest => ThemeSeed {
            background: rgb(0x0F1713),
            surface: rgb(0x16221C),
            control: rgb(0x203028),
            text: rgb(0xEEF7F2),
            secondary: rgb(0xB2C9BC),
            border: rgb(0x354D40),
            accent: rgb(0x34D399),
            chart_cpu: rgb(0x34D399),
            chart_gpu: rgb(0x60A5FA),
        },
        ApplicationTheme::Paper => ThemeSeed {
            background: rgb(0xF6F3EC),
            surface: rgb(0xFFFDF9),
            control: rgb(0xEDE8DD),
            text: rgb(0x1C1B18),
            secondary: rgb(0x59554C),
            border: rgb(0xD6CFC0),
            accent: rgb(0x2F6F5E),
            chart_cpu: rgb(0x2F6F5E),
            chart_gpu: rgb(0x7C3AED),
        },
        ApplicationTheme::Glass => ThemeSeed {
            background: rgb(0x202024),
            surface: rgb(0x2A2A2F),
            control: rgb(0x33333A),
            text: rgb(0xF2F2F7),
            secondary: rgb(0x98989F),
            border: rgb(0x46464F),
            accent: rgb(0xC8C8D0),
            chart_cpu: rgb(0xDFDFE6),
            chart_gpu: rgb(0x98989F),
        },
        _ => ThemeSeed {
            background: rgb(0x000000),
            surface: rgb(0x080808),
            control: rgb(0x181818),
            text: rgb(0xF2F4F8),
            secondary: rgb(0xA2AAB8),
            border: rgb(0x2A2A2A),
            accent: rgb(0x00AEC7),
            chart_cpu: rgb(0x00AEC7),
            chart_gpu: rgb(0xA78BFA),
        },
    }
}

impl Default for ThemeTokens {
    fn default() -> Self {
        Self::resolve(ApplicationTheme::default(), None, None, false)
    }
}

impl ThemeTokens {
    /// Resolves a complete semantic token set for any theme, including `Custom`
    /// (falling back to `Graphite` if unreadable) and `Glass` (falling back to Dark
    /// solid surfaces when `glass_supported` is `false`).
    pub fn resolve(
        theme: ApplicationTheme,
        custom: Option<&CustomThemePalette>,
        glass_accent_override: Option<Rgba>,
        glass_supported: bool,
    ) -> Self {
        Self::resolve_with_backdrop(
            theme,
            custom,
            glass_accent_override,
            glass_supported,
            crate::window::BackdropMode::GlassAcrylic,
        )
    }

    /// Resolves semantic tokens tuned for the active DWM backdrop mode following
    /// Desktop Acrylic (`DWMSBT_TRANSIENTWINDOW`) guidelines.
    pub fn resolve_with_backdrop(
        theme: ApplicationTheme,
        custom: Option<&CustomThemePalette>,
        glass_accent_override: Option<Rgba>,
        glass_supported: bool,
        backdrop: crate::window::BackdropMode,
    ) -> Self {
        let glass = theme == ApplicationTheme::Glass
            && glass_supported
            && backdrop != crate::window::BackdropMode::Solid;
        let base_seed = if theme == ApplicationTheme::Custom {
            if let Some(c) = custom.filter(|p| {
                Rgba::from_hex(&p.background).is_some()
                    && Rgba::from_hex(&p.surface).is_some()
                    && Rgba::from_hex(&p.control).is_some()
                    && Rgba::from_hex(&p.text).is_some()
                    && Rgba::from_hex(&p.secondary).is_some()
                    && Rgba::from_hex(&p.border).is_some()
                    && Rgba::from_hex(&p.accent).is_some()
            }) {
                ThemeSeed {
                    background: Rgba::from_hex(&c.background).unwrap(),
                    surface: Rgba::from_hex(&c.surface).unwrap(),
                    control: Rgba::from_hex(&c.control).unwrap(),
                    text: Rgba::from_hex(&c.text).unwrap(),
                    secondary: Rgba::from_hex(&c.secondary).unwrap(),
                    border: Rgba::from_hex(&c.border).unwrap(),
                    accent: Rgba::from_hex(&c.accent).unwrap(),
                    chart_cpu: rgb(0x00AEC7),
                    chart_gpu: rgb(0xA78BFA),
                }
            } else {
                builtin_seed(ApplicationTheme::Graphite)
            }
        } else {
            builtin_seed(theme)
        };

        let is_light = matches!(theme, ApplicationTheme::Light | ApplicationTheme::Paper)
            || (theme == ApplicationTheme::Custom
                && base_seed.background.relative_luminance() > 0.179);

        let accent = if glass {
            glass_accent_override.unwrap_or(rgb(0xC8C8D0))
        } else {
            base_seed.accent
        };

        let on_accent = if theme == ApplicationTheme::Glass && glass_accent_override.is_none() {
            rgb(0x141418)
        } else if theme == ApplicationTheme::Light {
            Rgba::WHITE
        } else if theme == ApplicationTheme::Dark || theme == ApplicationTheme::Glass {
            rgb(0x061317)
        } else if accent.relative_luminance() > 0.179 {
            Rgba::BLACK
        } else {
            Rgba::WHITE
        };

        let (
            window_shell_bg,
            card_bg,
            elevated_card_bg,
            button_main,
            button_second,
            button_hover,
            border_main,
            border_subtle,
            text_primary,
            text_secondary,
            text_muted,
            icon_foreground,
            placeholder_text,
            control_track,
            disabled_control,
            control_thumb,
            control_thumb_hover,
            control_thumb_border,
            control_selected,
            toast_surface,
            popup_bg,
            popup_border,
            surface_overlay_light,
            separator,
            input_focus_bg,
        ) = if glass {
            // Apple Liquid Glass / Desktop Acrylic (`TintColor #141418`,
            // `TintLuminosityOpacity 0.55`, subtle hairlines without specular rim).
            (
                argb(0x8C141418),
                argb(0x15FFFFFF),
                argb(0x1CFFFFFF),
                argb(0x12FFFFFF),
                argb(0x28FFFFFF),
                argb(0x1CFFFFFF),
                argb(0x1CFFFFFF),
                argb(0x12FFFFFF),
                rgb(0xF2F2F7),
                rgb(0xC2C2CA),
                rgb(0xA8A8B0),
                rgb(0xF2F2F7),
                rgb(0xA8A8B0),
                argb(0x1CFFFFFF),
                argb(0x0DFFFFFF),
                rgb(0xF2F2F7),
                Rgba::WHITE,
                argb(0x33000000),
                if glass_accent_override.is_none() {
                    argb(0x38FFFFFF)
                } else {
                    accent.with_alpha(0x42)
                },
                argb(0xCC141418),
                argb(0x80424247),
                argb(0x30FFFFFF),
                argb(0x15FFFFFF),
                argb(0x14FFFFFF),
                argb(0x22FFFFFF),
            )
        } else if theme == ApplicationTheme::Glass && !glass_supported {
            // Fallback matching Taskbar Mod `FallbackColor #202024`.
            (
                rgb(0x202024),
                rgb(0x2A2A2F),
                rgb(0x33333A),
                rgb(0x33333A),
                rgb(0x46464F),
                rgb(0x3D3D46),
                rgb(0x46464F),
                rgb(0x33333A),
                rgb(0xF2F2F7),
                rgb(0xC2C2CA),
                rgb(0xA8A8B0),
                rgb(0xF2F2F7),
                rgb(0xA8A8B0),
                rgb(0x33333A),
                rgb(0x26262C),
                rgb(0xF2F2F7),
                Rgba::WHITE,
                rgb(0x141418),
                accent.with_alpha(0x3D),
                rgb(0x202024),
                rgb(0x3C3C44),
                rgb(0x5A5A66),
                argb(0x15FFFFFF),
                rgb(0x33333A),
                rgb(0x33333A),
            )
        } else if theme == ApplicationTheme::Dark {
            (
                rgb(0x000000),
                rgb(0x080808),
                rgb(0x101010),
                rgb(0x181818),
                rgb(0x2A2A2A),
                rgb(0x222222),
                rgb(0x2A2A2A),
                rgb(0x1A1A1A),
                rgb(0xF2F4F8),
                rgb(0xA2AAB8),
                rgb(0x8E96A4),
                rgb(0xE8ECF2),
                rgb(0x7D8594),
                rgb(0x181818),
                rgb(0x141414),
                rgb(0xE8ECF2),
                Rgba::WHITE,
                Rgba::BLACK,
                rgb(0x142C33),
                rgb(0x080808),
                rgb(0x1C1C20),
                rgb(0x36363E),
                argb(0x18FFFFFF),
                rgb(0x1A1A1A),
                rgb(0x181818),
            )
        } else if theme == ApplicationTheme::Light {
            (
                rgb(0xF3F4F6),
                rgb(0xFFFFFF),
                rgb(0xE8EBEF),
                rgb(0xE3E6EB),
                rgb(0xC9CED6),
                rgb(0xD7DBE1),
                rgb(0xE2E6ED),
                rgb(0xE2E6ED),
                rgb(0x111418),
                rgb(0x4D5562),
                rgb(0x636C7A),
                rgb(0x1F242D),
                rgb(0x636C7A),
                rgb(0xDDE1E8),
                rgb(0xD5DAE2),
                Rgba::WHITE,
                rgb(0xF8FAFC),
                rgb(0x566274),
                rgb(0xE4F6FA),
                argb(0xF4FFFFFF),
                Rgba::WHITE,
                rgb(0xE2E6ED),
                argb(0x14000000),
                rgb(0xE2E6ED),
                rgb(0xE3E6EB),
            )
        } else {
            let s = base_seed;
            let hover = s.control.mix(s.text, 0.10);
            let selected = s.control.mix(s.accent, 0.18);
            let border_sec = s.surface.mix(s.border, 0.65);
            (
                s.background,
                s.surface,
                s.control,
                s.control,
                s.surface.mix(s.control, 0.4),
                hover,
                s.border,
                border_sec,
                s.text,
                s.secondary,
                s.secondary,
                s.text,
                s.secondary,
                s.control.mix(s.border, 0.35),
                s.surface.mix(s.border, 0.45),
                s.secondary,
                s.text,
                s.background,
                selected,
                s.surface,
                if is_light {
                    Rgba::WHITE
                } else {
                    s.control.mix(s.text, 0.06)
                },
                s.border,
                if is_light {
                    argb(0x14000000)
                } else {
                    argb(0x18FFFFFF)
                },
                border_sec,
                hover,
            )
        };

        let (success_surface, success_text, warning_surface, warning_surface_subtle, warning_text) =
            if is_light {
                (
                    rgb(0xEAF8EF),
                    rgb(0x176B38),
                    rgb(0xFFF4E8),
                    rgb(0xFFF8EF),
                    rgb(0x8A4500),
                )
            } else {
                (
                    rgb(0x142618),
                    rgb(0x82E0AA),
                    rgb(0x2A1810),
                    rgb(0x251A10),
                    rgb(0xF5B041),
                )
            };

        Self {
            theme,
            is_light,
            is_glass_active: glass,
            window_shell_bg,
            window_host_bg: if glass {
                Rgba::TRANSPARENT
            } else {
                window_shell_bg
            },
            card_bg,
            elevated_card_bg,
            toast_surface,
            text_primary,
            text_secondary,
            text_muted,
            icon_foreground,
            placeholder_text,
            text_on_accent: on_accent,
            accent,
            accent_subtle: accent.with_alpha(0x24),
            accent_muted: accent.with_alpha(0x8C),
            control_focused_border: accent,
            control_active: accent,
            control_selected,
            control_selected_border: accent.with_alpha(0x8C),
            button_main,
            button_second,
            button_hover,
            disabled_control,
            control_track,
            control_track_fill: accent,
            control_thumb,
            control_thumb_hover,
            control_thumb_pressed: accent,
            control_thumb_border,
            separator,
            border_main,
            border_subtle,
            input_bg: button_main,
            input_focus_bg,
            surface_overlay_light,
            popup_bg,
            popup_border: Rgba::lerp_transition(popup_border, text_primary, 0.14),
            popup_item_hover: if glass {
                argb(0x24FFFFFF)
            } else if is_light {
                button_hover
            } else {
                popup_bg.mix(text_primary, 0.09)
            },
            popup_item_selected: if glass {
                argb(0x14FFFFFF)
            } else {
                control_selected
            },
            success: rgb(0x2ECC71),
            success_surface,
            success_text,
            warning: rgb(0xE67E22),
            warning_border: rgb(0xD35400),
            warning_surface,
            warning_surface_subtle,
            warning_text,
            danger: rgb(0xE81123),
            danger_pressed: rgb(0xB21422),
            chart_cpu: base_seed.chart_cpu,
            chart_gpu: base_seed.chart_gpu,
            mode_eco: rgb(0x10FF10),
            mode_quiet: rgb(0xA0FF90),
            mode_balanced: rgb(0x00AEC7),
            mode_performance: rgb(0x2E09D0),
            mode_turbo: rgb(0xC700FF),
            mode_custom: rgb(0xFF8000),
        }
    }
}

/// Formats a live power reading in watts with exactly one fractional digit
/// (`0.0 W`, `45.3 W`, `-12.5 W`), or an em dash (`—`) when unavailable.
pub fn format_live_power_watts(watts: Option<f64>, decimal_separator: char) -> String {
    match watts {
        Some(w) if w.is_finite() => {
            let rounded = if (w * 10.0).round() == 0.0 { 0.0 } else { w };
            let formatted = format!("{rounded:.1} W");
            if decimal_separator == '.' {
                formatted
            } else {
                let mut sep_buf = [0u8; 4];
                let sep = decimal_separator.encode_utf8(&mut sep_buf);
                formatted.replacen('.', sep, 1)
            }
        }
        _ => "—".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_theme_is_graphite_with_expected_hex() {
        let t = ThemeTokens::default();
        assert_eq!(t.theme, ApplicationTheme::Graphite);
        assert_eq!(t.window_shell_bg, Rgba::from_hex("#181818").unwrap());
        assert_eq!(t.card_bg, Rgba::from_hex("#232323").unwrap());
        assert_eq!(t.accent, Rgba::from_hex("#C8DFC3").unwrap());
        assert!(!t.is_light);
    }

    #[test]
    fn all_14_builtin_themes_meet_wcag_aa_for_primary_and_secondary_text() {
        for theme in BUILTIN_THEMES {
            let t = ThemeTokens::resolve(theme, None, None, false);
            assert!(
                t.text_primary.meets_wcag_aa(t.window_shell_bg),
                "{theme:?} primary text vs window bg contrast = {:.2}",
                t.text_primary.contrast_ratio(t.window_shell_bg)
            );
            assert!(
                t.text_primary.meets_wcag_aa(t.card_bg),
                "{theme:?} primary text vs card bg contrast = {:.2}",
                t.text_primary.contrast_ratio(t.card_bg)
            );
            assert!(
                t.text_secondary.meets_wcag_aa(t.card_bg),
                "{theme:?} secondary text vs card bg contrast = {:.2}",
                t.text_secondary.contrast_ratio(t.card_bg)
            );
            assert!(
                t.text_primary.meets_wcag_aa(t.popup_bg),
                "{theme:?} primary text vs popup bg contrast = {:.2}",
                t.text_primary.contrast_ratio(t.popup_bg)
            );
            assert_ne!(
                t.popup_bg, t.button_main,
                "{theme:?} popup_bg should elevate above button_main"
            );
            assert_ne!(
                t.popup_item_hover, t.popup_bg,
                "{theme:?} popup_item_hover must be distinct from popup_bg"
            );
        }
        let glass_active = ThemeTokens::resolve(ApplicationTheme::Glass, None, None, true);
        assert_ne!(glass_active.popup_bg, glass_active.button_main);
        assert_ne!(glass_active.popup_item_hover, glass_active.popup_bg);
        assert_ne!(glass_active.popup_item_hover, glass_active.popup_item_selected);
    }

    #[test]
    fn glass_falls_back_to_solid_dark_when_unsupported() {
        let unsupported = ThemeTokens::resolve(ApplicationTheme::Glass, None, None, false);
        assert!(!unsupported.is_glass_active);
        assert_eq!(unsupported.window_shell_bg.a, 255);
        assert_eq!(unsupported.window_host_bg.a, 255);

        let supported = ThemeTokens::resolve(ApplicationTheme::Glass, None, None, true);
        assert!(supported.is_glass_active);
        assert_eq!(supported.window_host_bg, Rgba::TRANSPARENT);
        assert!(supported.window_shell_bg.a < 255);
    }

    #[test]
    fn glass_acrylic_tokens_and_popup_contrast_are_valid() {
        use crate::window::{BackdropMode, backdrop_clear_color};

        let acrylic = ThemeTokens::resolve_with_backdrop(
            ApplicationTheme::Glass,
            None,
            None,
            true,
            BackdropMode::GlassAcrylic,
        );
        assert!(acrylic.is_glass_active);
        assert!(acrylic.window_shell_bg.a < 255);
        assert_eq!(
            backdrop_clear_color(BackdropMode::GlassAcrylic, &acrylic, true),
            acrylic.window_shell_bg
        );
        assert_eq!(
            backdrop_clear_color(BackdropMode::GlassAcrylic, &acrylic, false),
            acrylic.window_shell_bg.with_alpha(255)
        );
        assert!(
            acrylic
                .text_primary
                .meets_wcag_aa(acrylic.popup_bg.with_alpha(255))
        );
    }

    #[test]
    fn custom_theme_accepts_valid_low_contrast_palette_and_falls_back_on_invalid_hex() {
        let low_contrast = CustomThemePalette {
            background: "#111111".into(),
            surface: "#121212".into(),
            control: "#131313".into(),
            text: "#1A1A1A".into(),
            secondary: "#1B1B1B".into(),
            border: "#222222".into(),
            accent: "#00AEC7".into(),
        };
        assert!(!low_contrast.is_readable());
        let resolved =
            ThemeTokens::resolve(ApplicationTheme::Custom, Some(&low_contrast), None, false);
        assert_eq!(resolved.window_shell_bg, Rgba::from_hex("#111111").unwrap());
        assert_eq!(resolved.accent, Rgba::from_hex("#00AEC7").unwrap());

        let invalid = CustomThemePalette {
            text: "bad".into(),
            ..low_contrast
        };
        let fallback =
            ThemeTokens::resolve(ApplicationTheme::Custom, Some(&invalid), None, false);
        assert_eq!(fallback.window_shell_bg, Rgba::from_hex("#181818").unwrap());
        assert_eq!(fallback.accent, Rgba::from_hex("#C8DFC3").unwrap());
    }

    #[test]
    fn hsv_rgb_round_trip() {
        let c = Rgba::from_rgb(0x00, 0xAE, 0xC7);
        let (h, s, v) = c.to_hsv();
        let back = Rgba::from_hsv(h, s, v);
        assert!((back.r as i32 - c.r as i32).abs() <= 1);
        assert!((back.g as i32 - c.g as i32).abs() <= 1);
        assert!((back.b as i32 - c.b as i32).abs() <= 1);
    }

    #[test]
    fn lerp_transition_preserves_hue_at_transparent_endpoint() {
        let accent = Rgba::from_rgb(0x00, 0xAE, 0xC7);
        let mid = Rgba::lerp_transition(Rgba::TRANSPARENT, accent, 0.5);
        assert_eq!(mid.r, accent.r);
        assert_eq!(mid.g, accent.g);
        assert_eq!(mid.b, accent.b);
        assert!((mid.a as i32 - 128).abs() <= 1);
    }

    #[test]
    fn power_formatting_uses_single_decimal_or_em_dash() {
        assert_eq!(format_live_power_watts(Some(0.0), '.'), "0.0 W");
        assert_eq!(format_live_power_watts(Some(-0.01), '.'), "0.0 W");
        assert_eq!(format_live_power_watts(Some(45.34), '.'), "45.3 W");
        assert_eq!(format_live_power_watts(Some(-12.5), ','), "-12,5 W");
        assert_eq!(format_live_power_watts(None, '.'), "—");
        assert_eq!(format_live_power_watts(Some(f64::NAN), '.'), "—");
    }

    #[test]
    fn from_hex_rejects_non_ascii_without_panicking() {
        assert_eq!(Rgba::from_hex("#aéaéé"), None);
        assert_eq!(Rgba::from_hex("éééé"), None);
    }
}
