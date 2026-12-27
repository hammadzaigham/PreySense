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

use super::mode_settings::{
    DropdownPopup, card_row, combo_rect, segment_at, slider_header, switch_rect,
};
use super::tuning_settings::{cancel_slider, finish_slider};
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
use preysense_ui::window::MouseButton;
use std::time::Instant;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FanSlider {
    CpuBoost,
    GpuBoost,
    Hysteresis,
    Response,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FanHit {
    Profile,
    Item(usize),
    Mode(FanControlMode),
    Sensor(FanSensorTab),
    Graph,
    Advanced,
    Reference,
    ReferenceMode(PowerMode),
    ReferenceSensor(FanSensorTab),
    Settings,
    CoolBoost,
    Slider(FanSlider),
    Footer(usize),
}

struct FanLayout {
    viewport: EditorViewport,
    top: DipRect,
    profile: DipRect,
    modes: DipRect,
    editor: DipRect,
    sensors: DipRect,
    graph: DipRect,
    advanced: DipRect,
    reference: DipRect,
    reference_header: DipRect,
    reference_modes: DipRect,
    reference_sensors: DipRect,
    settings: DipRect,
    settings_header: DipRect,
    coolboost: DipRect,
    tracks: [(FanSlider, DipRect); 4],
}

impl FanLayout {
    fn track(&self, id: FanSlider) -> DipRect {
        self.tracks
            .iter()
            .find(|(target, _)| *target == id)
            .expect("every fan slider has a layout slot")
            .1
    }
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
    hover: Option<FanHit>,
    pressed: Option<FanHit>,
    graph_focused: bool,
    last_click: Option<(Instant, DipPoint)>,
    drag_start: Option<FanGraphPoint>,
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
            hover: None,
            pressed: None,
            graph_focused: false,
            last_click: None,
            drag_start: None,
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
        for canvas in [&mut self.cpu_canvas, &mut self.gpu_canvas] {
            if let Some(first) = canvas.points.iter_mut().find(|point| point.stage == 0) {
                first.is_lead_in = method == FanControlMethod::NativeEc;
            }
        }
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

    fn paired_canvases(&mut self) -> (&mut FanCurveCanvas, &mut FanCurveCanvas) {
        match self.sensor_tab {
            FanSensorTab::Cpu => (&mut self.cpu_canvas, &mut self.gpu_canvas),
            FanSensorTab::Gpu => (&mut self.gpu_canvas, &mut self.cpu_canvas),
        }
    }

    // The coordinator pairs CPU and GPU by row. Insert into the same slot
    // on both graphs and interpolate the unedited fan's existing curve.
    pub fn add_software_point(&mut self, temp_c: i32, rpm: i32) -> bool {
        let (active, other) = self.paired_canvases();
        if active.mode == FanCurveMode::Firmware
            || other.mode == FanCurveMode::Firmware
            || !active.can_add
            || !other.can_add
            || active.points.len() != other.points.len()
        {
            return false;
        }
        let temp = temp_c.clamp(0, 100);
        let i = active.points.partition_point(|p| p.temperature_c < temp);
        let left = i.checked_sub(1).map(|idx| other.points[idx]);
        let right = other.points.get(i).copied();
        let min = left.map_or(0, |p| p.temperature_c + 1);
        let max = right.map_or(100, |p| p.temperature_c - 1);
        if min > max {
            return false;
        }
        let t = temp.clamp(min, max);
        let value = match (left, right) {
            (Some(a), Some(b)) => {
                let fraction =
                    (t - a.temperature_c) as f64 / (b.temperature_c - a.temperature_c) as f64;
                (a.value as f64 + fraction * (b.value - a.value) as f64).round() as i32
            }
            (Some(p), None) | (None, Some(p)) => p.value,
            (None, None) => 0,
        };
        if !active.add_software_point(temp, rpm.max(0)) {
            return false;
        }
        other.add_software_point(t, value);
        other.selected_stage = None;
        true
    }

    pub fn remove_point(&mut self, stage: i32) -> bool {
        if self.fan_method == FanControlMethod::NativeEc {
            return (1..=10).contains(&stage) && self.active_canvas_mut().remove_point(stage);
        }
        let (active, other) = self.paired_canvases();
        if !other.can_remove || active.points.len() != other.points.len() {
            return false;
        }
        let Some(i) = active.points.iter().position(|p| p.stage == stage) else {
            return false;
        };
        if !active.remove_point(stage) {
            return false;
        }
        other.points.remove(i);
        for canvas in [active, other] {
            canvas.selected_stage = None;
            canvas.hover_stage = None;
            for (index, point) in canvas.points.iter_mut().enumerate() {
                point.stage = index as i32;
            }
        }
        true
    }

    pub fn click_reset(&mut self) {
        self.pending_actions
            .push(HwViewAction::ResetFanProfile(self.selected_mode));
    }

    pub fn click_save(&mut self) {
        let curves = self.supports_software_curve || self.supports_native_ec;
        let cpu_curve = self
            .cpu_canvas
            .points
            .iter()
            .filter(|p| curves && self.cpu_canvas.is_plottable(p))
            .map(|p| (p.temperature_c, p.value.max(0)))
            .collect();
        let gpu_curve = self
            .gpu_canvas
            .points
            .iter()
            .filter(|p| curves && self.gpu_canvas.is_plottable(p))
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
        let mut buttons = vec![reset, save];
        for (i, button) in buttons.iter_mut().enumerate() {
            button.state.disabled = !ctx.can_write_hardware;
            button.state.hovered = self.hover == Some(FanHit::Footer(i));
            button.state.pressed = self.pressed == Some(FanHit::Footer(i));
        }
        WindowFooterSurface { buttons }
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
        self.profile_dropdown.selected_index = power_mode_to_index(self.selected_mode);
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

    fn layout(&self, bounds: DipRect) -> FanLayout {
        use FanSlider::*;
        let viewport = self.viewport(bounds);
        let pad = SpacingTokens::CARD_PADDING;
        let top = standard_content_rect(
            bounds,
            viewport.rect.y - viewport.scroll.scroll_y,
            Self::TOP_CARD_HEIGHT,
        );
        let profile = card_row(top, pad, 34.0);
        let modes = card_row(top, pad + 78.0, 38.0);
        let mut y = top.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
        let mut section = |visible: bool, height| {
            if !visible {
                return DipRect::ZERO;
            }
            let card = standard_content_rect(bounds, y, height);
            y = card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
            card
        };
        let custom = self.fan_mode == FanControlMode::Custom;
        let editor = section(custom, self.editor_height());
        let sensors = card_row(editor, pad, 38.0);
        let graph = card_row(editor, pad + 48.0, 340.0);
        let advanced = card_row(
            editor,
            graph.bottom() - editor.y + 8.0,
            SpacingTokens::STANDARD_ACTION_HEIGHT,
        );
        let reference = section(
            self.show_factory_reference,
            self.factory_reference_card_height(),
        );
        let reference_header = DipRect::new(reference.x, reference.y, reference.width, 48.0);
        let reference_modes = card_row(reference, reference_header.height, 38.0);
        let reference_sensors = card_row(reference, reference_header.height + 44.0, 38.0);
        let settings = section(true, self.fan_settings_card_height());
        let settings_header = DipRect::new(settings.x, settings.y, settings.width, 50.0);
        let sy = settings_header.height + 8.0;
        let coolboost = card_row(settings, sy + 116.0, 28.0);
        let tracks = [
            (CpuBoost, card_row(editor, pad + 74.0, 30.0)),
            (GpuBoost, card_row(editor, pad + 134.0, 30.0)),
            (Hysteresis, card_row(settings, sy + 22.0, 30.0)),
            (Response, card_row(settings, sy + 80.0, 30.0)),
        ];
        FanLayout {
            viewport,
            top,
            profile,
            modes,
            editor,
            sensors,
            graph,
            advanced,
            reference,
            reference_header,
            reference_modes,
            reference_sensors,
            settings,
            settings_header,
            coolboost,
            tracks,
        }
    }

    fn popup(&self, l: &FanLayout) -> DropdownPopup {
        DropdownPopup::new(
            combo_rect(l.profile, self.profile_dropdown.min_dropdown_width),
            l.viewport.rect,
            PowerMode::ALL.len(),
        )
    }

    fn graph_editable(&self) -> bool {
        self.fan_mode == FanControlMode::Custom
            && match self.fan_method {
                FanControlMethod::Software => self.supports_software_curve,
                FanControlMethod::NativeEc => self.supports_native_ec,
            }
    }

    fn slider_enabled(&self, id: FanSlider) -> bool {
        let boosts = self.fan_mode == FanControlMode::Custom
            && !self.supports_software_curve
            && !self.supports_native_ec;
        let software = self.settings_expanded
            && self.fan_method == FanControlMethod::Software
            && self.supports_software_curve;
        match id {
            FanSlider::CpuBoost => boosts && !self.cpu_boost_slider.state.disabled,
            FanSlider::GpuBoost => boosts && !self.gpu_boost_slider.state.disabled,
            FanSlider::Hysteresis => software && !self.hysteresis_slider.state.disabled,
            FanSlider::Response => software && !self.response_slider.state.disabled,
        }
    }

    fn slider_mut(&mut self, id: FanSlider) -> &mut SettingSliderRow {
        match id {
            FanSlider::CpuBoost => &mut self.cpu_boost_slider,
            FanSlider::GpuBoost => &mut self.gpu_boost_slider,
            FanSlider::Hysteresis => &mut self.hysteresis_slider,
            FanSlider::Response => &mut self.response_slider,
        }
    }

    fn hit(&self, pt: DipPoint, l: &FanLayout, ctx: &HwViewContext) -> Option<FanHit> {
        use FanHit::*;
        if self.profile_dropdown.popup_open {
            return self
                .popup(l)
                .hit(pt)
                .filter(|_| ctx.can_write_hardware)
                .map(Item);
        }
        if ctx.can_write_hardware && l.viewport.footer.contains(pt) {
            return self
                .footer_surface(ctx)
                .action_rects(l.viewport.footer)
                .iter()
                .position(|r| r.contains(pt))
                .map(Footer);
        }
        if !l.viewport.rect.contains(pt) {
            return None;
        }
        let sensor =
            |row| segment_at(row, 2, pt).map(|i| [FanSensorTab::Cpu, FanSensorTab::Gpu][i]);
        if self.show_factory_reference {
            if l.reference_header.contains(pt) {
                return Some(Reference);
            }
            if self.factory_reference_expanded {
                if let Some(i) = segment_at(l.reference_modes, PowerMode::ALL.len(), pt) {
                    return Some(ReferenceMode(PowerMode::ALL[i]));
                }
                if let Some(tab) = sensor(l.reference_sensors) {
                    return Some(ReferenceSensor(tab));
                }
            }
        }
        if l.settings_header.contains(pt) {
            return Some(Settings);
        }
        if self.fan_mode == FanControlMode::Custom
            && let Some(tab) = sensor(l.sensors)
        {
            return Some(Sensor(tab));
        }
        if !ctx.can_write_hardware {
            return None;
        }
        if !self.profile_dropdown.state.disabled
            && combo_rect(l.profile, self.profile_dropdown.min_dropdown_width).contains(pt)
        {
            return Some(Profile);
        }
        if let Some(i) = segment_at(l.modes, 3, pt) {
            return Some(Mode(
                [
                    FanControlMode::Auto,
                    FanControlMode::Max,
                    FanControlMode::Custom,
                ][i],
            ));
        }
        if self.graph_editable() {
            if l.graph.contains(pt) {
                return Some(Graph);
            }
            if self.fan_method == FanControlMethod::NativeEc && l.advanced.contains(pt) {
                return Some(Advanced);
            }
        }
        if self.settings_expanded
            && self.supports_coolboost
            && switch_rect(l.coolboost).contains(pt)
        {
            return Some(CoolBoost);
        }
        l.tracks
            .iter()
            .find(|(id, r)| r.contains(pt) && self.slider_enabled(*id))
            .map(|(id, _)| Slider(*id))
    }

    fn activate(&mut self, hit: FanHit) {
        use FanHit::*;
        match hit {
            Profile => self.profile_dropdown.popup_open = true,
            Item(i) => {
                self.profile_dropdown.popup_open = false;
                if self.selected_mode != PowerMode::ALL[i] {
                    self.select_profile_index(i);
                }
            }
            Mode(mode) => {
                if self.fan_mode != mode {
                    self.select_fan_mode(mode);
                }
            }
            Sensor(tab) => self.sensor_tab = tab,
            Advanced => self.open_advanced_stage_editor(),
            Reference => self.factory_reference_expanded = !self.factory_reference_expanded,
            ReferenceMode(mode) => self.factory_reference_mode = mode,
            ReferenceSensor(tab) => self.factory_reference_tab = tab,
            Settings => self.settings_expanded = !self.settings_expanded,
            CoolBoost => {
                self.coolboost_enabled = !self.coolboost_enabled;
                self.pending_actions
                    .push(HwViewAction::SetCoolBoost(self.coolboost_enabled));
            }
            Footer(0) => self.click_reset(),
            Footer(1) => self.click_save(),
            Footer(_) | Graph | Slider(_) => {}
        }
    }

    fn graph_press(&mut self, graph: DipRect, pt: DipPoint) {
        let canvas = self.active_canvas_mut();
        if canvas.begin_drag(graph, pt) {
            self.drag_start = canvas
                .points
                .iter()
                .find(|p| Some(p.stage) == canvas.selected_stage)
                .copied();
            self.last_click = None;
            return;
        }
        let plot = canvas.plot_rect(graph);
        if canvas.mode == FanCurveMode::Firmware || !plot.contains(pt) {
            self.last_click = None;
            return;
        }
        let temp = canvas.x_to_temp(plot, pt.x);
        let value = ((plot.bottom() - pt.y) / plot.height * canvas.max_y() as f32).round() as i32;
        if let Some((last, origin)) = self.last_click.take()
            && last.elapsed().as_millis() <= 500
            && (origin.x - pt.x).abs() <= 4.0
            && (origin.y - pt.y).abs() <= 4.0
        {
            self.add_software_point(temp, value);
        } else {
            self.last_click = Some((Instant::now(), pt));
        }
    }

    fn cancel_press(&mut self) {
        match self.pressed.take() {
            Some(FanHit::Slider(id)) => {
                let slider = self.slider_mut(id);
                cancel_slider(slider);
            }
            Some(FanHit::Graph) => {
                if let Some(start) = self.drag_start.take()
                    && let Some(point) = self
                        .active_canvas_mut()
                        .points
                        .iter_mut()
                        .find(|p| p.stage == start.stage)
                {
                    *point = start;
                }
                self.active_canvas_mut().end_drag();
            }
            _ => {}
        }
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

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let l = self.layout(bounds);
        match self.pressed {
            Some(FanHit::Graph) => {
                if !ctx.can_write_hardware || !self.graph_editable() {
                    self.cancel_press();
                    return true;
                }
                let canvas = self.active_canvas_mut();
                if canvas.mode == FanCurveMode::Firmware
                    && canvas.selected_stage == Some(0)
                    && let Some(first) = canvas.points.iter_mut().find(|p| p.stage == 0)
                {
                    first.is_lead_in = true;
                }
                return canvas.drag_to(l.graph, pt, false).is_some();
            }
            Some(FanHit::Slider(id)) => {
                if !ctx.can_write_hardware || !self.slider_enabled(id) {
                    self.cancel_press();
                    return true;
                }
                let slider = self.slider_mut(id);
                let old = slider.draft_value;
                return slider.drag_to_x(l.track(id), pt.x, Instant::now()) != old;
            }
            _ => {}
        }
        let hit = self.hit(pt, &l, ctx);
        let stage = if hit == Some(FanHit::Graph) {
            self.active_canvas().hit_test_handle(l.graph, pt)
        } else {
            None
        };
        let changed = std::mem::replace(&mut self.active_canvas_mut().hover_stage, stage) != stage;
        std::mem::replace(&mut self.hover, hit) != hit || changed
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        let l = self.layout(bounds);
        let hit = self.hit(pt, &l, ctx);
        if button == MouseButton::Right {
            if self.pressed.is_some() {
                return false;
            }
            if self.profile_dropdown.popup_open {
                self.profile_dropdown.popup_open = false;
                return true;
            }
            return hit == Some(FanHit::Graph)
                && self
                    .active_canvas()
                    .hit_test_handle(l.graph, pt)
                    .is_some_and(|stage| self.remove_point(stage));
        }
        self.cancel_press();
        self.graph_focused = hit == Some(FanHit::Graph);
        if !self.graph_focused {
            self.last_click = None;
        }
        self.hover = hit;
        self.pressed = hit;
        match hit {
            Some(FanHit::Graph) => self.graph_press(l.graph, pt),
            Some(FanHit::Slider(id)) => {
                self.slider_mut(id)
                    .drag_to_x(l.track(id), pt.x, Instant::now());
            }
            None => return std::mem::take(&mut self.profile_dropdown.popup_open),
            _ => {}
        }
        true
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left || self.pressed.is_none() {
            return false;
        }
        self.handle_pointer_move(pt, bounds, ctx);
        match self.pressed.take() {
            Some(FanHit::Graph) => {
                self.active_canvas_mut().end_drag();
                self.drag_start = None;
            }
            Some(FanHit::Slider(id)) => {
                if let Some(value) = finish_slider(self.slider_mut(id)) {
                    match id {
                        FanSlider::Hysteresis => self
                            .pending_actions
                            .push(HwViewAction::SetFanHysteresis(value as u8)),
                        FanSlider::Response => self
                            .pending_actions
                            .push(HwViewAction::SetFanResponseLevel(value as u8)),
                        FanSlider::CpuBoost | FanSlider::GpuBoost => {}
                    }
                }
            }
            Some(hit) if self.hover == Some(hit) => self.activate(hit),
            _ => self.profile_dropdown.popup_open = false,
        }
        self.hover = None;
        true
    }

    fn handle_key_down(&mut self, vk: u16, ctx: &HwViewContext) -> bool {
        if vk == 0x1b {
            if self.profile_dropdown.popup_open || self.pressed.is_some() {
                self.on_hidden();
            } else {
                self.pending_actions
                    .push(HwViewAction::CloseWindow(self.surface_id()));
            }
            return true;
        }
        if !ctx.can_write_hardware || self.pressed.is_some() {
            return false;
        }
        if self.profile_dropdown.popup_open {
            let i = if let Some(FanHit::Item(i)) = self.hover {
                i
            } else {
                power_mode_to_index(self.selected_mode)
            };
            match vk {
                0x26 => self.hover = Some(FanHit::Item(i.saturating_sub(1))),
                0x28 => self.hover = Some(FanHit::Item((i + 1).min(PowerMode::ALL.len() - 1))),
                0x0d => self.activate(FanHit::Item(i)),
                _ => return false,
            }
            return true;
        }
        vk == 0x2e
            && self.graph_focused
            && self.graph_editable()
            && self
                .active_canvas()
                .selected_stage
                .is_some_and(|stage| self.remove_point(stage))
    }

    fn on_hidden(&mut self) {
        self.cancel_press();
        self.hover = None;
        self.graph_focused = false;
        self.last_click = None;
        self.profile_dropdown.popup_open = false;
        self.cpu_canvas.hover_stage = None;
        self.gpu_canvas.hover_stage = None;
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if self.pressed.is_some() {
            return false;
        }
        self.hover = None;
        self.last_click = None;
        if std::mem::take(&mut self.profile_dropdown.popup_open) {
            return true;
        }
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
        let l = self.layout(bounds);
        let viewport = &l.viewport;
        let state = |hit| preysense_ui::controls::InteractionState {
            hovered: self.hover == Some(hit),
            pressed: self.pressed == Some(hit),
            ..Default::default()
        };
        canvas.push_clip(viewport.rect);
        let top_card = l.top;
        canvas.fill_rounded_rect(top_card, RadiiTokens::CARD, theme.card_bg)?;
        let iw = top_card.width - pad * 2.0;
        let mut profile = self.profile_dropdown.clone();
        profile.state = state(FanHit::Profile);
        profile.state.disabled = !ctx.can_write_hardware || self.profile_dropdown.state.disabled;
        profile.draw(canvas, l.profile, theme, loc)?;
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
            states: [
                FanControlMode::Auto,
                FanControlMode::Max,
                FanControlMode::Custom,
            ]
            .map(|mode| preysense_ui::controls::InteractionState {
                disabled: !ctx.can_write_hardware,
                ..state(FanHit::Mode(mode))
            })
            .to_vec(),
        };
        tabs.draw(canvas, l.modes, theme, loc)?;

        if self.fan_mode == FanControlMode::Custom {
            let card = l.editor;
            canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
            let switch = LabeledTabSwitcher {
                left_text: ctx.tr(StringKey::CPU_Fan).to_string(),
                right_text: ctx.tr(StringKey::GPU_Fan).to_string(),
                left_icon: Some("Lucide.Cpu"),
                right_icon: Some("Lucide.CircuitBoard"),
                selected_index: usize::from(self.sensor_tab == FanSensorTab::Gpu),
                left_state: state(FanHit::Sensor(FanSensorTab::Cpu)),
                right_state: state(FanHit::Sensor(FanSensorTab::Gpu)),
            };
            switch.draw(canvas, l.sensors, theme, loc)?;

            if self.supports_software_curve || self.supports_native_ec {
                let graph_rect = l.graph;
                self.active_canvas().draw(canvas, graph_rect, theme, loc)?;
                if self.fan_method == FanControlMethod::NativeEc && self.supports_native_ec {
                    let mut adv = Button::new(
                        ctx.tr(StringKey::Advanced_Stage_Editor),
                        ButtonVariant::Standard,
                    );
                    adv.icon_key = Some("Lucide.ChevronRight");
                    adv.state = state(FanHit::Advanced);
                    adv.state.disabled = !ctx.can_write_hardware;
                    adv.draw(canvas, l.advanced, theme, loc)?;
                }
            } else {
                for (id, slider) in [
                    (FanSlider::CpuBoost, &self.cpu_boost_slider),
                    (FanSlider::GpuBoost, &self.gpu_boost_slider),
                ] {
                    let mut slider = slider.clone();
                    slider.state = state(FanHit::Slider(id));
                    slider.state.disabled = !ctx.can_write_hardware || !self.slider_enabled(id);
                    let track = l.track(id);
                    slider.draw(canvas, slider_header(track), track, theme, loc)?;
                }
            }
        }

        if self.show_factory_reference {
            let ref_card = l.reference;
            canvas.fill_rounded_rect(ref_card, RadiiTokens::CARD, theme.card_bg)?;
            let rw = ref_card.width - pad * 2.0;
            let chevron = if self.factory_reference_expanded {
                "Lucide.ChevronDown"
            } else {
                "Lucide.ChevronRight"
            };
            ThemedIcon::stroke(chevron).draw(
                canvas,
                DipRect::new(
                    ref_card.x + pad,
                    l.reference_header.center_y() - 7.0,
                    14.0,
                    14.0,
                ),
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
                DipRect::new(
                    ref_card.x + pad + 20.0,
                    l.reference_header.center_y() - 12.0,
                    rw - 20.0,
                    24.0,
                ),
                &hdr_fmt,
                theme.text_primary,
                None,
            )?;
            if self.factory_reference_expanded {
                let mode_tabs = SegmentedTabs {
                    labels: PowerMode::ALL
                        .iter()
                        .map(|&m| power_mode_label(m, ctx).to_string())
                        .collect(),
                    selected_index: power_mode_to_index(self.factory_reference_mode),
                    gap_dip: 0.0,
                    states: PowerMode::ALL
                        .map(|mode| state(FanHit::ReferenceMode(mode)))
                        .to_vec(),
                };
                mode_tabs.draw(canvas, l.reference_modes, theme, loc)?;

                let ref_switch = LabeledTabSwitcher {
                    left_text: ctx.tr(StringKey::CPU_Fan).to_string(),
                    right_text: ctx.tr(StringKey::GPU_Fan).to_string(),
                    left_icon: Some("Lucide.Cpu"),
                    right_icon: Some("Lucide.CircuitBoard"),
                    selected_index: usize::from(self.factory_reference_tab == FanSensorTab::Gpu),
                    left_state: state(FanHit::ReferenceSensor(FanSensorTab::Cpu)),
                    right_state: state(FanHit::ReferenceSensor(FanSensorTab::Gpu)),
                };
                ref_switch.draw(canvas, l.reference_sensors, theme, loc)?;

                let plot_card =
                    DipRect::new(ref_card.x + pad, l.reference_sensors.y + 44.0, rw, 140.0);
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
        }

        // Collapsible Fan Settings card (hysteresis / response / CoolBoost)
        let settings_card = l.settings;
        canvas.fill_rounded_rect(settings_card, RadiiTokens::CARD, theme.card_bg)?;
        let srw = settings_card.width - pad * 2.0;
        let s_chevron = if self.settings_expanded {
            "Lucide.ChevronDown"
        } else {
            "Lucide.ChevronRight"
        };
        ThemedIcon::stroke(s_chevron).draw(
            canvas,
            DipRect::new(
                settings_card.x + pad,
                l.settings_header.center_y() - 7.0,
                14.0,
                14.0,
            ),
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
                l.settings_header.center_y() - 12.0,
                srw - 20.0,
                24.0,
            ),
            &shdr_fmt,
            theme.text_primary,
            None,
        )?;
        if self.settings_expanded {
            let sy = l.settings_header.bottom();
            super::common::draw_separator(canvas, settings_card.x + pad, sy, srw, theme)?;

            let mut hyst = self.hysteresis_slider.clone();
            hyst.title = ctx.tr(StringKey::Temperature_Hysteresis).to_string();
            hyst.state = state(FanHit::Slider(FanSlider::Hysteresis));
            hyst.state.disabled =
                !ctx.can_write_hardware || !self.slider_enabled(FanSlider::Hysteresis);
            let track = l.track(FanSlider::Hysteresis);
            hyst.draw(canvas, slider_header(track), track, theme, loc)?;

            let mut resp = self.response_slider.clone();
            resp.title = ctx.tr(StringKey::Fan_Response).to_string();
            resp.state = state(FanHit::Slider(FanSlider::Response));
            resp.state.disabled =
                !ctx.can_write_hardware || !self.slider_enabled(FanSlider::Response);
            let resp_idx = resp.draft_value.round() as i32;
            let resp_label = match resp_idx {
                0 => ctx.tr(StringKey::Fan_Response_Fast),
                2 => ctx.tr(StringKey::Fan_Response_Smooth),
                _ => ctx.tr(StringKey::Balanced),
            };
            resp.unit = format!("· {resp_label}");
            let track = l.track(FanSlider::Response);
            resp.draw(canvas, slider_header(track), track, theme, loc)?;

            if self.supports_coolboost {
                let sw = SettingSwitchRow {
                    title: ctx.tr(StringKey::CoolBoost).to_string(),
                    icon_key: None,
                    warning_tooltip: None,
                    switch: RectangularSwitch {
                        checked: self.coolboost_enabled,
                        on_text: None,
                        off_text: None,
                        state: preysense_ui::controls::InteractionState {
                            disabled: !ctx.can_write_hardware,
                            ..state(FanHit::CoolBoost)
                        },
                        automation_id: "Fans.CoolBoostSwitch".to_string(),
                    },
                };
                sw.draw(canvas, l.coolboost, theme, loc)?;
            }
        }

        if profile.popup_open {
            let hover = if let Some(FanHit::Item(i)) = self.hover {
                Some(i)
            } else {
                None
            };
            self.popup(&l).draw(canvas, ctx, &profile, hover)?;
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

    use crate::views_hw::mode_settings::click;

    #[test]
    fn wmi_custom_boost_sliders_save_without_placeholder_curves() {
        let ctx = HwViewContext::default();
        let mut v = FanCurveView::new();
        v.fan_mode = FanControlMode::Custom;
        v.supports_software_curve = false;
        v.supports_native_ec = false;
        let bounds = DipRect::new(0.0, 0.0, 560.0, v.measure_height_dip(&ctx));
        let l = v.layout(bounds);
        let cpu = l.track(FanSlider::CpuBoost);
        let gpu = l.track(FanSlider::GpuBoost);
        click(&mut v, bounds, DipRect::new(cpu.x, cpu.y, 10.0, cpu.height));
        click(
            &mut v,
            bounds,
            DipRect::new(gpu.right() - 10.0, gpu.y, 10.0, gpu.height),
        );
        assert!(v.drain_actions().is_empty());
        let save = v.footer_surface(&ctx).action_rects(l.viewport.footer)[1];
        click(&mut v, bounds, save);
        assert!(
            matches!(v.drain_actions().as_slice(),[HwViewAction::SaveFanProfile{cpu_boost_pct:0,gpu_boost_pct:100,cpu_curve,gpu_curve,..}] if cpu_curve.is_empty() && gpu_curve.is_empty())
        );
    }
    #[test]
    fn custom_graph_drag_and_save_use_same_profile_and_rendered_coordinates() {
        let ctx = HwViewContext::default();
        let mut v = FanCurveView::new();
        let bounds = DipRect::new(0.0, 0.0, 560.0, 900.0);
        let l = v.layout(bounds);
        let combo = combo_rect(l.profile, v.profile_dropdown.min_dropdown_width);
        click(&mut v, bounds, combo);
        assert!(v.profile_dropdown.popup_open);
        let first = DipRect::new(
            combo.x,
            combo.bottom() + 4.0,
            combo.width,
            SpacingTokens::DROPDOWN_HEIGHT,
        );
        click(&mut v, bounds, first);
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::SelectPerformanceMode(PowerMode::Eco)]
        );
        let modes = l.modes;
        click(
            &mut v,
            bounds,
            DipRect::new(
                modes.right() - modes.width / 3.0,
                modes.y,
                modes.width / 3.0,
                modes.height,
            ),
        );
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::SelectFanMode(FanControlMode::Custom)]
        );
        let l = v.layout(bounds);
        let plot = v.cpu_canvas.plot_rect(l.graph);
        let start = v.cpu_canvas.handle_position(plot, &v.cpu_canvas.points[0]);
        let end = DipPoint::new(
            v.cpu_canvas.temp_to_x(plot, 20),
            v.cpu_canvas.value_to_y(plot, 1700),
        );
        assert!(v.handle_pointer_down(start, MouseButton::Left, bounds, &ctx));
        assert!(v.handle_pointer_move(end, bounds, &ctx));
        assert_eq!(v.cpu_canvas.points[0], FanGraphPoint::software(0, 20, 1700));
        v.handle_pointer_up(end, MouseButton::Left, bounds, &ctx);
        assert!(v.drain_actions().is_empty());
        let save = v.footer_surface(&ctx).action_rects(l.viewport.footer)[1];
        click(&mut v, bounds, save);
        assert!(
            matches!(v.drain_actions().as_slice(),[HwViewAction::SaveFanProfile{mode:PowerMode::Eco,fan_mode:FanControlMode::Custom,cpu_curve,..}] if cpu_curve[0]==(20,1700))
        );
        assert!(v.handle_pointer_down(end, MouseButton::Right, bounds, &ctx));
        assert_eq!(v.cpu_canvas.points.len(), 2);
        assert_eq!(v.gpu_canvas.points.len(), 2);
        let new_point = DipPoint::new(
            v.cpu_canvas.temp_to_x(plot, 75),
            v.cpu_canvas.value_to_y(plot, 3400),
        );
        for _ in 0..2 {
            v.handle_pointer_down(new_point, MouseButton::Left, bounds, &ctx);
            v.handle_pointer_up(new_point, MouseButton::Left, bounds, &ctx);
        }
        assert_eq!(v.cpu_canvas.points[1], FanGraphPoint::software(1, 75, 3400));
        assert_eq!(v.gpu_canvas.points[1], FanGraphPoint::software(1, 75, 4000));
        click(
            &mut v,
            bounds,
            DipRect::new(
                l.sensors.center_x(),
                l.sensors.y,
                l.sensors.width / 2.0,
                l.sensors.height,
            ),
        );
        assert_eq!(v.sensor_tab, FanSensorTab::Gpu);
    }

    #[test]
    fn firmware_pointer_preserves_stage_zero_and_opens_editor() {
        let ctx = HwViewContext::default();
        let mut v = FanCurveView::new();
        v.fan_mode = FanControlMode::Custom;
        v.select_fan_method(FanControlMethod::NativeEc);
        v.drain_actions();
        v.cpu_canvas.points = vec![
            FanGraphPoint::firmware_lead_in(2200),
            FanGraphPoint::firmware_stage(11, 100, 6800),
        ];
        let bounds = DipRect::new(0.0, 0.0, 560.0, 900.0);
        let l = v.layout(bounds);
        let plot = v.cpu_canvas.plot_rect(l.graph);
        let first = v.cpu_canvas.handle_position(plot, &v.cpu_canvas.points[0]);
        let end = DipPoint::new(plot.right(), plot.bottom());
        v.handle_pointer_down(first, MouseButton::Left, bounds, &ctx);
        v.handle_pointer_up(end, MouseButton::Left, bounds, &ctx);
        assert_eq!(v.cpu_canvas.points[0], FanGraphPoint::firmware_lead_in(0));
        assert!(!v.handle_key_down(0x2e, &ctx));
        assert_eq!(
            v.cpu_canvas
                .hit_test_handle(l.graph, DipPoint::new(plot.right(), plot.y)),
            None
        );
        click(&mut v, bounds, l.advanced);
        assert_eq!(v.drain_actions(), [HwViewAction::OpenNativeEcStageEditor]);
    }

    #[test]
    fn fan_settings_emit_on_release_and_reference_is_read_only() {
        let ctx = HwViewContext::default();
        let mut v = FanCurveView::new();
        v.supports_coolboost = true;
        v.show_factory_reference = true;
        let bounds = DipRect::new(0.0, 0.0, 560.0, 900.0);
        let l = v.layout(bounds);
        click(&mut v, bounds, l.reference_header);
        let l = v.layout(bounds);
        click(
            &mut v,
            bounds,
            DipRect::new(l.reference_modes.x, l.reference_modes.y, 40.0, 30.0),
        );
        assert_eq!(v.factory_reference_mode, PowerMode::Eco);
        assert_eq!(v.selected_mode, PowerMode::Balanced);
        click(&mut v, bounds, l.settings_header);
        let l = v.layout(bounds);
        for id in [FanSlider::Hysteresis, FanSlider::Response] {
            let r = l.track(id);
            let pt = DipPoint::new(r.x + 1.0, r.center_y());
            v.handle_pointer_down(pt, MouseButton::Left, bounds, &ctx);
            let end = DipPoint::new(r.right(), r.center_y());
            v.handle_pointer_up(end, MouseButton::Left, bounds, &ctx);
        }
        click(&mut v, bounds, switch_rect(l.coolboost));
        let reset = v.footer_surface(&ctx).action_rects(l.viewport.footer)[0];
        click(&mut v, bounds, reset);
        assert_eq!(
            v.drain_actions(),
            [
                HwViewAction::SetFanHysteresis(5),
                HwViewAction::SetFanResponseLevel(2),
                HwViewAction::SetCoolBoost(true),
                HwViewAction::ResetFanProfile(PowerMode::Balanced)
            ]
        );
    }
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
