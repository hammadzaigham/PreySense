//! Canonical application (14 + Custom) and overlay (12) theme ordering,
//! delegating all palettes and WCAG readability checks to `preysense_config::themes`.

use preysense_config::themes;
use preysense_contracts::{ApplicationTheme, OverlayTheme};

pub use preysense_config::themes::{
    ApplicationPalette, OverlayPalette, application_palette, is_light_theme, is_readable,
    is_rgb_hex, overlay_palette,
};

pub const APPLICATION_THEME_ORDER: &[ApplicationTheme] = &[
    ApplicationTheme::Graphite,
    ApplicationTheme::Dark,
    ApplicationTheme::Charcoal,
    ApplicationTheme::Dusk,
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
        .unwrap_or(themes::DEFAULT_APPLICATION_THEME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_all_themes_with_graphite_default_and_valid_hex() {
        assert_eq!(APPLICATION_THEME_ORDER.len(), 15);
        assert_eq!(APPLICATION_THEME_ORDER[0], ApplicationTheme::Graphite);
        assert_eq!(OVERLAY_THEME_ORDER.len(), 12);
        assert_eq!(OVERLAY_THEME_ORDER[0], OverlayTheme::MatchApplication);
        for &t in APPLICATION_THEME_ORDER {
            assert!(application_palette(t, None).is_valid());
        }
        for &o in OVERLAY_THEME_ORDER {
            if let Some(p) = overlay_palette(o, ApplicationTheme::Graphite, None) {
                assert!(p.is_valid());
            }
        }
    }
}
