//! `Battery.Window` native view (`Width=450`, `SizeToContent="Height"`, `ShowInTaskbar=true`):
//! Six-section battery management & diagnostics layout:
//! 1. Battery Overview (hero charge %, energy, bar, 3-column Health / Temperature / Cycles summary)
//! 2. Battery Management (Battery Charge Limit, Performance Mode on Battery, USB Power-Off Charging)
//! 3. AC Adapter (AC Adapter Power Limit; USB-C PD negotiated wattage when active)
//! 4. Live Battery Telemetry (Battery Power, Voltage, Current)
//! 5. Battery Health & Capacity (Wear, Design, Full-Charge, divider, Last Calibration & button)
//! 6. Battery Hardware Information (collapsible, collapsed by default: Manufacturer, Model,
//!    Chemistry, Cell Voltages, Cell Voltage Difference)
//!
//! Battery Calibration remains strictly gated by `uFunctionList & 0x02` + AC power +
//! `RuntimeCapabilityState::Available` (never mutates `charge_limit_enabled`).

use preysense_contracts::{PowerMode, PowerSourceKind, RuntimeCapabilityState, TemperatureUnit};
use preysense_i18n::{EM_DASH, StringKey};
use preysense_ui::controls::{
    BatteryMeterState, Button, CollapsibleSection, DropdownPopup, InteractionState, OdometerState,
    RectangularSwitch, ScrollViewState, SettingDropdownRow, SettingSliderRow, SettingSwitchRow,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::motion::{AnimatedProperty, MotionEngine, TrackKey};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::UiaRangeState;
use preysense_ui::window::MouseButton;

use crate::automation_ids::battery as ids;
use crate::battery_view_state::{BATTERY_CALIBRATION_FUNCTION_BIT, CalibrationActionState};
use crate::formatting::{format_signed_watts, format_temperature};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, draw_scrollbar_if_needed,
    draw_section_header, draw_title_bar, expander_header_band_rect, power_mode_label_key,
    push_popup_item_controls, title_bar_close_record,
};

const NODE_CHARGE_METER: u64 = 0x1201;
const NODE_BATTERY_MODE_DD: u64 = 0x1203;
const NODE_BATTERY_MODE_POPUP: u64 = 0x1204;
const NODE_CHARGE_LIMIT_SW: u64 = 0x1205;
const NODE_HW_INFO_SECTION: u64 = 0x1206;
const NODE_HW_INFO_HEADER: u64 = 0x1207;

const ODOM_HEALTH: u64 = 1;
const ODOM_CHARGE: u64 = 100;
const ODOM_TEMP: u64 = 101;
const ODOM_CYCLES: u64 = 102;
const ODOM_POWER: u64 = 103;
const ODOM_VOLTAGE: u64 = 104;
const ODOM_CURRENT: u64 = 105;
const ODOM_WEAR: u64 = 106;
const ODOM_DESIGN_CAP: u64 = 107;
const ODOM_FULL_CAP: u64 = 108;
const ODOM_CELL_DELTA: u64 = 109;
const ODOM_CELL_JOINED: u64 = 110;
const ODOM_CELL_BASE: u64 = 200;

const BATTERY_MODE_COMBO_ID: &str = "Battery.DefaultMode";
const ADAPTER_SLIDER_ID: &str = "Battery.AdapterPowerLimitSlider";
const CHARGE_LIMIT_SW_ID: &str = "Battery.ChargeLimit";
const USB_SLIDER_ID: &str = "Battery.UsbChargingSlider";
const HW_INFO_TOGGLE_ID: &str = "Battery.HardwareInfoToggle";

const HEADER_H: f32 = 20.0;
const HEADER_BODY_GAP: f32 = 8.0;
const CONTROL_GAP: f32 = 8.0;
const KV_ROW_H: f32 = 20.0;
const KV_ROW_GAP: f32 = 4.0;
const KV_ROW_PITCH: f32 = KV_ROW_H + KV_ROW_GAP;
const SLIDER_HEADER_H: f32 = 20.0;
const SLIDER_BLOCK_H: f32 = SLIDER_HEADER_H + SpacingTokens::SLIDER_HIT_TARGET;
const DIVIDER_PAD_V: f32 = 9.0;

#[derive(Debug, Clone)]
pub struct BatterySnapshot {
    pub has_battery: bool,
    pub charge_percent: Option<u8>,
    pub signed_power_watts: Option<f64>,
    pub power_source: PowerSourceKind,
    pub usb_c_pd_active: bool,
    pub usb_c_pd_watts: Option<u32>,
    pub is_charging: Option<bool>,
    pub is_discharging: Option<bool>,
    pub design_mwh: Option<u32>,
    pub full_charge_mwh: Option<u32>,
    pub remaining_mwh: Option<u32>,
    pub cycle_count: Option<u32>,
    pub voltage_mv: Option<u32>,
    pub current_ma: Option<i32>,
    pub temperature_c: Option<f64>,
    pub temperature_unit: TemperatureUnit,
    pub runtime_seconds: Option<i32>,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub chemistry: Option<String>,
    pub cell_voltages_mv: Vec<u16>,
    pub charge_limit_enabled: bool,
    pub charge_limit_capability: RuntimeCapabilityState,
    pub usb_charging_cutoff_percent: u8,
    pub can_change_usb_charging: bool,
    pub adapter_limit_presets_watts: Vec<u32>,
    pub adapter_limit_active_watts: Option<u32>,
    pub can_change_adapter_limit: bool,
    pub available_battery_modes: Vec<PowerMode>,
    pub battery_default_mode: PowerMode,
    pub function_list_flags: u32,
    pub calibration_capability: RuntimeCapabilityState,
    pub calibration_active: bool,
    pub last_calibrated_text: Option<String>,
}

impl Default for BatterySnapshot {
    fn default() -> Self {
        Self {
            has_battery: false,
            charge_percent: None,
            signed_power_watts: None,
            power_source: PowerSourceKind::Unknown,
            usb_c_pd_active: false,
            usb_c_pd_watts: None,
            is_charging: None,
            is_discharging: None,
            design_mwh: None,
            full_charge_mwh: None,
            remaining_mwh: None,
            cycle_count: None,
            voltage_mv: None,
            current_ma: None,
            temperature_c: None,
            temperature_unit: TemperatureUnit::Celsius,
            runtime_seconds: None,
            manufacturer: None,
            model: None,
            chemistry: None,
            cell_voltages_mv: Vec::new(),
            charge_limit_enabled: false,
            charge_limit_capability: RuntimeCapabilityState::Unavailable,
            usb_charging_cutoff_percent: 0,
            can_change_usb_charging: true,
            adapter_limit_presets_watts: Vec::new(),
            adapter_limit_active_watts: None,
            can_change_adapter_limit: false,
            available_battery_modes: Vec::new(),
            battery_default_mode: PowerMode::Eco,
            function_list_flags: 0,
            calibration_capability: RuntimeCapabilityState::Unavailable,
            calibration_active: false,
            last_calibrated_text: None,
        }
    }
}

impl BatterySnapshot {
    pub fn health_percent(&self) -> Option<f64> {
        match (self.design_mwh, self.full_charge_mwh) {
            (Some(d), Some(f)) if d > 0 && f > 0 => Some(f as f64 * 100.0 / d as f64),
            _ => None,
        }
    }

    /// Strict calibration gating: requires firmware `uFunctionList & 0x02`,
    /// `RuntimeCapabilityState::Available`, and AC power (or Cancel when already active).
    pub fn calibration_action_state(&self) -> CalibrationActionState {
        let bit_supported = (self.function_list_flags & BATTERY_CALIBRATION_FUNCTION_BIT) != 0;
        let cap_ok = self.calibration_capability == RuntimeCapabilityState::Available;
        if !bit_supported || !cap_ok {
            return CalibrationActionState::Hidden;
        }
        if self.calibration_active {
            CalibrationActionState::CancelActive
        } else if self.power_source == PowerSourceKind::Ac {
            CalibrationActionState::StartEnabled
        } else {
            CalibrationActionState::StartDisabledNeedsAc
        }
    }
}

#[derive(Debug, Clone)]
struct KvRow {
    label: String,
    value: String,
    slot_id: Option<u64>,
    segments: Option<Vec<(u64, String)>>,
    wrap_lines: usize,
}

impl KvRow {
    fn plain(label: String, value: String) -> Self {
        Self {
            label,
            value,
            slot_id: None,
            segments: None,
            wrap_lines: 1,
        }
    }

    fn odometer(slot_id: u64, label: String, value: String) -> Self {
        Self {
            label,
            value,
            slot_id: Some(slot_id),
            segments: None,
            wrap_lines: 1,
        }
    }

    fn height(&self) -> f32 {
        KV_ROW_H * self.wrap_lines.max(1) as f32
    }
}

fn kv_block_height(rows: &[KvRow]) -> f32 {
    if rows.is_empty() {
        return 0.0;
    }
    rows.iter().map(KvRow::height).sum::<f32>() + KV_ROW_GAP * rows.len().saturating_sub(1) as f32
}

#[derive(Debug)]
struct BatteryLayout {
    scroll_viewport: DipRect,
    content_height: f32,
    overview_card: DipRect,
    overview_top_row: DipRect,
    overview_hero_row: DipRect,
    overview_meter_rect: DipRect,
    overview_summary_rect: Option<DipRect>,
    mgmt_card: Option<DipRect>,
    charge_limit_rect: DipRect,
    battery_mode_rect: DipRect,
    usb_header_rect: DipRect,
    usb_track_rect: DipRect,
    adapter_card: Option<DipRect>,
    adapter_header_rect: DipRect,
    adapter_track_rect: DipRect,
    adapter_pd_row_rect: Option<DipRect>,
    telemetry_card: DipRect,
    telemetry_rows_y: f32,
    health_card: DipRect,
    health_rows_y: f32,
    health_divider_y: Option<f32>,
    cal_header: DipRect,
    cal_badge_rect: DipRect,
    cal_btn_rect: Option<DipRect>,
    hw_card: Option<DipRect>,
    hw_header_rect: DipRect,
    hw_section: CollapsibleSection,
}

#[derive(Debug)]
pub struct BatteryWindowView {
    pub snapshot: BatterySnapshot,
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
    odometer: OdometerState,
    motion: MotionEngine,
    charge_meter: BatteryMeterState,
    adapter_slider: SettingSliderRow,
    dragging_adapter: bool,
    usb_slider: SettingSliderRow,
    dragging_usb: bool,
    battery_mode_dropdown: SettingDropdownRow,
    battery_popup_hovered: Option<usize>,
    last_battery_popup: Option<DropdownPopup>,
    hw_info_section: CollapsibleSection,
    last_locale: std::cell::Cell<preysense_i18n::Locale>,
}

impl Default for BatteryWindowView {
    fn default() -> Self {
        Self::new(BatterySnapshot::default())
    }
}

impl BatteryWindowView {
    pub fn new(snapshot: BatterySnapshot) -> Self {
        let mut adapter_slider = SettingSliderRow::new("", 0.0, 0.0, 0.0);
        adapter_slider.small_change = 1.0;
        adapter_slider.large_change = 1.0;
        adapter_slider.drag_snap_step = 1.0;
        adapter_slider.step_increment = 1.0;
        adapter_slider.unit = "W".to_string();
        adapter_slider.automation_id = ADAPTER_SLIDER_ID.to_string();
        let mut usb_slider =
            SettingSliderRow::new("", 0.0, 30.0, snapshot.usb_charging_cutoff_percent as f64);
        usb_slider.small_change = 10.0;
        usb_slider.large_change = 10.0;
        usb_slider.drag_snap_step = 10.0;
        usb_slider.step_increment = 10.0;
        usb_slider.unit = "%".to_string();
        usb_slider.automation_id = USB_SLIDER_ID.to_string();
        let battery_mode_dropdown = SettingDropdownRow {
            title: String::new(),
            state_text: String::new(),
            is_overridden: false,
            items: Vec::new(),
            selected_index: 0,
            min_dropdown_width: 140.0,
            popup_open: false,
            can_reset: false,
            state: InteractionState::default(),
            automation_id: BATTERY_MODE_COMBO_ID.to_string(),
        };
        let hw_info_section = CollapsibleSection {
            title: String::new(),
            expanded: false,
            body_height_dip: 0.0,
            header_height_dip: HEADER_H,
        };
        let mut view = Self {
            snapshot,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
            odometer: OdometerState::new(preysense_ui::motion::client_area_animations_enabled()),
            motion: MotionEngine::default(),
            charge_meter: BatteryMeterState::new(NODE_CHARGE_METER),
            adapter_slider,
            dragging_adapter: false,
            usb_slider,
            dragging_usb: false,
            battery_mode_dropdown,
            battery_popup_hovered: None,
            last_battery_popup: None,
            hw_info_section,
            last_locale: std::cell::Cell::new(preysense_i18n::Locale::EnUs),
        };
        view.sync_sliders_from_snapshot();
        view
    }

    fn battery_modes(&self) -> impl Iterator<Item = PowerMode> + '_ {
        PowerMode::ALL
            .into_iter()
            .filter(|m| !m.requires_ac() && self.snapshot.available_battery_modes.contains(m))
    }

    fn show_charge_limit_row(&self) -> bool {
        self.snapshot.has_battery
            || self.snapshot.charge_limit_capability != RuntimeCapabilityState::Unavailable
    }

    fn show_battery_mode_row(&self) -> bool {
        self.battery_modes().next().is_some()
    }

    fn show_usb_row(&self) -> bool {
        self.snapshot.has_battery || self.snapshot.can_change_usb_charging
    }

    fn show_management_card(&self) -> bool {
        self.show_charge_limit_row() || self.show_battery_mode_row() || self.show_usb_row()
    }

    fn show_adapter_row(&self) -> bool {
        !self.snapshot.adapter_limit_presets_watts.is_empty()
    }

    fn show_usb_pd_row(&self) -> bool {
        self.snapshot.power_source == PowerSourceKind::Ac && self.snapshot.usb_c_pd_active
    }

    fn show_adapter_card(&self) -> bool {
        self.show_adapter_row() || self.show_usb_pd_row()
    }

    fn adapter_editable(&self) -> bool {
        self.snapshot.can_change_adapter_limit
            && !self.snapshot.adapter_limit_presets_watts.is_empty()
    }

    fn sync_sliders_from_snapshot(&mut self) {
        if !self.dragging_usb {
            self.usb_slider
                .set_value_from_code(self.snapshot.usb_charging_cutoff_percent as f64);
        }
        self.usb_slider.state.disabled = !self.snapshot.can_change_usb_charging;

        let presets = &self.snapshot.adapter_limit_presets_watts;
        if presets.is_empty() {
            self.adapter_slider.min = 0.0;
            self.adapter_slider.max = 0.0;
            self.adapter_slider.state.disabled = true;
            if !self.dragging_adapter {
                self.adapter_slider.set_value_from_code(0.0);
            }
            return;
        }
        let max_idx = presets.len().saturating_sub(1);
        let idx = self
            .snapshot
            .adapter_limit_active_watts
            .and_then(|w| presets.iter().position(|&p| p == w))
            .unwrap_or(0);
        self.adapter_slider.min = 0.0;
        self.adapter_slider.max = max_idx as f64;
        self.adapter_slider.state.disabled = !self.adapter_editable();
        if !self.dragging_adapter {
            self.adapter_slider.set_value_from_code(idx as f64);
        }
    }

    fn active_adapter_label(&self) -> String {
        let idx = self.adapter_slider.draft_value.round() as usize;
        match self.snapshot.adapter_limit_presets_watts.get(idx) {
            Some(&w) => format!("{w} W"),
            None => EM_DASH.to_string(),
        }
    }

    fn usb_pd_label(&self, ctx: &ViewContext) -> String {
        self.snapshot
            .usb_c_pd_watts
            .map(|w| {
                ctx.tr(StringKey::Power_Source_UsbC_Watts)
                    .replace("{0}", &w.to_string())
            })
            .unwrap_or_else(|| ctx.tr(StringKey::Power_Source_UsbC).to_string())
    }

    fn battery_popup(&self, l: &BatteryLayout) -> DropdownPopup {
        let count = self.battery_modes().count();
        let bounds = DipRect::new(
            0.0,
            0.0,
            l.scroll_viewport.width,
            l.scroll_viewport.bottom(),
        );
        DropdownPopup::compute(
            self.battery_mode_dropdown.combo_rect(l.battery_mode_rect),
            bounds,
            SpacingTokens::TITLE_BAR_HEIGHT,
            self.battery_mode_dropdown.min_dropdown_width,
            count,
            0.0,
        )
    }

    fn dismiss_battery_popup(&mut self, now: std::time::Instant) -> bool {
        if self.battery_mode_dropdown.popup_open {
            self.battery_mode_dropdown.popup_open = false;
            self.battery_popup_hovered = None;
            self.motion
                .trigger_popup_open(NODE_BATTERY_MODE_POPUP, false, now);
            true
        } else {
            false
        }
    }

    fn popup_progress(&self) -> f32 {
        self.motion
            .popup_progress(NODE_BATTERY_MODE_POPUP, self.battery_mode_dropdown.popup_open)
    }

    pub fn set_locale(&mut self, locale: preysense_i18n::Locale) {
        if self.last_locale.get() != locale {
            self.last_locale.set(locale);
            self.odometer.clear();
        }
    }

    pub fn apply_preloaded_snapshot(&mut self, snapshot: BatterySnapshot) {
        self.snapshot = snapshot;
        self.sync_sliders_from_snapshot();
        self.odometer.clear();
        self.charge_meter.clear(&mut self.motion);
    }

    /// Updates live telemetry while animating changed numeric values via the odometer reel.
    pub fn set_snapshot(&mut self, snapshot: BatterySnapshot) {
        let prev_locale = self.last_locale.get();
        let temperature_unit_changed = self.snapshot.temperature_unit != snapshot.temperature_unit;
        let prev_charge_limit = self.snapshot.charge_limit_enabled;
        let next_charge_limit = snapshot.charge_limit_enabled;
        self.snapshot = snapshot;
        self.sync_sliders_from_snapshot();
        let now = std::time::Instant::now();
        if prev_charge_limit != next_charge_limit {
            self.motion.trigger_switch_progress(
                NODE_CHARGE_LIMIT_SW,
                prev_charge_limit,
                next_charge_limit,
                now,
            );
        }
        let ctx_tmp = ViewContext::new(
            WindowSurfaceId::Battery,
            preysense_ui::theme::ThemeTokens::default(),
            prev_locale,
        );
        let charge_text = self
            .snapshot
            .charge_percent
            .map(|p| format!("{}%", p.min(100)))
            .unwrap_or_else(|| EM_DASH.to_string());
        self.odometer.update(
            ODOM_CHARGE,
            &charge_text,
            self.snapshot.charge_percent.map(f64::from),
            now,
        );
        if let Some(hp) = self.snapshot.health_percent() {
            self.odometer
                .update(ODOM_HEALTH, &format!("{hp:.1}%"), Some(hp), now);
        } else {
            self.odometer.update(ODOM_HEALTH, EM_DASH, None, now);
        }
        let temp_text = format_temperature(
            self.snapshot.temperature_c,
            self.snapshot.temperature_unit,
            false,
        );
        if temperature_unit_changed {
            self.odometer.update(ODOM_TEMP, EM_DASH, None, now);
        }
        self.odometer.update(ODOM_TEMP, &temp_text, None, now);
        let cycles_text = self
            .snapshot
            .cycle_count
            .map(|c| c.to_string())
            .unwrap_or_else(|| EM_DASH.to_string());
        self.odometer.update(
            ODOM_CYCLES,
            &cycles_text,
            self.snapshot.cycle_count.map(f64::from),
            now,
        );
        for row in self.telemetry_rows(&ctx_tmp) {
            if let Some(slot_id) = row.slot_id {
                self.odometer.update(slot_id, &row.value, None, now);
            }
        }
        for row in self.health_capacity_rows(&ctx_tmp) {
            if let Some(slot_id) = row.slot_id {
                self.odometer.update(slot_id, &row.value, None, now);
            }
        }
        if !self.snapshot.cell_voltages_mv.is_empty() {
            for (i, &mv) in self.snapshot.cell_voltages_mv.iter().enumerate() {
                let volts = mv as f64 / 1000.0;
                self.odometer.update(
                    ODOM_CELL_BASE + i as u64,
                    &format!("{volts:.3} V"),
                    Some(volts),
                    now,
                );
            }
            if self.snapshot.cell_voltages_mv.len() > 1 {
                let min = *self.snapshot.cell_voltages_mv.iter().min().unwrap();
                let max = *self.snapshot.cell_voltages_mv.iter().max().unwrap();
                let delta = max - min;
                self.odometer.update(
                    ODOM_CELL_DELTA,
                    &format!("{delta} mV"),
                    Some(f64::from(delta)),
                    now,
                );
            }
            let joined = self
                .snapshot
                .cell_voltages_mv
                .iter()
                .map(|mv| format!("{:.3} V", *mv as f64 / 1000.0))
                .collect::<Vec<_>>()
                .join(" · ");
            self.odometer.update(ODOM_CELL_JOINED, &joined, None, now);
        }
        self.charge_meter.sync_percent(
            &mut self.motion,
            self.snapshot.charge_percent.map(|p| p as f32),
            now,
        );
    }

    /// Synchronizes authoritative live firmware calibration telemetry without ever
    /// mutating `charge_limit_enabled`.
    pub fn sync_live_firmware_state(
        &mut self,
        function_list_flags: u32,
        calibration_capability: RuntimeCapabilityState,
        calibration_active: bool,
        last_calibrated_text: Option<String>,
    ) {
        self.snapshot.function_list_flags = function_list_flags;
        self.snapshot.calibration_capability = calibration_capability;
        self.snapshot.calibration_active = calibration_active;
        self.snapshot.last_calibrated_text = last_calibrated_text;
    }

    fn hw_header_background(
        &self,
        theme: &preysense_ui::theme::ThemeTokens,
    ) -> preysense_ui::theme::Rgba {
        let state = self.state_for(HW_INFO_TOGGLE_ID, true);
        if state.pressed {
            theme.button_second
        } else if state.hovered {
            theme.button_hover
        } else {
            theme.card_bg.with_alpha(0)
        }
    }

    fn animate_hw_header(
        &mut self,
        previous: preysense_ui::theme::Rgba,
        theme: &preysense_ui::theme::ThemeTokens,
    ) {
        let next = self.hw_header_background(theme);
        if previous != next {
            self.motion.trigger_hover_color(
                NODE_HW_INFO_HEADER,
                previous,
                next,
                std::time::Instant::now(),
            );
        }
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: enabled && self.hovered_id.as_deref() == Some(id),
            pressed: enabled && self.pressed_id.as_deref() == Some(id),
            disabled: !enabled,
            keyboard_focused: false,
        }
    }

    fn state_key(&self) -> Option<StringKey> {
        let charging = self.snapshot.is_charging == Some(true)
            || self.snapshot.signed_power_watts.is_some_and(|w| w > 0.5);
        let discharging = self.snapshot.is_discharging == Some(true)
            || self.snapshot.signed_power_watts.is_some_and(|w| w < -0.5);
        if charging {
            Some(StringKey::Battery_Charging)
        } else if self.snapshot.power_source == PowerSourceKind::Battery && discharging {
            Some(StringKey::Battery_Discharging)
        } else if self.snapshot.power_source == PowerSourceKind::Ac && discharging {
            Some(StringKey::Battery_Discharging_On_AC)
        } else if self.snapshot.power_source != PowerSourceKind::Unknown {
            Some(StringKey::Battery_Idle)
        } else {
            None
        }
    }

    fn overview_status_text(&self, ctx: &ViewContext) -> String {
        let state = self.state_key();
        let source = match self.snapshot.power_source {
            PowerSourceKind::Ac if self.snapshot.usb_c_pd_active => Some(self.usb_pd_label(ctx)),
            PowerSourceKind::Ac => Some(ctx.tr(StringKey::Battery_Ac_Connected).to_string()),
            PowerSourceKind::Battery => Some(ctx.tr(StringKey::On_Battery).to_string()),
            PowerSourceKind::Unknown => None,
        };
        match (state, source) {
            (Some(StringKey::Battery_Discharging_On_AC), _) => {
                ctx.tr(StringKey::Battery_Discharging_On_AC).to_string()
            }
            (Some(s), Some(src)) => format!("{} · {src}", ctx.tr(s)),
            (Some(s), None) => ctx.tr(s).to_string(),
            (None, Some(src)) => src,
            (None, None) => String::new(),
        }
    }

    fn overview_energy_text(&self) -> String {
        let energy = match (self.snapshot.remaining_mwh, self.snapshot.full_charge_mwh) {
            (Some(rem), Some(full)) if full > 0 => {
                format!("{:.2} / {:.2} Wh", rem as f64 / 1000.0, full as f64 / 1000.0)
            }
            (Some(rem), _) => format!("{:.2} Wh", rem as f64 / 1000.0),
            (None, _) => String::new(),
        };
        let show_runtime = self.snapshot.power_source == PowerSourceKind::Battery
            || self.snapshot.is_discharging == Some(true)
            || self.snapshot.signed_power_watts.is_some_and(|w| w < -0.5);
        if let Some(sec) = self.snapshot.runtime_seconds
            && sec > 0
            && show_runtime
        {
            let rt = format!("{}:{:02}", sec / 3600, (sec / 60) % 60);
            if energy.is_empty() {
                rt
            } else {
                format!("{energy} · {rt}")
            }
        } else {
            energy
        }
    }

    fn show_overview_summary(&self) -> bool {
        self.snapshot.health_percent().is_some()
            || self.snapshot.temperature_c.is_some()
            || self.snapshot.cycle_count.is_some()
    }

    fn telemetry_rows(&self, ctx: &ViewContext) -> Vec<KvRow> {
        let mut rows = vec![KvRow::odometer(
            ODOM_POWER,
            ctx.tr(StringKey::Battery_Power).to_string(),
            format_signed_watts(ctx.locale, self.snapshot.signed_power_watts),
        )];
        if let Some(mv) = self.snapshot.voltage_mv {
            rows.push(KvRow::odometer(
                ODOM_VOLTAGE,
                ctx.tr(StringKey::Battery_Voltage).to_string(),
                format!("{:.3} V", mv as f64 / 1000.0),
            ));
        }
        let current_amps = self
            .snapshot
            .current_ma
            .map(|ma| ma as f64 / 1000.0)
            .or_else(|| {
                let mv = self.snapshot.voltage_mv.filter(|&v| v > 0)?;
                let watts = self.snapshot.signed_power_watts?;
                Some(watts / (mv as f64 / 1000.0))
            });
        if let Some(amps) = current_amps {
            rows.push(KvRow::odometer(
                ODOM_CURRENT,
                ctx.tr(StringKey::Battery_Current).to_string(),
                format!("{amps:.2} A"),
            ));
        }
        rows
    }

    fn health_capacity_rows(&self, ctx: &ViewContext) -> Vec<KvRow> {
        let mut rows = Vec::new();
        if let Some(hp) = self.snapshot.health_percent() {
            rows.push(KvRow::odometer(
                ODOM_WEAR,
                ctx.tr(StringKey::Battery_Wear).to_string(),
                format!("{:.1}%", (100.0 - hp).max(0.0)),
            ));
        }
        if let Some(d) = self.snapshot.design_mwh {
            rows.push(KvRow::odometer(
                ODOM_DESIGN_CAP,
                ctx.tr(StringKey::Battery_Design_Capacity).to_string(),
                format!("{:.2} Wh", d as f64 / 1000.0),
            ));
        }
        if let Some(f) = self.snapshot.full_charge_mwh {
            rows.push(KvRow::odometer(
                ODOM_FULL_CAP,
                ctx.tr(StringKey::Battery_Full_Charge_Capacity).to_string(),
                format!("{:.2} Wh", f as f64 / 1000.0),
            ));
        }
        rows
    }

    fn info_rows(&self, ctx: &ViewContext, inner_w: f32) -> Vec<KvRow> {
        let mut rows = Vec::new();
        if let Some(m) = self
            .snapshot
            .manufacturer
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            rows.push(KvRow::plain(
                ctx.tr(StringKey::Battery_Manufacturer).to_string(),
                m.to_string(),
            ));
        }
        if let Some(m) = self.snapshot.model.as_deref().filter(|s| !s.is_empty()) {
            rows.push(KvRow::plain(
                ctx.tr(StringKey::Battery_Model).to_string(),
                m.to_string(),
            ));
        }
        if let Some(c) = self.snapshot.chemistry.as_deref().filter(|s| !s.is_empty()) {
            rows.push(KvRow::plain(
                ctx.tr(StringKey::Battery_Chemistry).to_string(),
                c.to_string(),
            ));
        }
        if !self.snapshot.cell_voltages_mv.is_empty() {
            let cell_strings: Vec<String> = self
                .snapshot
                .cell_voltages_mv
                .iter()
                .map(|mv| format!("{:.3} V", *mv as f64 / 1000.0))
                .collect();
            let joined = cell_strings.join(" · ");
            let wrap_lines = if self.snapshot.cell_voltages_mv.len() > 4 || inner_w < 380.0 {
                2
            } else {
                1
            };
            let segments = (wrap_lines == 1).then(|| {
                cell_strings
                    .into_iter()
                    .enumerate()
                    .map(|(i, s)| (ODOM_CELL_BASE + i as u64, s))
                    .collect()
            });
            rows.push(KvRow {
                label: ctx.tr(StringKey::Diag_Label_CellVoltages).to_string(),
                value: joined,
                slot_id: (wrap_lines > 1).then_some(ODOM_CELL_JOINED),
                segments,
                wrap_lines,
            });
            if self.snapshot.cell_voltages_mv.len() > 1 {
                let min = *self.snapshot.cell_voltages_mv.iter().min().unwrap();
                let max = *self.snapshot.cell_voltages_mv.iter().max().unwrap();
                rows.push(KvRow::odometer(
                    ODOM_CELL_DELTA,
                    ctx.tr(StringKey::Diag_CellVoltageDelta).to_string(),
                    format!("{} mV", max - min),
                ));
            }
        }
        rows
    }

    fn compute_layout(
        &self,
        ctx: &ViewContext,
        max_work_height_dip: f32,
    ) -> (DipSize, BatteryLayout) {
        let win_w = ctx.spec.width_dip as f32;
        let pad_x = 14.0_f32;
        let card_w = (win_w - pad_x * 2.0).max(0.0);
        let cp = SpacingTokens::CARD_PADDING;
        let inner_w = (card_w - cp * 2.0).max(0.0);
        let gap = SpacingTokens::MAIN_SECTION_MARGIN;

        let show_summary = self.show_overview_summary();
        let overview_h = cp * 2.0
            + 16.0
            + 2.0
            + 30.0
            + 8.0
            + 5.0
            + if show_summary { 12.0 + 34.0 } else { 0.0 };

        let show_cl = self.show_charge_limit_row();
        let show_mode = self.show_battery_mode_row();
        let show_usb = self.show_usb_row();
        let mgmt_h = if self.show_management_card() {
            let mut body = 0.0_f32;
            let mut count = 0usize;
            if show_cl {
                body += SpacingTokens::STANDARD_ACTION_HEIGHT;
                count += 1;
            }
            if show_mode {
                body += SpacingTokens::STANDARD_ACTION_HEIGHT;
                count += 1;
            }
            if show_usb {
                body += SLIDER_BLOCK_H;
                count += 1;
            }
            body += CONTROL_GAP * count.saturating_sub(1) as f32;
            cp * 2.0 + HEADER_H + 10.0 + body
        } else {
            0.0
        };

        let show_adapter = self.show_adapter_row();
        let show_pd = self.show_usb_pd_row();
        let adapter_h = if self.show_adapter_card() {
            let mut body = 0.0_f32;
            let mut count = 0usize;
            if show_adapter {
                body += SLIDER_BLOCK_H;
                count += 1;
            }
            if show_pd {
                body += KV_ROW_H;
                count += 1;
            }
            body += CONTROL_GAP * count.saturating_sub(1) as f32;
            cp * 2.0 + HEADER_H + HEADER_BODY_GAP + body
        } else {
            0.0
        };

        let telemetry_rows = self.telemetry_rows(ctx);
        let telemetry_h = cp * 2.0 + HEADER_H + HEADER_BODY_GAP + kv_block_height(&telemetry_rows);

        let health_rows = self.health_capacity_rows(ctx);
        let has_health_rows = !health_rows.is_empty();
        let cal_state = self.snapshot.calibration_action_state();
        let has_cal_btn = cal_state != CalibrationActionState::Hidden;
        let health_h = cp * 2.0
            + HEADER_H
            + HEADER_BODY_GAP
            + if has_health_rows {
                kv_block_height(&health_rows) + DIVIDER_PAD_V + 1.0 + DIVIDER_PAD_V
            } else {
                0.0
            }
            + KV_ROW_H
            + if has_cal_btn {
                CONTROL_GAP + SpacingTokens::STANDARD_ACTION_HEIGHT
            } else {
                0.0
            };

        let info_rows = self.info_rows(ctx, inner_w);
        let has_hw = !info_rows.is_empty();
        let hw_section = CollapsibleSection {
            title: ctx.tr(StringKey::Battery_Hardware_Information).to_string(),
            expanded: self.hw_info_section.expanded,
            body_height_dip: kv_block_height(&info_rows),
            header_height_dip: 22.0,
        };
        let hw_h = if has_hw {
            cp * 2.0 + hw_section.animated_total_height(&self.motion, NODE_HW_INFO_SECTION)
        } else {
            0.0
        };

        let mut content_height = 8.0_f32 + overview_h + gap;
        if mgmt_h > 0.0 {
            content_height += mgmt_h + gap;
        }
        if adapter_h > 0.0 {
            content_height += adapter_h + gap;
        }
        content_height += telemetry_h + gap + health_h;
        if hw_h > 0.0 {
            content_height += gap + hw_h;
        }
        content_height += 12.0;

        let win_size = ctx.clamp_content_size(
            win_w,
            SpacingTokens::TITLE_BAR_HEIGHT + content_height,
            max_work_height_dip,
        );
        let scroll_viewport = DipRect::new(
            0.0,
            SpacingTokens::TITLE_BAR_HEIGHT,
            win_w,
            (win_size.height - SpacingTokens::TITLE_BAR_HEIGHT).max(0.0),
        );

        let mut y = SpacingTokens::TITLE_BAR_HEIGHT + 8.0 - self.scroll.scroll_y;

        // 1. Battery Overview
        let overview_card = DipRect::new(pad_x, y, card_w, overview_h);
        let overview_top_row = DipRect::new(overview_card.x + cp, overview_card.y + cp, inner_w, 16.0);
        let overview_hero_row = DipRect::new(
            overview_card.x + cp,
            overview_top_row.bottom() + 2.0,
            inner_w,
            30.0,
        );
        let overview_meter_rect = DipRect::new(
            overview_card.x + cp,
            overview_hero_row.bottom() + 8.0,
            inner_w,
            5.0,
        );
        let overview_summary_rect = show_summary.then(|| {
            DipRect::new(
                overview_card.x + cp,
                overview_meter_rect.bottom() + 12.0,
                inner_w,
                34.0,
            )
        });
        y += overview_h + gap;

        // 2. Battery Management
        let (mgmt_card, charge_limit_rect, battery_mode_rect, usb_header_rect, usb_track_rect) =
            if mgmt_h > 0.0 {
                let mc = DipRect::new(pad_x, y, card_w, mgmt_h);
                let mut py = mc.y + cp + HEADER_H + 10.0;
                let cl_r = if show_cl {
                    let r = DipRect::new(mc.x + cp, py, inner_w, SpacingTokens::STANDARD_ACTION_HEIGHT);
                    py += SpacingTokens::STANDARD_ACTION_HEIGHT + CONTROL_GAP;
                    r
                } else {
                    DipRect::ZERO
                };
                let mode_r = if show_mode {
                    let r = DipRect::new(mc.x + cp, py, inner_w, SpacingTokens::STANDARD_ACTION_HEIGHT);
                    py += SpacingTokens::STANDARD_ACTION_HEIGHT + CONTROL_GAP;
                    r
                } else {
                    DipRect::ZERO
                };
                let (uh_r, ut_r) = if show_usb {
                    let hdr = DipRect::new(mc.x + cp, py, inner_w, SLIDER_HEADER_H);
                    let trk = DipRect::new(
                        mc.x + cp,
                        py + SLIDER_HEADER_H,
                        inner_w,
                        SpacingTokens::SLIDER_HIT_TARGET,
                    );
                    (hdr, trk)
                } else {
                    (DipRect::ZERO, DipRect::ZERO)
                };
                y += mgmt_h + gap;
                (Some(mc), cl_r, mode_r, uh_r, ut_r)
            } else {
                (
                    None,
                    DipRect::ZERO,
                    DipRect::ZERO,
                    DipRect::ZERO,
                    DipRect::ZERO,
                )
            };

        // 3. AC Adapter
        let (adapter_card, adapter_header_rect, adapter_track_rect, adapter_pd_row_rect) =
            if adapter_h > 0.0 {
                let ac = DipRect::new(pad_x, y, card_w, adapter_h);
                let mut ay = ac.y + cp + HEADER_H + HEADER_BODY_GAP;
                let (hdr, trk) = if show_adapter {
                    let h = DipRect::new(ac.x + cp, ay, inner_w, SLIDER_HEADER_H);
                    let t = DipRect::new(
                        ac.x + cp,
                        ay + SLIDER_HEADER_H,
                        inner_w,
                        SpacingTokens::SLIDER_HIT_TARGET,
                    );
                    ay += SLIDER_BLOCK_H + CONTROL_GAP;
                    (h, t)
                } else {
                    (DipRect::ZERO, DipRect::ZERO)
                };
                let pd_r = show_pd.then(|| DipRect::new(ac.x + cp, ay, inner_w, KV_ROW_H));
                y += adapter_h + gap;
                (Some(ac), hdr, trk, pd_r)
            } else {
                (None, DipRect::ZERO, DipRect::ZERO, None)
            };

        // 4. Live Battery Telemetry
        let telemetry_card = DipRect::new(pad_x, y, card_w, telemetry_h);
        let telemetry_rows_y = telemetry_card.y + cp + HEADER_H + HEADER_BODY_GAP;
        y += telemetry_h + gap;

        // 5. Battery Health & Capacity
        let health_card = DipRect::new(pad_x, y, card_w, health_h);
        let health_rows_y = health_card.y + cp + HEADER_H + HEADER_BODY_GAP;
        let (health_divider_y, cal_y) = if has_health_rows {
            let div_y = health_rows_y + kv_block_height(&health_rows) + DIVIDER_PAD_V;
            (Some(div_y), div_y + 1.0 + DIVIDER_PAD_V)
        } else {
            (None, health_rows_y)
        };
        let cal_header = DipRect::new(health_card.x + cp, cal_y, inner_w, KV_ROW_H);
        let cal_badge_rect = DipRect::new(cal_header.right() - 160.0, cal_header.y, 160.0, KV_ROW_H);
        let cal_btn_rect = has_cal_btn.then(|| {
            DipRect::new(
                health_card.x + cp,
                cal_header.bottom() + CONTROL_GAP,
                inner_w,
                SpacingTokens::STANDARD_ACTION_HEIGHT,
            )
        });
        y += health_h;

        // 6. Battery Hardware Information (centralized CollapsibleSection, collapsed by default)
        let (hw_card, hw_header_rect) = if has_hw {
            y += gap;
            let hc = DipRect::new(pad_x, y, card_w, hw_h);
            let hdr = DipRect::new(hc.x + cp, hc.y + cp, inner_w, 22.0);
            (Some(hc), hdr)
        } else {
            (None, DipRect::ZERO)
        };

        (
            win_size,
            BatteryLayout {
                scroll_viewport,
                content_height,
                overview_card,
                overview_top_row,
                overview_hero_row,
                overview_meter_rect,
                overview_summary_rect,
                mgmt_card,
                charge_limit_rect,
                battery_mode_rect,
                usb_header_rect,
                usb_track_rect,
                adapter_card,
                adapter_header_rect,
                adapter_track_rect,
                adapter_pd_row_rect,
                telemetry_card,
                telemetry_rows_y,
                health_card,
                health_rows_y,
                health_divider_y,
                cal_header,
                cal_badge_rect,
                cal_btn_rect,
                hw_card,
                hw_header_rect,
                hw_section,
            },
        )
    }

    fn draw_kv_rows(
        canvas: &mut Canvas<'_>,
        start_x: f32,
        start_y: f32,
        width: f32,
        rows: &[KvRow],
        ctx: &ViewContext,
        odometer: Option<(&OdometerState, std::time::Instant)>,
    ) -> Result<(), RenderError> {
        let lbl_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Normal,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        let val_single_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::SemiBold,
            ctx.locale.code(),
        )
        .with_tabular(true)
        .with_align(TextAlign::Trailing, VerticalAlign::Center)
        .with_ellipsis(true);
        let val_wrap_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::SemiBold,
            ctx.locale.code(),
        )
        .with_tabular(true)
        .with_wrap(true)
        .with_align(TextAlign::Trailing, VerticalAlign::Center);

        let mut y = start_y;
        let lbl_w = width * 0.40;
        let val_w = width - lbl_w;
        for row in rows {
            let h = row.height();
            canvas.draw_text(
                &row.label,
                DipRect::new(start_x, y, lbl_w, h),
                &lbl_fmt,
                ctx.theme.text_secondary,
                None,
            )?;
            let val_rect = DipRect::new(start_x + lbl_w, y, val_w, h);
            let val_fmt = if row.wrap_lines > 1 {
                &val_wrap_fmt
            } else {
                &val_single_fmt
            };
            if let Some((odom, now)) = odometer
                && let Some(segs) = row.segments.as_deref()
            {
                let sep = " · ";
                let lead_fmt = val_fmt
                    .clone()
                    .with_align(TextAlign::Leading, VerticalAlign::Center);
                let sep_w = canvas
                    .text_cache_mut()
                    .measure_text(sep, &lead_fmt, val_w, h, None)?
                    .width;
                let mut seg_widths = Vec::with_capacity(segs.len());
                let mut total_w = 0.0_f32;
                for (i, (_, text)) in segs.iter().enumerate() {
                    if i > 0 {
                        total_w += sep_w;
                    }
                    let w = canvas
                        .text_cache_mut()
                        .measure_text(text, &lead_fmt, val_w, h, None)?
                        .width;
                    seg_widths.push(w);
                    total_w += w;
                }
                if total_w <= val_w + 1.0 {
                    let mut cx = val_rect.right() - total_w;
                    for (i, ((slot_id, text), w)) in segs.iter().zip(seg_widths).enumerate() {
                        if i > 0 {
                            canvas.draw_text(
                                sep,
                                DipRect::new(cx, y, sep_w + 1.0, h),
                                &lead_fmt,
                                ctx.theme.text_primary,
                                None,
                            )?;
                            cx += sep_w;
                        }
                        odom.draw_text(
                            canvas,
                            DipRect::new(cx, y, w + 1.0, h),
                            text,
                            &lead_fmt,
                            ctx.theme.text_primary,
                            *slot_id,
                            now,
                        )?;
                        cx += w;
                    }
                } else {
                    canvas.draw_text(&row.value, val_rect, val_fmt, ctx.theme.text_primary, None)?;
                }
            } else if let Some((odom, now)) = odometer
                && let Some(slot_id) = row.slot_id
            {
                odom.draw_text(
                    canvas,
                    val_rect,
                    &row.value,
                    val_fmt,
                    ctx.theme.text_primary,
                    slot_id,
                    now,
                )?;
            } else {
                canvas.draw_text(&row.value, val_rect, val_fmt, ctx.theme.text_primary, None)?;
            }
            y += h + KV_ROW_GAP;
        }
        Ok(())
    }

    fn calibration_status_display<'a>(
        &'a self,
        ctx: &'a ViewContext,
    ) -> (&'a str, preysense_ui::theme::Rgba) {
        match self.snapshot.calibration_capability {
            RuntimeCapabilityState::Unavailable => (
                ctx.tr(StringKey::Battery_Calibration_State_Unsupported),
                ctx.theme.text_muted,
            ),
            RuntimeCapabilityState::TemporarilyInaccessible => {
                (ctx.tr(StringKey::Diag_Unavailable), ctx.theme.warning_text)
            }
            RuntimeCapabilityState::Available if self.snapshot.calibration_active => (
                ctx.tr(StringKey::Battery_Calibration_Badge_InProgress),
                ctx.theme.accent,
            ),
            RuntimeCapabilityState::Available => match self.snapshot.last_calibrated_text.as_deref() {
                Some(text) => (text, ctx.theme.text_primary),
                None => (
                    ctx.tr(StringKey::Battery_Calibration_Never),
                    ctx.theme.text_secondary,
                ),
            },
        }
    }
}

impl NativeView for BatteryWindowView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Battery
    }

    fn title(&self, ctx: &ViewContext) -> String {
        ctx.tr(StringKey::Battery).to_string()
    }

    fn build_frame(&self, ctx: &ViewContext, max_work_height_dip: f32) -> ViewFrame {
        let (win_size, l) = self.compute_layout(ctx, max_work_height_dip);
        let mut frame = ViewFrame::empty(win_size, ctx.tr(StringKey::Battery));
        frame.scroll_viewport = Some(l.scroll_viewport);
        frame.content_height = l.content_height;

        let cp = SpacingTokens::CARD_PADDING;
        let inner_w = (l.overview_card.width - cp * 2.0).max(0.0);

        let mut id = 10u64;
        frame
            .controls
            .push(title_bar_close_record(id, frame.title_bar_rect, ctx));
        id += 1;

        // 1. Battery Overview
        if let Some(pct) = self.snapshot.charge_percent {
            frame.controls.push(ControlRecord::progress(
                id,
                "Battery.ChargeBar",
                ctx.tr(StringKey::Battery_Charge),
                l.overview_meter_rect,
                pct as f64,
                100.0,
            ));
            id += 1;
        }

        // 2. Battery Management
        if l.mgmt_card.is_some() {
            if self.show_charge_limit_row() {
                frame.controls.push(ControlRecord::toggle(
                    id,
                    CHARGE_LIMIT_SW_ID,
                    ctx.tr(StringKey::Battery_Charge_Limit),
                    l.charge_limit_rect,
                    self.snapshot.charge_limit_enabled,
                    true,
                ));
                id += 1;
            }
            if self.show_battery_mode_row() {
                let items: Vec<String> = self
                    .battery_modes()
                    .map(|m| ctx.tr(power_mode_label_key(m)).to_string())
                    .collect();
                let cur_label = ctx
                    .tr(power_mode_label_key(self.snapshot.battery_default_mode))
                    .to_string();
                let combo_rect = self.battery_mode_dropdown.combo_rect(l.battery_mode_rect);
                frame.controls.push(ControlRecord::combo(
                    id,
                    BATTERY_MODE_COMBO_ID,
                    format!(
                        "{} ({})",
                        ctx.tr(StringKey::Performance_Mode),
                        ctx.tr(StringKey::On_Battery)
                    ),
                    combo_rect,
                    cur_label,
                    true,
                ));
                id += 1;
                if self.battery_mode_dropdown.popup_open {
                    let popup = self.battery_popup(&l);
                    push_popup_item_controls(
                        &mut frame,
                        &mut id,
                        BATTERY_MODE_COMBO_ID,
                        &popup,
                        &items,
                    );
                }
            }
            if self.show_usb_row() {
                frame.controls.push(ControlRecord::slider(
                    id,
                    USB_SLIDER_ID,
                    ctx.tr(StringKey::USB_Power_Off_Charging),
                    l.usb_track_rect,
                    UiaRangeState {
                        value: self.usb_slider.draft_value,
                        min: 0.0,
                        max: 30.0,
                        small_change: 10.0,
                        large_change: 10.0,
                    },
                    self.snapshot.can_change_usb_charging,
                ));
                id += 1;
            }
        }

        // 3. AC Adapter
        if l.adapter_card.is_some() {
            if self.show_adapter_row() {
                let max_idx = self
                    .snapshot
                    .adapter_limit_presets_watts
                    .len()
                    .saturating_sub(1) as f64;
                let mut slider_rec = ControlRecord::slider(
                    id,
                    ADAPTER_SLIDER_ID,
                    ctx.tr(StringKey::AC_Adapter_Power_Limit),
                    l.adapter_track_rect,
                    UiaRangeState {
                        value: self.adapter_slider.draft_value,
                        min: 0.0,
                        max: max_idx,
                        small_change: 1.0,
                        large_change: 1.0,
                    },
                    self.adapter_editable(),
                );
                slider_rec.value = Some(self.active_adapter_label());
                frame.controls.push(slider_rec);
                id += 1;
            }
            if let Some(pd_r) = l.adapter_pd_row_rect {
                frame.controls.push(ControlRecord::text(
                    id,
                    "Battery.ActivePowerSource",
                    ctx.tr(StringKey::Diag_Label_ActivePowerSource),
                    pd_r,
                    Some(self.usb_pd_label(ctx)),
                ));
                id += 1;
            }
        }

        // 4. Live Battery Telemetry
        let telemetry_rows = self.telemetry_rows(ctx);
        let power_label = ctx.tr(StringKey::Battery_Power);
        frame.controls.push(ControlRecord::text(
            id,
            "Battery.PowerValue",
            power_label,
            DipRect::new(
                l.telemetry_card.x + cp + inner_w * 0.40,
                l.telemetry_rows_y,
                inner_w * 0.60,
                KV_ROW_H,
            ),
            Some(format_signed_watts(
                ctx.locale,
                self.snapshot.signed_power_watts,
            )),
        ));
        id += 1;
        for (i, row) in telemetry_rows.iter().enumerate() {
            frame.controls.push(ControlRecord::text(
                id,
                format!("Battery.LiveRow.{i}"),
                &row.label,
                DipRect::new(
                    l.telemetry_card.x + cp,
                    l.telemetry_rows_y + i as f32 * KV_ROW_PITCH,
                    inner_w,
                    KV_ROW_H,
                ),
                Some(row.value.clone()),
            ));
            id += 1;
        }

        // 5. Battery Health & Capacity
        let health_rows = self.health_capacity_rows(ctx);
        for (i, row) in health_rows.iter().enumerate() {
            frame.controls.push(ControlRecord::text(
                id,
                format!("Battery.HealthRow.{i}"),
                &row.label,
                DipRect::new(
                    l.health_card.x + cp,
                    l.health_rows_y + i as f32 * KV_ROW_PITCH,
                    inner_w,
                    KV_ROW_H,
                ),
                Some(row.value.clone()),
            ));
            id += 1;
        }

        let (last_cal, _) = self.calibration_status_display(ctx);
        frame.controls.push(ControlRecord::text(
            id,
            ids::LAST_CALIBRATED,
            ctx.tr(StringKey::Battery_Calibration_LastCalibrated),
            l.cal_header,
            Some(last_cal.to_string()),
        ));
        id += 1;

        if let Some(btn_r) = l.cal_btn_rect {
            match self.snapshot.calibration_action_state() {
                CalibrationActionState::StartEnabled => {
                    frame.controls.push(ControlRecord::button(
                        id,
                        ids::START_CALIBRATION,
                        ctx.tr(StringKey::Battery_Calibration_Start),
                        btn_r,
                        true,
                    ));
                    id += 1;
                }
                CalibrationActionState::StartDisabledNeedsAc => {
                    frame.controls.push(ControlRecord::button(
                        id,
                        ids::START_CALIBRATION,
                        ctx.tr(StringKey::Battery_Calibration_Start),
                        btn_r,
                        false,
                    ));
                    id += 1;
                }
                CalibrationActionState::CancelActive => {
                    frame.controls.push(ControlRecord::button(
                        id,
                        ids::STOP_CALIBRATION,
                        ctx.tr(StringKey::Battery_Calibration_Stop),
                        btn_r,
                        true,
                    ));
                    id += 1;
                }
                CalibrationActionState::Hidden => {}
            }
        }

        // 6. Battery Hardware Information
        if let Some(hc) = l.hw_card {
            frame.controls.push(ControlRecord::toggle(
                id,
                HW_INFO_TOGGLE_ID,
                ctx.tr(StringKey::Battery_Hardware_Information),
                expander_header_band_rect(hc),
                self.hw_info_section.expanded,
                true,
            ));
            id += 1;
            if self.hw_info_section.expanded {
                let mut ry = l.hw_header_rect.bottom() + 8.0;
                for (i, row) in self.info_rows(ctx, inner_w).into_iter().enumerate() {
                    let h = row.height();
                    frame.controls.push(ControlRecord::text(
                        id,
                        format!("Battery.InfoRow.{i}"),
                        row.label,
                        DipRect::new(l.hw_header_rect.x, ry, inner_w, h),
                        Some(row.value),
                    ));
                    id += 1;
                    ry += h + KV_ROW_GAP;
                }
            }
        }

        frame.clip_content_controls(l.scroll_viewport);
        frame
    }

    fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        frame: &ViewFrame,
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        let (_, l) = self.compute_layout(ctx, frame.window_size.height);
        self.last_locale.set(ctx.locale);
        let cp = SpacingTokens::CARD_PADDING;
        let inner_w = (l.overview_card.width - cp * 2.0).max(0.0);
        let odom_now = std::time::Instant::now();

        // Paint an opaque shell backdrop so windows behind Battery never tint cards inconsistently.
        let shell_bg = ctx.theme.window_shell_bg.with_alpha(255);
        canvas.fill_rect(
            DipRect::new(0.0, 0.0, frame.window_size.width, frame.window_size.height),
            shell_bg,
        )?;

        draw_title_bar(
            canvas,
            frame.title_bar_rect,
            ctx.tr(StringKey::Battery),
            "",
            self.state_for("BtnClose", true),
            ctx,
        )?;

        canvas.push_clip(l.scroll_viewport);

        // 1. Battery Overview
        canvas.fill_rounded_rect(l.overview_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        let caption_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        let caption_right_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            ctx.locale.code(),
        )
        .with_tabular(true)
        .with_align(TextAlign::Trailing, VerticalAlign::Center)
        .with_ellipsis(true);
        let status_text = self.overview_status_text(ctx);
        let left_top_w = if status_text.is_empty() {
            l.overview_top_row.width
        } else {
            l.overview_top_row.width * 0.44
        };
        canvas.draw_text(
            ctx.tr(StringKey::Battery_Charge_Header),
            DipRect::new(
                l.overview_top_row.x,
                l.overview_top_row.y,
                left_top_w,
                l.overview_top_row.height,
            ),
            &caption_fmt,
            ctx.theme.text_secondary,
            None,
        )?;
        if !status_text.is_empty() {
            canvas.draw_text(
                &status_text,
                DipRect::new(
                    l.overview_top_row.x + left_top_w,
                    l.overview_top_row.y,
                    l.overview_top_row.width - left_top_w,
                    l.overview_top_row.height,
                ),
                &caption_right_fmt,
                ctx.theme.text_secondary,
                None,
            )?;
        }

        let hero_fmt = TextFormatKey::new(
            TypographyTokens::DISPLAY_FONT_FAMILY,
            26.0,
            TextWeight::SemiBold,
            ctx.locale.code(),
        )
        .with_tabular(true)
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        let charge_text = self
            .snapshot
            .charge_percent
            .map(|p| format!("{}%", p.min(100)))
            .unwrap_or_else(|| EM_DASH.to_string());
        self.odometer.draw_text(
            canvas,
            DipRect::new(
                l.overview_hero_row.x,
                l.overview_hero_row.y,
                l.overview_hero_row.width * 0.42,
                l.overview_hero_row.height,
            ),
            &charge_text,
            &hero_fmt,
            ctx.theme.text_primary,
            ODOM_CHARGE,
            odom_now,
        )?;
        let energy_text = self.overview_energy_text();
        if !energy_text.is_empty() {
            let energy_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_BODY,
                TextWeight::Normal,
                ctx.locale.code(),
            )
            .with_tabular(true)
            .with_align(TextAlign::Trailing, VerticalAlign::Center)
            .with_ellipsis(true);
            canvas.draw_text(
                &energy_text,
                DipRect::new(
                    l.overview_hero_row.x + l.overview_hero_row.width * 0.35,
                    l.overview_hero_row.y + 4.0,
                    l.overview_hero_row.width * 0.65,
                    l.overview_hero_row.height - 4.0,
                ),
                &energy_fmt,
                ctx.theme.text_secondary,
                None,
            )?;
        }

        let meter_fill = match self.state_key() {
            Some(StringKey::Battery_Charging) => ctx.theme.success_text,
            Some(StringKey::Battery_Discharging_On_AC) => ctx.theme.warning_text,
            _ => ctx.theme.control_track_fill,
        };
        self.charge_meter.draw(
            canvas,
            l.overview_meter_rect,
            self.snapshot.charge_percent.map(|p| p as f32),
            meter_fill,
            &ctx.theme,
            &self.motion,
        )?;

        if let Some(sr) = l.overview_summary_rect {
            let health_text = self
                .snapshot
                .health_percent()
                .map(|p| format!("{p:.1}%"))
                .unwrap_or_else(|| EM_DASH.to_string());
            let temp_text = format_temperature(
                self.snapshot.temperature_c,
                self.snapshot.temperature_unit,
                false,
            );
            let cycles_text = self
                .snapshot
                .cycle_count
                .map(|c| c.to_string())
                .unwrap_or_else(|| EM_DASH.to_string());
            let cols = [
                (
                    ctx.tr(StringKey::Battery_Health_Short),
                    health_text.as_str(),
                    Some(ODOM_HEALTH),
                    TextAlign::Leading,
                ),
                (
                    ctx.tr(StringKey::Battery_Temperature_Short),
                    temp_text.as_str(),
                    Some(ODOM_TEMP),
                    TextAlign::Center,
                ),
                (
                    ctx.tr(StringKey::Battery_Cycles_Short),
                    cycles_text.as_str(),
                    Some(ODOM_CYCLES),
                    TextAlign::Trailing,
                ),
            ];
            for (label, val, odom_slot, align) in cols {
                let lbl_fmt = caption_fmt
                    .clone()
                    .with_align(align, VerticalAlign::Center);
                let val_fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_BODY,
                    TextWeight::SemiBold,
                    ctx.locale.code(),
                )
                .with_tabular(true)
                .with_align(align, VerticalAlign::Center)
                .with_ellipsis(true);
                canvas.draw_text(
                    label,
                    DipRect::new(sr.x, sr.y, sr.width, 16.0),
                    &lbl_fmt,
                    ctx.theme.text_secondary,
                    None,
                )?;
                let vr = DipRect::new(sr.x, sr.y + 16.0, sr.width, 18.0);
                if let Some(slot_id) = odom_slot {
                    self.odometer.draw_text(
                        canvas,
                        vr,
                        val,
                        &val_fmt,
                        ctx.theme.text_primary,
                        slot_id,
                        odom_now,
                    )?;
                } else {
                    canvas.draw_text(val, vr, &val_fmt, ctx.theme.text_primary, None)?;
                }
            }
        }

        // 2. Battery Management
        if let Some(mc) = l.mgmt_card {
            canvas.fill_rounded_rect(mc, RadiiTokens::CARD, ctx.theme.card_bg)?;
            draw_section_header(
                canvas,
                DipRect::new(mc.x + cp, mc.y + cp, inner_w, HEADER_H),
                Some("Lucide.SlidersHorizontal"),
                ctx.tr(StringKey::Battery_Management),
                None,
                None,
                ctx,
            )?;
            if self.show_charge_limit_row() {
                SettingSwitchRow {
                    title: ctx.tr(StringKey::Battery_Charge_Limit).to_string(),
                    icon_key: None,
                    warning_tooltip: None,
                    switch: RectangularSwitch {
                        checked: self.snapshot.charge_limit_enabled,
                        on_text: Some("80%".to_string()),
                        off_text: Some("100%".to_string()),
                        state: self.state_for(CHARGE_LIMIT_SW_ID, true),
                        automation_id: CHARGE_LIMIT_SW_ID.to_string(),
                    },
                }
                .draw_with_motion(
                    canvas,
                    l.charge_limit_rect,
                    &ctx.theme,
                    ctx.locale.code(),
                    &self.motion,
                    NODE_CHARGE_LIMIT_SW,
                )?;
            }
            if self.show_battery_mode_row() {
                let mut dd = self.battery_mode_dropdown.clone();
                dd.title = format!(
                    "{} ({})",
                    ctx.tr(StringKey::Performance_Mode),
                    ctx.tr(StringKey::On_Battery)
                );
                dd.items = self
                    .battery_modes()
                    .map(|m| ctx.tr(power_mode_label_key(m)).to_string())
                    .collect();
                dd.selected_index = self
                    .battery_modes()
                    .position(|m| m == self.snapshot.battery_default_mode)
                    .unwrap_or(0);
                dd.state = self.state_for(BATTERY_MODE_COMBO_ID, true);
                dd.draw_with_motion(
                    canvas,
                    l.battery_mode_rect,
                    &ctx.theme,
                    ctx.locale.code(),
                    &self.motion,
                    NODE_BATTERY_MODE_DD,
                )?;
            }
            if self.show_usb_row() {
                let mut usb_sl = self.usb_slider.clone();
                usb_sl.title = ctx.tr(StringKey::USB_Power_Off_Charging).to_string();
                usb_sl.zero_value_text = Some(ctx.tr(StringKey::Disabled).to_string());
                usb_sl.state = self.state_for(USB_SLIDER_ID, self.snapshot.can_change_usb_charging);
                usb_sl.state.pressed = self.dragging_usb;
                usb_sl.draw(
                    canvas,
                    l.usb_header_rect,
                    l.usb_track_rect,
                    &ctx.theme,
                    ctx.locale.code(),
                )?;
            }
        }

        // 3. AC Adapter
        if let Some(ac) = l.adapter_card {
            canvas.fill_rounded_rect(ac, RadiiTokens::CARD, ctx.theme.card_bg)?;
            draw_section_header(
                canvas,
                DipRect::new(ac.x + cp, ac.y + cp, inner_w, HEADER_H),
                Some("Lucide.Zap"),
                ctx.tr(StringKey::Power_Source_AcAdapter),
                None,
                None,
                ctx,
            )?;
            if self.show_adapter_row() {
                let enabled = self.adapter_editable();
                let color = if enabled {
                    ctx.theme.text_primary
                } else {
                    ctx.theme.text_muted
                };
                let label_fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_BODY,
                    TextWeight::Medium,
                    ctx.locale.code(),
                )
                .with_align(TextAlign::Leading, VerticalAlign::Center)
                .with_ellipsis(true);
                let val_fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_BODY,
                    TextWeight::SemiBold,
                    ctx.locale.code(),
                )
                .with_tabular(true)
                .with_align(TextAlign::Trailing, VerticalAlign::Center);
                let val = self.active_adapter_label();
                let hdr = l.adapter_header_rect;
                let val_w = canvas
                    .text_cache_mut()
                    .measure_text(&val, &val_fmt, hdr.width * 0.5, hdr.height, None)?
                    .width
                    .min(hdr.width * 0.5);
                canvas.draw_text(
                    ctx.tr(StringKey::AC_Adapter_Power_Limit),
                    DipRect::new(hdr.x, hdr.y, (hdr.width - val_w - 8.0).max(0.0), hdr.height),
                    &label_fmt,
                    color,
                    None,
                )?;
                canvas.draw_text(&val, hdr, &val_fmt, color, None)?;
                let mut slider = self.adapter_slider.clone();
                slider.state = self.state_for(ADAPTER_SLIDER_ID, enabled);
                slider.state.pressed = self.dragging_adapter;
                slider.draw(
                    canvas,
                    DipRect::ZERO,
                    l.adapter_track_rect,
                    &ctx.theme,
                    ctx.locale.code(),
                )?;
            }
            if let Some(pd_r) = l.adapter_pd_row_rect {
                let pd_rows = [KvRow::plain(
                    ctx.tr(StringKey::Diag_Label_ActivePowerSource).to_string(),
                    self.usb_pd_label(ctx),
                )];
                Self::draw_kv_rows(canvas, pd_r.x, pd_r.y, pd_r.width, &pd_rows, ctx, None)?;
            }
        }

        // 4. Live Battery Telemetry
        canvas.fill_rounded_rect(l.telemetry_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        draw_section_header(
            canvas,
            DipRect::new(
                l.telemetry_card.x + cp,
                l.telemetry_card.y + cp,
                inner_w,
                HEADER_H,
            ),
            Some("Lucide.Activity"),
            ctx.tr(StringKey::Battery_Live_Telemetry),
            None,
            None,
            ctx,
        )?;
        let telemetry_rows = self.telemetry_rows(ctx);
        Self::draw_kv_rows(
            canvas,
            l.telemetry_card.x + cp,
            l.telemetry_rows_y,
            inner_w,
            &telemetry_rows,
            ctx,
            Some((&self.odometer, odom_now)),
        )?;

        // 5. Battery Health & Capacity
        canvas.fill_rounded_rect(l.health_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        draw_section_header(
            canvas,
            DipRect::new(l.health_card.x + cp, l.health_card.y + cp, inner_w, HEADER_H),
            Some("Lucide.ShieldCheck"),
            ctx.tr(StringKey::Battery_Health_And_Capacity),
            None,
            None,
            ctx,
        )?;
        let health_rows = self.health_capacity_rows(ctx);
        if !health_rows.is_empty() {
            Self::draw_kv_rows(
                canvas,
                l.health_card.x + cp,
                l.health_rows_y,
                inner_w,
                &health_rows,
                ctx,
                Some((&self.odometer, odom_now)),
            )?;
        }
        if let Some(div_y) = l.health_divider_y {
            canvas.fill_rect(
                DipRect::new(l.health_card.x + cp, div_y, inner_w, 1.0),
                ctx.theme.separator,
            )?;
        }
        let lbl_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Normal,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        canvas.draw_text(
            ctx.tr(StringKey::Battery_Calibration_LastCalibrated),
            DipRect::new(
                l.cal_header.x,
                l.cal_header.y,
                (l.cal_header.width - 168.0).max(40.0),
                l.cal_header.height,
            ),
            &lbl_fmt,
            ctx.theme.text_secondary,
            None,
        )?;
        let (cal_text, cal_color) = self.calibration_status_display(ctx);
        let cal_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Trailing, VerticalAlign::Center)
        .with_ellipsis(true);
        canvas.draw_text(cal_text, l.cal_badge_rect, &cal_fmt, cal_color, None)?;
        if let Some(br) = l.cal_btn_rect {
            match self.snapshot.calibration_action_state() {
                CalibrationActionState::StartEnabled => {
                    let mut b = Button::primary(ctx.tr(StringKey::Battery_Calibration_Start));
                    b.automation_id = ids::START_CALIBRATION.to_string();
                    b.state = self.state_for(ids::START_CALIBRATION, true);
                    b.draw(canvas, br, &ctx.theme, ctx.locale.code())?;
                }
                CalibrationActionState::StartDisabledNeedsAc => {
                    let mut b = Button::primary(ctx.tr(StringKey::Battery_Calibration_Start));
                    b.automation_id = ids::START_CALIBRATION.to_string();
                    b.state = self.state_for(ids::START_CALIBRATION, false);
                    b.draw(canvas, br, &ctx.theme, ctx.locale.code())?;
                }
                CalibrationActionState::CancelActive => {
                    let mut b = Button::subtle_danger(ctx.tr(StringKey::Battery_Calibration_Stop));
                    b.automation_id = ids::STOP_CALIBRATION.to_string();
                    b.state = self.state_for(ids::STOP_CALIBRATION, true);
                    b.draw(canvas, br, &ctx.theme, ctx.locale.code())?;
                }
                CalibrationActionState::Hidden => {}
            }
        }

        // 6. Battery Hardware Information (centralized CollapsibleSection, collapsed by default)
        if let Some(hc) = l.hw_card {
            canvas.fill_rounded_rect(hc, RadiiTokens::CARD, ctx.theme.card_bg)?;
            let highlight = self
                .motion
                .current_color(TrackKey::new(
                    NODE_HW_INFO_HEADER,
                    AnimatedProperty::Background,
                ))
                .unwrap_or_else(|| self.hw_header_background(&ctx.theme));
            if highlight.a > 0 {
                canvas.fill_rounded_rect(
                    expander_header_band_rect(hc),
                    RadiiTokens::CONTROL,
                    highlight,
                )?;
            }
            draw_section_header(
                canvas,
                DipRect::new(
                    l.hw_header_rect.x,
                    l.hw_header_rect.y,
                    (l.hw_header_rect.width - 20.0).max(40.0),
                    l.hw_header_rect.height,
                ),
                Some("Lucide.Info"),
                ctx.tr(StringKey::Battery_Hardware_Information),
                None,
                None,
                ctx,
            )?;
            l.hw_section.draw_chevron(
                canvas,
                DipRect::new(
                    l.hw_header_rect.right() - 16.0,
                    l.hw_header_rect.center_y() - 7.0,
                    14.0,
                    14.0,
                ),
                ctx.theme.text_secondary,
                &self.motion,
                NODE_HW_INFO_SECTION,
            )?;

            let section_inner = DipRect::new(
                l.hw_header_rect.x,
                l.hw_header_rect.y,
                l.hw_header_rect.width,
                (hc.bottom() - cp - l.hw_header_rect.y).max(0.0),
            );
            if let Some(body_clip) =
                l.hw_section
                    .body_clip_rect(section_inner, &self.motion, NODE_HW_INFO_SECTION)
            {
                let reveal_p = l
                    .hw_section
                    .reveal_progress(&self.motion, NODE_HW_INFO_SECTION);
                let info_rows = self.info_rows(ctx, inner_w);
                let state = CollapsibleSection::push_body_transition(canvas, body_clip, reveal_p);
                Self::draw_kv_rows(
                    canvas,
                    l.hw_header_rect.x,
                    body_clip.y,
                    l.hw_header_rect.width,
                    &info_rows,
                    ctx,
                    Some((&self.odometer, odom_now)),
                )?;
                CollapsibleSection::pop_body_transition(canvas, state);
            }
        }

        canvas.pop_clip();

        let popup_p = self.popup_progress();
        if self.show_battery_mode_row() && (self.battery_mode_dropdown.popup_open || popup_p > 0.001)
        {
            let items: Vec<String> = self
                .battery_modes()
                .map(|m| ctx.tr(power_mode_label_key(m)).to_string())
                .collect();
            let sel = self
                .battery_modes()
                .position(|m| m == self.snapshot.battery_default_mode)
                .unwrap_or(0);
            let popup = self
                .last_battery_popup
                .unwrap_or_else(|| self.battery_popup(&l));
            popup.draw_animated(
                canvas,
                &ctx.theme,
                ctx.locale.code(),
                &items,
                Some(sel),
                if self.battery_mode_dropdown.popup_open {
                    self.battery_popup_hovered
                } else {
                    None
                },
                popup_p,
            )?;
        }
        let mut sc = self.scroll;
        sc.viewport_height = l.scroll_viewport.height;
        sc.content_height = l.content_height;
        draw_scrollbar_if_needed(canvas, l.scroll_viewport, sc, ctx)
    }

    fn cancel_pointer(&mut self) {
        self.hovered_id = None;
        self.pressed_id = None;
        let cancelled_adapter = std::mem::take(&mut self.dragging_adapter);
        if cancelled_adapter {
            self.adapter_slider.cancel_drag();
        }
        self.adapter_slider.state.hovered = false;
        let cancelled_usb = std::mem::take(&mut self.dragging_usb);
        if cancelled_usb {
            self.usb_slider.cancel_drag();
        }
        self.usb_slider.state.hovered = false;
        if cancelled_adapter || cancelled_usb {
            self.sync_sliders_from_snapshot();
        }
        self.motion.cancel_node(NODE_HW_INFO_HEADER);
    }

    fn on_hidden(&mut self) -> Vec<ViewAction> {
        self.cancel_pointer();
        self.battery_mode_dropdown.popup_open = false;
        self.battery_popup_hovered = None;
        self.last_battery_popup = None;
        self.motion.clear_all();
        self.odometer.clear();
        self.charge_meter = BatteryMeterState::new(NODE_CHARGE_METER);
        Vec::new()
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
        if self.dragging_usb && self.snapshot.can_change_usb_charging {
            let now = std::time::Instant::now();
            let prev = self.usb_slider.draft_value;
            return self.usb_slider.drag_to_x(l.usb_track_rect, pt.x, now) != prev;
        }
        if self.dragging_adapter && self.adapter_editable() {
            let now = std::time::Instant::now();
            let old = self.adapter_slider.draft_value;
            return self
                .adapter_slider
                .drag_to_x(l.adapter_track_rect, pt.x, now)
                != old;
        }
        if self.battery_mode_dropdown.popup_open {
            let popup = self.battery_popup(&l);
            let next_hov = popup.hit(pt);
            if next_hov != self.battery_popup_hovered {
                self.battery_popup_hovered = next_hov;
                return true;
            }
            return false;
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let next = frame
            .hit_control(pt)
            .filter(|c| c.is_enabled)
            .map(|c| c.automation_id.clone());
        let hov_adapter = next.as_deref() == Some(ADAPTER_SLIDER_ID);
        let hov_usb = next.as_deref() == Some(USB_SLIDER_ID);
        let adapter_changed = self.adapter_slider.state.hovered != hov_adapter;
        let usb_changed = self.usb_slider.state.hovered != hov_usb;
        self.adapter_slider.state.hovered = hov_adapter;
        self.usb_slider.state.hovered = hov_usb;
        if next != self.hovered_id || adapter_changed || usb_changed {
            let previous = self.hw_header_background(&ctx.theme);
            self.hovered_id = next;
            self.animate_hw_header(previous, &ctx.theme);
            true
        } else {
            false
        }
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        if button != MouseButton::Left {
            return Vec::new();
        }
        let now = std::time::Instant::now();
        let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
        if self.battery_mode_dropdown.popup_open {
            let popup = self.battery_popup(&l);
            self.last_battery_popup = Some(popup);
            let mut actions = Vec::new();
            if let Some(idx) = popup.hit(pt)
                && let Some(mode) = self.battery_modes().nth(idx)
                && mode != self.snapshot.battery_default_mode
            {
                actions.push(ViewAction::SetBatteryDefaultMode(mode));
            }
            let _ = self.dismiss_battery_popup(now);
            return actions;
        }
        if self.show_usb_row()
            && self.snapshot.can_change_usb_charging
            && l.scroll_viewport.contains(pt)
            && l.usb_track_rect.contains(pt)
        {
            self.dragging_usb = true;
            self.pressed_id = Some(USB_SLIDER_ID.to_string());
            self.usb_slider.state.pressed = true;
            self.usb_slider.drag_to_x(l.usb_track_rect, pt.x, now);
            return Vec::new();
        }
        if self.show_adapter_row()
            && self.adapter_editable()
            && l.scroll_viewport.contains(pt)
            && l.adapter_track_rect.contains(pt)
        {
            self.dragging_adapter = true;
            self.pressed_id = Some(ADAPTER_SLIDER_ID.to_string());
            self.adapter_slider.state.pressed = true;
            let _ = self
                .adapter_slider
                .drag_to_x(l.adapter_track_rect, pt.x, now);
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let previous = self.hw_header_background(&ctx.theme);
        self.pressed_id = frame
            .hit_control(pt)
            .filter(|c| c.is_enabled)
            .map(|c| c.automation_id.clone());
        self.animate_hw_header(previous, &ctx.theme);
        Vec::new()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        if button != MouseButton::Left {
            return Vec::new();
        }
        let previous = self.hw_header_background(&ctx.theme);
        let pressed = self.pressed_id.take();
        if self.dragging_usb {
            self.dragging_usb = false;
            self.usb_slider.state.pressed = false;
            if let Some(committed) = self.usb_slider.end_drag()
                && self.snapshot.can_change_usb_charging
            {
                let pct = committed.round().clamp(0.0, 30.0) as u8;
                self.snapshot.usb_charging_cutoff_percent = pct;
                return vec![ViewAction::SetUsbChargingCutoff(pct)];
            }
            return Vec::new();
        }
        if self.dragging_adapter {
            self.dragging_adapter = false;
            self.adapter_slider.state.pressed = false;
            let initial = self.adapter_slider.committed_value;
            if let Some(val) = self.adapter_slider.end_drag()
                && val != initial
                && self.adapter_editable()
            {
                let max_idx = self
                    .snapshot
                    .adapter_limit_presets_watts
                    .len()
                    .saturating_sub(1);
                let idx = (val.round() as usize).min(max_idx);
                return vec![ViewAction::SetAdapterPowerLimitPreset(idx)];
            }
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let hit = frame.hit_control(pt).filter(|hit| hit.is_enabled);
        self.hovered_id = hit.map(|hit| hit.automation_id.clone());
        self.animate_hw_header(previous, &ctx.theme);
        let Some(hit) = hit else {
            return Vec::new();
        };
        if pressed.as_deref() != Some(hit.automation_id.as_str()) {
            return Vec::new();
        }
        match hit.automation_id.as_str() {
            "BtnClose" => vec![ViewAction::CloseWindow(WindowSurfaceId::Battery)],
            CHARGE_LIMIT_SW_ID => {
                let prev = self.snapshot.charge_limit_enabled;
                let next = !prev;
                self.snapshot.charge_limit_enabled = next;
                self.motion.trigger_switch_progress(
                    NODE_CHARGE_LIMIT_SW,
                    prev,
                    next,
                    std::time::Instant::now(),
                );
                vec![ViewAction::SetBatteryChargeLimit(next)]
            }
            BATTERY_MODE_COMBO_ID if self.show_battery_mode_row() => {
                let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
                self.last_battery_popup = Some(self.battery_popup(&l));
                let next_open = !self.battery_mode_dropdown.popup_open;
                self.battery_mode_dropdown.popup_open = next_open;
                self.battery_popup_hovered = None;
                self.motion.trigger_popup_open(
                    NODE_BATTERY_MODE_POPUP,
                    next_open,
                    std::time::Instant::now(),
                );
                Vec::new()
            }
            HW_INFO_TOGGLE_ID => {
                let next = !self.hw_info_section.expanded;
                self.hw_info_section.animate_expanded(
                    &mut self.motion,
                    NODE_HW_INFO_SECTION,
                    next,
                    std::time::Instant::now(),
                );
                Vec::new()
            }
            ids::START_CALIBRATION
                if self.snapshot.calibration_action_state()
                    == CalibrationActionState::StartEnabled =>
            {
                vec![ViewAction::StartBatteryCalibration]
            }
            ids::STOP_CALIBRATION
                if self.snapshot.calibration_action_state()
                    == CalibrationActionState::CancelActive =>
            {
                vec![ViewAction::StopBatteryCalibration]
            }
            _ => Vec::new(),
        }
    }

    fn handle_mouse_wheel(&mut self, pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        if self.dismiss_battery_popup(std::time::Instant::now()) {
            return true;
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        frame.scroll_by_wheel(&mut self.scroll, pt, delta_notches)
    }

    fn handle_key_down(&mut self, _key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        Vec::new()
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.odometer.set_animations_allowed(allowed);
        self.motion.set_animations_allowed(allowed);
        if !allowed {
            self.charge_meter.clear(&mut self.motion);
        }
    }

    fn poll_pending(&mut self, now: std::time::Instant) -> Vec<ViewAction> {
        let _ = self.odometer.tick(now);
        let _ = self.motion.tick(now);
        if !self.battery_mode_dropdown.popup_open && self.popup_progress() <= 0.001 {
            self.last_battery_popup = None;
        }
        Vec::new()
    }

    fn has_resizing_motion(&self) -> bool {
        self.motion.has_active_for_node(NODE_HW_INFO_SECTION)
    }

    fn next_deadline(&self) -> Option<std::time::Instant> {
        let now = std::time::Instant::now();
        match (
            self.odometer.next_deadline(now),
            self.motion.next_deadline(now),
        ) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::common::vk;
    use preysense_i18n::Locale;
    use preysense_ui::theme::ThemeTokens;

    #[test]
    fn battery_calibration_strictly_gated_and_never_mutates_charge_limit() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Battery,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        assert_eq!(ctx.spec.width_dip, 450);
        assert_eq!(ctx.spec.automation_id, "Battery.Window");

        // Missing uFunctionList & 0x02 hides calibration button.
        let v_no_bit = BatteryWindowView::new(BatterySnapshot {
            power_source: PowerSourceKind::Ac,
            calibration_capability: RuntimeCapabilityState::Available,
            function_list_flags: 0,
            ..Default::default()
        });
        assert_eq!(
            v_no_bit.snapshot.calibration_action_state(),
            CalibrationActionState::Hidden
        );
        assert!(
            v_no_bit
                .build_frame(&ctx, 900.0)
                .find_control(ids::START_CALIBRATION)
                .is_none()
        );

        // On battery with bit 0x02 disables Start button.
        let v_batt = BatteryWindowView::new(BatterySnapshot {
            power_source: PowerSourceKind::Battery,
            calibration_capability: RuntimeCapabilityState::Available,
            function_list_flags: BATTERY_CALIBRATION_FUNCTION_BIT,
            ..Default::default()
        });
        let f_batt = v_batt.build_frame(&ctx, 900.0);
        assert!(
            !f_batt
                .find_control(ids::START_CALIBRATION)
                .unwrap()
                .is_enabled
        );

        // Temporarily inaccessible hides Start button.
        let v_inacc = BatteryWindowView::new(BatterySnapshot {
            power_source: PowerSourceKind::Ac,
            calibration_capability: RuntimeCapabilityState::TemporarilyInaccessible,
            function_list_flags: BATTERY_CALIBRATION_FUNCTION_BIT,
            ..Default::default()
        });
        assert_eq!(
            v_inacc.snapshot.calibration_action_state(),
            CalibrationActionState::Hidden
        );

        // On AC + bit 0x02 + Available enables Start and preserves charge_limit_enabled.
        let mut v_ok = BatteryWindowView::new(BatterySnapshot {
            power_source: PowerSourceKind::Ac,
            signed_power_watts: Some(12.5),
            calibration_capability: RuntimeCapabilityState::Available,
            charge_limit_capability: RuntimeCapabilityState::Available,
            function_list_flags: BATTERY_CALIBRATION_FUNCTION_BIT,
            charge_limit_enabled: true,
            ..Default::default()
        });
        let f_ok = v_ok.build_frame(&ctx, 900.0);
        assert!(f_ok.find_control("Battery.ChargeLimitSwitch").is_none());
        assert_eq!(
            f_ok.find_control("Battery.PowerValue")
                .unwrap()
                .value
                .as_deref(),
            Some("+12.5 W")
        );
        // Clicking Start Calibration emits StartBatteryCalibration (confirmed via modal in app host).
        let btn = f_ok.find_control(ids::START_CALIBRATION).unwrap().rect;
        let pt = DipPoint::new(btn.center_x(), btn.center_y());
        let _ = v_ok.handle_pointer_down(pt, MouseButton::Left, &ctx);
        assert_eq!(
            v_ok.handle_pointer_up(pt, MouseButton::Left, &ctx),
            vec![ViewAction::StartBatteryCalibration]
        );
        assert!(v_ok.handle_key_down(vk::ESCAPE, &ctx).is_empty());
        assert!(v_ok.snapshot.charge_limit_enabled);

        // Live firmware state sync updates active calibration state without mutating charge_limit_enabled.
        v_ok.sync_live_firmware_state(
            BATTERY_CALIBRATION_FUNCTION_BIT,
            RuntimeCapabilityState::Available,
            true,
            Some("In progress".to_string()),
        );
        assert!(v_ok.snapshot.calibration_active);
        assert!(v_ok.snapshot.charge_limit_enabled);
        assert_eq!(
            v_ok.snapshot.calibration_action_state(),
            CalibrationActionState::CancelActive
        );
    }

    #[test]
    fn six_section_order_no_duplicate_charge_limit_and_collapsible_hw_info() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Battery,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = BatteryWindowView::new(BatterySnapshot {
            has_battery: true,
            charge_percent: Some(80),
            signed_power_watts: Some(16.83),
            power_source: PowerSourceKind::Ac,
            voltage_mv: Some(16_830),
            current_ma: None,
            design_mwh: Some(76_320),
            full_charge_mwh: Some(74_440),
            remaining_mwh: Some(59_200),
            cycle_count: Some(78),
            temperature_c: Some(30.0),
            temperature_unit: TemperatureUnit::Fahrenheit,
            manufacturer: Some("SIMPLO".to_string()),
            model: Some("AP24A7Q".to_string()),
            chemistry: Some("Li-ion".to_string()),
            cell_voltages_mv: vec![4241, 4243, 4243, 4245],
            charge_limit_enabled: true,
            charge_limit_capability: RuntimeCapabilityState::Available,
            adapter_limit_presets_watts: vec![180, 230, 330],
            adapter_limit_active_watts: Some(230),
            can_change_adapter_limit: true,
            available_battery_modes: vec![PowerMode::Eco, PowerMode::Quiet, PowerMode::Balanced],
            battery_default_mode: PowerMode::Eco,
            function_list_flags: BATTERY_CALIBRATION_FUNCTION_BIT,
            calibration_capability: RuntimeCapabilityState::Available,
            ..Default::default()
        });
        view.set_motion_allowed(false);

        let telemetry = view.telemetry_rows(&ctx);
        assert_eq!(telemetry.len(), 3);
        assert!(
            telemetry
                .iter()
                .any(|r| r.label == ctx.tr(StringKey::Battery_Current) && r.value == "1.00 A")
        );
        assert!(
            !telemetry
                .iter()
                .any(|r| r.label == ctx.tr(StringKey::Diag_Label_BatteryTemp))
        );
        assert!(
            !telemetry
                .iter()
                .any(|r| r.label == ctx.tr(StringKey::Battery_Charge_Limit))
        );
        assert!(
            !telemetry
                .iter()
                .any(|r| r.label == ctx.tr(StringKey::Battery_Charge))
        );

        let (_, l) = view.compute_layout(&ctx, 1200.0);
        assert!(l.overview_card.y < l.mgmt_card.unwrap().y);
        assert!(l.mgmt_card.unwrap().y < l.adapter_card.unwrap().y);
        assert!(l.adapter_card.unwrap().y < l.telemetry_card.y);
        assert!(l.telemetry_card.y < l.health_card.y);
        assert!(l.health_card.y < l.hw_card.unwrap().y);

        // Hardware Info starts collapsed with no InfoRow controls exposed.
        let collapsed = view.build_frame(&ctx, 1200.0);
        assert!(collapsed.find_control("Battery.InfoRow.0").is_none());
        let toggle = collapsed.find_control(HW_INFO_TOGGLE_ID).unwrap().rect;
        let pt = DipPoint::new(toggle.center_x(), toggle.center_y());
        let _ = view.handle_pointer_down(pt, MouseButton::Left, &ctx);
        assert!(view.handle_pointer_up(pt, MouseButton::Left, &ctx).is_empty());

        let expanded = view.build_frame(&ctx, 1200.0);
        assert!(expanded.find_control("Battery.InfoRow.0").is_some());
        assert!(expanded.content_height > collapsed.content_height);

        // With animations enabled, toggling Hardware Info must report resizing motion
        // so NativeViewWindow resizes the HWND on every MotionTick instead of clipping.
        view.set_motion_allowed(true);
        assert!(!view.has_resizing_motion());
        let expanded_toggle = expanded.find_control(HW_INFO_TOGGLE_ID).unwrap().rect;
        let tpt = DipPoint::new(expanded_toggle.center_x(), expanded_toggle.center_y());
        let _ = view.handle_pointer_down(tpt, MouseButton::Left, &ctx);
        let _ = view.handle_pointer_up(tpt, MouseButton::Left, &ctx);
        assert!(view.has_resizing_motion());
        let settled_at = std::time::Instant::now() + std::time::Duration::from_millis(500);
        let _ = view.poll_pending(settled_at);
        assert!(!view.has_resizing_motion());

        // Hovering the Hardware Info header animates color via NODE_HW_INFO_HEADER
        // without triggering resizing motion.
        view.cancel_pointer();
        let _ = view.handle_pointer_move(tpt, &ctx);
        assert!(
            view.motion
                .has_active_for_node(NODE_HW_INFO_HEADER),
            "header hover should animate smoothly"
        );
        assert!(!view.has_resizing_motion());
        view.cancel_pointer();
        assert!(!view.motion.has_active_for_node(NODE_HW_INFO_HEADER));

        // Odometer rolls independently for Battery Health & Capacity and Hardware Info values.
        let initial = view.snapshot.clone();
        view.set_snapshot(initial);
        let mut next = view.snapshot.clone();
        next.cell_voltages_mv = vec![4241, 4248, 4243, 4245];
        next.full_charge_mwh = Some(74_200);
        next.temperature_c = Some(33.0);
        next.cycle_count = Some(79);
        view.set_snapshot(next);
        let now = std::time::Instant::now();
        assert!(view.odometer.is_active(ODOM_CELL_BASE + 1, now));
        assert!(!view.odometer.is_active(ODOM_CELL_BASE, now));
        assert!(view.odometer.is_active(ODOM_CELL_DELTA, now));
        assert!(view.odometer.is_active(ODOM_FULL_CAP, now));
        assert!(view.odometer.is_active(ODOM_TEMP, now));
        assert!(view.odometer.is_active(ODOM_CYCLES, now));

        let mut next = view.snapshot.clone();
        next.temperature_unit = TemperatureUnit::Celsius;
        view.set_snapshot(next);
        assert!(!view.odometer.is_active(ODOM_TEMP, std::time::Instant::now()));
    }

    #[test]
    fn empty_adapter_card_omitted_and_usb_slider_syncs_without_adapter_presets() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Battery,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = BatteryWindowView::new(BatterySnapshot {
            has_battery: true,
            usb_charging_cutoff_percent: 20,
            can_change_usb_charging: false,
            adapter_limit_presets_watts: Vec::new(),
            ..Default::default()
        });
        let (_, l) = view.compute_layout(&ctx, 1200.0);
        assert!(l.adapter_card.is_none());
        assert_eq!(view.usb_slider.draft_value, 20.0);
        assert!(view.usb_slider.state.disabled);

        view.set_snapshot(BatterySnapshot {
            has_battery: true,
            usb_charging_cutoff_percent: 30,
            can_change_usb_charging: true,
            adapter_limit_presets_watts: Vec::new(),
            ..Default::default()
        });
        assert_eq!(view.usb_slider.draft_value, 30.0);
        assert!(!view.usb_slider.state.disabled);
    }

    #[test]
    fn four_cell_voltage_row_and_label_fit_without_truncation() {
        use preysense_ui::renderer::{DashboardRenderer, RendererBackendMode};
        let mut renderer = DashboardRenderer::new(RendererBackendMode::Software);
        let cache = renderer.text_cache_mut().expect("dwrite cache");
        let inner_w = 450.0_f32 - 28.0 - SpacingTokens::CARD_PADDING * 2.0;
        let lbl_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Normal,
            "en-US",
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        let val_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::SemiBold,
            "en-US",
        )
        .with_tabular(true)
        .with_align(TextAlign::Trailing, VerticalAlign::Center);
        let lbl_m = cache
            .measure_text("Cell Voltage Difference", &lbl_fmt, 400.0, 22.0, None)
            .expect("measure label");
        let val_m = cache
            .measure_text(
                "4.206 V · 4.208 V · 4.207 V · 4.208 V",
                &val_fmt,
                400.0,
                22.0,
                None,
            )
            .expect("measure cell voltages");
        assert!(
            lbl_m.width <= inner_w * 0.40,
            "label {:.1} DIP exceeds {:.1} DIP column",
            lbl_m.width,
            inner_w * 0.40
        );
        assert!(
            val_m.width <= inner_w * 0.60,
            "cell voltages {:.1} DIP exceeds {:.1} DIP column",
            val_m.width,
            inner_w * 0.60
        );
    }

    #[test]
    fn power_and_adapter_card_controls_and_usb_pd_disable() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Battery,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = BatteryWindowView::new(BatterySnapshot {
            has_battery: true,
            power_source: PowerSourceKind::Ac,
            usb_c_pd_active: false,
            charge_limit_enabled: false,
            charge_limit_capability: RuntimeCapabilityState::Available,
            usb_charging_cutoff_percent: 0,
            can_change_usb_charging: true,
            adapter_limit_presets_watts: vec![180, 230, 330],
            adapter_limit_active_watts: Some(230),
            can_change_adapter_limit: true,
            available_battery_modes: vec![
                PowerMode::Eco,
                PowerMode::Quiet,
                PowerMode::Balanced,
                PowerMode::Performance,
                PowerMode::Turbo,
            ],
            battery_default_mode: PowerMode::Eco,
            ..Default::default()
        });
        let frame = view.build_frame(&ctx, 1200.0);
        let charge_sw = frame.find_control(CHARGE_LIMIT_SW_ID).unwrap().rect;
        let usb_slider = frame.find_control(USB_SLIDER_ID).unwrap();
        assert!(usb_slider.is_enabled);
        let mode_combo = frame.find_control(BATTERY_MODE_COMBO_ID).unwrap().rect;
        let adapter_slider = frame.find_control(ADAPTER_SLIDER_ID).unwrap();
        assert!(adapter_slider.is_enabled);
        assert_eq!(adapter_slider.value.as_deref(), Some("230 W"));

        // Toggling Charge Limit emits SetBatteryChargeLimit(true).
        let pt = DipPoint::new(charge_sw.center_x(), charge_sw.center_y());
        let _ = view.handle_pointer_down(pt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(pt, MouseButton::Left, &ctx),
            vec![ViewAction::SetBatteryChargeLimit(true)]
        );

        // Opening the On-Battery Performance Mode dropdown excludes AC-only modes.
        let cpt = DipPoint::new(mode_combo.center_x(), mode_combo.center_y());
        let _ = view.handle_pointer_down(cpt, MouseButton::Left, &ctx);
        let _ = view.handle_pointer_up(cpt, MouseButton::Left, &ctx);
        let open_frame = view.build_frame(&ctx, 1200.0);
        let items: Vec<_> = open_frame
            .controls
            .iter()
            .filter(|c| {
                c.automation_id.starts_with(BATTERY_MODE_COMBO_ID)
                    && c.automation_id != BATTERY_MODE_COMBO_ID
            })
            .collect();
        assert_eq!(items.len(), 3);
        let quiet_pt = DipPoint::new(items[1].rect.center_x(), items[1].rect.center_y());
        assert_eq!(
            view.handle_pointer_down(quiet_pt, MouseButton::Left, &ctx),
            vec![ViewAction::SetBatteryDefaultMode(PowerMode::Quiet)]
        );
        let _ = view.handle_pointer_up(quiet_pt, MouseButton::Left, &ctx);

        // Dragging USB Power-Off Charging slider to right end emits SetUsbChargingCutoff(30).
        let usb_r = usb_slider.rect;
        let usb_start = DipPoint::new(usb_r.x + 12.0, usb_r.center_y());
        let usb_end = DipPoint::new(usb_r.right() - 8.0, usb_r.center_y());
        let _ = view.handle_pointer_down(usb_start, MouseButton::Left, &ctx);
        let _ = view.handle_pointer_move(usb_end, &ctx);
        assert_eq!(
            view.handle_pointer_up(usb_end, MouseButton::Left, &ctx),
            vec![ViewAction::SetUsbChargingCutoff(30)]
        );

        // While USB-C PD is active, AC Adapter Power Limit remains visible and editable
        // and Active Power Source shows negotiated PD wattage.
        view.snapshot.usb_c_pd_active = true;
        view.snapshot.usb_c_pd_watts = Some(100);
        let pd_frame = view.build_frame(&ctx, 1200.0);
        let pd_adapter = pd_frame.find_control(ADAPTER_SLIDER_ID).unwrap();
        assert!(pd_adapter.is_enabled);
        assert_eq!(
            pd_frame
                .find_control("Battery.ActivePowerSource")
                .unwrap()
                .value
                .as_deref(),
            Some("USB-C (100 W)")
        );
    }

    #[test]
    fn cancelled_slider_drags_restore_the_latest_snapshot_without_committing() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Battery,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = BatteryWindowView::new(BatterySnapshot {
            has_battery: true,
            power_source: PowerSourceKind::Ac,
            usb_charging_cutoff_percent: 10,
            can_change_usb_charging: true,
            adapter_limit_presets_watts: vec![180, 230, 330],
            adapter_limit_active_watts: Some(230),
            can_change_adapter_limit: true,
            ..Default::default()
        });
        let (_, layout) = view.compute_layout(&ctx, ctx.max_work_height_dip);
        let usb_end = DipPoint::new(
            layout.usb_track_rect.right() - 1.0,
            layout.usb_track_rect.center_y(),
        );
        assert!(
            view.handle_pointer_down(usb_end, MouseButton::Left, &ctx)
                .is_empty()
        );
        assert_eq!(view.usb_slider.draft_value, 30.0);
        assert_eq!(view.snapshot.usb_charging_cutoff_percent, 10);
        view.cancel_pointer();
        assert_eq!(view.usb_slider.draft_value, 10.0);
        assert!(
            view.handle_pointer_up(usb_end, MouseButton::Left, &ctx)
                .is_empty()
        );

        let adapter_end = DipPoint::new(
            layout.adapter_track_rect.right() - 1.0,
            layout.adapter_track_rect.center_y(),
        );
        assert!(
            view.handle_pointer_down(adapter_end, MouseButton::Left, &ctx)
                .is_empty()
        );
        assert_eq!(view.active_adapter_label(), "330 W");
        let mut refreshed = view.snapshot.clone();
        refreshed.adapter_limit_active_watts = Some(180);
        view.set_snapshot(refreshed);
        assert_eq!(view.active_adapter_label(), "330 W");
        view.cancel_pointer();
        assert_eq!(view.active_adapter_label(), "180 W");
        assert!(
            view.handle_pointer_up(adapter_end, MouseButton::Left, &ctx)
                .is_empty()
        );
    }

    #[test]
    #[ignore = "On-demand visual capture of Battery window into .artifacts/dev/battery-audit"]
    fn capture_battery_window_audit_bitmaps() {
        use crate::views::common::NativeViewWindow;
        use preysense_platform::windows::Win32::Foundation::{LPARAM, RECT, WPARAM};
        use preysense_platform::windows::Win32::Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
        };
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
            GetClientRect, SendMessageW, WM_PRINTCLIENT,
        };
        use preysense_ui::window::BackdropMode;

        let out_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.artifacts/dev/battery-audit");
        std::fs::create_dir_all(&out_dir).expect("audit dir");
        let label = std::env::var("BATTERY_AUDIT_LABEL").unwrap_or_else(|_| "capture".to_string());
        let expand_hw = std::env::var("BATTERY_AUDIT_EXPAND_HW").is_ok_and(|v| v == "1");
        let open_dd = std::env::var("BATTERY_AUDIT_OPEN_DROPDOWN").is_ok_and(|v| v == "1");
        let charging = std::env::var("BATTERY_AUDIT_CHARGING").is_ok_and(|v| v == "1");
        let theme = ThemeTokens::resolve_with_backdrop(
            preysense_contracts::ApplicationTheme::Graphite,
            None,
            None,
            false,
            BackdropMode::Solid,
        );
        let mut ctx = ViewContext::new(WindowSurfaceId::Battery, theme, Locale::EnUs);
        ctx.reduced_motion = true;
        ctx.max_work_height_dip = 1100.0;
        let mut view = BatteryWindowView::new(BatterySnapshot {
            has_battery: true,
            charge_percent: Some(80),
            signed_power_watts: Some(if charging { 58.0 } else { 0.0 }),
            power_source: PowerSourceKind::Ac,
            usb_c_pd_active: false,
            usb_c_pd_watts: None,
            is_charging: Some(charging),
            is_discharging: Some(false),
            design_mwh: Some(76_320),
            full_charge_mwh: Some(74_440),
            remaining_mwh: Some(59_200),
            cycle_count: Some(78),
            voltage_mv: Some(16_764),
            current_ma: Some(0),
            temperature_c: Some(26.0),
            temperature_unit: TemperatureUnit::Celsius,
            manufacturer: Some("SIMPLO".to_string()),
            model: Some("AP24A7Q".to_string()),
            chemistry: Some("Li-ion".to_string()),
            cell_voltages_mv: vec![4241, 4243, 4243, 4245],
            charge_limit_enabled: true,
            charge_limit_capability: RuntimeCapabilityState::Available,
            usb_charging_cutoff_percent: 0,
            can_change_usb_charging: true,
            adapter_limit_presets_watts: vec![180, 230, 330],
            adapter_limit_active_watts: Some(230),
            can_change_adapter_limit: true,
            available_battery_modes: vec![
                PowerMode::Eco,
                PowerMode::Quiet,
                PowerMode::Balanced,
                PowerMode::Performance,
                PowerMode::Turbo,
            ],
            battery_default_mode: PowerMode::Eco,
            function_list_flags: BATTERY_CALIBRATION_FUNCTION_BIT,
            calibration_capability: RuntimeCapabilityState::Available,
            calibration_active: false,
            last_calibrated_text: None,
            ..Default::default()
        });
        view.set_motion_allowed(false);
        if expand_hw {
            view.hw_info_section.expanded = true;
        }
        if open_dd {
            view.battery_mode_dropdown.popup_open = true;
        }
        let mut win = NativeViewWindow::new(view, ctx);
        assert!(win.show());
        let hwnd = win.hwnd().expect("battery hwnd");
        let mut cr = RECT::default();
        // SAFETY: Valid owned HWND and stack RECT.
        unsafe {
            let _ = GetClientRect(hwnd, &mut cr);
        }
        let w = (cr.right - cr.left).max(1);
        let h = (cr.bottom - cr.top).max(1);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = core::ptr::null_mut();
        // SAFETY: Creates 32-bpp BGRA DIB, renders via WM_PRINTCLIENT, writes BMP, cleans up.
        unsafe {
            let hdc = CreateCompatibleDC(None);
            let hbmp =
                CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let old = SelectObject(hdc, hbmp.into());
            let _ = SendMessageW(
                hwnd,
                WM_PRINTCLIENT,
                Some(WPARAM(hdc.0 as usize)),
                Some(LPARAM(4)),
            );
            let pixel_bytes = (w * h * 4) as usize;
            let pixels = core::slice::from_raw_parts(bits as *const u8, pixel_bytes);
            let file_size = (54 + pixel_bytes) as u32;
            let mut bmp = Vec::with_capacity(file_size as usize);
            bmp.extend_from_slice(b"BM");
            bmp.extend_from_slice(&file_size.to_le_bytes());
            bmp.extend_from_slice(&0u32.to_le_bytes());
            bmp.extend_from_slice(&54u32.to_le_bytes());
            bmp.extend_from_slice(&40u32.to_le_bytes());
            bmp.extend_from_slice(&w.to_le_bytes());
            bmp.extend_from_slice(&h.to_le_bytes());
            bmp.extend_from_slice(&1u16.to_le_bytes());
            bmp.extend_from_slice(&32u16.to_le_bytes());
            bmp.extend_from_slice(&0u32.to_le_bytes());
            bmp.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
            bmp.extend_from_slice(&[0u8; 16]);
            bmp.extend_from_slice(pixels);
            std::fs::write(out_dir.join(format!("{label}.bmp")), &bmp).expect("write bmp");
            let _ = SelectObject(hdc, old);
            let _ = DeleteObject(hbmp.into());
            let _ = DeleteDC(hdc);
        }
        win.close();
    }
}
