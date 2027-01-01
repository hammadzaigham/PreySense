//! Shared `DESIGN.md` visual primitives: `WindowTitleBar`, `Card`,
//! `WindowFooterSurface`, buttons (`Primary`, `Standard`, `SubtleDanger`,
//! `DashboardNavigation`, `Icon`), `Checkbox`, `Tooltip`, `Modal`,
//! `CollapsibleSection`, `ScrollView`, `ThemedIcon`, and `BatteryMeter`.

use core::fmt::Write as _;
use std::time::{Duration, Instant};

use crate::controls::StackText;
use crate::dpi::{DipPoint, DipRect, DipSize};
use crate::motion::{
    AnimatedProperty, DURATION_CHECKBOX, DURATION_HOVER, DURATION_METER, DURATION_PRESS,
    DURATION_TOOLTIP, DURATION_TOOLTIP_CLOSE, Easing, MotionEngine, TOOLTIP_ENTER_OFFSET_Y,
    TOOLTIP_ENTER_SCALE, TrackKey, anchor_rotation_matrix, anchor_scale_translate_matrix,
    control_child_node_id,
};
use crate::renderer::{Canvas, RenderError, TextAlign, TextFormatSpec, TextWeight, VerticalAlign};
use crate::theme::{RadiiTokens, Rgba, SpacingTokens, ThemeTokens, TypographyTokens};

/// Shared focus ring helper drawn ONLY when keyboard/controller navigation is active.
pub fn draw_focus_ring(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    corner_radius: f32,
    theme: &ThemeTokens,
    keyboard_focus: bool,
) -> Result<(), RenderError> {
    if !keyboard_focus {
        return Ok(());
    }
    let ring = DipRect::new(
        rect.x - 2.0,
        rect.y - 2.0,
        rect.width + 4.0,
        rect.height + 4.0,
    );
    canvas.stroke_rounded_rect(ring, corner_radius + 1.0, theme.control_focused_border, 2.0)
}

/// Shared Lucide/Vadivam vector icon renderer (`ThemedIcon` equivalent).
#[derive(Debug, Clone)]
pub struct ThemedIcon {
    pub icon_key: &'static str,
    pub stroke_thickness: f32,
    pub filled: bool,
}

impl ThemedIcon {
    pub const fn stroke(icon_key: &'static str) -> Self {
        Self {
            icon_key,
            stroke_thickness: 1.85,
            filled: false,
        }
    }

    pub const fn filled(icon_key: &'static str) -> Self {
        Self {
            icon_key,
            stroke_thickness: 0.0,
            filled: true,
        }
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        color: Rgba,
    ) -> Result<(), RenderError> {
        canvas.draw_icon(
            self.icon_key,
            rect,
            color,
            self.stroke_thickness,
            self.filled,
        )
    }
}

/// Visual state shared by interactive controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InteractionState {
    pub hovered: bool,
    pub pressed: bool,
    pub disabled: bool,
    pub keyboard_focused: bool,
}

impl InteractionState {
    /// Returns `true` when the control can accept pointer or keyboard activation.
    #[inline]
    pub const fn is_interactive(self) -> bool {
        !self.disabled
    }

    /// Returns a sanitized state with hover, press, and focus cleared whenever `disabled` is true.
    #[inline]
    pub const fn effective(self) -> Self {
        if self.disabled {
            Self {
                hovered: false,
                pressed: false,
                disabled: true,
                keyboard_focused: false,
            }
        } else {
            self
        }
    }
}

/// Non-resizable borderless window title bar: 32 DIP high, 36×32 close hit area
/// flush top-right with 18 DIP `Lucide.X`, zero footer Close button.
#[derive(Debug, Clone)]
pub struct WindowTitleBar {
    pub title: String,
    pub subtitle: String,
    pub close_state: InteractionState,
    pub close_automation_id: String,
}

impl Default for WindowTitleBar {
    fn default() -> Self {
        Self {
            title: "PreySense".to_string(),
            subtitle: String::new(),
            close_state: InteractionState::default(),
            close_automation_id: "BtnClose".to_string(),
        }
    }
}

impl WindowTitleBar {
    pub fn close_button_rect(&self, bar_rect: DipRect) -> DipRect {
        DipRect::new(
            bar_rect.right() - SpacingTokens::CLOSE_BUTTON_WIDTH,
            bar_rect.y,
            SpacingTokens::CLOSE_BUTTON_WIDTH,
            SpacingTokens::TITLE_BAR_HEIGHT,
        )
    }

    pub fn drag_rect(&self, bar_rect: DipRect) -> DipRect {
        DipRect::new(
            bar_rect.x,
            bar_rect.y,
            (bar_rect.width - SpacingTokens::CLOSE_BUTTON_WIDTH).max(0.0),
            SpacingTokens::TITLE_BAR_HEIGHT,
        )
    }

    pub fn hit_test_close(&self, bar_rect: DipRect, pt: DipPoint) -> bool {
        self.close_state.is_interactive() && self.close_button_rect(bar_rect).contains(pt)
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        bar_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let title_fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_TITLE,
            TextWeight::SemiBold,
            locale,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        let icon_size = 16.0_f32;
        let icon_rect = DipRect::new(
            bar_rect.x + 12.0,
            bar_rect.center_y() - icon_size * 0.5,
            icon_size,
            icon_size,
        );
        if !canvas.draw_app_icon(icon_rect)? {
            ThemedIcon::filled("Brand.PredatorLogo").draw(
                canvas,
                icon_rect,
                theme.text_secondary,
            )?;
        }
        let title_rect = DipRect::new(
            bar_rect.x + 12.0 + icon_size + 8.0,
            bar_rect.y,
            (bar_rect.width - SpacingTokens::CLOSE_BUTTON_WIDTH - 20.0 - icon_size - 8.0).max(0.0),
            bar_rect.height,
        );
        if self.subtitle.is_empty() {
            canvas.draw_text_spec(&self.title, title_rect, title_fmt, theme.text_primary, None)?;
        } else if self.title.len() + 1 + self.subtitle.len() <= 256 {
            let mut buf = StackText::<256>::new();
            let _ = write!(buf, "{} {}", self.title, self.subtitle);
            canvas.draw_text_spec(
                buf.as_str(),
                title_rect,
                title_fmt,
                theme.text_primary,
                None,
            )?;
        } else {
            let combined = format!("{} {}", self.title, self.subtitle);
            canvas.draw_text_spec(&combined, title_rect, title_fmt, theme.text_primary, None)?;
        }

        let close_rect = self.close_button_rect(bar_rect);
        let close_state = self.close_state.effective();
        let (bg, fg) = if close_state.disabled {
            (Rgba::TRANSPARENT, theme.text_muted)
        } else if close_state.pressed {
            (theme.danger_pressed, Rgba::WHITE)
        } else if close_state.hovered {
            (theme.danger, Rgba::WHITE)
        } else {
            (Rgba::TRANSPARENT, theme.text_secondary)
        };
        if bg.a > 0 {
            canvas.fill_rect(close_rect, bg)?;
        }
        let icon_rect = DipRect::new(
            close_rect.center_x() - 9.0,
            close_rect.center_y() - 9.0,
            18.0,
            18.0,
        );
        ThemedIcon::stroke("Lucide.X").draw(canvas, icon_rect, fg)?;
        draw_focus_ring(
            canvas,
            DipRect::new(
                close_rect.x + 2.0,
                close_rect.y + 2.0,
                (close_rect.width - 4.0).max(0.0),
                (close_rect.height - 4.0).max(0.0),
            ),
            RadiiTokens::CONTROL,
            theme,
            close_state.keyboard_focused,
        )
    }
}

/// Standard section card (`OriginalSectionPanelStyle`, 8 DIP radius, 12 DIP pad).
#[derive(Debug, Clone, Copy, Default)]
pub struct Card;

impl Card {
    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
    ) -> Result<(), RenderError> {
        canvas.fill_rounded_rect(rect, RadiiTokens::CARD, theme.card_bg)
    }

    pub fn draw_elevated(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
    ) -> Result<(), RenderError> {
        canvas.fill_rounded_rect(rect, RadiiTokens::CARD, theme.elevated_card_bg)
    }
}

/// Persistent inset action footer (`WindowFooterSurfaceStyle`, 8 DIP radius, 8 DIP pad, 34-high equal actions).
#[derive(Debug, Clone)]
pub struct WindowFooterSurface {
    pub buttons: Vec<Button>,
}

impl WindowFooterSurface {
    pub const ACTION_GAP: f32 = SpacingTokens::FOOTER_ACTION_GAP;

    fn action_metrics(&self, footer_rect: DipRect) -> (usize, f32, f32, f32) {
        let count = self.buttons.len();
        if count == 0 {
            return (0, 0.0, 0.0, 0.0);
        }
        let inner_x = footer_rect.x + SpacingTokens::FOOTER_PADDING;
        let inner_y = footer_rect.y + SpacingTokens::FOOTER_PADDING;
        let inner_w = (footer_rect.width - SpacingTokens::FOOTER_PADDING * 2.0).max(0.0);
        let btn_w = ((inner_w - Self::ACTION_GAP * (count - 1) as f32) / count as f32).max(0.0);
        (count, inner_x, inner_y, btn_w)
    }

    pub fn action_rects(&self, footer_rect: DipRect) -> Vec<DipRect> {
        let (count, inner_x, inner_y, btn_w) = self.action_metrics(footer_rect);
        (0..count)
            .map(|i| {
                DipRect::new(
                    inner_x + i as f32 * (btn_w + Self::ACTION_GAP),
                    inner_y,
                    btn_w,
                    SpacingTokens::STANDARD_ACTION_HEIGHT,
                )
            })
            .collect()
    }

    pub fn desired_height() -> f32 {
        SpacingTokens::FOOTER_PADDING * 2.0 + SpacingTokens::STANDARD_ACTION_HEIGHT
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        footer_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        canvas.fill_rounded_rect(footer_rect, RadiiTokens::CARD, theme.card_bg)?;
        let (_, inner_x, inner_y, btn_w) = self.action_metrics(footer_rect);
        for (i, btn) in self.buttons.iter().enumerate() {
            let rect = DipRect::new(
                inner_x + i as f32 * (btn_w + Self::ACTION_GAP),
                inner_y,
                btn_w,
                SpacingTokens::STANDARD_ACTION_HEIGHT,
            );
            btn.draw(canvas, rect, theme, locale)?;
        }
        Ok(())
    }

    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        footer_rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        base_node_id: u64,
    ) -> Result<(), RenderError> {
        canvas.fill_rounded_rect(footer_rect, RadiiTokens::CARD, theme.card_bg)?;
        let (_, inner_x, inner_y, btn_w) = self.action_metrics(footer_rect);
        for (i, btn) in self.buttons.iter().enumerate() {
            let rect = DipRect::new(
                inner_x + i as f32 * (btn_w + Self::ACTION_GAP),
                inner_y,
                btn_w,
                SpacingTokens::STANDARD_ACTION_HEIGHT,
            );
            btn.draw_with_motion(
                canvas,
                rect,
                theme,
                locale,
                motion,
                control_child_node_id(base_node_id, i),
            )?;
        }
        Ok(())
    }
}

/// Shared button style variants from `DESIGN.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonVariant {
    #[default]
    Standard,
    Primary,
    SubtleDanger,
    DashboardNavigation,
    IconOnly,
}

#[derive(Debug, Clone)]
pub struct Button {
    pub label: String,
    pub icon_key: Option<&'static str>,
    /// Visible fraction of the leading icon, without moving the label.
    pub icon_reveal: f32,
    pub variant: ButtonVariant,
    pub state: InteractionState,
    pub automation_id: String,
    pub tooltip: Option<String>,
}

impl Button {
    pub fn new(label: impl Into<String>, variant: ButtonVariant) -> Self {
        Self {
            label: label.into(),
            icon_key: None,
            icon_reveal: 1.0,
            variant,
            state: InteractionState::default(),
            automation_id: String::new(),
            tooltip: None,
        }
    }

    pub fn primary(label: impl Into<String>) -> Self {
        Self::new(label, ButtonVariant::Primary)
    }

    pub fn subtle_danger(label: impl Into<String>) -> Self {
        Self::new(label, ButtonVariant::SubtleDanger)
    }

    pub fn dashboard_nav(label: impl Into<String>, icon_key: &'static str) -> Self {
        let mut b = Self::new(label, ButtonVariant::DashboardNavigation);
        b.icon_key = Some(icon_key);
        b
    }

    pub fn target_colors(&self, state: InteractionState, theme: &ThemeTokens) -> (Rgba, Rgba) {
        if state.disabled {
            (theme.disabled_control, theme.text_muted)
        } else {
            match self.variant {
                ButtonVariant::Primary => (theme.accent, theme.text_on_accent),
                ButtonVariant::SubtleDanger => {
                    if state.pressed {
                        (theme.danger_pressed, Rgba::WHITE)
                    } else if state.hovered {
                        (theme.danger, Rgba::WHITE)
                    } else {
                        (theme.button_main, theme.text_primary)
                    }
                }
                ButtonVariant::Standard
                | ButtonVariant::DashboardNavigation
                | ButtonVariant::IconOnly => {
                    if state.pressed {
                        (theme.button_second, theme.text_primary)
                    } else if state.hovered {
                        (theme.button_hover, theme.text_primary)
                    } else {
                        (theme.button_main, theme.text_primary)
                    }
                }
            }
        }
    }

    /// Target overlay track value for `Primary` (`-1` pressed, `0` idle, `1` hovered)
    /// and `SubtleDanger` (`0` idle, `1` hovered, `2` pressed — never crosses idle gray).
    fn overlay_target(self_variant: ButtonVariant, state: InteractionState) -> Option<f32> {
        if state.disabled {
            return None;
        }
        match self_variant {
            ButtonVariant::Primary => Some(if state.pressed {
                -1.0
            } else if state.hovered {
                1.0
            } else {
                0.0
            }),
            ButtonVariant::SubtleDanger => Some(if state.pressed {
                2.0
            } else if state.hovered {
                1.0
            } else {
                0.0
            }),
            _ => None,
        }
    }

    /// Triggers press scale (`85 ms` ease-out to `0.97`) and hover color (`120 ms` ease-out).
    /// Disabled controls cancel in-flight interaction tracks and snap immediately.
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
        if self.variant != ButtonVariant::SubtleDanger {
            let (from_bg, _) = self.target_colors(prev_state, theme);
            let (to_bg, _) = self.target_colors(self.state, theme);
            if from_bg != to_bg {
                motion.trigger_hover_color(node_id, from_bg, to_bg, now);
            }
        }
        if prev_state.pressed != self.state.pressed || prev_state.disabled != self.state.disabled {
            motion.trigger_press_scale(node_id, self.state.pressed, self.state.disabled, now);
        }
        if matches!(
            self.variant,
            ButtonVariant::Primary | ButtonVariant::SubtleDanger
        ) && (prev_state.hovered != self.state.hovered
            || prev_state.pressed != self.state.pressed
            || prev_state.disabled != self.state.disabled)
        {
            let prev_ov = Self::overlay_target(self.variant, prev_state).unwrap_or(0.0);
            let next_ov = Self::overlay_target(self.variant, self.state).unwrap_or(0.0);
            if self.variant == ButtonVariant::SubtleDanger {
                let dur = if self.state.pressed || prev_state.pressed {
                    DURATION_PRESS
                } else {
                    DURATION_HOVER
                };
                motion.start_float(
                    TrackKey::new(node_id, AnimatedProperty::Opacity),
                    prev_ov,
                    next_ov,
                    dur,
                    Easing::StrongEaseOut,
                    now,
                );
            } else {
                motion.trigger_hover_opacity(node_id, prev_ov, next_ov, self.state.disabled, now);
            }
        }
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let effective = self.state.effective();
        let target_bg = if self.variant == ButtonVariant::SubtleDanger && !effective.disabled {
            theme.button_main
        } else {
            self.target_colors(effective, theme).0
        };
        let target_ov = Self::overlay_target(self.variant, effective);
        if let Some((bg, ov, scale)) = crate::motion::with_draw_motion(|motion| {
            let node_id = crate::motion::control_anim_id(
                0xA000_0000_0000_0000,
                &self.automation_id,
                (rect.x, rect.y, rect.width, rect.height),
            );
            motion.sync_button(
                node_id,
                target_bg,
                effective.pressed,
                effective.disabled,
                target_ov,
                Instant::now(),
            )
        }) {
            return self.draw_inner(canvas, rect, theme, locale, Some(bg), ov, scale);
        }
        self.draw_inner(canvas, rect, theme, locale, None, None, 1.0)
    }

    /// Draws the button using active `MotionEngine` press-scale and hover-tint tracks.
    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        let bg_override = if self.variant == ButtonVariant::SubtleDanger {
            None
        } else {
            motion.current_color(TrackKey::new(node_id, AnimatedProperty::Background))
        };
        let overlay_state = if motion.animations_allowed() {
            motion.current_float(TrackKey::new(node_id, AnimatedProperty::Opacity))
        } else {
            None
        };
        let scale = motion.press_scale(node_id, self.state.pressed, self.state.disabled);
        self.draw_inner(
            canvas,
            rect,
            theme,
            locale,
            bg_override,
            overlay_state,
            scale,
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
        overlay_override: Option<f32>,
        scale: f32,
    ) -> Result<(), RenderError> {
        let scaled = (scale - 1.0).abs() > 0.0005;
        if scaled {
            canvas.push_transform(anchor_scale_translate_matrix(
                rect.center_x(),
                rect.center_y(),
                scale,
                0.0,
            ));
        }

        let effective = self.state.effective();
        let (default_bg, default_fg) = self.target_colors(effective, theme);
        let mut fg = default_fg;

        let res = (|| -> Result<(), RenderError> {
            if self.variant == ButtonVariant::SubtleDanger && !effective.disabled {
                let t = overlay_override
                    .unwrap_or_else(|| Self::overlay_target(self.variant, effective).unwrap_or(0.0))
                    .clamp(0.0, 2.0);
                let hover_t = t.clamp(0.0, 1.0);
                let press_t = (t - 1.0).clamp(0.0, 1.0);
                canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, theme.button_main)?;
                if hover_t > 0.004 {
                    let hover_red = theme.danger.mix(Rgba::from_rgb(0x18, 0x10, 0x12), 0.14);
                    let fill_rgb = Rgba::lerp_transition(hover_red, theme.danger_pressed, press_t);
                    let fill_alpha = (hover_t * (0.90 + 0.10 * press_t) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    canvas.fill_rounded_rect(
                        rect,
                        RadiiTokens::CONTROL,
                        fill_rgb.with_alpha(fill_alpha),
                    )?;
                }
                fg = Rgba::lerp_transition(theme.text_primary, Rgba::WHITE, hover_t);
            } else {
                let bg = bg_override.unwrap_or(default_bg);
                canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
                if self.variant == ButtonVariant::Primary && !effective.disabled {
                    let ov = overlay_override.unwrap_or(if effective.pressed {
                        -1.0
                    } else if effective.hovered {
                        1.0
                    } else {
                        0.0
                    });
                    if ov < -0.01 {
                        let a = ((-ov).clamp(0.0, 1.0) * 0x24 as f32).round() as u8;
                        canvas.fill_rounded_rect(
                            rect,
                            RadiiTokens::CONTROL,
                            Rgba::from_rgba(0, 0, 0, a),
                        )?;
                    } else if ov > 0.01 {
                        let a = (ov.clamp(0.0, 1.0) * 0x18 as f32).round() as u8;
                        canvas.fill_rounded_rect(
                            rect,
                            RadiiTokens::CONTROL,
                            Rgba::from_rgba(255, 255, 255, a),
                        )?;
                    }
                }
            }

            let weight = if self.variant == ButtonVariant::Primary {
                TextWeight::SemiBold
            } else {
                TextWeight::Medium
            };

            if let Some(icon_key) = self.icon_key {
                if self.variant == ButtonVariant::IconOnly || self.label.is_empty() {
                    let sz = 16.0_f32;
                    let ir = DipRect::new(
                        rect.center_x() - sz * 0.5,
                        rect.center_y() - sz * 0.5,
                        sz,
                        sz,
                    );
                    ThemedIcon::stroke(icon_key).draw(canvas, ir, fg)?;
                } else {
                    let icon_sz = 14.0_f32;
                    let gap = 6.0_f32;
                    let pad_x = 8.0_f32;
                    let fmt = TextFormatSpec::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_BODY,
                        weight,
                        locale,
                    )
                    .with_align(TextAlign::Leading, VerticalAlign::Center)
                    .with_ellipsis(true);
                    let max_text_w = (rect.width - pad_x * 2.0 - icon_sz - gap).max(0.0);
                    let text_w = canvas
                        .measure_text_spec(&self.label, fmt, max_text_w, rect.height, None)
                        .map(|m| m.width)
                        .unwrap_or(0.0)
                        .min(max_text_w);
                    let group_w = icon_sz + gap + text_w;
                    let start_x = rect.x + ((rect.width - group_w) * 0.5).max(pad_x);
                    let ir =
                        DipRect::new(start_x, rect.center_y() - icon_sz * 0.5, icon_sz, icon_sz);
                    let icon = ThemedIcon::stroke(icon_key);
                    if self.icon_reveal >= 1.0 {
                        icon.draw(canvas, ir, fg)?;
                    } else if self.icon_reveal > 0.0 {
                        canvas.push_clip(DipRect::new(
                            ir.x,
                            ir.y,
                            ir.width * self.icon_reveal,
                            ir.height,
                        ));
                        let result = icon.draw(canvas, ir, fg);
                        canvas.pop_clip();
                        result?;
                    }
                    let text_x = ir.right() + gap;
                    let tr = DipRect::new(
                        text_x,
                        rect.y,
                        (rect.right() - pad_x - text_x).max(0.0),
                        rect.height,
                    );
                    canvas.draw_text_spec(&self.label, tr, fmt, fg, None)?;
                }
            } else {
                let fmt = TextFormatSpec::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_BODY,
                    weight,
                    locale,
                )
                .with_align(TextAlign::Center, VerticalAlign::Center)
                .with_ellipsis(true);
                canvas.draw_text_spec(&self.label, rect, fmt, fg, None)?;
            }

            draw_focus_ring(
                canvas,
                rect,
                RadiiTokens::CONTROL,
                theme,
                self.state.effective().keyboard_focused,
            )
        })();

        if scaled {
            canvas.pop_transform();
        }
        res
    }
}

/// Dashboard 3 × 2 navigation grid (`WindowFooterSurfaceStyle`, 8×12 pad, 6 gap, 36-high buttons).
#[derive(Debug, Clone)]
pub struct DashboardNavigationGrid {
    pub buttons: [Button; 6],
}

impl DashboardNavigationGrid {
    pub fn cell_rects(&self, grid_rect: DipRect) -> [DipRect; 6] {
        let pad = SpacingTokens::DASHBOARD_NAV_PADDING;
        let gap = SpacingTokens::DASHBOARD_NAV_GAP;
        let inner_w = (grid_rect.width - pad.horizontal()).max(0.0);
        let cell_w = ((inner_w - gap * 2.0) / 3.0).max(0.0);
        let cell_h = SpacingTokens::DASHBOARD_NAV_HEIGHT;
        core::array::from_fn(|i| {
            let col = i % 3;
            let row = i / 3;
            DipRect::new(
                grid_rect.x + pad.left + col as f32 * (cell_w + gap),
                grid_rect.y + pad.top + row as f32 * (cell_h + gap),
                cell_w,
                cell_h,
            )
        })
    }

    pub fn desired_height() -> f32 {
        SpacingTokens::DASHBOARD_NAV_PADDING.vertical()
            + SpacingTokens::DASHBOARD_NAV_HEIGHT * 2.0
            + SpacingTokens::DASHBOARD_NAV_GAP
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        canvas.fill_rounded_rect(rect, RadiiTokens::CARD, theme.card_bg)?;
        for (btn, cr) in self.buttons.iter().zip(self.cell_rects(rect)) {
            btn.draw(canvas, cr, theme, locale)?;
        }
        Ok(())
    }

    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        base_node_id: u64,
    ) -> Result<(), RenderError> {
        canvas.fill_rounded_rect(rect, RadiiTokens::CARD, theme.card_bg)?;
        for (i, (btn, cr)) in self.buttons.iter().zip(self.cell_rects(rect)).enumerate() {
            btn.draw_with_motion(
                canvas,
                cr,
                theme,
                locale,
                motion,
                control_child_node_id(base_node_id, i),
            )?;
        }
        Ok(())
    }
}

/// Tri-state checkbox (18×18, radius 4, contrasting checkmark/dash on accent fill).
#[derive(Debug, Clone)]
pub struct Checkbox {
    pub label: String,
    /// `Some(true)` checked, `Some(false)` unchecked, `None` indeterminate.
    pub checked: Option<bool>,
    pub state: InteractionState,
    pub automation_id: String,
}

impl Checkbox {
    fn target_box_bg(&self, state: InteractionState, theme: &ThemeTokens) -> Rgba {
        let is_on = self.checked != Some(false);
        if state.disabled {
            theme.disabled_control
        } else if is_on {
            theme.control_active
        } else if state.hovered {
            theme.button_second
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
        let from = self.target_box_bg(prev_state, theme);
        let to = self.target_box_bg(self.state, theme);
        if from != to {
            motion.trigger_hover_color(node_id, from, to, now);
        }
        if prev_state.pressed != self.state.pressed || prev_state.disabled != self.state.disabled {
            motion.trigger_press_scale(node_id, self.state.pressed, self.state.disabled, now);
        }
    }

    /// Triggers a crisp box pop (`0.86 -> 1.0`) and progressive checkmark stroke draw-on
    /// (`120 ms` `StrongEaseOut`) when the tri-state value changes.
    pub fn animate_toggle(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        prev_checked: Option<bool>,
        theme: &ThemeTokens,
        now: Instant,
    ) {
        if self.state.disabled || !motion.animations_allowed() {
            motion.cancel_node(node_id);
            return;
        }
        if prev_checked == self.checked {
            return;
        }
        let was_on = prev_checked != Some(false);
        let is_on = self.checked != Some(false);
        let mut prev_state = self.state;
        prev_state.hovered = self.state.hovered;
        let from_bg = {
            let mut tmp = self.clone();
            tmp.checked = prev_checked;
            tmp.target_box_bg(prev_state, theme)
        };
        let to_bg = self.target_box_bg(self.state, theme);
        if from_bg != to_bg {
            motion.trigger_hover_color(node_id, from_bg, to_bg, now);
        }
        if is_on {
            motion.start_float(
                TrackKey::new(node_id, AnimatedProperty::Scale),
                0.86,
                1.0,
                DURATION_CHECKBOX,
                Easing::StrongEaseOut,
                now,
            );
            motion.start_float(
                TrackKey::new(node_id, AnimatedProperty::Progress),
                if was_on { 0.35 } else { 0.0 },
                1.0,
                Duration::from_millis(140),
                Easing::StrongEaseOut,
                now,
            );
        } else if prev_checked == Some(true) {
            motion.start_float(
                TrackKey::new(node_id, AnimatedProperty::Progress),
                1.0,
                0.0,
                DURATION_TOOLTIP_CLOSE,
                Easing::EaseOut,
                now,
            );
        }
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let rest = if self.checked != Some(false) { 1.0 } else { 0.0 };
        self.draw_inner(canvas, rect, theme, locale, None, 1.0, rest)
    }

    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        let bg_override =
            motion.current_color(TrackKey::new(node_id, AnimatedProperty::Background));
        let scale = motion.press_scale(node_id, self.state.pressed, self.state.disabled);
        let rest = if self.checked != Some(false) { 1.0 } else { 0.0 };
        let mark_progress = if self.state.disabled || !motion.animations_allowed() {
            rest
        } else {
            motion
                .current_float(TrackKey::new(node_id, AnimatedProperty::Progress))
                .unwrap_or(rest)
                .clamp(0.0, 1.0)
        };
        self.draw_inner(canvas, rect, theme, locale, bg_override, scale, mark_progress)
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
        mark_progress: f32,
    ) -> Result<(), RenderError> {
        let box_sz = SpacingTokens::CHECKBOX_SIZE;
        let box_rect = DipRect::new(rect.x, rect.center_y() - box_sz * 0.5, box_sz, box_sz);
        let bg = bg_override.unwrap_or_else(|| self.target_box_bg(self.state, theme));
        let mark_color = if self.state.disabled {
            theme.text_muted
        } else {
            theme.text_on_accent
        };
        let scaled = (scale - 1.0).abs() > 0.0005;
        if scaled {
            canvas.push_transform(anchor_scale_translate_matrix(
                box_rect.center_x(),
                box_rect.center_y(),
                scale,
                0.0,
            ));
        }
        let box_res = (|| -> Result<(), RenderError> {
            canvas.fill_rounded_rect(box_rect, RadiiTokens::CHECKBOX, bg)?;
            if mark_progress > 0.01 {
                match self.checked {
                    Some(true) => {
                        let p0 = DipPoint::new(box_rect.x + 4.5, box_rect.y + 9.5);
                        let p1 = DipPoint::new(box_rect.x + 7.8, box_rect.y + 12.8);
                        let p2 = DipPoint::new(box_rect.x + 13.5, box_rect.y + 5.5);
                        let seg1 = (mark_progress / 0.38).clamp(0.0, 1.0);
                        let end1 = DipPoint::new(
                            p0.x + (p1.x - p0.x) * seg1,
                            p0.y + (p1.y - p0.y) * seg1,
                        );
                        canvas.draw_line(p0, end1, mark_color, 1.7, false)?;
                        if mark_progress > 0.38 {
                            let seg2 = ((mark_progress - 0.38) / 0.62).clamp(0.0, 1.0);
                            let end2 = DipPoint::new(
                                p1.x + (p2.x - p1.x) * seg2,
                                p1.y + (p2.y - p1.y) * seg2,
                            );
                            canvas.draw_line(p1, end2, mark_color, 1.7, false)?;
                        }
                    }
                    None => {
                        let half = (box_sz * 0.5 - 4.5) * mark_progress;
                        let cx = box_rect.center_x();
                        canvas.draw_line(
                            DipPoint::new(cx - half, box_rect.center_y()),
                            DipPoint::new(cx + half, box_rect.center_y()),
                            mark_color,
                            1.7,
                            false,
                        )?;
                    }
                    Some(false) => {
                        let a = (mark_progress * f32::from(mark_color.a)).round().clamp(0.0, 255.0) as u8;
                        if a > 1 {
                            let fade = mark_color.with_alpha(a);
                            canvas.draw_line(
                                DipPoint::new(box_rect.x + 4.5, box_rect.y + 9.5),
                                DipPoint::new(box_rect.x + 7.8, box_rect.y + 12.8),
                                fade,
                                1.7,
                                false,
                            )?;
                            canvas.draw_line(
                                DipPoint::new(box_rect.x + 7.8, box_rect.y + 12.8),
                                DipPoint::new(box_rect.x + 13.5, box_rect.y + 5.5),
                                fade,
                                1.7,
                                false,
                            )?;
                        }
                    }
                }
            }
            Ok(())
        })();
        if scaled {
            canvas.pop_transform();
        }
        box_res?;
        let label_rect = DipRect::new(
            box_rect.right() + 8.0,
            rect.y,
            (rect.width - box_sz - 8.0).max(0.0),
            rect.height,
        );
        let fg = if self.state.disabled {
            theme.text_muted
        } else {
            theme.text_primary
        };
        let fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Normal,
            locale,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_wrap(true);
        canvas.draw_text_spec(&self.label, label_rect, fmt, fg, None)?;
        draw_focus_ring(
            canvas,
            box_rect,
            RadiiTokens::CHECKBOX,
            theme,
            self.state.effective().keyboard_focused,
        )
    }
}

/// Shared tooltip bubble (6 DIP radius, caption typography 11.5 DIP, dynamic theme).
#[derive(Debug, Clone)]
pub struct Tooltip {
    pub text: String,
    pub anchor: DipPoint,
}

/// Manages origin-aware tooltip open (`125 ms` `StrongEaseOut`), close (`90 ms` `EaseOut`),
/// and instant `0 ms` swap when jumping rapidly between adjacent tooltip targets.
#[derive(Debug, Clone, Default)]
pub struct TooltipMotionState {
    active_key: Option<u64>,
    last_visible_at: Option<Instant>,
    node_id: u64,
}

impl TooltipMotionState {
    /// Window during which hovering a different tooltip skips animation for instant scanning.
    pub const INSTANT_SWAP_WINDOW: Duration = Duration::from_millis(300);

    pub const fn new(node_id: u64) -> Self {
        Self {
            active_key: None,
            last_visible_at: None,
            node_id,
        }
    }

    /// Updates the hovered tooltip target (`Some(key)` or `None`).
    /// Adjacent transitions within `INSTANT_SWAP_WINDOW` snap directly to `1.0`.
    pub fn set_target(&mut self, motion: &mut MotionEngine, next: Option<u64>, now: Instant) {
        if self.active_key == next {
            return;
        }
        let prev = self.active_key.replace_or_clear(next);
        let key = TrackKey::new(self.node_id, AnimatedProperty::Opacity);
        if let Some(_next_id) = next {
            let instant_swap = prev.is_some()
                || self
                    .last_visible_at
                    .is_some_and(|t| now.saturating_duration_since(t) <= Self::INSTANT_SWAP_WINDOW);
            if instant_swap || !motion.animations_allowed() {
                motion.cancel_property(key);
            } else {
                motion.start_float(key, 0.0, 1.0, DURATION_TOOLTIP, Easing::StrongEaseOut, now);
            }
            self.last_visible_at = Some(now);
        } else if prev.is_some() {
            self.last_visible_at = Some(now);
            motion.start_float(
                key,
                1.0,
                0.0,
                DURATION_TOOLTIP_CLOSE,
                Easing::EaseOut,
                now,
            );
        }
    }

    pub fn active_key(&self) -> Option<u64> {
        self.active_key
    }

    pub fn progress(&self, motion: &MotionEngine) -> f32 {
        let resting = if self.active_key.is_some() { 1.0 } else { 0.0 };
        if !motion.animations_allowed() {
            return resting;
        }
        motion
            .current_float(TrackKey::new(self.node_id, AnimatedProperty::Opacity))
            .unwrap_or(resting)
            .clamp(0.0, 1.0)
    }
}

trait OptionReplaceExt<T> {
    fn replace_or_clear(&mut self, next: Option<T>) -> Option<T>;
}

impl<T> OptionReplaceExt<T> for Option<T> {
    fn replace_or_clear(&mut self, next: Option<T>) -> Option<T> {
        std::mem::replace(self, next)
    }
}

impl Tooltip {
    const PAD_X: f32 = 8.0;
    const PAD_Y: f32 = 5.0;
    const MAX_HEIGHT: f32 = 400.0;
    pub const TARGET_GAP: f32 = 6.0;
    pub const VIEWPORT_MARGIN: f32 = 12.0;

    fn text_format(locale: &str) -> TextFormatSpec<'_> {
        TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::Normal,
            locale,
        )
        .with_wrap(true)
    }

    /// Measures the rendered tooltip bubble size (`text + 16×10 DIP padding`) for `max_width`.
    pub fn measure_size(
        &self,
        canvas: &mut Canvas<'_>,
        max_width: f32,
        locale: &str,
    ) -> Result<DipSize, RenderError> {
        if self.text.is_empty() {
            return Ok(DipSize::ZERO);
        }
        let m = canvas.text_cache_mut().measure_text_spec(
            &self.text,
            Self::text_format(locale),
            max_width.max(40.0),
            Self::MAX_HEIGHT,
            None,
        )?;
        Ok(DipSize::new(
            m.width + Self::PAD_X * 2.0,
            m.height + Self::PAD_Y * 2.0,
        ))
    }

    /// Computes a tooltip origin right-aligned to `target.right()` and placed `6 DIP` above
    /// `target.y` when it stays at or below `min_top`, otherwise flipping `6 DIP` below
    /// `target.bottom()`. Clamped horizontally to `[bounds.x + 12, bounds.right() - tip_w - 12]`.
    pub fn anchor_above_or_below(
        target: DipRect,
        tip_size: DipSize,
        bounds: DipRect,
        min_top: f32,
    ) -> DipPoint {
        let min_x = bounds.x + Self::VIEWPORT_MARGIN;
        let max_x = (bounds.right() - tip_size.width - Self::VIEWPORT_MARGIN).max(min_x);
        let x = (target.right() - tip_size.width).clamp(min_x, max_x);

        let above_y = target.y - tip_size.height - Self::TARGET_GAP;
        let below_y = target.bottom() + Self::TARGET_GAP;
        let y = if above_y >= min_top {
            above_y
        } else {
            let max_y = (bounds.bottom() - tip_size.height - Self::VIEWPORT_MARGIN).max(min_top);
            below_y.min(max_y)
        };
        DipPoint::new(x, y)
    }

    /// Computes a tooltip origin right-aligned to `target.right()` and placed `6 DIP` below
    /// `target.bottom()` when it fits inside `bounds`, otherwise flipping `6 DIP` above
    /// `target.y` (clamped at `min_top`). Clamped horizontally to
    /// `[bounds.x + 12, bounds.right() - tip_w - 12]`.
    pub fn anchor_below_or_above(
        target: DipRect,
        tip_size: DipSize,
        bounds: DipRect,
        min_top: f32,
    ) -> DipPoint {
        let min_x = bounds.x + Self::VIEWPORT_MARGIN;
        let max_x = (bounds.right() - tip_size.width - Self::VIEWPORT_MARGIN).max(min_x);
        let x = (target.right() - tip_size.width).clamp(min_x, max_x);

        let below_y = target.bottom() + Self::TARGET_GAP;
        let max_y = bounds.bottom() - tip_size.height - Self::VIEWPORT_MARGIN;
        let y = if below_y <= max_y {
            below_y
        } else {
            let above_y = target.y - tip_size.height - Self::TARGET_GAP;
            above_y.max(min_top)
        };
        DipPoint::new(x, y)
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        max_width: f32,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        self.draw_animated(canvas, max_width, theme, locale, 1.0)
    }

    /// Draws the tooltip with origin-aware `scale(0.95 -> 1.0)`, `4 DIP` lift, and opacity fade.
    pub fn draw_animated(
        &self,
        canvas: &mut Canvas<'_>,
        max_width: f32,
        theme: &ThemeTokens,
        locale: &str,
        progress: f32,
    ) -> Result<(), RenderError> {
        let p = progress.clamp(0.0, 1.0);
        if self.text.is_empty() || p <= 0.005 {
            return Ok(());
        }
        let fmt = Self::text_format(locale);
        let m = canvas.text_cache_mut().measure_text_spec(
            &self.text,
            fmt,
            max_width.max(40.0),
            Self::MAX_HEIGHT,
            None,
        )?;
        let rect = DipRect::new(
            self.anchor.x,
            self.anchor.y,
            m.width + Self::PAD_X * 2.0,
            m.height + Self::PAD_Y * 2.0,
        );
        let animated = p < 0.999;
        let layered = if animated {
            let scale = TOOLTIP_ENTER_SCALE + (1.0 - TOOLTIP_ENTER_SCALE) * p;
            let offset_y = TOOLTIP_ENTER_OFFSET_Y * (1.0 - p);
            canvas.push_transform(anchor_scale_translate_matrix(
                rect.center_x(),
                rect.bottom(),
                scale,
                offset_y,
            ));
            let layer_r = DipRect::new(rect.x - 6.0, rect.y - 4.0, rect.width + 12.0, rect.height + 14.0);
            canvas.push_opacity_layer(layer_r, p)
        } else {
            false
        };
        let alpha = |c: Rgba| {
            if layered || !animated {
                c
            } else {
                c.with_alpha((f32::from(c.a) * p).round().clamp(0.0, 255.0) as u8)
            }
        };
        let res = (|| -> Result<(), RenderError> {
            let shadow_opacity = if layered { 0.7 } else { 0.7 * p };
            super::settings::DropdownPopup::draw_shadow(canvas, rect, theme, shadow_opacity)?;
            canvas.fill_rounded_rect(rect, RadiiTokens::TOOLTIP, alpha(theme.popup_bg))?;
            let tr = DipRect::new(
                rect.x + Self::PAD_X,
                rect.y + Self::PAD_Y,
                m.width + 1.0,
                m.height + 1.0,
            );
            canvas.draw_text_spec(&self.text, tr, fmt, alpha(theme.text_primary), None)
        })();
        if layered {
            canvas.pop_opacity_layer();
        }
        if animated {
            canvas.pop_transform();
        }
        res
    }
}

/// Content-driven modal dialog sizing rules (`MinWidth 380`, `MaxWidth 560`).
#[derive(Debug, Clone)]
pub struct ModalShell {
    pub title: String,
    pub body_height_dip: f32,
    pub footer: WindowFooterSurface,
}

impl ModalShell {
    pub fn compute_size(&self, desired_width_dip: f32, max_work_height_dip: f32) -> DipSize {
        let w = desired_width_dip.clamp(
            SpacingTokens::MODAL_MIN_WIDTH,
            SpacingTokens::MODAL_MAX_WIDTH,
        );
        let chrome = SpacingTokens::TITLE_BAR_HEIGHT
            + SpacingTokens::WINDOW_FOOTER_MARGIN.vertical()
            + WindowFooterSurface::desired_height();
        let h = (chrome + self.body_height_dip).min(max_work_height_dip.max(120.0));
        DipSize::new(w, h)
    }
}

/// Collapsible section that hides trailing space when collapsed while preserving inner values.
#[derive(Debug, Clone)]
pub struct CollapsibleSection {
    pub title: String,
    pub expanded: bool,
    pub body_height_dip: f32,
    pub header_height_dip: f32,
}

impl CollapsibleSection {
    pub fn total_height(&self) -> f32 {
        if self.expanded {
            self.header_height_dip + 8.0 + self.body_height_dip
        } else {
            self.header_height_dip
        }
    }

    /// Triggers smooth content reveal (`165 ms` ease-out expand, `120 ms` ease-in collapse).
    pub fn animate_expanded(
        &mut self,
        motion: &mut MotionEngine,
        node_id: u64,
        expanded: bool,
        now: Instant,
    ) {
        if self.expanded != expanded {
            self.expanded = expanded;
            motion.trigger_content_reveal(node_id, expanded, now);
        }
    }

    pub fn reveal_progress(&self, motion: &MotionEngine, node_id: u64) -> f32 {
        motion.reveal_progress(node_id, self.expanded)
    }

    pub fn animated_total_height(&self, motion: &MotionEngine, node_id: u64) -> f32 {
        let p = self.reveal_progress(motion, node_id);
        self.header_height_dip + (8.0 + self.body_height_dip) * p
    }

    pub fn is_content_visible(&self, motion: &MotionEngine, node_id: u64) -> bool {
        self.expanded || self.reveal_progress(motion, node_id) > 0.001
    }

    pub fn body_clip_rect(
        &self,
        section_rect: DipRect,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Option<DipRect> {
        let p = self.reveal_progress(motion, node_id);
        if p <= 0.001 {
            return None;
        }
        let body_y = section_rect.y + self.header_height_dip + 8.0;
        let body_h = (self.body_height_dip * p).max(0.0);
        Some(DipRect::new(
            section_rect.x,
            body_y,
            section_rect.width,
            body_h,
        ))
    }

    /// Returns the smooth chevron rotation angle in degrees (`0.0°` collapsed -> `90.0°` expanded)
    /// for a right-pointing chevron (`Lucide.ChevronRight`).
    pub fn chevron_angle_deg(&self, motion: &MotionEngine, node_id: u64) -> f32 {
        motion.chevron_angle_deg(node_id, self.expanded, 0.0, 90.0)
    }

    /// Returns the smooth chevron rotation angle over a caller-specified range
    /// (e.g. `-90.0° -> 0.0°` for `Lucide.ChevronDown`).
    pub fn chevron_angle_range_deg(
        &self,
        motion: &MotionEngine,
        node_id: u64,
        collapsed_deg: f32,
        expanded_deg: f32,
    ) -> f32 {
        motion.chevron_angle_deg(node_id, self.expanded, collapsed_deg, expanded_deg)
    }

    /// Draws `Lucide.ChevronRight` rotated smoothly between `0°` (collapsed) and `90°` (expanded)
    /// for an explicit animation progress in `0.0..=1.0`. Shared across every collapsible section.
    pub fn draw_chevron_for_progress(
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        color: Rgba,
        progress: f32,
    ) -> Result<(), RenderError> {
        let p = progress.clamp(0.0, 1.0);
        let angle = p * 90.0;
        if p <= 0.001 {
            return ThemedIcon::stroke("Lucide.ChevronRight").draw(canvas, rect, color);
        }
        if p >= 0.999 {
            return ThemedIcon::stroke("Lucide.ChevronDown").draw(canvas, rect, color);
        }
        canvas.push_transform(anchor_rotation_matrix(
            rect.center_x(),
            rect.center_y(),
            angle,
        ));
        let res = ThemedIcon::stroke("Lucide.ChevronRight").draw(canvas, rect, color);
        canvas.pop_transform();
        res
    }

    /// Draws `Lucide.ChevronRight` rotated smoothly between `0°` (collapsed) and `90°` (expanded).
    pub fn draw_chevron(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        color: Rgba,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        let p = self.reveal_progress(motion, node_id);
        Self::draw_chevron_for_progress(canvas, rect, color, p)
    }

    /// Subtle upward-to-rest vertical slide paired with reveal clipping (`-4.0 -> 0.0 DIP`).
    pub const fn slide_offset_y_for_progress(progress: f32) -> f32 {
        let p = progress.clamp(0.0, 1.0);
        -4.0 * (1.0 - p)
    }

    /// Opacity curve paired with reveal clipping (zero offscreen layer when settled).
    pub fn content_opacity_for_progress(progress: f32) -> f32 {
        let p = progress.clamp(0.0, 1.0);
        if p >= 0.999 {
            1.0
        } else {
            Easing::EaseOut.apply(p)
        }
    }

    /// Pushes clip + subtle slide + opacity layer while a collapsible body is mid-transition.
    /// Pair with `pop_body_transition`.
    pub fn push_body_transition(
        canvas: &mut Canvas<'_>,
        clip_rect: DipRect,
        progress: f32,
    ) -> (bool, bool) {
        canvas.push_clip(clip_rect);
        let p = progress.clamp(0.0, 1.0);
        if p >= 0.999 {
            return (false, false);
        }
        let offset_y = Self::slide_offset_y_for_progress(p);
        let transformed = offset_y.abs() > 0.05;
        if transformed {
            canvas.push_transform(anchor_scale_translate_matrix(0.0, 0.0, 1.0, offset_y));
        }
        let layered = canvas.push_opacity_layer(clip_rect, Self::content_opacity_for_progress(p));
        (transformed, layered)
    }

    /// Balances `push_body_transition`.
    pub fn pop_body_transition(canvas: &mut Canvas<'_>, state: (bool, bool)) {
        if state.1 {
            canvas.pop_opacity_layer();
        }
        if state.0 {
            canvas.pop_transform();
        }
        canvas.pop_clip();
    }
}

/// Scrollbar geometry for `ScrollView` (4 DIP thumb inside quiet 8 DIP track).
#[derive(Debug, Clone, Copy, Default)]
pub struct ScrollViewState {
    pub scroll_y: f32,
    pub viewport_height: f32,
    pub content_height: f32,
}

impl ScrollViewState {
    pub fn max_scroll(&self) -> f32 {
        (self.content_height - self.viewport_height).max(0.0)
    }

    pub fn scroll_by(&mut self, delta_y: f32) {
        self.scroll_y = (self.scroll_y + delta_y).clamp(0.0, self.max_scroll());
    }

    pub fn thumb_rect(&self, track_rect: DipRect) -> Option<DipRect> {
        let max = self.max_scroll();
        if max <= 0.5 || self.content_height <= 0.0 {
            return None;
        }
        let ratio = (self.viewport_height / self.content_height).clamp(0.08, 1.0);
        let thumb_h = (track_rect.height * ratio).max(24.0);
        let travel = (track_rect.height - thumb_h).max(0.0);
        let y = track_rect.y + travel * (self.scroll_y / max);
        Some(DipRect::new(track_rect.center_x() - 2.5, y, 5.0, thumb_h))
    }

    pub fn scroll_to_pointer_y(&mut self, track_rect: DipRect, pointer_y: f32) -> bool {
        let max = self.max_scroll();
        if max <= 0.5 || track_rect.height <= 0.0 {
            return false;
        }
        let thumb_h = self
            .thumb_rect(track_rect)
            .map(|r| r.height)
            .unwrap_or(24.0);
        let travel = (track_rect.height - thumb_h).max(1.0);
        let frac = ((pointer_y - track_rect.y - thumb_h * 0.5) / travel).clamp(0.0, 1.0);
        let next = frac * max;
        if (next - self.scroll_y).abs() > 0.1 {
            self.scroll_y = next;
            true
        } else {
            false
        }
    }

    /// Animates scrollbar thumb width/color expansion from an explicit hover/drag flag.
    pub fn sync_scrollbar_expand(
        motion: &mut MotionEngine,
        node_id: u64,
        active: bool,
        now: Instant,
    ) {
        let was_active = motion.update_scrollbar_active(node_id, active);
        let target = if active { 1.0 } else { 0.0 };
        let key = TrackKey::new(node_id, AnimatedProperty::Progress);
        let cur = motion
            .current_float(key)
            .unwrap_or(if was_active { 1.0 } else { 0.0 });
        if (cur - target).abs() > 0.0005 {
            motion.start_float(key, cur, target, DURATION_HOVER, Easing::StrongEaseOut, now);
        }
    }

    pub fn sync_scrollbar_motion(
        &self,
        motion: &mut MotionEngine,
        node_id: u64,
        dragging: bool,
        hovered: bool,
        now: Instant,
    ) {
        Self::sync_scrollbar_expand(motion, node_id, dragging || hovered, now);
    }

    pub fn draw_scrollbar(
        &self,
        canvas: &mut Canvas<'_>,
        track_rect: DipRect,
        theme: &ThemeTokens,
        dragging: bool,
        hovered: bool,
    ) -> Result<(), RenderError> {
        let expand = if dragging || hovered { 1.0 } else { 0.0 };
        self.draw_scrollbar_with_expand(canvas, track_rect, theme, dragging, expand)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_scrollbar_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        track_rect: DipRect,
        theme: &ThemeTokens,
        dragging: bool,
        hovered: bool,
        motion: &MotionEngine,
        node_id: u64,
    ) -> Result<(), RenderError> {
        let resting = if dragging || hovered { 1.0 } else { 0.0 };
        let expand = if motion.animations_allowed() {
            motion
                .current_float(TrackKey::new(node_id, AnimatedProperty::Progress))
                .unwrap_or(resting)
                .clamp(0.0, 1.0)
        } else {
            resting
        };
        self.draw_scrollbar_with_expand(canvas, track_rect, theme, dragging, expand)
    }

    /// Draws the scrollbar thumb using an explicit animated expansion factor in `0.0..=1.0`.
    pub fn draw_scrollbar_with_expand(
        &self,
        canvas: &mut Canvas<'_>,
        track_rect: DipRect,
        theme: &ThemeTokens,
        dragging: bool,
        expand: f32,
    ) -> Result<(), RenderError> {
        let expand = expand.clamp(0.0, 1.0);
        let Some(thumb) = self.thumb_rect(track_rect) else {
            return Ok(());
        };
        let rail_alpha = (96.0 + 52.0 * expand).round().clamp(0.0, 255.0) as u8;
        let rail = DipRect::new(
            track_rect.center_x() - 2.5,
            track_rect.y,
            5.0,
            track_rect.height,
        );
        canvas.fill_rounded_rect(
            rail,
            RadiiTokens::SCROLLBAR_THUMB,
            theme.control_track.with_alpha(rail_alpha),
        )?;
        let width = 5.0 + 1.5 * expand;
        let draw_thumb = DipRect::new(
            track_rect.center_x() - width * 0.5,
            thumb.y,
            width,
            thumb.height,
        );
        let color = if dragging {
            theme.accent
        } else {
            Rgba::lerp_transition(theme.text_muted.with_alpha(200), theme.text_secondary, expand)
        };
        canvas.fill_rounded_rect(draw_thumb, RadiiTokens::SCROLLBAR_THUMB, color)
    }
}

/// Stateful motion helper for smooth `220 ms` `StrongEaseOut` `BatteryMeter` glides.
#[derive(Debug, Clone, Copy)]
pub struct BatteryMeterState {
    node_id: u64,
    last_percent: Option<f32>,
    last_color: Option<Rgba>,
}

impl BatteryMeterState {
    pub const fn new(node_id: u64) -> Self {
        Self {
            node_id,
            last_percent: None,
            last_color: None,
        }
    }

    /// Snaps on first sighting or `None`; otherwise glides smoothly over `220 ms` `StrongEaseOut`.
    pub fn sync(
        &mut self,
        motion: &mut MotionEngine,
        percent: Option<f32>,
        fill_color: Rgba,
        now: Instant,
    ) {
        let pct_key = TrackKey::new(self.node_id, AnimatedProperty::Progress);
        let col_key = TrackKey::new(self.node_id, AnimatedProperty::Background);
        let clamped = percent.map(|p| p.clamp(0.0, 100.0));
        match (self.last_percent, clamped) {
            (Some(prev), Some(next)) if (next - prev).abs() > 0.05 && motion.animations_allowed() => {
                motion.start_float(pct_key, prev, next, DURATION_METER, Easing::StrongEaseOut, now);
            }
            (_, None) | (None, _) => {
                motion.cancel_property(pct_key);
            }
            _ => {}
        }
        if let Some(prev_c) = self.last_color
            && prev_c != fill_color
            && clamped.is_some()
            && motion.animations_allowed()
        {
            motion.start_color(col_key, prev_c, fill_color, DURATION_METER, Easing::EaseOut, now);
        } else if clamped.is_none() || self.last_color.is_none() {
            motion.cancel_property(col_key);
        }
        self.last_percent = clamped;
        self.last_color = Some(fill_color);
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        percent: Option<f32>,
        fill_color: Rgba,
        theme: &ThemeTokens,
        motion: &MotionEngine,
    ) -> Result<(), RenderError> {
        let shown_pct = percent.map(|p| {
            motion
                .current_float(TrackKey::new(self.node_id, AnimatedProperty::Progress))
                .unwrap_or(p)
                .clamp(0.0, 100.0)
        });
        let shown_color = motion
            .current_color(TrackKey::new(self.node_id, AnimatedProperty::Background))
            .unwrap_or(fill_color);
        BatteryMeter::draw(canvas, rect, shown_pct, shown_color, theme)
    }

    /// Updates only the fill percentage (`220 ms` `StrongEaseOut`), leaving color dynamic to theme.
    pub fn sync_percent(
        &mut self,
        motion: &mut MotionEngine,
        percent: Option<f32>,
        now: Instant,
    ) {
        let pct_key = TrackKey::new(self.node_id, AnimatedProperty::Progress);
        let clamped = percent.map(|p| p.clamp(0.0, 100.0));
        match (self.last_percent, clamped) {
            (Some(prev), Some(next))
                if (next - prev).abs() > 0.05 && motion.animations_allowed() =>
            {
                motion.start_float(pct_key, prev, next, DURATION_METER, Easing::StrongEaseOut, now);
            }
            (_, None) | (None, _) => {
                motion.cancel_property(pct_key);
            }
            _ => {}
        }
        self.last_percent = clamped;
    }

    pub fn clear(&mut self, motion: &mut MotionEngine) {
        self.last_percent = None;
        self.last_color = None;
        motion.cancel_node(self.node_id);
    }
}

/// Read-only 5 DIP battery meter sharing slider track/fill tokens.
#[derive(Debug, Clone, Copy)]
pub struct BatteryMeter;

impl BatteryMeter {
    pub fn draw(
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        percent: Option<f32>,
        fill_color: Rgba,
        theme: &ThemeTokens,
    ) -> Result<(), RenderError> {
        let track = DipRect::new(
            rect.x,
            rect.center_y() - SpacingTokens::SLIDER_RAIL_HEIGHT * 0.5,
            rect.width,
            SpacingTokens::SLIDER_RAIL_HEIGHT,
        );
        canvas.fill_rounded_rect(track, RadiiTokens::SLIDER_RAIL, theme.control_track)?;
        if let Some(pct) = percent {
            let frac = (pct / 100.0).clamp(0.0, 1.0);
            if frac > 0.0 {
                let fill = DipRect::new(track.x, track.y, track.width * frac, track.height);
                canvas.fill_rounded_rect(fill, RadiiTokens::SLIDER_RAIL, fill_color)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_and_collapsible_motion_settle_idle_and_respect_disabled_and_reduced_motion() {
        let mut motion = MotionEngine::new(true);
        let theme = ThemeTokens::default();
        let t0 = Instant::now();

        let mut btn = Button::primary("Save");
        let idle = InteractionState::default();
        btn.state = InteractionState {
            hovered: true,
            pressed: true,
            disabled: false,
            keyboard_focused: false,
        };
        btn.animate_interaction(&mut motion, 50, idle, &theme, t0);
        let _ = motion.tick(t0 + std::time::Duration::from_millis(40));
        let scale = motion.press_scale(50, true, false);
        assert!(scale > crate::motion::PRESS_SCALE && scale < 1.0);
        let _ = motion.tick(t0 + crate::motion::DURATION_PRESS);
        assert!((motion.press_scale(50, true, false) - crate::motion::PRESS_SCALE).abs() < 0.0005);
        let _ = motion.tick(t0 + crate::motion::DURATION_HOVER);
        assert!(motion.is_idle());

        let mut disabled_btn = btn.clone();
        disabled_btn.state.disabled = true;
        disabled_btn.animate_interaction(&mut motion, 51, idle, &theme, t0);
        assert_eq!(motion.press_scale(51, true, true), 1.0);
        assert!(motion.is_idle());

        let mut sec = CollapsibleSection {
            title: "CPU".into(),
            expanded: false,
            body_height_dip: 100.0,
            header_height_dip: 32.0,
        };
        sec.animate_expanded(&mut motion, 52, true, t0);
        let _ = motion.tick(t0 + std::time::Duration::from_millis(80));
        let h_mid = sec.animated_total_height(&motion, 52);
        assert!(h_mid > 32.0 && h_mid < 140.0);
        assert!(sec.is_content_visible(&motion, 52));
        let _ = motion.tick(t0 + crate::motion::DURATION_CONTENT);
        assert_eq!(sec.animated_total_height(&motion, 52), sec.total_height());
        assert!(motion.is_idle());

        // Collapse takes 120ms ease-in and hides content once complete.
        let tc = t0 + std::time::Duration::from_millis(200);
        sec.animate_expanded(&mut motion, 52, false, tc);
        assert!(sec.is_content_visible(&motion, 52));
        let _ = motion.tick(tc + crate::motion::DURATION_WINDOW_EXIT);
        assert!(!sec.is_content_visible(&motion, 52));
        assert!(motion.is_idle());

        // Reduced motion snaps immediately.
        motion.set_animations_allowed(false);
        sec.animate_expanded(&mut motion, 52, true, tc);
        assert_eq!(sec.reveal_progress(&motion, 52), 1.0);
        assert_eq!(sec.chevron_angle_deg(&motion, 52), 90.0);
        assert!(motion.is_idle());
    }

    #[test]
    fn collapsible_section_rotates_chevron_smoothly_and_disabled_interaction_is_sanitized() {
        let mut motion = MotionEngine::new(true);
        let t0 = Instant::now();
        let mut sec = CollapsibleSection {
            title: "Fans".into(),
            expanded: false,
            body_height_dip: 120.0,
            header_height_dip: 30.0,
        };
        assert_eq!(sec.chevron_angle_deg(&motion, 70), 0.0);
        assert_eq!(sec.chevron_angle_range_deg(&motion, 70, -90.0, 0.0), -90.0);
        assert!(sec.body_clip_rect(DipRect::new(0.0, 0.0, 400.0, 158.0), &motion, 70).is_none());

        sec.animate_expanded(&mut motion, 70, true, t0);
        let _ = motion.tick(t0 + std::time::Duration::from_millis(82));
        let mid_deg = sec.chevron_angle_deg(&motion, 70);
        assert!(mid_deg > 45.0 && mid_deg < 90.0, "expected ease-out mid angle, got {mid_deg}");
        let mid_neg = sec.chevron_angle_range_deg(&motion, 70, -90.0, 0.0);
        assert!(mid_neg > -45.0 && mid_neg < 0.0, "expected -90..0 mid angle, got {mid_neg}");
        let clip = sec
            .body_clip_rect(DipRect::new(0.0, 0.0, 400.0, 158.0), &motion, 70)
            .expect("body clip visible mid-expand");
        assert!(clip.height > 60.0 && clip.height < 120.0);

        let _ = motion.tick(t0 + crate::motion::DURATION_REVEAL_EXPAND);
        assert_eq!(sec.chevron_angle_deg(&motion, 70), 90.0);
        assert_eq!(sec.chevron_angle_range_deg(&motion, 70, -90.0, 0.0), 0.0);
        assert!(motion.is_idle());
        assert_eq!(motion.next_deadline(t0 + crate::motion::DURATION_REVEAL_EXPAND), None);

        // Disabled InteractionState strips hover/press/focus and rejects close hit.
        let st = InteractionState {
            hovered: true,
            pressed: true,
            disabled: true,
            keyboard_focused: true,
        };
        assert!(!st.is_interactive());
        assert_eq!(
            st.effective(),
            InteractionState {
                hovered: false,
                pressed: false,
                disabled: true,
                keyboard_focused: false,
            }
        );
        let mut tb = WindowTitleBar::default();
        tb.close_state.disabled = true;
        let bar = DipRect::new(0.0, 0.0, 400.0, 32.0);
        let cr = tb.close_button_rect(bar);
        assert!(!tb.hit_test_close(bar, DipPoint::new(cr.center_x(), cr.center_y())));
    }

    #[test]
    fn battery_meter_checkbox_tooltip_scrollbar_and_collapsible_slide_animations() {
        let mut motion = MotionEngine::new(true);
        let theme = ThemeTokens::default();
        let t0 = Instant::now();

        // BatteryMeterState snaps on first sighting, glides over 220ms, snaps on None.
        let mut meter = BatteryMeterState::new(800);
        meter.sync_percent(&mut motion, Some(50.0), t0);
        assert!(motion.is_idle());
        meter.sync_percent(&mut motion, Some(80.0), t0);
        assert!(motion.has_active_for_node(800));
        let _ = motion.tick(t0 + Duration::from_millis(110));
        let mid_pct = motion
            .current_float(TrackKey::new(800, AnimatedProperty::Progress))
            .unwrap();
        assert!(mid_pct > 65.0 && mid_pct < 80.0);
        let _ = motion.tick(t0 + DURATION_METER);
        assert!(motion.is_idle());
        meter.sync_percent(&mut motion, None, t0 + DURATION_METER);
        assert!(motion.is_idle());

        // Checkbox toggle pops box and animates checkmark stroke draw-on.
        let cb = Checkbox {
            label: "Game".into(),
            checked: Some(true),
            state: InteractionState::default(),
            automation_id: "Cb".into(),
        };
        cb.animate_toggle(&mut motion, 801, Some(false), &theme, t0);
        assert!(motion.has_active_for_node(801));
        let _ = motion.tick(t0 + Duration::from_millis(60));
        let p_mid = motion
            .current_float(TrackKey::new(801, AnimatedProperty::Progress))
            .unwrap();
        assert!(p_mid > 0.3 && p_mid < 1.0);
        let _ = motion.tick(t0 + Duration::from_millis(140));
        assert!(motion.is_idle());

        // TooltipMotionState fades in (125ms), fades out (90ms), and swaps instantaneously within 300ms.
        let mut tip = TooltipMotionState::new(802);
        tip.set_target(&mut motion, Some(1), t0);
        assert!(tip.progress(&motion) < 0.01);
        let _ = motion.tick(t0 + Duration::from_millis(60));
        let tp_mid = tip.progress(&motion);
        assert!(tp_mid > 0.4 && tp_mid < 1.0);
        let _ = motion.tick(t0 + DURATION_TOOLTIP);
        assert_eq!(tip.progress(&motion), 1.0);
        // Adjacent switch stays instant.
        let t_swap = t0 + DURATION_TOOLTIP + Duration::from_millis(10);
        tip.set_target(&mut motion, Some(2), t_swap);
        assert_eq!(tip.progress(&motion), 1.0);
        assert!(motion.is_idle());
        tip.set_target(&mut motion, None, t_swap + Duration::from_millis(10));
        let _ = motion.tick(t_swap + Duration::from_millis(10) + DURATION_TOOLTIP_CLOSE);
        assert_eq!(tip.progress(&motion), 0.0);
        assert!(motion.is_idle());

        // Scrollbar hover expand animates and settles cleanly.
        let sc = ScrollViewState {
            scroll_y: 0.0,
            viewport_height: 100.0,
            content_height: 300.0,
        };
        sc.sync_scrollbar_motion(&mut motion, 803, false, true, t0);
        assert!(motion.has_active_for_node(803));
        let _ = motion.tick(t0 + DURATION_HOVER);
        assert!(motion.is_idle());
        // Collapse after settling expanded must still animate from 1.0 -> 0.0.
        sc.sync_scrollbar_motion(&mut motion, 803, false, false, t0 + DURATION_HOVER);
        assert!(motion.has_active_for_node(803));
        let _ = motion.tick(t0 + DURATION_HOVER * 2);
        assert!(motion.is_idle());

        // Collapsible slide offset settles at 0.0 and opacity reaches 1.0.
        assert_eq!(CollapsibleSection::slide_offset_y_for_progress(0.0), -4.0);
        assert_eq!(CollapsibleSection::slide_offset_y_for_progress(1.0), 0.0);
        assert_eq!(CollapsibleSection::content_opacity_for_progress(1.0), 1.0);

        // Reduced motion disables tooltip/meter tracks immediately.
        motion.set_animations_allowed(false);
        meter.sync_percent(&mut motion, Some(10.0), t0);
        meter.sync_percent(&mut motion, Some(90.0), t0);
        tip.set_target(&mut motion, Some(3), t0 + Duration::from_secs(5));
        assert!(motion.is_idle());
    }

    #[test]
    fn tooltip_anchor_helpers_align_right_flip_and_clamp() {
        let bounds = DipRect::new(0.0, 0.0, 460.0, 400.0);
        let tip = DipSize::new(200.0, 42.0);
        let min_top = SpacingTokens::TITLE_BAR_HEIGHT + 6.0;

        // Above when room exists; right-aligned to target.right().
        let target = DipRect::new(254.0, 200.0, 16.0, 20.0);
        let pt = Tooltip::anchor_above_or_below(target, tip, bounds, min_top);
        assert_eq!(pt, DipPoint::new(70.0, 152.0));

        // Near top: flips below target.bottom() + 6.0.
        let top_target = DipRect::new(254.0, 40.0, 16.0, 20.0);
        let pt_flip_down = Tooltip::anchor_above_or_below(top_target, tip, bounds, min_top);
        assert_eq!(pt_flip_down, DipPoint::new(70.0, 66.0));

        // Below when room exists; flips above near bottom.
        let pt_below = Tooltip::anchor_below_or_above(target, tip, bounds, min_top);
        assert_eq!(pt_below, DipPoint::new(70.0, 226.0));
        let bot_target = DipRect::new(254.0, 350.0, 16.0, 20.0);
        let pt_flip_up = Tooltip::anchor_below_or_above(bot_target, tip, bounds, min_top);
        assert_eq!(pt_flip_up, DipPoint::new(70.0, 302.0));

        // Clamps horizontally inside [12.0, bounds.right() - tip.width - 12.0].
        let left_target = DipRect::new(20.0, 200.0, 16.0, 20.0);
        assert_eq!(
            Tooltip::anchor_below_or_above(left_target, tip, bounds, min_top).x,
            12.0
        );
        let right_target = DipRect::new(500.0, 200.0, 16.0, 20.0);
        assert_eq!(
            Tooltip::anchor_below_or_above(right_target, tip, bounds, min_top).x,
            bounds.width - tip.width - 12.0
        );
    }

    #[test]
    fn subtle_danger_animates_overlay_without_crossing_idle_or_using_pink() {
        let mut motion = MotionEngine::new(true);
        let theme = ThemeTokens::default();
        let t0 = Instant::now();

        // Danger pressed must be deeper (lower luminance) than hover danger, never salmon pink.
        assert_ne!(theme.danger, theme.danger_pressed);
        assert!(theme.danger_pressed.r < theme.danger.r);
        assert!(theme.danger_pressed.g <= theme.danger.g + 4);

        let mut btn = Button::subtle_danger("Quit");
        let idle = InteractionState::default();
        let hover = InteractionState {
            hovered: true,
            ..Default::default()
        };
        let press = InteractionState {
            hovered: true,
            pressed: true,
            ..Default::default()
        };

        // Hover starts an Opacity overlay track (0 -> 1) and NO muddy RGB Background track.
        btn.state = hover;
        btn.animate_interaction(&mut motion, 77, idle, &theme, t0);
        assert!(
            motion
                .current_color(TrackKey::new(77, AnimatedProperty::Background))
                .is_none()
        );
        let _ = motion.tick(t0 + std::time::Duration::from_millis(40));
        let mid_hover_ov = motion
            .current_float(TrackKey::new(77, AnimatedProperty::Opacity))
            .expect("hover overlay mid");
        assert!(mid_hover_ov > 0.0 && mid_hover_ov < 1.0, "mid_hover_ov={mid_hover_ov}");
        let _ = motion.tick(t0 + crate::motion::DURATION_HOVER);
        assert!(motion.is_idle());
        assert!(
            motion
                .current_float(TrackKey::new(77, AnimatedProperty::Opacity))
                .is_none()
        );

        // Transitioning hover -> press stays >= 1.0 (never drops back through idle gray 0.0).
        let t1 = t0 + std::time::Duration::from_millis(200);
        btn.state = press;
        btn.animate_interaction(&mut motion, 77, hover, &theme, t1);
        let _ = motion.tick(t1 + std::time::Duration::from_millis(30));
        let mid_ov = motion
            .current_float(TrackKey::new(77, AnimatedProperty::Opacity))
            .expect("press overlay mid");
        assert!(mid_ov > 1.0 && mid_ov <= 2.0, "mid_ov={mid_ov}");
        let _ = motion.tick(t1 + crate::motion::DURATION_PRESS);
        assert!(motion.is_idle());
    }
}
