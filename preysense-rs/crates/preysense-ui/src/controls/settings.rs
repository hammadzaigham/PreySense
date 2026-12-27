//! Shared settings rows matching `SettingSwitchRow`, `RectangularSwitch`,
//! `SettingDropdownRow`, `SettingSliderRow`, `CpuPowerLimitSliderRow`,
//! `SettingActionRow`, `SettingValueRow`, and `SettingProgressIndicator`.

use core::fmt::Write as _;
use std::time::Instant;

use crate::controls::StackText;
use crate::dpi::{DipPoint, DipRect};
use crate::motion::SliderDebounceState;
use crate::renderer::{Canvas, RenderError, TextAlign, TextFormatSpec, TextWeight, VerticalAlign};
use crate::theme::{RadiiTokens, SpacingTokens, ThemeTokens, TypographyTokens};

use super::primitives::{Button, ButtonVariant, InteractionState, ThemedIcon, draw_focus_ring};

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

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        if self.has_option_labels() {
            let track_bg = if self.state.disabled {
                theme.disabled_control
            } else if self.state.hovered {
                theme.button_hover
            } else {
                theme.button_main
            };
            canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, track_bg)?;
            let seg_w = (rect.width - 4.0).max(0.0) * 0.5;
            let off_rect = DipRect::new(
                rect.x + 2.0,
                rect.y + 2.0,
                seg_w,
                (rect.height - 4.0).max(0.0),
            );
            let on_rect = DipRect::new(off_rect.right(), rect.y + 2.0, seg_w, off_rect.height);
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
            } else if !self.checked {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            let on_fg = if self.state.disabled {
                theme.text_muted
            } else if self.checked {
                theme.text_primary
            } else {
                theme.text_secondary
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
            let active_seg = if self.checked { on_rect } else { off_rect };
            let ul_w = SpacingTokens::LABELED_SWITCH_UNDERLINE_WIDTH;
            let ul_h = SpacingTokens::LABELED_SWITCH_UNDERLINE_HEIGHT;
            let ul = DipRect::new(
                active_seg.center_x() - ul_w * 0.5,
                active_seg.bottom() - ul_h - 1.0,
                ul_w,
                ul_h,
            );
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
                self.state.keyboard_focused,
            );
        }

        let track = DipRect::new(
            rect.right() - SpacingTokens::SWITCH_WIDTH,
            rect.center_y() - SpacingTokens::SWITCH_HEIGHT * 0.5,
            SpacingTokens::SWITCH_WIDTH,
            SpacingTokens::SWITCH_HEIGHT,
        );
        let track_bg = if self.state.disabled {
            theme.disabled_control
        } else if self.checked {
            theme.control_active
        } else if self.state.hovered {
            theme.button_second
        } else {
            theme.button_hover
        };
        let thumb_color = if self.state.disabled {
            theme.text_muted
        } else if self.checked {
            theme.text_on_accent
        } else {
            theme.text_primary
        };
        canvas.fill_rounded_rect(track, RadiiTokens::SWITCH_TRACK, track_bg)?;
        let cx = self.thumb_center_x(track, if self.checked { 1.0 } else { 0.0 });
        let r = SpacingTokens::SWITCH_THUMB * 0.5;
        canvas.fill_ellipse(DipPoint::new(cx, track.center_y()), r, r, thumb_color)?;
        draw_focus_ring(
            canvas,
            track,
            RadiiTokens::SWITCH_TRACK,
            theme,
            self.state.keyboard_focused,
        )
    }
}

/// Settings row with optional icon, title, optional warning icon, and `RectangularSwitch`.
#[derive(Debug, Clone)]
pub struct SettingSwitchRow {
    pub title: String,
    pub icon_key: Option<&'static str>,
    pub warning_tooltip: Option<String>,
    pub switch: RectangularSwitch,
}

impl SettingSwitchRow {
    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let mut x = row_rect.x;
        if let Some(icon_key) = self.icon_key {
            let ir = DipRect::new(x, row_rect.center_y() - 7.0, 14.0, 14.0);
            ThemedIcon::stroke(icon_key).draw(canvas, ir, theme.icon_foreground)?;
            x += 20.0;
        }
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
            ((off_w.max(on_w) + 20.0) * 2.0 + 4.0).clamp(96.0, 150.0)
        } else {
            SpacingTokens::SWITCH_WIDTH
        };
        let warn_space = if self.warning_tooltip.is_some() {
            24.0
        } else {
            0.0
        };
        let label_rect = DipRect::new(
            x,
            row_rect.y,
            (row_rect.right() - x - sw_w - warn_space - 12.0).max(0.0),
            row_rect.height,
        );
        let fg = if self.switch.state.disabled {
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
        .with_wrap(true);
        canvas.draw_text_spec(&self.title, label_rect, fmt, fg, None)?;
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
        self.switch.draw(canvas, sw_rect, theme, locale)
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

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let combo_w = self
            .min_dropdown_width
            .max(110.0)
            .min((row_rect.width * 0.55).max(110.0));
        let combo_rect = DipRect::new(
            row_rect.right() - combo_w,
            row_rect.center_y() - SpacingTokens::DROPDOWN_HEIGHT * 0.5,
            combo_w,
            SpacingTokens::DROPDOWN_HEIGHT,
        );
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

        let bg = if self.state.disabled {
            theme.disabled_control
        } else if self.state.hovered {
            theme.button_hover
        } else {
            theme.button_main
        };
        canvas.fill_rounded_rect(combo_rect, RadiiTokens::CONTROL, bg)?;
        let selected_label = self
            .items
            .get(self.selected_index)
            .map(String::as_str)
            .unwrap_or("");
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
            (combo_rect.width - 38.0).max(0.0),
            combo_rect.height,
        );
        canvas.draw_text_spec(selected_label, text_rect, item_fmt, fg, None)?;
        let arrow_rect = DipRect::new(
            combo_rect.right() - 22.0,
            combo_rect.center_y() - 6.0,
            12.0,
            12.0,
        );
        let arrow_key = if self.popup_open {
            "Lucide.ChevronUp"
        } else {
            "Lucide.ChevronDown"
        };
        let arrow_color = if self.state.disabled {
            theme.text_muted
        } else if self.popup_open {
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
            self.state.keyboard_focused,
        )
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
}

impl SettingSliderRow {
    pub fn new(title: impl Into<String>, min: f64, max: f64, value: f64) -> Self {
        let clamped = value.clamp(min, max);
        Self {
            title: title.into(),
            state_text: String::new(),
            is_overridden: false,
            unit: String::new(),
            zero_value_text: None,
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
        }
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

    /// Programmatic value update: cancels any stale pending debounce immediately.
    pub fn set_value_from_code(&mut self, value: f64) {
        let clamped = value.clamp(self.min, self.max);
        self.debounce.cancel();
        self.draft_value = clamped;
        self.committed_value = clamped;
    }

    /// Pointer down/drag: updates `draft_value` immediately (applying `drag_snap_step`)
    /// and defers commit until release.
    pub fn drag_to_x(&mut self, track_rect: DipRect, x: f32, now: Instant) -> f64 {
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
        self.debounce.set_drag_active(false);
        let (_, new_val) = self.debounce.flush()?;
        self.committed_value = new_val;
        Some(new_val)
    }

    /// Keyboard/stepper adjustment: immediate draft + immediate commit when `commit_now`
    /// is true, or debounced otherwise.
    pub fn step_by(&mut self, direction: i32, now: Instant, commit_now: bool) -> Option<f64> {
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

    /// Polls pending debounce timer; returns `Some(committed)` once elapsed.
    pub fn poll_commit(&mut self, now: Instant) -> Option<f64> {
        let (_, new_val) = self.debounce.poll(now)?;
        self.committed_value = new_val;
        Some(new_val)
    }

    fn apply_drag_snap(&self, raw: f64) -> f64 {
        if self.drag_snap_step > 0.0 {
            let snapped = (raw / self.drag_snap_step).round() * self.drag_snap_step;
            snapped.clamp(self.min, self.max)
        } else {
            raw.clamp(self.min, self.max)
        }
    }

    pub fn format_display_value(&self) -> String {
        let rounded = self.draft_value.round() as i64;
        if rounded == 0
            && let Some(zero) = &self.zero_value_text
            && !zero.is_empty()
        {
            return zero.clone();
        }
        if self.unit.is_empty() {
            format!("{rounded}")
        } else {
            format!("{rounded} {}", self.unit)
        }
    }

    pub fn thumb_center_x(&self, track_rect: DipRect) -> f32 {
        let inset = SpacingTokens::SLIDER_HIT_TARGET * 0.5;
        let rail_left = track_rect.x + inset;
        let rail_width = (track_rect.width - inset * 2.0).max(0.0);
        let span = (self.max - self.min).max(1e-6);
        let frac = ((self.draft_value - self.min) / span).clamp(0.0, 1.0) as f32;
        rail_left + rail_width * frac
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        header_rect: DipRect,
        track_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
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
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        let val_fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::SemiBold,
            locale,
        )
        .with_tabular(true)
        .with_align(TextAlign::Trailing, VerticalAlign::Center);
        canvas.draw_text_spec(&self.title, header_rect, label_fmt, fg, None)?;
        let rounded = self.draft_value.round() as i64;
        if rounded == 0
            && let Some(zero) = &self.zero_value_text
            && !zero.is_empty()
        {
            canvas.draw_text_spec(zero, header_rect, val_fmt, fg, None)?;
        } else {
            let mut val_buf = StackText::<64>::new();
            if self.unit.is_empty() {
                let _ = write!(val_buf, "{rounded}");
            } else {
                let _ = write!(val_buf, "{rounded} {}", self.unit);
            }
            canvas.draw_text_spec(val_buf.as_str(), header_rect, val_fmt, fg, None)?;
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

        let (thumb_fill, thumb_border, stroke_w) = if self.state.disabled {
            (theme.button_hover, theme.text_muted, 1.5)
        } else if self.state.pressed {
            (theme.control_thumb_pressed, theme.accent, 2.5)
        } else if self.state.hovered {
            (theme.control_thumb_hover, theme.accent, 2.5)
        } else {
            (theme.control_thumb, theme.control_thumb_border, 1.5)
        };
        let r = SpacingTokens::SLIDER_THUMB_SIZE * 0.5;
        let center = DipPoint::new(thumb_cx, track_rect.center_y());
        canvas.fill_ellipse(center, r, r, thumb_fill)?;
        canvas.stroke_ellipse(center, r, r, thumb_border, stroke_w)?;
        draw_focus_ring(
            canvas,
            track_rect,
            RadiiTokens::CONTROL,
            theme,
            self.state.keyboard_focused,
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

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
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
        self.button.draw(canvas, btn_rect, theme, locale)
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
    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        row_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let unit_w = if self.unit.is_empty() { 0.0 } else { 28.0 };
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
            self.state.keyboard_focused,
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
    fn cpu_power_limit_stepper_uses_1w_increment_while_drag_snaps_to_5w() {
        let mut row = CpuPowerLimitSliderRow::new("PL1", Some(60), true);
        let t0 = Instant::now();
        let stepped = row.slider.step_by(1, t0, true);
        assert_eq!(stepped, Some(61.0));
        assert_eq!(row.slider.draft_value, 61.0);
        assert_eq!(row.slider.drag_snap_step, 5.0);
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
}
