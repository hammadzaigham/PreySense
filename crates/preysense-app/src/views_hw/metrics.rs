//! `Overlay.Window` (`MetricsWindow`) — independent metrics HUD controller
//! (width 520, MinWidth 460, `ShowInTaskbar = true`).
//!
//! Contracts enforced (`DESIGN.md` §3 & §5):
//! - **Completely distinct** from `OverlaySettings.Window` (`overlay_settings.rs`).
//! - Owns its own separate dormant `DashboardRenderer` (NEVER shares a Direct2D
//!   device with the Dashboard). Releases immediately on hide/close.
//! - Click-through, always-on-top, non-activating HUD overlay flags.

use super::overlay_settings::OverlaySettingsView;
use std::time::Instant;

use preysense_contracts::OverlayTheme;
use preysense_i18n::StringKey;
use preysense_ui::controls::{RectangularSwitch, SettingSwitchRow, WindowTitleBar};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{Canvas, DashboardRenderer, RenderError};
use preysense_ui::theme::{RadiiTokens, SpacingTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};
use preysense_ui::window::MouseButton;

use crate::automation_ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, OverlayMetricSlot, create_dormant_renderer,
    dip_rect_to_screen_px, draw_localized_title_bar, finish_uia_root, push_close_button_uia,
    push_uia_node, standard_content_rect,
};

pub const MAX_OVERLAY_METRIC_SLOTS: usize = 8;

/// Active tab inside `MetricsView` (coalesced into a single unified Overlay view).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MetricsTab {
    #[default]
    Unified,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Master,
}

struct Layout {
    toggle_card: DipRect,
    master: DipRect,
    settings: DipRect,
}
impl Layout {
    fn new(bounds: DipRect) -> Self {
        let pad = SpacingTokens::CARD_PADDING;
        let toggle_card = standard_content_rect(
            bounds,
            bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 8.0,
            48.0,
        );
        let master = DipRect::new(
            toggle_card.x + pad,
            toggle_card.y + 10.0,
            toggle_card.width - pad * 2.0,
            28.0,
        );
        let top = toggle_card.bottom() + 8.0;
        // Reuse the standalone Overlay Settings studio directly below the master toggle.
        let origin =
            top - SpacingTokens::TITLE_BAR_HEIGHT - SpacingTokens::WINDOW_CONTENT_MARGIN.top;
        let settings = DipRect::new(
            bounds.x,
            origin,
            bounds.width,
            (bounds.bottom() - origin).max(0.0),
        );
        Self {
            toggle_card,
            master,
            settings,
        }
    }
}

/// View state for `Overlay.Window` (`MetricsWindow`).
pub struct MetricsView {
    pub title_bar: WindowTitleBar,
    pub hud_flags: OverlayHudFlags,
    pub overlay_enabled: bool,
    pub active_tab: MetricsTab,
    pub settings: OverlaySettingsView,
    motion: preysense_ui::motion::MotionEngine,
    hover: Option<Target>,
    pressed: Option<Target>,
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
        let slots: Vec<OverlayMetricSlot> = vec![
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
        .collect();
        let mut settings = OverlaySettingsView::new();
        settings.slots.clone_from(&slots);
        Self {
            title_bar,
            hud_flags: OverlayHudFlags::default(),
            overlay_enabled: false,
            active_tab: MetricsTab::Unified,
            settings,
            motion: preysense_ui::motion::MotionEngine::default(),
            hover: None,
            pressed: None,
            slots,
            live_demand_active: false,
            overlay_renderer: create_dormant_renderer(),
            pending_actions: Vec::new(),
        }
    }

    fn layout(&self, bounds: DipRect) -> Layout {
        Layout::new(bounds)
    }

    fn hit(&self, pt: DipPoint, bounds: DipRect) -> Option<Target> {
        let l = self.layout(bounds);
        l.master.contains(pt).then_some(Target::Master)
    }

    fn activate(&mut self, target: Target) {
        match target {
            Target::Master => self.set_overlay_enabled(!self.overlay_enabled),
        }
    }

    pub fn has_dedicated_surface(&self) -> bool {
        self.overlay_renderer.has_surface()
    }

    fn sync_master_switch_motion(&mut self, ctx: &HwViewContext) {
        let state = preysense_ui::controls::InteractionState {
            hovered: self.hover == Some(Target::Master),
            pressed: self.pressed == Some(Target::Master),
            ..Default::default()
        };
        let sw = RectangularSwitch {
            checked: self.overlay_enabled,
            on_text: None,
            off_text: None,
            state,
            automation_id: String::new(),
        };
        sw.sync_motion(&mut self.motion, 0x4200, &ctx.theme, Instant::now());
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
        self.settings.slots.clone_from(&self.slots);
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
            self.settings.slots.clone_from(&self.slots);
            self.pending_actions
                .push(HwViewAction::SetOverlaySlots(self.slots.clone()));
        }
        removed
    }

    pub fn set_theme_by_name(&mut self, theme_name: &str) -> OverlayTheme {
        self.settings.select_theme_name(theme_name)
    }
}

pub(super) fn metric_supports_graph(metric_key: &str) -> bool {
    !matches!(
        metric_key,
        "None" | "PerfCap" | "PerfCap Reason" | "Throttle Reason"
    )
}

pub(super) fn metric_slot_display_label(metric_key: &str, ctx: &HwViewContext) -> String {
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
        (l.settings.y + self.settings.measure_height_dip(ctx)).min(ctx.max_work_height_dip())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let l = self.layout(bounds);
        if self.settings.handle_pointer_move(pt, l.settings, ctx) {
            return true;
        }
        let next = self.hit(pt, bounds);
        let changed = std::mem::replace(&mut self.hover, next) != next;
        if changed {
            self.sync_master_switch_motion(ctx);
        }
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
        let l = self.layout(bounds);
        if (pt.y >= l.toggle_card.bottom() || self.settings.has_open_popup())
            && self
                .settings
                .handle_pointer_down(pt, button, l.settings, ctx)
        {
            return true;
        }
        self.settings.finish_offset_edit();
        self.pressed = self.hit(pt, bounds);
        self.sync_master_switch_motion(ctx);
        self.pressed.is_some()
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
            self.sync_master_switch_motion(ctx);
            return true;
        }
        self.settings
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
        self.settings.handle_mouse_wheel(pt, delta, l.settings, ctx)
    }

    fn handle_key_down(&mut self, vk: u16, ctx: &HwViewContext) -> bool {
        self.settings.handle_key_down(vk, ctx)
    }

    fn handle_char(&mut self, ch: char) -> bool {
        self.settings.handle_char(ch)
    }

    fn poll_motion(&mut self, now: Instant) -> bool {
        let own = !self.motion.tick(now).is_empty();
        let child = self.settings.poll_motion(now);
        own || child
    }

    fn next_deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        match (self.motion.next_deadline(now), self.settings.next_deadline()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        let actions = self.settings.drain_actions();
        for action in &actions {
            if let HwViewAction::SetOverlaySlots(slots) = action {
                self.slots.clone_from(slots);
            }
        }
        self.pending_actions.extend(actions);
        std::mem::take(&mut self.pending_actions)
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
        self.settings.set_motion_allowed(allowed);
    }

    fn cancel_pointer(&mut self) {
        self.settings.cancel_pointer();
        self.hover = None;
        self.pressed = None;
    }

    fn on_hidden(&mut self) {
        self.settings.finish_offset_edit();
        self.cancel_pointer();
        self.motion.clear_all();
        self.live_demand_active = false;
        self.overlay_renderer.release_all();
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        store.clear();
        let root_id = 2101;
        let mut children = Vec::new();
        let bounds = DipRect::new(
            0.0,
            0.0,
            ctx.dpi.px_to_dip_x(origin_px.width()),
            ctx.dpi.px_to_dip_y(origin_px.height()),
        );
        let layout = self.layout(bounds);
        let screen = |rect| dip_rect_to_screen_px(rect, origin_px, ctx.dpi);
        push_uia_node(
            store,
            root_id,
            &mut children,
            2102,
            "Overlay.CheckEnableOverlay",
            ctx.tr(StringKey::Enable_Metrics_Overlay),
            UiaControlKind::CheckBox,
            screen(layout.master),
            true,
            None,
            Some(self.overlay_enabled),
            None,
            None,
        );
        self.settings.register_children(
            store,
            ctx,
            origin_px,
            layout.settings,
            root_id,
            &mut children,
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

        let layout = self.layout(bounds);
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
        sw.draw_with_motion(canvas, layout.master, theme, loc, &self.motion, 0x4200)?;
        self.settings.draw_content(canvas, layout.settings, ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::super::overlay_settings::click;
    use super::*;

    #[test]
    fn master_toggle_and_embedded_studio_are_coalesced_into_one_view() {
        let mut v = MetricsView::new();
        let ctx = HwViewContext::default();
        let b = DipRect::new(0.0, 0.0, 520.0, v.measure_height_dip(&ctx));
        let l = v.layout(b);
        click(&mut v, b, l.master);
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::SetOverlayEnabled(true)]
        );
        assert_eq!(v.active_tab, MetricsTab::Unified);

        let origin = PxRect::new(100, 200, 620, 1180);
        let mut store = UiaTreeStore::new(Default::default(), 1);
        v.register_uia(&mut store, &ctx, origin);
        assert!(store.get(2102).is_some(), "master toggle present");
        assert!(store.get(2103).is_none(), "redundant tab bar removed");
        let tile = store.get(2220).expect("embedded Design tab tile present");
        let preysense_card = store.get(2232).expect("PreySense card present");
        assert_eq!(tile.parent_id, Some(2101));
        assert!(
            preysense_card.bounds_screen_px.top > origin.top + l.toggle_card.bottom() as i32,
            "studio content sits cleanly beneath master toggle"
        );
        assert!(
            preysense_card.bounds_screen_px.bottom <= tile.bounds_screen_px.top,
            "PreySense card appears first before Studio presets"
        );
        assert!(store.get(2302).is_some(), "PreySense is the default");
        assert!(v.settings.select_studio_preset("01-fps-lite"));
        v.drain_actions();
        v.register_uia(&mut store, &ctx, origin);
        assert!(store.get(2302).is_none());
        let appearance_rect = store.get(2301).unwrap().bounds_screen_px;
        click(
            &mut v,
            b,
            DipRect::new(
                (appearance_rect.left - origin.left) as f32,
                (appearance_rect.top - origin.top) as f32,
                appearance_rect.width() as f32,
                appearance_rect.height() as f32,
            ),
        );
        v.register_uia(&mut store, &ctx, origin);
        assert!(store.get(2328).is_some());
        assert!(store.get(2220).is_none());
        for id in [2330, 2331] {
            let field = store.get(id).unwrap();
            assert_eq!(field.control_type, UiaControlKind::Edit);
            assert_eq!(field.value.as_deref(), Some("0"));
        }
        assert!(!v.handle_key_down(0x09, &ctx));
        let x_rect = store.get(2330).unwrap().bounds_screen_px;
        let x_dip = DipRect::new(
            (x_rect.left - origin.left) as f32,
            (x_rect.top - origin.top) as f32,
            x_rect.width() as f32,
            x_rect.height() as f32,
        );
        click(&mut v, b, x_dip);
        click(&mut v, b, x_dip);
        assert!(v.handle_char('-'));
        assert!(v.handle_char('5'));
        assert!(v.handle_key_down(0x0D, &ctx));
        assert_eq!(v.drain_actions(), [HwViewAction::SetOverlayPositionOffset { x: -5, y: 0 }]);

        // Switching to PreySense reveals the Metrics tab.
        v.settings.switch_to_custom_grid();
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::ApplyCustomOverlayPreset("classic".to_owned())]
        );
        v.register_uia(&mut store, &ctx, origin);
        let metrics_rect = store
            .get(2302)
            .expect("Metrics tab visible for PreySense")
            .bounds_screen_px;
        click(
            &mut v,
            b,
            DipRect::new(
                (metrics_rect.left - origin.left) as f32,
                (metrics_rect.top - origin.top) as f32,
                metrics_rect.width() as f32,
                metrics_rect.height() as f32,
            ),
        );
        v.register_uia(&mut store, &ctx, origin);
        assert!(store.get(2204).is_some());
        assert!(store.get(2220).is_none());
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

        // Unknown theme name falls back to MatchApplication.
        assert_eq!(
            view.set_theme_by_name("NonExistentTheme"),
            OverlayTheme::MatchApplication
        );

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
