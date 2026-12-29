//! `OverlaySettingsWindow` rules matching `DESIGN.md`:
//! - Theme dropdown `DropdownMinWidth >= 220` DIP across all 7 locales.
//! - Minimal makes only the panel background transparent (preserving saved opacity).
//! - Unknown overlay theme falls back to `MatchApplication`.

use preysense_contracts::OverlayTheme;

pub const OVERLAY_THEME_DROPDOWN_MIN_WIDTH_DIP: u32 = 220;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayAppearanceState {
    pub theme: OverlayTheme,
    pub saved_opacity: f32,
}

impl Default for OverlayAppearanceState {
    fn default() -> Self {
        Self {
            theme: OverlayTheme::MatchApplication,
            saved_opacity: 0.88,
        }
    }
}

impl OverlayAppearanceState {
    pub fn effective_panel_opacity(&self) -> f32 {
        if self.theme == OverlayTheme::Minimal {
            0.0
        } else if self.saved_opacity.is_finite() {
            self.saved_opacity.clamp(0.0, 1.0)
        } else {
            0.88
        }
    }

    pub fn set_theme(&mut self, theme: OverlayTheme) {
        self.theme = theme;
    }

    pub fn resolve_theme_name(name: &str) -> OverlayTheme {
        match name.trim().to_ascii_lowercase().as_str() {
            "matchapplication" => OverlayTheme::MatchApplication,
            "dark" => OverlayTheme::Dark,
            "light" => OverlayTheme::Light,
            "grey" => OverlayTheme::Grey,
            "predator" => OverlayTheme::Predator,
            "cyberpunk" => OverlayTheme::Cyberpunk,
            "terminal" => OverlayTheme::Terminal,
            "nord" => OverlayTheme::Nord,
            "mocha" => OverlayTheme::Mocha,
            "amber" => OverlayTheme::Amber,
            "ice" => OverlayTheme::Ice,
            "minimal" => OverlayTheme::Minimal,
            _ => OverlayTheme::MatchApplication,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_preserves_saved_opacity_and_unknown_falls_back() {
        let mut s = OverlayAppearanceState {
            theme: OverlayTheme::Dark,
            saved_opacity: 0.75,
        };
        assert_eq!(s.effective_panel_opacity(), 0.75);
        s.set_theme(OverlayTheme::Minimal);
        assert_eq!(s.effective_panel_opacity(), 0.0);
        assert_eq!(s.saved_opacity, 0.75);
        s.set_theme(OverlayAppearanceState::resolve_theme_name("LegacyAMOLED"));
        assert_eq!(s.theme, OverlayTheme::MatchApplication);
        assert_eq!(s.effective_panel_opacity(), 0.75);
        assert_eq!(
            OverlayAppearanceState::resolve_theme_name(" dark "),
            OverlayTheme::Dark
        );
        s.saved_opacity = f32::NAN;
        assert_eq!(s.effective_panel_opacity(), 0.88);
    }
}
