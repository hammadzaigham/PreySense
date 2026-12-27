//! All 14 built-in application themes, `CustomTheme` validation with WCAG AA
//! contrast checks, overlay palettes, chart colors, and PredatorSense mode colors.
//!
//! Mirrors `PreySense.Core/Configuration/ThemePalettes.cs`, `Colors.xaml`, and `Themes/*.xaml`.

use preysense_contracts::{ApplicationTheme, OverlayTheme};
use serde::{Deserialize, Serialize};

/// Canonical default built-in application theme for fresh configs and resets.
pub const DEFAULT_APPLICATION_THEME: ApplicationTheme = ApplicationTheme::Graphite;

/// Default custom accent color used when `General.CustomAccentColor` is unset or invalid.
pub const DEFAULT_ACCENT_HEX: &str = "#00AEC7";

/// All 14 built-in application themes (excluding `Custom`).
pub const BUILTIN_APPLICATION_THEMES: [ApplicationTheme; 14] = [
    ApplicationTheme::Dark,
    ApplicationTheme::Light,
    ApplicationTheme::Glass,
    ApplicationTheme::Charcoal,
    ApplicationTheme::Graphite,
    ApplicationTheme::Midnight,
    ApplicationTheme::Predator,
    ApplicationTheme::Nord,
    ApplicationTheme::Mocha,
    ApplicationTheme::OledBlack,
    ApplicationTheme::Obsidian,
    ApplicationTheme::Ember,
    ApplicationTheme::Forest,
    ApplicationTheme::Paper,
];

/// PredatorSense firmware operating-mode default colors (`Colors.xaml` / `ModeKeyLighting.cs`).
pub const MODE_COLOR_ECO: &str = "#10FF10";
pub const MODE_COLOR_QUIET: &str = "#A0FF90";
pub const MODE_COLOR_BALANCED: &str = "#00AEC7";
pub const MODE_COLOR_PERFORMANCE: &str = "#2E09D0";
pub const MODE_COLOR_TURBO: &str = "#C700FF";

/// Editable 7-token application palette persisted under `General.CustomTheme`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ApplicationPalette {
    pub background: String,
    pub surface: String,
    pub control: String,
    pub text: String,
    pub secondary: String,
    pub border: String,
    pub accent: String,
}

impl ApplicationPalette {
    pub fn from_static(
        background: &'static str,
        surface: &'static str,
        control: &'static str,
        text: &'static str,
        secondary: &'static str,
        border: &'static str,
        accent: &'static str,
    ) -> Self {
        Self {
            background: background.to_owned(),
            surface: surface.to_owned(),
            control: control.to_owned(),
            text: text.to_owned(),
            secondary: secondary.to_owned(),
            border: border.to_owned(),
            accent: accent.to_owned(),
        }
    }

    /// Returns `true` when all seven tokens are valid `#RRGGBB` hex colors.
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
        .all(|s| is_rgb_hex(s))
    }

    /// Returns `true` when valid and every surface/text pair meets WCAG AA 4.5:1 contrast.
    pub fn is_readable(&self) -> bool {
        is_readable(self)
    }
}

/// Seven-token overlay HUD color palette.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct OverlayPalette {
    pub background: String,
    pub text: String,
    pub label: String,
    pub accent: String,
    pub cpu_graph: String,
    pub gpu_graph: String,
    pub outline: String,
}

impl OverlayPalette {
    fn from_static(
        background: &'static str,
        text: &'static str,
        label: &'static str,
        accent: &'static str,
        cpu_graph: &'static str,
        gpu_graph: &'static str,
        outline: &'static str,
    ) -> Self {
        Self {
            background: background.to_owned(),
            text: text.to_owned(),
            label: label.to_owned(),
            accent: accent.to_owned(),
            cpu_graph: cpu_graph.to_owned(),
            gpu_graph: gpu_graph.to_owned(),
            outline: outline.to_owned(),
        }
    }

    pub fn is_valid(&self) -> bool {
        [
            &self.background,
            &self.text,
            &self.label,
            &self.accent,
            &self.cpu_graph,
            &self.gpu_graph,
            &self.outline,
        ]
        .into_iter()
        .all(|s| is_rgb_hex(s))
    }
}

/// Paired CPU/GPU chart colors matching `Themes/*.xaml` and `ThemePalettes.MatchApplication`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeChartColors {
    pub cpu: &'static str,
    pub gpu: &'static str,
}

/// Returns `true` for themes that request DWM desktop acrylic/backdrop translucency.
pub const fn uses_dwm_backdrop(theme: ApplicationTheme) -> bool {
    matches!(theme, ApplicationTheme::Glass)
}

/// Returns `true` for light-background built-in themes.
pub const fn is_light_theme(theme: ApplicationTheme) -> bool {
    matches!(theme, ApplicationTheme::Light | ApplicationTheme::Paper)
}

/// Resolves the 7-token palette for any built-in or `Custom` application theme.
/// Invalid or unreadable `Custom` palettes safely fall back to `Graphite`.
pub fn application_palette(
    theme: ApplicationTheme,
    custom: Option<&ApplicationPalette>,
) -> ApplicationPalette {
    match theme {
        ApplicationTheme::Light => ApplicationPalette::from_static(
            "#F3F4F6", "#FFFFFF", "#F3F4F6", "#111418", "#4D5562", "#E2E6ED", "#007A8C",
        ),
        ApplicationTheme::Charcoal => ApplicationPalette::from_static(
            "#0C0D10", "#14161B", "#1B1E25", "#F2F4F8", "#A2AAB8", "#2A2E38", "#00AEC7",
        ),
        ApplicationTheme::Graphite => ApplicationPalette::from_static(
            "#181818", "#232323", "#2E2E2E", "#F6F5F1", "#C2BFB8", "#53514F", "#C8DFC3",
        ),
        ApplicationTheme::Midnight => ApplicationPalette::from_static(
            "#0B1120", "#111B2E", "#1B2941", "#EDF3FF", "#B3C4E2", "#3C5276", "#88B6FF",
        ),
        ApplicationTheme::Predator => ApplicationPalette::from_static(
            "#100F1B", "#19172A", "#25223B", "#F3EDFF", "#C4BAE0", "#534A72", "#68E4E5",
        ),
        ApplicationTheme::Nord => ApplicationPalette::from_static(
            "#252B36", "#2E3440", "#3B4252", "#ECEFF4", "#C6D0E0", "#63738C", "#88C0D0",
        ),
        ApplicationTheme::Mocha => ApplicationPalette::from_static(
            "#181825", "#1E1E2E", "#313244", "#CDD6F4", "#BAC2DE", "#585B70", "#F5C2B8",
        ),
        ApplicationTheme::OledBlack => ApplicationPalette::from_static(
            "#000000", "#08080A", "#121216", "#F4F6FA", "#A3ACB9", "#24262E", "#38BDF8",
        ),
        ApplicationTheme::Obsidian => ApplicationPalette::from_static(
            "#0F1014", "#171920", "#222530", "#F0F2F7", "#A9B1C2", "#343948", "#A78BFA",
        ),
        ApplicationTheme::Ember => ApplicationPalette::from_static(
            "#171110", "#221917", "#2F2320", "#FAF1EE", "#CEB9B2", "#4E3A34", "#F97316",
        ),
        ApplicationTheme::Forest => ApplicationPalette::from_static(
            "#0F1713", "#16221C", "#203028", "#EEF7F2", "#B2C9BC", "#354D40", "#34D399",
        ),
        ApplicationTheme::Paper => ApplicationPalette::from_static(
            "#F6F3EC", "#FFFDF9", "#EDE8DD", "#1C1B18", "#59554C", "#D6CFC0", "#2F6F5E",
        ),
        ApplicationTheme::Custom => match custom.filter(|p| is_readable(p)) {
            Some(valid) => valid.clone(),
            None => application_palette(DEFAULT_APPLICATION_THEME, None),
        },
        // Dark and Glass solid fallback match Colors.xaml / ThemePalettes.cs.
        ApplicationTheme::Dark | ApplicationTheme::Glass => ApplicationPalette::from_static(
            "#000000", "#080808", "#181818", "#F2F4F8", "#A2AAB8", "#222222", "#00AEC7",
        ),
    }
}

/// Returns CPU/GPU chart series colors for the given application theme.
pub const fn chart_colors(theme: ApplicationTheme) -> ThemeChartColors {
    match theme {
        ApplicationTheme::Graphite => ThemeChartColors {
            cpu: "#90D2CF",
            gpu: "#CAB5E0",
        },
        ApplicationTheme::Midnight => ThemeChartColors {
            cpu: "#7DD3FC",
            gpu: "#BEA7F7",
        },
        ApplicationTheme::Predator => ThemeChartColors {
            cpu: "#68E4E5",
            gpu: "#C4A5FF",
        },
        ApplicationTheme::Nord => ThemeChartColors {
            cpu: "#88C0D0",
            gpu: "#BBA5DD",
        },
        ApplicationTheme::Mocha => ThemeChartColors {
            cpu: "#94E2D5",
            gpu: "#CBA6F7",
        },
        ApplicationTheme::OledBlack => ThemeChartColors {
            cpu: "#38BDF8",
            gpu: "#A78BFA",
        },
        ApplicationTheme::Obsidian => ThemeChartColors {
            cpu: "#A78BFA",
            gpu: "#38BDF8",
        },
        ApplicationTheme::Ember => ThemeChartColors {
            cpu: "#FB923C",
            gpu: "#F472B6",
        },
        ApplicationTheme::Forest => ThemeChartColors {
            cpu: "#34D399",
            gpu: "#60A5FA",
        },
        ApplicationTheme::Paper => ThemeChartColors {
            cpu: "#2F6F5E",
            gpu: "#7C3AED",
        },
        ApplicationTheme::Light => ThemeChartColors {
            cpu: "#006C80",
            gpu: "#6941B5",
        },
        ApplicationTheme::Dark
        | ApplicationTheme::Glass
        | ApplicationTheme::Charcoal
        | ApplicationTheme::Custom => ThemeChartColors {
            cpu: "#00AEC7",
            gpu: "#A78BFA",
        },
    }
}

/// Resolves the overlay palette for `theme`, mirroring `ThemePalettes.Overlay`.
/// Returns `None` only when an overlay theme uses dynamic/default styling without an explicit record.
pub fn overlay_palette(
    theme: OverlayTheme,
    app_theme: ApplicationTheme,
    custom_app_palette: Option<&ApplicationPalette>,
) -> Option<OverlayPalette> {
    match theme {
        OverlayTheme::Dark => Some(OverlayPalette::from_static(
            "#000000", "#F5F5F7", "#BBC4D2", "#00AEC7", "#00AEC7", "#A78BFA", "#000000",
        )),
        OverlayTheme::Light => Some(OverlayPalette::from_static(
            "#F5F5F7", "#17191C", "#4D5562", "#007A8C", "#006C80", "#6941B5", "#E2E6ED",
        )),
        OverlayTheme::Grey => Some(OverlayPalette::from_static(
            "#161616", "#F5F5F7", "#BBC4D2", "#00AEC7", "#00AEC7", "#A78BFA", "#2A2A2A",
        )),
        OverlayTheme::Predator => Some(OverlayPalette::from_static(
            "#151023", "#F9F4FF", "#D6C5F0", "#69F5E6", "#69F5E6", "#C4A5FF", "#100B19",
        )),
        OverlayTheme::Cyberpunk => Some(OverlayPalette::from_static(
            "#1C102A", "#FFF2FE", "#F5BBE5", "#FCE66D", "#56DFFF", "#E59BFF", "#10091B",
        )),
        OverlayTheme::Terminal => Some(OverlayPalette::from_static(
            "#07180F", "#D7FFE3", "#A4E3B5", "#89FFAA", "#72E7BB", "#C1AEF7", "#06110A",
        )),
        OverlayTheme::Nord => Some(OverlayPalette::from_static(
            "#252B36", "#ECEFF4", "#C6D0E0", "#A3D3E1", "#88C0D0", "#BBA5DD", "#151A22",
        )),
        OverlayTheme::Mocha => Some(OverlayPalette::from_static(
            "#1E1E2E", "#E4EAFD", "#BAC2DE", "#F5C2B8", "#94E2D5", "#CBA6F7", "#141421",
        )),
        OverlayTheme::Amber => Some(OverlayPalette::from_static(
            "#251907", "#FFF2CC", "#E8CB8B", "#FFD073", "#85D8D1", "#D4B0EC", "#150E05",
        )),
        OverlayTheme::Ice => Some(OverlayPalette::from_static(
            "#0B1F2B", "#EEF9FF", "#B3D5E6", "#A2ECFF", "#77CDE8", "#B6ACFA", "#07131B",
        )),
        OverlayTheme::Minimal => Some(OverlayPalette::from_static(
            "#000000", "#FFFFFF", "#F0F3F8", "#FFFFFF", "#138AA0", "#865AD7", "#000000",
        )),
        OverlayTheme::MatchApplication => {
            let effective_app = if app_theme == ApplicationTheme::Custom
                && custom_app_palette.is_none_or(|p| !is_readable(p))
            {
                DEFAULT_APPLICATION_THEME
            } else {
                app_theme
            };
            let app = application_palette(effective_app, custom_app_palette);
            let charts = chart_colors(effective_app);
            Some(OverlayPalette {
                background: app.background.clone(),
                text: app.text,
                label: app.secondary,
                accent: app.accent,
                cpu_graph: charts.cpu.to_owned(),
                gpu_graph: charts.gpu.to_owned(),
                outline: app.background,
            })
        }
    }
}

/// Returns the canonical default firmware color hex for a WMI power-mode byte.
pub const fn default_power_mode_color(wmi_mode: u8) -> Option<&'static str> {
    match wmi_mode {
        0x06 => Some(MODE_COLOR_ECO),
        0x00 => Some(MODE_COLOR_QUIET),
        0x01 => Some(MODE_COLOR_BALANCED),
        0x04 => Some(MODE_COLOR_PERFORMANCE),
        0x05 => Some(MODE_COLOR_TURBO),
        _ => None,
    }
}

/// Returns `true` when `color` is an exact `#RRGGBB` 7-character ASCII hex string.
pub fn is_rgb_hex(color: &str) -> bool {
    let bytes = color.as_bytes();
    bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(u8::is_ascii_hexdigit)
}

/// Parses `#RRGGBB` into `(r, g, b)`.
pub fn parse_rgb_hex(color: &str) -> Option<(u8, u8, u8)> {
    if !is_rgb_hex(color) {
        return None;
    }
    let r = u8::from_str_radix(&color[1..3], 16).ok()?;
    let g = u8::from_str_radix(&color[3..5], 16).ok()?;
    let b = u8::from_str_radix(&color[5..7], 16).ok()?;
    Some((r, g, b))
}

/// Computes WCAG relative luminance (`0.0..=1.0`) for `#RRGGBB`.
pub fn relative_luminance(hex: &str) -> Option<f64> {
    let (r, g, b) = parse_rgb_hex(hex)?;
    let lut = srgb_linear_lut();
    Some(0.2126 * lut[usize::from(r)] + 0.7152 * lut[usize::from(g)] + 0.0722 * lut[usize::from(b)])
}

fn srgb_linear_lut() -> &'static [f64; 256] {
    static LUT: std::sync::OnceLock<[f64; 256]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let c = (i as f64) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
    })
}

/// Computes WCAG contrast ratio (`1.0..=21.0`) between two `#RRGGBB` colors.
pub fn contrast_ratio(hex_a: &str, hex_b: &str) -> Option<f64> {
    let a = relative_luminance(hex_a)?;
    let b = relative_luminance(hex_b)?;
    Some(contrast_ratio_luminances(a, b))
}

#[inline]
fn contrast_ratio_luminances(a: f64, b: f64) -> f64 {
    let (light, dark) = if a >= b { (a, b) } else { (b, a) };
    (light + 0.05) / (dark + 0.05)
}

/// Checks WCAG AA readability (`>= 4.5:1`) for all `{Background, Surface, Control} x {Text, Secondary}` pairs.
pub fn is_readable(palette: &ApplicationPalette) -> bool {
    let Some(bg) = relative_luminance(&palette.background) else {
        return false;
    };
    let Some(surface) = relative_luminance(&palette.surface) else {
        return false;
    };
    let Some(control) = relative_luminance(&palette.control) else {
        return false;
    };
    let Some(text) = relative_luminance(&palette.text) else {
        return false;
    };
    let Some(secondary) = relative_luminance(&palette.secondary) else {
        return false;
    };
    if !is_rgb_hex(&palette.border) || !is_rgb_hex(&palette.accent) {
        return false;
    }
    for s in [bg, surface, control] {
        for t in [text, secondary] {
            if contrast_ratio_luminances(s, t) < 4.5 {
                return false;
            }
        }
    }
    true
}

/// Normalizes a lighting hex string (`RRGGBB` or `#rrggbb`) to uppercase `#RRGGBB`.
pub fn normalize_hex_color(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let bytes = hex.as_bytes();
    if bytes.len() != 6 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut out = String::with_capacity(7);
    out.push('#');
    for &b in bytes {
        out.push(b.to_ascii_uppercase() as char);
    }
    Some(out)
}
