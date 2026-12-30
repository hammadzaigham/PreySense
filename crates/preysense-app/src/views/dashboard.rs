//! `Dashboard.Window` native view matching `MainWindow.xaml` and `DESIGN.md`:
//! - Compact tray flyout (`Width=500`, `SizeToContent="Height"`, `ShowInTaskbar=true`).
//! - Performance Mode section (Eco/Quiet/Balanced/Performance/Turbo + CPU pill).
//! - GPU Mode section (Auto/Optimus/dGPU/iGPU Only/dGPU Only + GPU pill).
//! - Display section (active adapter pill, display selector, Auto refresh, refresh combo, keep/revert confirmation).
//! - Clickable Battery card (semantic icon, `· XX%`, power source + signed `0.0 W` / `—`, shared `BatteryMeter`).
//! - Navigation Grid (`Lighting`, `Games`, `Overlay` on row 1; equal-width `Tuning` and `Settings` on row 2 + update dot).

use std::time::Instant;

use preysense_contracts::{GpuModeTile, PowerMode, PowerSourceKind, TemperatureUnit};
use preysense_core::display::{DisplayTarget, DisplayWriteBlock};
use preysense_i18n::{EM_DASH, StringKey};
use preysense_ui::controls::{
    BatteryMeterState, Button, CompactModeTile, DashboardNavigationGrid, DropdownPopup,
    DropdownPopupState, InteractionState, ModeTile, OdometerState, ScrollViewState, ThemedIcon,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::motion::{
    AnimatedProperty, DURATION_HOVER, DURATION_PRESS, DURATION_SELECTION, Easing, MotionEngine,
    TrackKey, client_area_animations_enabled,
};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, Rgba, SpacingTokens, TypographyTokens};
use preysense_ui::window::MouseButton;

use crate::automation_ids::dashboard as ids;
use crate::dashboard_view_state::{DASHBOARD_GPU_TILE_ORDER, DASHBOARD_NAV_GRID};
use crate::formatting::{format_rpm, format_signed_watts, format_temperature};
use crate::services::display_platform::{ActiveDisplaySummary, manual_write_block};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, draw_scrollbar_if_needed,
    draw_section_header, draw_title_bar, draw_wrapped_text, gpu_tile_icon, gpu_tile_label_key,
    power_mode_icon, power_mode_label_key, push_popup_item_controls, title_bar_close_record,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryCardState {
    Charging,
    Discharging,
    DischargingOnAc,
    Idle,
    Unavailable,
}

fn format_pill_temperature(
    celsius: Option<f64>,
    unit: preysense_contracts::TemperatureUnit,
) -> String {
    let raw = format_temperature(celsius, unit, false);
    if let Some(val) = raw.strip_suffix("°C") {
        format!("{val} °C")
    } else if let Some(val) = raw.strip_suffix("°F") {
        format!("{val} °F")
    } else {
        raw
    }
}

#[derive(Debug, Clone)]
pub struct DashboardSnapshot {
    pub active_mode: PowerMode,
    pub supported_modes: Vec<PowerMode>,
    pub available_modes: Vec<PowerMode>,
    pub cpu_temp_c: Option<f64>,
    pub cpu_power_watts: Option<f64>,
    pub cpu_rpm: Option<u32>,

    pub show_gpu_mode_section: bool,
    pub active_gpu_tile: Option<GpuModeTile>,
    pub enabled_gpu_tiles: Vec<GpuModeTile>,
    pub gpu_temp_c: Option<f64>,
    pub gpu_power_watts: Option<f64>,
    pub gpu_rpm: Option<u32>,

    pub active_adapter_name: Option<String>,
    pub displays: Vec<String>,
    /// Identified display targets parallel to `displays`.
    pub display_targets: Vec<DisplayTarget>,
    /// Selection ids parallel to `display_targets`, emitted by `ViewAction::SelectDisplay`.
    pub display_ids: Vec<String>,
    pub selected_display_index: usize,
    pub show_auto_refresh: bool,
    pub auto_refresh_enabled: bool,
    pub refresh_rates_hz: Vec<u32>,
    pub selected_refresh_rate_hz: Option<u32>,
    pub display_status: Option<String>,

    pub battery_percent: Option<u8>,
    pub battery_power_watts: Option<f64>,
    pub power_source: PowerSourceKind,
    pub usb_c_pd_active: bool,
    pub battery_state: BatteryCardState,
    pub temperature_unit: TemperatureUnit,
    pub update_available: bool,
}

impl Default for DashboardSnapshot {
    fn default() -> Self {
        Self {
            active_mode: PowerMode::Balanced,
            supported_modes: PowerMode::ALL.to_vec(),
            available_modes: PowerMode::ALL.to_vec(),
            cpu_temp_c: None,
            cpu_power_watts: None,
            cpu_rpm: None,
            show_gpu_mode_section: true,
            active_gpu_tile: Some(GpuModeTile::Optimus),
            enabled_gpu_tiles: DASHBOARD_GPU_TILE_ORDER.to_vec(),
            gpu_temp_c: None,
            gpu_power_watts: None,
            gpu_rpm: None,
            active_adapter_name: None,
            displays: Vec::new(),
            display_targets: Vec::new(),
            display_ids: Vec::new(),
            selected_display_index: 0,
            show_auto_refresh: true,
            auto_refresh_enabled: false,
            refresh_rates_hz: Vec::new(),
            selected_refresh_rate_hz: None,
            display_status: None,
            battery_percent: None,
            battery_power_watts: None,
            power_source: PowerSourceKind::Unknown,
            usb_c_pd_active: false,
            battery_state: BatteryCardState::Unavailable,
            temperature_unit: TemperatureUnit::Celsius,
            update_available: false,
        }
    }
}

impl DashboardSnapshot {
    /// Fills the Display section from `summary` and returns the canonical id of the
    /// selected display. `preview_refresh_hz` is shown only when the preferred
    /// `selected_display_id` is still the selected, writable display.
    pub fn apply_display_summary(
        &mut self,
        summary: &ActiveDisplaySummary,
        selected_display_id: &str,
        preview_refresh_hz: Option<u32>,
    ) -> Option<String> {
        self.displays.clear();
        self.display_targets.clear();
        self.display_ids.clear();
        self.selected_display_index = 0;
        let selection = summary.resolve_selection(selected_display_id);
        for (i, target) in summary.targets.iter().enumerate() {
            let Some(id) = summary.display_id(i) else {
                continue;
            };
            if selection.is_some_and(|(sel, _)| sel == i) {
                self.selected_display_index = self.display_targets.len();
            }
            self.displays.push(target.name.clone().unwrap_or_default());
            self.display_targets.push(target.clone());
            self.display_ids.push(id.to_owned());
        }
        let preview = selection
            .filter(|(_, id)| id.eq_ignore_ascii_case(selected_display_id))
            .and(preview_refresh_hz);
        self.sync_selected_display(preview);
        selection.map(|(_, id)| id.to_owned())
    }

    fn selected_display_target(&self) -> Option<&DisplayTarget> {
        self.display_targets.get(self.selected_display_index)
    }

    fn sync_selected_display(&mut self, preview_refresh_hz: Option<u32>) {
        let Some(target) = self.selected_display_target() else {
            self.active_adapter_name = None;
            self.show_auto_refresh = false;
            self.refresh_rates_hz.clear();
            self.selected_refresh_rate_hz = None;
            return;
        };
        let writable = manual_write_block(target) == DisplayWriteBlock::None;
        let adapter = target.gpu_name.clone();
        let internal = target.is_internal;
        let rates = if writable {
            target.compatible_rates.clone()
        } else {
            Vec::new()
        };
        let current = (target.current_rate > 1).then_some(target.current_rate);
        let preview = preview_refresh_hz.filter(|hz| rates.contains(hz));
        self.active_adapter_name = adapter;
        self.show_auto_refresh = internal;
        self.refresh_rates_hz = rates;
        self.selected_refresh_rate_hz = preview.or(current);
    }

    fn display_label(&self, index: usize, ctx: &ViewContext) -> Option<String> {
        let label = self.displays.get(index)?;
        if label.is_empty()
            && let Some(target) = self.display_targets.get(index)
        {
            let key = if target.is_internal {
                StringKey::Display_BuiltInDisplay
            } else {
                StringKey::Display_ExternalMonitor
            };
            return Some(ctx.tr(key).to_owned());
        }
        Some(label.clone())
    }

    fn display_block_key(&self) -> Option<StringKey> {
        match manual_write_block(self.selected_display_target()?) {
            DisplayWriteBlock::None => None,
            DisplayWriteBlock::SharedSource => Some(StringKey::Display_SharedSource),
            DisplayWriteBlock::IdentityUnavailable => Some(StringKey::Display_IdentityUnavailable),
            DisplayWriteBlock::ModeUnavailable => Some(StringKey::Display_RatesUnavailable),
        }
    }
}

#[derive(Debug)]
struct DashboardLayout {
    perf_card: DipRect,
    perf_header: DipRect,
    mode_rects: Vec<(PowerMode, DipRect)>,
    gpu_card: Option<DipRect>,
    gpu_header: DipRect,
    gpu_rects: Vec<(GpuModeTile, DipRect)>,
    display_card: DipRect,
    display_header: DipRect,
    display_selector_rect: Option<DipRect>,
    auto_refresh_rect: Option<DipRect>,
    refresh_combo_rect: DipRect,
    battery_rect: DipRect,
    nav_rect: DipRect,
    nav_cells: [DipRect; 5],
    scroll_viewport: DipRect,
    content_height: f32,
}

const TRACK_MODE_INDICATOR: u64 = 0x1001;
const TRACK_GPU_INDICATOR: u64 = 0x1002;
const DASHBOARD_POPUP_NODE_BASE: u64 = 0x1010;
const BATTERY_DETAILS_PILL_BG_KEY: &str = "Dashboard.BatteryDetailsPill";

fn battery_card_target_colors(
    state: InteractionState,
    theme: &preysense_ui::theme::ThemeTokens,
) -> (Rgba, Rgba, Rgba) {
    if state.pressed {
        (
            Rgba::lerp_transition(theme.card_bg, theme.button_second, 0.50),
            theme.button_second,
            theme.text_primary,
        )
    } else if state.hovered {
        (
            Rgba::lerp_transition(theme.card_bg, theme.button_hover, 0.35),
            theme.button_hover,
            theme.text_primary,
        )
    } else {
        (theme.card_bg, theme.button_main, theme.text_secondary)
    }
}
const POPUP_KEY_REFRESH: usize = 0;
const POPUP_KEY_DISPLAY: usize = 1;

fn hash_control_id(id: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn tile_target_bg(state: InteractionState, theme: &preysense_ui::theme::ThemeTokens) -> Rgba {
    if state.disabled {
        theme.disabled_control
    } else if state.pressed {
        theme.button_second
    } else if state.hovered {
        theme.button_hover
    } else {
        theme.button_main
    }
}

#[derive(Debug)]
pub struct DashboardView {
    pub snapshot: DashboardSnapshot,
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
    focused_index: Option<usize>,
    refresh_dropdown_open: bool,
    display_dropdown_open: bool,
    popup: DropdownPopupState,
    motion: MotionEngine,
    last_mode: PowerMode,
    last_gpu_tile: Option<GpuModeTile>,
    prev_mode_ul_x: Option<f32>,
    prev_gpu_ul_x: Option<f32>,
    odometer: OdometerState,
    battery_meter: BatteryMeterState,
    last_locale: preysense_i18n::Locale,
}

impl Default for DashboardView {
    fn default() -> Self {
        Self::new(DashboardSnapshot::default())
    }
}

fn dropdown_popup(
    anchor: DipRect,
    min_width: f32,
    item_count: usize,
    win_size: DipSize,
    scroll_y: f32,
) -> DropdownPopup {
    DropdownPopup::compute(
        anchor,
        DipRect::new(0.0, 0.0, win_size.width, win_size.height),
        SpacingTokens::TITLE_BAR_HEIGHT,
        min_width,
        item_count,
        scroll_y,
    )
}

impl DashboardView {
    fn refresh_popup(&self, layout: &DashboardLayout, win_size: DipSize) -> DropdownPopup {
        let labels: Vec<String> = self
            .snapshot
            .refresh_rates_hz
            .iter()
            .map(|hz| format!("{hz} Hz"))
            .collect();
        let min_w = layout.refresh_combo_rect.width;
        let max_w = (win_size.width - 24.0).max(min_w);
        let width = DropdownPopup::estimate_width(&labels, min_w, max_w);
        dropdown_popup(
            layout.refresh_combo_rect,
            width,
            labels.len(),
            win_size,
            self.popup.scroll_y,
        )
    }

    fn display_popup(
        &self,
        anchor: DipRect,
        win_size: DipSize,
        ctx: &ViewContext,
    ) -> DropdownPopup {
        let labels: Vec<String> = (0..self.snapshot.displays.len())
            .map(|i| self.snapshot.display_label(i, ctx).unwrap_or_default())
            .collect();
        let min_w = anchor.width.clamp(120.0, 200.0);
        let max_w = (win_size.width - 24.0).max(min_w);
        let width = DropdownPopup::estimate_width(&labels, min_w, max_w);
        dropdown_popup(anchor, width, labels.len(), win_size, self.popup.scroll_y)
    }

    fn draw_dropdown_popup(
        &self,
        canvas: &mut Canvas<'_>,
        popup: &DropdownPopup,
        items: &[(String, String, bool)],
        progress: f32,
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        let labels: Vec<String> = items.iter().map(|(_, label, _)| label.clone()).collect();
        let selected = items.iter().position(|(_, _, sel)| *sel);
        let hovered = items
            .iter()
            .position(|(id, _, _)| self.hovered_id.as_deref() == Some(id.as_str()))
            .or(self.popup.hovered_index);
        popup.draw_animated(
            canvas,
            &ctx.theme,
            ctx.locale.code(),
            &labels,
            selected,
            hovered,
            progress,
        )
    }

    pub fn new(snapshot: DashboardSnapshot) -> Self {
        let last_mode = snapshot.active_mode;
        let last_gpu_tile = snapshot.active_gpu_tile;
        Self {
            snapshot,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
            focused_index: None,
            refresh_dropdown_open: false,
            display_dropdown_open: false,
            popup: DropdownPopupState::default(),
            motion: MotionEngine::default(),
            last_mode,
            last_gpu_tile,
            prev_mode_ul_x: None,
            prev_gpu_ul_x: None,
            odometer: OdometerState::new(client_area_animations_enabled()),
            battery_meter: BatteryMeterState::new(0x1090),
            last_locale: preysense_i18n::Locale::EnUs,
        }
    }

    pub fn set_locale(&mut self, locale: preysense_i18n::Locale) {
        if self.last_locale != locale {
            self.last_locale = locale;
            self.odometer.clear();
        }
    }

    fn sync_odometer(&mut self, now: Instant) {
        const ODOM_CPU_TEMP: u64 = 1;
        const ODOM_CPU_RPM: u64 = 2;
        const ODOM_GPU_TEMP: u64 = 3;
        const ODOM_GPU_RPM: u64 = 4;
        const ODOM_BATT_PCT: u64 = 5;
        const ODOM_BATT_WATTS: u64 = 6;
        const ODOM_CPU_POWER: u64 = 7;
        const ODOM_GPU_POWER: u64 = 8;
        let cpu_temp = format_pill_temperature(
            self.snapshot.cpu_temp_c,
            self.snapshot.temperature_unit,
        );
        let cpu_power_val = self.snapshot.cpu_power_watts.filter(|v| v.is_finite() && *v >= 0.0);
        let cpu_power = preysense_i18n::format_watts(self.last_locale, cpu_power_val);
        let cpu_rpm = format_rpm(self.snapshot.cpu_rpm);
        let gpu_temp = format_pill_temperature(
            self.snapshot.gpu_temp_c,
            self.snapshot.temperature_unit,
        );
        let gpu_power_val = self.snapshot.gpu_power_watts.filter(|v| v.is_finite() && *v >= 0.0);
        let gpu_power = preysense_i18n::format_watts(self.last_locale, gpu_power_val);
        let gpu_rpm = format_rpm(self.snapshot.gpu_rpm);
        let batt_pct = self
            .snapshot
            .battery_percent
            .map(|p| format!("{}%", p.min(100)))
            .unwrap_or_else(|| EM_DASH.to_string());
        let batt_watts = format_signed_watts(self.last_locale, self.snapshot.battery_power_watts);
        self.odometer
            .update(ODOM_CPU_TEMP, &cpu_temp, self.snapshot.cpu_temp_c, now);
        self.odometer
            .update(ODOM_CPU_POWER, &cpu_power, cpu_power_val, now);
        self.odometer.update(
            ODOM_CPU_RPM,
            &cpu_rpm,
            self.snapshot.cpu_rpm.map(f64::from),
            now,
        );
        self.odometer
            .update(ODOM_GPU_TEMP, &gpu_temp, self.snapshot.gpu_temp_c, now);
        self.odometer
            .update(ODOM_GPU_POWER, &gpu_power, gpu_power_val, now);
        self.odometer.update(
            ODOM_GPU_RPM,
            &gpu_rpm,
            self.snapshot.gpu_rpm.map(f64::from),
            now,
        );
        self.odometer.update(
            ODOM_BATT_PCT,
            &batt_pct,
            self.snapshot.battery_percent.map(f64::from),
            now,
        );
        self.odometer.update(
            ODOM_BATT_WATTS,
            &batt_watts,
            self.snapshot.battery_power_watts,
            now,
        );
        self.battery_meter.sync_percent(
            &mut self.motion,
            self.snapshot.battery_percent.map(|p| p as f32),
            now,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_odometer_triple_pill(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        prefix: &str,
        values: [(&str, u64); 3],
        sep: &str,
        fg: Rgba,
        bg: Rgba,
        ctx: &ViewContext,
        now: Instant,
    ) -> Result<(), RenderError> {
        canvas.fill_rounded_rect(rect, RadiiTokens::TELEMETRY_PILL, bg)?;
        let fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_tabular(true)
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        let inner_w = (rect.width - 12.0).max(0.0);
        let full = format!(
            "{prefix}{}{sep}{}{sep}{}",
            values[0].0, values[1].0, values[2].0
        );
        let pipe_w = canvas
            .text_cache_mut()
            .measure_text("|", &fmt, 4096.0, rect.height, None)?
            .width;
        let seg_w = |c: &mut Canvas<'_>, s: &str| -> f32 {
            if s.is_empty() {
                return 0.0;
            }
            let marked = format!("{s}|");
            c.text_cache_mut()
                .measure_text(&marked, &fmt, 4096.0, rect.height, None)
                .map(|m| (m.width - pipe_w).max(0.0))
                .unwrap_or(0.0)
        };
        let total_w = seg_w(canvas, &full);
        if total_w > inner_w + 1.0 {
            let ell = fmt
                .with_ellipsis(true)
                .with_align(TextAlign::Center, VerticalAlign::Center);
            return canvas.draw_text(
                &full,
                DipRect::new(rect.x + 6.0, rect.y, inner_w, rect.height),
                &ell,
                fg,
                None,
            );
        }
        let mut x = rect.x + (rect.width - total_w) * 0.5;
        let p_w = seg_w(canvas, prefix);
        let s_w = seg_w(canvas, sep);
        if !prefix.is_empty() {
            canvas.draw_text(
                prefix,
                DipRect::new(x, rect.y, p_w + 4.0, rect.height),
                &fmt,
                fg,
                None,
            )?;
            x += p_w;
        }
        for (idx, (val, slot)) in values.iter().enumerate() {
            if idx > 0 && !sep.is_empty() {
                canvas.draw_text(
                    sep,
                    DipRect::new(x, rect.y, s_w + 4.0, rect.height),
                    &fmt,
                    fg,
                    None,
                )?;
                x += s_w;
            }
            let v_w = seg_w(canvas, val);
            if !val.is_empty() {
                self.odometer.draw_text(
                    canvas,
                    DipRect::new(x, rect.y, v_w, rect.height),
                    val,
                    &fmt,
                    fg,
                    *slot,
                    now,
                )?;
                x += v_w;
            }
        }
        Ok(())
    }

    pub fn set_snapshot(&mut self, snapshot: DashboardSnapshot) {
        let mode_changed = snapshot.active_mode != self.last_mode;
        let gpu_changed = snapshot.active_gpu_tile != self.last_gpu_tile;
        if mode_changed {
            self.last_mode = snapshot.active_mode;
        }
        if gpu_changed {
            self.last_gpu_tile = snapshot.active_gpu_tile;
        }
        self.snapshot = snapshot;
        let now = Instant::now();
        self.sync_odometer(now);
        let ctx_tmp = ViewContext::new(
            WindowSurfaceId::Dashboard,
            preysense_ui::theme::ThemeTokens::default(),
            preysense_i18n::Locale::EnUs,
        );
        let (_, layout) = self.compute_layout(&ctx_tmp, ctx_tmp.max_work_height_dip);
        if let Some((_, rect)) = layout
            .mode_rects
            .iter()
            .find(|(m, _)| *m == self.snapshot.active_mode)
        {
            let target_x = ModeTile::underline_rect(*rect).x;
            if mode_changed && let Some(prev_x) = self.prev_mode_ul_x {
                self.motion.start_float(
                    TrackKey::new(TRACK_MODE_INDICATOR, AnimatedProperty::SelectionUnderline),
                    prev_x,
                    target_x,
                    DURATION_SELECTION,
                    Easing::EaseOut,
                    now,
                );
            }
            self.prev_mode_ul_x = Some(target_x);
        }
        if let Some(active_gpu) = self.snapshot.active_gpu_tile
            && let Some((_, rect)) = layout.gpu_rects.iter().find(|(g, _)| *g == active_gpu)
        {
            let target_x = ModeTile::underline_rect(*rect).x;
            if gpu_changed && let Some(prev_x) = self.prev_gpu_ul_x {
                self.motion.start_float(
                    TrackKey::new(TRACK_GPU_INDICATOR, AnimatedProperty::SelectionUnderline),
                    prev_x,
                    target_x,
                    DURATION_SELECTION,
                    Easing::EaseOut,
                    now,
                );
            }
            self.prev_gpu_ul_x = Some(target_x);
        }
    }

    fn sync_motion_allowed(&mut self, ctx: &ViewContext) {
        let allowed = !ctx.reduced_motion && client_area_animations_enabled();
        self.motion.set_animations_allowed(allowed);
        self.odometer.set_animations_allowed(allowed);
        if self.last_locale != ctx.locale {
            self.last_locale = ctx.locale;
            self.odometer.clear();
        }
    }

    fn animate_control_bg(
        &mut self,
        id: &str,
        prev_state: InteractionState,
        next_state: InteractionState,
        ctx: &ViewContext,
        duration: std::time::Duration,
        now: Instant,
    ) {
        if id == ids::BATTERY_DETAILS {
            let (from_card, from_strip, from_chev) =
                battery_card_target_colors(prev_state, &ctx.theme);
            let (to_card, to_strip, to_chev) = battery_card_target_colors(next_state, &ctx.theme);
            self.motion.start_color(
                TrackKey::new(hash_control_id(id), AnimatedProperty::Background),
                from_card,
                to_card,
                duration,
                Easing::EaseOut,
                now,
            );
            let pill_node = hash_control_id(BATTERY_DETAILS_PILL_BG_KEY);
            self.motion.start_color(
                TrackKey::new(pill_node, AnimatedProperty::Background),
                from_strip,
                to_strip,
                duration,
                Easing::EaseOut,
                now,
            );
            self.motion.start_color(
                TrackKey::new(pill_node, AnimatedProperty::Outline),
                from_chev,
                to_chev,
                duration,
                Easing::EaseOut,
                now,
            );
            return;
        }
        let from = tile_target_bg(prev_state, &ctx.theme);
        let to = tile_target_bg(next_state, &ctx.theme);
        self.motion.start_color(
            TrackKey::new(hash_control_id(id), AnimatedProperty::Background),
            from,
            to,
            duration,
            Easing::EaseOut,
            now,
        );
    }

    fn current_bg_override(&self, id: &str) -> Option<Rgba> {
        self.motion.current_color(TrackKey::new(
            hash_control_id(id),
            AnimatedProperty::Background,
        ))
    }

    fn select_display(&mut self, index: usize) -> Vec<ViewAction> {
        if self.snapshot.selected_display_index == index
            || index >= self.snapshot.display_targets.len()
        {
            return Vec::new();
        }
        let Some(id) = self
            .snapshot
            .display_ids
            .get(index)
            .filter(|id| !id.is_empty())
            .cloned()
        else {
            return Vec::new();
        };
        self.snapshot.selected_display_index = index;
        self.snapshot.sync_selected_display(None);
        vec![ViewAction::SelectDisplay(id)]
    }

    #[cfg(test)]
    pub(crate) fn set_refresh_dropdown_open(&mut self, open: bool) {
        self.refresh_dropdown_open = open && !self.snapshot.refresh_rates_hz.is_empty();
    }

    pub fn mode_automation_id(mode: PowerMode) -> &'static str {
        match mode {
            PowerMode::Eco => ids::MODE_ECO,
            PowerMode::Quiet => ids::MODE_QUIET,
            PowerMode::Balanced => ids::MODE_BALANCED,
            PowerMode::Performance => ids::MODE_PERFORMANCE,
            PowerMode::Turbo => ids::MODE_TURBO,
        }
    }

    pub fn gpu_automation_id(tile: GpuModeTile) -> &'static str {
        match tile {
            GpuModeTile::Auto => "BtnGpuAuto",
            GpuModeTile::Optimus => "BtnGpuOptimus",
            GpuModeTile::Dgpu => "BtnGpuDgpu",
            GpuModeTile::IgpuOnly => "BtnGpuIgpuOnly",
            GpuModeTile::DgpuOnly => "BtnGpuDgpuOnly",
        }
    }

    pub fn nav_automation_id(surface: WindowSurfaceId) -> &'static str {
        match surface {
            WindowSurfaceId::ModeSettings => ids::NAV_TUNING,
            WindowSurfaceId::Keyboard => ids::NAV_LIGHTING,
            WindowSurfaceId::Games => ids::NAV_GAMES,
            WindowSurfaceId::Metrics => ids::NAV_OVERLAY,
            WindowSurfaceId::Settings => ids::NAV_SETTINGS,
            _ => "BtnNavUnknown",
        }
    }

    fn nav_icon(surface: WindowSurfaceId) -> &'static str {
        match surface {
            WindowSurfaceId::ModeSettings => "Lucide.SlidersHorizontal",
            WindowSurfaceId::Keyboard => "Lucide.Palette",
            WindowSurfaceId::Games => "Lucide.Gamepad2",
            WindowSurfaceId::Metrics => "Lucide.Activity",
            WindowSurfaceId::Settings => "Lucide.Settings",
            _ => "Lucide.Settings",
        }
    }

    fn nav_label(surface: WindowSurfaceId, ctx: &ViewContext) -> String {
        match surface {
            WindowSurfaceId::ModeSettings => ctx.tr(StringKey::Tuning).to_string(),
            WindowSurfaceId::Keyboard => ctx.tr(StringKey::Lighting).to_string(),
            WindowSurfaceId::Games => ctx.tr(StringKey::Games).to_string(),
            WindowSurfaceId::Metrics => ctx.tr(StringKey::Overlay).to_string(),
            WindowSurfaceId::Settings => ctx.tr(StringKey::Settings).to_string(),
            _ => ctx.tr(StringKey::Settings).to_string(),
        }
    }

    /// Combined Tuning occupies the first two 3-column cells; remaining buttons keep the original 3-column pitch.
    fn nav_cell_rects(nav_rect: DipRect) -> [DipRect; 5] {
        let pad = SpacingTokens::DASHBOARD_NAV_PADDING;
        let gap = SpacingTokens::DASHBOARD_NAV_GAP;
        let inner_w = (nav_rect.width - pad.horizontal()).max(0.0);
        let cell_w = ((inner_w - gap * 2.0) / 3.0).max(0.0);
        let half_w = ((inner_w - gap) * 0.5).max(0.0);
        let cell_h = SpacingTokens::DASHBOARD_NAV_HEIGHT;
        let col = |i: usize| nav_rect.x + pad.left + i as f32 * (cell_w + gap);
        let row0 = nav_rect.y + pad.top;
        let row1 = row0 + cell_h + gap;
        [
            DipRect::new(col(0), row0, cell_w, cell_h),
            DipRect::new(col(1), row0, cell_w, cell_h),
            DipRect::new(col(2), row0, cell_w, cell_h),
            DipRect::new(nav_rect.x + pad.left, row1, half_w, cell_h),
            DipRect::new(nav_rect.x + pad.left + half_w + gap, row1, half_w, cell_h),
        ]
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: enabled && self.hovered_id.as_deref() == Some(id),
            pressed: enabled && self.pressed_id.as_deref() == Some(id),
            disabled: !enabled,
            keyboard_focused: false,
        }
    }

    fn compute_layout(
        &self,
        ctx: &ViewContext,
        max_work_height_dip: f32,
    ) -> (DipSize, DashboardLayout) {
        let win_w = ctx.spec.width_dip as f32;
        let pad_x = 14.0_f32;
        let card_w = win_w - pad_x * 2.0;
        let card_pad = SpacingTokens::CARD_PADDING;
        let section_gap = SpacingTokens::MAIN_SECTION_MARGIN;
        let inner_w = card_w - card_pad * 2.0;

        // Compute content height inside scroll area (top of body starts at 0 relative to scroll origin).
        let mut y = 8.0_f32;

        // 1. Performance Mode card
        let perf_h = card_pad * 2.0 + 24.0 + 8.0 + SpacingTokens::MODE_TILE_HEIGHT;
        let perf_card_rel = DipRect::new(pad_x, y, card_w, perf_h);
        y += perf_h + section_gap;

        // 2. GPU Mode card (optional)
        let gpu_card_rel = if self.snapshot.show_gpu_mode_section {
            let gpu_h = card_pad * 2.0 + 24.0 + 8.0 + SpacingTokens::MODE_TILE_HEIGHT;
            let r = DipRect::new(pad_x, y, card_w, gpu_h);
            y += gpu_h + section_gap;
            Some(r)
        } else {
            None
        };

        // 3. Display card
        let mut disp_inner_h = 24.0 + 8.0 + SpacingTokens::COMPACT_SELECTION_HEIGHT;
        let show_display_selector = self.snapshot.displays.len() > 1;
        if show_display_selector {
            disp_inner_h += SpacingTokens::COMPACT_SELECTION_HEIGHT + 6.0;
        }
        if self.snapshot.display_status.is_some() || self.snapshot.display_block_key().is_some() {
            disp_inner_h += 20.0;
        }
        let disp_h = card_pad * 2.0 + disp_inner_h;
        let display_card_rel = DipRect::new(pad_x, y, card_w, disp_h);
        y += disp_h + section_gap;

        let content_height = y;

        // Pinned Battery card + 3×2 Nav Grid outside scroll region.
        let battery_h = card_pad * 2.0 + 22.0 + 8.0 + 5.0;
        let nav_h = DashboardNavigationGrid::desired_height();
        let footer_gap = 10.0_f32;
        let bottom_pad = 14.0_f32;
        let pinned_h = battery_h + footer_gap + nav_h + bottom_pad;

        let desired_total = SpacingTokens::TITLE_BAR_HEIGHT + content_height + pinned_h;
        let win_size = ctx.clamp_content_size(win_w, desired_total, max_work_height_dip);
        let scroll_h = (win_size.height - SpacingTokens::TITLE_BAR_HEIGHT - pinned_h).max(0.0);
        let scroll_viewport = DipRect::new(0.0, SpacingTokens::TITLE_BAR_HEIGHT, win_w, scroll_h);

        let offset_y = SpacingTokens::TITLE_BAR_HEIGHT - self.scroll.scroll_y;
        let shift = |r: DipRect| DipRect::new(r.x, r.y + offset_y, r.width, r.height);

        let perf_card = shift(perf_card_rel);
        let perf_header = DipRect::new(
            perf_card.x + card_pad,
            perf_card.y + card_pad,
            inner_w,
            24.0,
        );
        let modes: Vec<PowerMode> = PowerMode::ALL
            .into_iter()
            .filter(|m| self.snapshot.supported_modes.contains(m))
            .collect();
        let mode_gap = SpacingTokens::CONTROL_GAP;
        let mode_count = modes.len().max(1);
        let mode_w = ((inner_w - mode_gap * (mode_count - 1) as f32) / mode_count as f32).max(0.0);
        let mode_y = perf_header.bottom() + 8.0;
        let mode_rects = modes
            .into_iter()
            .enumerate()
            .map(|(i, m)| {
                (
                    m,
                    DipRect::new(
                        perf_card.x + card_pad + i as f32 * (mode_w + mode_gap),
                        mode_y,
                        mode_w,
                        SpacingTokens::MODE_TILE_HEIGHT,
                    ),
                )
            })
            .collect();

        let (gpu_card, gpu_header, gpu_rects) = if let Some(rel) = gpu_card_rel {
            let gc = shift(rel);
            let gh = DipRect::new(gc.x + card_pad, gc.y + card_pad, inner_w, 24.0);
            let gcount = DASHBOARD_GPU_TILE_ORDER.len();
            let gw = ((inner_w - mode_gap * (gcount - 1) as f32) / gcount as f32).max(0.0);
            let gy = gh.bottom() + 8.0;
            let grects = DASHBOARD_GPU_TILE_ORDER
                .into_iter()
                .enumerate()
                .map(|(i, t)| {
                    (
                        t,
                        DipRect::new(
                            gc.x + card_pad + i as f32 * (gw + mode_gap),
                            gy,
                            gw,
                            SpacingTokens::MODE_TILE_HEIGHT,
                        ),
                    )
                })
                .collect();
            (Some(gc), gh, grects)
        } else {
            (None, DipRect::ZERO, Vec::new())
        };

        let display_card = shift(display_card_rel);
        let display_header = DipRect::new(
            display_card.x + card_pad,
            display_card.y + card_pad,
            inner_w,
            24.0,
        );
        let mut dy = display_header.bottom() + 8.0;
        let display_selector_rect = if show_display_selector {
            let r = DipRect::new(
                display_card.x + card_pad,
                dy,
                inner_w,
                SpacingTokens::COMPACT_SELECTION_HEIGHT,
            );
            dy += SpacingTokens::COMPACT_SELECTION_HEIGHT + 6.0;
            Some(r)
        } else {
            None
        };
        let (auto_refresh_rect, refresh_combo_rect) = if self.snapshot.show_auto_refresh {
            let auto_w = (inner_w - 6.0) / 3.0;
            let ar = DipRect::new(
                display_card.x + card_pad,
                dy,
                auto_w,
                SpacingTokens::COMPACT_SELECTION_HEIGHT,
            );
            let cr = DipRect::new(
                ar.right() + 6.0,
                dy,
                (inner_w - auto_w - 6.0).max(0.0),
                SpacingTokens::COMPACT_SELECTION_HEIGHT,
            );
            (Some(ar), cr)
        } else {
            (
                None,
                DipRect::new(
                    display_card.x + card_pad,
                    dy,
                    inner_w,
                    SpacingTokens::COMPACT_SELECTION_HEIGHT,
                ),
            )
        };
        let battery_rect = DipRect::new(pad_x, scroll_viewport.bottom(), card_w, battery_h);
        let nav_rect = DipRect::new(pad_x, battery_rect.bottom() + footer_gap, card_w, nav_h);
        let nav_cells = Self::nav_cell_rects(nav_rect);

        (
            win_size,
            DashboardLayout {
                perf_card,
                perf_header,
                mode_rects,
                gpu_card,
                gpu_header,
                gpu_rects,
                display_card,
                display_header,
                display_selector_rect,
                auto_refresh_rect,
                refresh_combo_rect,
                battery_rect,
                nav_rect,
                nav_cells,
                scroll_viewport,
                content_height,
            },
        )
    }

    fn battery_icon_and_color(&self, ctx: &ViewContext) -> (&'static str, Rgba) {
        let icon = if self.snapshot.power_source == PowerSourceKind::Ac {
            "Lucide.BatteryCharging"
        } else {
            "Lucide.Battery"
        };
        let color = match self.snapshot.battery_state {
            BatteryCardState::Charging => ctx.theme.success_text,
            BatteryCardState::DischargingOnAc => ctx.theme.warning_text,
            BatteryCardState::Unavailable => ctx.theme.text_muted,
            BatteryCardState::Discharging | BatteryCardState::Idle => ctx.theme.icon_foreground,
        };
        (icon, color)
    }
}

impl NativeView for DashboardView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Dashboard
    }

    fn title(&self, _ctx: &ViewContext) -> String {
        "PreySense".to_string()
    }

    fn build_frame(&self, ctx: &ViewContext, max_work_height_dip: f32) -> ViewFrame {
        let (win_size, layout) = self.compute_layout(ctx, max_work_height_dip);
        let mut frame = ViewFrame::empty(win_size, "PreySense");
        frame.scroll_viewport = Some(layout.scroll_viewport);
        frame.content_height = layout.content_height;

        let mut next_id = 10u64;
        frame
            .controls
            .push(title_bar_close_record(next_id, frame.title_bar_rect, ctx));
        next_id += 1;

        let cpu_temp = format_pill_temperature(
            self.snapshot.cpu_temp_c,
            self.snapshot.temperature_unit,
        );
        let cpu_power = preysense_i18n::format_watts(
            ctx.locale,
            self.snapshot
                .cpu_power_watts
                .filter(|v| v.is_finite() && *v >= 0.0),
        );
        let cpu_rpm = format_rpm(self.snapshot.cpu_rpm);
        frame.controls.push(ControlRecord::text(
            next_id,
            "Dashboard.CpuTelemetry",
            ctx.tr(StringKey::Performance_Mode),
            layout.perf_header,
            Some(format!("CPU: {cpu_temp} • {cpu_power} • {cpu_rpm}")),
        ));
        next_id += 1;

        for (mode, rect) in &layout.mode_rects {
            let enabled = self.snapshot.available_modes.contains(mode);
            let mut rec = ControlRecord::button(
                next_id,
                Self::mode_automation_id(*mode),
                ctx.tr(power_mode_label_key(*mode)),
                *rect,
                enabled,
            )
            .with_selected(self.snapshot.active_mode == *mode);
            if !enabled && mode.requires_ac() {
                rec = rec.with_help(ctx.tr(StringKey::Mode_Requires_Ac_Power));
            }
            frame.controls.push(rec);
            next_id += 1;
        }

        if layout.gpu_card.is_some() {
            let gpu_temp = format_pill_temperature(
                self.snapshot.gpu_temp_c,
                self.snapshot.temperature_unit,
            );
            let gpu_power = preysense_i18n::format_watts(
                ctx.locale,
                self.snapshot
                    .gpu_power_watts
                    .filter(|v| v.is_finite() && *v >= 0.0),
            );
            let gpu_rpm = format_rpm(self.snapshot.gpu_rpm);
            frame.controls.push(ControlRecord::text(
                next_id,
                "Dashboard.GpuTelemetry",
                ctx.tr(StringKey::GPU_Mode),
                layout.gpu_header,
                Some(format!("GPU: {gpu_temp} • {gpu_power} • {gpu_rpm}")),
            ));
            next_id += 1;
            for (tile, rect) in &layout.gpu_rects {
                let enabled = self.snapshot.enabled_gpu_tiles.contains(tile);
                frame.controls.push(
                    ControlRecord::button(
                        next_id,
                        Self::gpu_automation_id(*tile),
                        ctx.tr(gpu_tile_label_key(*tile)),
                        *rect,
                        enabled,
                    )
                    .with_selected(self.snapshot.active_gpu_tile == Some(*tile)),
                );
                next_id += 1;
            }
        }

        let adapter_label = self
            .snapshot
            .active_adapter_name
            .as_deref()
            .unwrap_or(EM_DASH);
        frame.controls.push(ControlRecord::text(
            next_id,
            "Dashboard.ActiveAdapter",
            ctx.tr(StringKey::Display),
            layout.display_header,
            Some(adapter_label.to_string()),
        ));
        next_id += 1;

        if let Some(dsr) = layout.display_selector_rect {
            let cur = self
                .snapshot
                .display_label(self.snapshot.selected_display_index, ctx)
                .unwrap_or_default();
            frame.controls.push(ControlRecord::combo(
                next_id,
                "Dashboard.DisplaySelector",
                ctx.tr(StringKey::Display),
                dsr,
                cur,
                !self.snapshot.displays.is_empty(),
            ));
            next_id += 1;
        }

        if let Some(ar) = layout.auto_refresh_rect {
            frame.controls.push(ControlRecord::toggle(
                next_id,
                "Dashboard.AutoRefresh",
                ctx.tr(StringKey::Auto),
                ar,
                self.snapshot.auto_refresh_enabled,
                true,
            ));
            next_id += 1;
        }

        let rate_text = self
            .snapshot
            .selected_refresh_rate_hz
            .map(|hz| format!("{hz} Hz"))
            .unwrap_or_else(|| EM_DASH.to_string());
        frame.controls.push(ControlRecord::combo(
            next_id,
            "Dashboard.RefreshRate",
            ctx.tr(StringKey::Diag_DisplayRefresh),
            layout.refresh_combo_rect,
            rate_text,
            !self.snapshot.refresh_rates_hz.is_empty(),
        ));
        next_id += 1;
        frame.clip_content_controls(layout.scroll_viewport);

        let power_text = format_signed_watts(ctx.locale, self.snapshot.battery_power_watts);
        frame.controls.push(ControlRecord::text(
            next_id,
            ids::BATTERY_POWER_VALUE,
            ctx.tr(StringKey::Battery_Power),
            DipRect::new(
                layout.battery_rect.right() - 210.0,
                layout.battery_rect.y + 10.0,
                120.0,
                22.0,
            ),
            Some(power_text),
        ));
        next_id += 1;

        frame.controls.push(ControlRecord::progress(
            next_id,
            ids::BATTERY_LEVEL_BAR,
            ctx.tr(StringKey::Battery),
            DipRect::new(
                layout.battery_rect.x + SpacingTokens::CARD_PADDING,
                layout.battery_rect.bottom() - SpacingTokens::CARD_PADDING - 5.0,
                (layout.battery_rect.width - SpacingTokens::CARD_PADDING * 2.0).max(0.0),
                5.0,
            ),
            self.snapshot.battery_percent.unwrap_or(0) as f64,
            100.0,
        ));
        next_id += 1;

        // Push the clickable Battery card last so clicking anywhere on it
        // (including the AC • 0.0 W pill and progress bar) opens Battery Details.
        frame.controls.push(ControlRecord::button(
            next_id,
            ids::BATTERY_DETAILS,
            ctx.tr(StringKey::Battery_Information),
            layout.battery_rect,
            true,
        ));
        next_id += 1;

        for (i, (surface, _)) in DASHBOARD_NAV_GRID.iter().enumerate() {
            frame.controls.push(ControlRecord::button(
                next_id,
                Self::nav_automation_id(*surface),
                Self::nav_label(*surface, ctx),
                layout.nav_cells[i],
                true,
            ));
            next_id += 1;
        }

        if self.refresh_dropdown_open && !self.snapshot.refresh_rates_hz.is_empty() {
            let popup = self.refresh_popup(&layout, win_size);
            let labels: Vec<String> = self
                .snapshot
                .refresh_rates_hz
                .iter()
                .map(|hz| format!("{hz} Hz"))
                .collect();
            push_popup_item_controls(
                &mut frame,
                &mut next_id,
                "Dashboard.RefreshRate",
                &popup,
                &labels,
            );
        } else if self.display_dropdown_open
            && let Some(dsr) = layout.display_selector_rect
            && self.snapshot.displays.len() > 1
        {
            let popup = self.display_popup(dsr, win_size, ctx);
            let labels: Vec<String> = (0..self.snapshot.displays.len())
                .map(|i| self.snapshot.display_label(i, ctx).unwrap_or_default())
                .collect();
            push_popup_item_controls(
                &mut frame,
                &mut next_id,
                "Dashboard.DisplaySelector",
                &popup,
                &labels,
            );
        }

        if let Some(idx) = self.focused_index
            && let Some(ctrl) = frame.controls.get_mut(idx)
        {
            ctrl.has_keyboard_focus =
                ctrl.is_keyboard_focusable && ctrl.is_enabled && !ctrl.is_offscreen;
        }

        frame
    }

    fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        frame: &ViewFrame,
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        let (_, layout) = self.compute_layout(ctx, frame.window_size.height);
        let close_state = self.state_for("BtnClose", true);
        let title_ver = if ctx.app_version.starts_with('v') {
            format!("• {}", ctx.app_version)
        } else {
            format!("• v{}", ctx.app_version)
        };
        draw_title_bar(
            canvas,
            frame.title_bar_rect,
            "PreySense",
            &title_ver,
            close_state,
            ctx,
        )?;

        canvas.push_clip(layout.scroll_viewport);

        // 1. Performance Mode card
        let odom_now = Instant::now();
        canvas.fill_rounded_rect(layout.perf_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        let cpu_temp = format_pill_temperature(
            self.snapshot.cpu_temp_c,
            self.snapshot.temperature_unit,
        );
        let cpu_power = preysense_i18n::format_watts(
            ctx.locale,
            self.snapshot
                .cpu_power_watts
                .filter(|v| v.is_finite() && *v >= 0.0),
        );
        let cpu_rpm = format_rpm(self.snapshot.cpu_rpm);
        let cpu_pill = format!("CPU: {cpu_temp} • {cpu_power} • {cpu_rpm}");
        draw_section_header(
            canvas,
            layout.perf_header,
            Some("Lucide.Gauge"),
            ctx.tr(StringKey::Performance_Mode),
            None,
            None,
            ctx,
        )?;
        {
            let fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CONTROL,
                TextWeight::Medium,
                ctx.locale.code(),
            )
            .with_tabular(true);
            let pill_w = (canvas
                .text_cache_mut()
                .measure_text(&cpu_pill, &fmt, layout.perf_header.width * 0.72, 24.0, None)?
                .width
                + 16.0)
                .min(layout.perf_header.width * 0.72);
            let pill_rect = DipRect::new(
                layout.perf_header.right() - pill_w,
                layout.perf_header.center_y() - 11.0,
                pill_w,
                22.0,
            );
            self.draw_odometer_triple_pill(
                canvas,
                pill_rect,
                "CPU: ",
                [(&cpu_temp, 1), (&cpu_power, 7), (&cpu_rpm, 2)],
                " • ",
                ctx.theme.text_primary,
                ctx.theme.elevated_card_bg,
                ctx,
                odom_now,
            )?;
        }
        let anim_mode_ul = self.motion.indicator_rect(
            TRACK_MODE_INDICATOR,
            layout.mode_rects.first().map_or(0.0, |(_, r)| ModeTile::underline_rect(*r).y),
            SpacingTokens::UNDERLINE_WIDTH,
            SpacingTokens::UNDERLINE_HEIGHT,
        );
        let mut active_mode_ul: Option<DipRect> = None;
        for (mode, rect) in &layout.mode_rects {
            let id = Self::mode_automation_id(*mode);
            let enabled = self.snapshot.available_modes.contains(mode);
            let selected = self.snapshot.active_mode == *mode;
            let tile = ModeTile {
                label: ctx.tr(power_mode_label_key(*mode)).to_string(),
                icon_key: power_mode_icon(*mode),
                selected,
                state: self.state_for(id, enabled),
                automation_id: id.to_string(),
                tooltip: None,
            };
            tile.draw_styled(
                canvas,
                *rect,
                &ctx.theme,
                ctx.locale.code(),
                self.current_bg_override(id),
                selected && anim_mode_ul.is_none(),
            )?;
            if selected {
                active_mode_ul = Some(ModeTile::underline_rect(*rect));
            }
        }
        if let (Some(ul), Some(_)) = (anim_mode_ul, active_mode_ul) {
            canvas.fill_rounded_rect(ul, RadiiTokens::UNDERLINE, ctx.theme.accent)?;
        }

        // 2. GPU Mode card
        if let Some(gpu_card) = layout.gpu_card {
            canvas.fill_rounded_rect(gpu_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
            let gpu_temp = format_pill_temperature(
                self.snapshot.gpu_temp_c,
                self.snapshot.temperature_unit,
            );
            let gpu_power = preysense_i18n::format_watts(
                ctx.locale,
                self.snapshot
                    .gpu_power_watts
                    .filter(|v| v.is_finite() && *v >= 0.0),
            );
            let gpu_rpm = format_rpm(self.snapshot.gpu_rpm);
            let gpu_pill = format!("GPU: {gpu_temp} • {gpu_power} • {gpu_rpm}");
            draw_section_header(
                canvas,
                layout.gpu_header,
                Some("Lucide.CircuitBoard"),
                ctx.tr(StringKey::GPU_Mode),
                None,
                None,
                ctx,
            )?;
            {
                let fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_CONTROL,
                    TextWeight::Medium,
                    ctx.locale.code(),
                )
                .with_tabular(true);
                let pill_w = (canvas
                    .text_cache_mut()
                    .measure_text(&gpu_pill, &fmt, layout.gpu_header.width * 0.72, 24.0, None)?
                    .width
                    + 16.0)
                    .min(layout.gpu_header.width * 0.72);
                let pill_rect = DipRect::new(
                    layout.gpu_header.right() - pill_w,
                    layout.gpu_header.center_y() - 11.0,
                    pill_w,
                    22.0,
                );
                self.draw_odometer_triple_pill(
                    canvas,
                    pill_rect,
                    "GPU: ",
                    [(&gpu_temp, 3), (&gpu_power, 8), (&gpu_rpm, 4)],
                    " • ",
                    ctx.theme.text_primary,
                    ctx.theme.elevated_card_bg,
                    ctx,
                    odom_now,
                )?;
            }
            let anim_gpu_ul = self.motion.indicator_rect(
                TRACK_GPU_INDICATOR,
                layout.gpu_rects.first().map_or(0.0, |(_, r)| ModeTile::underline_rect(*r).y),
                SpacingTokens::UNDERLINE_WIDTH,
                SpacingTokens::UNDERLINE_HEIGHT,
            );
            let mut active_gpu_ul: Option<DipRect> = None;
            for (tile_kind, rect) in &layout.gpu_rects {
                let id = Self::gpu_automation_id(*tile_kind);
                let enabled = self.snapshot.enabled_gpu_tiles.contains(tile_kind);
                let selected = self.snapshot.active_gpu_tile == Some(*tile_kind);
                let tile = ModeTile {
                    label: ctx.tr(gpu_tile_label_key(*tile_kind)).to_string(),
                    icon_key: gpu_tile_icon(*tile_kind),
                    selected,
                    state: self.state_for(id, enabled),
                    automation_id: id.to_string(),
                    tooltip: None,
                };
                tile.draw_styled(
                    canvas,
                    *rect,
                    &ctx.theme,
                    ctx.locale.code(),
                    self.current_bg_override(id),
                    selected && anim_gpu_ul.is_none(),
                )?;
                if selected {
                    active_gpu_ul = Some(ModeTile::underline_rect(*rect));
                }
            }
            if let (Some(ul), Some(_)) = (anim_gpu_ul, active_gpu_ul) {
                canvas.fill_rounded_rect(ul, RadiiTokens::UNDERLINE, ctx.theme.accent)?;
            }
        }

        // 3. Display card
        canvas.fill_rounded_rect(layout.display_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        let adapter_label = self
            .snapshot
            .active_adapter_name
            .as_deref()
            .filter(|s| !s.trim().is_empty());
        draw_section_header(
            canvas,
            layout.display_header,
            Some("Lucide.Monitor"),
            ctx.tr(StringKey::Display),
            adapter_label,
            None,
            ctx,
        )?;
        if let Some(dsr) = layout.display_selector_rect {
            let label = self
                .snapshot
                .display_label(self.snapshot.selected_display_index, ctx)
                .unwrap_or_else(|| ctx.tr(StringKey::Display_BuiltInDisplay).to_owned());
            let tile = CompactModeTile {
                label,
                selected: false,
                state: self.state_for("Dashboard.DisplaySelector", true),
                automation_id: "Dashboard.DisplaySelector".to_string(),
            };
            tile.draw_with_motion(
                canvas,
                dsr,
                &ctx.theme,
                ctx.locale.code(),
                &self.motion,
                hash_control_id("Dashboard.DisplaySelector"),
                false,
            )?;
            let chev_rect = DipRect::new(dsr.right() - 16.0, dsr.center_y() - 5.0, 10.0, 10.0);
            ThemedIcon::stroke("Lucide.ChevronDown").draw(
                canvas,
                chev_rect,
                ctx.theme.text_secondary,
            )?;
        }
        if let Some(ar) = layout.auto_refresh_rect {
            let tile = CompactModeTile {
                label: ctx.tr(StringKey::Auto).to_string(),
                selected: self.snapshot.auto_refresh_enabled,
                state: self.state_for("Dashboard.AutoRefresh", true),
                automation_id: "Dashboard.AutoRefresh".to_string(),
            };
            tile.draw_with_motion(
                canvas,
                ar,
                &ctx.theme,
                ctx.locale.code(),
                &self.motion,
                hash_control_id("Dashboard.AutoRefresh"),
                self.snapshot.auto_refresh_enabled,
            )?;
        }
        let refresh_enabled = !self.snapshot.refresh_rates_hz.is_empty();
        let rate_label = self
            .snapshot
            .selected_refresh_rate_hz
            .map(|hz| format!("{hz} Hz"))
            .unwrap_or_else(|| EM_DASH.to_string());
        let combo_bg = if !refresh_enabled {
            ctx.theme.disabled_control
        } else {
            self.current_bg_override("Dashboard.RefreshRate")
                .unwrap_or_else(|| {
                    if self.hovered_id.as_deref() == Some("Dashboard.RefreshRate") {
                        ctx.theme.button_hover
                    } else {
                        ctx.theme.button_main
                    }
                })
        };
        canvas.fill_rounded_rect(layout.refresh_combo_rect, RadiiTokens::CONTROL, combo_bg)?;
        let rate_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_TILE,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_tabular(true)
        .with_align(TextAlign::Center, VerticalAlign::Center);
        canvas.draw_text(
            &rate_label,
            DipRect::new(
                layout.refresh_combo_rect.x + 6.0,
                layout.refresh_combo_rect.y,
                (layout.refresh_combo_rect.width - 22.0).max(0.0),
                layout.refresh_combo_rect.height,
            ),
            &rate_fmt,
            if refresh_enabled {
                ctx.theme.text_primary
            } else {
                ctx.theme.text_muted
            },
            None,
        )?;
        ThemedIcon::stroke(if self.refresh_dropdown_open && refresh_enabled {
            "Lucide.ChevronUp"
        } else {
            "Lucide.ChevronDown"
        })
        .draw(
            canvas,
            DipRect::new(
                layout.refresh_combo_rect.right() - 22.0,
                layout.refresh_combo_rect.center_y() - 6.0,
                12.0,
                12.0,
            ),
            if refresh_enabled {
                ctx.theme.text_secondary
            } else {
                ctx.theme.text_muted
            },
        )?;
        let display_status = self
            .snapshot
            .display_status
            .as_deref()
            .or_else(|| self.snapshot.display_block_key().map(|key| ctx.tr(key)));
        if let Some(status) = display_status {
            let sr = DipRect::new(
                layout.display_card.x + SpacingTokens::CARD_PADDING,
                layout.refresh_combo_rect.bottom() + 4.0,
                layout.display_card.width - SpacingTokens::CARD_PADDING * 2.0,
                18.0,
            );
            draw_wrapped_text(
                canvas,
                sr,
                status,
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::Normal,
                ctx.theme.text_secondary,
                ctx,
            )?;
        }

        canvas.pop_clip();
        let mut scroll_state = self.scroll;
        scroll_state.viewport_height = layout.scroll_viewport.height;
        scroll_state.content_height = layout.content_height;
        draw_scrollbar_if_needed(canvas, layout.scroll_viewport, scroll_state, ctx)?;

        // Pinned clickable Battery card with explicit "Details >" pill (Option 1)
        let br = layout.battery_rect;
        let batt_state = self.state_for(ids::BATTERY_DETAILS, true);
        let (card_rest, pill_rest, chev_rest) = battery_card_target_colors(batt_state, &ctx.theme);
        let card_bg = self
            .current_bg_override(ids::BATTERY_DETAILS)
            .unwrap_or(card_rest);
        let details_pill_bg = self
            .current_bg_override(BATTERY_DETAILS_PILL_BG_KEY)
            .unwrap_or(pill_rest);
        let chev_color = self
            .motion
            .current_color(TrackKey::new(
                hash_control_id(BATTERY_DETAILS_PILL_BG_KEY),
                AnimatedProperty::Outline,
            ))
            .unwrap_or(chev_rest);
        canvas.fill_rounded_rect(br, RadiiTokens::CARD, card_bg)?;
        let (b_icon, b_color) = self.battery_icon_and_color(ctx);
        let top_y = br.y + SpacingTokens::CARD_PADDING;
        ThemedIcon::stroke(b_icon).draw(
            canvas,
            DipRect::new(br.x + 12.0, top_y + 3.0, 16.0, 16.0),
            b_color,
        )?;
        let pct_str = self
            .snapshot
            .battery_percent
            .map(|p| format!("{}%", p.min(100)))
            .unwrap_or_else(|| EM_DASH.to_string());
        let batt_prefix = format!("{} · ", ctx.tr(StringKey::Battery));
        let title_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_SECTION,
            TextWeight::SemiBold,
            ctx.locale.code(),
        )
        .with_tabular(true)
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        let pipe_w = canvas
            .text_cache_mut()
            .measure_text("|", &title_fmt, 180.0, 22.0, None)?
            .width;
        let prefix_w = (canvas
            .text_cache_mut()
            .measure_text(&format!("{batt_prefix}|"), &title_fmt, 180.0, 22.0, None)?
            .width
            - pipe_w)
            .max(0.0);
        canvas.draw_text(
            &batt_prefix,
            DipRect::new(br.x + 36.0, top_y + 0.5, prefix_w + 4.0, 22.0),
            &title_fmt,
            ctx.theme.text_primary,
            None,
        )?;
        self.odometer.draw_text(
            canvas,
            DipRect::new(
                br.x + 36.0 + prefix_w,
                top_y + 0.5,
                (180.0 - prefix_w).max(20.0),
                22.0,
            ),
            &pct_str,
            &title_fmt,
            ctx.theme.text_primary,
            5,
            odom_now,
        )?;
        let details_label = ctx.tr(StringKey::Details);
        let details_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        let details_text_w = canvas
            .measure_text(details_label, &details_fmt, 120.0, 22.0, None)
            .map(|m| m.width)
            .unwrap_or(38.0);
        let details_pill_w = details_text_w + 10.0 + 4.0 + 12.0 + 7.0;
        let details_pill_rect = DipRect::new(
            br.right() - SpacingTokens::CARD_PADDING - details_pill_w,
            top_y,
            details_pill_w,
            22.0,
        );
        canvas.fill_rounded_rect(details_pill_rect, RadiiTokens::CONTROL, details_pill_bg)?;
        canvas.draw_text(
            details_label,
            DipRect::new(details_pill_rect.x + 10.0, top_y, details_text_w + 2.0, 22.0),
            &details_fmt,
            ctx.theme.text_primary,
            None,
        )?;
        ThemedIcon::stroke("Lucide.ChevronRight").draw(
            canvas,
            DipRect::new(
                details_pill_rect.right() - 7.0 - 12.0,
                details_pill_rect.center_y() - 6.0,
                12.0,
                12.0,
            ),
            chev_color,
        )?;
        let src_label = match self.snapshot.power_source {
            PowerSourceKind::Ac if self.snapshot.usb_c_pd_active => {
                ctx.tr(StringKey::Power_Source_UsbC)
            }
            PowerSourceKind::Ac => ctx.tr(StringKey::Battery_AC),
            PowerSourceKind::Battery => ctx.tr(StringKey::Battery),
            PowerSourceKind::Unknown => EM_DASH,
        };
        let watts_label = format_signed_watts(ctx.locale, self.snapshot.battery_power_watts);
        let tel_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_tabular(true)
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        let tel_pipe_w = canvas
            .text_cache_mut()
            .measure_text("|", &tel_fmt, 120.0, 22.0, None)?
            .width;
        let watts_w = (canvas
            .text_cache_mut()
            .measure_text(&format!("{watts_label}|"), &tel_fmt, 120.0, 22.0, None)?
            .width
            - tel_pipe_w)
            .max(0.0);
        let src_prefix = format!("{src_label} • ");
        let src_w = (canvas
            .text_cache_mut()
            .measure_text(&format!("{src_prefix}|"), &tel_fmt, 160.0, 22.0, None)?
            .width
            - tel_pipe_w)
            .max(0.0);
        let tel_right = details_pill_rect.x - 10.0;
        let watts_x = tel_right - watts_w;
        canvas.draw_text(
            &src_prefix,
            DipRect::new(watts_x - src_w, top_y, src_w + 2.0, 22.0),
            &tel_fmt,
            ctx.theme.text_secondary,
            None,
        )?;
        self.odometer.draw_text(
            canvas,
            DipRect::new(watts_x, top_y, watts_w + 2.0, 22.0),
            &watts_label,
            &tel_fmt,
            ctx.theme.text_secondary,
            6,
            odom_now,
        )?;
        let meter_rect = DipRect::new(
            br.x + SpacingTokens::CARD_PADDING,
            br.bottom() - SpacingTokens::CARD_PADDING - 5.0,
            (br.width - SpacingTokens::CARD_PADDING * 2.0).max(0.0),
            5.0,
        );
        let meter_fill = match self.snapshot.battery_state {
            BatteryCardState::Charging => ctx.theme.success_text,
            BatteryCardState::DischargingOnAc => ctx.theme.warning_text,
            _ => ctx.theme.control_track_fill,
        };
        self.battery_meter.draw(
            canvas,
            meter_rect,
            self.snapshot.battery_percent.map(|p| p as f32),
            meter_fill,
            &ctx.theme,
            &self.motion,
        )?;

        // Navigation Grid: combined Tuning, Lighting, then Games / Overlay / Settings.
        canvas.fill_rounded_rect(layout.nav_rect, RadiiTokens::CARD, ctx.theme.card_bg)?;
        for (i, (surface, _)) in DASHBOARD_NAV_GRID.iter().enumerate() {
            let id = Self::nav_automation_id(*surface);
            let mut b =
                Button::dashboard_nav(Self::nav_label(*surface, ctx), Self::nav_icon(*surface));
            b.state = self.state_for(id, true);
            b.state.keyboard_focused = frame.find_control(id).is_some_and(|c| c.has_keyboard_focus);
            b.automation_id = id.to_string();
            b.draw_with_motion(
                canvas,
                layout.nav_cells[i],
                &ctx.theme,
                ctx.locale.code(),
                &self.motion,
                hash_control_id(id),
            )?;
        }
        if self.snapshot.update_available {
            // Update indicator dot beside Settings label (index 4).
            let settings_cell = layout.nav_cells[4];
            canvas.fill_ellipse(
                DipPoint::new(settings_cell.right() - 12.0, settings_cell.y + 10.0),
                3.0,
                3.0,
                ctx.theme.accent,
            )?;
        }

        if let Some((key, progress, _)) = self
            .popup
            .render_target(&self.motion, DASHBOARD_POPUP_NODE_BASE)
        {
            if key == POPUP_KEY_REFRESH && !self.snapshot.refresh_rates_hz.is_empty() {
                let popup = self.refresh_popup(&layout, frame.window_size);
                let items: Vec<(String, String, bool)> = self
                    .snapshot
                    .refresh_rates_hz
                    .iter()
                    .enumerate()
                    .map(|(i, &hz)| {
                        (
                            format!("Dashboard.RefreshRate.Item.{i}"),
                            format!("{hz} Hz"),
                            self.snapshot.selected_refresh_rate_hz == Some(hz),
                        )
                    })
                    .collect();
                self.draw_dropdown_popup(canvas, &popup, &items, progress, ctx)?;
            } else if key == POPUP_KEY_DISPLAY
                && let Some(dsr) = layout.display_selector_rect
                && self.snapshot.displays.len() > 1
            {
                let popup = self.display_popup(dsr, frame.window_size, ctx);
                let items: Vec<(String, String, bool)> = (0..self.snapshot.displays.len())
                    .map(|i| {
                        (
                            format!("Dashboard.DisplaySelector.Item.{i}"),
                            self.snapshot.display_label(i, ctx).unwrap_or_default(),
                            self.snapshot.selected_display_index == i,
                        )
                    })
                    .collect();
                self.draw_dropdown_popup(canvas, &popup, &items, progress, ctx)?;
            }
        }

        Ok(())
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
        self.odometer.set_animations_allowed(allowed);
        if !allowed {
            self.battery_meter.clear(&mut self.motion);
        }
    }

    fn has_open_popup(&self) -> bool {
        self.refresh_dropdown_open || self.display_dropdown_open || self.popup.open_key().is_some()
    }

    fn is_popup_item_hovered(&self) -> bool {
        self.popup.hovered_index.is_some()
    }

    fn cancel_pointer(&mut self) {
        self.hovered_id = None;
        self.pressed_id = None;
        self.refresh_dropdown_open = false;
        self.display_dropdown_open = false;
        self.popup = DropdownPopupState::default();
    }

    fn on_hidden(&mut self) -> Vec<ViewAction> {
        self.cancel_pointer();
        self.motion.clear_all();
        self.odometer.clear();
        self.battery_meter = BatteryMeterState::new(0x1090);
        Vec::new()
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        self.sync_motion_allowed(ctx);
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        if self.has_open_popup() {
            let (_, layout) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let hovered = if self.refresh_dropdown_open {
                self.refresh_popup(&layout, frame.window_size).hit(pt)
            } else if self.display_dropdown_open {
                let anchor = layout
                    .display_selector_rect
                    .unwrap_or(layout.refresh_combo_rect);
                self.display_popup(anchor, frame.window_size, ctx).hit(pt)
            } else {
                None
            };
            let changed = self.popup.hovered_index != hovered;
            self.popup.hovered_index = hovered;
            return changed;
        }
        let next = frame
            .hit_control(pt)
            .filter(|c| c.is_enabled)
            .map(|c| c.automation_id.clone());
        if next != self.hovered_id {
            let now = Instant::now();
            let prev = self.hovered_id.clone();
            self.hovered_id = next.clone();
            if let Some(ref prev_id) = prev {
                let prev_state = InteractionState {
                    hovered: true,
                    pressed: self.pressed_id.as_deref() == Some(prev_id.as_str()),
                    ..Default::default()
                };
                let next_state = self.state_for(prev_id, true);
                self.animate_control_bg(prev_id, prev_state, next_state, ctx, DURATION_HOVER, now);
            }
            if let Some(ref new_id) = next {
                let prev_state = InteractionState {
                    hovered: false,
                    pressed: self.pressed_id.as_deref() == Some(new_id.as_str()),
                    ..Default::default()
                };
                let next_state = self.state_for(new_id, true);
                self.animate_control_bg(new_id, prev_state, next_state, ctx, DURATION_HOVER, now);
            }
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
        self.sync_motion_allowed(ctx);
        if button != MouseButton::Left {
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let hit_id = frame
            .hit_control(pt)
            .filter(|c| c.is_enabled)
            .map(|c| c.automation_id.clone());
        if let Some(ref id) = hit_id {
            let prev_state = self.state_for(id, true);
            let next_state = InteractionState {
                pressed: true,
                ..prev_state
            };
            self.animate_control_bg(
                id,
                prev_state,
                next_state,
                ctx,
                DURATION_PRESS,
                Instant::now(),
            );
        }
        self.pressed_id = hit_id;
        Vec::new()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        self.sync_motion_allowed(ctx);
        let pressed = self.pressed_id.take();
        if let Some(ref id) = pressed {
            let prev_state = InteractionState {
                pressed: true,
                ..self.state_for(id, true)
            };
            let next_state = self.state_for(id, true);
            self.animate_control_bg(
                id,
                prev_state,
                next_state,
                ctx,
                DURATION_PRESS,
                Instant::now(),
            );
        }
        if button != MouseButton::Left {
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let Some(hit) = frame.hit_control(pt) else {
            self.refresh_dropdown_open = false;
            self.display_dropdown_open = false;
            self.popup
                .dismiss(&mut self.motion, DASHBOARD_POPUP_NODE_BASE, Instant::now());
            return Vec::new();
        };
        if pressed.as_deref() != Some(hit.automation_id.as_str()) || !hit.is_enabled {
            self.refresh_dropdown_open = false;
            self.display_dropdown_open = false;
            self.popup
                .dismiss(&mut self.motion, DASHBOARD_POPUP_NODE_BASE, Instant::now());
            return Vec::new();
        }

        let id = hit.automation_id.as_str();
        if let Some(idx_str) = id.strip_prefix("Dashboard.RefreshRate.Item.") {
            self.refresh_dropdown_open = false;
            self.popup
                .dismiss(&mut self.motion, DASHBOARD_POPUP_NODE_BASE, Instant::now());
            if let Ok(idx) = idx_str.parse::<usize>()
                && let Some(&hz) = self.snapshot.refresh_rates_hz.get(idx)
                && self.snapshot.selected_refresh_rate_hz != Some(hz)
            {
                return vec![ViewAction::SelectRefreshRateHz(hz)];
            }
            return Vec::new();
        }
        if let Some(idx_str) = id.strip_prefix("Dashboard.DisplaySelector.Item.") {
            self.display_dropdown_open = false;
            self.popup
                .dismiss(&mut self.motion, DASHBOARD_POPUP_NODE_BASE, Instant::now());
            return idx_str
                .parse::<usize>()
                .map(|idx| self.select_display(idx))
                .unwrap_or_default();
        }
        if id == "Dashboard.RefreshRate" {
            self.display_dropdown_open = false;
            if !self.snapshot.refresh_rates_hz.is_empty() {
                self.refresh_dropdown_open = !self.refresh_dropdown_open;
                self.popup.set_open(
                    &mut self.motion,
                    DASHBOARD_POPUP_NODE_BASE,
                    self.refresh_dropdown_open.then_some(POPUP_KEY_REFRESH),
                    Instant::now(),
                );
            }
            return Vec::new();
        }
        if id == "Dashboard.DisplaySelector" {
            self.refresh_dropdown_open = false;
            if self.snapshot.displays.len() > 1 {
                self.display_dropdown_open = !self.display_dropdown_open;
                self.popup.set_open(
                    &mut self.motion,
                    DASHBOARD_POPUP_NODE_BASE,
                    self.display_dropdown_open.then_some(POPUP_KEY_DISPLAY),
                    Instant::now(),
                );
            }
            return Vec::new();
        }
        if self.refresh_dropdown_open || self.display_dropdown_open {
            // Clicking outside an open dropdown dismisses it without activating underlying tiles.
            self.refresh_dropdown_open = false;
            self.display_dropdown_open = false;
            self.popup
                .dismiss(&mut self.motion, DASHBOARD_POPUP_NODE_BASE, Instant::now());
            return Vec::new();
        }
        if id == "BtnClose" {
            return vec![ViewAction::CloseWindow(WindowSurfaceId::Dashboard)];
        }
        if id == ids::BATTERY_DETAILS {
            return vec![ViewAction::OpenWindow(WindowSurfaceId::Battery)];
        }
        if id == "Dashboard.AutoRefresh" {
            return vec![ViewAction::SetAutoRefreshRate(
                !self.snapshot.auto_refresh_enabled,
            )];
        }
        for mode in PowerMode::ALL {
            if id == Self::mode_automation_id(mode) {
                return vec![ViewAction::SetPowerMode(mode)];
            }
        }
        for tile in DASHBOARD_GPU_TILE_ORDER {
            if id == Self::gpu_automation_id(tile) {
                return vec![ViewAction::SetGpuMuxMode(tile)];
            }
        }
        for (surface, _) in DASHBOARD_NAV_GRID {
            if id == Self::nav_automation_id(surface) {
                return vec![ViewAction::OpenWindow(surface)];
            }
        }
        Vec::new()
    }

    fn handle_mouse_wheel(&mut self, pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        if self.refresh_dropdown_open && !self.snapshot.refresh_rates_hz.is_empty() {
            let (win_size, layout) = self.compute_layout(ctx, ctx.max_work_height_dip);
            let popup = self.refresh_popup(&layout, win_size);
            if popup.rect.contains(pt) && popup.max_scroll() > 0.5 {
                return self.popup.scroll_by(&popup, delta_notches);
            }
            self.sync_motion_allowed(ctx);
            self.refresh_dropdown_open = false;
            self.popup
                .dismiss(&mut self.motion, DASHBOARD_POPUP_NODE_BASE, Instant::now());
            return true;
        }
        if self.display_dropdown_open && self.snapshot.displays.len() > 1 {
            let (win_size, layout) = self.compute_layout(ctx, ctx.max_work_height_dip);
            if let Some(dsr) = layout.display_selector_rect {
                let popup = self.display_popup(dsr, win_size, ctx);
                if popup.rect.contains(pt) && popup.max_scroll() > 0.5 {
                    return self.popup.scroll_by(&popup, delta_notches);
                }
            }
            self.sync_motion_allowed(ctx);
            self.display_dropdown_open = false;
            self.popup
                .dismiss(&mut self.motion, DASHBOARD_POPUP_NODE_BASE, Instant::now());
            return true;
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        frame.scroll_by_wheel(&mut self.scroll, pt, delta_notches)
    }

    fn handle_key_down(&mut self, _key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        Vec::new()
    }

    fn poll_pending(&mut self, now: Instant) -> Vec<ViewAction> {
        let _ = self.motion.tick(now);
        let _ = self.odometer.tick(now);
        self.popup
            .clear_settled(&self.motion, DASHBOARD_POPUP_NODE_BASE);
        Vec::new()
    }

    fn next_deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        match (
            self.motion.next_deadline(now),
            self.odometer.next_deadline(now),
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
    fn dashboard_frame_exposes_all_mode_gpu_battery_and_nav_automation_ids() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Dashboard,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let view = DashboardView::new(DashboardSnapshot {
            battery_percent: Some(72),
            battery_power_watts: Some(-14.3),
            power_source: PowerSourceKind::Battery,
            battery_state: BatteryCardState::Discharging,
            update_available: true,
            ..Default::default()
        });
        let frame = view.build_frame(&ctx, 900.0);
        assert_eq!(ctx.spec.width_dip, 500);
        assert!(ctx.spec.show_in_taskbar);
        assert_eq!(ctx.spec.automation_id, "Dashboard.Window");

        for expected in [
            ids::MODE_ECO,
            ids::MODE_QUIET,
            ids::MODE_BALANCED,
            ids::MODE_PERFORMANCE,
            ids::MODE_TURBO,
            ids::BATTERY_DETAILS,
            ids::BATTERY_POWER_VALUE,
            ids::BATTERY_LEVEL_BAR,
            ids::NAV_TUNING,
            ids::NAV_LIGHTING,
            ids::NAV_GAMES,
            ids::NAV_OVERLAY,
            ids::NAV_SETTINGS,
            "BtnClose",
        ] {
            assert!(frame.find_control(expected).is_some(), "missing {expected}");
        }
        assert!(frame.find_control(ids::NAV_FANS).is_none());
        assert_eq!(frame.find_control(ids::NAV_TUNING).unwrap().name, "Tuning");
    }

    #[test]
    fn clicking_mode_tile_nav_button_and_close_emits_typed_actions() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Dashboard,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = DashboardView::default();
        let frame = view.build_frame(&ctx, 900.0);

        let turbo = frame.find_control(ids::MODE_TURBO).unwrap().rect;
        let pt = DipPoint::new(turbo.center_x(), turbo.center_y());
        let _ = view.handle_pointer_down(pt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(pt, MouseButton::Left, &ctx),
            vec![ViewAction::SetPowerMode(PowerMode::Turbo)]
        );

        let tuning = frame.find_control(ids::NAV_TUNING).unwrap().rect;
        let tp = DipPoint::new(tuning.center_x(), tuning.center_y());
        let _ = view.handle_pointer_down(tp, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(tp, MouseButton::Left, &ctx),
            vec![ViewAction::OpenWindow(WindowSurfaceId::ModeSettings)]
        );

        let settings = frame.find_control(ids::NAV_SETTINGS).unwrap().rect;
        let sp = DipPoint::new(settings.center_x(), settings.center_y());
        let _ = view.handle_pointer_down(sp, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(sp, MouseButton::Left, &ctx),
            vec![ViewAction::OpenWindow(WindowSurfaceId::Settings)]
        );

        let close = frame.find_control("BtnClose").unwrap().rect;
        let cp = DipPoint::new(close.center_x(), close.center_y());
        let _ = view.handle_pointer_down(cp, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(cp, MouseButton::Left, &ctx),
            vec![ViewAction::CloseWindow(WindowSurfaceId::Dashboard)]
        );

        // Positive charging power must be explicitly signed (`+12.5 W`).
        let charging = DashboardView::new(DashboardSnapshot {
            battery_percent: Some(65),
            battery_power_watts: Some(12.5),
            power_source: PowerSourceKind::Ac,
            battery_state: BatteryCardState::Charging,
            ..Default::default()
        });
        assert_eq!(
            charging
                .build_frame(&ctx, 900.0)
                .find_control(ids::BATTERY_POWER_VALUE)
                .unwrap()
                .value
                .as_deref(),
            Some("+12.5 W")
        );
    }

    #[test]
    fn refresh_rate_dropdown_opens_selects_and_closes_without_inline_confirm() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Dashboard,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = DashboardView::new(DashboardSnapshot {
            refresh_rates_hz: vec![60, 120, 144, 165, 200, 240, 300],
            selected_refresh_rate_hz: Some(240),
            ..Default::default()
        });
        let frame = view.build_frame(&ctx, 900.0);
        assert!(frame.find_control("Dashboard.KeepRefresh").is_none());
        assert!(frame.find_control("Dashboard.RevertRefresh").is_none());

        // Clicking RefreshRate opens the dropdown DOWNWARD with internal scrolling.
        let combo = frame.find_control("Dashboard.RefreshRate").unwrap().rect;
        let cp = DipPoint::new(combo.center_x(), combo.center_y());
        let _ = view.handle_pointer_down(cp, MouseButton::Left, &ctx);
        assert!(
            view.handle_pointer_up(cp, MouseButton::Left, &ctx)
                .is_empty()
        );
        assert!(view.refresh_dropdown_open);

        let (win_size, layout) = view.compute_layout(&ctx, 900.0);
        let popup = view.refresh_popup(&layout, win_size);
        assert!(
            popup.opens_above,
            "Dashboard refresh dropdown flips upward when all rates fit above without clipping"
        );
        assert!(popup.rect.bottom() <= layout.refresh_combo_rect.y);
        assert_eq!(popup.rect.right(), layout.refresh_combo_rect.right());
        assert_eq!(popup.rect.width, layout.refresh_combo_rect.width);
        assert!(popup.max_scroll() <= 0.5);

        // When all items fit cleanly with no scrollbar, wheel inside popup dismisses cleanly.
        assert!(view.handle_mouse_wheel(
            DipPoint::new(popup.rect.center_x(), popup.rect.center_y()),
            -1.0,
            &ctx,
        ));
        assert!(!view.refresh_dropdown_open);

        // Re-open to verify Escape is a no-op and outside click dismisses.
        let _ = view.handle_pointer_down(cp, MouseButton::Left, &ctx);
        let _ = view.handle_pointer_up(cp, MouseButton::Left, &ctx);
        assert!(view.refresh_dropdown_open);

        // Escape is a no-op across the app; clicking outside dismisses the dropdown.
        assert!(view.handle_key_down(vk::ESCAPE, &ctx).is_empty());
        assert!(view.refresh_dropdown_open);
        let outside = DipPoint::new(10.0, 10.0);
        let _ = view.handle_pointer_down(outside, MouseButton::Left, &ctx);
        let _ = view.handle_pointer_up(outside, MouseButton::Left, &ctx);
        assert!(!view.refresh_dropdown_open);

        // Reopen and pick 60 Hz (index 0).
        let _ = view.handle_pointer_down(cp, MouseButton::Left, &ctx);
        assert!(
            view.handle_pointer_up(cp, MouseButton::Left, &ctx)
                .is_empty()
        );
        let open_frame = view.build_frame(&ctx, 900.0);
        let item0 = open_frame
            .find_control("Dashboard.RefreshRate.Item.0")
            .expect("60 Hz popup item")
            .rect;
        let ip = DipPoint::new(item0.center_x(), item0.center_y());
        let _ = view.handle_pointer_down(ip, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(ip, MouseButton::Left, &ctx),
            vec![ViewAction::SelectRefreshRateHz(60)]
        );
        assert!(!view.refresh_dropdown_open);
    }

    fn display_target(path: &str, internal: bool, hz: u32) -> DisplayTarget {
        let mode = preysense_core::display::DisplayMode {
            width: 2560,
            height: 1600,
            bits_per_pel: 32,
            display_frequency: hz,
            ..Default::default()
        };
        DisplayTarget {
            binding: Some(preysense_core::display::DisplayRouteBinding {
                monitor_path: path.into(),
                source_adapter: 1,
                source_id: u32::from(internal),
                source_name: format!(r"\\.\DISPLAY{}", u32::from(internal) + 1),
                target_adapter: 1,
                target_id: u32::from(internal),
                mode: Some(mode),
            }),
            name: None,
            is_internal: internal,
            gpu_name: Some(if internal { "iGPU" } else { "dGPU" }.into()),
            is_primary: !internal,
            current_rate: hz,
            compatible_rates: vec![60, hz],
            write_block: DisplayWriteBlock::None,
        }
    }

    #[test]
    fn display_selector_defaults_to_internal_and_emits_external_identity() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Dashboard,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let ext_path = r"\\?\DISPLAY#EXT#1#{g}";
        let summary = ActiveDisplaySummary::from_targets(vec![
            display_target(ext_path, false, 144),
            display_target(r"\\?\DISPLAY#INT#2#{g}", true, 240),
        ]);
        let mut snapshot = DashboardSnapshot::default();
        assert_eq!(
            snapshot
                .apply_display_summary(&summary, "internal", None)
                .as_deref(),
            Some("internal")
        );
        assert_eq!(snapshot.selected_display_index, 1);
        assert_eq!(snapshot.active_adapter_name.as_deref(), Some("iGPU"));
        assert_eq!(snapshot.refresh_rates_hz, vec![60, 240]);
        assert_eq!(snapshot.selected_refresh_rate_hz, Some(240));
        assert!(snapshot.show_auto_refresh);

        let mut view = DashboardView::new(snapshot.clone());
        let frame = view.build_frame(&ctx, 900.0);
        let selector = frame.find_control("Dashboard.DisplaySelector").unwrap();
        assert_eq!(
            selector.value.as_deref(),
            Some(ctx.tr(StringKey::Display_BuiltInDisplay))
        );
        let sp = DipPoint::new(selector.rect.center_x(), selector.rect.center_y());
        let _ = view.handle_pointer_down(sp, MouseButton::Left, &ctx);
        let _ = view.handle_pointer_up(sp, MouseButton::Left, &ctx);
        let open = view.build_frame(&ctx, 900.0);
        let item = open
            .find_control("Dashboard.DisplaySelector.Item.0")
            .unwrap();
        assert_eq!(item.name, ctx.tr(StringKey::Display_ExternalMonitor));
        let ip = DipPoint::new(item.rect.center_x(), item.rect.center_y());
        let _ = view.handle_pointer_down(ip, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(ip, MouseButton::Left, &ctx),
            vec![ViewAction::SelectDisplay(ext_path.into())]
        );
        assert_eq!(view.snapshot.refresh_rates_hz, vec![60, 144]);
        assert_eq!(view.snapshot.selected_refresh_rate_hz, Some(144));
        assert!(!view.snapshot.show_auto_refresh);

        view.display_dropdown_open = true;
        assert!(view.handle_key_down(vk::DOWN, &ctx).is_empty());
        assert!(view.handle_key_down(vk::RETURN, &ctx).is_empty());
        assert!(view.handle_key_down(vk::ESCAPE, &ctx).is_empty());
        assert!(view.display_dropdown_open);

        assert_eq!(
            snapshot
                .apply_display_summary(&summary, ext_path, Some(60))
                .as_deref(),
            Some(ext_path)
        );
        assert_eq!(snapshot.selected_refresh_rate_hz, Some(60));
        // A preview for a vanished display is never shown on the fallback panel.
        assert_eq!(
            snapshot
                .apply_display_summary(&summary, "gone", Some(60))
                .as_deref(),
            Some("internal")
        );
        assert_eq!(snapshot.selected_refresh_rate_hz, Some(240));

        let mut shared = summary.targets.clone();
        shared[1].write_block = DisplayWriteBlock::SharedSource;
        let shared = ActiveDisplaySummary::from_targets(shared);
        let _ = snapshot.apply_display_summary(&shared, "internal", Some(60));
        assert!(snapshot.refresh_rates_hz.is_empty());
        assert_eq!(snapshot.selected_refresh_rate_hz, Some(240));
        assert_eq!(
            snapshot.display_block_key(),
            Some(StringKey::Display_SharedSource)
        );
    }

    #[test]
    fn default_dashboard_has_no_fabricated_refresh_rates_and_disabled_controls_ignore_input() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Dashboard,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = DashboardView::new(DashboardSnapshot {
            available_modes: vec![PowerMode::Eco, PowerMode::Quiet, PowerMode::Balanced],
            ..Default::default()
        });
        assert!(view.snapshot.refresh_rates_hz.is_empty());
        assert_eq!(view.snapshot.selected_refresh_rate_hz, None);
        let frame = view.build_frame(&ctx, 900.0);

        // Disabled refresh selector ignores hover, press, and click.
        let rr = frame.find_control("Dashboard.RefreshRate").unwrap();
        assert!(!rr.is_enabled);
        let rpt = DipPoint::new(rr.rect.center_x(), rr.rect.center_y());
        assert!(!view.handle_pointer_move(rpt, &ctx));
        assert!(
            view.handle_pointer_down(rpt, MouseButton::Left, &ctx)
                .is_empty()
        );
        assert!(view.pressed_id.is_none());
        assert!(
            view.handle_pointer_up(rpt, MouseButton::Left, &ctx)
                .is_empty()
        );
        assert!(!view.refresh_dropdown_open);

        // Disabled Turbo mode on battery ignores hover, press, and click.
        let turbo = frame.find_control(ids::MODE_TURBO).unwrap();
        assert!(!turbo.is_enabled);
        let tpt = DipPoint::new(turbo.rect.center_x(), turbo.rect.center_y());
        assert!(!view.handle_pointer_move(tpt, &ctx));
        assert!(
            view.handle_pointer_down(tpt, MouseButton::Left, &ctx)
                .is_empty()
        );
        assert!(view.pressed_id.is_none());
        assert!(
            view.handle_pointer_up(tpt, MouseButton::Left, &ctx)
                .is_empty()
        );
    }

    #[test]
    fn dashboard_unavailable_readings_show_em_dash_and_localizes_all_7_locales() {
        let view = DashboardView::default();
        for locale in Locale::ALL {
            let ctx = ViewContext::new(WindowSurfaceId::Dashboard, ThemeTokens::default(), locale);
            let frame = view.build_frame(&ctx, 900.0);
            let power = frame.find_control(ids::BATTERY_POWER_VALUE).unwrap();
            assert_eq!(power.value.as_deref(), Some(EM_DASH));
            assert!(
                !frame
                    .find_control(ids::NAV_SETTINGS)
                    .unwrap()
                    .name
                    .is_empty()
            );
            let combined = frame.find_control(ids::NAV_TUNING).unwrap();
            assert!(combined.name.contains(ctx.tr(StringKey::Tuning)));
            assert_eq!(combined.name, ctx.tr(StringKey::Tuning));
        }
    }

    #[test]
    fn combined_tuning_fans_nav_spans_two_cells_without_gaps() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Dashboard,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut view = DashboardView::default();
        let frame = view.build_frame(&ctx, 900.0);
        let (_, layout) = view.compute_layout(&ctx, 900.0);
        let gap = SpacingTokens::DASHBOARD_NAV_GAP;
        let combined = frame.find_control(ids::NAV_TUNING).unwrap().rect;
        let lighting = frame.find_control(ids::NAV_LIGHTING).unwrap().rect;
        let games = frame.find_control(ids::NAV_GAMES).unwrap().rect;
        let overlay = frame.find_control(ids::NAV_OVERLAY).unwrap().rect;
        let settings = frame.find_control(ids::NAV_SETTINGS).unwrap().rect;

        assert_eq!(lighting, layout.nav_cells[0]);
        assert_eq!(games, layout.nav_cells[1]);
        assert_eq!(overlay, layout.nav_cells[2]);
        assert_eq!(combined, layout.nav_cells[3]);
        assert_eq!(settings, layout.nav_cells[4]);

        // Row 0: Lighting, Games, Overlay in 3 equal columns.
        assert!((lighting.x - combined.x).abs() < 0.01);
        assert!((lighting.right() + gap - games.x).abs() < 0.01);
        assert!((games.right() + gap - overlay.x).abs() < 0.01);
        assert!((overlay.right() - settings.right()).abs() < 0.01);
        assert!((lighting.width - games.width).abs() < 0.01);
        assert!((games.width - overlay.width).abs() < 0.01);
        assert!((lighting.y - games.y).abs() < 0.01);
        assert!((games.y - overlay.y).abs() < 0.01);

        // Row 1: Tuning and Settings share equal 50/50 width below row 0.
        assert!((combined.width - settings.width).abs() < 0.01);
        assert!((combined.right() + gap - settings.x).abs() < 0.01);
        assert!((lighting.bottom() + gap - combined.y).abs() < 0.01);
        assert!((combined.y - settings.y).abs() < 0.01);

        let tuning_pt = DipPoint::new(combined.center_x(), combined.center_y());
        assert_eq!(
            frame
                .hit_control(tuning_pt)
                .map(|c| c.automation_id.as_str()),
            Some(ids::NAV_TUNING)
        );
        let _ = view.handle_pointer_down(tuning_pt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(tuning_pt, MouseButton::Left, &ctx),
            vec![ViewAction::OpenWindow(WindowSurfaceId::ModeSettings)]
        );

        // Keyboard routing uses the same combined bounds: TAB to Tuning, then Enter.
        let nav_ids = [
            ids::NAV_TUNING,
            ids::NAV_LIGHTING,
            ids::NAV_GAMES,
            ids::NAV_OVERLAY,
            ids::NAV_SETTINGS,
        ];
        assert!(view.handle_key_down(vk::TAB, &ctx).is_empty());
        assert!(view.handle_key_down(vk::RETURN, &ctx).is_empty());
        assert!(view.handle_key_down(vk::ESCAPE, &ctx).is_empty());
        let after_tab = view.build_frame(&ctx, 900.0);
        assert!(after_tab.find_control(ids::NAV_TUNING).is_some());
        for id in nav_ids {
            assert!(after_tab.find_control(id).is_some(), "missing {id}");
        }
    }

    #[test]
    fn cpu_and_gpu_pills_display_live_power_with_em_dash_when_unavailable() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Dashboard,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let view = DashboardView::new(DashboardSnapshot {
            cpu_temp_c: Some(52.0),
            cpu_power_watts: Some(18.4),
            cpu_rpm: Some(1810),
            gpu_temp_c: None,
            gpu_power_watts: None,
            gpu_rpm: Some(1855),
            ..Default::default()
        });
        let frame = view.build_frame(&ctx, 900.0);
        assert_eq!(
            frame
                .find_control("Dashboard.CpuTelemetry")
                .and_then(|c| c.value.as_deref()),
            Some("CPU: 52 °C • 18.4 W • 1810 RPM")
        );
        assert_eq!(
            frame
                .find_control("Dashboard.GpuTelemetry")
                .and_then(|c| c.value.as_deref()),
            Some("GPU: — • — • 1855 RPM")
        );
    }

    #[test]
    fn battery_card_details_pill_is_whole_card_clickable_with_hand_cursor() {
        let mut ctx = ViewContext::new(
            WindowSurfaceId::Dashboard,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        ctx.reduced_motion = true;
        let mut view = DashboardView::new(DashboardSnapshot {
            battery_percent: Some(80),
            battery_power_watts: Some(0.0),
            power_source: PowerSourceKind::Ac,
            ..Default::default()
        });
        let frame = view.build_frame(&ctx, 900.0);
        let card = frame.find_control(ids::BATTERY_DETAILS).unwrap();
        assert_eq!(card.kind, preysense_ui::uia::UiaControlKind::Button);
        let bar = frame.find_control(ids::BATTERY_LEVEL_BAR).unwrap();
        assert!(bar.rect.right() <= card.rect.right());
        assert_eq!(
            crate::views::common::cursor_for_control(card.kind, card.is_enabled),
            preysense_ui::window::CursorKind::Hand
        );

        let main_pt = DipPoint::new(card.rect.x + 24.0, card.rect.center_y());
        assert!(view.handle_pointer_move(main_pt, &ctx));
        let (hov_card, hov_pill, _) =
            battery_card_target_colors(view.state_for(ids::BATTERY_DETAILS, true), &ctx.theme);
        assert_ne!(hov_card, ctx.theme.accent);
        assert_ne!(hov_pill, ctx.theme.accent);
        let pill_pt = DipPoint::new(card.rect.right() - 28.0, card.rect.y + 22.0);
        let _ = view.handle_pointer_down(main_pt, MouseButton::Left, &ctx);
        let (press_card, press_pill, _) =
            battery_card_target_colors(view.state_for(ids::BATTERY_DETAILS, true), &ctx.theme);
        assert_ne!(press_card, ctx.theme.accent);
        assert_ne!(press_pill, ctx.theme.accent);
        assert_eq!(press_pill, ctx.theme.button_second);
        let glass_theme = ThemeTokens::resolve_with_backdrop(
            preysense_contracts::ApplicationTheme::Glass,
            None,
            None,
            true,
            preysense_ui::window::BackdropMode::GlassAcrylic,
        );
        let (glass_hov_card, glass_hov_pill, _) = battery_card_target_colors(
            InteractionState {
                hovered: true,
                ..Default::default()
            },
            &glass_theme,
        );
        let (glass_press_card, glass_press_pill, _) = battery_card_target_colors(
            InteractionState {
                pressed: true,
                ..Default::default()
            },
            &glass_theme,
        );
        assert!(glass_hov_card.a < 64 && glass_hov_pill.a < 64);
        assert!(glass_press_card.a < 64 && glass_press_pill.a < 64);
        assert_eq!(
            view.handle_pointer_up(main_pt, MouseButton::Left, &ctx),
            vec![ViewAction::OpenWindow(WindowSurfaceId::Battery)]
        );
        let _ = view.handle_pointer_down(pill_pt, MouseButton::Left, &ctx);
        assert_eq!(
            view.handle_pointer_up(pill_pt, MouseButton::Left, &ctx),
            vec![ViewAction::OpenWindow(WindowSurfaceId::Battery)]
        );
    }

    #[test]
    #[ignore = "On-demand visual capture of Dashboard into .artifacts/dev/battery-audit"]
    fn capture_dashboard_battery_card_preview() {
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
        let label = std::env::var("DASHBOARD_AUDIT_LABEL").unwrap_or_else(|_| "dashboard".to_string());
        let hover_battery = std::env::var("DASHBOARD_AUDIT_HOVER").is_ok_and(|v| v == "1");
        let theme = ThemeTokens::resolve_with_backdrop(
            preysense_contracts::ApplicationTheme::Graphite,
            None,
            None,
            false,
            BackdropMode::Solid,
        );
        let mut ctx = ViewContext::new(WindowSurfaceId::Dashboard, theme, Locale::EnUs);
        ctx.reduced_motion = true;
        ctx.max_work_height_dip = 1100.0;
        let mut view = DashboardView::new(DashboardSnapshot {
            battery_percent: Some(80),
            battery_power_watts: Some(0.0),
            power_source: PowerSourceKind::Ac,
            cpu_temp_c: Some(52.0),
            cpu_power_watts: Some(18.4),
            cpu_rpm: Some(1810),
            gpu_temp_c: Some(45.0),
            gpu_power_watts: Some(12.3),
            gpu_rpm: Some(1855),
            ..Default::default()
        });
        if hover_battery {
            view.hovered_id = Some(ids::BATTERY_DETAILS.to_string());
        }
        let mut win = NativeViewWindow::new(view, ctx);
        assert!(win.show());
        let hwnd = win.hwnd().expect("dashboard hwnd");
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
