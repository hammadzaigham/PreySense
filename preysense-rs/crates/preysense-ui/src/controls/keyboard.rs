//! Full-width PH16-71 `RgbKeyboardCanvas` with 128-cell physical layout,
//! 3/4-zone diffuser boundaries, hover/click zone highlights, per-key Paint/Erase,
//! and zero-allocation 128-cell live frame buffer.

use preysense_contracts::LightingRgb;

use crate::dpi::{DipPoint, DipRect};
use crate::renderer::{Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign};
use crate::theme::{Rgba, ThemeTokens, TypographyTokens};

use super::primitives::ThemedIcon;

pub const CELL_COUNT: usize = 128;

/// Exact 3-zone diffuser start X coordinates matching `ThreeZoneLayout.ZoneStarts`.
pub const THREE_ZONE_STARTS: [f32; 2] = [395.0, 790.0];
/// Exact 4-zone diffuser start X coordinates matching `FourZoneLayout.ZoneStarts`.
pub const FOUR_ZONE_STARTS: [f32; 3] = [295.0, 600.0, 950.0];

/// Physical keycap placement in normalized PH16-71 scaled coordinates.
#[derive(Debug, Clone)]
pub struct KeyCapPlacement {
    pub cell: usize,
    pub label: &'static str,
    pub oem_name: &'static str,
    pub bounds: DipRect,
    pub emblem_key: Option<&'static str>,
}

/// Active keyboard edit tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyboardEditTool {
    #[default]
    Select,
    Paint,
    Erase,
    Eyedropper,
}

/// Interactive keyboard preview supporting per-key, 3-zone, and 4-zone topologies.
#[derive(Debug, Clone)]
pub struct RgbKeyboardCanvas {
    /// `0` = per-key, `3` = 3-zone, `4` = 4-zone.
    pub zone_count: u8,
    pub include_numpad: bool,
    pub interactive: bool,
    pub tool: KeyboardEditTool,
    pub hovered_zone: Option<u8>,
    pub selected_zone: Option<u8>,
    pub hovered_cell: Option<usize>,
    pub selected_cell: Option<usize>,
    live_frame: [LightingRgb; CELL_COUNT],
    placements: Vec<KeyCapPlacement>,
    layout_width: f32,
    layout_height: f32,
}

impl RgbKeyboardCanvas {
    pub fn new(zone_count: u8, include_numpad: bool) -> Self {
        let placements = build_ph1671_placements(include_numpad);
        let layout_width = placements
            .iter()
            .map(|p| p.bounds.right())
            .fold(1.0_f32, f32::max);
        let layout_height = placements
            .iter()
            .map(|p| p.bounds.bottom())
            .fold(1.0_f32, f32::max);
        Self {
            zone_count,
            include_numpad,
            interactive: true,
            tool: KeyboardEditTool::Select,
            hovered_zone: None,
            selected_zone: None,
            hovered_cell: None,
            selected_cell: None,
            live_frame: [LightingRgb::BLACK; CELL_COUNT],
            placements,
            layout_width,
            layout_height,
        }
    }

    pub fn placements(&self) -> &[KeyCapPlacement] {
        &self.placements
    }

    pub fn update_live_frame(&mut self, cells: &[LightingRgb]) -> bool {
        let len = cells.len().min(CELL_COUNT);
        if self.live_frame[..len] == cells[..len] {
            return false;
        }
        self.live_frame[..len].copy_from_slice(&cells[..len]);
        if len < CELL_COUNT {
            self.live_frame[len..].fill(LightingRgb::BLACK);
        }
        true
    }

    pub fn cell_color(&self, cell: usize) -> LightingRgb {
        self.live_frame
            .get(cell)
            .copied()
            .unwrap_or(LightingRgb::BLACK)
    }

    /// Maps a keycap center X (in raw PH16-71 units) to its zone index for 3- or 4-zone hardware.
    pub fn zone_for_raw_x(&self, raw_center_x: f32) -> Option<u8> {
        let starts: &[f32] = match self.zone_count {
            3 => &THREE_ZONE_STARTS,
            4 => &FOUR_ZONE_STARTS,
            _ => return None,
        };
        let mut z = 0u8;
        for &edge in starts {
            if raw_center_x >= edge {
                z += 1;
            }
        }
        Some(z)
    }

    /// Applies Paint or Erase to a key (or whole zone when `zone_count` is 3 or 4).
    pub fn apply_tool_at(
        &mut self,
        canvas_rect: DipRect,
        pt: DipPoint,
        paint_color: LightingRgb,
    ) -> Option<usize> {
        if !self.interactive {
            return None;
        }
        let hit_idx = self.hit_test_key(canvas_rect, pt)?;
        let cell = self.placements[hit_idx].cell;
        let target_zone =
            self.zone_for_raw_x(self.placements[hit_idx].bounds.center_x() / PH1671_SCALE);
        match self.tool {
            KeyboardEditTool::Select => {
                self.selected_cell = Some(cell);
                self.selected_zone = target_zone;
            }
            KeyboardEditTool::Paint => {
                if let Some(z) = target_zone {
                    for p in &self.placements {
                        if self.zone_for_raw_x(p.bounds.center_x() / PH1671_SCALE) == Some(z)
                            && p.cell < CELL_COUNT
                        {
                            self.live_frame[p.cell] = paint_color;
                        }
                    }
                } else if cell < CELL_COUNT {
                    self.live_frame[cell] = paint_color;
                }
            }
            KeyboardEditTool::Erase => {
                if let Some(z) = target_zone {
                    for p in &self.placements {
                        if self.zone_for_raw_x(p.bounds.center_x() / PH1671_SCALE) == Some(z)
                            && p.cell < CELL_COUNT
                        {
                            self.live_frame[p.cell] = LightingRgb::BLACK;
                        }
                    }
                } else if cell < CELL_COUNT {
                    self.live_frame[cell] = LightingRgb::BLACK;
                }
            }
            KeyboardEditTool::Eyedropper => {}
        }
        Some(cell)
    }

    pub fn hit_test_key(&self, canvas_rect: DipRect, pt: DipPoint) -> Option<usize> {
        let (scale, ox, oy) = self.fit_transform(canvas_rect);
        let lx = (pt.x - ox) / scale;
        let ly = (pt.y - oy) / scale;
        self.placements
            .iter()
            .position(|p| p.bounds.contains(DipPoint::new(lx, ly)))
    }

    pub fn update_hover(&mut self, canvas_rect: DipRect, pt: DipPoint) {
        if !self.interactive {
            self.hovered_cell = None;
            self.hovered_zone = None;
            return;
        }
        if let Some(idx) = self.hit_test_key(canvas_rect, pt) {
            let p = &self.placements[idx];
            self.hovered_cell = Some(p.cell);
            self.hovered_zone = self.zone_for_raw_x(p.bounds.center_x() / PH1671_SCALE);
        } else {
            self.hovered_cell = None;
            self.hovered_zone = None;
        }
    }

    fn fit_transform(&self, canvas_rect: DipRect) -> (f32, f32, f32) {
        let pad = 10.0_f32;
        let aw = (canvas_rect.width - pad * 2.0).max(1.0);
        let ah = (canvas_rect.height - pad * 2.0).max(1.0);
        let scale = (aw / self.layout_width)
            .min(ah / self.layout_height)
            .max(0.05);
        let ox = canvas_rect.x + pad + (aw - self.layout_width * scale) * 0.5;
        let oy = canvas_rect.y + pad + (ah - self.layout_height * scale) * 0.5;
        (scale, ox, oy)
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let (scale, ox, oy) = self.fit_transform(rect);
        let key_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            (10.0 * scale).clamp(6.5, 11.0),
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Center, VerticalAlign::Center);

        for p in &self.placements {
            let kr = DipRect::new(
                ox + p.bounds.x * scale,
                oy + p.bounds.y * scale,
                p.bounds.width * scale,
                p.bounds.height * scale,
            );
            let rgb = self.cell_color(p.cell);
            let lit = rgb.r != 0 || rgb.g != 0 || rgb.b != 0;
            let fill = if lit {
                Rgba::from_rgb(rgb.r, rgb.g, rgb.b)
            } else {
                theme.button_main
            };
            let zone = self.zone_for_raw_x(p.bounds.center_x() / PH1671_SCALE);
            let hovered =
                (zone.is_some() && zone == self.hovered_zone) || self.hovered_cell == Some(p.cell);
            let selected = (zone.is_some() && zone == self.selected_zone)
                || self.selected_cell == Some(p.cell);

            canvas.fill_rounded_rect(kr, 4.0 * scale, fill)?;
            let rim = if selected {
                theme.accent
            } else if hovered {
                Rgba::from_rgba(255, 255, 255, 0xA5)
            } else {
                Rgba::from_rgb(0x31, 0x35, 0x3E)
            };
            canvas.stroke_rounded_rect(kr, 4.0 * scale, rim, if selected { 1.8 } else { 1.0 })?;

            let fg = if lit && fill.relative_luminance() > 0.35 {
                Rgba::BLACK
            } else {
                theme.text_primary
            };
            if let Some(emblem) = p.emblem_key {
                let esz = (kr.width.min(kr.height) * 0.58).max(8.0);
                let er = DipRect::new(
                    kr.center_x() - esz * 0.5,
                    kr.center_y() - esz * 0.5,
                    esz,
                    esz,
                );
                let filled = matches!(
                    emblem,
                    "Brand.PredatorLogo"
                        | "Key.Windows"
                        | "Key.MediaPrev"
                        | "Key.MediaPlayPause"
                        | "Key.MediaNext"
                        | "Key.Copilot"
                );
                ThemedIcon {
                    icon_key: emblem,
                    stroke_thickness: if filled { 0.0 } else { 1.6 },
                    filled,
                }
                .draw(canvas, er, fg)?;
            } else {
                canvas.draw_text(p.label, kr, &key_fmt, fg, None)?;
            }
        }

        // Draw subtle diffuser boundary markers for 3/4-zone hardware.
        let starts: &[f32] = match self.zone_count {
            3 => &THREE_ZONE_STARTS,
            4 => &FOUR_ZONE_STARTS,
            _ => &[],
        };
        for &edge in starts {
            let x = ox + edge * PH1671_SCALE * scale;
            canvas.draw_line(
                DipPoint::new(x, oy - 3.0),
                DipPoint::new(x, oy + self.layout_height * scale + 3.0),
                theme.accent.with_alpha(0x66),
                1.0,
                true,
            )?;
        }
        Ok(())
    }
}

const PH1671_SCALE: f32 = 36.0 / 52.0;

fn build_ph1671_placements(include_numpad: bool) -> Vec<KeyCapPlacement> {
    const PITCH: f32 = 64.3;
    const KEY_W: f32 = 52.0;
    const SMALL_W: f32 = 46.0;
    const F_W: f32 = 45.0;
    const ROW_H: f32 = 52.0;
    const F_ROW_H: f32 = 34.0;
    const F_ROW: f32 = 0.0;
    const ROW1: f32 = 48.0;
    const ROW2: f32 = 114.0;
    const ROW3: f32 = 180.0;
    const ROW4: f32 = 246.0;
    const ROW5: f32 = 312.0;
    const NUMPAD_X: [f32; 4] = [967.0, 1025.0, 1082.0, 1139.0];

    let mut out = Vec::with_capacity(96);
    let mut push = |cell: usize,
                    label: &'static str,
                    oem: &'static str,
                    x: f32,
                    y: f32,
                    w: f32,
                    h: f32,
                    emblem: Option<&'static str>| {
        out.push(KeyCapPlacement {
            cell,
            label,
            oem_name: oem,
            bounds: DipRect::new(
                x * PH1671_SCALE,
                y * PH1671_SCALE,
                w * PH1671_SCALE,
                h * PH1671_SCALE,
            ),
            emblem_key: emblem,
        });
    };

    let f_row: &[(usize, &str, &str, f32)] = &[
        (5, "Esc", "ESCAPE", 0.0),
        (11, "F1", "F1", 69.0),
        (17, "F2", "F2", 126.0),
        (23, "F3", "F3", 183.0),
        (29, "F4", "F4", 240.0),
        (35, "F5", "F5", 309.0),
        (41, "F6", "F6", 366.0),
        (47, "F7", "F7", 423.0),
        (53, "F8", "F8", 480.0),
        (59, "F9", "F9", 549.0),
        (65, "F10", "F10", 606.0),
        (71, "F11", "F11", 663.0),
        (77, "F12", "F12", 720.0),
        (83, "PrtSc", "PRINTSCREEN", 789.0),
        (89, "Ins", "INSERT", 846.0),
        (95, "Del", "DELETE", 903.0),
    ];
    for (i, &(c, lbl, oem, x)) in f_row.iter().enumerate() {
        push(
            c,
            lbl,
            oem,
            x,
            F_ROW,
            if i == 0 { 47.0 } else { F_W },
            F_ROW_H,
            None,
        );
    }

    push(4, "`", "`", 0.0, ROW1, 50.0, ROW_H, None);
    let r1: &[(usize, &str)] = &[
        (10, "1"),
        (16, "2"),
        (22, "3"),
        (28, "4"),
        (34, "5"),
        (40, "6"),
        (46, "7"),
        (52, "8"),
        (58, "9"),
        (64, "0"),
        (70, "-"),
        (76, "="),
    ];
    for (i, &(c, lbl)) in r1.iter().enumerate() {
        push(
            c,
            lbl,
            lbl,
            57.0 + i as f32 * PITCH,
            ROW1,
            KEY_W,
            ROW_H,
            None,
        );
    }
    push(82, "Bksp", "BACKSPACE", 828.0, ROW1, 117.0, ROW_H, None);

    push(3, "Tab", "TAB", 0.0, ROW2, 75.0, ROW_H, None);
    let r2: &[(usize, &str)] = &[
        (15, "Q"),
        (21, "W"),
        (27, "E"),
        (33, "R"),
        (39, "T"),
        (45, "Y"),
        (51, "U"),
        (57, "I"),
        (63, "O"),
        (69, "P"),
        (75, "["),
        (81, "]"),
    ];
    for (i, &(c, lbl)) in r2.iter().enumerate() {
        push(
            c,
            lbl,
            lbl,
            87.0 + i as f32 * PITCH,
            ROW2,
            KEY_W,
            ROW_H,
            None,
        );
    }
    push(13, "\\", "\\", 859.0, ROW2, 86.0, ROW_H, None);

    push(2, "Caps", "CAPS LOCK", 0.0, ROW3, 87.0, ROW_H, None);
    let r3: &[(usize, &str)] = &[
        (20, "A"),
        (26, "S"),
        (32, "D"),
        (38, "F"),
        (44, "G"),
        (50, "H"),
        (56, "J"),
        (62, "K"),
        (68, "L"),
        (74, ";"),
        (80, "'"),
    ];
    for (i, &(c, lbl)) in r3.iter().enumerate() {
        push(
            c,
            lbl,
            lbl,
            97.0 + i as f32 * PITCH,
            ROW3,
            KEY_W,
            ROW_H,
            None,
        );
    }
    push(86, "Enter", "ENTER", 805.0, ROW3, 140.0, ROW_H, None);

    push(1, "Shift", "LEFT SHIFT", 0.0, ROW4, 117.0, ROW_H, None);
    let r4: &[(usize, &str)] = &[
        (19, "Z"),
        (25, "X"),
        (31, "C"),
        (37, "V"),
        (43, "B"),
        (49, "N"),
        (55, "M"),
        (61, ","),
        (67, "."),
        (73, "/"),
    ];
    for (i, &(c, lbl)) in r4.iter().enumerate() {
        push(
            c,
            lbl,
            lbl,
            129.0 + i as f32 * PITCH,
            ROW4,
            KEY_W,
            ROW_H,
            None,
        );
    }
    push(85, "Shift", "RIGHT SHIFT", 773.0, ROW4, 112.0, ROW_H, None);
    push(90, "▲", "UP ARROW", 897.0, ROW4, 50.0, ROW_H, None);

    push(0, "Ctrl", "LEFT CONTROL", 0.0, ROW5, KEY_W, ROW_H, None);
    push(6, "Fn", "LEFT FN", PITCH, ROW5, KEY_W, ROW_H, None);
    push(
        12,
        "Win",
        "LEFT WINDOWS",
        PITCH * 2.0,
        ROW5,
        KEY_W,
        ROW_H,
        Some("Key.Windows"),
    );
    push(18, "Alt", "LEFT ALT", PITCH * 3.0, ROW5, KEY_W, ROW_H, None);
    push(24, "Space", "SPACE", 257.0, ROW5, 312.0, ROW_H, None);
    push(60, "Alt Gr", "RIGHT ALT", 580.0, ROW5, KEY_W, ROW_H, None);
    push(
        72,
        "Menu",
        "OPTION",
        580.0 + PITCH,
        ROW5,
        KEY_W,
        ROW_H,
        Some("Key.Menu"),
    );
    push(
        78,
        "Copilot",
        "RIGHT CONTROL",
        709.0,
        ROW5,
        110.0,
        ROW_H,
        Some("Key.Copilot"),
    );
    push(84, "◀", "LEFT ARROW", 832.0, ROW5, 50.0, ROW_H, None);
    push(96, "▼", "DOWN ARROW", 897.0, ROW5, 50.0, ROW_H, None);
    push(102, "▶", "RIGHT ARROW", 961.0, ROW5, 50.0, ROW_H, None);

    if include_numpad {
        push(
            104,
            "Prev",
            "VOLUME DOWN",
            NUMPAD_X[0],
            F_ROW,
            F_W,
            F_ROW_H,
            Some("Key.MediaPrev"),
        );
        push(
            105,
            "Play",
            "VOLUME UP",
            NUMPAD_X[1],
            F_ROW,
            F_W,
            F_ROW_H,
            Some("Key.MediaPlayPause"),
        );
        push(
            103,
            "Next",
            "MUTE",
            NUMPAD_X[2],
            F_ROW,
            F_W,
            F_ROW_H,
            Some("Key.MediaNext"),
        );
        push(
            107,
            "Power",
            "POWER",
            NUMPAD_X[3],
            F_ROW,
            F_W,
            F_ROW_H,
            Some("Key.Power"),
        );

        push(
            106,
            "P",
            "PREDATORSENSE",
            NUMPAD_X[0],
            ROW1,
            SMALL_W,
            ROW_H,
            Some("Brand.PredatorLogo"),
        );
        push(
            112,
            "NumLk",
            "NUMLOCK",
            NUMPAD_X[1],
            ROW1,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            118,
            "/",
            "NUMBER PAD /",
            NUMPAD_X[2],
            ROW1,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            124,
            "*",
            "NUMBER PAD *",
            NUMPAD_X[3],
            ROW1,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            99,
            "7",
            "NUMBER PAD 7",
            NUMPAD_X[0],
            ROW2,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            111,
            "8",
            "NUMBER PAD 8",
            NUMPAD_X[1],
            ROW2,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            117,
            "9",
            "NUMBER PAD 9",
            NUMPAD_X[2],
            ROW2,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            123,
            "-",
            "NUMBER PAD -",
            NUMPAD_X[3],
            ROW2,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            101,
            "4",
            "NUMBER PAD 4",
            NUMPAD_X[0],
            ROW3,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            110,
            "5",
            "NUMBER PAD 5",
            NUMPAD_X[1],
            ROW3,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            116,
            "6",
            "NUMBER PAD 6",
            NUMPAD_X[2],
            ROW3,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            122,
            "+",
            "NUMBER PAD +",
            NUMPAD_X[3],
            ROW3,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            100,
            "1",
            "NUMBER PAD 1",
            NUMPAD_X[0],
            ROW4,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            109,
            "2",
            "NUMBER PAD 2",
            NUMPAD_X[1],
            ROW4,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            115,
            "3",
            "NUMBER PAD 3",
            NUMPAD_X[2],
            ROW4,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            120,
            "Enter",
            "NUMBER PAD ENTER",
            NUMPAD_X[3],
            ROW4,
            SMALL_W,
            ROW5 + ROW_H - ROW4,
            None,
        );
        push(
            108,
            "0",
            "NUMBER PAD 0",
            NUMPAD_X[1],
            ROW5,
            SMALL_W,
            ROW_H,
            None,
        );
        push(
            114,
            ".",
            "NUMBER PAD .",
            NUMPAD_X[2],
            ROW5,
            SMALL_W,
            ROW_H,
            None,
        );
    } else {
        push(
            107,
            "Power",
            "POWER",
            NUMPAD_X[0],
            F_ROW,
            F_W,
            F_ROW_H,
            Some("Key.Power"),
        );
        push(
            106,
            "P",
            "PREDATORSENSE",
            NUMPAD_X[0],
            ROW1,
            SMALL_W,
            ROW_H,
            Some("Brand.PredatorLogo"),
        );
        push(
            105,
            "Play",
            "VOLUME UP",
            NUMPAD_X[0],
            ROW2,
            SMALL_W,
            ROW_H,
            Some("Key.MediaPlayPause"),
        );
        push(
            104,
            "Prev",
            "VOLUME DOWN",
            NUMPAD_X[0],
            ROW3,
            SMALL_W,
            ROW_H,
            Some("Key.MediaPrev"),
        );
        push(
            103,
            "Next",
            "MUTE",
            NUMPAD_X[0],
            ROW4,
            SMALL_W,
            ROW_H,
            Some("Key.MediaNext"),
        );
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_boundaries_match_3_and_4_zone_layouts() {
        let kb4 = RgbKeyboardCanvas::new(4, true);
        assert_eq!(kb4.zone_for_raw_x(100.0), Some(0));
        assert_eq!(kb4.zone_for_raw_x(400.0), Some(1));
        assert_eq!(kb4.zone_for_raw_x(700.0), Some(2));
        assert_eq!(kb4.zone_for_raw_x(1050.0), Some(3));

        let kb3 = RgbKeyboardCanvas::new(3, false);
        assert_eq!(kb3.zone_for_raw_x(100.0), Some(0));
        assert_eq!(kb3.zone_for_raw_x(500.0), Some(1));
        assert_eq!(kb3.zone_for_raw_x(900.0), Some(2));
    }

    #[test]
    fn per_key_paint_and_erase_update_live_buffer() {
        let mut kb = RgbKeyboardCanvas::new(0, true);
        kb.tool = KeyboardEditTool::Paint;
        let rect = DipRect::new(0.0, 0.0, 900.0, 300.0);
        let first = kb.placements()[0].clone();
        let (scale, ox, oy) = kb.fit_transform(rect);
        let pt = DipPoint::new(
            ox + first.bounds.center_x() * scale,
            oy + first.bounds.center_y() * scale,
        );
        let teal = LightingRgb::PREDATOR_TEAL;
        assert_eq!(kb.apply_tool_at(rect, pt, teal), Some(first.cell));
        assert_eq!(kb.cell_color(first.cell), teal);

        kb.tool = KeyboardEditTool::Erase;
        assert_eq!(kb.apply_tool_at(rect, pt, teal), Some(first.cell));
        assert_eq!(kb.cell_color(first.cell), LightingRgb::BLACK);
    }
}
