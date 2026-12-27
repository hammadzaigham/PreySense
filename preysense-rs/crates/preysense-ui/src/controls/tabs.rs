//! Shared `DESIGN.md` tab & mode-tile controls:
//! `LabeledTabSwitcher`, `SegmentedTabs`, `ModeTile`, and `CompactModeTile`.

use crate::dpi::DipRect;
use crate::renderer::{Canvas, RenderError, TextAlign, TextFormatSpec, TextWeight, VerticalAlign};
use crate::theme::{RadiiTokens, Rgba, SpacingTokens, ThemeTokens, TypographyTokens};

use super::primitives::{InteractionState, ThemedIcon, draw_focus_ring};

fn tab_colors(
    st: InteractionState,
    selected: bool,
    idle_bg: Rgba,
    theme: &ThemeTokens,
) -> (Rgba, Rgba) {
    let bg = if st.disabled {
        theme.disabled_control
    } else if st.pressed && !selected {
        theme.button_second
    } else if st.hovered {
        theme.button_hover
    } else {
        idle_bg
    };
    let fg = if st.disabled {
        theme.text_muted
    } else if selected || st.hovered {
        theme.text_primary
    } else {
        theme.text_secondary
    };
    (bg, fg)
}

fn tile_colors(st: InteractionState, theme: &ThemeTokens) -> (Rgba, Rgba) {
    let bg = if st.disabled {
        theme.disabled_control
    } else if st.pressed {
        theme.button_second
    } else if st.hovered {
        theme.button_hover
    } else {
        theme.button_main
    };
    let fg = if st.disabled {
        theme.text_muted
    } else {
        theme.text_primary
    };
    (bg, fg)
}

fn draw_selection_underline(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    color: crate::theme::Rgba,
    opacity: f32,
) -> Result<(), RenderError> {
    if opacity <= 0.001 {
        return Ok(());
    }
    let ul = DipRect::new(
        rect.center_x() - SpacingTokens::UNDERLINE_WIDTH * 0.5,
        rect.bottom() - SpacingTokens::UNDERLINE_HEIGHT - 3.0,
        SpacingTokens::UNDERLINE_WIDTH,
        SpacingTokens::UNDERLINE_HEIGHT,
    );
    let c = color.with_alpha((color.a as f32 * opacity.clamp(0.0, 1.0)).round() as u8);
    canvas.fill_rounded_rect(ul, RadiiTokens::UNDERLINE, c)
}

/// Two-option continuous-track tab switcher (38 DIP high, 22×3 accent underline).
#[derive(Debug, Clone)]
pub struct LabeledTabSwitcher {
    pub left_text: String,
    pub right_text: String,
    pub left_icon: Option<&'static str>,
    pub right_icon: Option<&'static str>,
    pub selected_index: usize,
    pub left_state: InteractionState,
    pub right_state: InteractionState,
}

impl LabeledTabSwitcher {
    pub fn segment_rects(&self, rect: DipRect) -> [DipRect; 2] {
        let half = rect.width * 0.5;
        [
            DipRect::new(
                rect.x,
                rect.y,
                half,
                SpacingTokens::COMPACT_SELECTION_HEIGHT,
            ),
            DipRect::new(
                rect.x + half,
                rect.y,
                half,
                SpacingTokens::COMPACT_SELECTION_HEIGHT,
            ),
        ]
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let track = DipRect::new(
            rect.x,
            rect.y,
            rect.width,
            SpacingTokens::COMPACT_SELECTION_HEIGHT,
        );
        canvas.fill_rounded_rect(track, RadiiTokens::CARD, theme.control_track)?;
        let segs = self.segment_rects(track);
        let items = [
            (
                &self.left_text,
                self.left_icon,
                self.left_state,
                self.selected_index == 0,
            ),
            (
                &self.right_text,
                self.right_icon,
                self.right_state,
                self.selected_index == 1,
            ),
        ];
        let fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Center, VerticalAlign::Center)
        .with_ellipsis(true);
        for (seg, (label, icon, st, selected)) in segs.into_iter().zip(items) {
            let (bg, fg) = tab_colors(st, selected, Rgba::TRANSPARENT, theme);
            if bg.a > 0 {
                canvas.fill_rounded_rect(seg, RadiiTokens::CONTROL, bg)?;
            }
            if let Some(icon_key) = icon {
                let m = canvas
                    .text_cache_mut()
                    .measure_text_spec(label, fmt, seg.width, seg.height, None)?;
                let total_w = 16.0 + 8.0 + m.width;
                let sx = seg.center_x() - total_w * 0.5;
                ThemedIcon::stroke(icon_key).draw(
                    canvas,
                    DipRect::new(sx, seg.center_y() - 8.0, 16.0, 16.0),
                    fg,
                )?;
                let tr = DipRect::new(sx + 24.0, seg.y, m.width + 2.0, seg.height);
                canvas.draw_text_spec(label, tr, fmt, fg, None)?;
            } else {
                canvas.draw_text_spec(label, seg, fmt, fg, None)?;
            }
            draw_selection_underline(canvas, seg, theme.accent, if selected { 1.0 } else { 0.0 })?;
            draw_focus_ring(
                canvas,
                seg,
                RadiiTokens::CONTROL,
                theme,
                st.keyboard_focused,
            )?;
        }
        Ok(())
    }
}

/// Multi-option segmented tabs (38 DIP high; optional 6 DIP gap for Lighting device tabs).
#[derive(Debug, Clone)]
pub struct SegmentedTabs {
    pub labels: Vec<String>,
    pub selected_index: usize,
    pub gap_dip: f32,
    pub states: Vec<InteractionState>,
}

impl SegmentedTabs {
    pub fn new(labels: Vec<String>) -> Self {
        let len = labels.len();
        Self {
            labels,
            selected_index: 0,
            gap_dip: SpacingTokens::SEGMENTED_TAB_GAP,
            states: vec![InteractionState::default(); len],
        }
    }

    pub fn lighting_device_tabs(labels: Vec<String>) -> Self {
        Self::new(labels)
    }

    fn segment_metrics(&self, rect: DipRect) -> (usize, f32) {
        let count = self.labels.len();
        if count == 0 {
            return (0, 0.0);
        }
        let total_gap = self.gap_dip * (count - 1) as f32;
        let w = ((rect.width - total_gap) / count as f32).max(0.0);
        (count, w)
    }

    pub fn segment_rects(&self, rect: DipRect) -> Vec<DipRect> {
        let (count, w) = self.segment_metrics(rect);
        (0..count)
            .map(|i| {
                DipRect::new(
                    rect.x + i as f32 * (w + self.gap_dip),
                    rect.y,
                    w,
                    SpacingTokens::COMPACT_SELECTION_HEIGHT,
                )
            })
            .collect()
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let (count, w) = self.segment_metrics(rect);
        let fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Center, VerticalAlign::Center)
        .with_ellipsis(true);
        for i in 0..count {
            let seg = DipRect::new(
                rect.x + i as f32 * (w + self.gap_dip),
                rect.y,
                w,
                SpacingTokens::COMPACT_SELECTION_HEIGHT,
            );
            let st = self.states.get(i).copied().unwrap_or_default();
            let selected = i == self.selected_index;
            let (bg, fg) = tab_colors(st, selected, theme.button_main, theme);
            canvas.fill_rounded_rect(seg, RadiiTokens::CONTROL, bg)?;
            canvas.draw_text_spec(&self.labels[i], seg, fmt, fg, None)?;
            draw_selection_underline(canvas, seg, theme.accent, if selected { 1.0 } else { 0.0 })?;
            draw_focus_ring(
                canvas,
                seg,
                RadiiTokens::CONTROL,
                theme,
                st.keyboard_focused,
            )?;
        }
        Ok(())
    }
}

/// Performance / GPU mode tile (66 DIP high, icon + label + 5 DIP gap + centered 22×3 underline).
#[derive(Debug, Clone)]
pub struct ModeTile {
    pub label: String,
    pub icon_key: &'static str,
    pub selected: bool,
    pub state: InteractionState,
    pub automation_id: String,
    pub tooltip: Option<String>,
}

impl ModeTile {
    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        self.draw_styled(canvas, rect, theme, locale, None, self.selected)
    }

    pub fn draw_styled(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        bg_override: Option<Rgba>,
        draw_underline: bool,
    ) -> Result<(), RenderError> {
        let tile = DipRect::new(rect.x, rect.y, rect.width, SpacingTokens::MODE_TILE_HEIGHT);
        let (default_bg, fg) = tile_colors(self.state, theme);
        canvas.fill_rounded_rect(
            tile,
            RadiiTokens::CONTROL,
            bg_override.unwrap_or(default_bg),
        )?;
        // Center icon (18), gap (4), label (16), gap (5), underline (3) as a group.
        let group_h = 18.0 + 4.0 + 16.0 + 5.0 + SpacingTokens::UNDERLINE_HEIGHT;
        let top = tile.center_y() - group_h * 0.5;
        ThemedIcon::stroke(self.icon_key).draw(
            canvas,
            DipRect::new(tile.center_x() - 9.0, top, 18.0, 18.0),
            fg,
        )?;
        let fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_TILE,
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Center, VerticalAlign::Center)
        .with_ellipsis(true);
        canvas.draw_text_spec(
            &self.label,
            DipRect::new(tile.x + 6.0, top + 22.0, (tile.width - 12.0).max(0.0), 16.0),
            fmt,
            fg,
            None,
        )?;
        let ul_y = top + 22.0 + 16.0 + 5.0;
        let ul = DipRect::new(
            tile.center_x() - SpacingTokens::UNDERLINE_WIDTH * 0.5,
            ul_y,
            SpacingTokens::UNDERLINE_WIDTH,
            SpacingTokens::UNDERLINE_HEIGHT,
        );
        if draw_underline {
            canvas.fill_rounded_rect(ul, RadiiTokens::UNDERLINE, theme.accent)?;
        }
        draw_focus_ring(
            canvas,
            tile,
            RadiiTokens::CONTROL,
            theme,
            self.state.keyboard_focused,
        )
    }

    /// Returns the indicator underline rect for `tile` so views can animate it horizontally.
    pub fn underline_rect(rect: DipRect) -> DipRect {
        let tile = DipRect::new(rect.x, rect.y, rect.width, SpacingTokens::MODE_TILE_HEIGHT);
        let group_h = 18.0 + 4.0 + 16.0 + 5.0 + SpacingTokens::UNDERLINE_HEIGHT;
        let top = tile.center_y() - group_h * 0.5;
        let ul_y = top + 22.0 + 16.0 + 5.0;
        DipRect::new(
            tile.center_x() - SpacingTokens::UNDERLINE_WIDTH * 0.5,
            ul_y,
            SpacingTokens::UNDERLINE_WIDTH,
            SpacingTokens::UNDERLINE_HEIGHT,
        )
    }
}

/// Compact text-only Dashboard selector (38 DIP high, independently centered text + underline).
#[derive(Debug, Clone)]
pub struct CompactModeTile {
    pub label: String,
    pub selected: bool,
    pub state: InteractionState,
    pub automation_id: String,
}

impl CompactModeTile {
    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let tile = DipRect::new(
            rect.x,
            rect.y,
            rect.width,
            SpacingTokens::COMPACT_SELECTION_HEIGHT,
        );
        let (bg, fg) = tile_colors(self.state, theme);
        canvas.fill_rounded_rect(tile, RadiiTokens::CONTROL, bg)?;
        let fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_TILE,
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Center, VerticalAlign::Center)
        .with_ellipsis(true);
        canvas.draw_text_spec(
            &self.label,
            DipRect::new(
                tile.x + 6.0,
                tile.y,
                (tile.width - 12.0).max(0.0),
                tile.height,
            ),
            fmt,
            fg,
            None,
        )?;
        draw_selection_underline(
            canvas,
            tile,
            theme.accent,
            if self.selected { 1.0 } else { 0.0 },
        )?;
        draw_focus_ring(
            canvas,
            tile,
            RadiiTokens::CONTROL,
            theme,
            self.state.keyboard_focused,
        )
    }
}
