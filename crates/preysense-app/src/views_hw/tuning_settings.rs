//! `TuningSettings.Window` — standalone Tuning & Fan Settings dialog
//! (width 460, child dialog owned by `Tuning.Window`, no footer Close button).

use std::time::Instant;

use preysense_contracts::FanControlMethod;
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, InteractionState, RectangularSwitch, SettingSliderRow, SettingSwitchRow,
    ThemedIcon, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::motion::{MotionEngine, animations_allowed_for};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};
use preysense_ui::window::MouseButton;

use crate::automation_ids;
use crate::tuning_view_state::{CpuThermalLimitEditor, CpuThermalLimitStatus};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, dip_rect_to_screen_px, draw_localized_title_bar,
    draw_section_heading, finish_uia_root, push_close_button_uia, push_uia_node,
    standard_content_rect,
};

const PROCHOT_FALLBACK_MAX_CELSIUS: i32 = 105;

const NODE_EPO_SW: u64 = 0x3501;
const NODE_COOLBOOST_SW: u64 = 0x3504;
const NODE_FAN_METHOD_SW: u64 = 0x3505;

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
    .with_align(TextAlign::Leading, VerticalAlign::Center)
    .with_ellipsis(true);
    let number = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_BODY,
        TextWeight::SemiBold,
        ctx.locale_code(),
    )
    .with_tabular(true)
    .with_align(TextAlign::Trailing, VerticalAlign::Center);
    let val_w = canvas
        .text_cache_mut()
        .measure_text(value, &number, header.width * 0.5, header.height, None)?
        .width
        .min(header.width * 0.5);
    let title_rect = DipRect::new(
        header.x,
        header.y,
        (header.width - val_w - 8.0).max(0.0),
        header.height,
    );
    canvas.draw_text(&slider.title, title_rect, &label, color, None)?;
    canvas.draw_text(value, header, &number, color, None)?;
    slider.draw(canvas, DipRect::ZERO, track, &ctx.theme, ctx.locale_code())
}

fn switch_rect(row: DipRect) -> DipRect {
    DipRect::new(
        row.right() - SpacingTokens::SWITCH_WIDTH,
        row.center_y() - SpacingTokens::SWITCH_HEIGHT * 0.5,
        SpacingTokens::SWITCH_WIDTH,
        SpacingTokens::SWITCH_HEIGHT,
    )
}

fn slider_header(track: DipRect) -> DipRect {
    DipRect::new(track.x, track.y - 22.0, track.width, 22.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsHit {
    Epo,
    ThermalSlider,
    ThermalReset,
    ThermalSave,
    CoolBoost,
    FanMethod,
    Hysteresis,
    Response,
    ResponseStop(u8),
}

struct SettingsLayout {
    tuning_card: DipRect,
    epo: DipRect,
    thermal: DipRect,
    thermal_track: DipRect,
    thermal_reset: DipRect,
    thermal_save: DipRect,
    coolboost: DipRect,
    fan_card: DipRect,
    method_row: DipRect,
    method_tabs: DipRect,
    hyst_track: DipRect,
    resp_track: DipRect,
    resp_labels: [DipRect; 3],
}

/// View state for `TuningSettings.Window`.
#[derive(Debug, Clone)]
pub struct TuningSettingsView {
    pub title_bar: WindowTitleBar,

    // Tuning Settings
    pub intel_epo_supported: bool,
    pub intel_epo_blocking: bool,
    pub intel_epo_ownership_enabled: bool,
    pub intel_epo_override_stale: bool,
    pub intel_epo_status_text: String,

    pub thermal_limit_supported: bool,
    pub thermal_limit_editor: CpuThermalLimitEditor,
    pub thermal_limit_prochot_celsius: Option<i32>,
    pub thermal_limit_tj_max_celsius: Option<i32>,
    pub thermal_limit_factory_celsius: Option<i32>,
    thermal_limit_applied_celsius: Option<i32>,
    thermal_limit_requires_reset: bool,
    pub thermal_slider: SettingSliderRow,

    pub status_text: String,

    pub supports_coolboost: bool,
    pub coolboost_enabled: bool,

    // Fan Settings
    pub supports_software_curve: bool,
    pub supports_native_ec: bool,
    pub fan_method: FanControlMethod,
    pub hysteresis_slider: SettingSliderRow,
    pub response_slider: SettingSliderRow,
    method_switch_width: f32,

    hover: Option<SettingsHit>,
    pressed: Option<SettingsHit>,
    motion: MotionEngine,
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

        let mut thermal_slider = SettingSliderRow::new("", 70.0, 105.0, 100.0);
        thermal_slider.drag_snap_step = 1.0;
        thermal_slider.small_change = 1.0;
        thermal_slider.large_change = 5.0;
        thermal_slider.step_increment = 1.0;
        thermal_slider.unit = "°C".to_string();
        thermal_slider.automation_id = "TuningSettings.ThermalSlider".to_string();

        let mut hysteresis_slider = SettingSliderRow::new("", 0.0, 15.0, 3.0);
        hysteresis_slider.small_change = 1.0;
        hysteresis_slider.large_change = 2.0;
        hysteresis_slider.drag_snap_step = 1.0;
        hysteresis_slider.step_increment = 1.0;
        hysteresis_slider.unit = "°C".to_string();
        hysteresis_slider.automation_id = "TuningSettings.SliderHysteresis".to_string();

        let mut response_slider = SettingSliderRow::new("", 0.0, 2.0, 1.0);
        response_slider.small_change = 1.0;
        response_slider.large_change = 1.0;
        response_slider.drag_snap_step = 1.0;
        response_slider.step_increment = 1.0;
        response_slider.automation_id = "TuningSettings.SliderResponse".to_string();

        Self {
            title_bar,
            intel_epo_supported: false,
            intel_epo_blocking: false,
            intel_epo_ownership_enabled: false,
            intel_epo_override_stale: false,
            intel_epo_status_text: String::new(),
            thermal_limit_supported: false,
            thermal_limit_editor: CpuThermalLimitEditor::new(CpuThermalLimitStatus {
                can_write: false,
                enabled: false,
                tj_max_celsius: Some(105),
                factory_celsius: Some(100),
                target_celsius: Some(100),
                minimum_celsius: 70,
                requires_reset: false,
            }),
            thermal_limit_prochot_celsius: None,
            thermal_limit_tj_max_celsius: None,
            thermal_limit_factory_celsius: None,
            thermal_limit_applied_celsius: None,
            thermal_limit_requires_reset: false,
            thermal_slider,
            status_text: String::new(),
            supports_coolboost: false,
            coolboost_enabled: false,
            supports_software_curve: false,
            supports_native_ec: false,
            fan_method: FanControlMethod::Software,
            hysteresis_slider,
            response_slider,
            method_switch_width: 164.0,
            hover: None,
            pressed: None,
            motion: MotionEngine::default(),
            pending_actions: Vec::new(),
        }
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.motion
            .set_animations_allowed(animations_allowed_for(reduced));
    }

    pub fn set_thermal_limit_status(
        &mut self,
        status: CpuThermalLimitStatus,
        effective_prochot_celsius: Option<i32>,
    ) {
        self.thermal_limit_supported =
            status.tj_max_celsius.is_some() || effective_prochot_celsius.is_some();
        self.thermal_limit_tj_max_celsius = status.tj_max_celsius;
        self.thermal_limit_factory_celsius = status.factory_celsius;
        self.thermal_limit_applied_celsius = status.target_celsius.or(status.factory_celsius);
        self.thermal_limit_requires_reset = status.requires_reset;
        self.thermal_limit_prochot_celsius = effective_prochot_celsius
            .or(status.target_celsius)
            .or(status.factory_celsius);
        let max_c = status
            .tj_max_celsius
            .unwrap_or(PROCHOT_FALLBACK_MAX_CELSIUS)
            .max(status.minimum_celsius);
        self.thermal_slider.min = f64::from(status.minimum_celsius);
        self.thermal_slider.max = f64::from(max_c);
        self.thermal_limit_editor.apply_status(status);
        let draft = self.thermal_limit_editor.ui_state().draft_target_c;
        self.thermal_slider.set_value_from_code(f64::from(draft));
    }

    fn thermal_save_enabled(&self) -> bool {
        let draft = self.thermal_limit_editor.ui_state().draft_target_c;
        self.thermal_limit_editor.can_set()
            && self
                .thermal_limit_applied_celsius
                .is_some_and(|applied| draft != applied)
    }

    fn thermal_reset_enabled(&self) -> bool {
        let draft = self.thermal_limit_editor.ui_state().draft_target_c;
        let differs_from_stock = self
            .thermal_limit_factory_celsius
            .is_some_and(|stock| draft != stock);
        self.thermal_limit_editor.can_set()
            && (differs_from_stock || self.thermal_limit_requires_reset)
    }

    fn thermal_reset_label(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::Reset).to_owned()
    }

    fn thermal_factory_pill_label(&self, ctx: &HwViewContext) -> Option<String> {
        self.thermal_limit_factory_celsius
            .map(|stock| format!("{} {stock} °C", ctx.tr(StringKey::Factory)))
    }

    pub fn sync_locale(&mut self, ctx: &HwViewContext) {
        let longest = [
            StringKey::Fan_Method_Software,
            StringKey::Fan_Method_NativeEc,
        ]
        .into_iter()
        .map(|key| ctx.tr(key).chars().count())
        .max()
        .unwrap_or(0);
        self.method_switch_width = (148.0 + longest.saturating_sub(8) as f32 * 10.0).min(216.0);
        self.hysteresis_slider.title = ctx.tr(StringKey::Temperature_Hysteresis).to_string();
        self.response_slider.title = ctx.tr(StringKey::Fan_Response).to_string();
    }

    pub fn set_coolboost_enabled(&mut self, enabled: bool) {
        let prev = self.coolboost_enabled;
        if prev != enabled {
            self.coolboost_enabled = enabled;
            if self.supports_coolboost {
                self.motion
                    .trigger_switch_progress(NODE_COOLBOOST_SW, prev, enabled, Instant::now());
            }
        }
    }

    pub fn set_fan_method(&mut self, method: FanControlMethod) {
        let prev = self.fan_method == FanControlMethod::NativeEc;
        let next = method == FanControlMethod::NativeEc;
        if self.fan_method != method {
            self.fan_method = method;
            if self.show_custom_method_row() && prev != next {
                self.motion
                    .trigger_switch_progress(NODE_FAN_METHOD_SW, prev, next, Instant::now());
            }
        }
    }

    pub fn set_intel_epo_ownership(&mut self, enabled: bool) {
        let prev = self.intel_epo_ownership_enabled;
        if prev != enabled {
            self.intel_epo_ownership_enabled = enabled;
            if self.intel_epo_supported {
                self.motion
                    .trigger_switch_progress(NODE_EPO_SW, prev, enabled, Instant::now());
            }
        }
    }

    fn show_custom_method_row(&self) -> bool {
        self.supports_software_curve && self.supports_native_ec
    }

    fn show_software_settings(&self) -> bool {
        self.supports_software_curve && self.fan_method == FanControlMethod::Software
    }

    fn show_tuning_card(&self) -> bool {
        self.intel_epo_supported || self.thermal_limit_supported || self.supports_coolboost
    }

    fn show_fan_card(&self) -> bool {
        self.show_custom_method_row() || self.show_software_settings()
    }

    fn epo_row_height(&self) -> f32 {
        if self.intel_epo_status_text.is_empty() {
            38.0
        } else {
            52.0
        }
    }

    fn prochot_section_height(&self, _animated: bool) -> f32 {
        if !self.thermal_limit_supported {
            return 0.0;
        }
        98.0
    }

    fn tuning_card_height(&self, animated: bool) -> f32 {
        if !self.show_tuning_card() {
            return 0.0;
        }
        let mut body = 0.0;
        if self.intel_epo_supported {
            body += self.epo_row_height();
        }
        if self.thermal_limit_supported {
            body += self.prochot_section_height(animated);
        }
        if self.supports_coolboost {
            body += 38.0;
        }
        44.0 + body + SpacingTokens::CARD_PADDING
    }

    fn fan_card_height(&self) -> f32 {
        if !self.show_fan_card() {
            return 0.0;
        }
        let mut body = 8.0;
        if self.show_custom_method_row() {
            body += 44.0;
        }
        if self.show_software_settings() {
            body += 58.0 + 78.0;
        }
        44.0 + body + SpacingTokens::CARD_PADDING
    }

    fn layout(&self, bounds: DipRect, animated: bool) -> SettingsLayout {
        let margin = SpacingTokens::WINDOW_CONTENT_MARGIN;
        let pad = SpacingTokens::CARD_PADDING;
        let mut y = bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + margin.top;
        let tuning_h = self.tuning_card_height(animated);
        let tuning_card = if tuning_h > 0.0 {
            let r = standard_content_rect(bounds, y, tuning_h);
            y = r.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
            r
        } else {
            DipRect::ZERO
        };

        let card_row = |card: DipRect, oy: f32, h: f32| {
            DipRect::new(card.x + pad, card.y + oy, (card.width - 2.0 * pad).max(0.0), h)
        };
        let mut cur_y = 44.0;
        let epo = if self.intel_epo_supported {
            let r = card_row(tuning_card, cur_y + 6.0, 26.0);
            cur_y += self.epo_row_height();
            r
        } else {
            DipRect::ZERO
        };
        let prochot_y = cur_y;
        let thermal = if self.thermal_limit_supported {
            card_row(tuning_card, prochot_y + 6.0, 24.0)
        } else {
            DipRect::ZERO
        };
        let thermal_track = DipRect::new(
            thermal.x,
            tuning_card.y + prochot_y + 30.0,
            thermal.width,
            28.0,
        );
        let btn_w = 72.0_f32;
        let btn_h = 26.0_f32;
        let btn_y = thermal_track.bottom() + 8.0;
        let thermal_save = DipRect::new(thermal.right() - btn_w, btn_y, btn_w, btn_h);
        let thermal_reset = DipRect::new(thermal_save.x - 6.0 - btn_w, btn_y, btn_w, btn_h);
        if self.thermal_limit_supported {
            cur_y += self.prochot_section_height(animated);
        }
        let coolboost = if self.supports_coolboost {
            card_row(tuning_card, cur_y + 6.0, 26.0)
        } else {
            DipRect::ZERO
        };

        let fan_h = self.fan_card_height();
        let fan_card = if fan_h > 0.0 {
            standard_content_rect(bounds, y, fan_h)
        } else {
            DipRect::ZERO
        };
        let mut fy = 48.0;
        let (method_row, method_tabs) = if self.show_custom_method_row() {
            let row = card_row(fan_card, fy, 32.0);
            let w = self.method_switch_width.min(row.width * 0.56).max(120.0);
            let tabs = DipRect::new(row.right() - w, row.y + 1.0, w, 30.0);
            fy += 44.0;
            (row, tabs)
        } else {
            (DipRect::ZERO, DipRect::ZERO)
        };
        let (hyst_track, resp_track, resp_labels) = if self.show_software_settings() {
            let hyst = card_row(fan_card, fy + 22.0, 30.0);
            fy += 58.0;
            let resp = card_row(fan_card, fy + 22.0, 30.0);
            let third = resp.width / 3.0;
            let ly = resp.bottom() + 4.0;
            let labels = [
                DipRect::new(resp.x, ly, third, 18.0),
                DipRect::new(resp.x + third, ly, third, 18.0),
                DipRect::new(resp.x + third * 2.0, ly, third, 18.0),
            ];
            (hyst, resp, labels)
        } else {
            (DipRect::ZERO, DipRect::ZERO, [DipRect::ZERO; 3])
        };

        SettingsLayout {
            tuning_card,
            epo,
            thermal,
            thermal_track,
            thermal_reset,
            thermal_save,
            coolboost,
            fan_card,
            method_row,
            method_tabs,
            hyst_track,
            resp_track,
            resp_labels,
        }
    }

    fn thermal_editable(&self, ctx: &HwViewContext) -> bool {
        ctx.can_write_hardware && self.thermal_limit_supported && self.thermal_limit_editor.can_set()
    }

    fn tj_max_label(&self, ctx: &HwViewContext) -> String {
        let tj_max_str = self
            .thermal_limit_tj_max_celsius
            .map(|c| format!("{c} °C"))
            .unwrap_or_else(|| preysense_i18n::EM_DASH.to_string());
        preysense_i18n::format_key(
            ctx.locale,
            StringKey::CPU_Thermal_Limit_Tj_Max_0,
            &[&tj_max_str],
        )
    }

    fn response_label_for(idx: i32, ctx: &HwViewContext) -> &'static str {
        match idx {
            0 => ctx.tr(StringKey::Fan_Response_Fast),
            2 => ctx.tr(StringKey::Fan_Response_Smooth),
            _ => ctx.tr(StringKey::Balanced),
        }
    }

    fn method_switch(&self, hover: Option<SettingsHit>, ctx: &HwViewContext) -> RectangularSwitch {
        RectangularSwitch {
            checked: self.fan_method == FanControlMethod::NativeEc,
            on_text: Some(ctx.tr(StringKey::Fan_Method_NativeEc).to_owned()),
            off_text: Some(ctx.tr(StringKey::Fan_Method_Software).to_owned()),
            state: InteractionState {
                hovered: hover == Some(SettingsHit::FanMethod),
                pressed: self.pressed == Some(SettingsHit::FanMethod),
                disabled: !ctx.can_write_hardware || !self.show_custom_method_row(),
                keyboard_focused: false,
            },
            automation_id: "TuningSettings.MethodSwitch".to_string(),
        }
    }

    fn hit_at(
        &self,
        l: &SettingsLayout,
        _bounds: DipRect,
        pt: DipPoint,
        ctx: &HwViewContext,
    ) -> Option<SettingsHit> {
        if !ctx.can_write_hardware {
            return None;
        }
        if self.intel_epo_supported && switch_rect(l.epo).contains(pt) {
            return Some(SettingsHit::Epo);
        }
        if self.thermal_editable(ctx) {
            if self.thermal_reset_enabled() && l.thermal_reset.contains(pt) {
                return Some(SettingsHit::ThermalReset);
            }
            if self.thermal_save_enabled() && l.thermal_save.contains(pt) {
                return Some(SettingsHit::ThermalSave);
            }
            if l.thermal_track.contains(pt) {
                return Some(SettingsHit::ThermalSlider);
            }
        }
        if self.supports_coolboost && switch_rect(l.coolboost).contains(pt) {
            return Some(SettingsHit::CoolBoost);
        }
        if self.show_custom_method_row() && l.method_tabs.contains(pt) {
            return Some(SettingsHit::FanMethod);
        }
        if self.show_software_settings() {
            if l.hyst_track.contains(pt) {
                return Some(SettingsHit::Hysteresis);
            }
            if l.resp_track.contains(pt) {
                return Some(SettingsHit::Response);
            }
            if let Some(stop) = l.resp_labels.iter().position(|r| r.contains(pt)) {
                return Some(SettingsHit::ResponseStop(stop as u8));
            }
        }
        None
    }

    fn slider_hit_at(
        &self,
        l: &SettingsLayout,
        pt: DipPoint,
        ctx: &HwViewContext,
    ) -> Option<SettingsHit> {
        if !ctx.can_write_hardware {
            return None;
        }
        if self.thermal_editable(ctx) && l.thermal_track.contains(pt) {
            return Some(SettingsHit::ThermalSlider);
        }
        if self.show_software_settings() {
            if l.hyst_track.contains(pt) {
                return Some(SettingsHit::Hysteresis);
            }
            if l.resp_track.contains(pt) {
                return Some(SettingsHit::Response);
            }
        }
        None
    }

    fn activate(&mut self, hit: SettingsHit, _bounds: DipRect) {
        let now = Instant::now();
        match hit {
            SettingsHit::Epo => {
                let prev = self.intel_epo_ownership_enabled;
                let next = !prev;
                self.intel_epo_ownership_enabled = next;
                self.motion
                    .trigger_switch_progress(NODE_EPO_SW, prev, next, now);
                self.pending_actions
                    .push(HwViewAction::SetIntelEpoOwnership(next));
            }
            SettingsHit::ThermalSlider => {}
            SettingsHit::ThermalReset => {
                if let Some(stock) = self.thermal_limit_factory_celsius {
                    self.thermal_limit_editor.set_target_draft(stock);
                    self.thermal_slider.set_value_from_code(f64::from(stock));
                }
                if self.thermal_limit_requires_reset {
                    self.pending_actions
                        .push(HwViewAction::CommitCpuThermalLimit {
                            enabled: false,
                            target_celsius: None,
                            reset: true,
                        });
                }
            }
            SettingsHit::ThermalSave => {
                if self.thermal_save_enabled() {
                    let target = self.thermal_limit_editor.ui_state().draft_target_c;
                    let is_stock = self.thermal_limit_factory_celsius == Some(target);
                    self.pending_actions
                        .push(HwViewAction::CommitCpuThermalLimit {
                            enabled: !is_stock,
                            target_celsius: (!is_stock).then_some(target),
                            reset: is_stock,
                        });
                }
            }
            SettingsHit::CoolBoost => {
                let prev = self.coolboost_enabled;
                let next = !prev;
                self.coolboost_enabled = next;
                self.motion
                    .trigger_switch_progress(NODE_COOLBOOST_SW, prev, next, now);
                self.pending_actions
                    .push(HwViewAction::SetCoolBoost(next));
            }
            SettingsHit::FanMethod => {
                let prev = self.fan_method == FanControlMethod::NativeEc;
                let next_method = if prev {
                    FanControlMethod::Software
                } else {
                    FanControlMethod::NativeEc
                };
                self.fan_method = next_method;
                self.motion
                    .trigger_switch_progress(NODE_FAN_METHOD_SW, prev, !prev, now);
                self.pending_actions
                    .push(HwViewAction::SelectFanMethod(next_method));
            }
            SettingsHit::ResponseStop(stop) => {
                let clamped = stop.min(2);
                let prev = self.response_slider.committed_value.round() as u8;
                self.response_slider.set_value_from_code(f64::from(clamped));
                if clamped != prev {
                    self.pending_actions
                        .push(HwViewAction::SetFanResponseLevel(clamped));
                }
            }
            SettingsHit::Hysteresis | SettingsHit::Response => {}
        }
    }
}

impl HwViewSurface for TuningSettingsView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::TuningSettings
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::Tuning_Settings).to_string()
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
    }

    fn poll_motion(&mut self, now: Instant) -> bool {
        !self.motion.tick(now).is_empty()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.motion.next_deadline(Instant::now())
    }

    fn cursor_hint(
        &self,
        pt: DipPoint,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Option<preysense_ui::window::CursorKind> {
        let l = self.layout(bounds, true);
        self.hit_at(&l, bounds, pt, ctx)
            .map(|_| preysense_ui::window::CursorKind::Hand)
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let th = self.tuning_card_height(false);
        let fh = self.fan_card_height();
        let gap = if th > 0.0 && fh > 0.0 {
            SpacingTokens::MAIN_SECTION_MARGIN
        } else {
            0.0
        };
        let total = SpacingTokens::TITLE_BAR_HEIGHT
            + SpacingTokens::WINDOW_CONTENT_MARGIN.vertical()
            + th
            + gap
            + fh;
        total.max(90.0).min(ctx.max_work_height_dip())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let l = self.layout(bounds, true);
        let now = Instant::now();
        let mut changed = false;
        if let Some(pressed) = self.pressed {
            match pressed {
                SettingsHit::ThermalSlider if self.thermal_slider.state.pressed => {
                    let old = self.thermal_slider.draft_value;
                    let v = self.thermal_slider.drag_to_x(l.thermal_track, pt.x, now);
                    self.thermal_limit_editor.set_target_draft(v.round() as i32);
                    return v != old;
                }
                SettingsHit::Hysteresis if self.hysteresis_slider.state.pressed => {
                    let old = self.hysteresis_slider.draft_value;
                    return self.hysteresis_slider.drag_to_x(l.hyst_track, pt.x, now) != old;
                }
                SettingsHit::Response if self.response_slider.state.pressed => {
                    let old = self.response_slider.draft_value;
                    return self.response_slider.drag_to_x(l.resp_track, pt.x, now) != old;
                }
                _ => {}
            }
        }
        let next_hover = self.hit_at(&l, bounds, pt, ctx);
        let prev_hover = std::mem::replace(&mut self.hover, next_hover);
        if prev_hover != next_hover {
            changed = true;
        }
        self.thermal_slider.state.hovered = next_hover == Some(SettingsHit::ThermalSlider);
        self.hysteresis_slider.state.hovered = next_hover == Some(SettingsHit::Hysteresis);
        self.response_slider.state.hovered = next_hover == Some(SettingsHit::Response);
        changed
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        let l = self.layout(bounds, true);
        if let Some(slider_hit) = self.slider_hit_at(&l, pt, ctx) {
            self.pressed = Some(slider_hit);
            match slider_hit {
                SettingsHit::ThermalSlider => self.thermal_slider.state.pressed = true,
                SettingsHit::Hysteresis => self.hysteresis_slider.state.pressed = true,
                SettingsHit::Response => self.response_slider.state.pressed = true,
                _ => {}
            }
            self.handle_pointer_move(pt, bounds, ctx);
            return true;
        }
        if let Some(hit) = self.hit_at(&l, bounds, pt, ctx) {
            self.pressed = Some(hit);
            self.hover = Some(hit);
            return true;
        }
        false
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        let Some(pressed) = self.pressed.take() else {
            return false;
        };
        let l = self.layout(bounds, true);
        match pressed {
            SettingsHit::ThermalSlider if self.thermal_slider.state.pressed => {
                self.thermal_slider.state.pressed = false;
                let _ = finish_slider(&mut self.thermal_slider);
                return true;
            }
            SettingsHit::Hysteresis if self.hysteresis_slider.state.pressed => {
                self.hysteresis_slider.state.pressed = false;
                if let Some(v) = finish_slider(&mut self.hysteresis_slider) {
                    self.pending_actions
                        .push(HwViewAction::SetFanHysteresis(v.round().clamp(0.0, 15.0) as u8));
                }
                return true;
            }
            SettingsHit::Response if self.response_slider.state.pressed => {
                self.response_slider.state.pressed = false;
                if let Some(v) = finish_slider(&mut self.response_slider) {
                    self.pending_actions
                        .push(HwViewAction::SetFanResponseLevel(
                            v.round().clamp(0.0, 2.0) as u8,
                        ));
                }
                return true;
            }
            other => {
                if self.hit_at(&l, bounds, pt, ctx) == Some(other) {
                    self.activate(other, bounds);
                }
            }
        }
        true
    }

    fn handle_mouse_wheel(
        &mut self,
        _pt: DipPoint,
        _delta_notches: f32,
        _bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        false
    }

    fn handle_pointer_leave(&mut self) {
        self.hover = None;
        self.thermal_slider.state.hovered = false;
        self.hysteresis_slider.state.hovered = false;
        self.response_slider.state.hovered = false;
    }

    fn handle_key_down(&mut self, _vk: u16, _ctx: &HwViewContext) -> bool {
        false
    }

    fn cancel_pointer(&mut self) {
        self.pressed = None;
        self.hover = None;
        for slider in [
            &mut self.thermal_slider,
            &mut self.hysteresis_slider,
            &mut self.response_slider,
        ] {
            if std::mem::take(&mut slider.state.pressed) {
                slider.cancel_drag();
            }
            slider.state.hovered = false;
        }
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1101;
        let mut children = Vec::new();
        let l = self.layout(ctx.client_bounds(origin_px), true);
        let px = |r: DipRect| dip_rect_to_screen_px(r, origin_px, ctx.dpi);
        if self.intel_epo_supported {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1103,
                "TuningSettings.IntelEpoToggle",
                ctx.tr(StringKey::Intel_EPO_Ownership),
                UiaControlKind::CheckBox,
                px(switch_rect(l.epo)),
                ctx.can_write_hardware,
                None,
                Some(self.intel_epo_ownership_enabled),
                None,
                None,
            );
        }
        if self.thermal_limit_supported {
            let ui = self.thermal_limit_editor.ui_state();
            let editable = self.thermal_editable(ctx);
            push_uia_node(
                store,
                root_id,
                &mut children,
                1110,
                &self.thermal_slider.automation_id,
                ctx.tr(StringKey::CPU_Thermal_Limit_Title),
                UiaControlKind::Slider,
                px(l.thermal_track),
                editable,
                Some(format!("{} °C", ui.draft_target_c)),
                None,
                Some(UiaRangeState {
                    value: f64::from(ui.draft_target_c),
                    min: self.thermal_slider.min,
                    max: self.thermal_slider.max,
                    small_change: 1.0,
                    large_change: 5.0,
                }),
                None,
            );
            push_uia_node(
                store,
                root_id,
                &mut children,
                1111,
                "TuningSettings.ThermalReset",
                &self.thermal_reset_label(ctx),
                UiaControlKind::Button,
                px(l.thermal_reset),
                editable && self.thermal_reset_enabled(),
                None,
                None,
                None,
                None,
            );
            push_uia_node(
                store,
                root_id,
                &mut children,
                1112,
                "TuningSettings.ThermalSave",
                ctx.tr(StringKey::Save),
                UiaControlKind::Button,
                px(l.thermal_save),
                editable && self.thermal_save_enabled(),
                None,
                None,
                None,
                None,
            );
        }
        if self.supports_coolboost {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1105,
                "TuningSettings.CoolBoostSwitch",
                ctx.tr(StringKey::CoolBoost),
                UiaControlKind::CheckBox,
                px(switch_rect(l.coolboost)),
                ctx.can_write_hardware,
                None,
                Some(self.coolboost_enabled),
                None,
                None,
            );
        }
        if self.show_custom_method_row() {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1106,
                "TuningSettings.MethodSwitch",
                ctx.tr(StringKey::Custom_Fan_Control),
                UiaControlKind::CheckBox,
                px(l.method_tabs),
                ctx.can_write_hardware,
                None,
                Some(self.fan_method == FanControlMethod::NativeEc),
                None,
                None,
            );
        }
        if self.show_software_settings() {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1107,
                &self.hysteresis_slider.automation_id,
                ctx.tr(StringKey::Temperature_Hysteresis),
                UiaControlKind::Slider,
                px(l.hyst_track),
                ctx.can_write_hardware,
                Some(format!("{} °C", self.hysteresis_slider.draft_value.round() as i32)),
                None,
                Some(UiaRangeState {
                    value: self.hysteresis_slider.draft_value,
                    min: self.hysteresis_slider.min,
                    max: self.hysteresis_slider.max,
                    small_change: 1.0,
                    large_change: 2.0,
                }),
                None,
            );
            let resp_idx = self.response_slider.draft_value.round().clamp(0.0, 2.0) as i32;
            push_uia_node(
                store,
                root_id,
                &mut children,
                1108,
                &self.response_slider.automation_id,
                ctx.tr(StringKey::Fan_Response),
                UiaControlKind::Slider,
                px(l.resp_track),
                ctx.can_write_hardware,
                Some(Self::response_label_for(resp_idx, ctx).to_string()),
                None,
                Some(UiaRangeState {
                    value: self.response_slider.draft_value,
                    min: 0.0,
                    max: 2.0,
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
        let pad = SpacingTokens::CARD_PADDING;
        let bar = DipRect::new(
            bounds.x,
            bounds.y,
            bounds.width,
            SpacingTokens::TITLE_BAR_HEIGHT,
        );
        draw_localized_title_bar(&self.title_bar, canvas, bar, theme, loc, &self.title(ctx))?;

        let l = self.layout(bounds, true);
        let state_for = |hit: SettingsHit, disabled: bool| InteractionState {
            hovered: !disabled && self.hover == Some(hit),
            pressed: !disabled && self.pressed == Some(hit),
            disabled,
            keyboard_focused: false,
        };
        let enabled = ctx.can_write_hardware;

        if self.show_tuning_card() {
            let card = l.tuning_card;
            let rw = (card.width - pad * 2.0).max(0.0);
            canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
            draw_section_heading(
                canvas,
                DipRect::new(card.x + pad, card.y + 10.0, rw, 24.0),
                ctx.tr(StringKey::Tuning_Settings),
                theme,
                loc,
            )?;

            if self.intel_epo_supported {
                let sw = SettingSwitchRow {
                    title: ctx.tr(StringKey::Intel_EPO_Ownership).to_string(),
                    icon_key: Some("Lucide.ShieldCheck"),
                    warning_tooltip: None,
                    switch: RectangularSwitch {
                        checked: self.intel_epo_ownership_enabled,
                        on_text: None,
                        off_text: None,
                        state: state_for(SettingsHit::Epo, !enabled),
                        automation_id: "TuningSettings.IntelEpoToggle".to_string(),
                    },
                };
                sw.draw_with_motion(canvas, l.epo, theme, loc, &self.motion, NODE_EPO_SW)?;
                if !self.intel_epo_status_text.is_empty() {
                    let cap_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_CAPTION,
                        TextWeight::Normal,
                        loc,
                    )
                    .with_align(TextAlign::Leading, VerticalAlign::Center)
                    .with_ellipsis(true);
                    canvas.draw_text(
                        &self.intel_epo_status_text,
                        DipRect::new(card.x + pad, l.epo.bottom(), rw, 16.0),
                        &cap_fmt,
                        theme.text_secondary,
                        None,
                    )?;
                }
            }

            if self.thermal_limit_supported {
                let ui = self.thermal_limit_editor.ui_state();
                let save_on = self.thermal_save_enabled();
                let reset_on = self.thermal_reset_enabled();
                let badge_fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_CAPTION,
                    TextWeight::SemiBold,
                    loc,
                )
                .with_tabular(true)
                .with_ellipsis(true)
                .with_align(TextAlign::Center, VerticalAlign::Center);
                let val_fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_BODY,
                    TextWeight::SemiBold,
                    loc,
                )
                .with_tabular(true)
                .with_align(TextAlign::Trailing, VerticalAlign::Center);
                let val_text = format!("{} °C", ui.draft_target_c);
                let val_w = 60.0_f32;
                let val_rect =
                    DipRect::new(l.thermal.right() - val_w, l.thermal.y, val_w, l.thermal.height);
                ThemedIcon::stroke("Lucide.Thermometer").draw(
                    canvas,
                    DipRect::new(l.thermal.x, l.thermal.center_y() - 7.5, 15.0, 15.0),
                    theme.text_muted,
                )?;
                let title_fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_BODY,
                    TextWeight::Medium,
                    loc,
                )
                .with_align(TextAlign::Leading, VerticalAlign::Center)
                .with_ellipsis(true);
                canvas.draw_text(
                    ctx.tr(StringKey::CPU_Thermal_Limit_Title),
                    DipRect::new(
                        l.thermal.x + 22.0,
                        l.thermal.y,
                        (val_rect.x - 8.0 - l.thermal.x - 22.0).max(0.0),
                        l.thermal.height,
                    ),
                    &title_fmt,
                    theme.text_primary,
                    None,
                )?;
                canvas.draw_text(&val_text, val_rect, &val_fmt, theme.text_primary, None)?;

                let mut p_slider = self.thermal_slider.clone();
                p_slider.state = state_for(SettingsHit::ThermalSlider, !self.thermal_editable(ctx));
                p_slider.draw(canvas, DipRect::ZERO, l.thermal_track, theme, loc)?;

                let inset = SpacingTokens::SLIDER_HIT_TARGET * 0.5;
                let rail_left = l.thermal_track.x + inset;
                let rail_width = (l.thermal_track.width - inset * 2.0).max(0.0);
                if let Some(stock) = self.thermal_limit_factory_celsius {
                    let span = (self.thermal_slider.max - self.thermal_slider.min).max(1.0);
                    let ratio = ((f64::from(stock) - self.thermal_slider.min) / span)
                        .clamp(0.0, 1.0) as f32;
                    let cx = rail_left + rail_width * ratio;
                    let tick_color = if enabled {
                        theme.text_secondary
                    } else {
                        theme.text_muted.with_alpha(120)
                    };
                    canvas.fill_rounded_rect(
                        DipRect::new(cx - 1.0, l.thermal_track.bottom() - 2.0, 2.0, 5.0),
                        1.0,
                        tick_color,
                    )?;
                }

                // Metadata pills aligned with the action buttons on the left.
                let mut pill_x = l.thermal.x;
                let pill_h = 22.0_f32;
                let pill_y = l.thermal_reset.center_y() - pill_h * 0.5;
                let pill_limit = (l.thermal_reset.x - 8.0).max(pill_x);
                let mut pills = Vec::with_capacity(2);
                if let Some(factory_text) = self.thermal_factory_pill_label(ctx) {
                    pills.push(factory_text);
                }
                pills.push(self.tj_max_label(ctx));
                for pill_text in pills {
                    let avail = (pill_limit - pill_x).max(0.0);
                    if avail < 40.0 {
                        break;
                    }
                    let pw = (canvas
                        .text_cache_mut()
                        .measure_text(&pill_text, &badge_fmt, avail, pill_h, None)?
                        .width
                        .ceil()
                        + 14.0)
                        .min(avail);
                    let prect = DipRect::new(pill_x, pill_y, pw, pill_h);
                    canvas.fill_rounded_rect(prect, RadiiTokens::TELEMETRY_PILL, theme.button_main)?;
                    canvas.draw_text(&pill_text, prect, &badge_fmt, theme.text_primary, None)?;
                    pill_x = prect.right() + 6.0;
                }

                let mut reset_btn =
                    Button::new(self.thermal_reset_label(ctx), ButtonVariant::Standard);
                reset_btn.state = state_for(SettingsHit::ThermalReset, !enabled || !reset_on);
                reset_btn.draw(canvas, l.thermal_reset, theme, loc)?;
                let mut save_btn = Button::new(
                    ctx.tr(StringKey::Save),
                    if save_on {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Standard
                    },
                );
                save_btn.state = state_for(SettingsHit::ThermalSave, !enabled || !save_on);
                save_btn.draw(canvas, l.thermal_save, theme, loc)?;
            }

            if self.supports_coolboost {
                let cb = SettingSwitchRow {
                    title: ctx.tr(StringKey::CoolBoost).to_string(),
                    icon_key: Some("Lucide.Fan"),
                    warning_tooltip: None,
                    switch: RectangularSwitch {
                        checked: self.coolboost_enabled,
                        on_text: None,
                        off_text: None,
                        state: state_for(SettingsHit::CoolBoost, !enabled),
                        automation_id: "TuningSettings.CoolBoostSwitch".to_string(),
                    },
                };
                cb.draw_with_motion(
                    canvas,
                    l.coolboost,
                    theme,
                    loc,
                    &self.motion,
                    NODE_COOLBOOST_SW,
                )?;
            }
        }

        if self.show_fan_card() {
            let card = l.fan_card;
            let rw = (card.width - pad * 2.0).max(0.0);
            canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
            draw_section_heading(
                canvas,
                DipRect::new(card.x + pad, card.y + 10.0, rw, 24.0),
                ctx.tr(StringKey::Fan_Settings),
                theme,
                loc,
            )?;

            if self.show_custom_method_row() {
                let lbl_fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_BODY,
                    TextWeight::Medium,
                    loc,
                )
                .with_align(TextAlign::Leading, VerticalAlign::Center)
                .with_ellipsis(true);
                canvas.draw_text(
                    ctx.tr(StringKey::Custom_Fan_Control),
                    DipRect::new(
                        l.method_row.x,
                        l.method_row.y,
                        (l.method_tabs.x - l.method_row.x - 10.0).max(0.0),
                        l.method_row.height,
                    ),
                    &lbl_fmt,
                    if enabled {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    },
                    None,
                )?;
                let method_sw = self.method_switch(self.hover, ctx);
                method_sw.draw_with_motion(
                    canvas,
                    l.method_tabs,
                    theme,
                    loc,
                    &self.motion,
                    NODE_FAN_METHOD_SW,
                )?;
            }

            if self.show_software_settings() {
                let mut hyst = self.hysteresis_slider.clone();
                hyst.title = ctx.tr(StringKey::Temperature_Hysteresis).to_string();
                hyst.state = state_for(SettingsHit::Hysteresis, !enabled);
                hyst.draw(
                    canvas,
                    slider_header(l.hyst_track),
                    l.hyst_track,
                    theme,
                    loc,
                )?;

                let mut resp = self.response_slider.clone();
                resp.title = ctx.tr(StringKey::Fan_Response).to_string();
                resp.state = state_for(SettingsHit::Response, !enabled);
                let resp_idx = resp.draft_value.round().clamp(0.0, 2.0) as u8;
                draw_index_slider(
                    canvas,
                    ctx,
                    &resp,
                    slider_header(l.resp_track),
                    l.resp_track,
                    Self::response_label_for(i32::from(resp_idx), ctx),
                )?;

                let inset = SpacingTokens::SLIDER_HIT_TARGET * 0.5;
                let rail_left = l.resp_track.x + inset;
                let rail_width = (l.resp_track.width - inset * 2.0).max(0.0);
                let tick_y = l.resp_track.bottom() - 2.0;
                for stop in 0..3u8 {
                    let cx = rail_left + rail_width * (f32::from(stop) / 2.0);
                    let color = if !enabled {
                        theme.text_muted.with_alpha(120)
                    } else if stop == resp_idx {
                        theme.accent
                    } else {
                        theme.text_muted
                    };
                    canvas.fill_rounded_rect(DipRect::new(cx - 1.0, tick_y, 2.0, 5.0), 1.0, color)?;
                }
                for (stop, align) in [
                    (0u8, TextAlign::Leading),
                    (1u8, TextAlign::Center),
                    (2u8, TextAlign::Trailing),
                ] {
                    let fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_CAPTION,
                        if stop == resp_idx {
                            TextWeight::SemiBold
                        } else {
                            TextWeight::Normal
                        },
                        loc,
                    )
                    .with_align(align, VerticalAlign::Center);
                    let color = if !enabled {
                        theme.text_muted
                    } else if stop == resp_idx || self.hover == Some(SettingsHit::ResponseStop(stop))
                    {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    };
                    canvas.draw_text(
                        Self::response_label_for(i32::from(stop), ctx),
                        l.resp_labels[usize::from(stop)],
                        &fmt,
                        color,
                        None,
                    )?;
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tuning_settings_exposes_coolboost_and_fan_settings_and_emits_immediate_actions() {
        let mut view = TuningSettingsView::new();
        view.supports_coolboost = true;
        view.supports_software_curve = true;
        view.supports_native_ec = true;
        let ctx = HwViewContext::default();
        let h = view.measure_height_dip(&ctx);
        let bounds = DipRect::new(0.0, 0.0, 460.0, h);
        let l = view.layout(bounds, false);

        assert!(view.handle_pointer_down(
            DipPoint::new(switch_rect(l.coolboost).center_x(), switch_rect(l.coolboost).center_y()),
            MouseButton::Left,
            bounds,
            &ctx
        ));
        assert!(view.handle_pointer_up(
            DipPoint::new(switch_rect(l.coolboost).center_x(), switch_rect(l.coolboost).center_y()),
            MouseButton::Left,
            bounds,
            &ctx
        ));
        assert!(view.coolboost_enabled);
        assert_eq!(view.drain_actions(), [HwViewAction::SetCoolBoost(true)]);

        let m = l.method_tabs;
        assert!(view.handle_pointer_down(
            DipPoint::new(m.center_x(), m.center_y()),
            MouseButton::Left,
            bounds,
            &ctx
        ));
        assert!(view.handle_pointer_up(
            DipPoint::new(m.center_x(), m.center_y()),
            MouseButton::Left,
            bounds,
            &ctx
        ));
        assert_eq!(view.fan_method, FanControlMethod::NativeEc);
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::SelectFanMethod(FanControlMethod::NativeEc)]
        );
    }

    #[test]
    fn thermal_limit_slider_only_supports_below_and_above_stock_with_reset_label() {
        let mut view = TuningSettingsView::new();
        let ctx = HwViewContext::default();
        view.set_thermal_limit_status(
            CpuThermalLimitStatus {
                can_write: true,
                enabled: false,
                tj_max_celsius: Some(105),
                factory_celsius: Some(97),
                target_celsius: Some(97),
                minimum_celsius: 70,
                requires_reset: false,
            },
            Some(97),
        );
        assert_eq!(view.thermal_reset_label(&ctx), "Reset");
        assert_eq!(
            view.thermal_factory_pill_label(&ctx).as_deref(),
            Some("Factory 97 °C")
        );
        assert_eq!(view.tj_max_label(&ctx), "Tj-Max 105 °C");
        assert!(!view.thermal_save_enabled());
        assert!(!view.thermal_reset_enabled());

        // Tuning ABOVE stock (102 °C) enables both Save and Reset (97 °C).
        view.thermal_limit_editor.set_target_draft(102);
        view.thermal_slider.set_value_from_code(102.0);
        assert!(view.thermal_save_enabled());
        assert!(view.thermal_reset_enabled());

        let bounds = DipRect::new(0.0, 0.0, 460.0, view.measure_height_dip(&ctx));
        let l = view.layout(bounds, false);
        assert!(view.handle_pointer_down(
            DipPoint::new(l.thermal_save.center_x(), l.thermal_save.center_y()),
            MouseButton::Left,
            bounds,
            &ctx
        ));
        assert!(view.handle_pointer_up(
            DipPoint::new(l.thermal_save.center_x(), l.thermal_save.center_y()),
            MouseButton::Left,
            bounds,
            &ctx
        ));
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::CommitCpuThermalLimit {
                enabled: true,
                target_celsius: Some(102),
                reset: false,
            }]
        );
        view.set_thermal_limit_status(
            CpuThermalLimitStatus {
                can_write: true,
                enabled: true,
                tj_max_celsius: Some(105),
                factory_celsius: Some(97),
                target_celsius: Some(102),
                minimum_celsius: 70,
                requires_reset: true,
            },
            Some(102),
        );

        // Clicking Reset (97 °C) emits a reset back to stock default.
        assert!(view.handle_pointer_down(
            DipPoint::new(l.thermal_reset.center_x(), l.thermal_reset.center_y()),
            MouseButton::Left,
            bounds,
            &ctx
        ));
        assert!(view.handle_pointer_up(
            DipPoint::new(l.thermal_reset.center_x(), l.thermal_reset.center_y()),
            MouseButton::Left,
            bounds,
            &ctx
        ));
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::CommitCpuThermalLimit {
                enabled: false,
                target_celsius: None,
                reset: true,
            }]
        );

        // UIA exposes slider, reset, and save — never the removed toggle.
        let mut store = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(
            &mut store,
            &ctx,
            PxRect {
                left: 0,
                top: 0,
                right: 460,
                bottom: bounds.height as i32,
            },
        );
        assert!(store.get(1104).is_none());
        assert_eq!(
            store.get(1110).map(|n| n.automation_id.as_str()),
            Some(view.thermal_slider.automation_id.as_str())
        );
        assert_eq!(
            store.get(1111).map(|n| n.name.as_str()),
            Some("Reset")
        );
        assert_eq!(
            store.get(1112).map(|n| n.automation_id.as_str()),
            Some("TuningSettings.ThermalSave")
        );
        let bounds = DipRect::new(0.0, 0.0, 460.0, view.measure_height_dip(&ctx));
        let final_layout = view.layout(bounds, false);
        assert!(
            final_layout.epo.y < final_layout.thermal.y,
            "CPU Thermal Limit should sit beneath Intel EPO Override"
        );
    }

    #[test]
    fn redundant_epo_sync_does_not_replay_switch_animation() {
        let mut view = TuningSettingsView::new();
        view.intel_epo_supported = true;
        view.set_intel_epo_ownership(true);
        assert!(view.motion.switch_visual(NODE_EPO_SW, true, false, false).target > 0.5);
        let settled_at = Instant::now() + std::time::Duration::from_secs(2);
        let _ = view.motion.tick(settled_at);
        // Re-applying same ownership after confirmation must not start another animation.
        view.set_intel_epo_ownership(true);
        assert!(!view.poll_motion(settled_at + std::time::Duration::from_millis(16)));
    }

    #[test]
    fn redundant_coolboost_and_method_sync_do_not_replay_switch_animation() {
        let mut view = TuningSettingsView::new();
        view.set_motion_allowed(true);
        view.supports_coolboost = true;
        view.supports_software_curve = true;
        view.supports_native_ec = true;
        view.set_coolboost_enabled(true);
        view.set_fan_method(FanControlMethod::NativeEc);
        let settled = Instant::now() + std::time::Duration::from_secs(2);
        let _ = view.poll_motion(settled);

        view.set_coolboost_enabled(true);
        view.set_fan_method(FanControlMethod::NativeEc);
        assert!(!view.poll_motion(settled + std::time::Duration::from_millis(16)));
    }
}
