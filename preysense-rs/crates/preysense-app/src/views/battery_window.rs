//! `Battery.Window` native view (`Width=450`, `SizeToContent="Height"`, `ShowInTaskbar=true`)
//! matching `BatteryWindow.xaml` and Worker E2 requirements:
//! - Preloaded off-UI snapshot state (single-pass height, zero layout jump).
//! - Shared read-only `BatteryMeter`.
//! - Health / design / full-charge capacity / cycle / wear / chemistry / signed power (`0.0 W` / `—`).
//! - No editable charge-limit controls inside `BatteryWindow` (per `DESIGN.md` and `BatteryWindow.xaml`).
//! - Battery Calibration gated strictly by `uFunctionList & 0x02` + AC power +
//!   `RuntimeCapabilityState::Available` (never mutates `charge_limit_enabled`).

use preysense_contracts::{PowerSourceKind, RuntimeCapabilityState, TemperatureUnit};
use preysense_i18n::{EM_DASH, StringKey};
use preysense_ui::controls::{
    BatteryMeterState, Button, ButtonVariant, InteractionState, OdometerState, ScrollViewState,
};
use preysense_ui::motion::MotionEngine;
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::window::MouseButton;

use crate::automation_ids::battery as ids;
use crate::battery_view_state::{BATTERY_CALIBRATION_FUNCTION_BIT, CalibrationActionState};
use crate::formatting::{format_signed_watts, format_temperature};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, draw_scrollbar_if_needed,
    draw_section_header, draw_title_bar, draw_wrapped_text, estimate_wrapped_lines,
    title_bar_close_record, vk,
};

#[derive(Debug, Clone)]
pub struct BatterySnapshot {
    pub has_battery: bool,
    pub charge_percent: Option<u8>,
    pub signed_power_watts: Option<f64>,
    pub power_source: PowerSourceKind,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingCalibrationConfirm {
    Start,
    Stop,
}

#[derive(Debug)]
struct BatteryLayout {
    scroll_viewport: DipRect,
    content_height: f32,
    health_card: Option<DipRect>,
    health_meter_rect: DipRect,
    live_card: DipRect,
    live_meter_rect: Option<DipRect>,
    info_card: Option<DipRect>,
    maint_card: DipRect,
    cal_header: DipRect,
    cal_badge_rect: DipRect,
    cal_confirm_text_rect: Option<DipRect>,
    cal_confirm_cancel_rect: Option<DipRect>,
    cal_confirm_accept_rect: Option<DipRect>,
    cal_btn_rect: Option<DipRect>,
}

#[derive(Debug)]
pub struct BatteryWindowView {
    pub snapshot: BatterySnapshot,
    pending_cal_confirm: Option<PendingCalibrationConfirm>,
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
    odometer: OdometerState,
    motion: MotionEngine,
    health_meter: BatteryMeterState,
    live_meter: BatteryMeterState,
    last_locale: preysense_i18n::Locale,
}

impl Default for BatteryWindowView {
    fn default() -> Self {
        Self::new(BatterySnapshot::default())
    }
}

impl BatteryWindowView {
    pub fn new(snapshot: BatterySnapshot) -> Self {
        Self {
            snapshot,
            pending_cal_confirm: None,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
            odometer: OdometerState::new(preysense_ui::motion::client_area_animations_enabled()),
            motion: MotionEngine::default(),
            health_meter: BatteryMeterState::new(0x1201),
            live_meter: BatteryMeterState::new(0x1202),
            last_locale: preysense_i18n::Locale::EnUs,
        }
    }

    pub fn set_locale(&mut self, locale: preysense_i18n::Locale) {
        if self.last_locale != locale {
            self.last_locale = locale;
            self.odometer.clear();
        }
    }

    pub fn apply_preloaded_snapshot(&mut self, snapshot: BatterySnapshot) {
        self.snapshot = snapshot;
        self.odometer.clear();
        self.health_meter.clear(&mut self.motion);
        self.live_meter.clear(&mut self.motion);
        self.reconcile_pending_confirm();
    }

    /// Updates live telemetry while animating changed numeric values via the odometer reel.
    pub fn set_snapshot(&mut self, snapshot: BatterySnapshot) {
        let prev_locale = self.last_locale;
        self.snapshot = snapshot;
        self.reconcile_pending_confirm();
        let now = std::time::Instant::now();
        let ctx_tmp = ViewContext::new(
            WindowSurfaceId::Battery,
            preysense_ui::theme::ThemeTokens::default(),
            prev_locale,
        );
        if let Some(hp) = self.snapshot.health_percent() {
            self.odometer.update(1, &format!("{hp:.1}%"), Some(hp), now);
        } else {
            self.odometer.update(1, EM_DASH, None, now);
        }
        for (i, (_, val)) in self.live_rows(&ctx_tmp).into_iter().enumerate() {
            self.odometer.update(100 + i as u64, &val, None, now);
        }
        self.health_meter.sync_percent(
            &mut self.motion,
            self.snapshot.health_percent().map(|p| p as f32),
            now,
        );
        self.live_meter.sync_percent(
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
        self.reconcile_pending_confirm();
    }

    fn reconcile_pending_confirm(&mut self) {
        match (
            self.pending_cal_confirm,
            self.snapshot.calibration_action_state(),
        ) {
            (Some(PendingCalibrationConfirm::Start), CalibrationActionState::StartEnabled)
            | (Some(PendingCalibrationConfirm::Stop), CalibrationActionState::CancelActive) => {}
            _ => {
                self.pending_cal_confirm = None;
            }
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

    fn health_rows(&self, ctx: &ViewContext) -> Vec<(String, String)> {
        let mut rows = Vec::new();
        if let Some(hp) = self.snapshot.health_percent() {
            rows.push((
                ctx.tr(StringKey::Battery_Wear).to_string(),
                format!("{:.1}%", (100.0 - hp).max(0.0)),
            ));
        }
        if let Some(d) = self.snapshot.design_mwh {
            rows.push((
                ctx.tr(StringKey::Battery_Design_Capacity).to_string(),
                format!("{:.2} Wh", d as f64 / 1000.0),
            ));
        }
        if let Some(f) = self.snapshot.full_charge_mwh {
            rows.push((
                ctx.tr(StringKey::Battery_Full_Charge_Capacity).to_string(),
                format!("{:.2} Wh", f as f64 / 1000.0),
            ));
        }
        if let Some(c) = self.snapshot.cycle_count {
            rows.push((
                ctx.tr(StringKey::Diag_Label_CycleCount).to_string(),
                c.to_string(),
            ));
        }
        rows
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

    fn live_rows(&self, ctx: &ViewContext) -> Vec<(String, String)> {
        let has_battery = self.snapshot.has_battery
            || self.snapshot.charge_percent.is_some()
            || self.snapshot.remaining_mwh.is_some()
            || self.snapshot.full_charge_mwh.is_some()
            || self.snapshot.voltage_mv.is_some();
        let mut rows = vec![(
            ctx.tr(StringKey::Battery_Charge).to_string(),
            self.snapshot
                .charge_percent
                .map(|p| format!("{}%", p.min(100)))
                .unwrap_or_else(|| EM_DASH.to_string()),
        )];
        if let Some(rem) = self.snapshot.remaining_mwh {
            rows.push((
                ctx.tr(StringKey::Battery_Remaining_Energy).to_string(),
                format!("{:.2} Wh", rem as f64 / 1000.0),
            ));
        }
        if let Some(state_key) = self.state_key() {
            rows.push((
                ctx.tr(StringKey::Battery_State).to_string(),
                ctx.tr(state_key).to_string(),
            ));
        }
        rows.push((
            ctx.tr(StringKey::Battery_Power).to_string(),
            format_signed_watts(ctx.locale, self.snapshot.signed_power_watts),
        ));
        if let Some(mv) = self.snapshot.voltage_mv {
            rows.push((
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
            rows.push((
                ctx.tr(StringKey::Battery_Current).to_string(),
                format!("{amps:.2} A"),
            ));
        }
        if let Some(t) = self.snapshot.temperature_c {
            rows.push((
                ctx.tr(StringKey::Diag_Label_BatteryTemp).to_string(),
                format_temperature(Some(t), self.snapshot.temperature_unit, false),
            ));
        }
        let show_runtime = self.snapshot.power_source == PowerSourceKind::Battery
            || self.snapshot.is_discharging == Some(true)
            || self.snapshot.signed_power_watts.is_some_and(|w| w < -0.5);
        if let Some(sec) = self.snapshot.runtime_seconds
            && sec > 0
            && show_runtime
        {
            rows.push((
                ctx.tr(StringKey::Battery_Runtime).to_string(),
                format!("{}:{:02}", sec / 3600, (sec / 60) % 60),
            ));
        }
        if has_battery {
            let pct = if self.snapshot.charge_limit_enabled {
                "80%"
            } else {
                "100%"
            };
            rows.push((
                ctx.tr(StringKey::Battery_Charge_Limit).to_string(),
                pct.to_string(),
            ));
        }
        rows
    }

    fn info_rows(&self, ctx: &ViewContext) -> Vec<(String, String)> {
        let mut rows = Vec::new();
        if let Some(m) = self
            .snapshot
            .manufacturer
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            rows.push((
                ctx.tr(StringKey::Battery_Manufacturer).to_string(),
                m.to_string(),
            ));
        }
        if let Some(m) = self.snapshot.model.as_deref().filter(|s| !s.is_empty()) {
            rows.push((ctx.tr(StringKey::Battery_Model).to_string(), m.to_string()));
        }
        if let Some(c) = self.snapshot.chemistry.as_deref().filter(|s| !s.is_empty()) {
            rows.push((
                ctx.tr(StringKey::Battery_Chemistry).to_string(),
                c.to_string(),
            ));
        }
        if !self.snapshot.cell_voltages_mv.is_empty() {
            let joined = self
                .snapshot
                .cell_voltages_mv
                .iter()
                .map(|mv| format!("{:.3} V", *mv as f64 / 1000.0))
                .collect::<Vec<_>>()
                .join(" · ");
            rows.push((
                ctx.tr(StringKey::Diag_Label_CellVoltages).to_string(),
                joined,
            ));
            if self.snapshot.cell_voltages_mv.len() > 1 {
                let min = *self.snapshot.cell_voltages_mv.iter().min().unwrap();
                let max = *self.snapshot.cell_voltages_mv.iter().max().unwrap();
                rows.push((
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
        let card_w = win_w - pad_x * 2.0;
        let cp = SpacingTokens::CARD_PADDING;
        let inner_w = card_w - cp * 2.0;
        let row_h = 22.0_f32;
        let gap = SpacingTokens::MAIN_SECTION_MARGIN;

        let health_count = self.health_rows(ctx).len();
        let live_count = self.live_rows(ctx).len();
        let info_count = self.info_rows(ctx).len();

        let health_h = if health_count > 0 || self.snapshot.health_percent().is_some() {
            cp * 2.0 + 22.0 + 16.0 + health_count as f32 * row_h
        } else {
            0.0
        };
        let show_live_meter = health_h == 0.0 && self.snapshot.charge_percent.is_some();
        let live_h =
            cp * 2.0 + 22.0 + if show_live_meter { 16.0 } else { 0.0 } + live_count as f32 * row_h;
        let info_h = if info_count > 0 {
            cp * 2.0 + 22.0 + info_count as f32 * row_h
        } else {
            0.0
        };
        let cal_state = self.snapshot.calibration_action_state();
        let active_confirm = match (self.pending_cal_confirm, cal_state) {
            (Some(PendingCalibrationConfirm::Start), CalibrationActionState::StartEnabled) => {
                Some(PendingCalibrationConfirm::Start)
            }
            (Some(PendingCalibrationConfirm::Stop), CalibrationActionState::CancelActive) => {
                Some(PendingCalibrationConfirm::Stop)
            }
            _ => None,
        };
        let confirm_text_h = if let Some(kind) = active_confirm {
            let msg = match kind {
                PendingCalibrationConfirm::Start => ctx.tr(StringKey::Battery_Calibration_Confirm),
                PendingCalibrationConfirm::Stop => {
                    ctx.tr(StringKey::Battery_Calibration_ConfirmStop)
                }
            };
            (estimate_wrapped_lines(msg, inner_w, 6.2) as f32 * 16.0).max(32.0)
        } else {
            0.0
        };
        let has_cal_btn = cal_state != CalibrationActionState::Hidden;
        let maint_h = cp * 2.0
            + 24.0
            + if active_confirm.is_some() {
                8.0 + confirm_text_h + 10.0 + SpacingTokens::STANDARD_ACTION_HEIGHT
            } else if has_cal_btn {
                10.0 + SpacingTokens::STANDARD_ACTION_HEIGHT
            } else {
                0.0
            };

        let mut content_height = 8.0_f32;
        if health_h > 0.0 {
            content_height += health_h + gap;
        }
        content_height += live_h + gap;
        if info_h > 0.0 {
            content_height += info_h + gap;
        }
        content_height += maint_h + 12.0;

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
        let (health_card, health_meter_rect) = if health_h > 0.0 {
            let hc = DipRect::new(pad_x, y, card_w, health_h);
            let hm = DipRect::new(hc.x + cp, hc.y + cp + 26.0, inner_w, 5.0);
            y += health_h + gap;
            (Some(hc), hm)
        } else {
            (None, DipRect::ZERO)
        };
        let live_card = DipRect::new(pad_x, y, card_w, live_h);
        let live_meter_rect = show_live_meter
            .then(|| DipRect::new(live_card.x + cp, live_card.y + cp + 26.0, inner_w, 5.0));
        y += live_h + gap;
        let info_card = if info_h > 0.0 {
            let ic = DipRect::new(pad_x, y, card_w, info_h);
            y += info_h + gap;
            Some(ic)
        } else {
            None
        };

        let maint_card = DipRect::new(pad_x, y, card_w, maint_h);
        let cal_header = DipRect::new(maint_card.x + cp, maint_card.y + cp, inner_w, 22.0);
        let cal_badge_rect = DipRect::new(cal_header.right() - 140.0, cal_header.y, 140.0, 22.0);
        let (cal_confirm_text_rect, cal_confirm_cancel_rect, cal_confirm_accept_rect, cal_btn_rect) =
            if active_confirm.is_some() {
                let text_r = DipRect::new(
                    maint_card.x + cp,
                    cal_header.bottom() + 8.0,
                    inner_w,
                    confirm_text_h,
                );
                let btn_y = text_r.bottom() + 10.0;
                let half_w = ((inner_w - 8.0) * 0.5).max(0.0);
                let cancel_r = DipRect::new(
                    maint_card.x + cp,
                    btn_y,
                    half_w,
                    SpacingTokens::STANDARD_ACTION_HEIGHT,
                );
                let accept_r = DipRect::new(
                    cancel_r.right() + 8.0,
                    btn_y,
                    half_w,
                    SpacingTokens::STANDARD_ACTION_HEIGHT,
                );
                (Some(text_r), Some(cancel_r), Some(accept_r), None)
            } else {
                let btn = has_cal_btn.then(|| {
                    DipRect::new(
                        maint_card.x + cp,
                        cal_header.bottom() + 10.0,
                        inner_w,
                        SpacingTokens::STANDARD_ACTION_HEIGHT,
                    )
                });
                (None, None, None, btn)
            };

        (
            win_size,
            BatteryLayout {
                scroll_viewport,
                content_height,
                health_card,
                health_meter_rect,
                live_card,
                live_meter_rect,
                info_card,
                maint_card,
                cal_header,
                cal_badge_rect,
                cal_confirm_text_rect,
                cal_confirm_cancel_rect,
                cal_confirm_accept_rect,
                cal_btn_rect,
            },
        )
    }

    fn draw_kv_rows(
        canvas: &mut Canvas<'_>,
        start_x: f32,
        start_y: f32,
        width: f32,
        rows: &[(String, String)],
        ctx: &ViewContext,
        odometer: Option<(&OdometerState, u64, std::time::Instant)>,
    ) -> Result<(), RenderError> {
        let lbl_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Normal,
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
        .with_align(TextAlign::Trailing, VerticalAlign::Center)
        .with_ellipsis(true);
        for (i, (label, val)) in rows.iter().enumerate() {
            let y = start_y + i as f32 * 22.0;
            canvas.draw_text(
                label,
                DipRect::new(start_x, y, width * 0.40, 22.0),
                &lbl_fmt,
                ctx.theme.text_secondary,
                None,
            )?;
            let val_rect = DipRect::new(start_x + width * 0.40, y, width * 0.60, 22.0);
            if let Some((odom, base_slot, now)) = odometer {
                odom.draw_text(
                    canvas,
                    val_rect,
                    val,
                    &val_fmt,
                    ctx.theme.text_primary,
                    base_slot + i as u64,
                    now,
                )?;
            } else {
                canvas.draw_text(val, val_rect, &val_fmt, ctx.theme.text_primary, None)?;
            }
        }
        Ok(())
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

        let mut id = 10u64;
        frame
            .controls
            .push(title_bar_close_record(id, frame.title_bar_rect, ctx));
        id += 1;

        if let Some(hp) = self.snapshot.health_percent() {
            frame.controls.push(ControlRecord::progress(
                id,
                "Battery.HealthBar",
                ctx.tr(StringKey::Diag_Label_BatteryHealth),
                l.health_meter_rect,
                hp,
                100.0,
            ));
            id += 1;
        }

        let cp = SpacingTokens::CARD_PADDING;
        let inner_w = (l.live_card.width - cp * 2.0).max(0.0);
        let live_rows = self.live_rows(ctx);
        let live_rows_y_off = if l.live_meter_rect.is_some() {
            38.0
        } else {
            22.0
        };
        let power_label = ctx.tr(StringKey::Battery_Power);
        let power_row_idx = live_rows
            .iter()
            .position(|(label, _)| label == power_label)
            .unwrap_or(0);
        let power_value_rect = DipRect::new(
            l.live_card.x + cp + inner_w * 0.40,
            l.live_card.y + cp + live_rows_y_off + power_row_idx as f32 * 22.0,
            inner_w * 0.60,
            22.0,
        );
        frame.controls.push(ControlRecord::text(
            id,
            "Battery.PowerValue",
            power_label,
            power_value_rect,
            Some(format_signed_watts(
                ctx.locale,
                self.snapshot.signed_power_watts,
            )),
        ));
        id += 1;

        if let Some(hc) = l.health_card {
            for (i, (label, val)) in self.health_rows(ctx).into_iter().enumerate() {
                frame.controls.push(ControlRecord::text(
                    id,
                    format!("Battery.HealthRow.{i}"),
                    label,
                    DipRect::new(
                        hc.x + cp,
                        hc.y + cp + 38.0 + i as f32 * 22.0,
                        (hc.width - cp * 2.0).max(0.0),
                        22.0,
                    ),
                    Some(val),
                ));
                id += 1;
            }
        }
        if let Some(lm) = l.live_meter_rect
            && let Some(pct) = self.snapshot.charge_percent
        {
            frame.controls.push(ControlRecord::progress(
                id,
                "Battery.ChargeBar",
                ctx.tr(StringKey::Battery_Charge),
                lm,
                pct as f64,
                100.0,
            ));
            id += 1;
        }
        for (i, (label, val)) in live_rows.into_iter().enumerate() {
            frame.controls.push(ControlRecord::text(
                id,
                format!("Battery.LiveRow.{i}"),
                label,
                DipRect::new(
                    l.live_card.x + cp,
                    l.live_card.y + cp + live_rows_y_off + i as f32 * 22.0,
                    inner_w,
                    22.0,
                ),
                Some(val),
            ));
            id += 1;
        }
        if let Some(ic) = l.info_card {
            for (i, (label, val)) in self.info_rows(ctx).into_iter().enumerate() {
                frame.controls.push(ControlRecord::text(
                    id,
                    format!("Battery.InfoRow.{i}"),
                    label,
                    DipRect::new(
                        ic.x + cp,
                        ic.y + cp + 22.0 + i as f32 * 22.0,
                        (ic.width - cp * 2.0).max(0.0),
                        22.0,
                    ),
                    Some(val),
                ));
                id += 1;
            }
        }

        let last_cal = if self.snapshot.calibration_active {
            ctx.tr(StringKey::Battery_Calibration_Badge_InProgress)
        } else {
            self.snapshot
                .last_calibrated_text
                .as_deref()
                .unwrap_or_else(|| ctx.tr(StringKey::Battery_Calibration_Never))
        };
        frame.controls.push(ControlRecord::text(
            id,
            ids::LAST_CALIBRATED,
            ctx.tr(StringKey::Battery_Calibration_LastCalibrated),
            l.cal_header,
            Some(last_cal.to_string()),
        ));
        id += 1;

        if let (Some(cancel_r), Some(accept_r), Some(kind)) = (
            l.cal_confirm_cancel_rect,
            l.cal_confirm_accept_rect,
            self.pending_cal_confirm,
        ) {
            frame.controls.push(ControlRecord::button(
                id,
                "Battery.CalibrationConfirmCancel",
                ctx.tr(StringKey::Cancel),
                cancel_r,
                true,
            ));
            id += 1;
            let accept_label = match kind {
                PendingCalibrationConfirm::Start => ctx.tr(StringKey::Battery_Calibration_Start),
                PendingCalibrationConfirm::Stop => ctx.tr(StringKey::Battery_Calibration_Stop),
            };
            frame.controls.push(ControlRecord::button(
                id,
                "Battery.CalibrationConfirmAccept",
                accept_label,
                accept_r,
                true,
            ));
        } else if let Some(btn_r) = l.cal_btn_rect {
            match self.snapshot.calibration_action_state() {
                CalibrationActionState::StartEnabled => {
                    frame.controls.push(ControlRecord::button(
                        id,
                        ids::START_CALIBRATION,
                        ctx.tr(StringKey::Battery_Calibration_Start),
                        btn_r,
                        true,
                    ));
                }
                CalibrationActionState::StartDisabledNeedsAc => {
                    frame.controls.push(ControlRecord::button(
                        id,
                        ids::START_CALIBRATION,
                        ctx.tr(StringKey::Battery_Calibration_Start),
                        btn_r,
                        false,
                    ));
                }
                CalibrationActionState::CancelActive => {
                    frame.controls.push(ControlRecord::button(
                        id,
                        ids::STOP_CALIBRATION,
                        ctx.tr(StringKey::Battery_Calibration_Stop),
                        btn_r,
                        true,
                    ));
                }
                CalibrationActionState::Hidden => {}
            }
        }
        frame
    }

    fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        frame: &ViewFrame,
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        let (_, l) = self.compute_layout(ctx, frame.window_size.height);
        let cp = SpacingTokens::CARD_PADDING;
        draw_title_bar(
            canvas,
            frame.title_bar_rect,
            ctx.tr(StringKey::Battery),
            "",
            self.state_for("BtnClose", true),
            ctx,
        )?;

        canvas.push_clip(l.scroll_viewport);

        let odom_now = std::time::Instant::now();
        if let Some(hc) = l.health_card {
            canvas.fill_rounded_rect(hc, RadiiTokens::CARD, ctx.theme.card_bg)?;
            let hp_text = self.snapshot.health_percent().map(|p| format!("{p:.1}%"));
            let hdr_rect = DipRect::new(hc.x + cp, hc.y + cp, hc.width - cp * 2.0, 22.0);
            draw_section_header(
                canvas,
                hdr_rect,
                Some("Lucide.Battery"),
                ctx.tr(StringKey::Diag_Label_BatteryHealth),
                None,
                None,
                ctx,
            )?;
            if let Some(text) = hp_text.as_deref() {
                let pfmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_CONTROL,
                    TextWeight::Medium,
                    ctx.locale.code(),
                )
                .with_tabular(true)
                .with_align(TextAlign::Center, VerticalAlign::Center);
                let pw = (canvas
                    .text_cache_mut()
                    .measure_text(text, &pfmt, hdr_rect.width * 0.65, 24.0, None)?
                    .width
                    + 16.0)
                    .min(hdr_rect.width * 0.68);
                let prect = DipRect::new(hdr_rect.right() - pw, hdr_rect.center_y() - 11.0, pw, 22.0);
                canvas.fill_rounded_rect(prect, RadiiTokens::TELEMETRY_PILL, ctx.theme.elevated_card_bg)?;
                self.odometer.draw_text(
                    canvas,
                    DipRect::new(prect.x + 6.0, prect.y, (prect.width - 12.0).max(0.0), prect.height),
                    text,
                    &pfmt,
                    ctx.theme.text_primary,
                    1,
                    odom_now,
                )?;
            }
            self.health_meter.draw(
                canvas,
                l.health_meter_rect,
                self.snapshot.health_percent().map(|p| p as f32),
                ctx.theme.control_track_fill,
                &ctx.theme,
                &self.motion,
            )?;
            Self::draw_kv_rows(
                canvas,
                hc.x + cp,
                hc.y + cp + 38.0,
                hc.width - cp * 2.0,
                &self.health_rows(ctx),
                ctx,
                None,
            )?;
        }

        // Live card
        canvas.fill_rounded_rect(l.live_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        draw_section_header(
            canvas,
            DipRect::new(
                l.live_card.x + cp,
                l.live_card.y + cp,
                l.live_card.width - cp * 2.0,
                22.0,
            ),
            Some("Lucide.Battery"),
            ctx.tr(StringKey::Battery_Live_Information),
            None,
            None,
            ctx,
        )?;
        let live_rows_y_off = if let Some(lm) = l.live_meter_rect {
            self.live_meter.draw(
                canvas,
                lm,
                self.snapshot.charge_percent.map(|p| p as f32),
                ctx.theme.control_track_fill,
                &ctx.theme,
                &self.motion,
            )?;
            38.0
        } else {
            22.0
        };
        Self::draw_kv_rows(
            canvas,
            l.live_card.x + cp,
            l.live_card.y + cp + live_rows_y_off,
            l.live_card.width - cp * 2.0,
            &self.live_rows(ctx),
            ctx,
            Some((&self.odometer, 100, odom_now)),
        )?;

        if let Some(ic) = l.info_card {
            canvas.fill_rounded_rect(ic, RadiiTokens::CARD, ctx.theme.card_bg)?;
            draw_section_header(
                canvas,
                DipRect::new(ic.x + cp, ic.y + cp, ic.width - cp * 2.0, 22.0),
                None,
                ctx.tr(StringKey::Battery_Information),
                None,
                None,
                ctx,
            )?;
            Self::draw_kv_rows(
                canvas,
                ic.x + cp,
                ic.y + cp + 22.0,
                ic.width - cp * 2.0,
                &self.info_rows(ctx),
                ctx,
                None,
            )?;
        }

        // Battery Calibration card (never includes editable charge-limit controls)
        canvas.fill_rounded_rect(l.maint_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        draw_section_header(
            canvas,
            DipRect::new(
                l.cal_header.x,
                l.cal_header.y,
                (l.cal_header.width - 148.0).max(40.0),
                l.cal_header.height,
            ),
            None,
            ctx.tr(StringKey::Battery_Calibration),
            None,
            None,
            ctx,
        )?;
        let (cal_text, cal_color) = match self.snapshot.calibration_capability {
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
            RuntimeCapabilityState::Available => (
                self.snapshot
                    .last_calibrated_text
                    .as_deref()
                    .unwrap_or_else(|| ctx.tr(StringKey::Battery_Calibration_Never)),
                ctx.theme.text_secondary,
            ),
        };
        let cal_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Trailing, VerticalAlign::Center)
        .with_ellipsis(true);
        canvas.draw_text(cal_text, l.cal_badge_rect, &cal_fmt, cal_color, None)?;
        if let (Some(text_r), Some(cancel_r), Some(accept_r), Some(kind)) = (
            l.cal_confirm_text_rect,
            l.cal_confirm_cancel_rect,
            l.cal_confirm_accept_rect,
            self.pending_cal_confirm,
        ) {
            let msg = match kind {
                PendingCalibrationConfirm::Start => ctx.tr(StringKey::Battery_Calibration_Confirm),
                PendingCalibrationConfirm::Stop => {
                    ctx.tr(StringKey::Battery_Calibration_ConfirmStop)
                }
            };
            draw_wrapped_text(
                canvas,
                text_r,
                msg,
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::Normal,
                ctx.theme.text_secondary,
                ctx,
            )?;
            let mut cancel_btn = Button::new(ctx.tr(StringKey::Cancel), ButtonVariant::Standard);
            cancel_btn.automation_id = "Battery.CalibrationConfirmCancel".to_string();
            cancel_btn.state = self.state_for("Battery.CalibrationConfirmCancel", true);
            cancel_btn.draw(canvas, cancel_r, &ctx.theme, ctx.locale.code())?;
            let mut accept_btn = match kind {
                PendingCalibrationConfirm::Start => {
                    Button::primary(ctx.tr(StringKey::Battery_Calibration_Start))
                }
                PendingCalibrationConfirm::Stop => {
                    Button::subtle_danger(ctx.tr(StringKey::Battery_Calibration_Stop))
                }
            };
            accept_btn.automation_id = "Battery.CalibrationConfirmAccept".to_string();
            accept_btn.state = self.state_for("Battery.CalibrationConfirmAccept", true);
            accept_btn.draw(canvas, accept_r, &ctx.theme, ctx.locale.code())?;
        } else if let Some(br) = l.cal_btn_rect {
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

        canvas.pop_clip();
        let mut sc = self.scroll;
        sc.viewport_height = l.scroll_viewport.height;
        sc.content_height = l.content_height;
        draw_scrollbar_if_needed(canvas, l.scroll_viewport, sc, ctx)
    }

    fn cancel_pointer(&mut self) {
        self.hovered_id = None;
        self.pressed_id = None;
    }

    fn on_hidden(&mut self) -> Vec<ViewAction> {
        self.cancel_pointer();
        self.motion.clear_all();
        self.odometer.clear();
        self.health_meter = BatteryMeterState::new(0x1201);
        self.live_meter = BatteryMeterState::new(0x1202);
        Vec::new()
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let next = frame
            .hit_control(pt)
            .filter(|c| c.is_enabled)
            .map(|c| c.automation_id.clone());
        if next != self.hovered_id {
            self.hovered_id = next;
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
        if button == MouseButton::Left {
            let frame = self.build_frame(ctx, ctx.max_work_height_dip);
            self.pressed_id = frame
                .hit_control(pt)
                .filter(|c| c.is_enabled)
                .map(|c| c.automation_id.clone());
        }
        Vec::new()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        let pressed = self.pressed_id.take();
        if button != MouseButton::Left {
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let Some(hit) = frame.hit_control(pt) else {
            return Vec::new();
        };
        if pressed.as_deref() != Some(hit.automation_id.as_str()) || !hit.is_enabled {
            return Vec::new();
        }
        match hit.automation_id.as_str() {
            "BtnClose" => {
                self.pending_cal_confirm = None;
                vec![ViewAction::CloseWindow(WindowSurfaceId::Battery)]
            }
            ids::START_CALIBRATION
                if self.snapshot.calibration_action_state()
                    == CalibrationActionState::StartEnabled =>
            {
                // Require explicit confirmation before writing firmware calibration state.
                self.pending_cal_confirm = Some(PendingCalibrationConfirm::Start);
                Vec::new()
            }
            ids::STOP_CALIBRATION
                if self.snapshot.calibration_action_state()
                    == CalibrationActionState::CancelActive =>
            {
                self.pending_cal_confirm = Some(PendingCalibrationConfirm::Stop);
                Vec::new()
            }
            "Battery.CalibrationConfirmCancel" => {
                self.pending_cal_confirm = None;
                Vec::new()
            }
            "Battery.CalibrationConfirmAccept" => {
                let kind = self.pending_cal_confirm.take();
                match (kind, self.snapshot.calibration_action_state()) {
                    (
                        Some(PendingCalibrationConfirm::Start),
                        CalibrationActionState::StartEnabled,
                    ) => {
                        // Never mutates `charge_limit_enabled`.
                        vec![ViewAction::StartBatteryCalibration]
                    }
                    (
                        Some(PendingCalibrationConfirm::Stop),
                        CalibrationActionState::CancelActive,
                    ) => {
                        // Never mutates `charge_limit_enabled`.
                        vec![ViewAction::StopBatteryCalibration]
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn handle_mouse_wheel(&mut self, pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        frame.scroll_by_wheel(&mut self.scroll, pt, delta_notches)
    }

    fn handle_key_down(&mut self, key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        if key == vk::ESCAPE {
            if self.pending_cal_confirm.take().is_some() {
                Vec::new()
            } else {
                vec![ViewAction::CloseWindow(WindowSurfaceId::Battery)]
            }
        } else {
            Vec::new()
        }
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.odometer.set_animations_allowed(allowed);
        self.motion.set_animations_allowed(allowed);
        if !allowed {
            self.health_meter.clear(&mut self.motion);
            self.live_meter.clear(&mut self.motion);
        }
    }

    fn poll_pending(&mut self, now: std::time::Instant) -> Vec<ViewAction> {
        let _ = self.odometer.tick(now);
        let _ = self.motion.tick(now);
        Vec::new()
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

        // On AC + bit 0x02 + Available enables Start and preserves charge_limit_enabled,
        // and no editable charge-limit switch exists inside BatteryWindow.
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
        // First click opens inline confirmation (never writes hardware unconfirmed).
        let btn = f_ok.find_control(ids::START_CALIBRATION).unwrap().rect;
        let pt = DipPoint::new(btn.center_x(), btn.center_y());
        let _ = v_ok.handle_pointer_down(pt, MouseButton::Left, &ctx);
        assert!(
            v_ok.handle_pointer_up(pt, MouseButton::Left, &ctx)
                .is_empty()
        );

        // Escape cancels confirmation without closing window.
        assert!(v_ok.handle_key_down(vk::ESCAPE, &ctx).is_empty());
        assert!(v_ok.pending_cal_confirm.is_none());

        // Re-open confirmation and accept -> emits StartBatteryCalibration without mutating charge_limit_enabled.
        let _ = v_ok.handle_pointer_down(pt, MouseButton::Left, &ctx);
        let _ = v_ok.handle_pointer_up(pt, MouseButton::Left, &ctx);
        let f_confirm = v_ok.build_frame(&ctx, 900.0);
        let accept = f_confirm
            .find_control("Battery.CalibrationConfirmAccept")
            .expect("confirm accept button")
            .rect;
        let apt = DipPoint::new(accept.center_x(), accept.center_y());
        let _ = v_ok.handle_pointer_down(apt, MouseButton::Left, &ctx);
        assert_eq!(
            v_ok.handle_pointer_up(apt, MouseButton::Left, &ctx),
            vec![ViewAction::StartBatteryCalibration]
        );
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
    fn battery_live_rows_include_state_charge_limit_derived_current_and_unit() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Battery,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let view = BatteryWindowView::new(BatterySnapshot {
            has_battery: true,
            charge_percent: Some(79),
            signed_power_watts: Some(16.83),
            power_source: PowerSourceKind::Ac,
            voltage_mv: Some(16_830),
            current_ma: None,
            temperature_c: Some(30.0),
            temperature_unit: TemperatureUnit::Fahrenheit,
            charge_limit_enabled: true,
            ..Default::default()
        });
        let rows = view.live_rows(&ctx);
        assert!(
            rows.iter()
                .any(|(k, v)| k == ctx.tr(StringKey::Battery_State)
                    && v == ctx.tr(StringKey::Battery_Charging))
        );
        assert!(
            rows.iter()
                .any(|(k, v)| k == ctx.tr(StringKey::Battery_Current) && v == "1.00 A")
        );
        assert!(
            rows.iter()
                .any(|(k, v)| k == ctx.tr(StringKey::Battery_Charge_Limit) && v == "80%")
        );
        assert!(
            rows.iter()
                .any(|(k, v)| k == ctx.tr(StringKey::Diag_Label_BatteryTemp) && v.contains("86"))
        );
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
}
