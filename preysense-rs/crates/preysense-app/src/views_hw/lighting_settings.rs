//! `LightingSettings.Window` — Power Mode colors & backlight idle timeout
//! (width 500, `ShowInTaskbar = false`, child dialog, no footer Close button).

use std::time::Instant;

use preysense_contracts::PowerMode;
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, ColorSwatch, ColorSwatchPicker, ColorWheel, SettingSliderRow, TextBox,
    WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{Canvas, RenderError};
use preysense_ui::theme::{RadiiTokens, Rgba, SpacingTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};
use preysense_ui::window::MouseButton;

use crate::automation_ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, draw_localized_title_bar, draw_separator,
    finish_uia_root, power_mode_from_index, power_mode_label, push_close_button_uia, push_uia_node,
    standard_content_rect,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsDrag {
    ColorWheel,
    TimeoutSlider,
}

#[derive(Debug, Clone, Copy)]
struct LightingSettingsLayout {
    swatches_rect: DipRect,
    wheel_rect: DipRect,
    hex_rect: DipRect,
    reset_rect: DipRect,
    timeout_header: DipRect,
    timeout_track: DipRect,
    sep_y: f32,
}

fn compute_layout(bounds: DipRect) -> (DipRect, DipRect, LightingSettingsLayout) {
    let pad = SpacingTokens::CARD_PADDING;
    let bar = DipRect::new(
        bounds.x,
        bounds.y,
        bounds.width,
        SpacingTokens::TITLE_BAR_HEIGHT,
    );
    let card_h = (bounds.bottom() - bar.bottom() - SpacingTokens::WINDOW_CONTENT_MARGIN.vertical())
        .max(240.0);
    let card = standard_content_rect(
        bounds,
        bar.bottom() + SpacingTokens::WINDOW_CONTENT_MARGIN.top,
        card_h,
    );
    let rw = card.width - pad * 2.0;
    let swatches_rect = DipRect::new(card.x + pad, card.y + pad, rw, 54.0);
    let wheel_rect = DipRect::new(card.center_x() - 70.0, card.y + pad + 64.0, 140.0, 140.0);
    let hex_rect = DipRect::new(
        card.center_x() - 44.0,
        wheel_rect.bottom() + 10.0,
        88.0,
        30.0,
    );
    let reset_rect = DipRect::new(
        card.center_x() - 90.0,
        wheel_rect.bottom() + 50.0,
        180.0,
        SpacingTokens::STANDARD_ACTION_HEIGHT,
    );
    let sep_y = wheel_rect.bottom() + 94.0;
    let timeout_header = DipRect::new(card.x + pad, sep_y + 10.0, rw, 22.0);
    let timeout_track = DipRect::new(card.x + pad, sep_y + 32.0, rw, 30.0);
    (
        bar,
        card,
        LightingSettingsLayout {
            swatches_rect,
            wheel_rect,
            hex_rect,
            reset_rect,
            timeout_header,
            timeout_track,
            sep_y,
        },
    )
}

fn swatch_index_at(
    swatches_rect: DipRect,
    columns: usize,
    count: usize,
    pt: DipPoint,
) -> Option<usize> {
    if !swatches_rect.contains(pt) || count == 0 {
        return None;
    }
    let cols = columns.max(1);
    let cell_w = swatches_rect.width / cols as f32;
    let cell_h = 54.0_f32;
    let col = ((pt.x - swatches_rect.x) / cell_w).floor() as isize;
    let row = ((pt.y - swatches_rect.y) / cell_h).floor() as isize;
    if col < 0 || row < 0 || col as usize >= cols {
        return None;
    }
    let idx = row as usize * cols + col as usize;
    (idx < count).then_some(idx)
}

/// View state for `LightingSettings.Window`.
#[derive(Debug, Clone)]
pub struct LightingSettingsView {
    pub title_bar: WindowTitleBar,
    pub mode_colors: ColorSwatchPicker,
    pub color_wheel: ColorWheel,
    pub hex_input: TextBox,
    pub show_backlight_timeout: bool,
    pub timeout_slider: SettingSliderRow,
    active_drag: Option<SettingsDrag>,
    hovered_reset: bool,
    pressed_reset: bool,
    pending_actions: Vec<HwViewAction>,
}

impl Default for LightingSettingsView {
    fn default() -> Self {
        Self::new()
    }
}

impl LightingSettingsView {
    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::lighting::SETTINGS_WINDOW);

        let swatches = vec![
            ColorSwatch {
                name: String::new(),
                color: Rgba::from_rgb(0x34, 0xD3, 0x99),
            },
            ColorSwatch {
                name: String::new(),
                color: Rgba::from_rgb(0x38, 0xBD, 0xF8),
            },
            ColorSwatch {
                name: String::new(),
                color: Rgba::from_rgb(0x00, 0xAE, 0xC7),
            },
            ColorSwatch {
                name: String::new(),
                color: Rgba::from_rgb(0xF9, 0x73, 0x16),
            },
            ColorSwatch {
                name: String::new(),
                color: Rgba::from_rgb(0xEF, 0x44, 0x44),
            },
        ];
        let mut hex_input = TextBox::new("#00AEC7");
        hex_input.set_text("#00AEC7");
        hex_input.automation_id = "Lighting.TextModeHexColor".to_string();

        let mut timeout_slider = SettingSliderRow::new("", 0.0, 120.0, 30.0);
        timeout_slider.small_change = 10.0;
        timeout_slider.large_change = 30.0;
        timeout_slider.drag_snap_step = 10.0;
        timeout_slider.step_increment = 10.0;
        timeout_slider.unit = "s".to_string();
        timeout_slider.automation_id = "Lighting.SliderKbdTimeout".to_string();

        let mut view = Self {
            title_bar,
            mode_colors: ColorSwatchPicker {
                columns: 5,
                swatches,
                selected_index: 2,
                states: vec![Default::default(); 5],
            },
            color_wheel: ColorWheel::default(),
            hex_input,
            show_backlight_timeout: true,
            timeout_slider,
            active_drag: None,
            hovered_reset: false,
            pressed_reset: false,
            pending_actions: Vec::new(),
        };
        view.sync_locale(&HwViewContext::default());
        view
    }

    pub fn select_mode_swatch(&mut self, index: usize) {
        if index >= self.mode_colors.swatches.len() {
            return;
        }
        self.mode_colors.selected_index = index;
        let color = self.mode_colors.swatches[index].color;
        self.color_wheel.selected = color;
        self.color_wheel.draft = color;
        self.hex_input.set_text(color.to_rgb_hex());
    }

    pub fn commit_hex_color(&mut self, hex: &str) -> bool {
        let Some(color) = Rgba::from_hex(hex) else {
            return false;
        };
        let idx = self.mode_colors.selected_index;
        if let Some(swatch) = self.mode_colors.swatches.get_mut(idx) {
            swatch.color = color;
            self.color_wheel.selected = color;
            self.color_wheel.draft = color;
            self.hex_input.set_text(color.to_rgb_hex());
            let mode: PowerMode = power_mode_from_index(idx);
            self.pending_actions
                .push(HwViewAction::SaveLightingModeColor { mode, color });
            return true;
        }
        false
    }

    pub fn reset_mode_colors(&mut self) {
        self.pending_actions
            .push(HwViewAction::ResetLightingModeColors);
    }

    pub fn step_backlight_timeout(&mut self, delta: i32, now: Instant) -> Option<u16> {
        if !self.show_backlight_timeout {
            return None;
        }
        let next = self.timeout_slider.step_by(delta, now, true)?.round() as u16;
        self.pending_actions
            .push(HwViewAction::SetBacklightTimeoutSeconds(next));
        Some(next)
    }

    pub fn sync_locale(&mut self, ctx: &HwViewContext) {
        for (idx, swatch) in self.mode_colors.swatches.iter_mut().enumerate() {
            swatch.name = power_mode_label(power_mode_from_index(idx), ctx).to_string();
        }
        self.timeout_slider.title = ctx.tr(StringKey::Backlight_Timeout).to_string();
        self.timeout_slider.zero_value_text = Some(ctx.tr(StringKey::Off).to_string());
    }
}

impl HwViewSurface for LightingSettingsView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::LightingSettings
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Lighting_Settings).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let mut h = SpacingTokens::TITLE_BAR_HEIGHT
            + SpacingTokens::WINDOW_CONTENT_MARGIN.vertical()
            + 310.0;
        if self.show_backlight_timeout {
            h += 76.0;
        }
        h.min(ctx.max_work_height_dip())
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn on_hidden(&mut self) {
        self.active_drag = None;
        self.hovered_reset = false;
        self.pressed_reset = false;
        self.hex_input.focused = false;
        self.color_wheel.dragging = false;
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1601;
        let mut children = Vec::new();
        push_uia_node(
            store,
            root_id,
            &mut children,
            1602,
            "Lighting.TextModeHexColor",
            ctx.tr(StringKey::Color),
            UiaControlKind::Edit,
            origin_px,
            true,
            Some(self.hex_input.text().to_string()),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1603,
            "Lighting.BtnResetModeColors",
            ctx.tr(StringKey::Reset_to_Defaults),
            UiaControlKind::Button,
            origin_px,
            true,
            None,
            None,
            None,
            None,
        );
        if self.show_backlight_timeout {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1604,
                "Lighting.SliderKbdTimeout",
                ctx.tr(StringKey::Backlight_Timeout),
                UiaControlKind::Slider,
                origin_px,
                true,
                Some(self.timeout_slider.format_display_value()),
                None,
                Some(UiaRangeState {
                    value: self.timeout_slider.draft_value,
                    min: 0.0,
                    max: 120.0,
                    small_change: 10.0,
                    large_change: 30.0,
                }),
                None,
            );
        }
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::lighting::SETTINGS_WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::lighting::SETTINGS_WINDOW,
            &self.title(ctx),
            origin_px,
            children,
        );
    }

    fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError> {
        let theme = &ctx.theme;
        let loc = ctx.locale_code();
        let pad = SpacingTokens::CARD_PADDING;
        let (bar, card, layout) = compute_layout(bounds);
        draw_localized_title_bar(
            &self.title_bar,
            canvas,
            bar,
            theme,
            loc,
            ctx.tr(StringKey::Lighting_Settings),
        )?;

        canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
        let rw = card.width - pad * 2.0;

        self.mode_colors
            .draw(canvas, layout.swatches_rect, theme, loc)?;
        let wheel_rect = layout.wheel_rect;
        canvas.draw_color_wheel(wheel_rect, ColorWheel::radius(wheel_rect))?;
        canvas.stroke_ellipse(
            DipPoint::new(wheel_rect.center_x(), wheel_rect.center_y()),
            ColorWheel::radius(wheel_rect),
            ColorWheel::radius(wheel_rect),
            theme.border_main,
            2.0,
        )?;
        self.color_wheel.draw_thumb(canvas, wheel_rect)?;
        self.hex_input.draw(canvas, layout.hex_rect, theme, loc)?;
        let mut reset_btn = Button::new(
            ctx.tr(StringKey::Reset_to_Defaults),
            ButtonVariant::Standard,
        );
        reset_btn.icon_key = Some("Lucide.RotateCcw");
        reset_btn.state.hovered = self.hovered_reset;
        reset_btn.state.pressed = self.pressed_reset;
        reset_btn.draw(canvas, layout.reset_rect, theme, loc)?;
        if self.show_backlight_timeout {
            draw_separator(canvas, card.x + pad, layout.sep_y, rw, theme)?;
            self.timeout_slider.draw(
                canvas,
                layout.timeout_header,
                layout.timeout_track,
                theme,
                loc,
            )?;
        }
        Ok(())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, _ctx: &HwViewContext) -> bool {
        let (_, _, layout) = compute_layout(bounds);
        if let Some(drag) = self.active_drag {
            match drag {
                SettingsDrag::ColorWheel => {
                    let picked = self.color_wheel.pick_at(layout.wheel_rect, pt, false);
                    let idx = self.mode_colors.selected_index;
                    if let Some(swatch) = self.mode_colors.swatches.get_mut(idx) {
                        swatch.color = picked;
                    }
                    self.hex_input.set_text(picked.to_rgb_hex());
                    return true;
                }
                SettingsDrag::TimeoutSlider => {
                    if self.show_backlight_timeout {
                        self.timeout_slider
                            .drag_to_x(layout.timeout_track, pt.x, Instant::now());
                        return true;
                    }
                    return false;
                }
            }
        }

        let mut changed = false;
        let hovered_swatch = swatch_index_at(
            layout.swatches_rect,
            self.mode_colors.columns,
            self.mode_colors.swatches.len(),
            pt,
        );
        for (i, st) in self.mode_colors.states.iter_mut().enumerate() {
            let h = hovered_swatch == Some(i);
            if st.hovered != h {
                st.hovered = h;
                changed = true;
            }
        }
        let hr = layout.reset_rect.contains(pt);
        if hr != self.hovered_reset {
            self.hovered_reset = hr;
            changed = true;
        }
        let hh = layout.hex_rect.contains(pt);
        if hh != self.hex_input.state.hovered {
            self.hex_input.state.hovered = hh;
            changed = true;
        }
        let ht = self.show_backlight_timeout && layout.timeout_track.contains(pt);
        if ht != self.timeout_slider.state.hovered {
            self.timeout_slider.state.hovered = ht;
            changed = true;
        }
        changed
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        let (_, _, layout) = compute_layout(bounds);
        let was_hex_focused = self.hex_input.focused;
        self.hex_input.focused = layout.hex_rect.contains(pt);
        if self.hex_input.focused {
            return true;
        }
        if let Some(idx) = swatch_index_at(
            layout.swatches_rect,
            self.mode_colors.columns,
            self.mode_colors.swatches.len(),
            pt,
        ) {
            self.select_mode_swatch(idx);
            return true;
        }
        let cx = layout.wheel_rect.center_x();
        let cy = layout.wheel_rect.center_y();
        let max_r = ColorWheel::radius(layout.wheel_rect) + ColorWheel::THUMB_RADIUS + 4.0;
        let dx = pt.x - cx;
        let dy = pt.y - cy;
        if dx * dx + dy * dy <= max_r * max_r {
            self.active_drag = Some(SettingsDrag::ColorWheel);
            self.color_wheel.dragging = true;
            let picked = self.color_wheel.pick_at(layout.wheel_rect, pt, false);
            let idx = self.mode_colors.selected_index;
            if let Some(swatch) = self.mode_colors.swatches.get_mut(idx) {
                swatch.color = picked;
            }
            self.hex_input.set_text(picked.to_rgb_hex());
            return true;
        }
        if layout.reset_rect.contains(pt) {
            self.pressed_reset = true;
            return true;
        }
        if self.show_backlight_timeout && layout.timeout_track.contains(pt) {
            self.active_drag = Some(SettingsDrag::TimeoutSlider);
            self.timeout_slider.state.pressed = true;
            self.timeout_slider
                .drag_to_x(layout.timeout_track, pt.x, Instant::now());
            return true;
        }
        was_hex_focused
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        let (_, _, layout) = compute_layout(bounds);
        if let Some(drag) = self.active_drag.take() {
            match drag {
                SettingsDrag::ColorWheel => {
                    let picked = self.color_wheel.pick_at(layout.wheel_rect, pt, true);
                    let idx = self.mode_colors.selected_index;
                    if let Some(swatch) = self.mode_colors.swatches.get_mut(idx) {
                        swatch.color = picked;
                    }
                    self.hex_input.set_text(picked.to_rgb_hex());
                    let mode = power_mode_from_index(idx);
                    self.pending_actions
                        .push(HwViewAction::SaveLightingModeColor {
                            mode,
                            color: picked,
                        });
                    return true;
                }
                SettingsDrag::TimeoutSlider => {
                    self.timeout_slider.state.pressed = false;
                    if let Some(val) = self.timeout_slider.end_drag() {
                        let secs = val.round().clamp(0.0, 120.0) as u16;
                        self.pending_actions
                            .push(HwViewAction::SetBacklightTimeoutSeconds(secs));
                    }
                    return true;
                }
            }
        }
        if self.pressed_reset {
            self.pressed_reset = false;
            if layout.reset_rect.contains(pt) {
                self.reset_mode_colors();
            }
            return true;
        }
        false
    }

    fn handle_key_down(&mut self, vk: u16, _ctx: &HwViewContext) -> bool {
        if !self.hex_input.focused {
            return false;
        }
        match vk {
            0x08 => {
                self.hex_input.backspace();
                true
            }
            0x0D => {
                let text = self.hex_input.text().to_string();
                let _ = self.commit_hex_color(&text);
                self.hex_input.focused = false;
                true
            }
            0x30..=0x39 if self.hex_input.text().len() < 7 => {
                self.hex_input.insert_char(vk as u8 as char);
                true
            }
            0x41..=0x46 if self.hex_input.text().len() < 7 => {
                self.hex_input.insert_char(vk as u8 as char);
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lighting_settings_validates_hex_and_steps_timeout_by_10s() {
        let mut view = LightingSettingsView::new();
        assert_eq!(view.spec().width_dip, 500);
        assert!(!view.spec().show_in_taskbar);
        assert!(!view.commit_hex_color("not-a-hex"));
        assert!(view.commit_hex_color("#FF8800"));
        assert_eq!(view.step_backlight_timeout(1, Instant::now()), Some(40));
        let actions = view.drain_actions();
        assert_eq!(actions.len(), 2);

        view.show_backlight_timeout = false;
        assert_eq!(view.step_backlight_timeout(1, Instant::now()), None);
        assert!(view.drain_actions().is_empty());
    }

    #[test]
    fn pointer_interactions_cover_swatches_wheel_hex_reset_and_timeout_slider() {
        let ctx = HwViewContext::default();
        let mut view = LightingSettingsView::new();
        let bounds = DipRect::new(0.0, 0.0, 500.0, 440.0);
        let (_, _, layout) = compute_layout(bounds);

        // Select swatch 0 (Eco).
        let sw0_pt = DipPoint::new(
            layout.swatches_rect.x + 20.0,
            layout.swatches_rect.center_y(),
        );
        assert!(view.handle_pointer_down(sw0_pt, MouseButton::Left, bounds, &ctx));
        assert_eq!(view.mode_colors.selected_index, 0);

        // Drag color wheel and release -> emits SaveLightingModeColor for Eco.
        let pick_pt = DipPoint::new(
            layout.wheel_rect.center_x() + 24.0,
            layout.wheel_rect.center_y(),
        );
        assert!(view.handle_pointer_down(pick_pt, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_move(
            DipPoint::new(
                layout.wheel_rect.center_x() + 30.0,
                layout.wheel_rect.center_y() + 10.0
            ),
            bounds,
            &ctx,
        ));
        assert!(view.handle_pointer_up(
            DipPoint::new(
                layout.wheel_rect.center_x() + 30.0,
                layout.wheel_rect.center_y() + 10.0
            ),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.drain_actions().iter().any(|a| matches!(
            a,
            HwViewAction::SaveLightingModeColor {
                mode: PowerMode::Eco,
                ..
            }
        )));

        // Hex input focus.
        let hex_pt = DipPoint::new(layout.hex_rect.center_x(), layout.hex_rect.center_y());
        assert!(view.handle_pointer_down(hex_pt, MouseButton::Left, bounds, &ctx));
        assert!(view.hex_input.focused);

        // Reset button.
        let reset_pt = DipPoint::new(layout.reset_rect.center_x(), layout.reset_rect.center_y());
        assert!(view.handle_pointer_down(reset_pt, MouseButton::Left, bounds, &ctx));
        assert!(!view.hex_input.focused);
        assert!(view.handle_pointer_up(reset_pt, MouseButton::Left, bounds, &ctx));
        assert!(
            view.drain_actions()
                .contains(&HwViewAction::ResetLightingModeColors)
        );

        // Timeout slider drag & commit.
        let tt = layout.timeout_track;
        assert!(view.handle_pointer_down(
            DipPoint::new(tt.x + tt.width * 0.5, tt.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.handle_pointer_move(
            DipPoint::new(tt.x + tt.width * 0.75, tt.center_y()),
            bounds,
            &ctx,
        ));
        assert!(view.handle_pointer_up(
            DipPoint::new(tt.x + tt.width * 0.75, tt.center_y()),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(
            view.drain_actions()
                .iter()
                .any(|a| matches!(a, HwViewAction::SetBacklightTimeoutSeconds(_)))
        );
    }
}
