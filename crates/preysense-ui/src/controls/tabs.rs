//! Shared `DESIGN.md` tab & mode-tile controls:
//! `LabeledTabSwitcher`, `SegmentedTabs`, `ModeTile`, and `CompactModeTile`.

use std::time::Instant;

use crate::dpi::{DipPoint, DipRect};
use crate::motion::{
    AnimatedProperty, MotionEngine, TrackKey, anchor_scale_translate_matrix, control_child_node_id,
};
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

    pub fn underline_x_for(&self, rect: DipRect, index: usize) -> f32 {
        let segs = self.segment_rects(rect);
        let seg = segs[index.min(1)];
        seg.center_x() - SpacingTokens::UNDERLINE_WIDTH * 0.5
    }

    /// Slides the `22×3` active indicator underline (`150 ms` ease-out).
    pub fn animate_selection(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        rect: DipRect,
        prev_selected: usize,
        now: Instant,
    ) {
        if prev_selected != self.selected_index {
            let from_x = self.underline_x_for(rect, prev_selected);
            let target_x = self.underline_x_for(rect, self.selected_index);
            motion.trigger_indicator_slide(node_id, from_x, target_x, now);
        }
    }

    /// Animates segment press scale (`85 ms` `0.97`) and hover color (`120 ms` ease-out).
    pub fn animate_segment_interaction(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        index: usize,
        prev: InteractionState,
        theme: &ThemeTokens,
        now: Instant,
    ) {
        let child_id = control_child_node_id(node_id, index);
        let next = if index == 0 {
            self.left_state
        } else {
            self.right_state
        };
        if next.disabled {
            motion.cancel_node(child_id);
            return;
        }
        let selected = index == self.selected_index;
        let (from_bg, _) = tab_colors(prev, selected, Rgba::TRANSPARENT, theme);
        let (to_bg, _) = tab_colors(next, selected, Rgba::TRANSPARENT, theme);
        if from_bg != to_bg {
            motion.trigger_hover_color(child_id, from_bg, to_bg, now);
        }
        if prev.pressed != next.pressed || prev.disabled != next.disabled {
            motion.trigger_press_scale(child_id, next.pressed, next.disabled, now);
        }
    }

    /// Centralized tab synchronizer: animates both the active selection underline
    /// and per-segment hover/press transitions without caller-side state tracking.
    pub fn sync_motion(
        &self,
        motion: &mut MotionEngine,
        rect: DipRect,
        node_id: u64,
        theme: &ThemeTokens,
        now: Instant,
    ) {
        let target_x = self.underline_x_for(rect, self.selected_index);
        motion.sync_tab_selection(node_id, self.selected_index, target_x, now);
        for (i, st) in [self.left_state, self.right_state].into_iter().enumerate() {
            let selected = i == self.selected_index;
            let (bg, _) = tab_colors(st, selected, Rgba::TRANSPARENT, theme);
            motion.sync_button(
                control_child_node_id(node_id, i),
                bg,
                st.pressed,
                st.disabled,
                None,
                now,
            );
        }
    }

    pub fn indicator_x(&self, rect: DipRect, motion: &MotionEngine, node_id: u64) -> f32 {
        motion
            .indicator_x(node_id)
            .unwrap_or_else(|| self.underline_x_for(rect, self.selected_index))
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        self.draw_inner(canvas, rect, theme, locale, None)
    }

    /// Draws the switcher with sliding `150 ms` underline, hover tint, and press scale.
    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        self.draw_inner(canvas, rect, theme, locale, Some((motion, node_id)))
    }

    fn draw_inner(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion_ctx: Option<(&MotionEngine, u64)>,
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
        let sliding_ul_x = motion_ctx.and_then(|(motion, node_id)| motion.indicator_x(node_id));
        for (i, (seg, (label, icon, st, selected))) in segs.into_iter().zip(items).enumerate() {
            let (default_bg, fg) = tab_colors(st, selected, Rgba::TRANSPARENT, theme);
            let (bg, scale) = if let Some((motion, node_id)) = motion_ctx {
                let child_id = control_child_node_id(node_id, i);
                (
                    motion
                        .current_color(TrackKey::new(child_id, AnimatedProperty::Background))
                        .unwrap_or(default_bg),
                    motion.press_scale(child_id, st.pressed, st.disabled),
                )
            } else {
                (default_bg, 1.0)
            };
            let scaled = (scale - 1.0).abs() > 0.0005;
            if scaled {
                canvas.push_transform(anchor_scale_translate_matrix(
                    seg.center_x(),
                    seg.center_y(),
                    scale,
                    0.0,
                ));
            }
            let res = (|| -> Result<(), RenderError> {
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
                if sliding_ul_x.is_none() {
                    draw_selection_underline(
                        canvas,
                        seg,
                        theme.accent,
                        if selected { 1.0 } else { 0.0 },
                    )?;
                }
                draw_focus_ring(
                    canvas,
                    seg,
                    RadiiTokens::CONTROL,
                    theme,
                    st.effective().keyboard_focused,
                )
            })();
            if scaled {
                canvas.pop_transform();
            }
            res?;
        }
        if let Some((motion, node_id)) = motion_ctx
            && let Some(ul) = motion.indicator_rect(
                node_id,
                track.bottom() - SpacingTokens::UNDERLINE_HEIGHT - 3.0,
                SpacingTokens::UNDERLINE_WIDTH,
                SpacingTokens::UNDERLINE_HEIGHT,
            )
        {
            canvas.fill_rounded_rect(ul, RadiiTokens::UNDERLINE, theme.accent)?;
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

    fn segment_metrics_for(rect: DipRect, count: usize, gap_dip: f32) -> f32 {
        if count == 0 {
            return 0.0;
        }
        let total_gap = gap_dip * (count - 1) as f32;
        ((rect.width - total_gap) / count as f32).max(0.0)
    }

    /// Allocation-free rect for one segment in a `count`-way segmented control.
    pub fn segment_rect_at(
        rect: DipRect,
        count: usize,
        gap_dip: f32,
        index: usize,
    ) -> Option<DipRect> {
        if index >= count {
            return None;
        }
        let w = Self::segment_metrics_for(rect, count, gap_dip);
        Some(DipRect::new(
            rect.x + index as f32 * (w + gap_dip),
            rect.y,
            w,
            SpacingTokens::COMPACT_SELECTION_HEIGHT,
        ))
    }

    /// Allocation-free hit test for a `count`-way segmented control.
    pub fn segment_at(rect: DipRect, count: usize, gap_dip: f32, pt: DipPoint) -> Option<usize> {
        if count == 0 || !rect.contains(pt) {
            return None;
        }
        let w = Self::segment_metrics_for(rect, count, gap_dip);
        (0..count).find(|&i| {
            DipRect::new(
                rect.x + i as f32 * (w + gap_dip),
                rect.y,
                w,
                SpacingTokens::COMPACT_SELECTION_HEIGHT,
            )
            .contains(pt)
        })
    }

    /// Allocation-free underline origin X for segment `index`.
    pub fn underline_x_at(rect: DipRect, count: usize, gap_dip: f32, index: usize) -> Option<f32> {
        if index >= count {
            return None;
        }
        let w = Self::segment_metrics_for(rect, count, gap_dip);
        let cx = rect.x + index as f32 * (w + gap_dip) + w * 0.5;
        Some(cx - SpacingTokens::UNDERLINE_WIDTH * 0.5)
    }

    /// Cancels per-segment hover/press tracks when the pointer leaves the control.
    pub fn cancel_segment_interactions(motion: &mut MotionEngine, node_id: u64, count: usize) {
        for i in 0..count {
            motion.cancel_node(control_child_node_id(node_id, i));
        }
    }

    /// Allocation-free selection sync for programmatic changes (resets, mode switches).
    pub fn sync_selection_at(
        motion: &mut MotionEngine,
        rect: DipRect,
        count: usize,
        gap_dip: f32,
        node_id: u64,
        selected_index: usize,
        now: Instant,
    ) {
        if let Some(target_x) = Self::underline_x_at(rect, count, gap_dip, selected_index) {
            motion.sync_tab_selection(node_id, selected_index, target_x, now);
        }
    }

    /// Allocation-free synchronizer for selection underline and per-segment button motion.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_motion_states(
        motion: &mut MotionEngine,
        rect: DipRect,
        gap_dip: f32,
        node_id: u64,
        selected_index: usize,
        states: &[InteractionState],
        idle_bg: Rgba,
        theme: &ThemeTokens,
        now: Instant,
    ) {
        Self::sync_selection_at(
            motion,
            rect,
            states.len(),
            gap_dip,
            node_id,
            selected_index,
            now,
        );
        for (i, &st) in states.iter().enumerate() {
            let selected = i == selected_index;
            let (bg, _) = tab_colors(st, selected, idle_bg, theme);
            motion.sync_button(
                control_child_node_id(node_id, i),
                bg,
                st.pressed,
                st.disabled,
                None,
                now,
            );
        }
    }

    fn segment_metrics(&self, rect: DipRect) -> (usize, f32) {
        let count = self.labels.len();
        (
            count,
            Self::segment_metrics_for(rect, count, self.gap_dip),
        )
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

    pub fn underline_x_for(&self, rect: DipRect, index: usize) -> Option<f32> {
        Self::underline_x_at(rect, self.labels.len(), self.gap_dip, index)
    }

    /// Slides the `22×3` active indicator underline (`150 ms` ease-out).
    pub fn animate_selection(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        rect: DipRect,
        prev_selected: usize,
        now: Instant,
    ) {
        if prev_selected != self.selected_index
            && let (Some(from_x), Some(target_x)) = (
                self.underline_x_for(rect, prev_selected),
                self.underline_x_for(rect, self.selected_index),
            )
        {
            motion.trigger_indicator_slide(node_id, from_x, target_x, now);
        }
    }

    /// Animates segment press scale (`85 ms` `0.97`) and hover color (`120 ms` ease-out).
    pub fn animate_segment_interaction(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        index: usize,
        prev: InteractionState,
        theme: &ThemeTokens,
        now: Instant,
    ) {
        let child_id = control_child_node_id(node_id, index);
        let next = self.states.get(index).copied().unwrap_or_default();
        if next.disabled {
            motion.cancel_node(child_id);
            return;
        }
        let selected = index == self.selected_index;
        let (from_bg, _) = tab_colors(prev, selected, theme.button_main, theme);
        let (to_bg, _) = tab_colors(next, selected, theme.button_main, theme);
        if from_bg != to_bg {
            motion.trigger_hover_color(child_id, from_bg, to_bg, now);
        }
        if prev.pressed != next.pressed || prev.disabled != next.disabled {
            motion.trigger_press_scale(child_id, next.pressed, next.disabled, now);
        }
    }

    /// Centralized tab synchronizer: animates both the active selection underline
    /// and per-segment hover/press transitions without caller-side state tracking.
    pub fn sync_motion(
        &self,
        motion: &mut MotionEngine,
        rect: DipRect,
        node_id: u64,
        idle_bg: Rgba,
        theme: &ThemeTokens,
        now: Instant,
    ) {
        if let Some(target_x) = self.underline_x_for(rect, self.selected_index) {
            motion.sync_tab_selection(node_id, self.selected_index, target_x, now);
        }
        for i in 0..self.labels.len() {
            let st = self.states.get(i).copied().unwrap_or_default();
            let selected = i == self.selected_index;
            let (bg, _) = tab_colors(st, selected, idle_bg, theme);
            motion.sync_button(
                control_child_node_id(node_id, i),
                bg,
                st.pressed,
                st.disabled,
                None,
                now,
            );
        }
    }

    pub fn indicator_x(&self, rect: DipRect, motion: &MotionEngine, node_id: u64) -> Option<f32> {
        motion
            .indicator_x(node_id)
            .or_else(|| self.underline_x_for(rect, self.selected_index))
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        self.draw_inner(canvas, rect, theme, locale, None)
    }

    /// Draws the segmented tabs with sliding `150 ms` underline, hover tint, and press scale.
    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        self.draw_inner(canvas, rect, theme, locale, Some((motion, node_id)))
    }

    fn draw_inner(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion_ctx: Option<(&MotionEngine, u64)>,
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
        let sliding_ul_x = motion_ctx.and_then(|(motion, node_id)| motion.indicator_x(node_id));
        for i in 0..count {
            let seg = DipRect::new(
                rect.x + i as f32 * (w + self.gap_dip),
                rect.y,
                w,
                SpacingTokens::COMPACT_SELECTION_HEIGHT,
            );
            let st = self.states.get(i).copied().unwrap_or_default();
            let selected = i == self.selected_index;
            let (default_bg, fg) = tab_colors(st, selected, theme.button_main, theme);
            let (bg, scale) = if let Some((motion, node_id)) = motion_ctx {
                let child_id = control_child_node_id(node_id, i);
                (
                    motion
                        .current_color(TrackKey::new(child_id, AnimatedProperty::Background))
                        .unwrap_or(default_bg),
                    motion.press_scale(child_id, st.pressed, st.disabled),
                )
            } else {
                (default_bg, 1.0)
            };
            let scaled = (scale - 1.0).abs() > 0.0005;
            if scaled {
                canvas.push_transform(anchor_scale_translate_matrix(
                    seg.center_x(),
                    seg.center_y(),
                    scale,
                    0.0,
                ));
            }
            let res = (|| -> Result<(), RenderError> {
                canvas.fill_rounded_rect(seg, RadiiTokens::CONTROL, bg)?;
                canvas.draw_text_spec(&self.labels[i], seg, fmt, fg, None)?;
                if sliding_ul_x.is_none() {
                    draw_selection_underline(
                        canvas,
                        seg,
                        theme.accent,
                        if selected { 1.0 } else { 0.0 },
                    )?;
                }
                draw_focus_ring(
                    canvas,
                    seg,
                    RadiiTokens::CONTROL,
                    theme,
                    st.effective().keyboard_focused,
                )
            })();
            if scaled {
                canvas.pop_transform();
            }
            res?;
        }
        if let Some((motion, node_id)) = motion_ctx
            && let Some(ul) = motion.indicator_rect(
                node_id,
                rect.y + SpacingTokens::COMPACT_SELECTION_HEIGHT
                    - SpacingTokens::UNDERLINE_HEIGHT
                    - 3.0,
                SpacingTokens::UNDERLINE_WIDTH,
                SpacingTokens::UNDERLINE_HEIGHT,
            )
        {
            canvas.fill_rounded_rect(ul, RadiiTokens::UNDERLINE, theme.accent)?;
        }
        Ok(())
    }

    /// Draws the tabs inside a unified `LabeledTabSwitcher`-style track container
    /// (`control_track` fill, `CARD` radius, centered `16 DIP` Lucide icon + label,
    /// transparent idle segments, and `22×3` accent underline under the active tab).
    pub fn draw_track_with_icons(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        icons: &[Option<&'static str>],
    ) -> Result<(), RenderError> {
        self.draw_track_with_icons_inner(canvas, rect, theme, locale, icons, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_track_with_icons_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        icons: &[Option<&'static str>],
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        self.draw_track_with_icons_inner(canvas, rect, theme, locale, icons, Some((motion, node_id)))
    }

    fn draw_track_with_icons_inner(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        icons: &[Option<&'static str>],
        motion_ctx: Option<(&MotionEngine, u64)>,
    ) -> Result<(), RenderError> {
        let count = self.labels.len();
        if count == 0 {
            return Ok(());
        }
        let track = DipRect::new(
            rect.x,
            rect.y,
            rect.width,
            SpacingTokens::COMPACT_SELECTION_HEIGHT,
        );
        canvas.fill_rounded_rect(track, RadiiTokens::CARD, theme.control_track)?;
        let seg_w = track.width / count as f32;
        let fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Center, VerticalAlign::Center)
        .with_ellipsis(true);
        let sliding_ul_x = motion_ctx.and_then(|(motion, node_id)| motion.indicator_x(node_id));
        for i in 0..count {
            let seg = DipRect::new(track.x + i as f32 * seg_w, track.y, seg_w, track.height);
            let st = self.states.get(i).copied().unwrap_or_default();
            let selected = i == self.selected_index;
            let (default_bg, fg) = tab_colors(st, selected, Rgba::TRANSPARENT, theme);
            let (bg, scale) = if let Some((motion, node_id)) = motion_ctx {
                let child_id = control_child_node_id(node_id, i);
                (
                    motion
                        .current_color(TrackKey::new(child_id, AnimatedProperty::Background))
                        .unwrap_or(default_bg),
                    motion.press_scale(child_id, st.pressed, st.disabled),
                )
            } else {
                (default_bg, 1.0)
            };
            let scaled = (scale - 1.0).abs() > 0.0005;
            if scaled {
                canvas.push_transform(anchor_scale_translate_matrix(
                    seg.center_x(),
                    seg.center_y(),
                    scale,
                    0.0,
                ));
            }
            let res = (|| -> Result<(), RenderError> {
                if bg.a > 0 {
                    canvas.fill_rounded_rect(seg, RadiiTokens::CONTROL, bg)?;
                }
                if let Some(icon_key) = icons.get(i).copied().flatten() {
                    let m = canvas
                        .text_cache_mut()
                        .measure_text_spec(&self.labels[i], fmt, seg.width, seg.height, None)?;
                    let total_w = 16.0 + 8.0 + m.width;
                    let sx = seg.center_x() - total_w * 0.5;
                    ThemedIcon::stroke(icon_key).draw(
                        canvas,
                        DipRect::new(sx, seg.center_y() - 8.0, 16.0, 16.0),
                        fg,
                    )?;
                    let tr = DipRect::new(sx + 24.0, seg.y, m.width + 2.0, seg.height);
                    canvas.draw_text_spec(&self.labels[i], tr, fmt, fg, None)?;
                } else {
                    canvas.draw_text_spec(&self.labels[i], seg, fmt, fg, None)?;
                }
                if sliding_ul_x.is_none() {
                    draw_selection_underline(
                        canvas,
                        seg,
                        theme.accent,
                        if selected { 1.0 } else { 0.0 },
                    )?;
                }
                draw_focus_ring(
                    canvas,
                    seg,
                    RadiiTokens::CONTROL,
                    theme,
                    st.effective().keyboard_focused,
                )
            })();
            if scaled {
                canvas.pop_transform();
            }
            res?;
        }
        if let Some((motion, node_id)) = motion_ctx
            && let Some(ul) = motion.indicator_rect(
                node_id,
                track.bottom() - SpacingTokens::UNDERLINE_HEIGHT - 3.0,
                SpacingTokens::UNDERLINE_WIDTH,
                SpacingTokens::UNDERLINE_HEIGHT,
            )
        {
            canvas.fill_rounded_rect(ul, RadiiTokens::UNDERLINE, theme.accent)?;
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
    /// Triggers press scale (`85 ms` `0.97`) and hover color (`120 ms` ease-out).
    pub fn animate_interaction(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        prev: InteractionState,
        theme: &ThemeTokens,
        now: Instant,
    ) {
        if self.state.disabled {
            motion.cancel_node(node_id);
            return;
        }
        let (from_bg, _) = tile_colors(prev, theme);
        let (to_bg, _) = tile_colors(self.state, theme);
        if from_bg != to_bg {
            motion.trigger_hover_color(node_id, from_bg, to_bg, now);
        }
        if prev.pressed != self.state.pressed || prev.disabled != self.state.disabled {
            motion.trigger_press_scale(node_id, self.state.pressed, self.state.disabled, now);
        }
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        self.draw_styled(canvas, rect, theme, locale, None, self.selected)
    }

    /// Draws the tile using `MotionEngine` hover color and `0.97` press scale.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        node_id: u64,
        draw_underline: bool,
    ) -> Result<(), RenderError> {
        let bg_override =
            motion.current_color(TrackKey::new(node_id, AnimatedProperty::Background));
        let scale = motion.press_scale(node_id, self.state.pressed, self.state.disabled);
        let tile = DipRect::new(rect.x, rect.y, rect.width, SpacingTokens::MODE_TILE_HEIGHT);
        let scaled = (scale - 1.0).abs() > 0.0005;
        if scaled {
            canvas.push_transform(anchor_scale_translate_matrix(
                tile.center_x(),
                tile.center_y(),
                scale,
                0.0,
            ));
        }
        let res = self.draw_styled(canvas, rect, theme, locale, bg_override, draw_underline);
        if scaled {
            canvas.pop_transform();
        }
        res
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
            self.state.effective().keyboard_focused,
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
    /// Triggers press scale (`85 ms` `0.97`) and hover color (`120 ms` ease-out).
    pub fn animate_interaction(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        prev: InteractionState,
        theme: &ThemeTokens,
        now: Instant,
    ) {
        if self.state.disabled {
            motion.cancel_node(node_id);
            return;
        }
        let (from_bg, _) = tile_colors(prev, theme);
        let (to_bg, _) = tile_colors(self.state, theme);
        if from_bg != to_bg {
            motion.trigger_hover_color(node_id, from_bg, to_bg, now);
        }
        if prev.pressed != self.state.pressed || prev.disabled != self.state.disabled {
            motion.trigger_press_scale(node_id, self.state.pressed, self.state.disabled, now);
        }
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        self.draw_inner(canvas, rect, theme, locale, None, 1.0, self.selected)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        node_id: u64,
        draw_underline: bool,
    ) -> Result<(), RenderError> {
        let bg_override =
            motion.current_color(TrackKey::new(node_id, AnimatedProperty::Background));
        let scale = motion.press_scale(node_id, self.state.pressed, self.state.disabled);
        self.draw_inner(
            canvas,
            rect,
            theme,
            locale,
            bg_override,
            scale,
            draw_underline,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_inner(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        bg_override: Option<Rgba>,
        scale: f32,
        draw_underline: bool,
    ) -> Result<(), RenderError> {
        let tile = DipRect::new(
            rect.x,
            rect.y,
            rect.width,
            SpacingTokens::COMPACT_SELECTION_HEIGHT,
        );
        let scaled = (scale - 1.0).abs() > 0.0005;
        if scaled {
            canvas.push_transform(anchor_scale_translate_matrix(
                tile.center_x(),
                tile.center_y(),
                scale,
                0.0,
            ));
        }
        let (default_bg, fg) = tile_colors(self.state, theme);
        let res = (|| -> Result<(), RenderError> {
            canvas.fill_rounded_rect(
                tile,
                RadiiTokens::CONTROL,
                bg_override.unwrap_or(default_bg),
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
                if draw_underline { 1.0 } else { 0.0 },
            )?;
            draw_focus_ring(
                canvas,
                tile,
                RadiiTokens::CONTROL,
                theme,
                self.state.keyboard_focused,
            )
        })();
        if scaled {
            canvas.pop_transform();
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labeled_and_segmented_tabs_slide_indicator_and_settle_idle() {
        let mut motion = MotionEngine::new(true);
        let t0 = Instant::now();
        let rect = DipRect::new(0.0, 0.0, 200.0, 38.0);

        let labeled = LabeledTabSwitcher {
            left_text: "Software".into(),
            right_text: "Firmware".into(),
            left_icon: None,
            right_icon: None,
            selected_index: 1,
            left_state: InteractionState::default(),
            right_state: InteractionState::default(),
        };
        labeled.animate_selection(&mut motion, 200, rect, 0, t0);
        let start_x = labeled.underline_x_for(rect, 0);
        let end_x = labeled.underline_x_for(rect, 1);
        let _ = motion.tick(t0 + std::time::Duration::from_millis(75));
        let mid_x = labeled.indicator_x(rect, &motion, 200);
        assert!(mid_x > start_x && mid_x < end_x);
        let _ = motion.tick(t0 + crate::motion::DURATION_SELECTION);
        assert_eq!(labeled.indicator_x(rect, &motion, 200), end_x);
        assert!(motion.is_idle());

        let mut seg = SegmentedTabs::new(vec!["A".into(), "B".into(), "C".into()]);
        seg.selected_index = 2;
        seg.animate_selection(&mut motion, 201, rect, 0, t0);
        let s0 = seg.underline_x_for(rect, 0).unwrap();
        let s2 = seg.underline_x_for(rect, 2).unwrap();
        let _ = motion.tick(t0 + std::time::Duration::from_millis(75));
        let s_mid = seg.indicator_x(rect, &motion, 201).unwrap();
        assert!(s_mid > s0 && s_mid < s2);
        let _ = motion.tick(t0 + crate::motion::DURATION_SELECTION);
        assert_eq!(seg.indicator_x(rect, &motion, 201), Some(s2));
        assert!(motion.is_idle());
    }

    #[test]
    fn mode_tile_press_and_hover_settle_cleanly_and_ignore_disabled() {
        let mut motion = MotionEngine::new(true);
        let theme = ThemeTokens::default();
        let t0 = Instant::now();
        let tile = ModeTile {
            label: "Balanced".into(),
            icon_key: "Lucide.Scale",
            selected: true,
            state: InteractionState {
                hovered: true,
                pressed: true,
                disabled: false,
                keyboard_focused: false,
            },
            automation_id: "BtnMode".into(),
            tooltip: None,
        };
        tile.animate_interaction(&mut motion, 300, InteractionState::default(), &theme, t0);
        let _ = motion.tick(t0 + crate::motion::DURATION_PRESS);
        assert!((motion.press_scale(300, true, false) - crate::motion::PRESS_SCALE).abs() < 0.0005);
        assert!(
            motion.has_active_for_node(300),
            "hover color should still be running until 120ms"
        );
        let _ = motion.tick(t0 + crate::motion::DURATION_HOVER);
        assert!(motion.is_idle());

        let mut disabled_tile = tile.clone();
        disabled_tile.state.disabled = true;
        disabled_tile.animate_interaction(
            &mut motion,
            301,
            InteractionState::default(),
            &theme,
            t0,
        );
        assert_eq!(motion.press_scale(301, true, true), 1.0);
    }
}
