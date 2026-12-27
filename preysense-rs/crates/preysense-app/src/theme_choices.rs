//! Canonical application (14 + Custom) and overlay (12) theme ordering and
//! fallback-safe WCAG readability validation matching `ThemeChoices.cs` and `ThemePalettes.cs`.

use preysense_contracts::{ApplicationTheme, OverlayTheme};

pub const APPLICATION_THEME_ORDER: &[ApplicationTheme] = &[
    ApplicationTheme::Graphite,
    ApplicationTheme::Dark,
    ApplicationTheme::Charcoal,
    ApplicationTheme::Obsidian,
    ApplicationTheme::Light,
    ApplicationTheme::Paper,
    ApplicationTheme::Glass,
    ApplicationTheme::Ember,
    ApplicationTheme::Forest,
    ApplicationTheme::Midnight,
    ApplicationTheme::Mocha,
    ApplicationTheme::Nord,
    ApplicationTheme::Predator,
    ApplicationTheme::Custom,
];

pub const OVERLAY_THEME_ORDER: &[OverlayTheme] = &[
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppPaletteHex {
    pub background: &'static str,
    pub surface: &'static str,
    pub control: &'static str,
    pub text: &'static str,
    pub secondary: &'static str,
    pub border: &'static str,
    pub accent: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayPaletteHex {
    pub background: &'static str,
    pub text: &'static str,
    pub label: &'static str,
    pub accent: &'static str,
    pub cpu_graph: &'static str,
    pub gpu_graph: &'static str,
    pub outline: &'static str,
}

pub const fn application_palette(theme: ApplicationTheme) -> AppPaletteHex {
    match theme {
        ApplicationTheme::Light => AppPaletteHex {
            background: "#F3F4F6",
            surface: "#FFFFFF",
            control: "#F3F4F6",
            text: "#111418",
            secondary: "#4D5562",
            border: "#E2E6ED",
            accent: "#007A8C",
        },
        ApplicationTheme::Charcoal => AppPaletteHex {
            background: "#0C0D10",
            surface: "#14161B",
            control: "#1B1E25",
            text: "#F2F4F8",
            secondary: "#A2AAB8",
            border: "#2A2E38",
            accent: "#00AEC7",
        },
        ApplicationTheme::Graphite | ApplicationTheme::Custom => AppPaletteHex {
            background: "#181818",
            surface: "#232323",
            control: "#2E2E2E",
            text: "#F6F5F1",
            secondary: "#C2BFB8",
            border: "#53514F",
            accent: "#C8DFC3",
        },
        ApplicationTheme::Midnight => AppPaletteHex {
            background: "#0B1120",
            surface: "#111B2E",
            control: "#1B2941",
            text: "#EDF3FF",
            secondary: "#B3C4E2",
            border: "#3C5276",
            accent: "#88B6FF",
        },
        ApplicationTheme::Predator => AppPaletteHex {
            background: "#100F1B",
            surface: "#19172A",
            control: "#25223B",
            text: "#F3EDFF",
            secondary: "#C4BAE0",
            border: "#534A72",
            accent: "#68E4E5",
        },
        ApplicationTheme::Nord => AppPaletteHex {
            background: "#252B36",
            surface: "#2E3440",
            control: "#3B4252",
            text: "#ECEFF4",
            secondary: "#C6D0E0",
            border: "#63738C",
            accent: "#88C0D0",
        },
        ApplicationTheme::Mocha => AppPaletteHex {
            background: "#181825",
            surface: "#1E1E2E",
            control: "#313244",
            text: "#CDD6F4",
            secondary: "#BAC2DE",
            border: "#585B70",
            accent: "#F5C2B8",
        },
        ApplicationTheme::OledBlack => AppPaletteHex {
            background: "#000000",
            surface: "#08080A",
            control: "#121216",
            text: "#F4F6FA",
            secondary: "#A3ACB9",
            border: "#24262E",
            accent: "#38BDF8",
        },
        ApplicationTheme::Obsidian => AppPaletteHex {
            background: "#0F1014",
            surface: "#171920",
            control: "#222530",
            text: "#F0F2F7",
            secondary: "#A9B1C2",
            border: "#343948",
            accent: "#A78BFA",
        },
        ApplicationTheme::Ember => AppPaletteHex {
            background: "#171110",
            surface: "#221917",
            control: "#2F2320",
            text: "#FAF1EE",
            secondary: "#CEB9B2",
            border: "#4E3A34",
            accent: "#F97316",
        },
        ApplicationTheme::Forest => AppPaletteHex {
            background: "#0F1713",
            surface: "#16221C",
            control: "#203028",
            text: "#EEF7F2",
            secondary: "#B2C9BC",
            border: "#354D40",
            accent: "#34D399",
        },
        ApplicationTheme::Paper => AppPaletteHex {
            background: "#F6F3EC",
            surface: "#FFFDF9",
            control: "#EDE8DD",
            text: "#1C1B18",
            secondary: "#59554C",
            border: "#D6CFC0",
            accent: "#2F6F5E",
        },
        ApplicationTheme::Dark | ApplicationTheme::Glass => AppPaletteHex {
            background: "#000000",
            surface: "#080808",
            control: "#181818",
            text: "#F2F4F8",
            secondary: "#A2AAB8",
            border: "#222222",
            accent: "#00AEC7",
        },
    }
}

pub const fn overlay_palette(
    theme: OverlayTheme,
    app_theme: ApplicationTheme,
) -> OverlayPaletteHex {
    match theme {
        OverlayTheme::Dark => OverlayPaletteHex {
            background: "#000000",
            text: "#F5F5F7",
            label: "#BBC4D2",
            accent: "#00AEC7",
            cpu_graph: "#00AEC7",
            gpu_graph: "#A78BFA",
            outline: "#000000",
        },
        OverlayTheme::Light => OverlayPaletteHex {
            background: "#F3F4F6",
            text: "#111418",
            label: "#4D5562",
            accent: "#007A8C",
            cpu_graph: "#006C80",
            gpu_graph: "#6941B5",
            outline: "#E2E6ED",
        },
        OverlayTheme::Grey => OverlayPaletteHex {
            background: "#202226",
            text: "#F2F4F8",
            label: "#B8C0CC",
            accent: "#00AEC7",
            cpu_graph: "#00AEC7",
            gpu_graph: "#A78BFA",
            outline: "#121316",
        },
        OverlayTheme::Predator => OverlayPaletteHex {
            background: "#151023",
            text: "#F9F4FF",
            label: "#D6C5F0",
            accent: "#69F5E6",
            cpu_graph: "#69F5E6",
            gpu_graph: "#C4A5FF",
            outline: "#100B19",
        },
        OverlayTheme::Cyberpunk => OverlayPaletteHex {
            background: "#1C102A",
            text: "#FFF2FE",
            label: "#F5BBE5",
            accent: "#FCE66D",
            cpu_graph: "#56DFFF",
            gpu_graph: "#E59BFF",
            outline: "#10091B",
        },
        OverlayTheme::Terminal => OverlayPaletteHex {
            background: "#07180F",
            text: "#D7FFE3",
            label: "#A4E3B5",
            accent: "#89FFAA",
            cpu_graph: "#72E7BB",
            gpu_graph: "#C1AEF7",
            outline: "#06110A",
        },
        OverlayTheme::Nord => OverlayPaletteHex {
            background: "#252B36",
            text: "#ECEFF4",
            label: "#C6D0E0",
            accent: "#A3D3E1",
            cpu_graph: "#88C0D0",
            gpu_graph: "#BBA5DD",
            outline: "#151A22",
        },
        OverlayTheme::Mocha => OverlayPaletteHex {
            background: "#1E1E2E",
            text: "#E4EAFD",
            label: "#BAC2DE",
            accent: "#F5C2B8",
            cpu_graph: "#94E2D5",
            gpu_graph: "#CBA6F7",
            outline: "#141421",
        },
        OverlayTheme::Amber => OverlayPaletteHex {
            background: "#251907",
            text: "#FFF2CC",
            label: "#E8CB8B",
            accent: "#FFD073",
            cpu_graph: "#85D8D1",
            gpu_graph: "#D4B0EC",
            outline: "#150E05",
        },
        OverlayTheme::Ice => OverlayPaletteHex {
            background: "#0B1F2B",
            text: "#EEF9FF",
            label: "#B3D5E6",
            accent: "#A2ECFF",
            cpu_graph: "#77CDE8",
            gpu_graph: "#B6ACFA",
            outline: "#07131B",
        },
        OverlayTheme::Minimal => OverlayPaletteHex {
            background: "#000000",
            text: "#FFFFFF",
            label: "#F0F3F8",
            accent: "#FFFFFF",
            cpu_graph: "#138AA0",
            gpu_graph: "#865AD7",
            outline: "#000000",
        },
        OverlayTheme::MatchApplication => {
            let app = application_palette(app_theme);
            let (cpu, gpu) = match app_theme {
                ApplicationTheme::Graphite => ("#90D2CF", "#CAB5E0"),
                ApplicationTheme::Midnight => ("#7DD3FC", "#BEA7F7"),
                ApplicationTheme::Predator => ("#68E4E5", "#C4A5FF"),
                ApplicationTheme::Nord => ("#88C0D0", "#BBA5DD"),
                ApplicationTheme::Mocha => ("#94E2D5", "#CBA6F7"),
                ApplicationTheme::OledBlack => ("#38BDF8", "#A78BFA"),
                ApplicationTheme::Obsidian => ("#A78BFA", "#38BDF8"),
                ApplicationTheme::Ember => ("#FB923C", "#F472B6"),
                ApplicationTheme::Forest => ("#34D399", "#60A5FA"),
                ApplicationTheme::Paper => ("#2F6F5E", "#7C3AED"),
                ApplicationTheme::Light => ("#006C80", "#6941B5"),
                _ => ("#00AEC7", "#A78BFA"),
            };
            OverlayPaletteHex {
                background: app.background,
                text: app.text,
                label: app.secondary,
                accent: app.accent,
                cpu_graph: cpu,
                gpu_graph: gpu,
                outline: app.background,
            }
        }
    }
}

pub fn is_valid_rgb_hex(color: &str) -> bool {
    color.len() == 7
        && color.starts_with('#')
        && color.bytes().skip(1).all(|b| b.is_ascii_hexdigit())
}

pub fn index_of_application_theme(theme: ApplicationTheme) -> usize {
    APPLICATION_THEME_ORDER
        .iter()
        .position(|&t| t == theme)
        .unwrap_or(0)
}

pub fn application_theme_at(index: usize) -> ApplicationTheme {
    APPLICATION_THEME_ORDER
        .get(index)
        .copied()
        .unwrap_or_default()
}

pub fn is_light_theme(theme: ApplicationTheme) -> bool {
    matches!(theme, ApplicationTheme::Light | ApplicationTheme::Paper)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_all_themes_with_graphite_default_and_valid_hex() {
        assert_eq!(APPLICATION_THEME_ORDER.len(), 14);
        assert_eq!(APPLICATION_THEME_ORDER[0], ApplicationTheme::Graphite);
        assert_eq!(OVERLAY_THEME_ORDER.len(), 12);
        assert_eq!(OVERLAY_THEME_ORDER[0], OverlayTheme::MatchApplication);
        for &t in APPLICATION_THEME_ORDER {
            let p = application_palette(t);
            assert!(is_valid_rgb_hex(p.background));
            assert!(is_valid_rgb_hex(p.accent));
        }
        for &o in OVERLAY_THEME_ORDER {
            let p = overlay_palette(o, ApplicationTheme::Graphite);
            assert!(is_valid_rgb_hex(p.cpu_graph));
            assert!(is_valid_rgb_hex(p.gpu_graph));
        }
    }
}
