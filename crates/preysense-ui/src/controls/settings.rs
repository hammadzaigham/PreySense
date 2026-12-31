//! Shared settings rows matching `SettingSwitchRow`, `RectangularSwitch`,
//! `SettingDropdownRow`, `SettingSliderRow`, `CpuPowerLimitSliderRow`,
//! `CpuFrequencySliderRow`, `SettingActionRow`, `SettingValueRow`, and
//! `SettingProgressIndicator`.

use core::fmt::Write as _;
use std::time::Instant;

use crate::controls::StackText;
use crate::dpi::{DipPoint, DipRect, Thickness};
use crate::motion::{
    AnimatedProperty, DURATION_HOVER, DURATION_PRESS, Easing, MotionEngine, POPUP_ENTER_OFFSET_Y,
    POPUP_ENTER_SCALE, SliderDebounceState, TrackKey, anchor_scale_translate_matrix,
};
use crate::renderer::{Canvas, RenderError, TextAlign, TextFormatSpec, TextWeight, VerticalAlign};
use crate::theme::{RadiiTokens, Rgba, SpacingTokens, ThemeTokens, TypographyTokens};
use preysense_platform::windows::Foundation::Numerics::Matrix3x2;

use super::primitives::{
    Button, ButtonVariant, InteractionState, ScrollViewState, ThemedIcon, draw_focus_ring,
};

/// Shared window-clamped, scrollable, trigger-anchored dropdown popup geometry and renderer
/// reused across every PreySense window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DropdownPopup {
    pub rect: DipRect,
    pub item_height: f32,
    pub count: usize,
    pub opens_above: bool,
    pub scroll_y: f32,
    pub content_height: f32,
}

impl DropdownPopup {
    pub const PAD: f32 = 5.0;
    pub const DEFAULT_ITEM_HEIGHT: f32 = 26.0;
    pub const MIN_ITEM_HEIGHT: f32 = 24.0;
    pub const MAX_VISIBLE_ITEMS: usize = 10;
    pub const ANCHOR_GAP: f32 = 4.0;
    pub const EDGE_MARGIN: f32 = 6.0;

    /// Estimates popup width from the longest item label, clamped to `[min_width, max_width]`.
    pub fn estimate_width<S: AsRef<str>>(items: &[S], min_width: f32, max_width: f32) -> f32 {
        let longest = items
            .iter()
            .map(|item| {
                item.as_ref()
                    .chars()
                    .map(|ch| match ch {
                        'i' | 'l' | ' ' | '.' => 0.34,
                        'W' | 'M' | 'w' | 'm' => 0.94,
                        _ if ch.is_ascii() => 0.60,
                        _ => 1.0,
                    })
                    .sum::<f32>()
                    * TypographyTokens::FONT_SIZE_CONTROL
            })
            .fold(0.0, f32::max);
        // Reserve room for Apple-style leading checkmark (22 DIP), right padding, and thin overlay scrollbar.
        (longest + 54.0)
            .max(min_width)
            .min(max_width.max(min_width))
    }

    /// Computes a window-clamped popup positioned below `anchor` when space permits,
    /// flipping above `anchor` (`opens_above = true`) otherwise, and enabling smooth
    /// internal scrolling when the list exceeds the available room.
    pub fn compute(
        anchor: DipRect,
        bounds: DipRect,
        top_inset: f32,
        min_width: f32,
        count: usize,
        scroll_y: f32,
    ) -> Self {
        let min_top = bounds.y + top_inset + Self::ANCHOR_GAP;
        let max_bottom = (bounds.bottom() - Self::EDGE_MARGIN).max(min_top + 32.0);
        let max_w = (bounds.width - Self::EDGE_MARGIN * 2.0).max(80.0);
        let width = min_width.min(max_w);
        let x = anchor
            .right()
            .min(bounds.right() - Self::EDGE_MARGIN)
            .max(bounds.x + Self::EDGE_MARGIN + width)
            - width;
        let x = x.clamp(
            bounds.x + Self::EDGE_MARGIN,
            (bounds.right() - Self::EDGE_MARGIN - width).max(bounds.x + Self::EDGE_MARGIN),
        );

        let item_height = Self::DEFAULT_ITEM_HEIGHT;
        let content_height = count as f32 * item_height;
        let max_menu_h = Self::PAD * 2.0 + Self::MAX_VISIBLE_ITEMS as f32 * item_height;
        let desired_h = (content_height + Self::PAD * 2.0).min(max_menu_h);

        let below_y = anchor.bottom() + Self::ANCHOR_GAP;
        let room_below = (max_bottom - below_y).max(0.0);
        let room_above = (anchor.y - Self::ANCHOR_GAP - min_top).max(0.0);

        // Prefer opening downward when the full list fits below. If it does NOT fit below
        // and DOES fit above, flip upward so users never hit a clipped item or a nearly
        // full-height scrollbar. Otherwise stay below with internal scrolling when at least
        // 3 items fit.
        let min_usable_below =
            desired_h.min(Self::PAD * 2.0 + Self::DEFAULT_ITEM_HEIGHT * 3.0);
        let opens_above = (room_below < desired_h && room_above >= desired_h)
            || (room_below < desired_h
                && room_below < min_usable_below
                && room_above >= room_below + Self::DEFAULT_ITEM_HEIGHT);
        let avail_room = if opens_above { room_above } else { room_below };
        let height = if avail_room >= Self::PAD * 2.0 + Self::MIN_ITEM_HEIGHT {
            desired_h.min(avail_room)
        } else {
            desired_h.min((max_bottom - min_top).max(Self::PAD * 2.0 + Self::MIN_ITEM_HEIGHT))
        };

        let y = if opens_above {
            (anchor.y - Self::ANCHOR_GAP - height).max(min_top)
        } else if below_y + height <= max_bottom {
            below_y
        } else {
            (max_bottom - height).max(min_top)
        };

        let inner_h = (height - Self::PAD * 2.0).max(0.0);
        let max_scroll = (content_height - inner_h).max(0.0);
        Self {
            rect: DipRect::new(x, y, width, height),
            item_height,
            count,
            opens_above,
            scroll_y: scroll_y.clamp(0.0, max_scroll),
            content_height,
        }
    }

    pub fn inner_rect(&self) -> DipRect {
        DipRect::new(
            self.rect.x + Self::PAD,
            self.rect.y + Self::PAD,
            (self.rect.width - Self::PAD * 2.0).max(0.0),
            (self.rect.height - Self::PAD * 2.0).max(0.0),
        )
    }

    pub fn max_scroll(&self) -> f32 {
        (self.content_height - self.inner_rect().height).max(0.0)
    }

    pub fn row_rect(&self, index: usize) -> DipRect {
        let inner = self.inner_rect();
        DipRect::new(
            inner.x,
            inner.y + index as f32 * self.item_height - self.scroll_y,
            inner.width,
            self.item_height,
        )
    }

    pub fn hit(&self, pt: DipPoint) -> Option<usize> {
        let inner = self.inner_rect();
        if !inner.contains(pt) || self.count == 0 {
            return None;
        }
        let idx = ((pt.y - inner.y + self.scroll_y) / self.item_height).floor() as isize;
        if idx >= 0 && (idx as usize) < self.count {
            Some(idx as usize)
        } else {
            None
        }
    }

    /// Origin-aware entrance transform anchored to the edge adjacent to the trigger
    /// (top-center when opening downward, bottom-center when opening upward).
    pub fn entrance_matrix(popup_rect: DipRect, progress: f32, opens_above: bool) -> Matrix3x2 {
        let p = progress.clamp(0.0, 1.0);
        let scale = POPUP_ENTER_SCALE + (1.0 - POPUP_ENTER_SCALE) * p;
        let anchor_y = if opens_above {
            popup_rect.bottom()
        } else {
            popup_rect.y
        };
        let sign = if opens_above { 1.0 } else { -1.0 };
        let offset_y = sign * POPUP_ENTER_OFFSET_Y * (1.0 - p);
        anchor_scale_translate_matrix(popup_rect.center_x(), anchor_y, scale, offset_y)
    }

    /// Smooth analytical Gaussian drop shadow drawn outside `rect` before clipping the popup body.
    pub fn draw_shadow(
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        opacity: f32,
    ) -> Result<(), RenderError> {
        let scale = opacity.clamp(0.0, 1.0);
        if theme.is_glass_active || scale <= 0.001 || rect.is_empty() {
            return Ok(());
        }
        let base_a = if theme.is_light { 0.28 } else { 0.56 };
        canvas.draw_rounded_rect_shadow(rect, RadiiTokens::POPUP, 6.0, 8.0, base_a * scale)
    }

    /// Draws the popup surface with real frosted Gaussian blur when translucent (Glass),
    /// or a crisp solid rounded fill on opaque themes.
    pub fn draw_surface(
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        background: Rgba,
        border: Rgba,
    ) -> Result<(), RenderError> {
        if background.a < 255 {
            canvas.blur_backdrop_rounded_rect(rect, RadiiTokens::POPUP, 28.0, background)?;
            canvas.stroke_rounded_rect(rect, RadiiTokens::POPUP, border, 1.0)
        } else {
            canvas.fill_rounded_rect(rect, RadiiTokens::POPUP, background)
        }
    }

    /// Rows intersecting the viewport, including partially visible rows at either edge.
    fn visible_rows(&self) -> std::ops::Range<usize> {
        let first = (self.scroll_y / self.item_height).floor() as usize;
        let end = ((self.scroll_y + self.inner_rect().height) / self.item_height).ceil() as usize;
        first.min(self.count)..end.min(self.count)
    }

    /// Draws the popup with an anchored entrance, selection checkmark and scrollbar.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_animated(
        &self,
        canvas: &mut Canvas<'_>,
        theme: &ThemeTokens,
        locale: &str,
        items: &[String],
        selected: Option<usize>,
        hovered: Option<usize>,
        progress: f32,
    ) -> Result<(), RenderError> {
        let p = progress.clamp(0.0, 1.0);
        if p <= 0.001 || items.is_empty() {
            return Ok(());
        }
        let animated = p < 0.999;
        let layered = if animated {
            canvas.push_transform(Self::entrance_matrix(self.rect, p, self.opens_above));
            let layer_rect = DipRect::new(
                self.rect.x - 24.0,
                self.rect.y - 20.0,
                self.rect.width + 48.0,
                self.rect.height + 50.0,
            );
            canvas.push_opacity_layer(layer_rect, p)
        } else {
            false
        };
        let alpha_scale = |c: Rgba| {
            if layered || !animated {
                c
            } else {
                c.with_alpha((c.a as f32 * p).round() as u8)
            }
        };
        let res = (|| -> Result<(), RenderError> {
            Self::draw_shadow(canvas, self.rect, theme, if layered { 1.0 } else { p })?;
            Self::draw_surface(
                canvas,
                self.rect,
                alpha_scale(theme.popup_bg),
                alpha_scale(theme.popup_border),
            )?;
            let inner = self.inner_rect();
            let scrollable = self.max_scroll() > 0.5;
            let text_right_pad = if scrollable { 14.0 } else { 10.0 };
            let item_w = if scrollable {
                (inner.width - 6.0).max(0.0)
            } else {
                inner.width
            };
            canvas.push_clip(inner);
            let normal_fmt = TextFormatSpec::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CONTROL,
                TextWeight::Normal,
                locale,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
            let selected_fmt = TextFormatSpec::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CONTROL,
                TextWeight::Medium,
                locale,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
            // Apple macOS menu style: reserve the leading checkmark column only when the menu
            // represents a selectable choice (`selected.is_some()`). Action menus stay flush left.
            let text_inset = if selected.is_some() { 26.0_f32 } else { 10.0_f32 };
            let visible = self.visible_rows();
            for (i, item) in items.iter().enumerate().take(visible.end).skip(visible.start) {
                let raw = self.row_rect(i);
                let row = DipRect::new(raw.x, raw.y + 1.0, item_w, (raw.height - 2.0).max(1.0));
                let is_hovered = hovered == Some(i);
                let is_selected = selected == Some(i);
                // Apple macOS menu style: only the hovered row gets a soft pill highlight;
                // the active item is marked cleanly by a leading checkmark with aligned labels.
                if is_hovered {
                    canvas.fill_rounded_rect(
                        row,
                        6.0,
                        alpha_scale(theme.popup_item_hover),
                    )?;
                }
                if is_selected {
                    let check_sz = 12.0_f32;
                    let check_rect = DipRect::new(
                        row.x + 7.5,
                        row.center_y() - check_sz * 0.5,
                        check_sz,
                        check_sz,
                    );
                    ThemedIcon::stroke("Lucide.Check").draw(
                        canvas,
                        check_rect,
                        alpha_scale(theme.text_primary),
                    )?;
                }
                let text_rect = DipRect::new(
                    row.x + text_inset,
                    row.y,
                    (row.width - text_inset - text_right_pad).max(0.0),
                    row.height,
                );
                canvas.draw_text_spec(
                    item,
                    text_rect,
                    if is_selected {
                        selected_fmt
                    } else {
                        normal_fmt
                    },
                    alpha_scale(theme.text_primary),
                    None,
                )?;
            }
            canvas.pop_clip();
            if scrollable {
                let sc = ScrollViewState {
                    scroll_y: self.scroll_y,
                    viewport_height: inner.height,
                    content_height: self.content_height,
                };
                // Sleek floating Apple overlay scrollbar pill with no heavy background track.
                let track = DipRect::new(
                    self.rect.right() - 6.0,
                    inner.y + 2.0,
                    3.0,
                    (inner.height - 4.0).max(0.0),
                );
                if let Some(thumb) = sc.thumb_rect(track) {
                    canvas.fill_rounded_rect(
                        DipRect::new(track.x, thumb.y, 3.0, thumb.height),
                        1.5,
                        alpha_scale(theme.text_muted.with_alpha(150)),
                    )?;
                }
            }
            Ok(())
        })();
        if layered {
            canvas.pop_opacity_layer();
        }
        if animated {
            canvas.pop_transform();
        }
        res
    }

    /// Convenience wrapper drawing a popup driven by `MotionEngine::popup_progress`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        theme: &ThemeTokens,
        locale: &str,
        items: &[String],
        selected: Option<usize>,
        hovered: Option<usize>,
        motion: &MotionEngine,
        node_id: u64,
        open: bool,
    ) -> Result<(), RenderError> {
        let p = motion.popup_progress(node_id, open);
        self.draw_animated(canvas, theme, locale, items, selected, hovered, p)
    }
}

/// Shared state for animated dropdown popups inside any view (including `100 ms` closing fade
/// retention after logical dismissal, hover tracking, and scroll offset).
#[derive(Debug, Clone, Default)]
pub struct DropdownPopupState {
    open_key: Option<usize>,
    closing_key: Option<usize>,
    pub hovered_index: Option<usize>,
    pub scroll_y: f32,
    pub last_popup: Option<(usize, DropdownPopup)>,
}

impl DropdownPopupState {
    pub fn open_key(&self) -> Option<usize> {
        self.open_key
    }

    pub fn is_open(&self, key: usize) -> bool {
        self.open_key == Some(key)
    }

    pub fn any_open(&self) -> bool {
        self.open_key.is_some()
    }

    pub fn set_open(
        &mut self,
        motion: &mut MotionEngine,
        node_base: u64,
        key: Option<usize>,
        now: Instant,
    ) {
        if self.open_key == key {
            return;
        }
        if let Some(prev) = self.open_key.take() {
            motion.trigger_popup_open(node_base + prev as u64, false, now);
            self.closing_key = Some(prev);
        }
        self.hovered_index = None;
        self.scroll_y = 0.0;
        if let Some(next) = key {
            if self.closing_key == Some(next) {
                self.closing_key = None;
            }
            self.open_key = Some(next);
            motion.trigger_popup_open(node_base + next as u64, true, now);
        }
    }

    pub fn toggle(&mut self, motion: &mut MotionEngine, node_base: u64, key: usize, now: Instant) {
        if self.open_key == Some(key) {
            self.set_open(motion, node_base, None, now);
        } else {
            self.set_open(motion, node_base, Some(key), now);
        }
    }

    pub fn dismiss(&mut self, motion: &mut MotionEngine, node_base: u64, now: Instant) -> bool {
        if self.open_key.is_none() {
            return false;
        }
        self.set_open(motion, node_base, None, now);
        true
    }

    /// Returns the popup currently being rendered (`open_key`, or `closing_key` while fading out)
    /// along with its normalized animation progress `(0.0..=1.0)`.
    pub fn render_target(
        &self,
        motion: &MotionEngine,
        node_base: u64,
    ) -> Option<(usize, f32, bool)> {
        if let Some(key) = self.open_key {
            let p = motion.popup_progress(node_base + key as u64, true);
            if p > 0.001 {
                return Some((key, p, true));
            }
        }
        if let Some(key) = self.closing_key {
            let p = motion.popup_progress(node_base + key as u64, false);
            if p > 0.001 {
                return Some((key, p, false));
            }
        }
        None
    }

    /// Clears closing retention once the exit fade completes.
    pub fn clear_settled(&mut self, motion: &MotionEngine, node_base: u64) {
        if let Some(key) = self.closing_key
            && motion.popup_progress(node_base + key as u64, false) <= 0.001
        {
            self.closing_key = None;
            if self.open_key.is_none() {
                self.last_popup = None;
            }
        }
    }

    pub fn scroll_by(&mut self, popup: &DropdownPopup, delta_notches: f32) -> bool {
        let max = popup.max_scroll();
        if max <= 0.5 {
            return false;
        }
        let next = (self.scroll_y - delta_notches * popup.item_height * 2.0).clamp(0.0, max);
        if (next - self.scroll_y).abs() > 0.1 {
            self.scroll_y = next;
            true
        } else {
            false
        }
    }
}

/// Boolean pill switch (44×24 track, 18 thumb, 3 clearance, 20 travel) OR
/// labeled binary choice (equal segments, 34 min height, 20×2 underline).
#[derive(Debug, Clone)]
pub struct RectangularSwitch {
    pub checked: bool,
    pub on_text: Option<String>,
    pub off_text: Option<String>,
    pub state: InteractionState,
    pub automation_id: String,
}

impl RectangularSwitch {
    pub fn has_option_labels(&self) -> bool {
        let meaningful = |s: Option<&str>, glyphs: &[&str]| {
            s.map(str::trim)
                .is_some_and(|t| !t.is_empty() && !glyphs.contains(&t))
        };
        meaningful(self.on_text.as_deref(), &["│", "|", "I"])
            || meaningful(self.off_text.as_deref(), &["○", "O"])
    }

    pub fn desired_height(&self) -> f32 {
        if self.has_option_labels() {
            SpacingTokens::STANDARD_ACTION_HEIGHT
        } else {
            SpacingTokens::SWITCH_HEIGHT
        }
    }

    pub fn thumb_center_x(&self, track: DipRect, progress: f32) -> f32 {
        let start = track.x + SpacingTokens::SWITCH_CLEARANCE + SpacingTokens::SWITCH_THUMB * 0.5;
        start + SpacingTokens::SWITCH_TRAVEL * progress.clamp(0.0, 1.0)
    }

    /// Computes the thumb bounds with area-preserving squash and stretch during
    /// glide transitions and pressed feedback, staying inside track clearance.
    pub fn thumb_rect(&self, track: DipRect, progress: f32, allow_motion: bool) -> DipRect {
        const GLIDE_STRETCH: f32 = 0.28;
        const PRESS_STRETCH: f32 = 0.18;

        let clamped = progress.clamp(0.0, 1.0);
        let r = SpacingTokens::SWITCH_THUMB * 0.5;
        let min_x = track.x + SpacingTokens::SWITCH_CLEARANCE;
        let max_x = track.right() - SpacingTokens::SWITCH_CLEARANCE;

        let glide_arc = if allow_motion {
            (clamped * std::f32::consts::PI).sin()
        } else {
            0.0
        };
        let press_stretch = if allow_motion && self.state.pressed && !self.state.disabled {
            PRESS_STRETCH
        } else {
            0.0
        };
        let stretch = (glide_arc * GLIDE_STRETCH).max(press_stretch);
        let rx = r * (1.0 + stretch);
        let ry = if stretch > 0.0 { (r * r) / rx } else { r };
        let w = (rx * 2.0).min((max_x - min_x).max(0.0));
        let h = ry * 2.0;

        let x = if press_stretch > 0.0 && glide_arc <= 0.001 {
            if clamped <= 0.5 { min_x } else { max_x - w }
        } else {
            (self.thumb_center_x(track, clamped) - w * 0.5).clamp(min_x, (max_x - w).max(min_x))
        };
        DipRect::new(x, track.center_y() - h * 0.5, w, h)
    }

    fn target_track_bg(&self, checked: bool, state: InteractionState, theme: &ThemeTokens) -> Rgba {
        if self.has_option_labels() {
            if state.disabled {
                theme.disabled_control
            } else if state.hovered {
                theme.button_hover
            } else {
                theme.button_main
            }
        } else if state.disabled {
            theme.disabled_control
        } else if checked {
            theme.control_active
        } else if state.hovered {
            theme.button_second
        } else {
            theme.button_hover
        }
    }

    /// Computes the thumb bounds from live damped-spring velocity, subtle settle squash,
    /// and iOS-style edge-anchored press elongation while preserving area.
    pub fn thumb_rect_visual(
        &self,
        track: DipRect,
        visual: crate::motion::SwitchVisual,
        allow_motion: bool,
    ) -> DipRect {
        const MAX_VEL_STRETCH: f32 = 0.34;
        const MAX_PRESS_STRETCH: f32 = 0.28;
        const MAX_IMPACT_SQUASH: f32 = 0.08;

        let r = SpacingTokens::SWITCH_THUMB * 0.5;
        let min_x = track.x + SpacingTokens::SWITCH_CLEARANCE;
        let max_x = track.right() - SpacingTokens::SWITCH_CLEARANCE;

        if !allow_motion {
            let clamped = visual.pos.clamp(0.0, 1.0);
            let w = SpacingTokens::SWITCH_THUMB;
            let cx = self.thumb_center_x(track, clamped);
            return DipRect::new(cx - w * 0.5, track.center_y() - r, w, w);
        }

        let vel_stretch = (visual.vel.abs() / 12.7).clamp(0.0, 1.0) * MAX_VEL_STRETCH;
        let press_stretch = visual.press_t.clamp(0.0, 1.0) * MAX_PRESS_STRETCH;
        let sign = if visual.target >= 0.5 { 1.0 } else { -1.0 };
        let overshoot = ((visual.pos - visual.target) * sign).max(0.0);
        let impact_squash = (overshoot / 0.03).clamp(0.0, 1.0) * MAX_IMPACT_SQUASH;
        let net_stretch = (vel_stretch.max(press_stretch) - impact_squash).clamp(-MAX_IMPACT_SQUASH, 0.38);

        let rx = r * (1.0 + net_stretch);
        let ry = (r * r) / rx;
        let w = (rx * 2.0).min((max_x - min_x).max(0.0));
        let h = ry * 2.0;

        // Allow up to 1.0 DIP spring overshoot inside the 3.0 DIP track clearance.
        let travel_min = min_x - 1.0;
        let travel_max = max_x + 1.0;
        let unclamped_cx = track.x
            + SpacingTokens::SWITCH_CLEARANCE
            + r
            + SpacingTokens::SWITCH_TRAVEL * visual.pos.clamp(-0.05, 1.05);
        let x = if visual.press_t > 0.001
            && visual.vel.abs() < 1.5
            && (visual.pos - visual.target).abs() < 0.02
        {
            if visual.target < 0.5 {
                min_x
            } else {
                max_x - w
            }
        } else {
            (unclamped_cx - w * 0.5).clamp(travel_min, (travel_max - w).max(travel_min))
        };
        DipRect::new(x, track.center_y() - h * 0.5, w, h)
    }

    /// Animates switch thumb glide (damped spring) and track tint (`120 ms` ease-out).
    pub fn animate_interaction(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        prev_checked: bool,
        prev_state: InteractionState,
        theme: &ThemeTokens,
        now: Instant,
    ) {
        if self.state.disabled {
            motion.cancel_node(node_id);
            return;
        }
        let from_bg = self.target_track_bg(prev_checked, prev_state, theme);
        let to_bg = self.target_track_bg(self.checked, self.state, theme);
        if prev_checked != self.checked {
            motion.trigger_switch_progress(node_id, prev_checked, self.checked, now);
        } else {
            // Hover/focus updates must never replay a stale toggle animation after an external change.
            motion.snap_switch_if_idle(node_id, self.checked, now);
        }
        motion.sync_switch(
            node_id,
            self.checked,
            self.state.pressed,
            self.state.disabled,
            (from_bg != to_bg).then_some((from_bg, to_bg)),
            now,
        );
    }

    /// Centralized one-call sync helper: updates the damped spring and track color
    /// without requiring callers to track `prev_checked` / `prev_state` manually.
    pub fn sync_motion(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        theme: &ThemeTokens,
        now: Instant,
    ) {
        let to_bg = self.target_track_bg(self.checked, self.state, theme);
        let prev_bg = motion.update_switch_last_bg(node_id, to_bg);
        let from_bg = motion
            .current_color(TrackKey::new(node_id, AnimatedProperty::Background))
            .or(prev_bg)
            .unwrap_or(to_bg);
        motion.sync_switch(
            node_id,
            self.checked,
            self.state.pressed,
            self.state.disabled,
            (from_bg != to_bg).then_some((from_bg, to_bg)),
            now,
        );
    }

    pub fn thumb_progress(&self, motion: &MotionEngine, node_id: u64) -> f32 {
        motion.switch_progress(node_id, self.checked)
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let rest = if self.checked { 1.0 } else { 0.0 };
        self.draw_inner(canvas, rect, theme, locale, rest, None, false, None)
    }

    /// Give labeled choices a distinct track on themes that use the control fill for popups.
    pub fn draw_on_popup(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let rest = if self.checked { 1.0 } else { 0.0 };
        let track = (self.has_option_labels() && !self.state.disabled && !self.state.hovered)
            .then(|| Self::popup_track_bg(theme));
        self.draw_inner_styled(canvas, rect, theme, locale, rest, track, true, false, None)
    }

    pub fn target_popup_track_bg(&self, checked: bool, state: InteractionState, theme: &ThemeTokens) -> Rgba {
        if self.has_option_labels() && !state.disabled && !state.hovered {
            Self::popup_track_bg(theme)
        } else {
            self.target_track_bg(checked, state, theme)
        }
    }

    fn popup_track_bg(theme: &ThemeTokens) -> Rgba {
        if theme.is_light || theme.is_glass_active {
            theme.button_main
        } else if theme.popup_bg == theme.button_main {
            theme.window_shell_bg
        } else {
            theme.popup_bg.mix(theme.text_primary, 0.08)
        }
    }

    /// Draws the popup-styled labeled binary switch with `150 ms` underline/pill glide
    /// and `120 ms` track color transition driven by `MotionEngine`.
    pub fn draw_on_popup_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        let visual = motion.switch_visual(node_id, self.checked, self.state.pressed, self.state.disabled);
        let progress = visual.pos.clamp(0.0, 1.0);
        let bg_override = visual.bg.or_else(|| {
            (self.has_option_labels() && !self.state.disabled && !self.state.hovered)
                .then(|| Self::popup_track_bg(theme))
        });
        self.draw_inner_styled(
            canvas,
            rect,
            theme,
            locale,
            progress,
            bg_override,
            true,
            motion.animations_allowed(),
            Some(visual),
        )
    }

    /// Draws the switch with damped-spring squash & stretch / binary underline slide
    /// and `120 ms` ease-out track color transition driven by `MotionEngine`.
    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        let visual = motion.switch_visual(node_id, self.checked, self.state.pressed, self.state.disabled);
        let progress = visual.pos.clamp(0.0, 1.0);
        self.draw_inner(
            canvas,
            rect,
            theme,
            locale,
            progress,
            visual.bg,
            motion.animations_allowed(),
            Some(visual),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_inner(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        progress: f32,
        bg_override: Option<Rgba>,
        allow_motion: bool,
        visual: Option<crate::motion::SwitchVisual>,
    ) -> Result<(), RenderError> {
        self.draw_inner_styled(
            canvas,
            rect,
            theme,
            locale,
            progress,
            bg_override,
            false,
            allow_motion,
            visual,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_inner_styled(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        progress: f32,
        bg_override: Option<Rgba>,
        on_popup: bool,
        allow_motion: bool,
        visual: Option<crate::motion::SwitchVisual>,
    ) -> Result<(), RenderError> {
        let progress = progress.clamp(0.0, 1.0);
        if self.has_option_labels() {
            let track_bg = bg_override
                .unwrap_or_else(|| self.target_track_bg(self.checked, self.state, theme));
            canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, track_bg)?;
            if on_popup && !self.state.disabled {
                canvas.stroke_rounded_rect(
                    rect.inset(Thickness::uniform(0.5)),
                    RadiiTokens::CONTROL - 0.5,
                    theme.border_subtle,
                    1.0,
                )?;
            }
            let seg_w = (rect.width - 4.0).max(0.0) * 0.5;
            let off_rect = DipRect::new(
                rect.x + 2.0,
                rect.y + 2.0,
                seg_w,
                (rect.height - 4.0).max(0.0),
            );
            let on_rect = DipRect::new(off_rect.right(), rect.y + 2.0, seg_w, off_rect.height);
            if on_popup && !self.state.disabled {
                let thumb_x = off_rect.x + (on_rect.x - off_rect.x) * progress;
                let thumb_rect = DipRect::new(thumb_x, off_rect.y, seg_w, off_rect.height);
                let pill_bg = if theme.is_light {
                    Rgba::WHITE
                } else if theme.is_glass_active {
                    theme.button_hover
                } else {
                    theme.popup_bg.mix(theme.text_primary, 0.06)
                };
                canvas.fill_rounded_rect(
                    thumb_rect,
                    (RadiiTokens::CONTROL - 2.0).max(2.0),
                    pill_bg,
                )?;
            }
            let fmt = TextFormatSpec::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CONTROL,
                TextWeight::Medium,
                locale,
            )
            .with_align(TextAlign::Center, VerticalAlign::Center)
            .with_ellipsis(true);
            let off_fg = if self.state.disabled {
                theme.text_muted
            } else {
                Rgba::lerp_transition(theme.text_primary, theme.text_secondary, progress)
            };
            let on_fg = if self.state.disabled {
                theme.text_muted
            } else {
                Rgba::lerp_transition(theme.text_secondary, theme.text_primary, progress)
            };
            canvas.draw_text_spec(
                self.off_text.as_deref().unwrap_or("Off"),
                off_rect,
                fmt,
                off_fg,
                None,
            )?;
            canvas.draw_text_spec(
                self.on_text.as_deref().unwrap_or("On"),
                on_rect,
                fmt,
                on_fg,
                None,
            )?;
            let glide_arc = if allow_motion {
                (progress * std::f32::consts::PI).sin()
            } else {
                0.0
            };
            let ul_w = (SpacingTokens::LABELED_SWITCH_UNDERLINE_WIDTH * (1.0 + 0.35 * glide_arc))
                .min((on_rect.right() - off_rect.x).max(0.0));
            let ul_h = SpacingTokens::LABELED_SWITCH_UNDERLINE_HEIGHT * (1.0 - 0.15 * glide_arc);
            let ul_cx = off_rect.center_x() + (on_rect.center_x() - off_rect.center_x()) * progress;
            let ul_x = (ul_cx - ul_w * 0.5).clamp(off_rect.x, (on_rect.right() - ul_w).max(off_rect.x));
            let ul = DipRect::new(ul_x, off_rect.bottom() - ul_h - 1.0, ul_w, ul_h);
            let ul_color = if self.state.disabled {
                theme.text_muted
            } else {
                theme.accent
            };
            canvas.fill_rounded_rect(ul, 1.0, ul_color)?;
            return draw_focus_ring(
                canvas,
                rect,
                RadiiTokens::CONTROL,
                theme,
                self.state.effective().keyboard_focused,
            );
        }

        let track = DipRect::new(
            rect.right() - SpacingTokens::SWITCH_WIDTH,
            rect.center_y() - SpacingTokens::SWITCH_HEIGHT * 0.5,
            SpacingTokens::SWITCH_WIDTH,
            SpacingTokens::SWITCH_HEIGHT,
        );
        let track_bg =
            bg_override.unwrap_or_else(|| self.target_track_bg(self.checked, self.state, theme));
        let thumb_color = if self.state.disabled {
            theme.text_muted
        } else {
            Rgba::lerp_transition(theme.text_primary, theme.text_on_accent, progress)
        };
        canvas.fill_rounded_rect(track, RadiiTokens::SWITCH_TRACK, track_bg)?;
        let thumb = if let Some(vis) = visual {
            self.thumb_rect_visual(track, vis, allow_motion)
        } else {
            self.thumb_rect(track, progress, allow_motion)
        };
        canvas.fill_rounded_rect(thumb, thumb.height * 0.5, thumb_color)?;
        draw_focus_ring(
            canvas,
            track,
            RadiiTokens::SWITCH_TRACK,
            theme,
            self.state.effective().keyboard_focused,
        )
    }
}

/// Settings row with optional icon, title, optional warning icon, and `RectangularSwitch`.
/// Content-driven vertical stacker for sibling sections inside a single card.
/// Keeps card height, section header offsets, and inter-section gaps in one pass.
#[derive(Debug, Clone, Copy)]
pub struct CardSectionStack {
    cursor_y: f32,
    count: usize,
}

impl Default for CardSectionStack {
    fn default() -> Self {
        Self::new()
    }
}

impl CardSectionStack {
    pub const fn new() -> Self {
        Self {
            cursor_y: SpacingTokens::CARD_PADDING,
            count: 0,
        }
    }

    /// Reserves a visible section with `header_height + revealed_body_height` and
    /// returns its header Y offset from the card top. Inserts
    /// [`SpacingTokens::CARD_SECTION_GAP`] strictly between visible sibling sections.
    pub fn push(&mut self, header_height: f32, revealed_body_height: f32) -> f32 {
        if self.count > 0 {
            self.cursor_y += SpacingTokens::CARD_SECTION_GAP;
        }
        let top = self.cursor_y;
        self.cursor_y += header_height.max(0.0) + revealed_body_height.max(0.0);
        self.count += 1;
        top
    }

    /// Total content-driven height including symmetric top/bottom card padding,
    /// or `0.0` when no sections are visible.
    pub fn total_height(self) -> f32 {
        if self.count == 0 {
            0.0
        } else {
            self.cursor_y + SpacingTokens::CARD_PADDING
        }
    }
}

#[derive(Debug, Clone)]
pub struct SettingSwitchRow {
    pub title: String,
    pub icon_key: Option<&'static str>,
    pub warning_tooltip: Option<String>,
    pub switch: RectangularSwitch,
}

impl SettingSwitchRow {
    pub const ICON_SIZE: f32 = 14.0;
    pub const ICON_STEP: f32 = 20.0;

    /// Draws a section row's leading icon (always `theme.icon_foreground` so an
    /// off override toggle never makes a supported feature icon look disabled)
    /// and aligned title text up to `title_right`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_leading_icon_and_title(
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        icon_key: Option<&'static str>,
        title: &str,
        title_right: f32,
        fg: Rgba,
        theme: &ThemeTokens,
        locale: &str,
        ellipsis: bool,
    ) -> Result<(), RenderError> {
        let mut x = row_rect.x;
        if let Some(icon_key) = icon_key {
            let half = Self::ICON_SIZE * 0.5;
            let ir = DipRect::new(x, row_rect.center_y() - half, Self::ICON_SIZE, Self::ICON_SIZE);
            ThemedIcon::stroke(icon_key).draw(canvas, ir, theme.icon_foreground)?;
            x += Self::ICON_STEP;
        }
        let label_rect = DipRect::new(
            x,
            row_rect.y,
            (title_right - x).max(0.0),
            row_rect.height,
        );
        let fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        let fmt = if ellipsis {
            fmt.with_ellipsis(true)
        } else {
            fmt.with_wrap(true)
        };
        canvas.draw_text_spec(title, label_rect, fmt, fg, None)
    }

    pub fn animate_interaction(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        prev_checked: bool,
        prev_state: InteractionState,
        theme: &ThemeTokens,
        now: Instant,
    ) {
        self.switch
            .animate_interaction(motion, node_id, prev_checked, prev_state, theme, now);
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        self.draw_inner(canvas, row_rect, theme, locale, None)
    }

    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        self.draw_inner(canvas, row_rect, theme, locale, Some((motion, node_id)))
    }

    fn draw_inner(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion_ctx: Option<(&MotionEngine, u64)>,
    ) -> Result<(), RenderError> {
        let sw_w = if self.switch.has_option_labels() {
            let fmt = TextFormatSpec::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CONTROL,
                TextWeight::Medium,
                locale,
            );
            let off_text = self.switch.off_text.as_deref().unwrap_or("Off");
            let on_text = self.switch.on_text.as_deref().unwrap_or("On");
            let off_w = canvas
                .text_cache_mut()
                .measure_text_spec(off_text, fmt, 120.0, row_rect.height, None)
                .map(|m| m.width)
                .unwrap_or(32.0);
            let on_w = canvas
                .text_cache_mut()
                .measure_text_spec(on_text, fmt, 120.0, row_rect.height, None)
                .map(|m| m.width)
                .unwrap_or(32.0);
            ((off_w.max(on_w) + 12.0) * 2.0 + 4.0).clamp(64.0, 128.0)
        } else {
            SpacingTokens::SWITCH_WIDTH
        };
        let warn_space = if self.warning_tooltip.is_some() {
            24.0
        } else {
            0.0
        };
        let fg = if self.switch.state.disabled {
            theme.text_muted
        } else {
            theme.text_primary
        };
        let title_right = row_rect.right() - sw_w - warn_space - 12.0;
        Self::draw_leading_icon_and_title(
            canvas,
            row_rect,
            self.icon_key,
            &self.title,
            title_right,
            fg,
            theme,
            locale,
            false,
        )?;
        if self.warning_tooltip.is_some() {
            let wr = DipRect::new(
                row_rect.right() - sw_w - 22.0,
                row_rect.center_y() - 7.0,
                14.0,
                14.0,
            );
            ThemedIcon::stroke("Lucide.TriangleAlert").draw(canvas, wr, theme.warning_text)?;
        }
        let sw_rect = DipRect::new(row_rect.right() - sw_w, row_rect.y, sw_w, row_rect.height);
        if let Some((motion, node_id)) = motion_ctx {
            self.switch
                .draw_with_motion(canvas, sw_rect, theme, locale, motion, node_id)
        } else {
            self.switch.draw(canvas, sw_rect, theme, locale)
        }
    }
}

/// Settings dropdown row (30 DIP height, popup radius 8, popup width fits longest item).
#[derive(Debug, Clone)]
pub struct SettingDropdownRow {
    pub title: String,
    pub state_text: String,
    pub is_overridden: bool,
    pub items: Vec<String>,
    pub selected_index: usize,
    pub min_dropdown_width: f32,
    pub popup_open: bool,
    pub can_reset: bool,
    pub state: InteractionState,
    pub automation_id: String,
}

impl SettingDropdownRow {
    pub fn combo_rect(&self, row: DipRect) -> DipRect {
        let min_width = self.min_dropdown_width.max(110.0).min(row.width.max(0.0));
        let width = DropdownPopup::estimate_width(&self.items, min_width, row.width * 0.65);
        DipRect::new(
            row.right() - width,
            row.center_y() - SpacingTokens::DROPDOWN_HEIGHT * 0.5,
            width,
            SpacingTokens::DROPDOWN_HEIGHT,
        )
    }

    /// Computes popup width matching the longest item label + padding, never narrower than
    /// `control_width` and constrained to `max_work_width`.
    pub fn compute_popup_width(
        &self,
        control_width: f32,
        longest_item_text_dip: f32,
        max_work_width: f32,
    ) -> f32 {
        let needed = longest_item_text_dip + 36.0;
        needed
            .max(control_width)
            .min(max_work_width.max(control_width))
    }

    fn target_combo_bg(&self, state: InteractionState, theme: &ThemeTokens) -> Rgba {
        if state.disabled {
            theme.disabled_control
        } else if state.hovered {
            theme.button_hover
        } else {
            theme.button_main
        }
    }

    pub fn animate_interaction(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        prev_state: InteractionState,
        theme: &ThemeTokens,
        now: Instant,
    ) {
        if self.state.disabled {
            motion.cancel_node(node_id);
            return;
        }
        let from_bg = self.target_combo_bg(prev_state, theme);
        let to_bg = self.target_combo_bg(self.state, theme);
        if from_bg != to_bg {
            motion.trigger_hover_color(node_id, from_bg, to_bg, now);
        }
    }

    /// Triggers dropdown popup entrance (`150 ms` ease-out) or close (`120 ms` ease-in).
    pub fn animate_popup(
        &mut self,
        motion: &mut MotionEngine,
        node_id: u64,
        open: bool,
        now: Instant,
    ) {
        if self.state.disabled && open {
            return;
        }
        if self.popup_open != open {
            self.popup_open = open;
            motion.trigger_popup_open(node_id, open, now);
        }
    }

    pub fn popup_progress(&self, motion: &MotionEngine, node_id: u64) -> f32 {
        motion.popup_progress(node_id, self.popup_open)
    }

    /// Origin-aware popup entrance transform anchored to the trigger edge.
    pub fn popup_entrance_matrix(popup_rect: DipRect, progress: f32) -> Matrix3x2 {
        DropdownPopup::entrance_matrix(popup_rect, progress, false)
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        self.draw_inner(canvas, row_rect, theme, locale, None)
    }

    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        let bg_override =
            motion.current_color(TrackKey::new(node_id, AnimatedProperty::Background));
        self.draw_inner(canvas, row_rect, theme, locale, bg_override)
    }

    /// Draws the dropdown popup surface with unified opacity layer and origin-aware glide.
    pub fn draw_popup_animated(
        &self,
        canvas: &mut Canvas<'_>,
        popup_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        let p = self.popup_progress(motion, node_id);
        let item_h = if self.items.is_empty() {
            DropdownPopup::DEFAULT_ITEM_HEIGHT
        } else {
            ((popup_rect.height - DropdownPopup::PAD * 2.0) / self.items.len() as f32).max(20.0)
        };
        let popup = DropdownPopup {
            rect: popup_rect,
            item_height: item_h,
            count: self.items.len(),
            opens_above: false,
            scroll_y: 0.0,
            content_height: item_h * self.items.len() as f32,
        };
        popup.draw_animated(
            canvas,
            theme,
            locale,
            &self.items,
            Some(self.selected_index),
            None,
            p,
        )
    }

    fn draw_inner(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        bg_override: Option<Rgba>,
    ) -> Result<(), RenderError> {
        let combo_rect = self.combo_rect(row_rect);
        let label_rect = DipRect::new(
            row_rect.x,
            row_rect.y,
            (combo_rect.x - row_rect.x - 12.0).max(0.0),
            row_rect.height,
        );
        let fg = if self.state.disabled {
            theme.text_muted
        } else {
            theme.text_primary
        };
        let fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        canvas.draw_text_spec(&self.title, label_rect, fmt, fg, None)?;

        let bg = bg_override.unwrap_or_else(|| self.target_combo_bg(self.state, theme));
        let selected_label = self
            .items
            .get(self.selected_index)
            .map(String::as_str)
            .unwrap_or("");
        draw_dropdown_trigger(
            canvas,
            combo_rect,
            selected_label,
            self.popup_open,
            self.state,
            theme,
            locale,
            Some(bg),
        )
    }
}

/// Shared trigger renderer for dropdown combos across `SettingDropdownRow` and custom toolbars.
#[allow(clippy::too_many_arguments)]
pub fn draw_dropdown_trigger(
    canvas: &mut Canvas<'_>,
    combo_rect: DipRect,
    label: &str,
    popup_open: bool,
    state: InteractionState,
    theme: &ThemeTokens,
    locale: &str,
    bg_override: Option<Rgba>,
) -> Result<(), RenderError> {
    let effective = state.effective();
    let bg = bg_override.unwrap_or(if effective.disabled {
        theme.disabled_control
    } else if effective.pressed {
        theme.button_second
    } else if effective.hovered {
        theme.button_hover
    } else {
        theme.button_main
    });
    let fg = if effective.disabled {
        theme.text_muted
    } else {
        theme.text_primary
    };
    canvas.fill_rounded_rect(combo_rect, RadiiTokens::CONTROL, bg)?;
    let item_fmt = TextFormatSpec::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_CONTROL,
        TextWeight::Normal,
        locale,
    )
    .with_align(TextAlign::Leading, VerticalAlign::Center)
    .with_ellipsis(true);
    let text_rect = DipRect::new(
        combo_rect.x + 10.0,
        combo_rect.y,
        (combo_rect.width - 36.0).max(0.0),
        combo_rect.height,
    );
    canvas.draw_text_spec(label, text_rect, item_fmt, fg, None)?;
    let arrow_rect = DipRect::new(
        combo_rect.right() - 22.0,
        combo_rect.center_y() - 6.0,
        12.0,
        12.0,
    );
    let arrow_key = if popup_open {
        "Lucide.ChevronUp"
    } else {
        "Lucide.ChevronDown"
    };
    let arrow_color = if effective.disabled {
        theme.text_muted
    } else if popup_open {
        theme.accent
    } else {
        theme.text_secondary
    };
    ThemedIcon::stroke(arrow_key).draw(canvas, arrow_rect, arrow_color)?;
    draw_focus_ring(
        canvas,
        combo_rect,
        RadiiTokens::CONTROL,
        theme,
        effective.keyboard_focused,
    )
}

/// One discrete labeled stop along a `SettingSliderRow` track (e.g. `0 -> "Fast"`,
/// `1 -> "Balanced"`, `2 -> "Smooth"`).
#[derive(Debug, Clone, PartialEq)]
pub struct SliderStop {
    pub value: f64,
    pub label: String,
}

impl SliderStop {
    pub fn new(value: f64, label: impl Into<String>) -> Self {
        Self {
            value,
            label: label.into(),
        }
    }
}

/// Shared slider row with immediate draft visual feedback and debounced commit
/// matching `SettingSliderRow` + `SliderDebounce.cs`.
///
/// Rail geometry: 5 DIP rail, 18 DIP thumb, 30 DIP hit target; rail endpoints
/// align exactly to thumb centers (`15` DIP inset from each edge).
#[derive(Debug, Clone)]
pub struct SettingSliderRow {
    pub title: String,
    pub state_text: String,
    pub is_overridden: bool,
    pub unit: String,
    pub zero_value_text: Option<String>,
    /// Replaces the readout while the thumb sits on `max` (e.g. CPU frequency `Unlimited`).
    pub max_value_text: Option<String>,
    pub min: f64,
    pub max: f64,
    /// Displayed draft value (updates immediately during drag).
    pub draft_value: f64,
    /// Last committed value (sent after debounce / release / stepper / enter).
    pub committed_value: f64,
    pub small_change: f64,
    pub large_change: f64,
    pub drag_snap_step: f64,
    pub step_increment: f64,
    pub allow_numeric_input: bool,
    pub show_stepper: bool,
    pub state: InteractionState,
    pub automation_id: String,
    pub debounce: SliderDebounceState,
    /// Optional discrete labeled stops rendered as crisp ticks on the track with
    /// clickable caption labels underneath. Empty for continuous/numeric sliders.
    pub discrete_stops: Vec<SliderStop>,
}

impl SettingSliderRow {
    /// Height reserved below `track_rect` for clickable discrete stop captions.
    pub const STOP_CAPTION_HEIGHT: f32 = 16.0;

    pub fn new(title: impl Into<String>, min: f64, max: f64, value: f64) -> Self {
        let clamped = value.clamp(min, max);
        Self {
            title: title.into(),
            state_text: String::new(),
            is_overridden: false,
            unit: String::new(),
            zero_value_text: None,
            max_value_text: None,
            min,
            max,
            draft_value: clamped,
            committed_value: clamped,
            small_change: 1.0,
            large_change: 5.0,
            drag_snap_step: 0.0,
            step_increment: 1.0,
            allow_numeric_input: false,
            show_stepper: false,
            state: InteractionState::default(),
            automation_id: String::new(),
            debounce: SliderDebounceState::default(),
            discrete_stops: Vec::new(),
        }
    }

    /// Configures discrete labeled stops along the track (backward-compatible opt-in).
    pub fn set_discrete_stops(&mut self, stops: Vec<SliderStop>) {
        self.discrete_stops = stops;
    }

    /// Convenience helper accepting `(value, label)` pairs for discrete stops.
    pub fn set_labeled_stops<S: Into<String>>(
        &mut self,
        stops: impl IntoIterator<Item = (f64, S)>,
    ) {
        self.discrete_stops = stops
            .into_iter()
            .map(|(value, label)| SliderStop::new(value, label))
            .collect();
    }

    pub fn has_discrete_stops(&self) -> bool {
        !self.discrete_stops.is_empty()
    }

    /// Standard lighting brightness slider preset (5% increments).
    pub fn lighting_brightness(title: impl Into<String>, percent: f64) -> Self {
        let mut s = Self::new(title, 0.0, 100.0, percent);
        s.small_change = 5.0;
        s.large_change = 5.0;
        s.drag_snap_step = 5.0;
        s.step_increment = 5.0;
        s.unit = "%".to_string();
        s
    }

    /// Cancels an active pointer drag, reverting draft value to the last committed value.
    pub fn cancel_drag(&mut self) {
        self.state.pressed = false;
        self.debounce.set_drag_active(false);
        self.set_value_from_code(self.committed_value);
    }

    /// Programmatic value update: cancels any stale pending debounce immediately.
    pub fn set_value_from_code(&mut self, value: f64) {
        let clamped = value.clamp(self.min, self.max);
        self.debounce.cancel();
        self.draft_value = clamped;
        self.committed_value = clamped;
    }

    /// Pointer down/drag: updates `draft_value` immediately (applying `drag_snap_step`)
    /// and defers commit until release. Ignored when disabled.
    pub fn drag_to_x(&mut self, track_rect: DipRect, x: f32, now: Instant) -> f64 {
        if self.state.disabled {
            return self.draft_value;
        }
        let inset = SpacingTokens::SLIDER_HIT_TARGET * 0.5;
        let rail_left = track_rect.x + inset;
        let rail_width = (track_rect.width - inset * 2.0).max(1.0);
        let frac = ((x - rail_left) / rail_width).clamp(0.0, 1.0) as f64;
        let raw = self.min + frac * (self.max - self.min);
        let next = self.apply_drag_snap(raw);
        let old = self.draft_value;
        self.debounce.set_drag_active(true);
        self.draft_value = next;
        if (next - old).abs() > 0.0001 {
            self.debounce.queue(old, next, now);
        }
        next
    }

    /// Pointer release: commits the latest draft immediately.
    pub fn end_drag(&mut self) -> Option<f64> {
        if self.state.disabled {
            self.cancel_drag();
            return None;
        }
        self.debounce.set_drag_active(false);
        let (_, new_val) = self.debounce.flush()?;
        self.committed_value = new_val;
        Some(new_val)
    }

    /// Keyboard/stepper adjustment: immediate draft + immediate commit when `commit_now`
    /// is true, or debounced otherwise. Ignored when disabled.
    pub fn step_by(&mut self, direction: i32, now: Instant, commit_now: bool) -> Option<f64> {
        if self.state.disabled {
            return None;
        }
        let step = if self.step_increment > 0.0 {
            self.step_increment
        } else {
            self.small_change.max(1.0)
        };
        let old = self.draft_value;
        let raw = old + direction as f64 * step;
        let snapped = (raw / step).round() * step;
        let next = snapped.clamp(self.min, self.max);
        if (next - old).abs() <= 0.0001 {
            return None;
        }
        self.draft_value = next;
        if commit_now {
            self.debounce.cancel();
            self.committed_value = next;
            Some(next)
        } else {
            self.debounce.queue(old, next, now);
            None
        }
    }

    /// Keyboard PageUp/PageDown: moves by `large_change` and commits immediately.
    pub fn page_by(&mut self, direction: i32) -> Option<f64> {
        self.commit_keyboard(self.draft_value + direction as f64 * self.large_change.max(0.0))
    }

    /// Keyboard Home/End: jumps to `min` or `max` and commits immediately.
    pub fn jump_to_end(&mut self, end: bool) -> Option<f64> {
        self.commit_keyboard(if end { self.max } else { self.min })
    }

    fn commit_keyboard(&mut self, raw: f64) -> Option<f64> {
        if self.state.disabled {
            return None;
        }
        let next = raw.clamp(self.min, self.max);
        if (next - self.draft_value).abs() <= 0.0001 {
            return None;
        }
        self.debounce.cancel();
        self.draft_value = next;
        self.committed_value = next;
        Some(next)
    }

    /// Polls pending debounce timer; returns `Some(committed)` once elapsed.
    pub fn poll_commit(&mut self, now: Instant) -> Option<f64> {
        if self.state.disabled && self.debounce.has_pending() {
            self.cancel_drag();
            return None;
        }
        let (_, new_val) = self.debounce.poll(now)?;
        self.committed_value = new_val;
        Some(new_val)
    }

    fn apply_drag_snap(&self, raw: f64) -> f64 {
        if !self.discrete_stops.is_empty()
            && self.drag_snap_step <= 0.0
            && let Some(nearest) = self.discrete_stops.iter().min_by(|a, b| {
                (a.value - raw)
                    .abs()
                    .total_cmp(&(b.value - raw).abs())
            })
        {
            return nearest.value.clamp(self.min, self.max);
        }
        if self.drag_snap_step > 0.0 {
            let snapped = (raw / self.drag_snap_step).round() * self.drag_snap_step;
            snapped.clamp(self.min, self.max)
        } else {
            raw.clamp(self.min, self.max)
        }
    }

    /// Returns the friendly label for the active discrete stop (e.g. `"Balanced"`), if configured.
    pub fn matched_stop_label(&self) -> Option<&str> {
        if self.discrete_stops.is_empty() {
            return None;
        }
        self.discrete_stops
            .iter()
            .min_by(|a, b| {
                (a.value - self.draft_value)
                    .abs()
                    .total_cmp(&(b.value - self.draft_value).abs())
            })
            .map(|stop| stop.label.as_str())
    }

    fn edge_value_text(&self) -> Option<&str> {
        let at_max = self
            .max_value_text
            .as_deref()
            .filter(|t| !t.is_empty() && self.draft_value >= self.max);
        at_max.or_else(|| {
            self.zero_value_text
                .as_deref()
                .filter(|t| !t.is_empty() && self.draft_value.round() as i64 == 0)
        })
    }

    pub fn format_display_value(&self) -> String {
        if let Some(stop_label) = self.matched_stop_label() {
            return stop_label.to_string();
        }
        if let Some(text) = self.edge_value_text() {
            return text.to_string();
        }
        let rounded = self.draft_value.round() as i64;
        if self.unit.is_empty() {
            format!("{rounded}")
        } else if self.unit == "%" {
            format!("{rounded}{}", self.unit)
        } else {
            format!("{rounded} {}", self.unit)
        }
    }

    pub fn stop_center_x(&self, track_rect: DipRect, value: f64) -> f32 {
        let inset = SpacingTokens::SLIDER_HIT_TARGET * 0.5;
        let rail_left = track_rect.x + inset;
        let rail_width = (track_rect.width - inset * 2.0).max(0.0);
        let span = (self.max - self.min).max(1e-6);
        let frac = ((value - self.min) / span).clamp(0.0, 1.0) as f32;
        rail_left + rail_width * frac
    }

    pub fn thumb_center_x(&self, track_rect: DipRect) -> f32 {
        self.stop_center_x(track_rect, self.draft_value)
    }

    /// Clickable caption hit rectangles underneath `track_rect` for every discrete stop.
    pub fn stop_caption_rects(
        &self,
        track_rect: DipRect,
    ) -> impl ExactSizeIterator<Item = (usize, DipRect)> + '_ {
        let mut left = track_rect.x;
        self.discrete_stops.iter().enumerate().map(move |(i, stop)| {
            let right = self.discrete_stops.get(i + 1).map_or(track_rect.right(), |next| {
                (self.stop_center_x(track_rect, stop.value)
                    + self.stop_center_x(track_rect, next.value)) * 0.5
            });
            let rect = DipRect::new(
                left, track_rect.bottom(), (right - left).max(0.0), Self::STOP_CAPTION_HEIGHT,
            );
            left = right;
            (i, rect)
        })
    }

    /// Hit-tests clickable discrete stop captions underneath `track_rect`.
    /// Returns `None` when disabled or when no discrete stops are configured.
    pub fn hit_stop_caption(&self, track_rect: DipRect, pt: DipPoint) -> Option<usize> {
        if self.state.disabled || self.discrete_stops.is_empty() {
            return None;
        }
        self.stop_caption_rects(track_rect)
            .find(|(_, rect)| rect.contains(pt))
            .map(|(idx, _)| idx)
    }

    /// Selects and commits a discrete stop when its caption underneath `track_rect` is clicked.
    /// Returns `Some(new_value)` when the value changed; `None` if disabled, missed, or unchanged.
    pub fn click_stop_caption(&mut self, track_rect: DipRect, pt: DipPoint) -> Option<f64> {
        let idx = self.hit_stop_caption(track_rect, pt)?;
        let next = self.discrete_stops.get(idx)?.value.clamp(self.min, self.max);
        let old = self.draft_value;
        self.debounce.cancel();
        self.draft_value = next;
        self.committed_value = next;
        ((next - old).abs() > 0.0001).then_some(next)
    }

    /// Synchronizes thumb hover-expand and press/drag halo energy (`120 ms` / `85 ms`).
    /// Horizontal thumb position remains 100% immediate during drag.
    pub fn sync_motion(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        prev_state: InteractionState,
        now: Instant,
    ) {
        if self.state.disabled || !motion.animations_allowed() {
            motion.cancel_node(node_id);
            return;
        }
        if prev_state.hovered != self.state.hovered {
            let from = if prev_state.hovered { 1.0 } else { 0.0 };
            let to = if self.state.hovered { 1.0 } else { 0.0 };
            motion.start_float(
                TrackKey::new(node_id, AnimatedProperty::Progress),
                from,
                to,
                DURATION_HOVER,
                Easing::StrongEaseOut,
                now,
            );
        }
        if prev_state.pressed != self.state.pressed {
            let from = if prev_state.pressed { 1.0 } else { 0.0 };
            let to = if self.state.pressed { 1.0 } else { 0.0 };
            motion.start_float(
                TrackKey::new(node_id, AnimatedProperty::Radius),
                from,
                to,
                DURATION_PRESS,
                Easing::StrongEaseOut,
                now,
            );
        }
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        header_rect: DipRect,
        track_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let effective = self.state.effective();
        if let Some((hover_t, press_t)) = crate::motion::with_draw_motion(|motion| {
            let node_id = crate::motion::control_anim_id(
                0xB000_0000_0000_0000,
                &self.automation_id,
                (track_rect.x, track_rect.y, track_rect.width, track_rect.height),
            );
            motion.sync_slider(
                node_id,
                effective.hovered,
                effective.pressed,
                effective.disabled,
                Instant::now(),
            )
        }) {
            return self.draw_inner(
                canvas,
                header_rect,
                track_rect,
                theme,
                locale,
                hover_t,
                press_t,
            );
        }
        let hover_t = if effective.hovered { 1.0 } else { 0.0 };
        let press_t = if effective.pressed { 1.0 } else { 0.0 };
        self.draw_inner(canvas, header_rect, track_rect, theme, locale, hover_t, press_t)
    }

    /// Draws the slider with animated thumb hover expansion (`9 -> 10 DIP`), active press
    /// expansion (`-> 10.5 DIP`), and soft translucent accent halo ring. Horizontal position
    /// stays strictly immediate.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        header_rect: DipRect,
        track_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        let effective = self.state.effective();
        let hover_rest = if effective.hovered { 1.0 } else { 0.0 };
        let press_rest = if effective.pressed { 1.0 } else { 0.0 };
        let (hover_t, press_t) = if effective.disabled || !motion.animations_allowed() {
            (hover_rest, press_rest)
        } else {
            (
                motion
                    .current_float(TrackKey::new(node_id, AnimatedProperty::Progress))
                    .unwrap_or(hover_rest)
                    .clamp(0.0, 1.0),
                motion
                    .current_float(TrackKey::new(node_id, AnimatedProperty::Radius))
                    .unwrap_or(press_rest)
                    .clamp(0.0, 1.0),
            )
        };
        self.draw_inner(canvas, header_rect, track_rect, theme, locale, hover_t, press_t)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_inner(
        &self,
        canvas: &mut Canvas<'_>,
        header_rect: DipRect,
        track_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        hover_t: f32,
        press_t: f32,
    ) -> Result<(), RenderError> {
        let fg = if self.state.disabled {
            theme.text_muted
        } else {
            theme.text_primary
        };
        let label_fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        let val_fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::SemiBold,
            locale,
        )
        .with_tabular(true)
        .with_align(TextAlign::Trailing, VerticalAlign::Center);
        if !header_rect.is_empty() {
            let mut val_buf = StackText::<64>::new();
            let val_str = if let Some(stop_label) = self.matched_stop_label() {
                stop_label
            } else if let Some(text) = self.edge_value_text() {
                text
            } else {
                let rounded = self.draft_value.round() as i64;
                if self.unit.is_empty() {
                    let _ = write!(val_buf, "{rounded}");
                } else if self.unit == "%" {
                    let _ = write!(val_buf, "{rounded}{}", self.unit);
                } else {
                    let _ = write!(val_buf, "{rounded} {}", self.unit);
                }
                val_buf.as_str()
            };
            let val_w = canvas
                .text_cache_mut()
                .measure_text_spec(val_str, val_fmt, header_rect.width * 0.5, header_rect.height, None)
                .map(|m| m.width)
                .unwrap_or(48.0)
                .min(header_rect.width * 0.5);
            let title_rect = DipRect::new(
                header_rect.x,
                header_rect.y,
                (header_rect.width - val_w - 8.0).max(0.0),
                header_rect.height,
            );
            canvas.draw_text_spec(&self.title, title_rect, label_fmt, fg, None)?;
            canvas.draw_text_spec(val_str, header_rect, val_fmt, fg, None)?;
        }

        let inset = SpacingTokens::SLIDER_HIT_TARGET * 0.5;
        let rail_y = track_rect.center_y() - SpacingTokens::SLIDER_RAIL_HEIGHT * 0.5;
        let rail = DipRect::new(
            track_rect.x + inset,
            rail_y,
            (track_rect.width - inset * 2.0).max(0.0),
            SpacingTokens::SLIDER_RAIL_HEIGHT,
        );
        canvas.fill_rounded_rect(rail, RadiiTokens::SLIDER_RAIL, theme.control_track)?;

        let thumb_cx = self.thumb_center_x(track_rect);
        let fill_w = (thumb_cx - rail.x).max(0.0);
        let fill_color = if self.state.disabled {
            theme.disabled_control
        } else {
            theme.control_track_fill
        };
        canvas.fill_rounded_rect(
            DipRect::new(rail.x, rail.y, fill_w, rail.height),
            RadiiTokens::SLIDER_RAIL,
            fill_color,
        )?;

        if !self.discrete_stops.is_empty() {
            let tick_w = 2.0_f32;
            let tick_h = 9.0_f32;
            let tick_y = track_rect.center_y() - tick_h * 0.5;
            for stop in &self.discrete_stops {
                let sx = self.stop_center_x(track_rect, stop.value);
                let tick_color = if self.state.disabled {
                    theme.text_muted.with_alpha(120)
                } else if stop.value <= self.draft_value + 0.001 {
                    theme.accent
                } else {
                    theme.text_muted.with_alpha(160)
                };
                canvas.fill_rounded_rect(
                    DipRect::new(sx - tick_w * 0.5, tick_y, tick_w, tick_h),
                    1.0,
                    tick_color,
                )?;
            }
        }

        let effective = self.state.effective();
        let (thumb_fill, thumb_border, stroke_w) = if effective.disabled {
            (theme.text_muted.with_alpha(150), theme.border_subtle, 1.0)
        } else if effective.pressed {
            (theme.control_thumb_pressed, theme.accent, 2.5)
        } else if effective.hovered {
            (theme.control_thumb_hover, theme.accent, 2.5)
        } else {
            (theme.control_thumb, theme.control_thumb_border, 1.5)
        };
        let base_r = SpacingTokens::SLIDER_THUMB_SIZE * 0.5;
        let center = DipPoint::new(thumb_cx, track_rect.center_y());
        let energy = hover_t.max(press_t);
        let r = if effective.disabled {
            base_r
        } else {
            base_r + 1.0 * hover_t + 0.5 * press_t
        };
        if !effective.disabled && energy > 0.01 {
            let halo_r = r + 3.5 + 1.5 * press_t;
            let halo_a = ((0x2E as f32 * hover_t).max(0x46 as f32 * press_t))
                .round()
                .clamp(0.0, 255.0) as u8;
            canvas.fill_ellipse(center, halo_r, halo_r, theme.accent.with_alpha(halo_a))?;
        }
        canvas.fill_ellipse(center, r, r, thumb_fill)?;
        canvas.stroke_ellipse(center, r, r, thumb_border, stroke_w)?;

        if !self.discrete_stops.is_empty() {
            let active_idx = self
                .discrete_stops
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    (a.value - self.draft_value)
                        .abs()
                        .total_cmp(&(b.value - self.draft_value).abs())
                })
                .map(|(i, _)| i);
            let n = self.discrete_stops.len();
            for (i, cap_rect) in self.stop_caption_rects(track_rect) {
                let is_active = active_idx == Some(i);
                let align = if i == 0 && n > 1 {
                    TextAlign::Leading
                } else if i + 1 == n && n > 1 {
                    TextAlign::Trailing
                } else {
                    TextAlign::Center
                };
                let cap_fmt = TextFormatSpec::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_CAPTION,
                    if is_active {
                        TextWeight::SemiBold
                    } else {
                        TextWeight::Normal
                    },
                    locale,
                )
                .with_align(align, VerticalAlign::Center)
                .with_ellipsis(true);
                let cap_color = if effective.disabled {
                    theme.text_muted
                } else if is_active {
                    theme.text_primary
                } else {
                    theme.text_secondary
                };
                canvas.draw_text_spec(
                    &self.discrete_stops[i].label,
                    cap_rect,
                    cap_fmt,
                    cap_color,
                    None,
                )?;
            }
        }

        draw_focus_ring(
            canvas,
            track_rect,
            RadiiTokens::CONTROL,
            theme,
            effective.keyboard_focused,
        )
    }
}

/// CPU PL1/PL2 slider row preset matching `CpuPowerLimitSliderRow.cs` and `DESIGN.md`:
/// 5–250 W, 5 W drag snap, 1 W keyboard/stepper/manual entry, nullable inheritance.
#[derive(Debug, Clone)]
pub struct CpuPowerLimitSliderRow {
    pub slider: SettingSliderRow,
    pub watts: Option<u32>,
    pub allow_empty: bool,
}

impl CpuPowerLimitSliderRow {
    pub const MIN_WATTS: u32 = 5;
    pub const MAX_WATTS: u32 = 250;

    pub fn new(title: impl Into<String>, watts: Option<u32>, allow_empty: bool) -> Self {
        let clamped = watts.map(|w| w.clamp(Self::MIN_WATTS, Self::MAX_WATTS));
        let mut slider = SettingSliderRow::new(
            title,
            Self::MIN_WATTS as f64,
            Self::MAX_WATTS as f64,
            clamped.unwrap_or(Self::MIN_WATTS) as f64,
        );
        slider.small_change = 1.0;
        slider.large_change = 5.0;
        slider.drag_snap_step = 5.0;
        slider.step_increment = 1.0;
        slider.show_stepper = true;
        slider.allow_numeric_input = true;
        slider.unit = "W".to_string();
        Self {
            slider,
            watts: clamped,
            allow_empty,
        }
    }

    pub fn set_watts(&mut self, watts: Option<u32>) {
        let clamped = watts.map(|w| w.clamp(Self::MIN_WATTS, Self::MAX_WATTS));
        self.watts = clamped;
        self.slider
            .set_value_from_code(clamped.unwrap_or(Self::MIN_WATTS) as f64);
    }

    pub fn display_text(&self) -> String {
        match self.watts {
            Some(w) => format!("{w} W"),
            None => "—".to_string(),
        }
    }
}

/// CPU max-frequency slider preset matching `ProcessorPolicyDisplayHelper.cs`: the track
/// runs from the hardware base to the one-core turbo frequency, and one extra 50 MHz stop
/// on the right means Unlimited (`0` MHz). 100 MHz drag snap, 50 MHz keys and stepper.
#[derive(Debug, Clone)]
pub struct CpuFrequencySliderRow {
    pub slider: SettingSliderRow,
}

impl CpuFrequencySliderRow {
    pub const UNLIMITED_STEP_MHZ: u32 = 50;
    pub const MAX_POLICY_MHZ: u32 = 10_000;
    pub const FALLBACK_MIN_MHZ: u32 = 400;

    pub fn new(title: impl Into<String>, unlimited_text: impl Into<String>) -> Self {
        let max = f64::from(Self::MAX_POLICY_MHZ + Self::UNLIMITED_STEP_MHZ);
        let mut slider =
            SettingSliderRow::new(title, f64::from(Self::FALLBACK_MIN_MHZ), max, max);
        slider.small_change = 50.0;
        slider.large_change = 250.0;
        slider.drag_snap_step = 100.0;
        slider.step_increment = 50.0;
        slider.show_stepper = true;
        slider.unit = "MHz".to_string();
        slider.max_value_text = Some(unlimited_text.into());
        Self { slider }
    }

    /// Applies probed hardware limits, then places `mhz`. `0` and anything above the
    /// hardware maximum sit on the Unlimited stop.
    pub fn set_range_and_mhz(
        &mut self,
        hardware_min_mhz: Option<u32>,
        hardware_max_mhz: Option<u32>,
        mhz: u32,
    ) {
        let valid = |v: Option<u32>| v.filter(|m| (1..=Self::MAX_POLICY_MHZ).contains(m));
        let maximum = valid(hardware_max_mhz).unwrap_or(Self::MAX_POLICY_MHZ);
        let minimum = valid(hardware_min_mhz)
            .unwrap_or(Self::FALLBACK_MIN_MHZ)
            .min(maximum);
        self.slider.min = f64::from(minimum);
        self.slider.max = f64::from(maximum + Self::UNLIMITED_STEP_MHZ);
        let value = if mhz == 0 || mhz > maximum {
            self.slider.max
        } else {
            f64::from(mhz.max(minimum))
        };
        self.slider.set_value_from_code(value);
    }

    pub fn hardware_max_mhz(&self) -> u32 {
        (self.slider.max.max(0.0) as u32).saturating_sub(Self::UNLIMITED_STEP_MHZ)
    }

    /// Slider position to MHz (`0` = Unlimited), matching `FrequencyFromSlider`.
    pub fn mhz_at(&self, value: f64) -> u32 {
        if value >= self.slider.max {
            return 0;
        }
        let hi = self.hardware_max_mhz();
        let lo = (self.slider.min.max(0.0) as u32).min(hi);
        (value.round().max(0.0) as u32).clamp(lo, hi)
    }

    pub fn mhz(&self) -> u32 {
        self.mhz_at(self.slider.draft_value)
    }
}

/// Settings row with title and right-aligned text or icon action button.
#[derive(Debug, Clone)]
pub struct SettingActionRow {
    pub title: String,
    pub button: Button,
}

impl SettingActionRow {
    pub fn icon_action(title: impl Into<String>, icon_key: &'static str) -> Self {
        let t = title.into();
        let mut button = Button::new("", ButtonVariant::IconOnly);
        button.icon_key = Some(icon_key);
        button.tooltip = Some(t.clone());
        Self { title: t, button }
    }

    pub fn animate_interaction(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        prev_state: InteractionState,
        theme: &ThemeTokens,
        now: Instant,
    ) {
        self.button
            .animate_interaction(motion, node_id, prev_state, theme, now);
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        self.draw_inner(canvas, row_rect, theme, locale, None)
    }

    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        self.draw_inner(canvas, row_rect, theme, locale, Some((motion, node_id)))
    }

    fn draw_inner(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: Option<(&MotionEngine, u64)>,
    ) -> Result<(), RenderError> {
        let btn_w = if self.button.icon_key.is_some() && self.button.label.is_empty() {
            40.0
        } else {
            96.0
        };
        let btn_h = if self.button.icon_key.is_some() && self.button.label.is_empty() {
            28.0
        } else {
            SpacingTokens::STANDARD_ACTION_HEIGHT
        };
        let btn_rect = DipRect::new(
            row_rect.right() - btn_w,
            row_rect.center_y() - btn_h * 0.5,
            btn_w,
            btn_h,
        );
        let label_rect = DipRect::new(
            row_rect.x,
            row_rect.y,
            (btn_rect.x - row_rect.x - 12.0).max(0.0),
            row_rect.height,
        );
        let fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_wrap(true);
        canvas.draw_text_spec(&self.title, label_rect, fmt, theme.text_primary, None)?;
        match motion {
            Some((m, id)) => self.button.draw_with_motion(canvas, btn_rect, theme, locale, m, id),
            None => self.button.draw(canvas, btn_rect, theme, locale),
        }
    }
}

/// Settings row with label and compact right-aligned numeric/value box + unit.
#[derive(Debug, Clone)]
pub struct SettingValueRow {
    pub title: String,
    pub value_text: String,
    pub unit: String,
    pub show_stepper: bool,
    pub state: InteractionState,
    pub automation_id: String,
}

impl SettingValueRow {
    /// Width reserved to the right of the value box for the unit label (`RPM` needs >28 DIP).
    pub fn unit_width(unit: &str) -> f32 {
        if unit.is_empty() {
            0.0
        } else if unit.chars().count() >= 3 {
            44.0
        } else {
            28.0
        }
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let unit_w = Self::unit_width(&self.unit);
        let box_rect = DipRect::new(
            row_rect.right() - unit_w - 72.0,
            row_rect.center_y() - 15.0,
            72.0,
            30.0,
        );
        let label_rect = DipRect::new(
            row_rect.x,
            row_rect.y,
            (box_rect.x - row_rect.x - 12.0).max(0.0),
            row_rect.height,
        );
        let fg = if self.state.disabled {
            theme.text_muted
        } else {
            theme.text_primary
        };
        let fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        canvas.draw_text_spec(&self.title, label_rect, fmt, fg, None)?;

        let bg = if self.state.disabled {
            theme.disabled_control
        } else if self.state.hovered {
            theme.button_hover
        } else {
            theme.input_bg
        };
        canvas.fill_rounded_rect(box_rect, RadiiTokens::CONTROL, bg)?;
        let val_fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            locale,
        )
        .with_tabular(true)
        .with_align(TextAlign::Trailing, VerticalAlign::Center);
        canvas.draw_text_spec(
            &self.value_text,
            DipRect::new(
                box_rect.x + 8.0,
                box_rect.y,
                box_rect.width - 16.0,
                box_rect.height,
            ),
            val_fmt,
            fg,
            None,
        )?;
        if !self.unit.is_empty() {
            let ur = DipRect::new(
                box_rect.right() + 6.0,
                row_rect.y,
                unit_w - 6.0,
                row_rect.height,
            );
            let ufmt = TextFormatSpec::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_BODY,
                TextWeight::SemiBold,
                locale,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center);
            canvas.draw_text_spec(&self.unit, ur, ufmt, fg, None)?;
        }
        draw_focus_ring(
            canvas,
            box_rect,
            RadiiTokens::CONTROL,
            theme,
            self.state.effective().keyboard_focused,
        )
    }
}

/// Indeterminate progress indicator (caption + 4 DIP track + 96 DIP segment).
/// Only animated while explicitly active; zero idle timers otherwise.
#[derive(Debug, Clone)]
pub struct SettingProgressIndicator {
    pub status_text: String,
    /// Normalized position in `[0.0, 1.0]`.
    pub phase: f32,
}

impl SettingProgressIndicator {
    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::Normal,
            locale,
        )
        .with_wrap(true);
        let text_rect = DipRect::new(rect.x, rect.y, rect.width, (rect.height - 10.0).max(12.0));
        canvas.draw_text_spec(
            &self.status_text,
            text_rect,
            fmt,
            theme.text_secondary,
            None,
        )?;
        let track = DipRect::new(rect.x, rect.bottom() - 4.0, rect.width, 4.0);
        canvas.fill_rounded_rect(track, 2.0, theme.control_track)?;
        let seg_w = 96.0_f32.min(track.width);
        let x = track.x + (track.width - seg_w) * self.phase.clamp(0.0, 1.0);
        canvas.push_clip(track);
        canvas.fill_rounded_rect(DipRect::new(x, track.y, seg_w, 4.0), 2.0, theme.accent)?;
        canvas.pop_clip();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_drag_updates_draft_immediately_and_commits_on_release() {
        let mut slider = SettingSliderRow::new("PL1", 5.0, 250.0, 45.0);
        slider.drag_snap_step = 5.0;
        let t0 = Instant::now();
        let track = DipRect::new(0.0, 0.0, 275.0, 30.0); // rail width = 245 DIP (15 inset each side)
        // Drag near 50% -> ~127.5 W, snapped to 130 W.
        let draft = slider.drag_to_x(track, 137.5, t0);
        assert_eq!(draft, 130.0);
        assert_eq!(slider.draft_value, 130.0);
        assert_eq!(slider.committed_value, 45.0);
        assert!(
            slider
                .poll_commit(t0 + std::time::Duration::from_secs(5))
                .is_none()
        );

        let committed = slider.end_drag();
        assert_eq!(committed, Some(130.0));
        assert_eq!(slider.committed_value, 130.0);
    }

    #[test]
    fn disabling_slider_discards_pending_keyboard_and_drag_edits() {
        let mut slider = SettingSliderRow::lighting_brightness("Brightness", 40.0);
        let now = Instant::now();
        slider.step_by(1, now, false);
        assert_eq!(slider.draft_value, 45.0);
        slider.state.disabled = true;
        assert_eq!(slider.poll_commit(now + std::time::Duration::from_secs(1)), None);
        assert_eq!(slider.draft_value, 40.0);
        slider.state.disabled = false;
        slider.drag_to_x(DipRect::new(0.0, 0.0, 130.0, 30.0), 115.0, now);
        assert_eq!(slider.draft_value, 100.0);
        slider.state.disabled = true;
        assert_eq!(slider.end_drag(), None);
        assert_eq!(slider.draft_value, 40.0);
        assert_eq!(slider.committed_value, 40.0);
    }

    #[test]
    fn cpu_power_limit_stepper_uses_1w_increment_while_drag_snaps_to_5w() {
        let mut row = CpuPowerLimitSliderRow::new("PL1", Some(60), true);
        let t0 = Instant::now();
        let stepped = row.slider.step_by(1, t0, true);
        assert_eq!(stepped, Some(61.0));
        assert_eq!(row.slider.draft_value, 61.0);
        assert_eq!(row.slider.drag_snap_step, 5.0);
    }

    #[test]
    fn cpu_frequency_unlimited_is_one_stop_right_of_turbo() {
        let mut row = CpuFrequencySliderRow::new("P-Core", "Unlimited");
        row.set_range_and_mhz(Some(2700), Some(5400), 0);
        assert_eq!((row.slider.min, row.slider.max), (2700.0, 5450.0));
        assert_eq!(row.slider.draft_value, 5450.0);
        assert_eq!(row.mhz(), 0);
        assert_eq!(row.slider.format_display_value(), "Unlimited");
        row.set_range_and_mhz(Some(2700), Some(5400), 6000);
        assert_eq!(row.mhz(), 0);
        row.set_range_and_mhz(Some(2700), Some(5400), 2000);
        assert_eq!(row.slider.draft_value, 2700.0);
        assert_eq!(row.slider.format_display_value(), "2700 MHz");
        assert_eq!(row.mhz_at(5420.0), 5400);
        assert_eq!(row.mhz_at(100.0), 2700);
        row.set_range_and_mhz(None, None, 4800);
        assert_eq!((row.slider.min, row.slider.max), (400.0, 10_050.0));
        assert_eq!(row.mhz(), 4800);
        row.set_range_and_mhz(Some(12_000), Some(20_000), 4800);
        assert_eq!((row.slider.min, row.slider.max), (400.0, 10_050.0));
    }

    #[test]
    fn cpu_frequency_drag_keys_and_stepper_cross_the_unlimited_stop() {
        let mut row = CpuFrequencySliderRow::new("E-Core", "Unlimited");
        row.set_range_and_mhz(Some(2000), Some(4000), 3000);
        let now = Instant::now();
        // 200 DIP rail from x=15 spanning 2000..4050.
        let track = DipRect::new(0.0, 0.0, 230.0, 30.0);
        assert_eq!(row.slider.drag_to_x(track, 500.0, now), 4050.0);
        assert_eq!(row.slider.format_display_value(), "Unlimited");
        assert_eq!(row.slider.drag_to_x(track, 115.0, now), 3000.0);
        assert_eq!(row.slider.drag_to_x(track, -10.0, now), 2000.0);
        assert_eq!(row.slider.end_drag(), Some(2000.0));
        assert_eq!(row.mhz(), 2000);

        assert_eq!(row.slider.jump_to_end(true), Some(4050.0));
        assert_eq!(row.mhz(), 0);
        assert_eq!(row.slider.step_by(-1, now, true), Some(4000.0));
        assert_eq!(row.slider.format_display_value(), "4000 MHz");
        assert_eq!(row.slider.step_by(1, now, true), Some(4050.0));
        assert_eq!(row.mhz(), 0);
        assert_eq!(row.slider.page_by(-1), Some(3800.0));
        assert_eq!(row.slider.committed_value, 3800.0);
        assert_eq!(row.slider.jump_to_end(false), Some(2000.0));
        assert_eq!(row.slider.jump_to_end(false), None);
        row.slider.state.disabled = true;
        assert_eq!(row.slider.page_by(1), None);
    }

    #[test]
    fn max_value_text_only_replaces_the_readout_at_max() {
        let mut slider = SettingSliderRow::new("", 0.0, 0.0, 0.0);
        slider.zero_value_text = Some("Off".into());
        assert_eq!(slider.format_display_value(), "Off");
        slider.max = 10.0;
        slider.max_value_text = Some("Max".into());
        slider.set_value_from_code(10.0);
        assert_eq!(slider.format_display_value(), "Max");
        slider.set_value_from_code(4.0);
        assert_eq!(slider.format_display_value(), "4");
    }

    #[test]
    fn switch_metrics_match_design_md() {
        let sw = RectangularSwitch {
            checked: false,
            on_text: None,
            off_text: None,
            state: InteractionState::default(),
            automation_id: "Sw".into(),
        };
        assert!(!sw.has_option_labels());
        let track = DipRect::new(0.0, 0.0, 44.0, 24.0);
        let off_cx = sw.thumb_center_x(track, 0.0);
        let on_cx = sw.thumb_center_x(track, 1.0);
        assert_eq!(off_cx, 12.0); // 3 clearance + 9 radius
        assert_eq!(on_cx, 32.0); // 20 travel
    }

    #[test]
    fn switch_and_dropdown_motion_interpolate_and_settle_idle() {
        let mut motion = MotionEngine::new(true);
        let theme = ThemeTokens::default();
        let t0 = Instant::now();
        let sw = RectangularSwitch {
            checked: true,
            on_text: None,
            off_text: None,
            state: InteractionState::default(),
            automation_id: "SwAnim".into(),
        };
        sw.animate_interaction(
            &mut motion,
            100,
            false,
            InteractionState::default(),
            &theme,
            t0,
        );
        let _ = motion.tick(t0 + std::time::Duration::from_millis(75));
        let p = sw.thumb_progress(&motion, 100);
        assert!(p > 0.5 && p < 1.0);
        let track = DipRect::new(0.0, 0.0, 44.0, 24.0);
        let cx = sw.thumb_center_x(track, p);
        assert!(cx > 22.0 && cx < 32.0);
        let _ = motion.tick(t0 + crate::motion::DURATION_SELECTION);
        let p_150 = sw.thumb_progress(&motion, 100);
        assert!(p_150 > 0.9 && p_150 <= 1.0);
        let _ = motion.tick(t0 + std::time::Duration::from_millis(320));
        assert_eq!(sw.thumb_progress(&motion, 100), 1.0);
        assert!(motion.is_idle());

        let mut dd = SettingDropdownRow {
            title: "Theme".into(),
            state_text: String::new(),
            is_overridden: false,
            items: vec!["Graphite".into(), "Dark".into()],
            selected_index: 0,
            min_dropdown_width: 140.0,
            popup_open: false,
            can_reset: false,
            state: InteractionState::default(),
            automation_id: "DdTheme".into(),
        };
        dd.animate_popup(&mut motion, 101, true, t0);
        let _ = motion.tick(t0 + std::time::Duration::from_millis(75));
        let pop_p = dd.popup_progress(&motion, 101);
        assert!(pop_p > 0.5 && pop_p < 1.0);
        let m =
            SettingDropdownRow::popup_entrance_matrix(DipRect::new(0.0, 30.0, 140.0, 80.0), pop_p);
        assert!(m.m11 > POPUP_ENTER_SCALE && m.m11 < 1.0);
        assert!(
            m.m32 < 30.0,
            "dropdown entrance should slide subtly downward from trigger"
        );
        let _ = motion.tick(t0 + crate::motion::DURATION_POPUP);
        assert_eq!(dd.popup_progress(&motion, 101), 1.0);
        assert!(motion.is_idle());
    }

    #[test]
    fn switch_thumb_squash_and_stretch_preserves_area_and_bounds() {
        let track = DipRect::new(10.0, 20.0, 44.0, 24.0);
        let min_x = track.x + SpacingTokens::SWITCH_CLEARANCE;
        let max_x = track.right() - SpacingTokens::SWITCH_CLEARANCE;
        let rest_size = SpacingTokens::SWITCH_THUMB;
        let rest_area = rest_size * rest_size;

        let sw = RectangularSwitch {
            checked: true,
            on_text: None,
            off_text: None,
            state: InteractionState::default(),
            automation_id: "SwSquash".into(),
        };
        let off = sw.thumb_rect(track, 0.0, true);
        let on = sw.thumb_rect(track, 1.0, true);
        assert!((off.x - min_x).abs() < 0.001 && (off.width - rest_size).abs() < 0.001);
        assert!((on.right() - max_x).abs() < 0.001 && (on.height - rest_size).abs() < 0.001);

        let mid = sw.thumb_rect(track, 0.5, true);
        assert!(mid.width > rest_size, "thumb should stretch horizontally mid-glide");
        assert!(mid.height < rest_size, "thumb should squash vertically mid-glide");
        assert!((mid.width * mid.height - rest_area).abs() < 0.1);
        assert!((mid.center_y() - track.center_y()).abs() < 0.001);

        for step in 0..=20 {
            let p = step as f32 / 20.0;
            let r = sw.thumb_rect(track, p, true);
            assert!(r.x >= min_x - 0.001 && r.right() <= max_x + 0.001);
        }

        // Press feedback anchors to the active resting edge and elongates inward.
        let mut pressed = sw.clone();
        pressed.state.pressed = true;
        let p_off = pressed.thumb_rect(track, 0.0, true);
        let p_on = pressed.thumb_rect(track, 1.0, true);
        assert!((p_off.x - min_x).abs() < 0.001 && p_off.width > rest_size && p_off.height < rest_size);
        assert!((p_on.right() - max_x).abs() < 0.001 && p_on.width > rest_size && p_on.height < rest_size);

        // Reduced motion disables squash and stretch entirely.
        let reduced_mid = pressed.thumb_rect(track, 0.5, false);
        assert!((reduced_mid.width - rest_size).abs() < 0.001);
        assert!((reduced_mid.height - rest_size).abs() < 0.001);

        // Velocity-linked spring visual stretches during motion and cushions on overshoot.
        let fast = crate::motion::SwitchVisual {
            pos: 0.45,
            vel: 11.5,
            target: 1.0,
            press_t: 0.0,
            bg: None,
        };
        let fast_r = sw.thumb_rect_visual(track, fast, true);
        assert!(fast_r.width > rest_size + 4.0);
        assert!(fast_r.height < rest_size - 2.0);
        assert!((fast_r.width * fast_r.height - rest_area).abs() < 0.2);

        let impact = crate::motion::SwitchVisual {
            pos: 1.025,
            vel: 0.0,
            target: 1.0,
            press_t: 0.0,
            bg: None,
        };
        let impact_r = sw.thumb_rect_visual(track, impact, true);
        assert!(impact_r.width < rest_size, "overshoot should lightly squash horizontally");
        assert!(impact_r.height > rest_size, "overshoot should expand vertically");
    }

    #[test]
    fn dropdown_visible_rows_include_partial_rows_and_match_hit_testing() {
        let popup = |scroll| DropdownPopup::compute(
            DipRect::new(20.0, 48.0, 128.0, 30.0),
            DipRect::new(0.0, 0.0, 600.0, 500.0),
            32.0,
            128.0,
            1000,
            scroll,
        );
        assert_eq!(popup(0.0).visible_rows(), 0..10);
        let scrolled = popup(DropdownPopup::DEFAULT_ITEM_HEIGHT * 12.5);
        let inner = scrolled.inner_rect();
        assert_eq!(scrolled.visible_rows(), 12..23);
        assert_eq!(scrolled.hit(DipPoint::new(inner.center_x(), inner.y + 1.0)), Some(12));
        assert_eq!(scrolled.hit(DipPoint::new(inner.center_x(), inner.bottom() - 1.0)), Some(22));
        assert_eq!(popup(f32::MAX).visible_rows(), 990..1000);
    }

    #[test]
    fn dropdown_popup_flips_upward_when_full_list_fits_above_and_scrolls_when_overflowing_both() {
        // Trigger near bottom: 8 items (218 DIP) do not fit below (162 DIP) but DO fit above (324 DIP),
        // so the popup flips upward with zero clipping and zero unnecessary scrollbar.
        let bounds = DipRect::new(0.0, 0.0, 500.0, 560.0);
        let anchor = DipRect::new(180.0, 360.0, 290.0, 32.0);
        let compact_popup = DropdownPopup::compute(anchor, bounds, 32.0, 128.0, 8, 0.0);
        assert!(
            compact_popup.opens_above,
            "popup that fits fully above should flip upward rather than clip/scroll below"
        );
        assert_eq!(compact_popup.rect.width, 128.0);
        assert_eq!(compact_popup.rect.right(), anchor.right());
        assert!(compact_popup.rect.bottom() <= anchor.y);
        assert!(compact_popup.max_scroll() <= 0.5);

        // Long list (10 items = 270 DIP) in tighter space above/below scrolls internally below.
        let tight_bounds = DipRect::new(0.0, 0.0, 500.0, 440.0);
        let mid_anchor = DipRect::new(180.0, 220.0, 290.0, 32.0);
        let popup = DropdownPopup::compute(mid_anchor, tight_bounds, 32.0, mid_anchor.width, 10, 0.0);
        assert!(
            !popup.opens_above,
            "dropdown with usable space below and no full fit above must open downward"
        );
        assert!(popup.rect.y >= mid_anchor.bottom());
        assert!(popup.rect.bottom() <= tight_bounds.bottom());
        assert!(popup.max_scroll() > 0.5, "overflowing downward popup must scroll");

        // Scrolling clamps cleanly and updates hit-testing to lower items.
        let mut st = DropdownPopupState::default();
        assert!(st.scroll_by(&popup, -2.0));
        let scrolled = DropdownPopup::compute(mid_anchor, tight_bounds, 32.0, mid_anchor.width, 10, st.scroll_y);
        assert!(scrolled.scroll_y > 0.0);
        let inner = scrolled.inner_rect();
        let hit_idx = scrolled.hit(DipPoint::new(inner.center_x(), inner.y + 10.0));
        assert!(hit_idx.is_some_and(|idx| idx >= 1));

        // Near bottom edge (< 3 items fit below, abundant space above) -> flips upward cleanly.
        let bottom_anchor = DipRect::new(180.0, 500.0, 290.0, 32.0);
        let flipped = DropdownPopup::compute(bottom_anchor, bounds, 32.0, bottom_anchor.width, 5, 0.0);
        assert!(flipped.opens_above, "tight bottom trigger should flip upward");
        assert!(flipped.rect.bottom() <= bottom_anchor.y);
    }

    #[test]
    fn slider_discrete_stops_display_friendly_label_support_clickable_captions_and_ignore_disabled() {
        let mut slider = SettingSliderRow::new("Fan Response", 0.0, 2.0, 1.0);
        slider.drag_snap_step = 1.0;
        slider.set_labeled_stops([(0.0, "Fast"), (1.0, "Balanced"), (2.0, "Smooth")]);
        assert_eq!(slider.format_display_value(), "Balanced");

        let track = DipRect::new(20.0, 40.0, 300.0, 30.0);
        let caps: Vec<_> = slider.stop_caption_rects(track).collect();
        assert_eq!(caps.len(), 3);
        // Click "Smooth" caption underneath the third stop.
        let smooth_rect = caps[2].1;
        let committed = slider.click_stop_caption(
            track,
            DipPoint::new(smooth_rect.center_x(), smooth_rect.center_y()),
        );
        assert_eq!(committed, Some(2.0));
        assert_eq!(slider.draft_value, 2.0);
        assert_eq!(slider.committed_value, 2.0);
        assert_eq!(slider.format_display_value(), "Smooth");

        // Click "Fast" caption underneath the first stop.
        let fast_rect = caps[0].1;
        let committed_fast = slider.click_stop_caption(
            track,
            DipPoint::new(fast_rect.center_x(), fast_rect.center_y()),
        );
        assert_eq!(committed_fast, Some(0.0));
        assert_eq!(slider.format_display_value(), "Fast");

        // Disabled slider rejects drag, step, and caption click.
        slider.state.disabled = true;
        let t0 = Instant::now();
        assert_eq!(slider.drag_to_x(track, track.right() - 5.0, t0), 0.0);
        assert_eq!(slider.step_by(1, t0, true), None);
        assert_eq!(
            slider.click_stop_caption(
                track,
                DipPoint::new(smooth_rect.center_x(), smooth_rect.center_y()),
            ),
            None
        );
        assert_eq!(slider.draft_value, 0.0);

        // Disabled dropdown ignores open animation request.
        let mut motion = MotionEngine::new(true);
        let mut dd = SettingDropdownRow {
            title: "Locked".into(),
            state_text: String::new(),
            is_overridden: false,
            items: vec!["A".into(), "B".into()],
            selected_index: 0,
            min_dropdown_width: 120.0,
            popup_open: false,
            can_reset: false,
            state: InteractionState {
                disabled: true,
                ..Default::default()
            },
            automation_id: "DdDisabled".into(),
        };
        dd.animate_popup(&mut motion, 200, true, t0);
        assert!(!dd.popup_open);
        assert!(motion.is_idle());
    }

    #[test]
    fn slider_motion_expands_thumb_halo_without_delaying_drag_position() {
        use std::time::Duration;
        let mut slider = SettingSliderRow::new("PL1", 5.0, 250.0, 45.0);
        let track = DipRect::new(0.0, 0.0, 240.0, 30.0);
        let mut motion = MotionEngine::new(true);
        let t0 = Instant::now();

        let idle = InteractionState::default();
        slider.state.hovered = true;
        slider.sync_motion(&mut motion, 910, idle, t0);
        assert!(motion.has_active_for_node(910));
        let _ = motion.tick(t0 + Duration::from_millis(60));
        let hover_mid = motion
            .current_float(TrackKey::new(910, AnimatedProperty::Progress))
            .unwrap();
        assert!(hover_mid > 0.3 && hover_mid < 1.0);

        let hovered = slider.state;
        slider.state.pressed = true;
        slider.sync_motion(&mut motion, 910, hovered, t0 + Duration::from_millis(60));
        let dragged_val = slider.drag_to_x(track, track.center_x() + 60.0, t0 + Duration::from_millis(60));
        assert!(dragged_val > 120.0, "drag thumb position must update immediately");

        let _ = motion.tick(t0 + Duration::from_millis(200));
        assert!(motion.is_idle());

        // Disabled slider clears any active halo tracks.
        slider.state.disabled = true;
        slider.sync_motion(&mut motion, 910, hovered, t0 + Duration::from_millis(210));
        assert!(motion.is_idle());
    }
}
