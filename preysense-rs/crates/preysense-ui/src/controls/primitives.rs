//! Shared `DESIGN.md` visual primitives: `WindowTitleBar`, `Card`,
//! `WindowFooterSurface`, buttons (`Primary`, `Standard`, `SubtleDanger`,
//! `DashboardNavigation`, `Icon`), `Checkbox`, `Tooltip`, `Modal`,
//! `CollapsibleSection`, `ScrollView`, `ThemedIcon`, and `BatteryMeter`.

use core::fmt::Write as _;

use crate::controls::StackText;
use crate::dpi::{DipPoint, DipRect, DipSize};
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
        self.close_button_rect(bar_rect).contains(pt)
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
        let (bg, fg) = if self.close_state.pressed {
            (theme.danger_pressed, Rgba::WHITE)
        } else if self.close_state.hovered {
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
            close_rect,
            0.0,
            theme,
            self.close_state.keyboard_focused,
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

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let (bg, fg) = if self.state.disabled {
            (theme.disabled_control, theme.text_muted)
        } else {
            match self.variant {
                ButtonVariant::Primary => (theme.accent, theme.text_on_accent),
                ButtonVariant::SubtleDanger => {
                    if self.state.pressed {
                        (theme.danger_pressed, Rgba::WHITE)
                    } else if self.state.hovered {
                        (theme.danger, Rgba::WHITE)
                    } else {
                        (theme.button_main, theme.text_primary)
                    }
                }
                ButtonVariant::Standard
                | ButtonVariant::DashboardNavigation
                | ButtonVariant::IconOnly => {
                    if self.state.pressed {
                        (theme.button_second, theme.text_primary)
                    } else if self.state.hovered {
                        (theme.button_hover, theme.text_primary)
                    } else {
                        (theme.button_main, theme.text_primary)
                    }
                }
            }
        };

        canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
        if self.variant == ButtonVariant::Primary && !self.state.disabled {
            if self.state.pressed {
                canvas.fill_rounded_rect(
                    rect,
                    RadiiTokens::CONTROL,
                    Rgba::from_rgba(0, 0, 0, 0x24),
                )?;
            } else if self.state.hovered {
                canvas.fill_rounded_rect(
                    rect,
                    RadiiTokens::CONTROL,
                    Rgba::from_rgba(255, 255, 255, 0x18),
                )?;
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
                let ir = DipRect::new(start_x, rect.center_y() - icon_sz * 0.5, icon_sz, icon_sz);
                ThemedIcon::stroke(icon_key).draw(canvas, ir, fg)?;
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
            self.state.keyboard_focused,
        )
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
    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let box_sz = SpacingTokens::CHECKBOX_SIZE;
        let box_rect = DipRect::new(rect.x, rect.center_y() - box_sz * 0.5, box_sz, box_sz);
        let is_on = self.checked != Some(false);
        let bg = if self.state.disabled {
            theme.disabled_control
        } else if is_on {
            theme.control_active
        } else if self.state.hovered {
            theme.button_second
        } else {
            theme.button_main
        };
        let mark_color = if self.state.disabled {
            theme.text_muted
        } else {
            theme.text_on_accent
        };
        canvas.fill_rounded_rect(box_rect, RadiiTokens::CHECKBOX, bg)?;
        match self.checked {
            Some(true) => {
                canvas.draw_line(
                    DipPoint::new(box_rect.x + 4.5, box_rect.y + 9.5),
                    DipPoint::new(box_rect.x + 7.8, box_rect.y + 12.8),
                    mark_color,
                    1.7,
                    false,
                )?;
                canvas.draw_line(
                    DipPoint::new(box_rect.x + 7.8, box_rect.y + 12.8),
                    DipPoint::new(box_rect.x + 13.5, box_rect.y + 5.5),
                    mark_color,
                    1.7,
                    false,
                )?;
            }
            None => {
                canvas.draw_line(
                    DipPoint::new(box_rect.x + 4.5, box_rect.center_y()),
                    DipPoint::new(box_rect.right() - 4.5, box_rect.center_y()),
                    mark_color,
                    1.7,
                    false,
                )?;
            }
            Some(false) => {}
        }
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
            self.state.keyboard_focused,
        )
    }
}

/// Shared tooltip bubble (6 DIP radius, caption typography 11.5 DIP, dynamic theme).
#[derive(Debug, Clone)]
pub struct Tooltip {
    pub text: String,
    pub anchor: DipPoint,
}

impl Tooltip {
    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        max_width: f32,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        if self.text.is_empty() {
            return Ok(());
        }
        let fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::Normal,
            locale,
        )
        .with_wrap(true);
        let m = canvas.text_cache_mut().measure_text_spec(
            &self.text,
            fmt,
            max_width.max(40.0),
            400.0,
            None,
        )?;
        let rect = DipRect::new(
            self.anchor.x,
            self.anchor.y,
            m.width + 16.0,
            m.height + 10.0,
        );
        canvas.fill_rounded_rect(rect, RadiiTokens::TOOLTIP, theme.popup_bg)?;
        canvas.stroke_rounded_rect(rect, RadiiTokens::TOOLTIP, theme.popup_border, 1.0)?;
        let tr = DipRect::new(rect.x + 8.0, rect.y + 5.0, m.width + 1.0, m.height + 1.0);
        canvas.draw_text_spec(&self.text, tr, fmt, theme.text_primary, None)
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
            + WindowFooterSurface::desired_height()
            + 8.0;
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

    pub fn draw_scrollbar(
        &self,
        canvas: &mut Canvas<'_>,
        track_rect: DipRect,
        theme: &ThemeTokens,
        dragging: bool,
        hovered: bool,
    ) -> Result<(), RenderError> {
        let Some(thumb) = self.thumb_rect(track_rect) else {
            return Ok(());
        };
        let rail = DipRect::new(
            track_rect.center_x() - 2.5,
            track_rect.y,
            5.0,
            track_rect.height,
        );
        canvas.fill_rounded_rect(
            rail,
            RadiiTokens::SCROLLBAR_THUMB,
            theme.control_track.with_alpha(96),
        )?;
        let draw_thumb = if dragging || hovered {
            DipRect::new(track_rect.center_x() - 3.0, thumb.y, 6.0, thumb.height)
        } else {
            thumb
        };
        let color = if dragging {
            theme.accent
        } else if hovered {
            theme.text_secondary
        } else {
            theme.text_muted.with_alpha(200)
        };
        canvas.fill_rounded_rect(draw_thumb, RadiiTokens::SCROLLBAR_THUMB, color)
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
