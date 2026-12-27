//! `OverlaySettings.Window` — standalone overlay appearance & layout settings
//! (width 520, MinWidth 460, `ShowInTaskbar = true`).
//!
//! Contracts enforced (`DESIGN.md` §5):
//! - **Completely distinct** from `Overlay.Window` (`metrics.rs`).
//! - All 12 canonical `OverlayTheme` values with `MatchApplication` fallback for unknown names.
//! - Theme dropdown `min_dropdown_width >= 220` DIP across all 7 locales.
//! - `Minimal` sets panel opacity to `0.0` while preserving `saved_opacity`.
//! - Up to 8 coupled metric slots, orientation, FPS/ETW demand toggle, opacity,
//!   HUD scale, entry gap, position anchors, and hotkey trigger.

use std::time::Instant;

use preysense_contracts::OverlayTheme;
use preysense_i18n::{Locale, StringKey};
use preysense_ui::controls::{
    RectangularSwitch, SettingDropdownRow, SettingSliderRow, SettingSwitchRow, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{Canvas, RenderError};
use preysense_ui::theme::{RadiiTokens, SpacingTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};

use crate::automation_ids;
use crate::overlay_settings_state::{OVERLAY_THEME_DROPDOWN_MIN_WIDTH_DIP, OverlayAppearanceState};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, OverlayHorizontalAnchor,
    OverlayMetricSlot, OverlayOrientation, OverlayVerticalAnchor, draw_localized_title_bar,
    draw_separator, finish_uia_root, push_close_button_uia, push_uia_node, standard_content_rect,
};
use super::metrics::MAX_OVERLAY_METRIC_SLOTS;

/// All 12 canonical `OverlayTheme` values in selector order.
pub const ALL_OVERLAY_THEMES: [OverlayTheme; 12] = [
    OverlayTheme::MatchApplication,
    OverlayTheme::Dark,
    OverlayTheme::Light,
    OverlayTheme::Grey,
    OverlayTheme::Predator,
    OverlayTheme::Cyberpunk,
    OverlayTheme::Terminal,
    OverlayTheme::Nord,
    OverlayTheme::Mocha,
    OverlayTheme::Amber,
    OverlayTheme::Ice,
    OverlayTheme::Minimal,
];

/// Maps an `OverlayTheme` to its canonical localized `StringKey`.
pub const fn overlay_theme_label_key(theme: OverlayTheme) -> StringKey {
    match theme {
        OverlayTheme::MatchApplication => StringKey::Match_Application,
        OverlayTheme::Dark => StringKey::Dark,
        OverlayTheme::Light => StringKey::Light,
        OverlayTheme::Grey => StringKey::Grey,
        OverlayTheme::Predator => StringKey::Predator,
        OverlayTheme::Cyberpunk => StringKey::Cyberpunk,
        OverlayTheme::Terminal => StringKey::Terminal,
        OverlayTheme::Nord => StringKey::Nord,
        OverlayTheme::Mocha => StringKey::Mocha,
        OverlayTheme::Amber => StringKey::Amber,
        OverlayTheme::Ice => StringKey::Ice,
        OverlayTheme::Minimal => StringKey::Minimal,
    }
}

/// Returns the localized display label for an `OverlayTheme`.
pub fn overlay_theme_label(theme: OverlayTheme, ctx: &HwViewContext) -> &'static str {
    ctx.tr(overlay_theme_label_key(theme))
}

fn localized_theme_items(locale: Locale) -> Vec<String> {
    ALL_OVERLAY_THEMES
        .iter()
        .map(|&t| preysense_i18n::get(locale, overlay_theme_label_key(t)).to_string())
        .collect()
}

/// View state for `OverlaySettings.Window`.
#[derive(Debug, Clone)]
pub struct OverlaySettingsView {
    pub title_bar: WindowTitleBar,
    pub appearance: OverlayAppearanceState,
    pub theme_dropdown: SettingDropdownRow,
    pub hud_scale_slider: SettingSliderRow,
    pub opacity_slider: SettingSliderRow,
    pub text_opacity_slider: SettingSliderRow,
    pub entry_gap_slider: SettingSliderRow,
    pub horizontal_anchor: OverlayHorizontalAnchor,
    pub vertical_anchor: OverlayVerticalAnchor,
    pub orientation: OverlayOrientation,
    pub show_fps: bool,
    pub show_cpu_metrics: bool,
    pub show_gpu_metrics: bool,
    pub show_headers: bool,
    pub show_labels: bool,
    pub slots: Vec<OverlayMetricSlot>,
    scroll_y: f32,
    pending_actions: Vec<HwViewAction>,
}

impl Default for OverlaySettingsView {
    fn default() -> Self {
        Self::new()
    }
}

impl OverlaySettingsView {
    const CARD_HEIGHT: f32 = 2.0 * SpacingTokens::CARD_PADDING
            + 42.0 // theme
            + 3.0 * 56.0 // scale and opacity
            + 12.0 // separator
            + 5.0 * 32.0 // visibility switches
            + 52.0; // entry gap

    fn viewport(&self, bounds: DipRect) -> EditorViewport {
        EditorViewport::with_footer_height(
            bounds,
            SpacingTokens::TITLE_BAR_HEIGHT + SpacingTokens::WINDOW_CONTENT_MARGIN.top,
            Self::CARD_HEIGHT,
            self.scroll_y,
            0.0,
        )
    }

    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::overlay::SETTINGS_WINDOW);

        let theme_dropdown = SettingDropdownRow {
            title: preysense_i18n::get(Locale::EnUs, StringKey::Theme).to_string(),
            state_text: String::new(),
            is_overridden: false,
            items: localized_theme_items(Locale::EnUs),
            selected_index: 0,
            min_dropdown_width: OVERLAY_THEME_DROPDOWN_MIN_WIDTH_DIP as f32,
            popup_open: false,
            can_reset: false,
            state: Default::default(),
            automation_id: "OverlaySettings.DropdownOverlayTheme".to_string(),
        };

        let mut hud_scale_slider = SettingSliderRow::new(
            preysense_i18n::get(Locale::EnUs, StringKey::HUD_Scale),
            50.0,
            200.0,
            100.0,
        );
        hud_scale_slider.small_change = 5.0;
        hud_scale_slider.large_change = 5.0;
        hud_scale_slider.drag_snap_step = 5.0;
        hud_scale_slider.step_increment = 5.0;
        hud_scale_slider.unit = "%".to_string();
        hud_scale_slider.automation_id = "OverlaySettings.SliderHudScale".to_string();

        let mut opacity_slider = SettingSliderRow::new(
            preysense_i18n::get(Locale::EnUs, StringKey::Background_Opacity),
            0.0,
            100.0,
            88.0,
        );
        opacity_slider.small_change = 10.0;
        opacity_slider.large_change = 10.0;
        opacity_slider.drag_snap_step = 10.0;
        opacity_slider.step_increment = 10.0;
        opacity_slider.unit = "%".to_string();
        opacity_slider.automation_id = "OverlaySettings.SliderOpacity".to_string();

        let mut text_opacity_slider = SettingSliderRow::new(
            preysense_i18n::get(Locale::EnUs, StringKey::Text_Opacity),
            0.0,
            100.0,
            100.0,
        );
        text_opacity_slider.small_change = 10.0;
        text_opacity_slider.large_change = 10.0;
        text_opacity_slider.drag_snap_step = 10.0;
        text_opacity_slider.step_increment = 10.0;
        text_opacity_slider.unit = "%".to_string();
        text_opacity_slider.automation_id = "OverlaySettings.SliderTextOpacity".to_string();

        let mut entry_gap_slider = SettingSliderRow::new(
            preysense_i18n::get(Locale::EnUs, StringKey::Gap),
            0.0,
            24.0,
            8.0,
        );
        entry_gap_slider.small_change = 1.0;
        entry_gap_slider.large_change = 2.0;
        entry_gap_slider.drag_snap_step = 1.0;
        entry_gap_slider.step_increment = 1.0;
        entry_gap_slider.automation_id = "OverlaySettings.SliderEntryGap".to_string();

        Self {
            title_bar,
            appearance: OverlayAppearanceState::default(),
            theme_dropdown,
            hud_scale_slider,
            opacity_slider,
            text_opacity_slider,
            entry_gap_slider,
            horizontal_anchor: OverlayHorizontalAnchor::Left,
            vertical_anchor: OverlayVerticalAnchor::Top,
            orientation: OverlayOrientation::Horizontal,
            show_fps: true,
            show_cpu_metrics: true,
            show_gpu_metrics: true,
            show_headers: true,
            show_labels: true,
            slots: Vec::new(),
            scroll_y: 0.0,
            pending_actions: Vec::new(),
        }
    }

    /// Selects an overlay theme by raw config name, falling back to `MatchApplication`.
    pub fn select_theme_name(&mut self, name: &str) -> OverlayTheme {
        let resolved = OverlayAppearanceState::resolve_theme_name(name);
        self.select_theme(resolved);
        resolved
    }

    pub fn select_theme(&mut self, theme: OverlayTheme) {
        self.appearance.set_theme(theme);
        self.theme_dropdown.selected_index = ALL_OVERLAY_THEMES
            .iter()
            .position(|&t| t == theme)
            .unwrap_or(0);
        self.pending_actions
            .push(HwViewAction::SetOverlayTheme(theme));
    }

    pub fn set_show_fps(&mut self, enabled: bool) {
        self.show_fps = enabled;
        self.pending_actions
            .push(HwViewAction::SetOverlayShowFps(enabled));
    }

    pub fn set_orientation(&mut self, orientation: OverlayOrientation) {
        self.orientation = orientation;
        self.pending_actions
            .push(HwViewAction::SetOverlayOrientation(orientation));
    }

    pub fn set_position(
        &mut self,
        horizontal: OverlayHorizontalAnchor,
        vertical: OverlayVerticalAnchor,
    ) {
        self.horizontal_anchor = horizontal;
        self.vertical_anchor = vertical;
        self.pending_actions.push(HwViewAction::SetOverlayPosition {
            horizontal,
            vertical,
        });
    }

    pub fn step_hud_scale(&mut self, delta: i32, now: Instant) -> Option<u16> {
        let next = self.hud_scale_slider.step_by(delta, now, true)?.round() as u16;
        self.pending_actions
            .push(HwViewAction::SetOverlayScale(next));
        Some(next)
    }

    pub fn set_slots(&mut self, mut slots: Vec<OverlayMetricSlot>) {
        slots.truncate(MAX_OVERLAY_METRIC_SLOTS);
        self.slots = slots.clone();
        self.pending_actions
            .push(HwViewAction::SetOverlaySlots(slots));
    }

    pub fn trigger_hotkey(&mut self) {
        self.pending_actions
            .push(HwViewAction::TriggerOverlayHotkey);
    }

    pub fn sync_locale(&mut self, ctx: &HwViewContext) {
        self.title_bar.title = ctx.tr(StringKey::Overlay_Settings).to_string();
        self.theme_dropdown.title = ctx.tr(StringKey::Theme).to_string();
        self.theme_dropdown.items = localized_theme_items(ctx.locale);
        self.hud_scale_slider.title = ctx.tr(StringKey::HUD_Scale).to_string();
        self.opacity_slider.title = ctx.tr(StringKey::Background_Opacity).to_string();
        self.text_opacity_slider.title = ctx.tr(StringKey::Text_Opacity).to_string();
        self.entry_gap_slider.title = ctx.tr(StringKey::Gap).to_string();
    }
}

impl HwViewSurface for OverlaySettingsView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::OverlaySettings
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Overlay_Settings).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let total = SpacingTokens::TITLE_BAR_HEIGHT
            + SpacingTokens::WINDOW_CONTENT_MARGIN.vertical()
            + Self::CARD_HEIGHT;
        total.min(ctx.max_work_height_dip())
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        self.viewport(bounds).wheel(pt, delta, &mut self.scroll_y)
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 2201;
        let mut children = Vec::new();
        push_uia_node(
            store,
            root_id,
            &mut children,
            2202,
            "OverlaySettings.DropdownOverlayTheme",
            ctx.tr(StringKey::Theme),
            UiaControlKind::ComboBox,
            origin_px,
            true,
            Some(overlay_theme_label(self.appearance.theme, ctx).to_string()),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            2203,
            "OverlaySettings.SliderHudScale",
            ctx.tr(StringKey::HUD_Scale),
            UiaControlKind::Slider,
            origin_px,
            true,
            Some(self.hud_scale_slider.format_display_value()),
            None,
            Some(UiaRangeState {
                value: self.hud_scale_slider.draft_value,
                min: 50.0,
                max: 200.0,
                small_change: 5.0,
                large_change: 5.0,
            }),
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            2204,
            "OverlaySettings.CheckShowFps",
            ctx.tr(StringKey::Show_FPS),
            UiaControlKind::CheckBox,
            origin_px,
            true,
            None,
            Some(self.show_fps),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            2205,
            "OverlaySettings.SwitchShowCpuMetrics",
            ctx.tr(StringKey::Show_CPU_Metrics),
            UiaControlKind::CheckBox,
            origin_px,
            true,
            None,
            Some(self.show_cpu_metrics),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            2206,
            "OverlaySettings.SwitchShowGpuMetrics",
            ctx.tr(StringKey::Show_GPU_Metrics),
            UiaControlKind::CheckBox,
            origin_px,
            true,
            None,
            Some(self.show_gpu_metrics),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            2207,
            "OverlaySettings.SliderEntryGap",
            ctx.tr(StringKey::Gap),
            UiaControlKind::Slider,
            origin_px,
            true,
            Some(self.entry_gap_slider.format_display_value()),
            None,
            Some(UiaRangeState {
                value: self.entry_gap_slider.draft_value,
                min: 0.0,
                max: 24.0,
                small_change: 1.0,
                large_change: 2.0,
            }),
            None,
        );
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::overlay::SETTINGS_WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::overlay::SETTINGS_WINDOW,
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
            ctx.tr(StringKey::Overlay_Settings),
        )?;

        let viewport = self.viewport(bounds);
        canvas.push_clip(viewport.rect);
        let card = standard_content_rect(
            bounds,
            viewport.rect.y - viewport.scroll.scroll_y,
            Self::CARD_HEIGHT,
        );
        canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
        let rw = card.width - pad * 2.0;
        let mut y = card.y + pad;

        let mut theme_dropdown = self.theme_dropdown.clone();
        theme_dropdown.title = ctx.tr(StringKey::Theme).to_string();
        theme_dropdown.items = localized_theme_items(ctx.locale);
        theme_dropdown.draw(canvas, DipRect::new(card.x + pad, y, rw, 34.0), theme, loc)?;
        y += 42.0;

        for (slider, title_key) in [
            (&self.hud_scale_slider, StringKey::HUD_Scale),
            (&self.opacity_slider, StringKey::Background_Opacity),
            (&self.text_opacity_slider, StringKey::Text_Opacity),
        ] {
            let mut localized_slider = slider.clone();
            localized_slider.title = ctx.tr(title_key).to_string();
            localized_slider.draw(
                canvas,
                DipRect::new(card.x + pad, y, rw, 22.0),
                DipRect::new(card.x + pad, y + 22.0, rw, 30.0),
                theme,
                loc,
            )?;
            y += 56.0;
        }
        draw_separator(canvas, card.x + pad, y + 2.0, rw, theme)?;
        y += 12.0;

        for (title_key, checked, aid) in [
            (
                StringKey::Show_FPS,
                self.show_fps,
                "OverlaySettings.CheckShowFps",
            ),
            (
                StringKey::Show_CPU_Metrics,
                self.show_cpu_metrics,
                "OverlaySettings.SwitchShowCpuMetrics",
            ),
            (
                StringKey::Show_GPU_Metrics,
                self.show_gpu_metrics,
                "OverlaySettings.SwitchShowGpuMetrics",
            ),
            (
                StringKey::Show_Headers,
                self.show_headers,
                "OverlaySettings.SwitchShowHeaders",
            ),
            (
                StringKey::Show_Labels,
                self.show_labels,
                "OverlaySettings.SwitchShowLabels",
            ),
        ] {
            let sw = SettingSwitchRow {
                title: ctx.tr(title_key).to_string(),
                icon_key: None,
                warning_tooltip: None,
                switch: RectangularSwitch {
                    checked,
                    on_text: None,
                    off_text: None,
                    state: Default::default(),
                    automation_id: aid.to_string(),
                },
            };
            sw.draw(canvas, DipRect::new(card.x + pad, y, rw, 28.0), theme, loc)?;
            y += 32.0;
        }
        let mut gap_slider = self.entry_gap_slider.clone();
        gap_slider.title = ctx.tr(StringKey::Gap).to_string();
        gap_slider.draw(
            canvas,
            DipRect::new(card.x + pad, y, rw, 22.0),
            DipRect::new(card.x + pad, y + 22.0, rw, 30.0),
            theme,
            loc,
        )?;
        canvas.pop_clip();
        viewport.draw_scrollbar(canvas, theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_settings_has_12_themes_220_dropdown_and_match_app_fallback() {
        let mut view = OverlaySettingsView::new();
        assert_eq!(view.spec().width_dip, 520);
        assert_eq!(view.spec().min_width_dip, Some(460));
        assert!(view.spec().show_in_taskbar);
        assert_eq!(ALL_OVERLAY_THEMES.len(), 12);
        assert!(view.theme_dropdown.min_dropdown_width >= 220.0);

        view.appearance.saved_opacity = 0.72;
        assert_eq!(view.select_theme_name("Minimal"), OverlayTheme::Minimal);
        assert_eq!(view.appearance.effective_panel_opacity(), 0.0);
        assert_eq!(view.appearance.saved_opacity, 0.72);

        // Unknown theme strictly falls back to MatchApplication.
        assert_eq!(
            view.select_theme_name("UnknownLegacyTheme"),
            OverlayTheme::MatchApplication
        );
        assert_eq!(view.appearance.theme, OverlayTheme::MatchApplication);
        assert_eq!(view.appearance.effective_panel_opacity(), 0.72);
    }

    #[test]
    fn overlay_theme_dropdown_labels_are_localized_across_all_7_locales() {
        let mut view = OverlaySettingsView::new();
        assert_eq!(
            view.theme_dropdown.items[0],
            preysense_i18n::get(Locale::EnUs, StringKey::Match_Application)
        );
        assert!(
            !view
                .theme_dropdown
                .items
                .iter()
                .any(|s| s == "MatchApplication")
        );

        for locale in Locale::ALL {
            let ctx = HwViewContext {
                locale,
                ..Default::default()
            };
            view.sync_locale(&ctx);
            assert_eq!(view.theme_dropdown.items.len(), ALL_OVERLAY_THEMES.len());
            for (idx, &theme) in ALL_OVERLAY_THEMES.iter().enumerate() {
                assert_eq!(
                    view.theme_dropdown.items[idx],
                    overlay_theme_label(theme, &ctx)
                );
                assert!(!view.theme_dropdown.items[idx].is_empty());
            }
            let mut store = UiaTreeStore::new(Default::default(), 1);
            view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 520, 600));
            assert_eq!(
                store.get(2202).and_then(|n| n.value.as_deref()),
                Some(overlay_theme_label(OverlayTheme::MatchApplication, &ctx))
            );
        }
    }
}
