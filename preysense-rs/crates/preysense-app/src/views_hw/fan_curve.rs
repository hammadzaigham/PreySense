//! `Fans.Window` — FanCurveWindow (width 560, `ShowInTaskbar = true`).
//!
//! Contracts enforced (`DESIGN.md` §3):
//! - Coupled CPU/GPU thermal stages sharing one cooling profile.
//! - Fixed **0–100°C** horizontal axis on both Software and Firmware graphs.
//! - **0 RPM allowed on every fan** (zero artificial minimum RPM clamps).
//! - **Software**: no mandatory zero-RPM anchor; first point freely editable and
//!   removable while >= 1 other point remains; visual flat lead-in from 0°C;
//!   hysteresis (0–5°C) and decrease-delay response level (0–2) settings.
//! - **Firmware**: Stage 0 vertical-only non-deletable diamond handle at 0°C;
//!   Stages 1–10 editable; **Stage 11 excluded from main graph** (edited only
//!   via `Advanced Stage Editor` button -> `native_ec_stage_editor`).
//! - Top-right `X` close only; 2-action footer (Reset / Save).

use preysense_contracts::{FanControlMethod, FanControlMode, PowerMode};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, FanCurveCanvas, FanCurveMode, FanGraphPoint, LabeledTabSwitcher,
    RectangularSwitch, SegmentedTabs, SettingDropdownRow, SettingSliderRow, SettingSwitchRow,
    ThemedIcon, WindowFooterSurface, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};

use crate::automation_ids;
use crate::formatting::{format_rpm, format_temperature};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, draw_localized_title_bar,
    finish_uia_root, power_mode_from_index, power_mode_label, power_mode_to_index,
    push_close_button_uia, push_uia_node, standard_content_rect,
};

/// Active tab inside `Custom` fan editor (`CPU Fan` / `GPU Fan`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FanSensorTab {
    #[default]
    Cpu,
    Gpu,
}

/// View state for `Fans.Window` (`FanCurveWindow`).
#[derive(Debug, Clone)]
pub struct FanCurveView {
    pub title_bar: WindowTitleBar,
    pub selected_mode: PowerMode,
    pub profile_dropdown: SettingDropdownRow,
    pub fan_mode: FanControlMode,
    pub fan_method: FanControlMethod,
    pub supports_native_ec: bool,
    pub supports_software_curve: bool,
    pub supports_coolboost: bool,
    pub coolboost_enabled: bool,
    pub show_factory_reference: bool,
    pub factory_reference_expanded: bool,
    pub factory_reference_mode: PowerMode,
    pub factory_reference_tab: FanSensorTab,
    pub settings_expanded: bool,

    // Live read-only telemetry (always visible regardless of Auto/Max/Custom)
    pub cpu_temp_c: Option<f64>,
    pub cpu_rpm: Option<u32>,
    pub gpu_temp_c: Option<f64>,
    pub gpu_rpm: Option<u32>,

    // Coupled CPU/GPU editing state (one cooling profile)
    pub sensor_tab: FanSensorTab,
    pub cpu_canvas: FanCurveCanvas,
    pub gpu_canvas: FanCurveCanvas,

    // WMI-only boost sliders (0–100%, 0 allowed)
    pub cpu_boost_slider: SettingSliderRow,
    pub gpu_boost_slider: SettingSliderRow,

    // Software-only settings
    pub hysteresis_slider: SettingSliderRow,
    pub response_slider: SettingSliderRow,

    pub error_text: Option<String>,
    scroll_y: f32,
    pending_actions: Vec<HwViewAction>,
}

impl Default for FanCurveView {
    fn default() -> Self {
        Self::new()
    }
}

impl FanCurveView {
    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::fans::WINDOW);

        let mut cpu_canvas = FanCurveCanvas::new(
            FanCurveMode::Software {
                use_rpm: true,
                linear: true,
            },
            6800,
        );
        cpu_canvas.points = vec![
            FanGraphPoint::software(0, 45, 0),
            FanGraphPoint::software(1, 65, 2800),
            FanGraphPoint::software(2, 85, 5800),
        ];
        let mut gpu_canvas = FanCurveCanvas::new(
            FanCurveMode::Software {
                use_rpm: true,
                linear: true,
            },
            6400,
        );
        gpu_canvas.points = vec![
            FanGraphPoint::software(0, 45, 0),
            FanGraphPoint::software(1, 65, 2600),
            FanGraphPoint::software(2, 85, 5400),
        ];

        let mut cpu_boost_slider = SettingSliderRow::new("", 0.0, 100.0, 50.0);
        cpu_boost_slider.unit = "%".to_string();
        cpu_boost_slider.drag_snap_step = 1.0;
        cpu_boost_slider.automation_id = "Fans.CpuBoost".to_string();

        let mut gpu_boost_slider = SettingSliderRow::new("", 0.0, 100.0, 50.0);
        gpu_boost_slider.unit = "%".to_string();
        gpu_boost_slider.drag_snap_step = 1.0;
        gpu_boost_slider.automation_id = "Fans.GpuBoost".to_string();

        let mut hysteresis_slider = SettingSliderRow::new("", 0.0, 5.0, 2.0);
        hysteresis_slider.unit = "°C".to_string();
        hysteresis_slider.drag_snap_step = 1.0;
        hysteresis_slider.automation_id = "Fans.HysteresisSlider".to_string();

        let mut response_slider = SettingSliderRow::new("", 0.0, 2.0, 1.0);
        response_slider.drag_snap_step = 1.0;
        response_slider.automation_id = "Fans.FanResponseSlider".to_string();

        let profile_dropdown = SettingDropdownRow {
            title: String::new(),
            state_text: String::new(),
            is_overridden: false,
            items: Vec::new(),
            selected_index: power_mode_to_index(PowerMode::Balanced),
            min_dropdown_width: 180.0,
            popup_open: false,
            can_reset: false,
            state: Default::default(),
            automation_id: "Fans.ProfileRow".to_string(),
        };

        let mut view = Self {
            title_bar,
            selected_mode: PowerMode::Balanced,
            profile_dropdown,
            fan_mode: FanControlMode::Auto,
            fan_method: FanControlMethod::Software,
            supports_native_ec: true,
            supports_software_curve: true,
            supports_coolboost: false,
            coolboost_enabled: false,
            show_factory_reference: false,
            factory_reference_expanded: false,
            factory_reference_mode: PowerMode::Balanced,
            factory_reference_tab: FanSensorTab::Cpu,
            settings_expanded: false,
            cpu_temp_c: None,
            cpu_rpm: None,
            gpu_temp_c: None,
            gpu_rpm: None,
            sensor_tab: FanSensorTab::Cpu,
            cpu_canvas,
            gpu_canvas,
            cpu_boost_slider,
            gpu_boost_slider,
            hysteresis_slider,
            response_slider,
            error_text: None,
            scroll_y: 0.0,
            pending_actions: Vec::new(),
        };
        view.sync_locale(&HwViewContext::default());
        view
    }

    pub fn active_canvas(&self) -> &FanCurveCanvas {
        match self.sensor_tab {
            FanSensorTab::Cpu => &self.cpu_canvas,
            FanSensorTab::Gpu => &self.gpu_canvas,
        }
    }

    pub fn active_canvas_mut(&mut self) -> &mut FanCurveCanvas {
        match self.sensor_tab {
            FanSensorTab::Cpu => &mut self.cpu_canvas,
            FanSensorTab::Gpu => &mut self.gpu_canvas,
        }
    }

    pub fn select_fan_mode(&mut self, mode: FanControlMode) {
        self.fan_mode = mode;
        self.pending_actions.push(HwViewAction::SelectFanMode(mode));
    }

    pub fn select_fan_method(&mut self, method: FanControlMethod) {
        let supported = match method {
            FanControlMethod::Software => self.supports_software_curve,
            FanControlMethod::NativeEc => self.supports_native_ec,
        };
        if !supported {
            return;
        }
        self.fan_method = method;
        let canvas_mode = match method {
            FanControlMethod::Software => FanCurveMode::Software {
                use_rpm: true,
                linear: true,
            },
            FanControlMethod::NativeEc => FanCurveMode::Firmware,
        };
        self.cpu_canvas.mode = canvas_mode;
        self.gpu_canvas.mode = canvas_mode;
        self.cpu_canvas.restrict_below_factory = method == FanControlMethod::Software;
        self.gpu_canvas.restrict_below_factory = method == FanControlMethod::Software;
        self.pending_actions
            .push(HwViewAction::SelectFanMethod(method));
    }

    pub fn select_profile_index(&mut self, index: usize) {
        let mode = power_mode_from_index(index);
        self.selected_mode = mode;
        self.profile_dropdown.selected_index = power_mode_to_index(mode);
        self.pending_actions
            .push(HwViewAction::SelectPerformanceMode(mode));
    }

    pub fn open_advanced_stage_editor(&mut self) {
        if !self.supports_native_ec || self.fan_method != FanControlMethod::NativeEc {
            return;
        }
        self.pending_actions
            .push(HwViewAction::OpenNativeEcStageEditor);
    }

    /// Ensures software points allow 0 RPM and never inject artificial min RPM clamps.
    pub fn add_software_point(&mut self, temp_c: i32, rpm: i32) -> bool {
        self.active_canvas_mut()
            .add_software_point(temp_c, rpm.max(0))
    }

    pub fn remove_point(&mut self, stage: i32) -> bool {
        if self.fan_method == FanControlMethod::NativeEc && stage == 0 {
            return false;
        }
        self.active_canvas_mut().remove_point(stage)
    }

    pub fn click_reset(&mut self) {
        self.pending_actions
            .push(HwViewAction::ResetFanProfile(self.selected_mode));
    }

    pub fn click_save(&mut self) {
        let cpu_curve = self
            .cpu_canvas
            .points
            .iter()
            .filter(|p| self.cpu_canvas.is_plottable(p))
            .map(|p| (p.temperature_c, p.value.max(0)))
            .collect();
        let gpu_curve = self
            .gpu_canvas
            .points
            .iter()
            .filter(|p| self.gpu_canvas.is_plottable(p))
            .map(|p| (p.temperature_c, p.value.max(0)))
            .collect();
        self.pending_actions.push(HwViewAction::SaveFanProfile {
            mode: self.selected_mode,
            fan_mode: self.fan_mode,
            method: self.fan_method,
            cpu_boost_pct: self.cpu_boost_slider.draft_value.round() as u8,
            gpu_boost_pct: self.gpu_boost_slider.draft_value.round() as u8,
            cpu_curve,
            gpu_curve,
            hysteresis_c: self.hysteresis_slider.draft_value.round() as u8,
            response_level: self.response_slider.draft_value.round() as u8,
        });
    }

    fn footer_surface(&self, ctx: &HwViewContext) -> WindowFooterSurface {
        let mut reset = Button::new(ctx.tr(StringKey::Reset), ButtonVariant::Standard);
        reset.automation_id = "Fans.ResetButton".to_string();
        let mut save = Button::primary(ctx.tr(StringKey::Save));
        save.automation_id = "Fans.SaveButton".to_string();
        WindowFooterSurface {
            buttons: vec![reset, save],
        }
    }

    const TOP_CARD_HEIGHT: f32 = 2.0 * SpacingTokens::CARD_PADDING + 42.0 + 36.0 + 38.0;

    fn editor_height(&self) -> f32 {
        let rows = if self.supports_software_curve || self.supports_native_ec {
            let advanced = self.fan_method == FanControlMethod::NativeEc && self.supports_native_ec;
            48.0 + 340.0
                + if advanced {
                    8.0 + SpacingTokens::STANDARD_ACTION_HEIGHT
                } else {
                    0.0
                }
        } else {
            134.0 + 30.0
        };
        2.0 * SpacingTokens::CARD_PADDING + rows
    }

    fn factory_reference_card_height(&self) -> f32 {
        48.0 + if self.factory_reference_expanded {
            248.0
        } else {
            0.0
        }
    }

    fn fan_settings_card_height(&self) -> f32 {
        let mut h = 50.0;
        if self.settings_expanded {
            h += 130.0;
            if self.supports_coolboost {
                h += 36.0;
            }
        }
        h
    }

    pub fn sync_locale(&mut self, ctx: &HwViewContext) {
        self.profile_dropdown.title = ctx.tr(StringKey::Profile_Mode).to_string();
        self.profile_dropdown.items = PowerMode::ALL
            .iter()
            .map(|&m| power_mode_label(m, ctx).to_string())
            .collect();
        self.cpu_boost_slider.title = ctx.tr(StringKey::CPU_Fan_Boost).to_string();
        self.gpu_boost_slider.title = ctx.tr(StringKey::GPU_Fan_Boost).to_string();
        self.hysteresis_slider.title = ctx.tr(StringKey::Temperature_Hysteresis).to_string();
        self.response_slider.title = ctx.tr(StringKey::Fan_Response).to_string();
    }

    const BODY_TOP: f32 = SpacingTokens::TITLE_BAR_HEIGHT + 8.0;

    fn body_height(&self) -> f32 {
        let mut h = Self::TOP_CARD_HEIGHT + SpacingTokens::MAIN_SECTION_MARGIN;
        if self.fan_mode == FanControlMode::Custom {
            h += self.editor_height() + SpacingTokens::MAIN_SECTION_MARGIN;
        }
        if self.show_factory_reference {
            h += self.factory_reference_card_height() + SpacingTokens::MAIN_SECTION_MARGIN;
        }
        h + self.fan_settings_card_height()
    }

    fn viewport(&self, bounds: DipRect) -> EditorViewport {
        EditorViewport::new(bounds, Self::BODY_TOP, self.body_height(), self.scroll_y)
    }
}

impl HwViewSurface for FanCurveView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::FanCurve
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Fans).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        EditorViewport::height(Self::BODY_TOP, self.body_height()).min(ctx.max_work_height_dip())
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
        let root_id = 1201;
        let mut children = Vec::new();
        push_uia_node(
            store,
            root_id,
            &mut children,
            1202,
            "Fans.ProfileRow",
            ctx.tr(StringKey::Profile_Mode),
            UiaControlKind::ComboBox,
            origin_px,
            true,
            Some(power_mode_label(self.selected_mode, ctx).to_string()),
            None,
            None,
            None,
        );
        for (i, (id, key, mode)) in [
            ("Fans.AutoOption", StringKey::Auto, FanControlMode::Auto),
            ("Fans.MaxOption", StringKey::Max, FanControlMode::Max),
            (
                "Fans.CustomOption",
                StringKey::Custom,
                FanControlMode::Custom,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1203 + i as u64,
                id,
                ctx.tr(key),
                UiaControlKind::TabItem,
                origin_px,
                true,
                None,
                None,
                None,
                Some(self.fan_mode == mode),
            );
        }
        if self.fan_mode == FanControlMode::Custom {
            let tabs_id = if self.fan_method == FanControlMethod::NativeEc {
                "Fans.FirmwareFanTabs"
            } else {
                "Fans.FanTabs"
            };
            push_uia_node(
                store,
                root_id,
                &mut children,
                1210,
                tabs_id,
                ctx.tr(StringKey::CPU_Fan),
                UiaControlKind::Tab,
                origin_px,
                true,
                None,
                None,
                None,
                None,
            );
            if self.fan_method == FanControlMethod::NativeEc && self.supports_native_ec {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1211,
                    "Fans.OpenNativeAdvancedButton",
                    ctx.tr(StringKey::Advanced_Stage_Editor),
                    UiaControlKind::Button,
                    origin_px,
                    true,
                    None,
                    None,
                    None,
                    None,
                );
            }
            if !self.supports_software_curve && !self.supports_native_ec {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1212,
                    "Fans.CpuBoost",
                    ctx.tr(StringKey::CPU_Fan_Boost),
                    UiaControlKind::Slider,
                    origin_px,
                    true,
                    Some(self.cpu_boost_slider.format_display_value()),
                    None,
                    Some(UiaRangeState {
                        value: self.cpu_boost_slider.draft_value,
                        min: 0.0,
                        max: 100.0,
                        small_change: 1.0,
                        large_change: 5.0,
                    }),
                    None,
                );
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1213,
                    "Fans.GpuBoost",
                    ctx.tr(StringKey::GPU_Fan_Boost),
                    UiaControlKind::Slider,
                    origin_px,
                    true,
                    Some(self.gpu_boost_slider.format_display_value()),
                    None,
                    Some(UiaRangeState {
                        value: self.gpu_boost_slider.draft_value,
                        min: 0.0,
                        max: 100.0,
                        small_change: 1.0,
                        large_change: 5.0,
                    }),
                    None,
                );
            }
        }
        if self.settings_expanded {
            let sw_enabled = self.fan_method == FanControlMethod::Software;
            push_uia_node(
                store,
                root_id,
                &mut children,
                1214,
                "Fans.HysteresisSlider",
                ctx.tr(StringKey::Temperature_Hysteresis),
                UiaControlKind::Slider,
                origin_px,
                sw_enabled,
                Some(self.hysteresis_slider.format_display_value()),
                None,
                Some(UiaRangeState {
                    value: self.hysteresis_slider.draft_value,
                    min: self.hysteresis_slider.min,
                    max: self.hysteresis_slider.max,
                    small_change: 1.0,
                    large_change: 1.0,
                }),
                None,
            );
            push_uia_node(
                store,
                root_id,
                &mut children,
                1215,
                "Fans.FanResponseSlider",
                ctx.tr(StringKey::Fan_Response),
                UiaControlKind::Slider,
                origin_px,
                sw_enabled,
                Some(self.response_slider.format_display_value()),
                None,
                Some(UiaRangeState {
                    value: self.response_slider.draft_value,
                    min: self.response_slider.min,
                    max: self.response_slider.max,
                    small_change: 1.0,
                    large_change: 1.0,
                }),
                None,
            );
        }
        if self.show_factory_reference {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1216,
                "Fans.FactoryReferenceExpander",
                ctx.tr(StringKey::Fan_Compass_Reference),
                UiaControlKind::Button,
                origin_px,
                true,
                None,
                Some(self.factory_reference_expanded),
                None,
                None,
            );
        }
        push_uia_node(
            store,
            root_id,
            &mut children,
            1220,
            "Fans.ExpanderSettings",
            ctx.tr(StringKey::Fan_Settings),
            UiaControlKind::Button,
            origin_px,
            true,
            None,
            Some(self.settings_expanded),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1221,
            "Fans.ResetButton",
            ctx.tr(StringKey::Reset),
            UiaControlKind::Button,
            origin_px,
            true,
            None,
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1222,
            "Fans.SaveButton",
            ctx.tr(StringKey::Save),
            UiaControlKind::Button,
            origin_px,
            true,
            None,
            None,
            None,
            None,
        );
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::fans::WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::fans::WINDOW,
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
            ctx.tr(StringKey::Fans),
        )?;

        // Profile + live CPU/GPU telemetry pills + Auto/Max/Custom
        let viewport = self.viewport(bounds);
        canvas.push_clip(viewport.rect);
        let top_card = standard_content_rect(
            bounds,
            viewport.rect.y - viewport.scroll.scroll_y,
            Self::TOP_CARD_HEIGHT,
        );
        canvas.fill_rounded_rect(top_card, RadiiTokens::CARD, theme.card_bg)?;
        let iw = top_card.width - pad * 2.0;
        self.profile_dropdown.draw(
            canvas,
            DipRect::new(top_card.x + pad, top_card.y + pad, iw, 34.0),
            theme,
            loc,
        )?;
        let pill_w = (iw - 8.0) * 0.5;
        let pill_y = top_card.y + pad + 42.0;
        let pill_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Medium,
            loc,
        )
        .with_tabular(true)
        .with_align(TextAlign::Center, VerticalAlign::Center);
        for (i, label, temp, rpm) in [
            (
                0.0_f32,
                ctx.tr(StringKey::CPU_Model),
                self.cpu_temp_c,
                self.cpu_rpm,
            ),
            (
                1.0_f32,
                ctx.tr(StringKey::GPU_Models),
                self.gpu_temp_c,
                self.gpu_rpm,
            ),
        ] {
            let pr = DipRect::new(top_card.x + pad + i * (pill_w + 8.0), pill_y, pill_w, 28.0);
            canvas.fill_rounded_rect(pr, RadiiTokens::CONTROL, theme.elevated_card_bg)?;
            let text = format!(
                "{label}: {}  •  {}",
                format_temperature(temp, ctx.temperature_unit, true),
                format_rpm(rpm)
            );
            canvas.draw_text(&text, pr, &pill_fmt, theme.text_primary, None)?;
        }
        let tabs = SegmentedTabs {
            labels: vec![
                ctx.tr(StringKey::Auto).to_string(),
                ctx.tr(StringKey::Max).to_string(),
                ctx.tr(StringKey::Custom).to_string(),
            ],
            selected_index: match self.fan_mode {
                FanControlMode::Auto => 0,
                FanControlMode::Max => 1,
                FanControlMode::Custom => 2,
            },
            gap_dip: 0.0,
            states: vec![Default::default(); 3],
        };
        tabs.draw(
            canvas,
            DipRect::new(top_card.x + pad, pill_y + 36.0, iw, 38.0),
            theme,
            loc,
        )?;

        let mut y = top_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;

        if self.fan_mode == FanControlMode::Custom {
            let card = standard_content_rect(bounds, y, self.editor_height());
            canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
            let switch = LabeledTabSwitcher {
                left_text: ctx.tr(StringKey::CPU_Fan).to_string(),
                right_text: ctx.tr(StringKey::GPU_Fan).to_string(),
                left_icon: Some("Lucide.Cpu"),
                right_icon: Some("Lucide.CircuitBoard"),
                selected_index: usize::from(self.sensor_tab == FanSensorTab::Gpu),
                left_state: Default::default(),
                right_state: Default::default(),
            };
            switch.draw(
                canvas,
                DipRect::new(card.x + pad, card.y + pad, card.width - pad * 2.0, 38.0),
                theme,
                loc,
            )?;

            if self.supports_software_curve || self.supports_native_ec {
                let graph_rect = DipRect::new(
                    card.x + pad,
                    card.y + pad + 48.0,
                    card.width - pad * 2.0,
                    340.0,
                );
                self.active_canvas().draw(canvas, graph_rect, theme, loc)?;
                if self.fan_method == FanControlMethod::NativeEc && self.supports_native_ec {
                    let mut adv = Button::new(
                        ctx.tr(StringKey::Advanced_Stage_Editor),
                        ButtonVariant::Standard,
                    );
                    adv.icon_key = Some("Lucide.ChevronRight");
                    adv.draw(
                        canvas,
                        DipRect::new(
                            card.x + pad,
                            graph_rect.bottom() + 8.0,
                            card.width - pad * 2.0,
                            SpacingTokens::STANDARD_ACTION_HEIGHT,
                        ),
                        theme,
                        loc,
                    )?;
                }
            } else {
                let rw = card.width - pad * 2.0;
                self.cpu_boost_slider.draw(
                    canvas,
                    DipRect::new(card.x + pad, card.y + pad + 52.0, rw, 22.0),
                    DipRect::new(card.x + pad, card.y + pad + 74.0, rw, 30.0),
                    theme,
                    loc,
                )?;
                self.gpu_boost_slider.draw(
                    canvas,
                    DipRect::new(card.x + pad, card.y + pad + 112.0, rw, 22.0),
                    DipRect::new(card.x + pad, card.y + pad + 134.0, rw, 30.0),
                    theme,
                    loc,
                )?;
            }
            y = card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
        }

        if self.show_factory_reference {
            let ref_card = standard_content_rect(bounds, y, self.factory_reference_card_height());
            canvas.fill_rounded_rect(ref_card, RadiiTokens::CARD, theme.card_bg)?;
            let rw = ref_card.width - pad * 2.0;
            let chevron = if self.factory_reference_expanded {
                "Lucide.ChevronDown"
            } else {
                "Lucide.ChevronRight"
            };
            ThemedIcon::stroke(chevron).draw(
                canvas,
                DipRect::new(ref_card.x + pad, ref_card.y + 17.0, 14.0, 14.0),
                theme.text_muted,
            )?;
            let hdr_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_SECTION,
                TextWeight::SemiBold,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
            canvas.draw_text(
                ctx.tr(StringKey::Fan_Compass_Reference),
                DipRect::new(ref_card.x + pad + 20.0, ref_card.y + 12.0, rw - 20.0, 24.0),
                &hdr_fmt,
                theme.text_primary,
                None,
            )?;
            if self.factory_reference_expanded {
                let mut ry = ref_card.y + 48.0;
                let mode_tabs = SegmentedTabs {
                    labels: PowerMode::ALL
                        .iter()
                        .map(|&m| power_mode_label(m, ctx).to_string())
                        .collect(),
                    selected_index: power_mode_to_index(self.factory_reference_mode),
                    gap_dip: 0.0,
                    states: vec![Default::default(); PowerMode::ALL.len()],
                };
                mode_tabs.draw(
                    canvas,
                    DipRect::new(ref_card.x + pad, ry, rw, 38.0),
                    theme,
                    loc,
                )?;
                ry += 44.0;
                let ref_switch = LabeledTabSwitcher {
                    left_text: ctx.tr(StringKey::CPU_Fan).to_string(),
                    right_text: ctx.tr(StringKey::GPU_Fan).to_string(),
                    left_icon: Some("Lucide.Cpu"),
                    right_icon: Some("Lucide.CircuitBoard"),
                    selected_index: usize::from(self.factory_reference_tab == FanSensorTab::Gpu),
                    left_state: Default::default(),
                    right_state: Default::default(),
                };
                ref_switch.draw(
                    canvas,
                    DipRect::new(ref_card.x + pad, ry, rw, 38.0),
                    theme,
                    loc,
                )?;
                ry += 44.0;
                let plot_card = DipRect::new(ref_card.x + pad, ry, rw, 140.0);
                canvas.fill_rounded_rect(
                    plot_card,
                    RadiiTokens::CONTROL,
                    theme.elevated_card_bg,
                )?;
                let ref_canvas = match self.factory_reference_tab {
                    FanSensorTab::Cpu => &self.cpu_canvas,
                    FanSensorTab::Gpu => &self.gpu_canvas,
                };
                if ref_canvas.factory_points.is_empty() {
                    let msg_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_CAPTION,
                        TextWeight::Normal,
                        loc,
                    )
                    .with_align(TextAlign::Center, VerticalAlign::Center)
                    .with_wrap(true);
                    canvas.draw_text(
                        ctx.tr(StringKey::Fan_Factory_Curve_Unavailable),
                        DipRect::new(
                            plot_card.x + 12.0,
                            plot_card.y + 8.0,
                            (plot_card.width - 24.0).max(0.0),
                            (plot_card.height - 16.0).max(0.0),
                        ),
                        &msg_fmt,
                        theme.text_muted,
                        None,
                    )?;
                } else {
                    let mut preview = FanCurveCanvas::new(
                        FanCurveMode::Software {
                            use_rpm: true,
                            linear: true,
                        },
                        ref_canvas.max_rpm,
                    );
                    preview.factory_points = ref_canvas.factory_points.clone();
                    preview.points = ref_canvas.factory_points.clone();
                    preview.can_add = false;
                    preview.can_remove = false;
                    preview.draw(canvas, plot_card, theme, loc)?;
                }
            }
            y = ref_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
        }

        // Collapsible Fan Settings card (hysteresis / response / CoolBoost)
        let settings_card = standard_content_rect(bounds, y, self.fan_settings_card_height());
        canvas.fill_rounded_rect(settings_card, RadiiTokens::CARD, theme.card_bg)?;
        let srw = settings_card.width - pad * 2.0;
        let s_chevron = if self.settings_expanded {
            "Lucide.ChevronDown"
        } else {
            "Lucide.ChevronRight"
        };
        ThemedIcon::stroke(s_chevron).draw(
            canvas,
            DipRect::new(settings_card.x + pad, settings_card.y + 18.0, 14.0, 14.0),
            theme.text_muted,
        )?;
        let shdr_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_SECTION,
            TextWeight::SemiBold,
            loc,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        canvas.draw_text(
            ctx.tr(StringKey::Fan_Settings),
            DipRect::new(
                settings_card.x + pad + 20.0,
                settings_card.y + 13.0,
                srw - 20.0,
                24.0,
            ),
            &shdr_fmt,
            theme.text_primary,
            None,
        )?;
        if self.settings_expanded {
            let sw_enabled = self.fan_method == FanControlMethod::Software;
            let mut sy = settings_card.y + 50.0;
            super::common::draw_separator(canvas, settings_card.x + pad, sy, srw, theme)?;
            sy += 8.0;

            let mut hyst = self.hysteresis_slider.clone();
            hyst.title = ctx.tr(StringKey::Temperature_Hysteresis).to_string();
            hyst.state.disabled = !sw_enabled;
            hyst.draw(
                canvas,
                DipRect::new(settings_card.x + pad, sy, srw, 22.0),
                DipRect::new(settings_card.x + pad, sy + 22.0, srw, 30.0),
                theme,
                loc,
            )?;
            sy += 58.0;

            let mut resp = self.response_slider.clone();
            resp.title = ctx.tr(StringKey::Fan_Response).to_string();
            resp.state.disabled = !sw_enabled;
            let resp_idx = resp.draft_value.round() as i32;
            let resp_label = match resp_idx {
                0 => ctx.tr(StringKey::Fan_Response_Fast),
                2 => ctx.tr(StringKey::Fan_Response_Smooth),
                _ => ctx.tr(StringKey::Balanced),
            };
            resp.unit = format!("· {resp_label}");
            resp.draw(
                canvas,
                DipRect::new(settings_card.x + pad, sy, srw, 22.0),
                DipRect::new(settings_card.x + pad, sy + 22.0, srw, 30.0),
                theme,
                loc,
            )?;
            sy += 58.0;

            if self.supports_coolboost {
                let sw = SettingSwitchRow {
                    title: ctx.tr(StringKey::CoolBoost).to_string(),
                    icon_key: None,
                    warning_tooltip: None,
                    switch: RectangularSwitch {
                        checked: self.coolboost_enabled,
                        on_text: None,
                        off_text: None,
                        state: Default::default(),
                        automation_id: "Fans.CoolBoostSwitch".to_string(),
                    },
                };
                sw.draw(
                    canvas,
                    DipRect::new(settings_card.x + pad, sy, srw, 28.0),
                    theme,
                    loc,
                )?;
            }
        }

        canvas.pop_clip();
        viewport.draw_scrollbar(canvas, theme)?;
        self.footer_surface(ctx)
            .draw(canvas, viewport.footer, theme, loc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_0_rpm_fixed_0_100c_stage_0_lock_and_stage_11_exclusion() {
        let mut view = FanCurveView::new();
        assert_eq!(view.spec().width_dip, 560);
        assert!(view.spec().show_in_taskbar);
        assert_eq!(view.spec().automation_id, automation_ids::fans::WINDOW);

        // Software allows 0 RPM and fixed 0-100C X-axis.
        assert_eq!(view.cpu_canvas.plot_min_celsius(), 0);
        assert_eq!(view.cpu_canvas.plot_max_celsius(), 100);
        assert_eq!(view.cpu_canvas.points[0].value, 0);
        assert!(view.add_software_point(55, 0));
        // Removing Software first point succeeds while another remains.
        assert!(view.remove_point(0));

        // Switch to Firmware: Stage 0 non-deletable, Stage 11 excluded from main graph.
        view.select_fan_method(FanControlMethod::NativeEc);
        view.cpu_canvas.points = vec![
            FanGraphPoint::firmware_lead_in(0),
            FanGraphPoint::firmware_stage(1, 50, 2200),
            FanGraphPoint::firmware_stage(10, 95, 6200),
            FanGraphPoint::firmware_stage(11, 100, 6800),
        ];
        assert!(!view.remove_point(0));
        assert!(!view.cpu_canvas.is_plottable(&view.cpu_canvas.points[3]));
        view.open_advanced_stage_editor();
        assert!(
            view.drain_actions()
                .iter()
                .any(|a| matches!(a, HwViewAction::OpenNativeEcStageEditor))
        );
    }

    #[test]
    fn save_excludes_stage_11_from_curve_payload_and_preserves_0_rpm() {
        let mut view = FanCurveView::new();
        view.select_fan_mode(FanControlMode::Custom);
        view.select_fan_method(FanControlMethod::NativeEc);
        view.cpu_canvas.points = vec![
            FanGraphPoint::firmware_lead_in(0),
            FanGraphPoint::firmware_stage(1, 50, 0),
            FanGraphPoint::firmware_stage(11, 100, 6800),
        ];
        view.click_save();
        let saved = view
            .drain_actions()
            .into_iter()
            .find_map(|a| match a {
                HwViewAction::SaveFanProfile { cpu_curve, .. } => Some(cpu_curve),
                _ => None,
            })
            .expect("SaveFanProfile emitted");
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].1, 0);
        assert_eq!(saved[1].1, 0);
    }

    #[test]
    fn gates_native_ec_method_and_editor_on_capability_and_locks_stage_0() {
        let mut view = FanCurveView::new();
        view.supports_native_ec = false;
        view.select_fan_method(FanControlMethod::NativeEc);
        assert_eq!(view.fan_method, FanControlMethod::Software);
        view.open_advanced_stage_editor();
        assert!(view.drain_actions().is_empty());

        view.supports_native_ec = true;
        view.open_advanced_stage_editor(); // blocked while still in Software mode
        assert!(view.drain_actions().is_empty());

        view.select_fan_method(FanControlMethod::NativeEc);
        view.cpu_canvas.points = vec![
            FanGraphPoint {
                stage: 0,
                temperature_c: 0,
                value: 1500,
                is_lead_in: false,
            },
            FanGraphPoint::firmware_stage(1, 50, 2200),
        ];
        assert!(!view.remove_point(0));
    }
}
