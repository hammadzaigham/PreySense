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

use super::overlay_settings::{OverlaySettingsView, PopupLayout};
use preysense_contracts::OverlayTheme;
use preysense_i18n::{EM_DASH, StringKey, format_key, format_watts};
use preysense_ui::controls::{
    BatteryMeter, Button, ButtonVariant, LabeledTabSwitcher, RectangularSwitch, SettingSwitchRow,
    ThemedIcon, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, DashboardRenderer, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};
use preysense_ui::window::MouseButton;

use crate::automation_ids;
use crate::throttle_reasons::{
    format_cpu_throttle_reason, format_gpu_throttle_reason, has_unknown_cpu_throttle_bits,
    has_unknown_gpu_throttle_bits,
};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, OverlayMetricSlot,
    create_dormant_renderer, draw_localized_title_bar, finish_uia_root, push_close_button_uia,
    push_uia_node, standard_content_rect,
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

const METRICS: [&str; 11] = [
    "None",
    "Usage",
    "Temperature",
    "Clock",
    "Voltage",
    "Power",
    "Power Limit",
    "PerfCap Reason", // canonical GPU key couples to CPU Throttle Reason
    "Memory",
    "Memory Speed",
    "Fan Speed",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Master,
    Tab(MetricsTab),
    Add,
    Combo(usize),
    Graph(usize),
    Remove(usize),
    Item(usize),
}

struct SlotLayout {
    label: DipRect,
    combo: DipRect,
    graph: DipRect,
    remove: Option<DipRect>,
}
struct Layout {
    power: DipRect,
    toggle_card: DipRect,
    master: DipRect,
    tabs: DipRect,
    panel: DipRect,
    add: DipRect,
    viewport: EditorViewport,
    settings: DipRect,
    removable: bool,
}
impl Layout {
    fn new(bounds: DipRect, count: usize, scroll: f32) -> Self {
        let pad = SpacingTokens::CARD_PADDING;
        let power = standard_content_rect(
            bounds,
            bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 8.0,
            128.0,
        );
        let toggle_card = standard_content_rect(bounds, power.bottom() + 10.0, 48.0);
        let master = DipRect::new(
            toggle_card.x + pad,
            toggle_card.y + 10.0,
            toggle_card.width - pad * 2.0,
            28.0,
        );
        let tabs = standard_content_rect(bounds, toggle_card.bottom() + 10.0, 38.0);
        let top = tabs.bottom() + 10.0;
        let viewport = EditorViewport::with_footer_height(
            bounds,
            top - bounds.y,
            56.0 + count as f32 * 44.0,
            scroll,
            0.0,
        );
        let panel = standard_content_rect(
            bounds,
            top - viewport.scroll.scroll_y,
            viewport.scroll.content_height,
        );
        let add = DipRect::new(panel.right() - pad - 116.0, panel.y + 10.0, 116.0, 32.0);
        // Reuse the standalone settings body below the fixed tabs.
        let origin =
            top - SpacingTokens::TITLE_BAR_HEIGHT - SpacingTokens::WINDOW_CONTENT_MARGIN.top;
        let settings = DipRect::new(
            bounds.x,
            origin,
            bounds.width,
            (bounds.bottom() - origin).max(0.0),
        );
        Self {
            power,
            toggle_card,
            master,
            tabs,
            panel,
            add,
            viewport,
            settings,
            removable: count > 1,
        }
    }

    fn slot(&self, i: usize) -> SlotLayout {
        let pad = SpacingTokens::CARD_PADDING;
        let y = self.panel.y + 59.0 + i as f32 * 44.0;
        let label = DipRect::new(self.panel.x + pad, y, 56.0, 30.0);
        let right = self.panel.right() - pad;
        let remove = self
            .removable
            .then(|| DipRect::new(right - 30.0, y, 30.0, 30.0));
        let graph = DipRect::new(
            remove.map_or(right, |r| r.x - 8.0) - SpacingTokens::SWITCH_WIDTH,
            y + 3.0,
            SpacingTokens::SWITCH_WIDTH,
            SpacingTokens::SWITCH_HEIGHT,
        );
        let combo = DipRect::new(label.right() + 8.0, y, graph.x - label.right() - 16.0, 30.0);
        SlotLayout {
            label,
            combo,
            graph,
            remove,
        }
    }
    fn popup(&self, bounds: DipRect, idx: usize) -> PopupLayout {
        PopupLayout::new(bounds, self.slot(idx).combo, METRICS.len())
    }
}

/// View state for `Overlay.Window` (`MetricsWindow`).
pub struct MetricsView {
    pub title_bar: WindowTitleBar,
    pub hud_flags: OverlayHudFlags,
    pub overlay_enabled: bool,
    pub active_tab: MetricsTab,
    pub live_power: LivePowerSnapshot,
    pub settings: OverlaySettingsView,
    popup: Option<usize>,
    hover: Option<Target>,
    pressed: Option<Target>,
    scroll_y: f32,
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
            settings: OverlaySettingsView::new(),
            popup: None,
            hover: None,
            pressed: None,
            scroll_y: 0.0,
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

    fn layout(&self, bounds: DipRect) -> Layout {
        Layout::new(bounds, self.slots.len(), self.scroll_y)
    }

    fn hit(&self, pt: DipPoint, bounds: DipRect) -> Option<Target> {
        let l = self.layout(bounds);
        if let Some(i) = self.popup {
            return l.popup(bounds, i).hit(pt).map(Target::Item);
        }
        if l.master.contains(pt) {
            return Some(Target::Master);
        }
        if l.tabs.contains(pt) {
            return Some(Target::Tab(if pt.x < l.tabs.center_x() {
                MetricsTab::MetricSlots
            } else {
                MetricsTab::AppearanceAndLayout
            }));
        }
        if self.active_tab != MetricsTab::MetricSlots || !l.viewport.rect.contains(pt) {
            return None;
        }
        if l.add.contains(pt) && self.slots.len() < MAX_OVERLAY_METRIC_SLOTS {
            return Some(Target::Add);
        }
        for (i, slot) in self.slots.iter().enumerate() {
            let row = l.slot(i);
            if row.combo.contains(pt) {
                return Some(Target::Combo(i));
            }
            if row.graph.contains(pt) && metric_supports_graph(&slot.metric_key) {
                return Some(Target::Graph(i));
            }
            if row.remove.is_some_and(|r| r.contains(pt)) {
                return Some(Target::Remove(i));
            }
        }
        None
    }

    fn activate(&mut self, target: Target) {
        match target {
            Target::Master => self.set_overlay_enabled(!self.overlay_enabled),
            Target::Tab(tab) => {
                self.active_tab = tab;
                self.settings.on_hidden();
            }
            Target::Add => {
                self.add_metric_slot("None", false);
            }
            Target::Remove(i) => {
                self.remove_metric_slot(self.slots[i].slot_id);
            }
            Target::Graph(i) => {
                self.slots[i].show_graph = !self.slots[i].show_graph;
                self.pending_actions
                    .push(HwViewAction::SetOverlaySlots(self.slots.clone()));
            }
            Target::Combo(i) => self.popup = Some(i),
            Target::Item(i) => {
                if let Some(slot) = self.popup.take().and_then(|idx| self.slots.get_mut(idx))
                    && slot.metric_key != METRICS[i]
                {
                    slot.metric_key = METRICS[i].to_string();
                    slot.show_graph &= metric_supports_graph(METRICS[i]);
                    self.pending_actions
                        .push(HwViewAction::SetOverlaySlots(self.slots.clone()));
                }
            }
        }
    }

    pub fn has_dedicated_surface(&self) -> bool {
        self.overlay_renderer.has_surface()
    }

    pub fn set_overlay_enabled(&mut self, enabled: bool) {
        if self.overlay_enabled == enabled {
            return;
        }
        self.overlay_enabled = enabled;
        self.pending_actions
            .push(HwViewAction::SetOverlayEnabled(enabled));
    }

    pub fn add_metric_slot(&mut self, metric_key: impl Into<String>, show_graph: bool) -> bool {
        if self.slots.len() >= MAX_OVERLAY_METRIC_SLOTS {
            return false;
        }
        let next_id = self.slots.iter().map(|s| s.slot_id).max().unwrap_or(0) + 1;
        let metric_key = metric_key.into();
        self.slots.push(OverlayMetricSlot {
            slot_id: next_id,
            show_graph: show_graph && metric_supports_graph(&metric_key),
            metric_key,
            enabled: true,
        });
        self.pending_actions
            .push(HwViewAction::SetOverlaySlots(self.slots.clone()));
        true
    }

    pub fn remove_metric_slot(&mut self, slot_id: u32) -> bool {
        if self.slots.len() <= 1 {
            return false;
        }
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
        self.settings.select_theme_name(theme_name)
    }
}

fn metric_supports_graph(metric_key: &str) -> bool {
    !matches!(
        metric_key,
        "None" | "PerfCap" | "PerfCap Reason" | "Throttle Reason"
    )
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
        "PerfCap" | "PerfCap Reason" | "Throttle Reason" => Some(StringKey::PerfCap),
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
        let l = self.layout(DipRect::ZERO);
        let h = match self.active_tab {
            MetricsTab::MetricSlots => {
                l.viewport.rect.y
                    + l.viewport.scroll.content_height
                    + SpacingTokens::WINDOW_CONTENT_MARGIN.bottom
            }
            MetricsTab::AppearanceAndLayout => l.settings.y + self.settings.measure_height_dip(ctx),
        };
        h.min(ctx.max_work_height_dip())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let next = self.hit(pt, bounds);
        let changed = std::mem::replace(&mut self.hover, next) != next;
        (self.active_tab == MetricsTab::AppearanceAndLayout
            && self
                .settings
                .handle_pointer_move(pt, self.layout(bounds).settings, ctx))
            || changed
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
        if self.active_tab == MetricsTab::AppearanceAndLayout
            && self
                .settings
                .handle_pointer_down(pt, button, self.layout(bounds).settings, ctx)
        {
            return true;
        }
        self.pressed = self.hit(pt, bounds);
        self.pressed.is_some() || self.popup.take().is_some()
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
        if let Some(target) = self.pressed.take() {
            if self.hit(pt, bounds) == Some(target) {
                self.activate(target);
            }
            return true;
        }
        self.active_tab == MetricsTab::AppearanceAndLayout
            && self
                .settings
                .handle_pointer_up(pt, button, self.layout(bounds).settings, ctx)
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        let l = self.layout(bounds);
        if self.active_tab == MetricsTab::AppearanceAndLayout {
            return self.settings.handle_mouse_wheel(pt, delta, l.settings, ctx);
        }
        self.pressed = None;
        self.popup.take().is_some() || l.viewport.wheel(pt, delta, &mut self.scroll_y)
    }

    fn handle_key_down(&mut self, vk: u16, ctx: &HwViewContext) -> bool {
        (vk == 0x1b && self.popup.take().is_some()) || self.settings.handle_key_down(vk, ctx)
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        self.pending_actions.extend(self.settings.drain_actions());
        std::mem::take(&mut self.pending_actions)
    }

    fn on_hidden(&mut self) {
        self.settings.on_hidden();
        self.hover = None;
        self.pressed = None;
        self.popup = None;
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
        let layout = self.layout(bounds);
        let power_card = layout.power;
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
        let toggle_card = layout.toggle_card;
        canvas.fill_rounded_rect(toggle_card, RadiiTokens::CARD, theme.card_bg)?;
        let sw = SettingSwitchRow {
            title: ctx.tr(StringKey::Enable_Metrics_Overlay).to_string(),
            icon_key: None,
            warning_tooltip: None,
            switch: RectangularSwitch {
                checked: self.overlay_enabled,
                on_text: None,
                off_text: None,
                state: preysense_ui::controls::InteractionState {
                    hovered: self.hover == Some(Target::Master),
                    pressed: self.pressed == Some(Target::Master),
                    ..Default::default()
                },
                automation_id: "Overlay.CheckEnableOverlay".to_string(),
            },
        };
        sw.draw(canvas, layout.master, theme, loc)?;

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
        tabs.draw(canvas, layout.tabs, theme, loc)?;

        if self.active_tab == MetricsTab::AppearanceAndLayout {
            return self.settings.draw_content(canvas, layout.settings, ctx);
        }
        layout.viewport.draw_scrollbar(canvas, theme)?;
        canvas.push_clip(layout.viewport.rect);
        let panel = layout.panel;
        canvas.fill_rounded_rect(panel, RadiiTokens::CARD, theme.card_bg)?;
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
        add.state.hovered = self.hover == Some(Target::Add);
        add.state.pressed = self.pressed == Some(Target::Add);
        add.draw(canvas, layout.add, theme, loc)?;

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

        for (idx, slot) in self.slots.iter().enumerate() {
            let row = layout.slot(idx);
            let slot_num = (idx + 1).to_string();
            let slot_label = format_key(ctx.locale, StringKey::Slot_0_2, &[&slot_num]);
            let label_color = if slot.metric_key == "None" {
                theme.text_muted
            } else {
                theme.text_secondary
            };
            canvas.draw_text(&slot_label, row.label, &slot_lbl_fmt, label_color, None)?;

            let combo_rect = row.combo;
            let bg = if self.hover == Some(Target::Combo(idx)) {
                theme.button_hover
            } else {
                theme.button_main
            };
            canvas.fill_rounded_rect(combo_rect, RadiiTokens::CONTROL, bg)?;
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
            ThemedIcon::stroke(if self.popup == Some(idx) {
                "Lucide.ChevronUp"
            } else {
                "Lucide.ChevronDown"
            })
            .draw(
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
            let graph_switch = RectangularSwitch {
                checked: slot.show_graph && supports_graph,
                on_text: None,
                off_text: None,
                state: preysense_ui::controls::InteractionState {
                    disabled: !supports_graph,
                    hovered: self.hover == Some(Target::Graph(idx)),
                    pressed: self.pressed == Some(Target::Graph(idx)),
                    ..Default::default()
                },
                automation_id: format!("Overlay.SlotGraph.{idx}"),
            };
            graph_switch.draw(canvas, row.graph, theme, loc)?;

            if let Some(remove) = row.remove {
                let mut remove_btn = Button::new("", ButtonVariant::IconOnly);
                remove_btn.icon_key = Some("Lucide.Minus");
                remove_btn.state.hovered = self.hover == Some(Target::Remove(idx));
                remove_btn.state.pressed = self.pressed == Some(Target::Remove(idx));
                remove_btn.draw(canvas, remove, theme, loc)?;
            }
            if idx + 1 < self.slots.len() {
                super::common::draw_separator(
                    canvas,
                    inner_x,
                    row.label.bottom() + 6.0,
                    inner_w,
                    theme,
                )?;
            }
        }
        canvas.pop_clip();
        if let Some(i) = self.popup
            && let Some(slot) = self.slots.get(i)
        {
            let selected = METRICS.iter().position(|&m| m == slot.metric_key);
            let hovered = if let Some(Target::Item(j)) = self.hover {
                Some(j)
            } else {
                None
            };
            layout
                .popup(bounds, i)
                .draw(canvas, ctx, selected, hovered, |j| {
                    metric_slot_display_label(METRICS[j], ctx)
                })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::overlay_settings::click;
    use super::*;

    #[test]
    fn pointer_edits_slots_disables_unsupported_graphs_and_uses_settings_tab() {
        let mut v = MetricsView::new();
        let ctx = HwViewContext::default();
        let b = DipRect::new(0.0, 0.0, 520.0, v.measure_height_dip(&ctx));
        let l = v.layout(b);
        click(&mut v, b, l.master);
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::SetOverlayEnabled(true)]
        );
        click(&mut v, b, l.add);
        assert_eq!(v.slots.len(), 7);
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::SetOverlaySlots(v.slots.clone())]
        );
        let row = l.slot(0);
        click(&mut v, b, row.graph);
        assert!(v.slots[0].show_graph);
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::SetOverlaySlots(v.slots.clone())]
        );
        for (i, metric) in METRICS.iter().enumerate() {
            click(&mut v, b, row.combo);
            assert_eq!(v.popup, Some(0));
            click(&mut v, b, l.popup(b, 0).row(i));
            assert_eq!(v.popup, None);
            assert_eq!(v.slots[0].metric_key, *metric);
            assert_eq!(
                v.drain_actions(),
                vec![HwViewAction::SetOverlaySlots(v.slots.clone())]
            );
            if matches!(*metric, "None" | "PerfCap Reason") {
                click(&mut v, b, row.graph);
                assert!(!v.slots[0].show_graph);
                assert!(v.drain_actions().is_empty());
            }
        }
        click(&mut v, b, row.remove.unwrap());
        assert_eq!(v.slots.len(), 6);
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::SetOverlaySlots(v.slots.clone())]
        );
        click(
            &mut v,
            b,
            DipRect::new(l.tabs.right() - 15.0, l.tabs.y, 10.0, 20.0),
        );
        assert_eq!(v.active_tab, MetricsTab::AppearanceAndLayout);
        click(&mut v, b, DipRect::new(l.tabs.x, l.tabs.y, 10.0, 20.0));
        assert_eq!(v.active_tab, MetricsTab::MetricSlots);
    }

    #[test]
    fn perfcap_selection_survives_config_normalization() {
        use preysense_config::schema::{OverlayPreferences, OverlaySlot};
        let mut v = MetricsView::new();
        let b = DipRect::new(0.0, 0.0, 520.0, 620.0);
        let l = v.layout(b);
        click(&mut v, b, l.slot(0).combo);
        click(&mut v, b, l.popup(b, 0).row(7));
        let HwViewAction::SetOverlaySlots(slots) = v.drain_actions().remove(0) else {
            panic!("expected slots");
        };
        let key = slots[0].metric_key.clone();
        assert_eq!(
            metric_slot_display_label(&key, &HwViewContext::default()),
            "PerfCap"
        );
        let mut prefs = OverlayPreferences {
            slots: vec![OverlaySlot {
                row: Some(0),
                column: Some(0),
                cpu_metric: key.clone(),
                gpu_metric: key,
                show_graph: false,
            }],
            ..Default::default()
        };
        prefs.normalize_slots();
        assert_eq!(prefs.slots[0].cpu_metric, "Throttle Reason");
        assert_eq!(prefs.slots[0].gpu_metric, "PerfCap Reason");
    }

    #[test]
    fn popup_dismissal_cannot_activate_underlying_remove() {
        let mut v = MetricsView::new();
        let b = DipRect::new(0.0, 0.0, 460.0, 470.0);
        let row = v.layout(b).slot(1);
        click(&mut v, b, row.combo);
        click(&mut v, b, row.remove.unwrap());
        assert!(v.popup.is_none());
        assert!(v.drain_actions().is_empty());
    }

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
