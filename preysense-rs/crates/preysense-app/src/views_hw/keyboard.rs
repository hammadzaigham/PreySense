//! `Lighting.Window` — Unified Lighting Studio (width 940, `ShowInTaskbar = true`).
//!
//! Contracts enforced (`DESIGN.md` §3 & §7):
//! - 128-cell PH16-71 full/TKL + 3/4-zone RGB keyboard canvas (`RgbKeyboardCanvas`).
//! - Primary device tabs (Keyboard, Turbo Key, Cover Logo, Light Bar) with 6 DIP gap.
//! - Secondary workspace tabs (`Lighting`, `Effect Gallery` lazy, `Animations` lazy).
//! - Paint/Erase tools, `ColorWheel` (164×164), `ColorSwatchPicker`, Fill All/Clear,
//!   Auto Color (Rainbow), lightbar gradient & per-LED sync.
//! - **5% brightness slider snap** while **preserving internal 0–100% precision**
//!   (saved values & hardware readbacks are never rounded until user moves slider).
//! - Lazy preview: inactive when hidden/closed, stopping playback immediately.

use std::time::Instant;

use preysense_contracts::LightingRgb;
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, ColorSwatch, ColorSwatchPicker, ColorWheel, KeyboardEditTool,
    RgbKeyboardCanvas, SegmentedTabs, SettingSliderRow, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, Rgba, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};

use crate::automation_ids;
use crate::formatting::snap_lighting_brightness_percent;
use crate::lighting_device_state::{KeyboardEffectKind, keyboard_controls_visibility};
use crate::lighting_editor_state::{
    AnimationFrameState, LightingDeviceTab, LightingEditorState, LightingTool, LightingWorkspaceTab,
};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, LightingTargetDevice, draw_localized_title_bar,
    finish_uia_root, push_close_button_uia, push_uia_node, standard_content_rect,
};

fn to_lighting_target(tab: LightingDeviceTab) -> LightingTargetDevice {
    match tab {
        LightingDeviceTab::Keyboard => LightingTargetDevice::Keyboard,
        LightingDeviceTab::TurboKey => LightingTargetDevice::TurboKey,
        LightingDeviceTab::CoverLogo => LightingTargetDevice::CoverLogo,
        LightingDeviceTab::LightBar => LightingTargetDevice::LightBar,
    }
}

/// View state for `Lighting.Window` (`KeyboardWindow`).
#[derive(Debug)]
pub struct KeyboardLightingView {
    pub title_bar: WindowTitleBar,
    pub editor: LightingEditorState,
    pub keyboard_canvas: RgbKeyboardCanvas,
    pub color_wheel: ColorWheel,
    pub swatch_picker: ColorSwatchPicker,
    pub active_effect: KeyboardEffectKind,
    pub selected_effect_id: String,
    pub keyboard_off: bool,
    pub secondary_off: bool,
    pub sync_all_zones: bool,
    pub sync_all_bar_leds: bool,
    pub auto_color: bool,
    pub random_colors: bool,

    /// Internal 0–100% precision preserved untouched across programmatic loads/readbacks.
    pub keyboard_brightness_internal: u8,
    pub mode_brightness_internal: u8,
    pub per_zone_brightness_internal: [u8; 4],
    pub selected_zone: u8,
    pub secondary_brightness_internal: u8,

    /// Sliders snap user interaction strictly to 5% increments.
    pub keyboard_brightness_slider: SettingSliderRow,
    pub mode_brightness_slider: SettingSliderRow,
    pub zone_brightness_slider: SettingSliderRow,
    pub secondary_brightness_slider: SettingSliderRow,
    pub speed_slider: SettingSliderRow,

    /// Lazy preview lifecycle flag (zero preview work while hidden).
    pub preview_active: bool,
    pub has_lightbar_gradient: bool,
    pending_actions: Vec<HwViewAction>,
}

impl Default for KeyboardLightingView {
    fn default() -> Self {
        Self::new(4, true)
    }
}

impl KeyboardLightingView {
    pub fn new(zone_count: u8, include_numpad: bool) -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::lighting::WINDOW);

        let mut keyboard_brightness_slider =
            SettingSliderRow::lighting_brightness("Brightness", 80.0);
        keyboard_brightness_slider.automation_id = "Lighting.SliderRgbBrightness".to_string();

        let mut mode_brightness_slider = SettingSliderRow::lighting_brightness("Brightness", 80.0);
        mode_brightness_slider.automation_id = "Lighting.SliderKeyboardModeBrightness".to_string();

        let mut zone_brightness_slider =
            SettingSliderRow::lighting_brightness("Zone Brightness", 80.0);
        zone_brightness_slider.automation_id = "Lighting.SliderZoneBrightness".to_string();

        let mut secondary_brightness_slider =
            SettingSliderRow::lighting_brightness("Brightness", 80.0);
        secondary_brightness_slider.automation_id =
            "Lighting.SliderSecondaryBrightness".to_string();

        let mut speed_slider = SettingSliderRow::new("Animation Speed", 1.0, 10.0, 5.0);
        speed_slider.small_change = 1.0;
        speed_slider.large_change = 1.0;
        speed_slider.drag_snap_step = 1.0;
        speed_slider.automation_id = "Lighting.SliderKbdAnimSpeed".to_string();

        let swatch_picker = ColorSwatchPicker {
            columns: 4,
            swatches: vec![
                ColorSwatch {
                    name: "Color 1".into(),
                    color: Rgba::from_rgb(0x00, 0xE5, 0xFF),
                },
                ColorSwatch {
                    name: "Color 2".into(),
                    color: Rgba::from_rgb(0xA7, 0x8B, 0xFA),
                },
                ColorSwatch {
                    name: "Color 3".into(),
                    color: Rgba::from_rgb(0x34, 0xD3, 0x99),
                },
                ColorSwatch {
                    name: "Color 4".into(),
                    color: Rgba::from_rgb(0xF9, 0x73, 0x16),
                },
            ],
            selected_index: 0,
            states: vec![Default::default(); 4],
        };

        Self {
            title_bar,
            editor: LightingEditorState::new(),
            keyboard_canvas: RgbKeyboardCanvas::new(zone_count, include_numpad),
            color_wheel: ColorWheel::default(),
            swatch_picker,
            active_effect: KeyboardEffectKind::StaticColor,
            selected_effect_id: "static".to_string(),
            keyboard_off: false,
            secondary_off: false,
            sync_all_zones: true,
            sync_all_bar_leds: true,
            auto_color: false,
            random_colors: false,
            keyboard_brightness_internal: 80,
            mode_brightness_internal: 80,
            per_zone_brightness_internal: [80; 4],
            selected_zone: 0,
            secondary_brightness_internal: 80,
            keyboard_brightness_slider,
            mode_brightness_slider,
            zone_brightness_slider,
            secondary_brightness_slider,
            speed_slider,
            preview_active: false,
            has_lightbar_gradient: true,
            pending_actions: Vec::new(),
        }
    }

    pub fn set_preview_active(&mut self, active: bool) {
        self.preview_active = active;
        if !active {
            self.editor.playing = false;
        }
    }

    /// Applies an internal/hardware readback brightness **without** rounding to 5%.
    pub fn apply_hardware_brightness_readback(&mut self, percent: u8) {
        let clamped = percent.min(100);
        self.keyboard_brightness_internal = clamped;
        self.keyboard_brightness_slider
            .set_value_from_code(clamped as f64);
    }

    /// Adjusts brightness via the user slider: snaps strictly to 5% increments.
    pub fn drag_keyboard_brightness_to(&mut self, track_rect: DipRect, x: f32, now: Instant) -> u8 {
        let draft = self
            .keyboard_brightness_slider
            .drag_to_x(track_rect, x, now)
            .round() as u8;
        let snapped = snap_lighting_brightness_percent(draft);
        self.keyboard_brightness_internal = snapped;
        snapped
    }

    pub fn release_keyboard_brightness_slider(&mut self) -> Option<u8> {
        let val = self.keyboard_brightness_slider.end_drag()?.round() as u8;
        let snapped = snap_lighting_brightness_percent(val);
        self.keyboard_brightness_internal = snapped;
        self.pending_actions
            .push(HwViewAction::SetLightingBrightness {
                device: LightingTargetDevice::Keyboard,
                percent: snapped,
            });
        Some(snapped)
    }

    pub fn step_keyboard_brightness(&mut self, direction: i32, now: Instant) -> Option<u8> {
        let val = self
            .keyboard_brightness_slider
            .step_by(direction, now, true)?
            .round() as u8;
        let snapped = snap_lighting_brightness_percent(val);
        self.keyboard_brightness_internal = snapped;
        self.pending_actions
            .push(HwViewAction::SetLightingBrightness {
                device: LightingTargetDevice::Keyboard,
                percent: snapped,
            });
        Some(snapped)
    }

    pub fn drag_secondary_brightness_to(
        &mut self,
        track_rect: DipRect,
        x: f32,
        now: Instant,
    ) -> u8 {
        let draft = self
            .secondary_brightness_slider
            .drag_to_x(track_rect, x, now)
            .round() as u8;
        let snapped = snap_lighting_brightness_percent(draft);
        self.secondary_brightness_internal = snapped;
        snapped
    }

    pub fn select_device_tab(&mut self, tab: LightingDeviceTab) {
        self.editor.device_tab = tab;
        if tab != LightingDeviceTab::Keyboard {
            self.editor.playing = false;
        }
    }

    pub fn select_workspace_tab(&mut self, tab: LightingWorkspaceTab) {
        self.editor.select_workspace_tab(tab);
    }

    pub fn set_tool(&mut self, tool: LightingTool) {
        self.editor.tool = tool;
        self.keyboard_canvas.tool = match tool {
            LightingTool::Paint => KeyboardEditTool::Paint,
            LightingTool::Erase => KeyboardEditTool::Erase,
        };
    }

    pub fn click_canvas(&mut self, canvas_rect: DipRect, pt: DipPoint) -> Option<usize> {
        if !self.preview_active {
            return None;
        }
        let color = self.color_wheel.selected;
        let paint = LightingRgb {
            r: color.r,
            g: color.g,
            b: color.b,
        };
        let cell = self.keyboard_canvas.apply_tool_at(canvas_rect, pt, paint)?;
        let action_color = match self.editor.tool {
            LightingTool::Paint => Some(color),
            LightingTool::Erase => None,
        };
        self.pending_actions.push(HwViewAction::PaintCell {
            cell,
            color: action_color,
        });
        Some(cell)
    }

    pub fn fill_all_keys(&mut self) {
        let c = self.color_wheel.selected;
        let frame = [LightingRgb {
            r: c.r,
            g: c.g,
            b: c.b,
        }; 128];
        self.keyboard_canvas.update_live_frame(&frame);
        self.pending_actions.push(HwViewAction::FillAllKeys(c));
    }

    pub fn clear_all_keys(&mut self) {
        let frame = [LightingRgb::BLACK; 128];
        self.keyboard_canvas.update_live_frame(&frame);
        self.pending_actions.push(HwViewAction::ClearAllKeys);
    }

    pub fn set_device_off(&mut self, off: bool) {
        let device = to_lighting_target(self.editor.device_tab);
        if device == LightingTargetDevice::Keyboard {
            self.keyboard_off = off;
        } else {
            self.secondary_off = off;
        }
        self.pending_actions
            .push(HwViewAction::SetLightingOff { device, off });
    }

    pub fn open_lighting_settings(&mut self) {
        self.pending_actions
            .push(HwViewAction::OpenWindow(WindowSurfaceId::LightingSettings));
    }

    pub fn add_animation_frame(&mut self) {
        self.editor.add_frame(AnimationFrameState {
            hold_ms: 250,
            fade_ms: 80,
            cells: vec![[0; 3]; 128],
        });
        self.pending_actions
            .push(HwViewAction::CommitAnimationFrames);
    }

    pub fn visibility(&self) -> crate::lighting_device_state::LightingControlsVisibility {
        keyboard_controls_visibility(self.active_effect, self.sync_all_zones, self.auto_color)
    }
}

impl HwViewSurface for KeyboardLightingView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Keyboard
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Lighting).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let mut h = SpacingTokens::TITLE_BAR_HEIGHT + 8.0;
        h += 48.0; // primary device tabs
        if self.editor.device_tab == LightingDeviceTab::Keyboard {
            h += 36.0; // secondary workspace underline tabs
            h += match self.editor.workspace_tab {
                LightingWorkspaceTab::Lighting => 560.0,
                LightingWorkspaceTab::EffectGallery => 480.0,
                LightingWorkspaceTab::Animations => 580.0,
            };
        } else {
            h += 390.0; // secondary device editor
        }
        h.min(ctx.max_work_height_dip())
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn on_hidden(&mut self) {
        self.set_preview_active(false);
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1501;
        let mut children = Vec::new();
        push_uia_node(
            store,
            root_id,
            &mut children,
            1502,
            "Lighting.BtnSettings",
            ctx.tr(StringKey::Lighting_Settings),
            UiaControlKind::Button,
            origin_px,
            true,
            None,
            None,
            None,
            None,
        );
        for (idx, (id, key, tab)) in [
            (
                "Lighting.TabLighting",
                StringKey::Lighting,
                LightingWorkspaceTab::Lighting,
            ),
            (
                "Lighting.TabGallery",
                StringKey::Lighting_Tab_Gallery,
                LightingWorkspaceTab::EffectGallery,
            ),
            (
                "Lighting.TabAnimations",
                StringKey::Lighting_Tab_Animations,
                LightingWorkspaceTab::Animations,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1510 + idx as u64,
                id,
                ctx.tr(key),
                UiaControlKind::TabItem,
                origin_px,
                self.editor.device_tab == LightingDeviceTab::Keyboard,
                None,
                None,
                None,
                Some(self.editor.workspace_tab == tab),
            );
        }
        push_uia_node(
            store,
            root_id,
            &mut children,
            1520,
            "Lighting.BtnPaint",
            ctx.tr(StringKey::Lighting_Paint),
            UiaControlKind::Button,
            origin_px,
            true,
            None,
            Some(self.editor.tool == LightingTool::Paint),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1521,
            "Lighting.BtnErase",
            ctx.tr(StringKey::Lighting_Erase),
            UiaControlKind::Button,
            origin_px,
            true,
            None,
            Some(self.editor.tool == LightingTool::Erase),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1522,
            "Lighting.BtnKeyboardOff",
            ctx.tr(StringKey::Lighting_Keyboard_Off),
            UiaControlKind::CheckBox,
            origin_px,
            true,
            None,
            Some(self.keyboard_off),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1523,
            "Lighting.SliderRgbBrightness",
            ctx.tr(StringKey::Brightness),
            UiaControlKind::Slider,
            origin_px,
            true,
            Some(format!("{}%", self.keyboard_brightness_internal)),
            None,
            Some(UiaRangeState {
                value: self.keyboard_brightness_slider.draft_value,
                min: 0.0,
                max: 100.0,
                small_change: 5.0,
                large_change: 5.0,
            }),
            None,
        );
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::lighting::WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::lighting::WINDOW,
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
            ctx.tr(StringKey::Lighting),
        )?;

        // Primary device tabs (6 DIP gap)
        let dev_tabs = SegmentedTabs::lighting_device_tabs(vec![
            ctx.tr(StringKey::Keyboard).to_string(),
            "Turbo Key".to_string(),
            ctx.tr(StringKey::Cover_Logo).to_string(),
            "Light Bar".to_string(),
        ]);
        let mut dt = dev_tabs;
        dt.selected_index = match self.editor.device_tab {
            LightingDeviceTab::Keyboard => 0,
            LightingDeviceTab::TurboKey => 1,
            LightingDeviceTab::CoverLogo => 2,
            LightingDeviceTab::LightBar => 3,
        };
        let dt_rect = standard_content_rect(bounds, bar.bottom() + 6.0, 38.0);
        dt.draw(canvas, dt_rect, theme, loc)?;

        let mut y = dt_rect.bottom() + 8.0;
        if self.editor.device_tab == LightingDeviceTab::Keyboard {
            let ws_tabs = SegmentedTabs {
                labels: vec![
                    ctx.tr(StringKey::Lighting).to_string(),
                    ctx.tr(StringKey::Lighting_Tab_Gallery).to_string(),
                    ctx.tr(StringKey::Lighting_Tab_Animations).to_string(),
                ],
                selected_index: match self.editor.workspace_tab {
                    LightingWorkspaceTab::Lighting => 0,
                    LightingWorkspaceTab::EffectGallery => 1,
                    LightingWorkspaceTab::Animations => 2,
                },
                gap_dip: 4.0,
                states: vec![Default::default(); 3],
            };
            let ws_rect = standard_content_rect(bounds, y, 32.0);
            ws_tabs.draw(canvas, ws_rect, theme, loc)?;
            y = ws_rect.bottom() + 8.0;

            let deck = standard_content_rect(bounds, y, 270.0);
            canvas.fill_rounded_rect(deck, RadiiTokens::CARD, theme.card_bg)?;
            let inner = DipRect::new(
                deck.x + pad,
                deck.y + pad,
                deck.width - pad * 2.0,
                deck.height - pad * 2.0,
            );
            self.keyboard_canvas.draw(canvas, inner, theme, loc)?;
            y = deck.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;

            let vis = self.visibility();
            let col_gap = 10.0_f32;
            let total_w = bounds.width - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal();
            let left_w = if vis.show_colors_section {
                (total_w - col_gap) * 0.5
            } else {
                total_w
            };
            let left_card = standard_content_rect(bounds, y, 230.0);
            let left_card = DipRect::new(left_card.x, left_card.y, left_w, left_card.height);
            canvas.fill_rounded_rect(left_card, RadiiTokens::CARD, theme.card_bg)?;
            let rw = left_card.width - pad * 2.0;
            self.keyboard_brightness_slider.draw(
                canvas,
                DipRect::new(left_card.x + pad, left_card.y + pad, rw, 22.0),
                DipRect::new(left_card.x + pad, left_card.y + pad + 22.0, rw, 30.0),
                theme,
                loc,
            )?;
            if vis.show_speed_slider {
                self.speed_slider.draw(
                    canvas,
                    DipRect::new(left_card.x + pad, left_card.y + pad + 60.0, rw, 22.0),
                    DipRect::new(left_card.x + pad, left_card.y + pad + 82.0, rw, 30.0),
                    theme,
                    loc,
                )?;
            }

            if vis.show_colors_section {
                let right_card = DipRect::new(
                    left_card.right() + col_gap,
                    left_card.y,
                    total_w - left_w - col_gap,
                    left_card.height,
                );
                canvas.fill_rounded_rect(right_card, RadiiTokens::CARD, theme.card_bg)?;
                if vis.show_color_wheel {
                    let wr = DipRect::new(
                        right_card.center_x() - ColorWheel::SIZE_DIP * 0.5,
                        right_card.y + pad,
                        ColorWheel::SIZE_DIP,
                        ColorWheel::SIZE_DIP,
                    );
                    canvas.stroke_ellipse(
                        DipPoint::new(wr.center_x(), wr.center_y()),
                        ColorWheel::radius(wr),
                        ColorWheel::radius(wr),
                        theme.border_main,
                        2.0,
                    )?;
                    self.color_wheel.draw_thumb(canvas, wr)?;
                }
                if vis.show_fill_and_clear {
                    let btn_w = (right_card.width - pad * 2.0 - 8.0) * 0.5;
                    let fill_btn = Button::new("Fill All", ButtonVariant::Standard);
                    fill_btn.draw(
                        canvas,
                        DipRect::new(right_card.x + pad, right_card.bottom() - 42.0, btn_w, 30.0),
                        theme,
                        loc,
                    )?;
                    let clear_btn = Button::new("Clear", ButtonVariant::Standard);
                    clear_btn.draw(
                        canvas,
                        DipRect::new(
                            right_card.x + pad + btn_w + 8.0,
                            right_card.bottom() - 42.0,
                            btn_w,
                            30.0,
                        ),
                        theme,
                        loc,
                    )?;
                }
            }
        } else {
            let card = standard_content_rect(bounds, y, 220.0);
            canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
            let fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_SECTION,
                TextWeight::SemiBold,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center);
            canvas.draw_text(
                &format!("{:?}", self.editor.device_tab),
                DipRect::new(card.x + pad, card.y + pad, card.width - pad * 2.0, 22.0),
                &fmt,
                theme.text_primary,
                None,
            )?;
            let rw = card.width - pad * 2.0;
            self.secondary_brightness_slider.draw(
                canvas,
                DipRect::new(card.x + pad, card.y + pad + 34.0, rw, 22.0),
                DipRect::new(card.x + pad, card.y + pad + 56.0, rw, 30.0),
                theme,
                loc,
            )?;
            if self.editor.device_tab == LightingDeviceTab::LightBar && self.has_lightbar_gradient {
                let gbtn = Button::new(
                    ctx.tr(StringKey::Lighting_Fill_Gradient),
                    ButtonVariant::Standard,
                );
                gbtn.draw(
                    canvas,
                    DipRect::new(card.x + pad, card.bottom() - 42.0, rw, 32.0),
                    theme,
                    loc,
                )?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_internal_0_100_precision_and_snaps_slider_to_5_percent() {
        let mut view = KeyboardLightingView::new(4, true);
        assert_eq!(view.spec().width_dip, 940);
        assert!(view.spec().show_in_taskbar);
        assert_eq!(view.spec().automation_id, automation_ids::lighting::WINDOW);

        // Internal hardware readback of 37% MUST NOT be rounded!
        view.apply_hardware_brightness_readback(37);
        assert_eq!(view.keyboard_brightness_internal, 37);

        // User dragging slider snaps strictly to 5% increments.
        let now = Instant::now();
        let track = DipRect::new(0.0, 0.0, 230.0, 30.0);
        let snapped = view.drag_keyboard_brightness_to(track, 15.0 + 200.0 * 0.37, now);
        assert_eq!(snapped % 5, 0);
        let committed = view.release_keyboard_brightness_slider().unwrap();
        assert_eq!(committed % 5, 0);
        assert!(view.drain_actions().iter().any(|a| matches!(
            a,
            HwViewAction::SetLightingBrightness {
                device: LightingTargetDevice::Keyboard,
                percent
            } if *percent == committed
        )));
    }

    #[test]
    fn lazy_preview_and_workspace_tabs_stop_playback_on_hide() {
        let mut view = KeyboardLightingView::new(4, false);
        assert!(!view.editor.gallery_initialized);
        assert!(!view.editor.animations_initialized);
        view.set_preview_active(true);
        view.select_workspace_tab(LightingWorkspaceTab::Animations);
        assert!(view.editor.animations_initialized);
        view.add_animation_frame();
        view.editor.playing = true;
        view.on_hidden();
        assert!(!view.preview_active);
        assert!(!view.editor.playing);
    }
}
