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

use crate::automation_ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, draw_localized_title_bar, draw_separator,
    finish_uia_root, power_mode_from_index, power_mode_label, push_close_button_uia, push_uia_node,
    standard_content_rect,
};

/// View state for `LightingSettings.Window`.
#[derive(Debug, Clone)]
pub struct LightingSettingsView {
    pub title_bar: WindowTitleBar,
    pub mode_colors: ColorSwatchPicker,
    pub color_wheel: ColorWheel,
    pub hex_input: TextBox,
    pub show_backlight_timeout: bool,
    pub timeout_slider: SettingSliderRow,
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
                name: "Eco".into(),
                color: Rgba::from_rgb(0x34, 0xD3, 0x99),
            },
            ColorSwatch {
                name: "Quiet".into(),
                color: Rgba::from_rgb(0x38, 0xBD, 0xF8),
            },
            ColorSwatch {
                name: "Balanced".into(),
                color: Rgba::from_rgb(0x00, 0xAE, 0xC7),
            },
            ColorSwatch {
                name: "Performance".into(),
                color: Rgba::from_rgb(0xF9, 0x73, 0x16),
            },
            ColorSwatch {
                name: "Turbo".into(),
                color: Rgba::from_rgb(0xEF, 0x44, 0x44),
            },
        ];
        let mut hex_input = TextBox::new("#00AEC7");
        hex_input.set_text("#00AEC7");
        hex_input.automation_id = "Lighting.TextModeHexColor".to_string();

        let mut timeout_slider = SettingSliderRow::new("Backlight Timeout", 0.0, 120.0, 30.0);
        timeout_slider.small_change = 10.0;
        timeout_slider.large_change = 30.0;
        timeout_slider.drag_snap_step = 10.0;
        timeout_slider.step_increment = 10.0;
        timeout_slider.unit = "s".to_string();
        timeout_slider.zero_value_text = Some("Off".to_string());
        timeout_slider.automation_id = "Lighting.SliderKbdTimeout".to_string();

        Self {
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
            pending_actions: Vec::new(),
        }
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
        self.title_bar.title = ctx.tr(StringKey::Lighting_Settings).to_string();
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
        let bar = DipRect::new(
            bounds.x,
            bounds.y,
            bounds.width,
            SpacingTokens::TITLE_BAR_HEIGHT,
        );
        draw_localized_title_bar(
            &self.title_bar,
            canvas,
            bar,
            theme,
            loc,
            ctx.tr(StringKey::Lighting_Settings),
        )?;

        let card_h =
            (bounds.bottom() - bar.bottom() - SpacingTokens::WINDOW_CONTENT_MARGIN.vertical())
                .max(240.0);
        let card = standard_content_rect(
            bounds,
            bar.bottom() + SpacingTokens::WINDOW_CONTENT_MARGIN.top,
            card_h,
        );
        canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
        let rw = card.width - pad * 2.0;

        self.mode_colors.draw(
            canvas,
            DipRect::new(card.x + pad, card.y + pad, rw, 54.0),
            theme,
            loc,
        )?;
        let wheel_rect = DipRect::new(card.center_x() - 70.0, card.y + pad + 64.0, 140.0, 140.0);
        canvas.stroke_ellipse(
            DipPoint::new(wheel_rect.center_x(), wheel_rect.center_y()),
            ColorWheel::radius(wheel_rect),
            ColorWheel::radius(wheel_rect),
            theme.border_main,
            2.0,
        )?;
        self.color_wheel.draw_thumb(canvas, wheel_rect)?;
        self.hex_input.draw(
            canvas,
            DipRect::new(
                card.center_x() - 44.0,
                wheel_rect.bottom() + 10.0,
                88.0,
                30.0,
            ),
            theme,
            loc,
        )?;
        let mut reset_btn = Button::new(
            ctx.tr(StringKey::Reset_to_Defaults),
            ButtonVariant::Standard,
        );
        reset_btn.icon_key = Some("Lucide.RotateCcw");
        reset_btn.draw(
            canvas,
            DipRect::new(
                card.center_x() - 90.0,
                wheel_rect.bottom() + 50.0,
                180.0,
                SpacingTokens::STANDARD_ACTION_HEIGHT,
            ),
            theme,
            loc,
        )?;
        if self.show_backlight_timeout {
            let sep_y = wheel_rect.bottom() + 94.0;
            draw_separator(canvas, card.x + pad, sep_y, rw, theme)?;
            self.timeout_slider.draw(
                canvas,
                DipRect::new(card.x + pad, sep_y + 10.0, rw, 22.0),
                DipRect::new(card.x + pad, sep_y + 32.0, rw, 30.0),
                theme,
                loc,
            )?;
        }
        Ok(())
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
}
