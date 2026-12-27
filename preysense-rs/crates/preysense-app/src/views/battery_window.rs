//! `Battery.Window` native view (`Width=450`, `SizeToContent="Height"`, `ShowInTaskbar=true`)
//! matching `BatteryWindow.xaml` and Worker E2 requirements:
//! - Preloaded off-UI snapshot state (single-pass height, zero layout jump).
//! - Shared read-only `BatteryMeter`.
//! - Health / design / full-charge capacity / cycle / wear / chemistry / signed power (`0.0 W` / `—`).
//! - Independent 80% Charge Limit switch (never mutated by calibration!).
//! - Battery Calibration gated strictly by `uFunctionList & 0x02` + AC power +
//!   `RuntimeCapabilityState::Available`.

use preysense_contracts::{PowerSourceKind, RuntimeCapabilityState};
use preysense_i18n::{EM_DASH, StringKey};
use preysense_ui::controls::{
    BatteryMeter, Button, InteractionState, RectangularSwitch, ScrollViewState, SettingSwitchRow,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::window::MouseButton;

use crate::automation_ids::battery as ids;
use crate::battery_view_state::{BATTERY_CALIBRATION_FUNCTION_BIT, CalibrationActionState};
use crate::formatting::{format_live_power_watts_localized, format_temperature};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, draw_capability_badge,
    draw_scrollbar_if_needed, draw_section_header, draw_title_bar, title_bar_close_record, vk,
};

#[derive(Debug, Clone)]
pub struct BatterySnapshot {
    pub charge_percent: Option<u8>,
    pub signed_power_watts: Option<f64>,
    pub power_source: PowerSourceKind,
    pub design_mwh: Option<u32>,
    pub full_charge_mwh: Option<u32>,
    pub remaining_mwh: Option<u32>,
    pub cycle_count: Option<u32>,
    pub voltage_mv: Option<u32>,
    pub current_ma: Option<i32>,
    pub temperature_c: Option<f64>,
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
            charge_percent: None,
            signed_power_watts: None,
            power_source: PowerSourceKind::Unknown,
            design_mwh: None,
            full_charge_mwh: None,
            remaining_mwh: None,
            cycle_count: None,
            voltage_mv: None,
            current_ma: None,
            temperature_c: None,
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

#[derive(Debug)]
struct BatteryLayout {
    scroll_viewport: DipRect,
    content_height: f32,
    health_card: Option<DipRect>,
    health_meter_rect: DipRect,
    live_card: DipRect,
    info_card: Option<DipRect>,
    charge_limit_card: DipRect,
    charge_limit_row: DipRect,
    maint_card: DipRect,
    cal_header: DipRect,
    cal_badge_rect: DipRect,
    cal_btn_rect: Option<DipRect>,
}

#[derive(Debug)]
pub struct BatteryWindowView {
    pub snapshot: BatterySnapshot,
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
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
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
        }
    }

    pub fn apply_preloaded_snapshot(&mut self, snapshot: BatterySnapshot) {
        self.snapshot = snapshot;
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: self.hovered_id.as_deref() == Some(id),
            pressed: self.pressed_id.as_deref() == Some(id),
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

    fn live_rows(&self, ctx: &ViewContext) -> Vec<(String, String)> {
        let mut rows = vec![
            (
                ctx.tr(StringKey::Battery_Charge).to_string(),
                self.snapshot
                    .charge_percent
                    .map(|p| format!("{}%", p.min(100)))
                    .unwrap_or_else(|| EM_DASH.to_string()),
            ),
            (
                ctx.tr(StringKey::Battery_Power).to_string(),
                format_live_power_watts_localized(ctx.locale, self.snapshot.signed_power_watts),
            ),
        ];
        if let Some(rem) = self.snapshot.remaining_mwh {
            rows.push((
                ctx.tr(StringKey::Battery_Remaining_Energy).to_string(),
                format!("{:.2} Wh", rem as f64 / 1000.0),
            ));
        }
        if let Some(mv) = self.snapshot.voltage_mv {
            rows.push((
                ctx.tr(StringKey::Battery_Voltage).to_string(),
                format!("{:.3} V", mv as f64 / 1000.0),
            ));
        }
        if let Some(ma) = self.snapshot.current_ma {
            rows.push((
                ctx.tr(StringKey::Battery_Current).to_string(),
                format!("{:.2} A", ma as f64 / 1000.0),
            ));
        }
        if let Some(t) = self.snapshot.temperature_c {
            rows.push((
                ctx.tr(StringKey::Diag_Label_BatteryTemp).to_string(),
                format_temperature(
                    Some(t),
                    preysense_contracts::TemperatureUnit::Celsius,
                    false,
                ),
            ));
        }
        if let Some(sec) = self.snapshot.runtime_seconds
            && sec > 0
            && self.snapshot.power_source == PowerSourceKind::Battery
        {
            rows.push((
                ctx.tr(StringKey::Battery_Runtime).to_string(),
                format!("{}:{:02}", sec / 3600, (sec / 60) % 60),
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
        let live_h = cp * 2.0 + 22.0 + live_count as f32 * row_h;
        let info_h = if info_count > 0 {
            cp * 2.0 + 22.0 + info_count as f32 * row_h
        } else {
            0.0
        };
        let limit_h = cp * 2.0 + 34.0;
        let cal_state = self.snapshot.calibration_action_state();
        let has_cal_btn = cal_state != CalibrationActionState::Hidden;
        let maint_h = cp * 2.0
            + 24.0
            + if has_cal_btn {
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
        content_height += limit_h + gap + maint_h + 12.0;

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
        y += live_h + gap;
        let info_card = if info_h > 0.0 {
            let ic = DipRect::new(pad_x, y, card_w, info_h);
            y += info_h + gap;
            Some(ic)
        } else {
            None
        };
        let charge_limit_card = DipRect::new(pad_x, y, card_w, limit_h);
        let charge_limit_row = DipRect::new(
            charge_limit_card.x + cp,
            charge_limit_card.y + cp,
            inner_w,
            34.0,
        );
        y += limit_h + gap;

        let maint_card = DipRect::new(pad_x, y, card_w, maint_h);
        let cal_header = DipRect::new(maint_card.x + cp, maint_card.y + cp, inner_w, 22.0);
        let cal_badge_rect =
            DipRect::new(cal_header.right() - 108.0, cal_header.y + 1.0, 108.0, 20.0);
        let cal_btn_rect = has_cal_btn.then(|| {
            DipRect::new(
                maint_card.x + cp,
                cal_header.bottom() + 10.0,
                inner_w,
                SpacingTokens::STANDARD_ACTION_HEIGHT,
            )
        });

        (
            win_size,
            BatteryLayout {
                scroll_viewport,
                content_height,
                health_card,
                health_meter_rect,
                live_card,
                info_card,
                charge_limit_card,
                charge_limit_row,
                maint_card,
                cal_header,
                cal_badge_rect,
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
                DipRect::new(start_x, y, width * 0.55, 22.0),
                &lbl_fmt,
                ctx.theme.text_secondary,
                None,
            )?;
            canvas.draw_text(
                val,
                DipRect::new(start_x + width * 0.55, y, width * 0.45, 22.0),
                &val_fmt,
                ctx.theme.text_primary,
                None,
            )?;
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

        frame.controls.push(ControlRecord::text(
            id,
            "Battery.PowerValue",
            ctx.tr(StringKey::Battery_Power),
            l.live_card,
            Some(format_live_power_watts_localized(
                ctx.locale,
                self.snapshot.signed_power_watts,
            )),
        ));
        id += 1;

        frame.controls.push(ControlRecord::toggle(
            id,
            "Battery.ChargeLimitSwitch",
            ctx.tr(StringKey::Battery_Charge_Limit),
            l.charge_limit_row,
            self.snapshot.charge_limit_enabled,
            self.snapshot.charge_limit_capability == RuntimeCapabilityState::Available
                && !self.snapshot.calibration_active,
        ));
        id += 1;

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
        let (_, l) = self.compute_layout(ctx, frame.window_size.height + 100.0);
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

        if let Some(hc) = l.health_card {
            canvas.fill_rounded_rect(hc, RadiiTokens::CARD, ctx.theme.card_bg)?;
            let hp_text = self.snapshot.health_percent().map(|p| format!("{p:.1}%"));
            draw_section_header(
                canvas,
                DipRect::new(hc.x + cp, hc.y + cp, hc.width - cp * 2.0, 22.0),
                Some("Lucide.Battery"),
                ctx.tr(StringKey::Diag_Label_BatteryHealth),
                hp_text.as_deref(),
                None,
                ctx,
            )?;
            BatteryMeter::draw(
                canvas,
                l.health_meter_rect,
                self.snapshot.health_percent().map(|p| p as f32),
                ctx.theme.control_track_fill,
                &ctx.theme,
            )?;
            Self::draw_kv_rows(
                canvas,
                hc.x + cp,
                hc.y + cp + 38.0,
                hc.width - cp * 2.0,
                &self.health_rows(ctx),
                ctx,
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
            Some("Lucide.Zap"),
            ctx.tr(StringKey::Battery_Live_Information),
            None,
            None,
            ctx,
        )?;
        Self::draw_kv_rows(
            canvas,
            l.live_card.x + cp,
            l.live_card.y + cp + 22.0,
            l.live_card.width - cp * 2.0,
            &self.live_rows(ctx),
            ctx,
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
            )?;
        }

        // Charge limit card (independent of Battery Calibration!)
        canvas.fill_rounded_rect(l.charge_limit_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        let limit_enabled = self.snapshot.charge_limit_capability
            == RuntimeCapabilityState::Available
            && !self.snapshot.calibration_active;
        SettingSwitchRow {
            title: ctx.tr(StringKey::Battery_Charge_Limit).to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.snapshot.charge_limit_enabled,
                on_text: Some("80%".to_string()),
                off_text: Some("100%".to_string()),
                state: self.state_for("Battery.ChargeLimitSwitch", limit_enabled),
                automation_id: "Battery.ChargeLimitSwitch".to_string(),
            },
        }
        .draw(canvas, l.charge_limit_row, &ctx.theme, ctx.locale.code())?;

        // Battery Calibration card
        canvas.fill_rounded_rect(l.maint_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        draw_section_header(
            canvas,
            DipRect::new(
                l.cal_header.x,
                l.cal_header.y,
                (l.cal_header.width - 116.0).max(40.0),
                l.cal_header.height,
            ),
            None,
            ctx.tr(StringKey::Battery_Calibration),
            None,
            None,
            ctx,
        )?;
        draw_capability_badge(
            canvas,
            l.cal_badge_rect,
            self.snapshot.calibration_capability,
            ctx,
        )?;
        if let Some(br) = l.cal_btn_rect {
            match self.snapshot.calibration_action_state() {
                CalibrationActionState::StartEnabled => {
                    let mut b = Button::primary(ctx.tr(StringKey::Battery_Calibration_Start));
                    b.state = self.state_for(ids::START_CALIBRATION, true);
                    b.draw(canvas, br, &ctx.theme, ctx.locale.code())?;
                }
                CalibrationActionState::StartDisabledNeedsAc => {
                    let mut b = Button::primary(ctx.tr(StringKey::Battery_Calibration_Start));
                    b.state = self.state_for(ids::START_CALIBRATION, false);
                    b.draw(canvas, br, &ctx.theme, ctx.locale.code())?;
                }
                CalibrationActionState::CancelActive => {
                    let mut b = Button::subtle_danger(ctx.tr(StringKey::Battery_Calibration_Stop));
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

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, 900.0);
        let next = frame.hit_control(pt).map(|c| c.automation_id.clone());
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
            let frame = self.build_frame(ctx, 900.0);
            self.pressed_id = frame.hit_control(pt).map(|c| c.automation_id.clone());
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
        let frame = self.build_frame(ctx, 900.0);
        let Some(hit) = frame.hit_control(pt) else {
            return Vec::new();
        };
        if pressed.as_deref() != Some(hit.automation_id.as_str()) || !hit.is_enabled {
            return Vec::new();
        }
        match hit.automation_id.as_str() {
            "BtnClose" => vec![ViewAction::CloseWindow(WindowSurfaceId::Battery)],
            "Battery.ChargeLimitSwitch" => {
                self.snapshot.charge_limit_enabled = !self.snapshot.charge_limit_enabled;
                vec![ViewAction::SetBatteryChargeLimit(
                    self.snapshot.charge_limit_enabled,
                )]
            }
            ids::START_CALIBRATION
                if self.snapshot.calibration_action_state()
                    == CalibrationActionState::StartEnabled =>
            {
                // Never mutates `charge_limit_enabled`.
                vec![ViewAction::StartBatteryCalibration]
            }
            ids::STOP_CALIBRATION
                if self.snapshot.calibration_action_state()
                    == CalibrationActionState::CancelActive =>
            {
                // Never mutates `charge_limit_enabled`.
                vec![ViewAction::StopBatteryCalibration]
            }
            _ => Vec::new(),
        }
    }

    fn handle_mouse_wheel(&mut self, _pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, 900.0);
        if let Some(vp) = frame.scroll_viewport {
            self.scroll.viewport_height = vp.height;
            self.scroll.content_height = frame.content_height;
            let prev = self.scroll.scroll_y;
            self.scroll.scroll_by(-delta_notches * 48.0);
            return (self.scroll.scroll_y - prev).abs() > 0.1;
        }
        false
    }

    fn handle_key_down(&mut self, key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        if key == vk::ESCAPE {
            vec![ViewAction::CloseWindow(WindowSurfaceId::Battery)]
        } else {
            Vec::new()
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

        // On AC + bit 0x02 + Available enables Start and preserves charge_limit_enabled.
        let mut v_ok = BatteryWindowView::new(BatterySnapshot {
            power_source: PowerSourceKind::Ac,
            calibration_capability: RuntimeCapabilityState::Available,
            charge_limit_capability: RuntimeCapabilityState::Available,
            function_list_flags: BATTERY_CALIBRATION_FUNCTION_BIT,
            charge_limit_enabled: true,
            ..Default::default()
        });
        let f_ok = v_ok.build_frame(&ctx, 900.0);
        let btn = f_ok.find_control(ids::START_CALIBRATION).unwrap().rect;
        let pt = DipPoint::new(btn.center_x(), btn.center_y());
        let _ = v_ok.handle_pointer_down(pt, MouseButton::Left, &ctx);
        assert_eq!(
            v_ok.handle_pointer_up(pt, MouseButton::Left, &ctx),
            vec![ViewAction::StartBatteryCalibration]
        );
        assert!(v_ok.snapshot.charge_limit_enabled);
    }
}
