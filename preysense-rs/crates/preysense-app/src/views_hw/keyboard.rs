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
    RectangularSwitch, RgbKeyboardCanvas, SearchBox, SegmentedTabs, SettingDropdownRow,
    SettingSliderRow, SettingSwitchRow, ThemedIcon, WindowTitleBar,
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
use super::secondary_device_preview::{
    SECONDARY_PREVIEW_HEIGHT_DIP, SecondaryDevicePreview, SecondaryDevicePreviewKind,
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
    pub secondary_off_by_device: [bool; 3],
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
    pub secondary_preview: SecondaryDevicePreview,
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

        let brightness = preysense_i18n::get(preysense_i18n::Locale::EnUs, StringKey::Brightness);
        let mut keyboard_brightness_slider =
            SettingSliderRow::lighting_brightness(brightness, 80.0);
        keyboard_brightness_slider.automation_id = "Lighting.SliderRgbBrightness".to_string();

        let mut mode_brightness_slider = SettingSliderRow::lighting_brightness(brightness, 80.0);
        mode_brightness_slider.automation_id = "Lighting.SliderKeyboardModeBrightness".to_string();

        let mut zone_brightness_slider =
            SettingSliderRow::lighting_brightness("Zone Brightness", 80.0);
        zone_brightness_slider.automation_id = "Lighting.SliderZoneBrightness".to_string();

        let mut secondary_brightness_slider =
            SettingSliderRow::lighting_brightness(brightness, 80.0);
        secondary_brightness_slider.automation_id =
            "Lighting.SliderSecondaryBrightness".to_string();

        let mut speed_slider = SettingSliderRow::new(
            preysense_i18n::get(preysense_i18n::Locale::EnUs, StringKey::Animation_Speed),
            1.0,
            10.0,
            5.0,
        );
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
            secondary_off_by_device: [false; 3],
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
            secondary_preview: SecondaryDevicePreview::new(),
            pending_actions: Vec::new(),
        }
    }

    pub fn set_preview_active(&mut self, active: bool) {
        self.preview_active = active;
        if !active {
            self.editor.playing = false;
            self.secondary_preview.release_preview_state();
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

    fn secondary_device_index(tab: LightingDeviceTab) -> Option<usize> {
        match tab {
            LightingDeviceTab::Keyboard => None,
            LightingDeviceTab::TurboKey => Some(0),
            LightingDeviceTab::CoverLogo => Some(1),
            LightingDeviceTab::LightBar => Some(2),
        }
    }

    pub fn is_current_device_off(&self) -> bool {
        match Self::secondary_device_index(self.editor.device_tab) {
            None => self.keyboard_off,
            Some(idx) => self.secondary_off_by_device[idx],
        }
    }

    pub fn select_device_tab(&mut self, tab: LightingDeviceTab) {
        self.editor.device_tab = tab;
        if let Some(idx) = Self::secondary_device_index(tab) {
            self.secondary_off = self.secondary_off_by_device[idx];
        }
        match tab {
            LightingDeviceTab::Keyboard => {
                self.secondary_preview.release_preview_state();
            }
            LightingDeviceTab::TurboKey
            | LightingDeviceTab::CoverLogo
            | LightingDeviceTab::LightBar => {
                let next_kind = match tab {
                    LightingDeviceTab::TurboKey => SecondaryDevicePreviewKind::TurboKey,
                    LightingDeviceTab::CoverLogo => SecondaryDevicePreviewKind::CoverLogo,
                    LightingDeviceTab::LightBar => SecondaryDevicePreviewKind::LightBar,
                    LightingDeviceTab::Keyboard => unreachable!(),
                };
                if self.secondary_preview.device_kind != next_kind {
                    self.secondary_preview.release_preview_state();
                    self.secondary_preview.device_kind = next_kind;
                }
            }
        }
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
        if let Some(idx) = Self::secondary_device_index(self.editor.device_tab) {
            self.secondary_off_by_device[idx] = off;
            self.secondary_off = off;
        } else {
            self.keyboard_off = off;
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
        let (off_id, off_checked) = if self.editor.device_tab == LightingDeviceTab::Keyboard {
            ("Lighting.BtnKeyboardOff", self.keyboard_off)
        } else {
            ("Lighting.BtnSecondaryOff", self.is_current_device_off())
        };
        push_uia_node(
            store,
            root_id,
            &mut children,
            1522,
            off_id,
            ctx.tr(StringKey::Lighting_Keyboard_Off),
            UiaControlKind::CheckBox,
            origin_px,
            true,
            None,
            Some(off_checked),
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
        // Compact Lighting Settings gear button matching C# KeyboardWindow title bar.
        let gear_rect = DipRect::new(
            bar.right() - SpacingTokens::CLOSE_BUTTON_WIDTH - 10.0 - 15.0,
            bar.center_y() - 7.5,
            15.0,
            15.0,
        );
        ThemedIcon::stroke("Lucide.Settings").draw(canvas, gear_rect, theme.text_secondary)?;

        // Primary device tabs (6 DIP gap)
        let dev_tabs = SegmentedTabs::lighting_device_tabs(vec![
            ctx.tr(StringKey::Keyboard).to_string(),
            ctx.tr(StringKey::Turbo_Key).to_string(),
            ctx.tr(StringKey::Cover_Logo).to_string(),
            ctx.tr(StringKey::Dynamic_Bar).to_string(),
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

            match self.editor.workspace_tab {
                LightingWorkspaceTab::Lighting => {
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
                    let left_card =
                        DipRect::new(left_card.x, left_card.y, left_w, left_card.height);
                    canvas.fill_rounded_rect(left_card, RadiiTokens::CARD, theme.card_bg)?;
                    let rw = left_card.width - pad * 2.0;
                    let effect_label = match self.active_effect {
                        KeyboardEffectKind::StaticColor => "Static Color",
                        KeyboardEffectKind::RippleAcross => "Ripple",
                        KeyboardEffectKind::ZoneFlash => "Zone Flash",
                        KeyboardEffectKind::TypingReactive => "Typing",
                        KeyboardEffectKind::MusicReactive => "Music",
                        KeyboardEffectKind::StandardAnimated { .. } => "Animated",
                        KeyboardEffectKind::HardwareNative { .. } => "Hardware",
                    };
                    SettingDropdownRow {
                        title: ctx.tr(StringKey::Effect).to_string(),
                        state_text: effect_label.to_string(),
                        is_overridden: false,
                        items: vec![effect_label.to_string()],
                        selected_index: 0,
                        min_dropdown_width: 150.0,
                        popup_open: false,
                        can_reset: false,
                        state: Default::default(),
                        automation_id: "Lighting.ComboEffect".to_string(),
                    }
                    .draw(
                        canvas,
                        DipRect::new(left_card.x + pad, left_card.y + pad, rw, 30.0),
                        theme,
                        loc,
                    )?;
                    let mut b_slider = self.keyboard_brightness_slider.clone();
                    b_slider.title = ctx.tr(StringKey::Brightness).to_string();
                    b_slider.draw(
                        canvas,
                        DipRect::new(left_card.x + pad, left_card.y + pad + 42.0, rw, 22.0),
                        DipRect::new(left_card.x + pad, left_card.y + pad + 64.0, rw, 30.0),
                        theme,
                        loc,
                    )?;
                    if vis.show_speed_slider {
                        let mut s_slider = self.speed_slider.clone();
                        s_slider.title = ctx.tr(StringKey::Animation_Speed).to_string();
                        s_slider.draw(
                            canvas,
                            DipRect::new(left_card.x + pad, left_card.y + pad + 102.0, rw, 22.0),
                            DipRect::new(left_card.x + pad, left_card.y + pad + 124.0, rw, 30.0),
                            theme,
                            loc,
                        )?;
                    }
                    SettingDropdownRow {
                        title: ctx.tr(StringKey::Lighting_Typing_Overlay).to_string(),
                        state_text: ctx.tr(StringKey::None).to_string(),
                        is_overridden: false,
                        items: vec![ctx.tr(StringKey::None).to_string()],
                        selected_index: 0,
                        min_dropdown_width: 150.0,
                        popup_open: false,
                        can_reset: false,
                        state: Default::default(),
                        automation_id: "Lighting.ComboTypingOverlay".to_string(),
                    }
                    .draw(
                        canvas,
                        DipRect::new(left_card.x + pad, left_card.bottom() - pad - 68.0, rw, 30.0),
                        theme,
                        loc,
                    )?;
                    SettingSwitchRow {
                        title: ctx.tr(StringKey::Lighting_Keyboard_Off).to_string(),
                        icon_key: Some("Lucide.Power"),
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: self.keyboard_off,
                            on_text: None,
                            off_text: None,
                            state: Default::default(),
                            automation_id: "Lighting.BtnKeyboardOff".to_string(),
                        },
                    }
                    .draw(
                        canvas,
                        DipRect::new(left_card.x + pad, left_card.bottom() - pad - 30.0, rw, 30.0),
                        theme,
                        loc,
                    )?;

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
                            canvas.draw_color_wheel(wr, ColorWheel::radius(wr))?;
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
                            let fill_btn = Button::new(
                                ctx.tr(StringKey::Lighting_Fill_All),
                                ButtonVariant::Standard,
                            );
                            fill_btn.draw(
                                canvas,
                                DipRect::new(
                                    right_card.x + pad,
                                    right_card.bottom() - 42.0,
                                    btn_w,
                                    30.0,
                                ),
                                theme,
                                loc,
                            )?;
                            let clear_btn = Button::new(
                                ctx.tr(StringKey::Lighting_Clear_All),
                                ButtonVariant::Standard,
                            );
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
                }
                LightingWorkspaceTab::EffectGallery => {
                    let toolbar = standard_content_rect(bounds, y, 54.0);
                    canvas.fill_rounded_rect(toolbar, RadiiTokens::CARD, theme.card_bg)?;
                    let search = SearchBox::new(ctx.tr(StringKey::Lighting_Search_Effects));
                    let search_w = (toolbar.width - pad * 2.0 - 180.0 - 116.0 - 16.0).max(160.0);
                    search.draw(
                        canvas,
                        DipRect::new(toolbar.x + pad, toolbar.y + 10.0, search_w, 34.0),
                        theme,
                        loc,
                    )?;
                    let cat_tabs = SegmentedTabs {
                        labels: vec![
                            ctx.tr(StringKey::All).to_string(),
                            ctx.tr(StringKey::Favorites).to_string(),
                        ],
                        selected_index: 0,
                        gap_dip: 4.0,
                        states: vec![Default::default(); 2],
                    };
                    cat_tabs.draw(
                        canvas,
                        DipRect::new(
                            toolbar.x + pad + search_w + 8.0,
                            toolbar.y + 8.0,
                            180.0,
                            38.0,
                        ),
                        theme,
                        loc,
                    )?;
                    let mut customize = Button::new(
                        ctx.tr(StringKey::Lighting_Customize),
                        ButtonVariant::Standard,
                    );
                    customize.icon_key = Some("Lucide.SlidersHorizontal");
                    customize.draw(
                        canvas,
                        DipRect::new(toolbar.right() - pad - 116.0, toolbar.y + 10.0, 116.0, 34.0),
                        theme,
                        loc,
                    )?;
                    y = toolbar.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;

                    let grid_card = standard_content_rect(bounds, y, 404.0);
                    canvas.fill_rounded_rect(grid_card, RadiiTokens::CARD, theme.card_bg)?;
                    let gallery_items = [
                        (
                            "wave",
                            StringKey::Lighting_Fx_wave,
                            StringKey::Lighting_Tag_Hardware,
                        ),
                        (
                            "breathing",
                            StringKey::Lighting_Fx_breathing,
                            StringKey::Lighting_Tag_Hardware,
                        ),
                        (
                            "neon_pulse",
                            StringKey::Neon_Pulse,
                            StringKey::Lighting_Tag_Hardware,
                        ),
                        (
                            "cyber_neon",
                            StringKey::Cyber_Neon,
                            StringKey::Lighting_Tag_Hardware,
                        ),
                        (
                            "starlight",
                            StringKey::Starlight,
                            StringKey::Lighting_Tag_Hardware,
                        ),
                        (
                            "fire_ice",
                            StringKey::Fire_Ice,
                            StringKey::Lighting_Tag_Hardware,
                        ),
                        (
                            "lightning_storm",
                            StringKey::Lightning_Storm,
                            StringKey::Lighting_Tag_Typing,
                        ),
                        (
                            "cylon_scanner",
                            StringKey::Cylon_Scanner,
                            StringKey::Lighting_Tag_Music,
                        ),
                    ];
                    let cols = 4usize;
                    let gap = 12.0_f32;
                    let inner_w = grid_card.width - pad * 2.0;
                    let tile_w = ((inner_w - gap * (cols - 1) as f32) / cols as f32).max(80.0);
                    let tile_h = 176.0_f32;
                    let title_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_SECTION,
                        TextWeight::SemiBold,
                        loc,
                    )
                    .with_align(TextAlign::Leading, VerticalAlign::Center)
                    .with_ellipsis(true);
                    let tag_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_CAPTION,
                        TextWeight::Normal,
                        loc,
                    )
                    .with_align(TextAlign::Leading, VerticalAlign::Center)
                    .with_ellipsis(true);

                    for (idx, (id, name_key, tag_key)) in gallery_items.iter().enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let tile = DipRect::new(
                            grid_card.x + pad + col as f32 * (tile_w + gap),
                            grid_card.y + pad + row as f32 * (tile_h + gap),
                            tile_w,
                            tile_h,
                        );
                        canvas.fill_rounded_rect(
                            tile,
                            RadiiTokens::CARD,
                            theme.elevated_card_bg,
                        )?;
                        let is_selected = self.selected_effect_id == *id;
                        if is_selected {
                            canvas.stroke_rounded_rect(
                                tile,
                                RadiiTokens::CARD,
                                theme.accent,
                                2.0,
                            )?;
                        }
                        let preview =
                            DipRect::new(tile.x + 10.0, tile.y + 10.0, tile.width - 20.0, 96.0);
                        canvas.fill_rounded_rect(preview, RadiiTokens::CONTROL, theme.card_bg)?;
                        let accent_bar = DipRect::new(
                            preview.x + 12.0,
                            preview.center_y() - 3.0,
                            (preview.width - 24.0).max(0.0),
                            6.0,
                        );
                        let bar_color = if is_selected {
                            theme.accent
                        } else {
                            theme.border_main
                        };
                        canvas.fill_rounded_rect(accent_bar, 3.0, bar_color)?;
                        ThemedIcon::stroke("Lucide.Star").draw(
                            canvas,
                            DipRect::new(tile.right() - 28.0, tile.y + 116.0, 14.0, 14.0),
                            theme.text_muted,
                        )?;
                        canvas.draw_text(
                            ctx.tr(*name_key),
                            DipRect::new(tile.x + 10.0, tile.y + 112.0, tile.width - 42.0, 22.0),
                            &title_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        canvas.draw_text(
                            ctx.tr(*tag_key),
                            DipRect::new(tile.x + 10.0, tile.y + 136.0, tile.width - 20.0, 18.0),
                            &tag_fmt,
                            theme.text_secondary,
                            None,
                        )?;
                    }
                }
                LightingWorkspaceTab::Animations => {
                    if self.editor.frames.is_empty() {
                        let empty_card = standard_content_rect(bounds, y, 420.0);
                        canvas.fill_rounded_rect(empty_card, RadiiTokens::CARD, theme.card_bg)?;
                        ThemedIcon::stroke("Lucide.Sparkles").draw(
                            canvas,
                            DipRect::new(
                                empty_card.center_x() - 18.0,
                                empty_card.center_y() - 56.0,
                                36.0,
                                36.0,
                            ),
                            theme.accent,
                        )?;
                        let empty_fmt = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_TITLE,
                            TextWeight::SemiBold,
                            loc,
                        )
                        .with_align(TextAlign::Center, VerticalAlign::Center);
                        canvas.draw_text(
                            ctx.tr(StringKey::Lighting_Anim_Empty_Title),
                            DipRect::new(
                                empty_card.x + 24.0,
                                empty_card.center_y() - 10.0,
                                empty_card.width - 48.0,
                                28.0,
                            ),
                            &empty_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        let btn_w = 136.0_f32;
                        let gap = 8.0_f32;
                        let start_x = empty_card.center_x() - (btn_w * 3.0 + gap * 2.0) * 0.5;
                        let btn_y = empty_card.center_y() + 30.0;
                        let mut new_btn = Button::primary(ctx.tr(StringKey::Lighting_Anim_New));
                        new_btn.icon_key = Some("Lucide.Plus");
                        new_btn.draw(
                            canvas,
                            DipRect::new(start_x, btn_y, btn_w, 34.0),
                            theme,
                            loc,
                        )?;
                        let starter_btn = Button::new(
                            ctx.tr(StringKey::Lighting_Anim_From_Starter),
                            ButtonVariant::Standard,
                        );
                        starter_btn.draw(
                            canvas,
                            DipRect::new(start_x + btn_w + gap, btn_y, btn_w, 34.0),
                            theme,
                            loc,
                        )?;
                        let import_btn =
                            Button::new(ctx.tr(StringKey::Import), ButtonVariant::Standard);
                        import_btn.draw(
                            canvas,
                            DipRect::new(start_x + (btn_w + gap) * 2.0, btn_y, btn_w, 34.0),
                            theme,
                            loc,
                        )?;
                    } else {
                        let doc_bar = standard_content_rect(bounds, y, 44.0);
                        canvas.fill_rounded_rect(doc_bar, RadiiTokens::CARD, theme.card_bg)?;
                        let mut bx = doc_bar.x + pad;
                        for (label_key, icon_key, primary) in [
                            (StringKey::Lighting_Anim_New, "Lucide.Plus", false),
                            (StringKey::Lighting_Anim_Undo, "Lucide.Undo2", false),
                            (StringKey::Lighting_Anim_Redo, "Lucide.Redo2", false),
                            (
                                if self.editor.playing {
                                    StringKey::Lighting_Pause
                                } else {
                                    StringKey::Lighting_Anim_Play
                                },
                                if self.editor.playing {
                                    "Lucide.Pause"
                                } else {
                                    "Lucide.Play"
                                },
                                true,
                            ),
                            (StringKey::Lighting_Paint, "Lucide.Paintbrush", false),
                            (StringKey::Lighting_Erase, "Lucide.Eraser", false),
                        ] {
                            let mut btn = Button::new(
                                ctx.tr(label_key),
                                if primary {
                                    ButtonVariant::Primary
                                } else {
                                    ButtonVariant::Standard
                                },
                            );
                            btn.icon_key = Some(icon_key);
                            btn.draw(
                                canvas,
                                DipRect::new(bx, doc_bar.y + 5.0, 108.0, 34.0),
                                theme,
                                loc,
                            )?;
                            bx += 116.0;
                        }
                        y = doc_bar.bottom() + 8.0;

                        let deck = standard_content_rect(bounds, y, 224.0);
                        canvas.fill_rounded_rect(deck, RadiiTokens::CARD, theme.card_bg)?;
                        self.keyboard_canvas.draw(
                            canvas,
                            DipRect::new(
                                deck.x + pad,
                                deck.y + pad,
                                deck.width - pad * 2.0,
                                deck.height - pad * 2.0,
                            ),
                            theme,
                            loc,
                        )?;
                        y = deck.bottom() + 8.0;

                        let strip = standard_content_rect(bounds, y, 92.0);
                        canvas.fill_rounded_rect(strip, RadiiTokens::CARD, theme.card_bg)?;
                        let cap_fmt = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_CAPTION,
                            TextWeight::Medium,
                            loc,
                        )
                        .with_tabular(true)
                        .with_align(TextAlign::Center, VerticalAlign::Center);
                        let max_thumbs =
                            ((strip.width - pad * 2.0 - 120.0) / 86.0).floor().max(1.0) as usize;
                        for (i, frame) in self.editor.frames.iter().take(max_thumbs).enumerate() {
                            let tr = DipRect::new(
                                strip.x + pad + i as f32 * 86.0,
                                strip.y + 12.0,
                                78.0,
                                68.0,
                            );
                            canvas.fill_rounded_rect(
                                tr,
                                RadiiTokens::CONTROL,
                                theme.elevated_card_bg,
                            )?;
                            if i == self.editor.selected_frame {
                                canvas.stroke_rounded_rect(
                                    tr,
                                    RadiiTokens::CONTROL,
                                    theme.accent,
                                    2.0,
                                )?;
                            }
                            canvas.draw_text(
                                &format!("#{}\n{} ms", i + 1, frame.hold_ms),
                                tr,
                                &cap_fmt,
                                theme.text_primary,
                                None,
                            )?;
                        }
                        for (i, (icon_key, tip_key)) in [
                            ("Lucide.Plus", StringKey::Lighting_Anim_New_Frame),
                            ("Lucide.Copy", StringKey::Lighting_Anim_Duplicate),
                            ("Lucide.Trash2", StringKey::Lighting_Anim_Delete_Frame),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let mut btn = Button::new("", ButtonVariant::IconOnly);
                            btn.icon_key = Some(icon_key);
                            btn.tooltip = Some(ctx.tr(tip_key).to_string());
                            btn.draw(
                                canvas,
                                DipRect::new(
                                    strip.right() - pad - 104.0 + i as f32 * 36.0,
                                    strip.center_y() - 16.0,
                                    32.0,
                                    32.0,
                                ),
                                theme,
                                loc,
                            )?;
                        }
                        y = strip.bottom() + 8.0;

                        let total_w =
                            bounds.width - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal();
                        let col_gap = 10.0_f32;
                        let half_w = (total_w - col_gap) * 0.5;
                        let left_card = standard_content_rect(bounds, y, 168.0);
                        let left_card =
                            DipRect::new(left_card.x, left_card.y, half_w, left_card.height);
                        let right_card = DipRect::new(
                            left_card.right() + col_gap,
                            left_card.y,
                            total_w - half_w - col_gap,
                            left_card.height,
                        );
                        canvas.fill_rounded_rect(left_card, RadiiTokens::CARD, theme.card_bg)?;
                        canvas.fill_rounded_rect(right_card, RadiiTokens::CARD, theme.card_bg)?;

                        let sec_fmt = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_SECTION,
                            TextWeight::SemiBold,
                            loc,
                        )
                        .with_align(TextAlign::Leading, VerticalAlign::Center)
                        .with_ellipsis(true);
                        let body_fmt = TextFormatKey::new(
                            TypographyTokens::FONT_FAMILY,
                            TypographyTokens::FONT_SIZE_BODY,
                            TextWeight::Normal,
                            loc,
                        )
                        .with_tabular(true)
                        .with_align(TextAlign::Leading, VerticalAlign::Center)
                        .with_ellipsis(true);
                        let sel_idx = self.editor.selected_frame.min(self.editor.frames.len() - 1);
                        let sel = &self.editor.frames[sel_idx];
                        canvas.draw_text(
                            ctx.tr(StringKey::Lighting_Anim_Selected_Frame),
                            DipRect::new(
                                left_card.x + pad,
                                left_card.y + pad,
                                left_card.width - pad * 2.0,
                                22.0,
                            ),
                            &sec_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        let summary = preysense_i18n::format_key(
                            ctx.locale,
                            StringKey::Lighting_Anim_Frame_0_of_1,
                            &[
                                &(sel_idx + 1).to_string(),
                                &self.editor.frames.len().to_string(),
                            ],
                        );
                        canvas.draw_text(
                            &summary,
                            DipRect::new(
                                left_card.x + pad,
                                left_card.y + pad + 26.0,
                                left_card.width - pad * 2.0,
                                20.0,
                            ),
                            &body_fmt,
                            theme.text_secondary,
                            None,
                        )?;
                        let timing = format!(
                            "{}: {:.2}s   {}: {:.2}s",
                            ctx.tr(StringKey::Lighting_Anim_Hold_Seconds),
                            sel.hold_ms as f32 / 1000.0,
                            ctx.tr(StringKey::Lighting_Anim_Fade_Seconds),
                            sel.fade_ms as f32 / 1000.0,
                        );
                        canvas.draw_text(
                            &timing,
                            DipRect::new(
                                left_card.x + pad,
                                left_card.y + pad + 52.0,
                                left_card.width - pad * 2.0,
                                22.0,
                            ),
                            &body_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        let half_btn = (left_card.width - pad * 2.0 - 8.0) * 0.5;
                        Button::new(
                            ctx.tr(StringKey::Lighting_Anim_Move_Earlier),
                            ButtonVariant::Standard,
                        )
                        .draw(
                            canvas,
                            DipRect::new(
                                left_card.x + pad,
                                left_card.bottom() - 78.0,
                                half_btn,
                                30.0,
                            ),
                            theme,
                            loc,
                        )?;
                        Button::new(
                            ctx.tr(StringKey::Lighting_Anim_Move_Later),
                            ButtonVariant::Standard,
                        )
                        .draw(
                            canvas,
                            DipRect::new(
                                left_card.x + pad + half_btn + 8.0,
                                left_card.bottom() - 78.0,
                                half_btn,
                                30.0,
                            ),
                            theme,
                            loc,
                        )?;
                        Button::new(
                            ctx.tr(StringKey::Lighting_Anim_Apply_Times_All),
                            ButtonVariant::Standard,
                        )
                        .draw(
                            canvas,
                            DipRect::new(
                                left_card.x + pad,
                                left_card.bottom() - 40.0,
                                left_card.width - pad * 2.0,
                                30.0,
                            ),
                            theme,
                            loc,
                        )?;

                        canvas.draw_text(
                            ctx.tr(StringKey::Lighting_Anim_Brush),
                            DipRect::new(
                                right_card.x + pad,
                                right_card.y + pad,
                                right_card.width - pad * 2.0,
                                22.0,
                            ),
                            &sec_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        self.swatch_picker.draw(
                            canvas,
                            DipRect::new(
                                right_card.x + pad,
                                right_card.y + pad + 30.0,
                                right_card.width - pad * 2.0,
                                54.0,
                            ),
                            theme,
                            loc,
                        )?;
                        let mut capture_btn = Button::new(
                            ctx.tr(StringKey::Lighting_Anim_Capture_Current),
                            ButtonVariant::Standard,
                        );
                        capture_btn.icon_key = Some("Lucide.Keyboard");
                        capture_btn.draw(
                            canvas,
                            DipRect::new(
                                right_card.x + pad,
                                right_card.bottom() - 40.0,
                                right_card.width - pad * 2.0,
                                30.0,
                            ),
                            theme,
                            loc,
                        )?;
                    }
                }
            }
        } else {
            let preview_card = standard_content_rect(bounds, y, SECONDARY_PREVIEW_HEIGHT_DIP);
            canvas.fill_rounded_rect(preview_card, RadiiTokens::CARD, theme.card_bg)?;
            self.secondary_preview.draw(canvas, preview_card, loc)?;
            y = preview_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;

            let card = standard_content_rect(bounds, y, 196.0);
            canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
            let fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_SECTION,
                TextWeight::SemiBold,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center);
            let device_title = match self.editor.device_tab {
                LightingDeviceTab::Keyboard => ctx.tr(StringKey::Keyboard),
                LightingDeviceTab::TurboKey => ctx.tr(StringKey::Turbo_Key),
                LightingDeviceTab::CoverLogo => ctx.tr(StringKey::Cover_Logo),
                LightingDeviceTab::LightBar => ctx.tr(StringKey::Dynamic_Bar),
            };
            canvas.draw_text(
                device_title,
                DipRect::new(card.x + pad, card.y + pad, card.width - pad * 2.0, 22.0),
                &fmt,
                theme.text_primary,
                None,
            )?;
            let rw = card.width - pad * 2.0;
            let mut sec_slider = self.secondary_brightness_slider.clone();
            sec_slider.title = ctx.tr(StringKey::Brightness).to_string();
            sec_slider.draw(
                canvas,
                DipRect::new(card.x + pad, card.y + pad + 34.0, rw, 22.0),
                DipRect::new(card.x + pad, card.y + pad + 56.0, rw, 30.0),
                theme,
                loc,
            )?;
            SettingSwitchRow {
                title: ctx.tr(StringKey::Lighting_Keyboard_Off).to_string(),
                icon_key: Some("Lucide.Power"),
                warning_tooltip: None,
                switch: RectangularSwitch {
                    checked: self.is_current_device_off(),
                    on_text: None,
                    off_text: None,
                    state: Default::default(),
                    automation_id: "Lighting.BtnSecondaryOff".to_string(),
                },
            }
            .draw(
                canvas,
                DipRect::new(card.x + pad, card.y + pad + 96.0, rw, 30.0),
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
