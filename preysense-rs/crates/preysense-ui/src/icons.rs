//! Build-time compiled Lucide/Vadivam icon vectors and brand/keyboard SVG emblems.
//!
//! All paths are parsed once by `build.rs` with zero runtime XML parsing.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::svg_path::{FillRule, PathCommand};

/// Default Lucide viewBox edge length in DIPs.
pub const LUCIDE_VIEWBOX_SIZE: f32 = 24.0;

/// Pre-parsed static vector icon geometry.
#[derive(Debug, Clone, Copy)]
pub struct IconDef {
    pub key: &'static str,
    pub fill_rule: FillRule,
    pub commands: &'static [PathCommand],
}

impl IconDef {
    /// Computes the tight axis-aligned bounding box `(min_x, min_y, max_x, max_y)`.
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut include = |x: f32, y: f32| {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        };
        for cmd in self.commands {
            match *cmd {
                PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) => include(x, y),
                PathCommand::CubicTo {
                    c1x,
                    c1y,
                    c2x,
                    c2y,
                    x,
                    y,
                } => {
                    include(c1x, c1y);
                    include(c2x, c2y);
                    include(x, y);
                }
                PathCommand::Close => {}
            }
        }
        if min_x.is_finite() {
            (min_x, min_y, max_x, max_y)
        } else {
            (0.0, 0.0, 0.0, 0.0)
        }
    }
}

include!(concat!(env!("OUT_DIR"), "/generated_icons.rs"));

fn icon_index() -> &'static HashMap<&'static str, &'static IconDef> {
    static INDEX: OnceLock<HashMap<&'static str, &'static IconDef>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut map = HashMap::with_capacity(LUCIDE_ICONS.len() + 10);
        for icon in LUCIDE_ICONS {
            map.insert(icon.key, icon);
        }
        for emblem in [
            &BRAND_PREDATOR_LOGO,
            &BRAND_PREDATOR_NEO_LOGO,
            &KEY_MEDIA_PREV,
            &KEY_MEDIA_PLAY_PAUSE,
            &KEY_MEDIA_NEXT,
            &KEY_POWER,
            &KEY_WINDOWS,
            &KEY_MENU,
            &KEY_COPILOT,
            &MODE_OPTIMUS_GPU,
        ] {
            map.insert(emblem.key, emblem);
        }
        map
    })
}

/// Looks up a compiled `Lucide.*` or brand/keyboard emblem icon by key in O(1).
pub fn lookup(key: &str) -> Option<&'static IconDef> {
    icon_index().get(key).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg_path::parse_svg_path;

    #[test]
    fn all_lucide_icons_compiled_and_non_empty() {
        let xaml = include_str!("../../../../PreySense.Frontend/Styles/LucideIcons.xaml");
        let expected_count = xaml.matches("<Geometry x:Key=\"").count();
        assert!(
            expected_count >= 50,
            "expected >= 50 Lucide icons, got {expected_count}"
        );
        assert_eq!(LUCIDE_ICONS.len(), expected_count);

        for icon in LUCIDE_ICONS {
            assert!(!icon.commands.is_empty(), "{} must have commands", icon.key);
            let (min_x, min_y, max_x, max_y) = icon.bounds();
            assert!(min_x.is_finite() && max_x >= min_x, "{} x bounds", icon.key);
            assert!(min_y.is_finite() && max_y >= min_y, "{} y bounds", icon.key);
            assert!(lookup(icon.key).is_some(), "lookup failed for {}", icon.key);
        }
    }

    #[test]
    fn runtime_parser_handles_every_raw_lucide_xaml_path() {
        let xaml = include_str!("../../../../PreySense.Frontend/Styles/LucideIcons.xaml");
        let marker = "<Geometry x:Key=\"";
        let end_marker = "</Geometry>";
        let mut cursor = xaml;
        let mut count = 0usize;
        while let Some(idx) = cursor.find(marker) {
            let after = &cursor[idx + marker.len()..];
            let q = after.find('"').unwrap();
            let key = &after[..q];
            let gt = after[q..].find('>').unwrap();
            let body = &after[q + gt + 1..];
            let close = body.find(end_marker).unwrap();
            let data = body[..close].trim();
            let parsed = parse_svg_path(data).unwrap_or_else(|e| panic!("{key}: {e}"));
            assert!(!parsed.commands.is_empty(), "{key} parsed empty");
            count += 1;
            cursor = &body[close + end_marker.len()..];
        }
        assert_eq!(count, LUCIDE_ICONS.len());
    }

    #[test]
    fn brand_and_key_emblems_parse_and_have_positive_bounds() {
        for key in [
            "Brand.PredatorLogo",
            "Brand.PredatorNeoLogo",
            "Key.MediaPrev",
            "Key.MediaPlayPause",
            "Key.MediaNext",
            "Key.Power",
            "Key.Windows",
            "Key.Menu",
            "Key.Copilot",
            "Mode.OptimusGpu",
        ] {
            let icon = lookup(key).unwrap_or_else(|| panic!("missing {key}"));
            let (min_x, min_y, max_x, max_y) = icon.bounds();
            assert!(max_x > min_x && max_y > min_y, "{key} degenerate bounds");
        }
    }

    #[test]
    fn svg_arc_and_compact_flags_parse_cleanly() {
        let p = parse_svg_path("M5 12a1 1 0 1 1-2 0a1 1 0 012 0").unwrap();
        assert!(p.commands.len() >= 5);
        assert!(matches!(p.commands[0], PathCommand::MoveTo(5.0, 12.0)));
    }
}
