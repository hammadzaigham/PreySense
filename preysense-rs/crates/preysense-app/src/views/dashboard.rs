//! `Dashboard.Window` native view matching `MainWindow.xaml` and `DESIGN.md`:
//! - Compact tray flyout (`Width=500`, `SizeToContent="Height"`, `ShowInTaskbar=true`).
//! - Performance Mode section (Eco/Quiet/Balanced/Performance/Turbo + CPU pill).
//! - GPU Mode section (Auto/Optimus/dGPU/iGPU Only/dGPU Only + GPU pill).
//! - Display section (active adapter pill, display selector, Auto refresh, refresh combo, keep/revert confirmation).
//! - Clickable Battery card (semantic icon, `· XX%`, power source + signed `0.0 W` / `—`, shared `BatteryMeter`).
//! - 3×2 Navigation Grid (`Tuning`, `Fans`, `Lighting`, `Games`, `Overlay`, `Settings` + update dot).

use preysense_contracts::{GpuModeTile, PowerMode, PowerSourceKind, TemperatureUnit};
use preysense_i18n::{EM_DASH, StringKey};
use preysense_ui::controls::{
    BatteryMeter, Button, CompactModeTile, DashboardNavigationGrid, InteractionState, ModeTile,
    ScrollViewState, ThemedIcon,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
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
    pub has_pending_refresh_rate: bool,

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
            has_pending_refresh_rate: false,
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
    refresh_confirm_revert: Option<DipRect>,
    refresh_confirm_keep: Option<DipRect>,
    battery_rect: DipRect,
    nav_rect: DipRect,
    nav_cells: [DipRect; 6],
    scroll_viewport: DipRect,
    content_height: f32,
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
}

impl Default for DashboardView {
    fn default() -> Self {
        Self::new(DashboardSnapshot::default())
    }
}

impl DashboardView {
    pub fn new(snapshot: DashboardSnapshot) -> Self {
        Self {
            snapshot,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
            focused_index: None,
            refresh_dropdown_open: false,
            display_dropdown_open: false,
        }
    }

    pub fn set_snapshot(&mut self, snapshot: DashboardSnapshot) {
        self.snapshot = snapshot;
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
        if self.snapshot.has_pending_refresh_rate {
            disp_inner_h += 8.0 + SpacingTokens::STANDARD_ACTION_HEIGHT;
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
        let mode_gap = 4.0_f32;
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
        dy += SpacingTokens::COMPACT_SELECTION_HEIGHT;
        if self.snapshot.display_status.is_some() {
            dy += 20.0;
        }
        let (refresh_confirm_revert, refresh_confirm_keep) =
            if self.snapshot.has_pending_refresh_rate {
                let row_y = dy + 8.0;
                let bw = 92.0_f32;
                let keep = DipRect::new(
                    display_card.right() - card_pad - bw,
                    row_y,
                    bw,
                    SpacingTokens::STANDARD_ACTION_HEIGHT,
                );
                let rev = DipRect::new(
                    keep.x - 6.0 - bw,
                    row_y,
                    bw,
                    SpacingTokens::STANDARD_ACTION_HEIGHT,
                );
                (Some(rev), Some(keep))
            } else {
                (None, None)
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
                refresh_confirm_revert,
                refresh_confirm_keep,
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

        if let Some(rev) = layout.refresh_confirm_revert {
            frame.controls.push(ControlRecord::button(
                next_id,
                "Dashboard.RevertRefresh",
                ctx.tr(StringKey::Display_RevertRefreshRate),
                rev,
                true,
            ));
            next_id += 1;
        }
        if let Some(keep) = layout.refresh_confirm_keep {
            frame.controls.push(ControlRecord::button(
                next_id,
                "Dashboard.KeepRefresh",
                ctx.tr(StringKey::Display_KeepRefreshRate),
                keep,
                true,
            ));
            next_id += 1;
        }

        frame.controls.push(ControlRecord::button(
            next_id,
            ids::BATTERY_DETAILS,
            ctx.tr(StringKey::Battery_Information),
            layout.battery_rect,
            true,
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
        for (mode, rect) in &layout.mode_rects {
            let id = Self::mode_automation_id(*mode);
            let enabled = self.snapshot.available_modes.contains(mode);
            let tile = ModeTile {
                label: ctx.tr(power_mode_label_key(*mode)).to_string(),
                icon_key: power_mode_icon(*mode),
                selected: self.snapshot.active_mode == *mode,
                state: self.state_for(id, enabled),
                automation_id: id.to_string(),
                tooltip: None,
            };
            tile.draw(canvas, *rect, &ctx.theme, ctx.locale.code())?;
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
            for (tile_kind, rect) in &layout.gpu_rects {
                let id = Self::gpu_automation_id(*tile_kind);
                let enabled = self.snapshot.enabled_gpu_tiles.contains(tile_kind);
                let tile = ModeTile {
                    label: ctx.tr(gpu_tile_label_key(*tile_kind)).to_string(),
                    icon_key: gpu_tile_icon(*tile_kind),
                    selected: self.snapshot.active_gpu_tile == Some(*tile_kind),
                    state: self.state_for(id, enabled),
                    automation_id: id.to_string(),
                    tooltip: None,
                };
                tile.draw(canvas, *rect, &ctx.theme, ctx.locale.code())?;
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
        if let (Some(rev), Some(keep)) =
            (layout.refresh_confirm_revert, layout.refresh_confirm_keep)
        {
            let msg_left = layout.display_card.x + SpacingTokens::CARD_PADDING;
            let msg_r = DipRect::new(
                msg_left,
                rev.y,
                (rev.x - 10.0 - msg_left).max(0.0),
                rev.height,
            );
            draw_wrapped_text(
                canvas,
                msg_r,
                ctx.tr(StringKey::Display_RefreshRateConfirmation),
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::Normal,
                ctx.theme.text_muted,
                ctx,
            )?;
            let mut b_rev = Button::new(
                ctx.tr(StringKey::Display_RevertRefreshRate),
                preysense_ui::controls::ButtonVariant::Standard,
            );
            b_rev.state = self.state_for("Dashboard.RevertRefresh", true);
            b_rev.draw(canvas, rev, &ctx.theme, ctx.locale.code())?;
            let mut b_keep = Button::primary(ctx.tr(StringKey::Display_KeepRefreshRate));
            b_keep.state = self.state_for("Dashboard.KeepRefresh", true);
            b_keep.draw(canvas, keep, &ctx.theme, ctx.locale.code())?;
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
        let pill_rect = DipRect::new(br.right() - 186.0, top_y, 150.0, 22.0);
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

        Ok(())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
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
        if button != MouseButton::Left {
            return Vec::new();
        }
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        self.pressed_id = frame.hit_control(pt).map(|c| c.automation_id.clone());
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

        let id = hit.automation_id.as_str();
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
        if id == "Dashboard.KeepRefresh" {
            return vec![ViewAction::KeepRefreshRate];
        }
        if id == "Dashboard.RevertRefresh" {
            return vec![ViewAction::RevertRefreshRate];
        }
        if id == "Dashboard.RefreshRate" {
            self.refresh_dropdown_open = !self.refresh_dropdown_open;
            if let Some(cur) = self.snapshot.selected_refresh_rate_hz
                && let Some(idx) = self
                    .snapshot
                    .refresh_rates_hz
                    .iter()
                    .position(|&r| r == cur)
            {
                let next_hz = self.snapshot.refresh_rates_hz
                    [(idx + 1) % self.snapshot.refresh_rates_hz.len()];
                return vec![ViewAction::SelectRefreshRateHz(next_hz)];
            }
            return Vec::new();
        }
        if id == "Dashboard.DisplaySelector" && !self.snapshot.displays.is_empty() {
            self.display_dropdown_open = !self.display_dropdown_open;
            let next_idx =
                (self.snapshot.selected_display_index + 1) % self.snapshot.displays.len();
            self.snapshot.selected_display_index = next_idx;
            return vec![ViewAction::SelectDisplay(
                self.snapshot.displays[next_idx].clone(),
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
            vk::ESCAPE => vec![ViewAction::CloseWindow(WindowSurfaceId::Dashboard)],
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
    fn refresh_rate_confirmation_shares_single_compact_row() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Dashboard,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let base = DashboardView::default();
        let pending = DashboardView::new(DashboardSnapshot {
            has_pending_refresh_rate: true,
            display_status: Some("External display".to_owned()),
            ..Default::default()
        });
        let (base_size, _) = base.compute_layout(&ctx, 900.0);
        let (pending_size, layout) = pending.compute_layout(&ctx, 900.0);
        let rev = layout.refresh_confirm_revert.expect("revert rect");
        let keep = layout.refresh_confirm_keep.expect("keep rect");
        assert_eq!(rev.y, keep.y);
        assert_eq!(rev.height, SpacingTokens::STANDARD_ACTION_HEIGHT);
        assert_eq!(keep.height, SpacingTokens::STANDARD_ACTION_HEIGHT);
        assert!(rev.right() < keep.x);
        assert!(rev.y >= layout.refresh_combo_rect.bottom());
        assert!(keep.bottom() <= layout.display_card.bottom());
        assert!(
            pending_size.height - base_size.height <= 64.0,
            "single confirm row should stay compact alongside status text"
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
        }
    }
}
