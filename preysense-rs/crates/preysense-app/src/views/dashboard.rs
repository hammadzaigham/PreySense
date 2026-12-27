//! `Dashboard.Window` native view matching `MainWindow.xaml` and `DESIGN.md`:
//! - Compact tray flyout (`Width=500`, `SizeToContent="Height"`, `ShowInTaskbar=true`).
//! - Performance Mode section (Eco/Quiet/Balanced/Performance/Turbo + CPU pill).
//! - GPU Mode section (Auto/Optimus/dGPU/iGPU Only/dGPU Only + GPU pill).
//! - Display section (active adapter pill, display selector, Auto refresh, refresh combo, keep/revert confirmation).
//! - Clickable Battery card (semantic icon, `· XX%`, power source + signed `0.0 W` / `—`, shared `BatteryMeter`).
//! - 3×2 Navigation Grid (`Tuning`, `Fans`, `Lighting`, `Games`, `Overlay`, `Settings` + update dot).

use std::time::Instant;

use preysense_contracts::{GpuModeTile, PowerMode, PowerSourceKind, TemperatureUnit};
use preysense_i18n::{EM_DASH, StringKey};
use preysense_ui::controls::{
    BatteryMeter, Button, CompactModeTile, DashboardNavigationGrid, InteractionState, ModeTile,
    ScrollViewState, ThemedIcon,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::motion::{
    AnimatedProperty, DURATION_HOVER, DURATION_POPUP, DURATION_PRESS, DURATION_SELECTION, Easing,
    MotionEngine, TrackKey, client_area_animations_enabled,
};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, Rgba, SpacingTokens, TypographyTokens};
use preysense_ui::window::MouseButton;

use crate::automation_ids::dashboard as ids;
use crate::dashboard_view_state::{DASHBOARD_GPU_TILE_ORDER, DASHBOARD_NAV_GRID};
use crate::formatting::{format_rpm, format_signed_watts, format_temperature};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, draw_scrollbar_if_needed,
    draw_section_header, draw_telemetry_pill, draw_title_bar, draw_wrapped_text, gpu_tile_icon,
    gpu_tile_label_key, power_mode_icon, power_mode_label_key, title_bar_close_record, vk,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryCardState {
    Charging,
    Discharging,
    DischargingOnAc,
    Idle,
    Unavailable,
}

#[derive(Debug, Clone)]
pub struct DashboardSnapshot {
    pub active_mode: PowerMode,
    pub supported_modes: Vec<PowerMode>,
    pub available_modes: Vec<PowerMode>,
    pub cpu_temp_c: Option<f64>,
    pub cpu_rpm: Option<u32>,

    pub show_gpu_mode_section: bool,
    pub active_gpu_tile: Option<GpuModeTile>,
    pub enabled_gpu_tiles: Vec<GpuModeTile>,
    pub gpu_temp_c: Option<f64>,
    pub gpu_rpm: Option<u32>,

    pub active_adapter_name: Option<String>,
    pub displays: Vec<String>,
    pub selected_display_index: usize,
    pub show_auto_refresh: bool,
    pub auto_refresh_enabled: bool,
    pub refresh_rates_hz: Vec<u32>,
    pub selected_refresh_rate_hz: Option<u32>,
    pub display_status: Option<String>,

    pub battery_percent: Option<u8>,
    pub battery_power_watts: Option<f64>,
    pub power_source: PowerSourceKind,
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
            cpu_rpm: None,
            show_gpu_mode_section: true,
            active_gpu_tile: Some(GpuModeTile::Optimus),
            enabled_gpu_tiles: DASHBOARD_GPU_TILE_ORDER.to_vec(),
            gpu_temp_c: None,
            gpu_rpm: None,
            active_adapter_name: None,
            displays: Vec::new(),
            selected_display_index: 0,
            show_auto_refresh: true,
            auto_refresh_enabled: false,
            refresh_rates_hz: vec![60, 165, 240],
            selected_refresh_rate_hz: Some(240),
            display_status: None,
            battery_percent: None,
            battery_power_watts: None,
            power_source: PowerSourceKind::Unknown,
            battery_state: BatteryCardState::Unavailable,
            temperature_unit: TemperatureUnit::Celsius,
            update_available: false,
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
    nav_cells: [DipRect; 6],
    scroll_viewport: DipRect,
    content_height: f32,
}

const TRACK_MODE_INDICATOR: u64 = 0x1001;
const TRACK_GPU_INDICATOR: u64 = 0x1002;
const TRACK_DROPDOWN_REVEAL: u64 = 0x1003;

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
    motion: MotionEngine,
    last_mode: PowerMode,
    last_gpu_tile: Option<GpuModeTile>,
    prev_mode_ul_x: Option<f32>,
    prev_gpu_ul_x: Option<f32>,
}

impl Default for DashboardView {
    fn default() -> Self {
        Self::new(DashboardSnapshot::default())
    }
}

const DROPDOWN_ITEM_HEIGHT: f32 = 30.0;
const DROPDOWN_PAD: f32 = 4.0;

fn dropdown_popup_rect(anchor: DipRect, item_count: usize, window_height: f32) -> DipRect {
    let h = DROPDOWN_PAD * 2.0 + item_count as f32 * DROPDOWN_ITEM_HEIGHT;
    let below_y = anchor.bottom() + 4.0;
    let y = if below_y + h <= window_height - 8.0 {
        below_y
    } else {
        (anchor.y - 4.0 - h).max(SpacingTokens::TITLE_BAR_HEIGHT + 4.0)
    };
    DipRect::new(anchor.x, y, anchor.width, h)
}

fn dropdown_item_rect(popup: DipRect, index: usize) -> DipRect {
    DipRect::new(
        popup.x + DROPDOWN_PAD,
        popup.y + DROPDOWN_PAD + index as f32 * DROPDOWN_ITEM_HEIGHT,
        (popup.width - DROPDOWN_PAD * 2.0).max(0.0),
        DROPDOWN_ITEM_HEIGHT,
    )
}

impl DashboardView {
    fn draw_dropdown_popup(
        &self,
        canvas: &mut Canvas<'_>,
        popup: DipRect,
        items: &[(String, String, bool)],
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        let reveal = self
            .motion
            .current_float(TrackKey::new(
                TRACK_DROPDOWN_REVEAL,
                AnimatedProperty::Height,
            ))
            .unwrap_or(1.0)
            .clamp(0.05, 1.0);
        let vis_h = popup.height * reveal;
        let vis_popup = DipRect::new(popup.x, popup.y, popup.width, vis_h);
        let slide_y = (1.0 - reveal) * -6.0;
        canvas.fill_rounded_rect(vis_popup, RadiiTokens::POPUP, ctx.theme.popup_bg)?;
        canvas.stroke_rounded_rect(vis_popup, RadiiTokens::POPUP, ctx.theme.popup_border, 1.0)?;
        canvas.push_clip(vis_popup);
        let fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_TILE,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_tabular(true)
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        for (i, (id, label, selected)) in items.iter().enumerate() {
            let raw = dropdown_item_rect(popup, i);
            let r = DipRect::new(raw.x, raw.y + slide_y, raw.width, raw.height);
            let hovered = self.hovered_id.as_deref() == Some(id.as_str());
            if hovered || *selected {
                let bg = if hovered {
                    ctx.theme.button_hover
                } else {
                    ctx.theme.elevated_card_bg
                };
                canvas.fill_rounded_rect(r, RadiiTokens::CONTROL, bg)?;
            }
            if *selected {
                canvas.fill_rounded_rect(
                    DipRect::new(r.x + 4.0, r.y + 7.0, 3.0, r.height - 14.0),
                    1.5,
                    ctx.theme.accent,
                )?;
            }
            canvas.draw_text(
                label,
                DipRect::new(r.x + 12.0, r.y, (r.width - 20.0).max(0.0), r.height),
                &fmt,
                if *selected {
                    ctx.theme.text_primary
                } else {
                    ctx.theme.text_secondary
                },
                None,
            )?;
        }
        canvas.pop_clip();
        Ok(())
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
            motion: MotionEngine::default(),
            last_mode,
            last_gpu_tile,
            prev_mode_ul_x: None,
            prev_gpu_ul_x: None,
        }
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
        self.motion
            .set_animations_allowed(!ctx.reduced_motion && client_area_animations_enabled());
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

    #[cfg(test)]
    pub(crate) fn set_refresh_dropdown_open(&mut self, open: bool) {
        self.refresh_dropdown_open = open;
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
            WindowSurfaceId::FanCurve => ids::NAV_FANS,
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
            WindowSurfaceId::FanCurve => "Lucide.Fan",
            WindowSurfaceId::Keyboard => "Lucide.Palette",
            WindowSurfaceId::Games => "Lucide.Gamepad2",
            WindowSurfaceId::Metrics => "Lucide.Activity",
            WindowSurfaceId::Settings => "Lucide.Settings",
            _ => "Lucide.Settings",
        }
    }

    fn nav_label_key(surface: WindowSurfaceId) -> StringKey {
        match surface {
            WindowSurfaceId::ModeSettings => StringKey::Tuning,
            WindowSurfaceId::FanCurve => StringKey::Fans,
            WindowSurfaceId::Keyboard => StringKey::Lighting,
            WindowSurfaceId::Games => StringKey::Games,
            WindowSurfaceId::Metrics => StringKey::Overlay,
            WindowSurfaceId::Settings => StringKey::Settings,
            _ => StringKey::Settings,
        }
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: self.hovered_id.as_deref() == Some(id),
            pressed: self.pressed_id.as_deref() == Some(id),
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
        if self.snapshot.display_status.is_some() {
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
        let nav_grid = DashboardNavigationGrid {
            buttons: core::array::from_fn(|_| Button::dashboard_nav("", "Lucide.Settings")),
        };
        let nav_cells = nav_grid.cell_rects(nav_rect);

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

        if let Some(dsr) = layout.display_selector_rect {
            let cur = self
                .snapshot
                .displays
                .get(self.snapshot.selected_display_index)
                .map(String::as_str)
                .unwrap_or("");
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
            frame.controls.push(
                ControlRecord::button(
                    next_id,
                    "Dashboard.AutoRefresh",
                    ctx.tr(StringKey::Auto),
                    ar,
                    true,
                )
                .with_selected(self.snapshot.auto_refresh_enabled),
            );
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

        let power_text = format_signed_watts(ctx.locale, self.snapshot.battery_power_watts);
        frame.controls.push(ControlRecord::text(
            next_id,
            ids::BATTERY_POWER_VALUE,
            ctx.tr(StringKey::Battery_Power),
            DipRect::new(
                layout.battery_rect.right() - 160.0,
                layout.battery_rect.y + 10.0,
                130.0,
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

        // Push the clickable Battery card last so hovering/clicking anywhere on it
        // (including the AC • 0.0 W pill and progress bar) highlights the whole row.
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
                ctx.tr(Self::nav_label_key(*surface)),
                layout.nav_cells[i],
                true,
            ));
            next_id += 1;
        }

        if self.refresh_dropdown_open && !self.snapshot.refresh_rates_hz.is_empty() {
            let popup = dropdown_popup_rect(
                layout.refresh_combo_rect,
                self.snapshot.refresh_rates_hz.len(),
                win_size.height,
            );
            for (i, &hz) in self.snapshot.refresh_rates_hz.iter().enumerate() {
                frame.controls.push(ControlRecord::button(
                    next_id,
                    format!("Dashboard.RefreshRate.Item.{i}"),
                    format!("{hz} Hz"),
                    dropdown_item_rect(popup, i),
                    true,
                ));
                next_id += 1;
            }
        } else if self.display_dropdown_open
            && let Some(dsr) = layout.display_selector_rect
            && self.snapshot.displays.len() > 1
        {
            let popup = dropdown_popup_rect(dsr, self.snapshot.displays.len(), win_size.height);
            for (i, name) in self.snapshot.displays.iter().enumerate() {
                frame.controls.push(ControlRecord::button(
                    next_id,
                    format!("Dashboard.DisplaySelector.Item.{i}"),
                    name,
                    dropdown_item_rect(popup, i),
                    true,
                ));
                next_id += 1;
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
        let (_, layout) = self.compute_layout(ctx, frame.window_size.height);
        let close_state = self.state_for("BtnClose", true);
        draw_title_bar(
            canvas,
            frame.title_bar_rect,
            "PreySense",
            ctx.app_version,
            close_state,
            ctx,
        )?;

        canvas.push_clip(layout.scroll_viewport);

        // 1. Performance Mode card
        canvas.fill_rounded_rect(layout.perf_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        let cpu_temp = format_temperature(
            self.snapshot.cpu_temp_c,
            self.snapshot.temperature_unit,
            false,
        );
        let cpu_rpm = format_rpm(self.snapshot.cpu_rpm);
        let cpu_pill = format!("CPU: {cpu_temp}  •  {cpu_rpm}");
        draw_section_header(
            canvas,
            layout.perf_header,
            Some("Lucide.Gauge"),
            ctx.tr(StringKey::Performance_Mode),
            Some(&cpu_pill),
            None,
            ctx,
        )?;
        let anim_mode_ul_x = self.motion.current_float(TrackKey::new(
            TRACK_MODE_INDICATOR,
            AnimatedProperty::SelectionUnderline,
        ));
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
                selected && anim_mode_ul_x.is_none(),
            )?;
            if selected {
                active_mode_ul = Some(ModeTile::underline_rect(*rect));
            }
        }
        if let (Some(x), Some(ul)) = (anim_mode_ul_x, active_mode_ul) {
            canvas.fill_rounded_rect(
                DipRect::new(x, ul.y, ul.width, ul.height),
                RadiiTokens::UNDERLINE,
                ctx.theme.accent,
            )?;
        }

        // 2. GPU Mode card
        if let Some(gpu_card) = layout.gpu_card {
            canvas.fill_rounded_rect(gpu_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
            let gpu_temp = format_temperature(
                self.snapshot.gpu_temp_c,
                self.snapshot.temperature_unit,
                false,
            );
            let gpu_rpm = format_rpm(self.snapshot.gpu_rpm);
            let gpu_pill = format!("GPU: {gpu_temp}  •  {gpu_rpm}");
            draw_section_header(
                canvas,
                layout.gpu_header,
                Some("Lucide.CircuitBoard"),
                ctx.tr(StringKey::GPU_Mode),
                Some(&gpu_pill),
                None,
                ctx,
            )?;
            let anim_gpu_ul_x = self.motion.current_float(TrackKey::new(
                TRACK_GPU_INDICATOR,
                AnimatedProperty::SelectionUnderline,
            ));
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
                    selected && anim_gpu_ul_x.is_none(),
                )?;
                if selected {
                    active_gpu_ul = Some(ModeTile::underline_rect(*rect));
                }
            }
            if let (Some(x), Some(ul)) = (anim_gpu_ul_x, active_gpu_ul) {
                canvas.fill_rounded_rect(
                    DipRect::new(x, ul.y, ul.width, ul.height),
                    RadiiTokens::UNDERLINE,
                    ctx.theme.accent,
                )?;
            }
        }

        // 3. Display card
        canvas.fill_rounded_rect(layout.display_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        let adapter_label = self
            .snapshot
            .active_adapter_name
            .as_deref()
            .unwrap_or(EM_DASH);
        draw_section_header(
            canvas,
            layout.display_header,
            Some("Lucide.Monitor"),
            ctx.tr(StringKey::Display),
            Some(adapter_label),
            None,
            ctx,
        )?;
        if let Some(dsr) = layout.display_selector_rect {
            let label = self
                .snapshot
                .displays
                .get(self.snapshot.selected_display_index)
                .map(String::as_str)
                .unwrap_or_else(|| ctx.tr(StringKey::Display_BuiltInDisplay));
            let tile = CompactModeTile {
                label: label.to_string(),
                selected: false,
                state: self.state_for("Dashboard.DisplaySelector", true),
                automation_id: "Dashboard.DisplaySelector".to_string(),
            };
            tile.draw(canvas, dsr, &ctx.theme, ctx.locale.code())?;
        }
        if let Some(ar) = layout.auto_refresh_rect {
            let tile = CompactModeTile {
                label: ctx.tr(StringKey::Auto).to_string(),
                selected: self.snapshot.auto_refresh_enabled,
                state: self.state_for("Dashboard.AutoRefresh", true),
                automation_id: "Dashboard.AutoRefresh".to_string(),
            };
            tile.draw(canvas, ar, &ctx.theme, ctx.locale.code())?;
        }
        let rate_label = self
            .snapshot
            .selected_refresh_rate_hz
            .map(|hz| format!("{hz} Hz"))
            .unwrap_or_else(|| EM_DASH.to_string());
        let combo_bg = if self.hovered_id.as_deref() == Some("Dashboard.RefreshRate") {
            ctx.theme.button_hover
        } else {
            ctx.theme.button_main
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
            layout.refresh_combo_rect,
            &rate_fmt,
            ctx.theme.text_primary,
            None,
        )?;
        ThemedIcon::stroke(if self.refresh_dropdown_open {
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
            ctx.theme.text_secondary,
        )?;
        if let Some(status) = self.snapshot.display_status.as_deref() {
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

        // Pinned clickable Battery card
        let br = layout.battery_rect;
        let batt_bg = if self.hovered_id.as_deref() == Some(ids::BATTERY_DETAILS) {
            ctx.theme.button_hover
        } else {
            ctx.theme.card_bg
        };
        canvas.fill_rounded_rect(br, RadiiTokens::CARD, batt_bg)?;
        let (b_icon, b_color) = self.battery_icon_and_color(ctx);
        let top_y = br.y + SpacingTokens::CARD_PADDING;
        ThemedIcon::stroke(b_icon).draw(
            canvas,
            DipRect::new(br.x + 12.0, top_y + 3.0, 15.0, 15.0),
            b_color,
        )?;
        let pct_str = self
            .snapshot
            .battery_percent
            .map(|p| format!("{}%", p.min(100)))
            .unwrap_or_else(|| EM_DASH.to_string());
        let batt_title = format!("{}  •  {pct_str}", ctx.tr(StringKey::Battery));
        let title_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_SECTION,
            TextWeight::SemiBold,
            ctx.locale.code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        canvas.draw_text(
            &batt_title,
            DipRect::new(br.x + 34.0, top_y, 180.0, 22.0),
            &title_fmt,
            ctx.theme.text_primary,
            None,
        )?;
        let src_label = match self.snapshot.power_source {
            PowerSourceKind::Ac => ctx.tr(StringKey::Battery_AC),
            PowerSourceKind::Battery => ctx.tr(StringKey::Battery),
            PowerSourceKind::Unknown => EM_DASH,
        };
        let watts_label = format_signed_watts(ctx.locale, self.snapshot.battery_power_watts);
        let pill_text = format!("{src_label}  •  {watts_label}");
        let pill_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Medium,
            ctx.locale.code(),
        )
        .with_tabular(true);
        let pill_text_w = canvas
            .measure_text(&pill_text, &pill_fmt, 180.0, 22.0, None)
            .map(|m| m.width)
            .unwrap_or(68.0);
        let pill_w = (pill_text_w + 18.0).clamp(52.0, 180.0);
        let pill_rect = DipRect::new(br.right() - 36.0 - pill_w, top_y, pill_w, 22.0);
        draw_telemetry_pill(canvas, pill_rect, &pill_text, Some(b_color), ctx)?;
        ThemedIcon::stroke("Lucide.ChevronRight").draw(
            canvas,
            DipRect::new(br.right() - 26.0, top_y + 4.0, 14.0, 14.0),
            ctx.theme.text_muted,
        )?;
        let meter_rect = DipRect::new(
            br.x + SpacingTokens::CARD_PADDING,
            br.bottom() - SpacingTokens::CARD_PADDING - 5.0,
            br.width - SpacingTokens::CARD_PADDING * 2.0,
            5.0,
        );
        let meter_fill = match self.snapshot.battery_state {
            BatteryCardState::Charging => ctx.theme.success_text,
            BatteryCardState::DischargingOnAc => ctx.theme.warning_text,
            _ => ctx.theme.control_track_fill,
        };
        BatteryMeter::draw(
            canvas,
            meter_rect,
            self.snapshot.battery_percent.map(|p| p as f32),
            meter_fill,
            &ctx.theme,
        )?;

        // 3×2 Navigation Grid
        let nav_grid = DashboardNavigationGrid {
            buttons: core::array::from_fn(|i| {
                let (surface, _) = DASHBOARD_NAV_GRID[i];
                let id = Self::nav_automation_id(surface);
                let mut b = Button::dashboard_nav(
                    ctx.tr(Self::nav_label_key(surface)),
                    Self::nav_icon(surface),
                );
                b.state = self.state_for(id, true);
                b.automation_id = id.to_string();
                b
            }),
        };
        nav_grid.draw(canvas, layout.nav_rect, &ctx.theme, ctx.locale.code())?;
        if self.snapshot.update_available {
            // Update indicator dot beside Settings label (index 5).
            let settings_cell = layout.nav_cells[5];
            canvas.fill_ellipse(
                DipPoint::new(settings_cell.right() - 12.0, settings_cell.y + 10.0),
                3.0,
                3.0,
                ctx.theme.accent,
            )?;
        }

        if self.refresh_dropdown_open && !self.snapshot.refresh_rates_hz.is_empty() {
            let popup = dropdown_popup_rect(
                layout.refresh_combo_rect,
                self.snapshot.refresh_rates_hz.len(),
                frame.window_size.height,
            );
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
            self.draw_dropdown_popup(canvas, popup, &items, ctx)?;
        } else if self.display_dropdown_open
            && let Some(dsr) = layout.display_selector_rect
            && self.snapshot.displays.len() > 1
        {
            let popup =
                dropdown_popup_rect(dsr, self.snapshot.displays.len(), frame.window_size.height);
            let items: Vec<(String, String, bool)> = self
                .snapshot
                .displays
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    (
                        format!("Dashboard.DisplaySelector.Item.{i}"),
                        name.clone(),
                        self.snapshot.selected_display_index == i,
                    )
                })
                .collect();
            self.draw_dropdown_popup(canvas, popup, &items, ctx)?;
        }

        Ok(())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        self.sync_motion_allowed(ctx);
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let next = frame.hit_control(pt).map(|c| c.automation_id.clone());
        if next != self.hovered_id {
            let now = Instant::now();
            if let Some(prev_id) = self.hovered_id.clone() {
                let prev_state = self.state_for(&prev_id, true);
                let next_state = InteractionState {
                    hovered: false,
                    ..prev_state
                };
                self.animate_control_bg(&prev_id, prev_state, next_state, ctx, DURATION_HOVER, now);
            }
            if let Some(new_id) = next.clone() {
                let prev_state = self.state_for(&new_id, true);
                let next_state = InteractionState {
                    hovered: true,
                    ..prev_state
                };
                self.animate_control_bg(&new_id, prev_state, next_state, ctx, DURATION_HOVER, now);
            }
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
        self.sync_motion_allowed(ctx);
        if button != MouseButton::Left {
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let hit_id = frame.hit_control(pt).map(|c| c.automation_id.clone());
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
            return Vec::new();
        };
        if pressed.as_deref() != Some(hit.automation_id.as_str()) || !hit.is_enabled {
            self.refresh_dropdown_open = false;
            self.display_dropdown_open = false;
            return Vec::new();
        }

        let id = hit.automation_id.as_str();
        if let Some(idx_str) = id.strip_prefix("Dashboard.RefreshRate.Item.") {
            self.refresh_dropdown_open = false;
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
            if let Ok(idx) = idx_str.parse::<usize>()
                && let Some(name) = self.snapshot.displays.get(idx).cloned()
                && self.snapshot.selected_display_index != idx
            {
                self.snapshot.selected_display_index = idx;
                return vec![ViewAction::SelectDisplay(name)];
            }
            return Vec::new();
        }
        if id == "Dashboard.RefreshRate" {
            self.display_dropdown_open = false;
            if !self.snapshot.refresh_rates_hz.is_empty() {
                self.refresh_dropdown_open = !self.refresh_dropdown_open;
                if self.refresh_dropdown_open {
                    self.motion.start_float(
                        TrackKey::new(TRACK_DROPDOWN_REVEAL, AnimatedProperty::Height),
                        0.0,
                        1.0,
                        DURATION_POPUP,
                        Easing::EaseOut,
                        Instant::now(),
                    );
                }
            }
            return Vec::new();
        }
        if id == "Dashboard.DisplaySelector" {
            self.refresh_dropdown_open = false;
            if self.snapshot.displays.len() > 1 {
                self.display_dropdown_open = !self.display_dropdown_open;
                if self.display_dropdown_open {
                    self.motion.start_float(
                        TrackKey::new(TRACK_DROPDOWN_REVEAL, AnimatedProperty::Height),
                        0.0,
                        1.0,
                        DURATION_POPUP,
                        Easing::EaseOut,
                        Instant::now(),
                    );
                }
            }
            return Vec::new();
        }
        if self.refresh_dropdown_open || self.display_dropdown_open {
            // Clicking outside an open dropdown dismisses it without activating underlying tiles.
            self.refresh_dropdown_open = false;
            self.display_dropdown_open = false;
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

    fn handle_mouse_wheel(&mut self, _pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        if let Some(vp) = frame.scroll_viewport {
            self.scroll.viewport_height = vp.height;
            self.scroll.content_height = frame.content_height;
            let prev = self.scroll.scroll_y;
            self.scroll.scroll_by(-delta_notches * 48.0);
            return (self.scroll.scroll_y - prev).abs() > 0.1;
        }
        false
    }

    fn handle_key_down(&mut self, key: u16, ctx: &ViewContext) -> Vec<ViewAction> {
        match key {
            vk::ESCAPE => {
                if self.refresh_dropdown_open || self.display_dropdown_open {
                    self.refresh_dropdown_open = false;
                    self.display_dropdown_open = false;
                    Vec::new()
                } else {
                    vec![ViewAction::CloseWindow(WindowSurfaceId::Dashboard)]
                }
            }
            vk::TAB => {
                let frame = self.build_frame(ctx, ctx.max_work_height_dip);
                let count = frame.controls.len();
                if count > 0 {
                    self.focused_index = Some(match self.focused_index {
                        Some(i) => (i + 1) % count,
                        None => 0,
                    });
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn poll_pending(&mut self, now: Instant) -> Vec<ViewAction> {
        let _ = self.motion.tick(now);
        Vec::new()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.motion.next_deadline(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
            ids::NAV_FANS,
            ids::NAV_LIGHTING,
            ids::NAV_GAMES,
            ids::NAV_OVERLAY,
            ids::NAV_SETTINGS,
            "BtnClose",
        ] {
            assert!(frame.find_control(expected).is_some(), "missing {expected}");
        }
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
        let mut view = DashboardView::default();
        let frame = view.build_frame(&ctx, 900.0);
        assert!(frame.find_control("Dashboard.KeepRefresh").is_none());
        assert!(frame.find_control("Dashboard.RevertRefresh").is_none());

        // Clicking RefreshRate opens the dropdown without changing the rate immediately.
        let combo = frame.find_control("Dashboard.RefreshRate").unwrap().rect;
        let cp = DipPoint::new(combo.center_x(), combo.center_y());
        let _ = view.handle_pointer_down(cp, MouseButton::Left, &ctx);
        assert!(
            view.handle_pointer_up(cp, MouseButton::Left, &ctx)
                .is_empty()
        );
        assert!(view.refresh_dropdown_open);

        // Escape dismisses the dropdown instead of closing the Dashboard.
        assert!(view.handle_key_down(vk::ESCAPE, &ctx).is_empty());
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
        }
    }
}
