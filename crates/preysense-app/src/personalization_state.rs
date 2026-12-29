//! `PersonalizationWindow` & `CustomThemeWindow` validation delegating directly
//! to `preysense_config::themes` (WCAG AA 4.5:1 across all surface/text pairs).

use preysense_config::themes::{ApplicationPalette, is_readable, is_rgb_hex};

pub const MIN_WCAG_CONTRAST_RATIO: f64 = 4.5;

pub fn validate_custom_palette(palette: &ApplicationPalette) -> Result<(), &'static str> {
    if ![
        &palette.background,
        &palette.surface,
        &palette.control,
        &palette.text,
        &palette.secondary,
        &palette.border,
        &palette.accent,
    ]
    .iter()
    .all(|s| is_rgb_hex(s))
    {
        return Err("All custom theme fields must be #RRGGBB hex colors.");
    }
    if !is_readable(palette) {
        return Err("Text and secondary text must meet 4.5:1 contrast on all surfaces.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_config::themes::application_palette;
    use preysense_contracts::ApplicationTheme;

    #[test]
    fn validates_graphite_passes_wcag_and_rejects_low_contrast() {
        let graphite = application_palette(ApplicationTheme::Graphite, None);
        assert!(validate_custom_palette(&graphite).is_ok());

        let mut bad = graphite;
        bad.text = "#333333".into();
        assert!(validate_custom_palette(&bad).is_err());

        bad.text = "not-a-color".into();
        assert!(validate_custom_palette(&bad).is_err());
    }
}
