//! `Overlay.Window` (`MetricsWindow`) — independent metrics HUD controller &
//! live power view (width 520, MinWidth 460, `ShowInTaskbar = true`).
//!
//! Contracts enforced (`DESIGN.md` §3 & §5):
//! - **Completely distinct** from `OverlaySettings.Window` (`overlay_settings.rs`).
//! - Owns its own separate dormant `DashboardRenderer` (NEVER shares a Direct2D
//!   device with the Dashboard). Releases immediately on hide/close.
//! - Live power formatted with `0.0 W` locale-aware precision (`—` when unavailable).
//! - Collapses `LiveCpuReason` / `LiveGpuReason` when unknown active throttle flags
//!   are present instead of claiming `None` or `Other`.
//! - Click-through, always-on-top, non-activating HUD overlay flags.

use preysense_contracts::OverlayTheme;
use preysense_i18n::{EM_DASH, StringKey, format_key, format_watts};
use preysense_ui::controls::{
    BatteryMeter, Button, ButtonVariant, LabeledTabSwitcher, RectangularSwitch, SettingSwitchRow,
    ThemedIcon, WindowTitleBar,
};
use preysense_ui::dpi::{DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, DashboardRenderer, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};

use crate::automation_ids;
use crate::overlay_settings_state::OverlayAppearanceState;
use crate::throttle_reasons::{
    format_cpu_throttle_reason, format_gpu_throttle_reason, has_unknown_cpu_throttle_bits,
    has_unknown_gpu_throttle_bits,
};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, OverlayHorizontalAnchor, OverlayMetricSlot,
    OverlayOrientation, OverlayVerticalAnchor, create_dormant_renderer, draw_localized_title_bar,
    finish_uia_root, push_close_button_uia, push_uia_node, standard_content_rect,
};

pub const MAX_OVERLAY_METRIC_SLOTS: usize = 8;

/// Active tab inside `MetricsView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MetricsTab {
    #[default]
    MetricSlots,
    AppearanceAndLayout,
}

/// Independent click-through/always-on-top HUD overlay window flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayHudFlags {
    pub click_through: bool,
    pub always_on_top: bool,
    pub activates_on_show: bool,
}

impl Default for OverlayHudFlags {
    fn default() -> Self {
        Self {
            click_through: true,
            always_on_top: true,
            activates_on_show: false,
        }
    }
}

/// Live power snapshot displayed inside `MetricsWindow` (mirrors `MetricsWindow.Power.cs`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LivePowerSnapshot {
    pub cpu_watts: Option<f64>,
    pub cpu_pl1_watts: Option<i32>,
    pub cpu_pl2_watts: Option<i32>,
    pub cpu_throttle_mask: Option<u64>,
    pub gpu_watts: Option<f64>,
    pub gpu_limit_watts: Option<f64>,
    pub gpu_throttle_mask: Option<u64>,
    pub gpu_asleep: bool,
    pub gpu_idle_suppressed: bool,
}

/// Formatted live-power view model keeping unknown throttle reasons collapsed.
#[derive(Debug, Clone, PartialEq)]
pub struct FormattedLivePower {
    pub cpu_power_text: String,
    pub cpu_limits_text: String,
    pub cpu_reason_text: Option<String>,
    pub cpu_fraction: f32,
    pub pl1_marker_fraction: Option<f32>,
    pub gpu_power_text: String,
    pub gpu_limit_text: String,
    pub gpu_reason_text: Option<String>,
    pub gpu_fraction: f32,
}

pub fn format_live_power(snap: LivePowerSnapshot, ctx: &HwViewContext) -> FormattedLivePower {
    let valid_watts = |w: Option<f64>| w.filter(|v| v.is_finite() && *v >= 0.0);
    let cpu = valid_watts(snap.cpu_watts);
    let pl1 = snap.cpu_pl1_watts.filter(|&v| v > 0);
    let pl2 = snap.cpu_pl2_watts.filter(|&v| v > 0);
    let cpu_limits_text = match (pl1, pl2) {
        (Some(a), Some(b)) => format!("PL1 {a} W · PL2 {b} W"),
        (Some(a), None) => format!("PL1 {a} W"),
        (None, Some(b)) => format!("PL2 {b} W"),
        (None, None) => EM_DASH.to_string(),
    };
    let cpu_denom = pl2.or(pl1).map(|v| v as f64);
    let cpu_fraction = match (cpu, cpu_denom) {
        (Some(w), Some(d)) if d > 0.0 => (w / d).clamp(0.0, 1.0) as f32,
        _ => 0.0,
    };
    let pl1_marker_fraction = match (pl1, pl2) {
        (Some(p1), Some(p2)) if p2 > 0 => Some((p1 as f64 / p2 as f64).clamp(0.0, 1.0) as f32),
        _ => None,
    };
    // Collapse CPU reason row if unknown active flags are present (never claim None/Other).
    let cpu_reason_text = match snap.cpu_throttle_mask {
        None => Some(EM_DASH.to_string()),
        Some(mask) if has_unknown_cpu_throttle_bits(mask) => None,
        Some(mask) => Some(format_cpu_throttle_reason(Some(mask))),
    };

    let inactive_gpu = snap.gpu_asleep || snap.gpu_idle_suppressed;
    let gpu = if inactive_gpu {
        None
    } else {
        valid_watts(snap.gpu_watts)
    };
    let gpu_limit = if inactive_gpu {
        None
    } else {
        valid_watts(snap.gpu_limit_watts).filter(|&v| v > 0.0)
    };
    let gpu_limit_text = if snap.gpu_asleep {
        ctx.tr(StringKey::Diag_GpuAsleep).to_string()
    } else if snap.gpu_idle_suppressed {
        ctx.tr(StringKey::Metrics_Gpu_Idle).to_string()
    } else if let Some(lim) = gpu_limit {
        format!(
            "{} {} W",
            ctx.tr(StringKey::Power_Limit),
            lim.round() as i64
        )
    } else {
        EM_DASH.to_string()
    };
    let gpu_fraction = match (gpu, gpu_limit) {
        (Some(w), Some(l)) => (w / l).clamp(0.0, 1.0) as f32,
        _ => 0.0,
    };
    let gpu_reason_text = if inactive_gpu {
        None
    } else {
        match snap.gpu_throttle_mask {
            None => Some(EM_DASH.to_string()),
            Some(mask) if has_unknown_gpu_throttle_bits(mask) => None,
            Some(mask) => Some(format_gpu_throttle_reason(Some(mask))),
        }
    };

    FormattedLivePower {
        cpu_power_text: format_watts(ctx.locale, cpu),
        cpu_limits_text,
        cpu_reason_text,
        cpu_fraction,
        pl1_marker_fraction,
        gpu_power_text: format_watts(ctx.locale, gpu),
        gpu_limit_text,
        gpu_reason_text,
        gpu_fraction,
    }
}

/// View state for `Overlay.Window` (`MetricsWindow`).
pub struct MetricsView {
    pub title_bar: WindowTitleBar,
    pub hud_flags: OverlayHudFlags,
    pub overlay_enabled: bool,
    pub active_tab: MetricsTab,
    pub live_power: LivePowerSnapshot,
    pub appearance: OverlayAppearanceState,
    pub orientation: OverlayOrientation,
    pub horizontal_anchor: OverlayHorizontalAnchor,
    pub vertical_anchor: OverlayVerticalAnchor,
    pub slots: Vec<OverlayMetricSlot>,
    pub live_demand_active: bool,
    /// Separate Direct2D renderer dedicated to the independent Metrics/HUD surface
    /// (never shared with Dashboard; starts dormant with zero GPU allocations).
    overlay_renderer: DashboardRenderer,
    pending_actions: Vec<HwViewAction>,
}

impl core::fmt::Debug for MetricsView {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("MetricsView")
            .field("overlay_enabled", &self.overlay_enabled)
            .field("active_tab", &self.active_tab)
            .field("slots_len", &self.slots.len())
            .field("has_own_surface", &self.overlay_renderer.has_surface())
            .finish()
    }
}

impl Default for MetricsView {
    fn default() -> Self {
        Self::new()
    }
}

impl MetricsView {
    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::overlay::METRICS_WINDOW);
        Self {
            title_bar,
            hud_flags: OverlayHudFlags::default(),
            overlay_enabled: false,
            active_tab: MetricsTab::MetricSlots,
            live_power: LivePowerSnapshot::default(),
            appearance: OverlayAppearanceState::default(),
            orientation: OverlayOrientation::Horizontal,
            horizontal_anchor: OverlayHorizontalAnchor::Left,
            vertical_anchor: OverlayVerticalAnchor::Top,
            slots: vec![
                ("Usage", 1),
                ("Temperature", 2),
                ("Clock", 3),
                ("Voltage", 4),
                ("Power", 5),
                ("Fan Speed", 6),
            ]
            .into_iter()
            .map(|(metric_key, slot_id)| OverlayMetricSlot {
                slot_id,
                metric_key: metric_key.to_string(),
                show_graph: false,
                enabled: true,
            })
            .collect(),
            live_demand_active: false,
            overlay_renderer: create_dormant_renderer(),
            pending_actions: Vec::new(),
        }
    }

    pub fn has_dedicated_surface(&self) -> bool {
        self.overlay_renderer.has_surface()
    }

    pub fn set_overlay_enabled(&mut self, enabled: bool) {
        self.overlay_enabled = enabled;
        self.pending_actions
            .push(HwViewAction::SetOverlayEnabled(enabled));
    }

    pub fn add_metric_slot(&mut self, metric_key: impl Into<String>, show_graph: bool) -> bool {
        if self.slots.len() >= MAX_OVERLAY_METRIC_SLOTS {
            return false;
        }
        let next_id = self.slots.iter().map(|s| s.slot_id).max().unwrap_or(0) + 1;
        self.slots.push(OverlayMetricSlot {
            slot_id: next_id,
            metric_key: metric_key.into(),
            show_graph,
            enabled: true,
        });
        self.pending_actions
            .push(HwViewAction::SetOverlaySlots(self.slots.clone()));
        true
    }

    pub fn remove_metric_slot(&mut self, slot_id: u32) -> bool {
        let before = self.slots.len();
        self.slots.retain(|s| s.slot_id != slot_id);
        let removed = self.slots.len() != before;
        if removed {
            self.pending_actions
                .push(HwViewAction::SetOverlaySlots(self.slots.clone()));
        }
        removed
    }

    pub fn set_theme_by_name(&mut self, theme_name: &str) -> OverlayTheme {
        let theme = OverlayAppearanceState::resolve_theme_name(theme_name);
        self.appearance.set_theme(theme);
        self.pending_actions
            .push(HwViewAction::SetOverlayTheme(theme));
        theme
    }
}

fn metric_supports_graph(metric_key: &str) -> bool {
    !matches!(metric_key, "None" | "PerfCap")
}

fn metric_slot_display_label(metric_key: &str, ctx: &HwViewContext) -> String {
    let key = match metric_key {
        "None" => Some(StringKey::None),
        "Usage" => Some(StringKey::Usage),
        "Temperature" | "CPU_TEMP" | "GPU_TEMP" => Some(StringKey::Temperature),
        "Clock" => Some(StringKey::Clock),
        "Voltage" => Some(StringKey::Voltage),
        "Power" => Some(StringKey::Power),
        "Power Limit" => Some(StringKey::Power_Limit),
        "PerfCap" => Some(StringKey::PerfCap),
        "Memory" | "MEM" => Some(StringKey::Memory),
        "Memory Speed" => Some(StringKey::Memory_Speed),
        "Fan Speed" => Some(StringKey::Fan_Speed),
        _ => None,
    };
    key.map_or_else(|| metric_key.to_string(), |k| ctx.tr(k).to_string())
}

impl HwViewSurface for MetricsView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Metrics
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::Metrics).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let mut h = SpacingTokens::TITLE_BAR_HEIGHT + 8.0;
        h += 128.0 + 10.0; // Live Power card + gap
        h += 48.0 + 10.0; // master toggle card + gap
        h += 38.0 + 10.0; // 2-tab switcher + gap
        h += match self.active_tab {
            MetricsTab::MetricSlots => 52.0 + self.slots.len() as f32 * 44.0 + 4.0,
            MetricsTab::AppearanceAndLayout => 280.0,
        };
        h += 12.0; // bottom margin
        h.min(ctx.max_work_height_dip())
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn on_hidden(&mut self) {
        self.live_demand_active = false;
        self.overlay_renderer.release_all();
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 2101;
        let mut children = Vec::new();
        push_uia_node(
            store,
            root_id,
            &mut children,
            2102,
            "Overlay.CheckEnableOverlay",
            ctx.tr(StringKey::Enable_Metrics_Overlay),
            UiaControlKind::CheckBox,
            origin_px,
            true,
            None,
            Some(self.overlay_enabled),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            2103,
            "Overlay.OverlayTabs",
            ctx.tr(StringKey::Overlay_Metric_Slots),
            UiaControlKind::Tab,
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
            2104,
            "Overlay.ButtonAddColumn",
            ctx.tr(StringKey::Add_Slot),
            UiaControlKind::Button,
            origin_px,
            self.slots.len() < MAX_OVERLAY_METRIC_SLOTS,
            None,
            None,
            None,
            None,
        );
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::overlay::METRICS_WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::overlay::METRICS_WINDOW,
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
            ctx.tr(StringKey::Metrics),
        )?;

        let formatted = format_live_power(self.live_power, ctx);
        let power_card = standard_content_rect(bounds, bar.bottom() + 8.0, 128.0);
        canvas.fill_rounded_rect(power_card, RadiiTokens::CARD, theme.card_bg)?;
        let col_w = (power_card.width - pad * 2.0 - 14.0) * 0.5;
        let sec_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_SECTION,
            TextWeight::SemiBold,
            loc,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        let lbl_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            loc,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        let val_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_TITLE,
            TextWeight::SemiBold,
            loc,
        )
        .with_tabular(true);
        let cap_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::Normal,
            loc,
        )
        .with_align(TextAlign::Trailing, VerticalAlign::Center)
        .with_ellipsis(true);
        let foot_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            loc,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);

        canvas.draw_text(
            ctx.tr(StringKey::Metrics_Live_Power),
            DipRect::new(
                power_card.x + pad,
                power_card.y + 10.0,
                power_card.width - pad * 2.0,
                20.0,
            ),
            &sec_fmt,
            theme.text_primary,
            None,
        )?;

        let row_y = power_card.y + 38.0;
        let val_y = row_y + 18.0;
        let track_y = val_y + 26.0;
        let foot_y = track_y + 14.0;

        // CPU Power meter + subtle 0.65 opacity PL1 marker
        let cpu_x = power_card.x + pad;
        ThemedIcon::stroke("Lucide.Cpu").draw(
            canvas,
            DipRect::new(cpu_x, row_y + 2.0, 12.0, 12.0),
            theme.text_muted,
        )?;
        canvas.draw_text(
            "CPU",
            DipRect::new(cpu_x + 16.0, row_y, 44.0, 16.0),
            &lbl_fmt,
            theme.text_secondary,
            None,
        )?;
        if let Some(ref reason) = formatted.cpu_reason_text {
            canvas.draw_text(
                reason,
                DipRect::new(cpu_x + 56.0, row_y, (col_w - 56.0).max(0.0), 16.0),
                &cap_fmt,
                theme.text_secondary,
                None,
            )?;
        }
        canvas.draw_text(
            &formatted.cpu_power_text,
            DipRect::new(cpu_x, val_y, col_w, 22.0),
            &val_fmt,
            theme.text_primary,
            None,
        )?;
        let cpu_track = DipRect::new(cpu_x, track_y, col_w, 8.0);
        BatteryMeter::draw(
            canvas,
            cpu_track,
            Some(formatted.cpu_fraction * 100.0),
            theme.chart_cpu,
            theme,
        )?;
        if let Some(frac) = formatted.pl1_marker_fraction {
            let mx = cpu_track.x + (cpu_track.width * frac - 1.0).clamp(0.0, cpu_track.width - 2.0);
            canvas.fill_rect(
                DipRect::new(mx, cpu_track.y, 2.0, cpu_track.height),
                theme.text_muted.with_alpha(166), // ~0.65 opacity
            )?;
        }
        canvas.draw_text(
            &formatted.cpu_limits_text,
            DipRect::new(cpu_x, foot_y, col_w, 16.0),
            &foot_fmt,
            theme.text_secondary,
            None,
        )?;

        // GPU Power meter
        let gpu_x = cpu_x + col_w + 14.0;
        ThemedIcon::stroke("Lucide.CircuitBoard").draw(
            canvas,
            DipRect::new(gpu_x, row_y + 2.0, 12.0, 12.0),
            theme.text_muted,
        )?;
        canvas.draw_text(
            "GPU",
            DipRect::new(gpu_x + 16.0, row_y, 44.0, 16.0),
            &lbl_fmt,
            theme.text_secondary,
            None,
        )?;
        if let Some(ref reason) = formatted.gpu_reason_text {
            canvas.draw_text(
                reason,
                DipRect::new(gpu_x + 56.0, row_y, (col_w - 56.0).max(0.0), 16.0),
                &cap_fmt,
                theme.text_secondary,
                None,
            )?;
        }
        canvas.draw_text(
            &formatted.gpu_power_text,
            DipRect::new(gpu_x, val_y, col_w, 22.0),
            &val_fmt,
            theme.text_primary,
            None,
        )?;
        let gpu_track = DipRect::new(gpu_x, track_y, col_w, 8.0);
        BatteryMeter::draw(
            canvas,
            gpu_track,
            Some(formatted.gpu_fraction * 100.0),
            theme.chart_gpu,
            theme,
        )?;
        canvas.draw_text(
            &formatted.gpu_limit_text,
            DipRect::new(gpu_x, foot_y, col_w, 16.0),
            &foot_fmt,
            theme.text_secondary,
            None,
        )?;

        // Master toggle card
        let toggle_card = standard_content_rect(bounds, power_card.bottom() + 10.0, 48.0);
        canvas.fill_rounded_rect(toggle_card, RadiiTokens::CARD, theme.card_bg)?;
        let sw = SettingSwitchRow {
            title: ctx.tr(StringKey::Enable_Metrics_Overlay).to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.overlay_enabled,
                on_text: None,
                off_text: None,
                state: Default::default(),
                automation_id: "Overlay.CheckEnableOverlay".to_string(),
            },
        };
        sw.draw(
            canvas,
            DipRect::new(
                toggle_card.x + pad,
                toggle_card.y + 10.0,
                toggle_card.width - pad * 2.0,
                28.0,
            ),
            theme,
            loc,
        )?;

        // Tab switcher
        let tabs = LabeledTabSwitcher {
            left_text: ctx.tr(StringKey::Overlay_Metric_Slots).to_string(),
            right_text: ctx.tr(StringKey::Overlay_Settings).to_string(),
            left_icon: Some("Lucide.Activity"),
            right_icon: Some("Lucide.SlidersHorizontal"),
            selected_index: usize::from(self.active_tab == MetricsTab::AppearanceAndLayout),
            left_state: Default::default(),
            right_state: Default::default(),
        };
        let tr = standard_content_rect(bounds, toggle_card.bottom() + 10.0, 38.0);
        tabs.draw(canvas, tr, theme, loc)?;

        // Slots / HUD preview panel
        let panel_h = match self.active_tab {
            MetricsTab::MetricSlots => 52.0 + self.slots.len() as f32 * 44.0 + 4.0,
            MetricsTab::AppearanceAndLayout => 280.0,
        };
        let panel = standard_content_rect(bounds, tr.bottom() + 10.0, panel_h);
        canvas.fill_rounded_rect(panel, RadiiTokens::CARD, theme.card_bg)?;
        if self.active_tab == MetricsTab::MetricSlots {
            let inner_x = panel.x + pad;
            let inner_w = panel.width - pad * 2.0;
            canvas.draw_text(
                ctx.tr(StringKey::Overlay_Metric_Slots),
                DipRect::new(inner_x, panel.y + 10.0, (inner_w - 128.0).max(0.0), 32.0),
                &sec_fmt,
                theme.text_primary,
                None,
            )?;
            let mut add = Button::new(ctx.tr(StringKey::Add_Slot), ButtonVariant::Standard);
            add.icon_key = Some("Lucide.Plus");
            add.state.disabled = self.slots.len() >= MAX_OVERLAY_METRIC_SLOTS;
            add.draw(
                canvas,
                DipRect::new(panel.right() - pad - 116.0, panel.y + 10.0, 116.0, 32.0),
                theme,
                loc,
            )?;

            let slot_lbl_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CONTROL,
                TextWeight::SemiBold,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
            let combo_txt_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CONTROL,
                TextWeight::Normal,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);

            let can_remove = self.slots.len() > 1;
            let label_w = 56.0;
            let switch_w = 40.0;
            let remove_w = if can_remove { 30.0 } else { 0.0 };
            let gap = 8.0;
            let combo_w = (inner_w
                - label_w
                - gap
                - gap
                - switch_w
                - if can_remove { gap + remove_w } else { 0.0 })
            .max(120.0);

            for (idx, slot) in self.slots.iter().enumerate() {
                let row_top = panel.y + 52.0 + idx as f32 * 44.0;
                let row_mid_y = row_top + 7.0;
                let slot_num = (idx + 1).to_string();
                let slot_label = format_key(ctx.locale, StringKey::Slot_0_2, &[&slot_num]);
                let label_color = if slot.metric_key == "None" {
                    theme.text_muted
                } else {
                    theme.text_secondary
                };
                canvas.draw_text(
                    &slot_label,
                    DipRect::new(inner_x, row_mid_y, label_w, 30.0),
                    &slot_lbl_fmt,
                    label_color,
                    None,
                )?;

                let combo_x = inner_x + label_w + gap;
                let combo_rect = DipRect::new(combo_x, row_mid_y, combo_w, 30.0);
                canvas.fill_rounded_rect(combo_rect, RadiiTokens::CONTROL, theme.button_main)?;
                let metric_text = metric_slot_display_label(&slot.metric_key, ctx);
                canvas.draw_text(
                    &metric_text,
                    DipRect::new(
                        combo_rect.x + 10.0,
                        combo_rect.y,
                        (combo_rect.width - 34.0).max(0.0),
                        combo_rect.height,
                    ),
                    &combo_txt_fmt,
                    theme.text_primary,
                    None,
                )?;
                ThemedIcon::stroke("Lucide.ChevronDown").draw(
                    canvas,
                    DipRect::new(
                        combo_rect.right() - 20.0,
                        combo_rect.center_y() - 6.0,
                        12.0,
                        12.0,
                    ),
                    theme.text_secondary,
                )?;

                let supports_graph = metric_supports_graph(&slot.metric_key);
                let sw_x = combo_rect.right() + gap;
                let graph_switch = RectangularSwitch {
                    checked: slot.show_graph && supports_graph,
                    on_text: None,
                    off_text: None,
                    state: preysense_ui::controls::InteractionState {
                        disabled: !supports_graph,
                        ..Default::default()
                    },
                    automation_id: format!("Overlay.SlotGraph.{idx}"),
                };
                graph_switch.draw(
                    canvas,
                    DipRect::new(sw_x, row_mid_y + 3.0, switch_w, 24.0),
                    theme,
                    loc,
                )?;

                if can_remove {
                    let rem_x = sw_x + switch_w + gap;
                    let mut remove_btn = Button::new("", ButtonVariant::IconOnly);
                    remove_btn.icon_key = Some("Lucide.Minus");
                    remove_btn.draw(
                        canvas,
                        DipRect::new(rem_x, row_mid_y, remove_w, 30.0),
                        theme,
                        loc,
                    )?;
                }

                if idx + 1 < self.slots.len() {
                    super::common::draw_separator(canvas, inner_x, row_top + 43.0, inner_w, theme)?;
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
    fn metrics_is_distinct_from_overlay_settings_and_collapses_unknown_throttle_bits() {
        let mut view = MetricsView::new();
        assert_eq!(view.spec().width_dip, 520);
        assert_eq!(view.spec().min_width_dip, Some(460));
        assert_eq!(
            view.spec().automation_id,
            automation_ids::overlay::METRICS_WINDOW
        );
        assert_ne!(
            view.spec().automation_id,
            automation_ids::overlay::SETTINGS_WINDOW
        );
        assert!(view.hud_flags.click_through);
        assert!(view.hud_flags.always_on_top);
        assert!(!view.hud_flags.activates_on_show);
        assert!(!view.has_dedicated_surface());

        let ctx = HwViewContext::default();
        let snap = LivePowerSnapshot {
            cpu_watts: Some(45.0),
            cpu_pl1_watts: Some(65),
            cpu_pl2_watts: Some(115),
            cpu_throttle_mask: Some(0x8000), // unknown bit -> collapse row!
            gpu_watts: Some(80.3),
            gpu_limit_watts: Some(115.0),
            gpu_throttle_mask: Some(0x10000), // unknown bit -> collapse row!
            gpu_asleep: false,
            gpu_idle_suppressed: false,
        };
        let fmt = format_live_power(snap, &ctx);
        assert_eq!(fmt.cpu_power_text, "45.0 W");
        assert_eq!(fmt.gpu_power_text, "80.3 W");
        assert_eq!(fmt.cpu_reason_text, None);
        assert_eq!(fmt.gpu_reason_text, None);

        // Unknown theme name falls back to MatchApplication.
        assert_eq!(
            view.set_theme_by_name("NonExistentTheme"),
            OverlayTheme::MatchApplication
        );

        // Localized asleep / idle strings and em dash for unavailable GPU readings.
        let asleep = format_live_power(
            LivePowerSnapshot {
                gpu_asleep: true,
                gpu_watts: Some(12.0),
                ..Default::default()
            },
            &ctx,
        );
        assert_eq!(asleep.gpu_power_text, EM_DASH);
        assert_eq!(asleep.gpu_limit_text, ctx.tr(StringKey::Diag_GpuAsleep));
        assert_eq!(asleep.gpu_reason_text, None);

        view.live_demand_active = true;
        view.on_hidden();
        assert!(!view.live_demand_active);
        assert!(!view.has_dedicated_surface());
    }

    #[test]
    fn enforces_max_8_coupled_metric_slots() {
        let mut view = MetricsView::new();
        while view.slots.len() < MAX_OVERLAY_METRIC_SLOTS {
            assert!(view.add_metric_slot("MEM", false));
        }
        assert!(!view.add_metric_slot("EXTRA", false));
        assert_eq!(view.slots.len(), 8);
    }
}
