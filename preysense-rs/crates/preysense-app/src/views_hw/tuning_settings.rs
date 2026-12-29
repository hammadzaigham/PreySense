//! `TuningSettings.Window` — standalone AC adapter power-limit dialog
//! (width 460, `ShowInTaskbar = false`, child dialog, no footer Close button).

use std::time::Instant;

use preysense_i18n::StringKey;
use preysense_ui::controls::{SettingSliderRow, WindowTitleBar};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};
use preysense_ui::window::MouseButton;

use crate::automation_ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, draw_localized_title_bar, finish_uia_root,
    push_close_button_uia, push_uia_node, standard_content_rect,
};

pub(super) const ADAPTER_WATTS: [u32; 4] = [135, 180, 230, 330];

// A drag can finish back at its initial value. Always release capture but
// avoid sending a redundant hardware command in that case.
pub(super) fn finish_slider(slider: &mut SettingSliderRow) -> Option<f64> {
    let initial = slider.committed_value;
    slider.end_drag().filter(|value| *value != initial)
}

// Preset and Tau sliders store an index, while their readouts show physical units.
pub(super) fn draw_index_slider(
    canvas: &mut Canvas<'_>,
    ctx: &HwViewContext,
    slider: &SettingSliderRow,
    header: DipRect,
    track: DipRect,
    value: &str,
) -> Result<(), RenderError> {
    let color = if slider.state.disabled {
        ctx.theme.text_muted
    } else {
        ctx.theme.text_primary
    };
    let label = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_BODY,
        TextWeight::Medium,
        ctx.locale_code(),
    )
    .with_align(TextAlign::Leading, VerticalAlign::Center);
    let number = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_BODY,
        TextWeight::SemiBold,
        ctx.locale_code(),
    )
    .with_tabular(true)
    .with_align(TextAlign::Trailing, VerticalAlign::Center);
    canvas.draw_text(&slider.title, header, &label, color, None)?;
    canvas.draw_text(value, header, &number, color, None)?;
    slider.draw(canvas, DipRect::ZERO, track, &ctx.theme, ctx.locale_code())
}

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
        let presets = ADAPTER_WATTS.to_vec();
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

    fn layout(bounds: DipRect) -> (DipRect, DipRect, DipRect) {
        let margin = SpacingTokens::WINDOW_CONTENT_MARGIN;
        let pad = SpacingTokens::CARD_PADDING;
        let card = standard_content_rect(
            bounds,
            bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + margin.top,
            (bounds.height - SpacingTokens::TITLE_BAR_HEIGHT - margin.vertical()).max(0.0),
        );
        let inner = card.inset(preysense_ui::dpi::Thickness::uniform(pad));
        let header = DipRect::new(inner.x, inner.y, inner.width, 22.0);
        let track = DipRect::new(inner.x, header.bottom(), inner.width, 30.0);
        (card, header, track)
    }

    fn editable(&self, ctx: &HwViewContext) -> bool {
        ctx.can_write_hardware
            && self.can_change_adapter_limit
            && !self.usb_c_pd_active
            && !self.adapter_limit_presets_watts.is_empty()
            && !self.adapter_limit_slider.state.disabled
    }

    // Zero-based preset index matching `ModeSettingsView` and `app_host.rs`.
    pub fn select_preset_index(&mut self, idx: usize) {
        if self.adapter_limit_presets_watts.is_empty() {
            return;
        }
        let max_idx = self.adapter_limit_presets_watts.len().saturating_sub(1);
        let clamped = idx.min(max_idx);
        self.adapter_limit_slider.max = max_idx as f64;
        self.adapter_limit_slider
            .set_value_from_code(clamped as f64);
        if self.can_change_adapter_limit
            && !self.usb_c_pd_active
            && !self.adapter_limit_slider.state.disabled
        {
            self.pending_actions
                .push(HwViewAction::SetAdapterPowerLimitPreset(clamped));
        }
    }

    pub fn step_preset(&mut self, delta: i32, now: Instant) -> Option<usize> {
        if !self.can_change_adapter_limit
            || self.usb_c_pd_active
            || self.adapter_limit_presets_watts.is_empty()
            || self.adapter_limit_slider.state.disabled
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

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let track = Self::layout(bounds).2;
        let enabled = self.editable(ctx);
        let slider = &mut self.adapter_limit_slider;
        let hovered = enabled && track.contains(pt);
        let mut changed = std::mem::replace(&mut slider.state.hovered, hovered) != hovered;
        if slider.state.pressed && enabled {
            let old = slider.draft_value;
            changed |= slider.drag_to_x(track, pt.x, Instant::now()) != old;
        }
        changed
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left
            || !self.editable(ctx)
            || !Self::layout(bounds).2.contains(pt)
        {
            return false;
        }
        self.adapter_limit_slider.max = (self.adapter_limit_presets_watts.len() - 1) as f64;
        self.adapter_limit_slider.state.pressed = true;
        self.handle_pointer_move(pt, bounds, ctx);
        true
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left || !self.adapter_limit_slider.state.pressed {
            return false;
        }
        if !self.editable(ctx) {
            self.on_hidden();
            return true;
        }
        self.handle_pointer_move(pt, bounds, ctx);
        self.adapter_limit_slider.state.pressed = false;
        if let Some(idx) = finish_slider(&mut self.adapter_limit_slider) {
            self.select_preset_index(idx as usize);
        }
        true
    }

    fn handle_key_down(&mut self, vk: u16, ctx: &HwViewContext) -> bool {
        match vk {
            0x1b => {
                self.on_hidden();
                self.pending_actions
                    .push(HwViewAction::CloseWindow(self.surface_id()));
                true
            }
            0x25..=0x28 if self.editable(ctx) && !self.adapter_limit_slider.state.pressed => self
                .step_preset(
                    if matches!(vk, 0x25 | 0x28) { -1 } else { 1 },
                    Instant::now(),
                )
                .is_some(),
            _ => false,
        }
    }

    fn cancel_pointer(&mut self) {
        let slider = &mut self.adapter_limit_slider;
        if std::mem::take(&mut slider.state.pressed) {
            slider.cancel_drag();
        }
        slider.state.hovered = false;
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
                super::common::dip_rect_to_screen_px(
                    Self::layout(ctx.client_bounds(origin_px)).2,
                    origin_px,
                    ctx.dpi,
                ),
                self.editable(ctx),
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

        let (card, header, track) = Self::layout(bounds);
        canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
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
                DipRect::new(header.x, header.y, header.width, 34.0),
                &fmt,
                theme.text_primary,
                None,
            )?;
        } else {
            let mut slider = self.adapter_limit_slider.clone();
            slider.title = ctx.tr(StringKey::AC_Adapter_Power_Limit).to_string();
            slider.state.disabled = !self.editable(ctx);
            if slider.state.disabled {
                slider.state.hovered = false;
                slider.state.pressed = false;
            }
            slider.max = self.adapter_limit_presets_watts.len().saturating_sub(1) as f64;
            draw_index_slider(
                canvas,
                ctx,
                &slider,
                header,
                track,
                &self.active_preset_label(),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_drag_is_draft_until_release_and_blocked_on_usb_pd() {
        let ctx = HwViewContext::default();
        let mut v = TuningSettingsView::new();
        let bounds = DipRect::new(0.0, 0.0, 460.0, v.measure_height_dip(&ctx));
        let track = TuningSettingsView::layout(bounds).2;
        let start = DipPoint::new(track.x, track.center_y());
        let end = DipPoint::new(track.right() + 10.0, track.center_y());
        assert!(v.handle_pointer_down(start, MouseButton::Left, bounds, &ctx));
        assert!(v.handle_pointer_move(end, bounds, &ctx));
        assert_eq!(v.active_preset_label(), "330 W");
        assert!(v.drain_actions().is_empty());
        v.handle_pointer_up(end, MouseButton::Left, bounds, &ctx);
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::SetAdapterPowerLimitPreset(3)]
        );
        v.usb_c_pd_active = true;
        assert!(!v.handle_pointer_down(start, MouseButton::Left, bounds, &ctx));
    }

    #[test]
    fn tuning_settings_spec_and_usbc_pd_hide_slider() {
        let mut view = TuningSettingsView::new();
        assert_eq!(view.spec().width_dip, 460);
        assert!(view.spec().show_in_taskbar);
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
            let track = TuningSettingsView::layout(DipRect::new(0.0, 0.0, 460.0, 140.0)).2;
            assert_eq!(slider.bounds_screen_px, ctx.dpi.dip_to_px_rect(track));
            let read_only = HwViewContext {
                can_write_hardware: false,
                ..ctx
            };
            view.register_uia(&mut store, &read_only, PxRect::new(0, 0, 460, 140));
            assert!(!store.get(1102).unwrap().is_enabled);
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
