//! `PersonalizationWindow` & `CustomThemeWindow` validation matching
//! `ThemePalettes.cs` (sRGB relative luminance, WCAG AA 4.5:1 contrast check
//! across Background/Surface/Control × Text/Secondary).

use crate::theme_choices::{AppPaletteHex, is_valid_rgb_hex};

pub const MIN_WCAG_CONTRAST_RATIO: f64 = 4.5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomPaletteDraft {
    pub background: String,
    pub surface: String,
    pub control: String,
    pub text: String,
    pub secondary: String,
    pub border: String,
    pub accent: String,
}

impl CustomPaletteDraft {
    pub fn from_palette(p: AppPaletteHex) -> Self {
        Self {
            background: p.background.to_string(),
            surface: p.surface.to_string(),
            control: p.control.to_string(),
            text: p.text.to_string(),
            secondary: p.secondary.to_string(),
            border: p.border.to_string(),
            accent: p.accent.to_string(),
        }
    }

    pub fn all_fields_valid_hex(&self) -> bool {
        [
            &self.background,
            &self.surface,
            &self.control,
            &self.text,
            &self.secondary,
            &self.border,
            &self.accent,
        ]
        .iter()
        .all(|s| is_valid_rgb_hex(s))
    }

    pub fn validate_readable(&self) -> Result<(), &'static str> {
        if !self.all_fields_valid_hex() {
            return Err("All custom theme fields must be #RRGGBB hex colors.");
        }
        let surfaces = [&self.background, &self.surface, &self.control];
        let texts = [&self.text, &self.secondary];
        for surf in surfaces {
            for txt in texts {
                if contrast_ratio(surf, txt) < MIN_WCAG_CONTRAST_RATIO {
                    return Err(
                        "Text and secondary text must meet 4.5:1 contrast on all surfaces.",
                    );
                }
            }
        }
        Ok(())
    }
}

pub fn relative_luminance(hex: &str) -> f64 {
    let linear = |offset: usize| -> f64 {
        let byte = u8::from_str_radix(&hex[offset..offset + 2], 16).unwrap_or(0);
        let c = byte as f64 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(1) + 0.7152 * linear(3) + 0.0722 * linear(5)
}

pub fn contrast_ratio(hex_a: &str, hex_b: &str) -> f64 {
    let la = relative_luminance(hex_a);
    let lb = relative_luminance(hex_b);
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme_choices::application_palette;
    use preysense_contracts::ApplicationTheme;

    #[test]
    fn validates_graphite_passes_wcag_and_rejects_low_contrast() {
        let graphite =
            CustomPaletteDraft::from_palette(application_palette(ApplicationTheme::Graphite));
        assert!(graphite.validate_readable().is_ok());

        let mut bad = graphite;
        bad.text = "#333333".into();
        assert!(bad.validate_readable().is_err());

        bad.text = "not-a-color".into();
        assert!(bad.validate_readable().is_err());
    }
}
