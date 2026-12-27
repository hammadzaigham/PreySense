//! `TuningSettings.Window` — standalone AC adapter power-limit dialog
//! (width 460, `ShowInTaskbar = false`, child dialog, no footer Close button).

use std::time::Instant;

use preysense_i18n::StringKey;
use preysense_ui::controls::{SettingSliderRow, WindowTitleBar};
use preysense_ui::dpi::{DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};

use crate::automation_ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, draw_localized_title_bar, finish_uia_root,
    push_close_button_uia, push_uia_node, standard_content_rect,
};

/// View state for `TuningSettings.Window`.
#[derive(Debug, Clone)]
pub struct TuningSettingsView {
    pub title_bar: WindowTitleBar,
    pub adapter_limit_presets_watts: Vec<u32>,
    pub adapter_limit_slider: SettingSliderRow,
    pub can_change_adapter_limit: bool,
    pub usb_c_pd_active: bool,
    pub usb_c_pd_watts_text: String,
    pub status_text: String,
    pending_actions: Vec<HwViewAction>,
}

impl Default for TuningSettingsView {
    fn default() -> Self {
        Self::new()
    }
}

impl TuningSettingsView {
    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::tuning::SETTINGS_WINDOW);
        let presets = vec![135, 180, 230, 330];
        let max_idx = presets.len().saturating_sub(1) as f64;
        let mut slider = SettingSliderRow::new("", 0.0, max_idx, 0.0);
        slider.small_change = 1.0;
        slider.large_change = 1.0;
        slider.drag_snap_step = 1.0;
        slider.step_increment = 1.0;
        slider.unit = "W".to_string();
        slider.automation_id = "TuningSettings.AdapterPowerLimitSlider".to_string();
        Self {
            title_bar,
            adapter_limit_presets_watts: presets,
            adapter_limit_slider: slider,
            can_change_adapter_limit: true,
            usb_c_pd_active: false,
            usb_c_pd_watts_text: "—".to_string(),
            status_text: String::new(),
            pending_actions: Vec::new(),
        }
    }

    pub fn select_preset_index(&mut self, idx: usize) {
        if self.adapter_limit_presets_watts.is_empty() {
            return;
        }
        let max_idx = self.adapter_limit_presets_watts.len().saturating_sub(1);
        let clamped = idx.min(max_idx);
        self.adapter_limit_slider.max = max_idx as f64;
        self.adapter_limit_slider
            .set_value_from_code(clamped as f64);
        if self.can_change_adapter_limit && !self.usb_c_pd_active {
            self.pending_actions
                .push(HwViewAction::SetAdapterPowerLimitPreset(clamped));
        }
    }

    pub fn step_preset(&mut self, delta: i32, now: Instant) -> Option<usize> {
        if !self.can_change_adapter_limit
            || self.usb_c_pd_active
            || self.adapter_limit_presets_watts.is_empty()
        {
            return None;
        }
        let max_idx = self.adapter_limit_presets_watts.len().saturating_sub(1);
        self.adapter_limit_slider.max = max_idx as f64;
        self.adapter_limit_slider.draft_value = self
            .adapter_limit_slider
            .draft_value
            .clamp(0.0, max_idx as f64);
        let next = self.adapter_limit_slider.step_by(delta, now, true)?.round() as usize;
        let clamped = next.min(max_idx);
        self.pending_actions
            .push(HwViewAction::SetAdapterPowerLimitPreset(clamped));
        Some(clamped)
    }

    pub fn active_preset_label(&self) -> String {
        let idx = self.adapter_limit_slider.draft_value.round() as usize;
        match self.adapter_limit_presets_watts.get(idx) {
            Some(w) => format!("{w} W"),
            None => "—".to_string(),
        }
    }
}

impl HwViewSurface for TuningSettingsView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::TuningSettings
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Tuning_Settings).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let body = if self.usb_c_pd_active { 34.0 } else { 52.0 };
        let total = SpacingTokens::TITLE_BAR_HEIGHT
            + SpacingTokens::WINDOW_CONTENT_MARGIN.vertical()
            + SpacingTokens::CARD_PADDING * 2.0
            + body;
        total.min(ctx.max_work_height_dip())
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1101;
        let mut children = Vec::new();
        if !self.usb_c_pd_active {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1102,
                &self.adapter_limit_slider.automation_id,
                ctx.tr(StringKey::AC_Adapter_Power_Limit),
                UiaControlKind::Slider,
                origin_px,
                self.can_change_adapter_limit,
                Some(self.active_preset_label()),
                None,
                Some(UiaRangeState {
                    value: self.adapter_limit_slider.draft_value,
                    min: 0.0,
                    max: self.adapter_limit_presets_watts.len().saturating_sub(1) as f64,
                    small_change: 1.0,
                    large_change: 1.0,
                }),
                None,
            );
        }
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::tuning::SETTINGS_WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::tuning::SETTINGS_WINDOW,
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
            ctx.tr(StringKey::Tuning_Settings),
        )?;

        let card_h =
            (bounds.bottom() - bar.bottom() - SpacingTokens::WINDOW_CONTENT_MARGIN.vertical())
                .max(0.0);
        let card = standard_content_rect(
            bounds,
            bar.bottom() + SpacingTokens::WINDOW_CONTENT_MARGIN.top,
            card_h,
        );
        canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
        let pad = SpacingTokens::CARD_PADDING;
        let rw = (card.width - pad * 2.0).max(0.0);
        if self.usb_c_pd_active {
            let fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_BODY,
                TextWeight::Medium,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center);
            canvas.draw_text(
                &format!("USB-C PD · {}", self.usb_c_pd_watts_text),
                DipRect::new(card.x + pad, card.y + pad, rw, 34.0),
                &fmt,
                theme.text_primary,
                None,
            )?;
        } else {
            let mut slider = self.adapter_limit_slider.clone();
            slider.title = ctx.tr(StringKey::AC_Adapter_Power_Limit).to_string();
            slider.draw(
                canvas,
                DipRect::new(card.x + pad, card.y + pad, rw, 22.0),
                DipRect::new(card.x + pad, card.y + pad + 22.0, rw, 30.0),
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
    fn tuning_settings_spec_and_usbc_pd_hide_slider() {
        let mut view = TuningSettingsView::new();
        assert_eq!(view.spec().width_dip, 460);
        assert!(!view.spec().show_in_taskbar);
        assert_eq!(
            view.spec().automation_id,
            automation_ids::tuning::SETTINGS_WINDOW
        );
        view.select_preset_index(2);
        assert_eq!(view.active_preset_label(), "230 W");
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::SetAdapterPowerLimitPreset(2)]
        );

        for locale in preysense_i18n::Locale::ALL {
            let ctx = HwViewContext {
                locale,
                ..Default::default()
            };
            let mut store = UiaTreeStore::new(Default::default(), 1);
            view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 460, 140));
            let slider = store.get(1102).unwrap();
            assert_eq!(
                slider.automation_id,
                "TuningSettings.AdapterPowerLimitSlider"
            );
            assert_eq!(slider.name, ctx.tr(StringKey::AC_Adapter_Power_Limit));
            assert_eq!(slider.value.as_deref(), Some("230 W"));
        }
        view.usb_c_pd_active = true;
        let mut store = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(
            &mut store,
            &HwViewContext::default(),
            PxRect::new(0, 0, 460, 140),
        );
        assert!(store.get(1102).is_none());
    }

    #[test]
    fn adapter_limit_stepper_bounds_to_actual_preset_count() {
        let mut view = TuningSettingsView::new();
        let now = Instant::now();
        assert_eq!(view.adapter_limit_slider.max, 3.0);
        assert_eq!(view.step_preset(1, now), Some(1));
        assert_eq!(view.step_preset(1, now), Some(2));
        assert_eq!(view.step_preset(1, now), Some(3));
        assert_eq!(view.step_preset(1, now), None);
        assert_eq!(view.active_preset_label(), "330 W");
    }
}
