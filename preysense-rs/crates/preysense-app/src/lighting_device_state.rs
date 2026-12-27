//! Contextual control-visibility rules for the unified Lighting window matching
//! `DESIGN.md` (color inputs 0–4, Fill All / Clear only on Static Color,
//! Auto Color (Rainbow) on Ripple Across / Zone Flash, hidden on typing/music,
//! per-zone brightness when `Sync All Zones` is off).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardEffectKind {
    StaticColor,
    RippleAcross,
    ZoneFlash,
    TypingReactive,
    MusicReactive,
    StandardAnimated { manual_color_count: u8 },
    HardwareNative { supports_color: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightingControlsVisibility {
    pub show_colors_section: bool,
    pub show_color_wheel: bool,
    pub manual_color_inputs: u8,
    pub show_fill_and_clear: bool,
    pub show_auto_color_rainbow: bool,
    pub show_speed_slider: bool,
    pub show_per_zone_brightness: bool,
}

pub fn keyboard_controls_visibility(
    effect: KeyboardEffectKind,
    sync_all_zones: bool,
    auto_color_enabled: bool,
) -> LightingControlsVisibility {
    match effect {
        KeyboardEffectKind::StaticColor => LightingControlsVisibility {
            show_colors_section: true,
            show_color_wheel: true,
            manual_color_inputs: 1,
            show_fill_and_clear: true,
            show_auto_color_rainbow: false,
            show_speed_slider: false,
            show_per_zone_brightness: !sync_all_zones,
        },
        KeyboardEffectKind::RippleAcross | KeyboardEffectKind::ZoneFlash => {
            LightingControlsVisibility {
                show_colors_section: true,
                show_color_wheel: !auto_color_enabled,
                manual_color_inputs: if auto_color_enabled { 0 } else { 1 },
                show_fill_and_clear: false,
                show_auto_color_rainbow: true,
                show_speed_slider: true,
                show_per_zone_brightness: !sync_all_zones,
            }
        }
        KeyboardEffectKind::TypingReactive | KeyboardEffectKind::MusicReactive => {
            LightingControlsVisibility {
                show_colors_section: false,
                show_color_wheel: false,
                manual_color_inputs: 0,
                show_fill_and_clear: false,
                show_auto_color_rainbow: false,
                show_speed_slider: false,
                show_per_zone_brightness: !sync_all_zones,
            }
        }
        KeyboardEffectKind::StandardAnimated { manual_color_count } => {
            let count = manual_color_count.min(4);
            LightingControlsVisibility {
                show_colors_section: count > 0,
                show_color_wheel: count > 0 && !auto_color_enabled,
                manual_color_inputs: if auto_color_enabled { 0 } else { count },
                show_fill_and_clear: false,
                show_auto_color_rainbow: count > 0,
                show_speed_slider: true,
                show_per_zone_brightness: !sync_all_zones,
            }
        }
        KeyboardEffectKind::HardwareNative { supports_color } => LightingControlsVisibility {
            show_colors_section: supports_color,
            show_color_wheel: supports_color,
            manual_color_inputs: u8::from(supports_color),
            show_fill_and_clear: false,
            show_auto_color_rainbow: false,
            show_speed_slider: false,
            show_per_zone_brightness: !sync_all_zones,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gates_color_wheel_paint_and_speed_by_effect_family() {
        let stat = keyboard_controls_visibility(KeyboardEffectKind::StaticColor, false, false);
        assert!(stat.show_fill_and_clear);
        assert!(stat.show_per_zone_brightness);
        assert!(!stat.show_auto_color_rainbow);

        let ripple = keyboard_controls_visibility(KeyboardEffectKind::RippleAcross, true, false);
        assert!(!ripple.show_fill_and_clear);
        assert!(ripple.show_auto_color_rainbow);
        assert!(ripple.show_color_wheel);
        assert!(!ripple.show_per_zone_brightness);

        let music = keyboard_controls_visibility(KeyboardEffectKind::MusicReactive, true, false);
        assert!(!music.show_colors_section);
        assert!(!music.show_speed_slider);
    }
}
