//! Single-owner lazy window host manager covering all 20 standalone PreySense windows
//! (9 `NativeViewWindow` Group-1 views + 11 `HwViewWindow` Group-2 views).
//!
//! Guarantees:
//! - Starts completely empty: ZERO HWNDs, Direct2D/DirectWrite factories, WIC caches,
//!   or controller pollers allocated at tray-only startup.
//! - Enforces `WindowCoordinator` lifecycle rules: at most one primary feature subwindow
//!   open alongside Dashboard, Group A (Dashboard + primary) vs. Group B (QuickGaming)
//!   mutual exclusion, and synchronized hide/restore of active subwindows + owned children.
//! - Releases GPU/Direct2D surfaces immediately on `hide` and drops window slots on `close`.

use crate::views::common::{NativeViewWindow, ViewAction, ViewContext, append_actions};
use crate::views::{
    BatteryWindowView, CustomModalView, DashboardView, DiagnosticsWindowView, HotkeysView,
    ModeToastView, PersonalizationView, SettingsWindowView, UpdateWindowView,
};
use crate::views_hw::common::{HwViewAction, HwViewContext};
use crate::views_hw::host::HwViewWindow;
use crate::views_hw::{
    GameConfigView, GameDiscoveryView, GamesLibraryView, KeyboardLightingView,
    LightingSettingsView, MetricsView, NativeEcStageEditorView, QuickGamingView,
    TuningSettingsView, TuningWorkspace,
};
use crate::window_coordinator::{OpenPrimaryOutcome, WindowCoordinator};
use crate::window_specs::{WindowSurfaceId, spec_for};

/// All 20 lazy native window slots.
#[derive(Default)]
pub struct WindowHostManager {
    // Group 1 (`NativeViewWindow`)
    pub dashboard: Option<NativeViewWindow<DashboardView>>,
    pub settings: Option<NativeViewWindow<SettingsWindowView>>,
    pub personalization: Option<NativeViewWindow<PersonalizationView>>,
    pub hotkeys: Option<NativeViewWindow<HotkeysView>>,
    pub custom_modal: Option<NativeViewWindow<CustomModalView>>,
    pub mode_toast: Option<NativeViewWindow<ModeToastView>>,
    pub update: Option<NativeViewWindow<UpdateWindowView>>,
    pub battery: Option<NativeViewWindow<BatteryWindowView>>,
    pub diagnostics: Option<NativeViewWindow<DiagnosticsWindowView>>,

    // Group 2 (`HwViewWindow`)
    pub mode_settings: Option<HwViewWindow<TuningWorkspace>>,
    pub tuning_settings: Option<HwViewWindow<TuningSettingsView>>,
    pub native_ec_stage_editor: Option<HwViewWindow<NativeEcStageEditorView>>,
    pub keyboard: Option<HwViewWindow<KeyboardLightingView>>,
    pub lighting_settings: Option<HwViewWindow<LightingSettingsView>>,
    pub games: Option<HwViewWindow<GamesLibraryView>>,
    pub game_config: Option<HwViewWindow<GameConfigView>>,
    pub game_discovery: Option<HwViewWindow<GameDiscoveryView>>,
    pub quick_gaming: Option<HwViewWindow<QuickGamingView>>,
    pub metrics: Option<HwViewWindow<MetricsView>>,

    /// Child dialogs paired with Dashboard visibility when hidden via `QuickGaming`
    /// or when `active_primary` is `None` (so `WindowCoordinator` does not drop them).
    hidden_paired_children: Vec<WindowSurfaceId>,
}

impl std::fmt::Debug for WindowHostManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowHostManager")
            .field("open_count", &self.open_count())
            .field("any_graphics_surface", &self.any_graphics_surface())
            .finish()
    }
}

impl WindowHostManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open_count(&self) -> usize {
        let g1 = [
            self.dashboard.is_some(),
            self.settings.is_some(),
            self.personalization.is_some(),
            self.hotkeys.is_some(),
            self.custom_modal.is_some(),
            self.mode_toast.is_some(),
            self.update.is_some(),
            self.battery.is_some(),
            self.diagnostics.is_some(),
        ];
        let g2 = [
            self.mode_settings.is_some(),
            self.tuning_settings.is_some(),
            self.native_ec_stage_editor.is_some(),
            self.keyboard.is_some(),
            self.lighting_settings.is_some(),
            self.games.is_some(),
            self.game_config.is_some(),
            self.game_discovery.is_some(),
            self.quick_gaming.is_some(),
            self.metrics.is_some(),
        ];
        g1.into_iter().filter(|&b| b).count() + g2.into_iter().filter(|&b| b).count()
    }

    pub fn any_graphics_surface(&self) -> bool {
        macro_rules! check {
            ($($field:ident),* $(,)?) => {
                false $(|| self.$field.as_ref().is_some_and(|w| w.has_graphics_surface()))*
            };
        }
        check!(
            dashboard,
            settings,
            personalization,
            hotkeys,
            custom_modal,
            mode_toast,
            update,
            battery,
            diagnostics,
            mode_settings,
            tuning_settings,
            native_ec_stage_editor,
            keyboard,
            lighting_settings,
            games,
            game_config,
            game_discovery,
            quick_gaming,
            metrics,
        )
    }

    pub fn is_visible(&self, id: WindowSurfaceId) -> bool {
        match id {
            WindowSurfaceId::Dashboard => self.dashboard.as_ref().is_some_and(|w| w.is_visible()),
            WindowSurfaceId::Settings => self.settings.as_ref().is_some_and(|w| w.is_visible()),
            WindowSurfaceId::Personalization => self
                .personalization
                .as_ref()
                .is_some_and(|w| w.is_visible()),
            WindowSurfaceId::Hotkeys => self.hotkeys.as_ref().is_some_and(|w| w.is_visible()),
            WindowSurfaceId::CustomModalDialog => {
                self.custom_modal.as_ref().is_some_and(|w| w.is_visible())
            }
            WindowSurfaceId::ModeToast => self.mode_toast.as_ref().is_some_and(|w| w.is_visible()),
            WindowSurfaceId::Update => self.update.as_ref().is_some_and(|w| w.is_visible()),
            WindowSurfaceId::Battery => self.battery.as_ref().is_some_and(|w| w.is_visible()),
            WindowSurfaceId::Diagnostics => {
                self.diagnostics.as_ref().is_some_and(|w| w.is_visible())
            }
            WindowSurfaceId::ModeSettings | WindowSurfaceId::FanCurve => {
                self.mode_settings.as_ref().is_some_and(|w| w.is_visible())
            }
            WindowSurfaceId::TuningSettings => self
                .tuning_settings
                .as_ref()
                .is_some_and(|w| w.is_visible()),
            WindowSurfaceId::NativeEcStageEditor => self
                .native_ec_stage_editor
                .as_ref()
                .is_some_and(|w| w.is_visible()),
            WindowSurfaceId::Keyboard => self.keyboard.as_ref().is_some_and(|w| w.is_visible()),
            WindowSurfaceId::LightingSettings => self
                .lighting_settings
                .as_ref()
                .is_some_and(|w| w.is_visible()),
            WindowSurfaceId::Games => self.games.as_ref().is_some_and(|w| w.is_visible()),
            WindowSurfaceId::GameConfig => {
                self.game_config.as_ref().is_some_and(|w| w.is_visible())
            }
            WindowSurfaceId::GameDiscovery => {
                self.game_discovery.as_ref().is_some_and(|w| w.is_visible())
            }
            WindowSurfaceId::QuickGaming => {
                self.quick_gaming.as_ref().is_some_and(|w| w.is_visible())
            }
            WindowSurfaceId::Metrics => self.metrics.as_ref().is_some_and(|w| w.is_visible()),
        }
    }

    /// Returns currently visible child dialogs owned by a primary feature window or Dashboard.
    pub fn visible_owned_children(&self) -> Vec<WindowSurfaceId> {
        const OWNED_CHILDREN: &[WindowSurfaceId] = &[
            WindowSurfaceId::Personalization,
            WindowSurfaceId::Hotkeys,
            WindowSurfaceId::Diagnostics,
            WindowSurfaceId::Update,
            WindowSurfaceId::TuningSettings,
            WindowSurfaceId::NativeEcStageEditor,
            WindowSurfaceId::LightingSettings,
            WindowSurfaceId::GameConfig,
            WindowSurfaceId::GameDiscovery,
            WindowSurfaceId::CustomModalDialog,
        ];
        OWNED_CHILDREN
            .iter()
            .copied()
            .filter(|&id| self.is_visible(id))
            .collect()
    }

    /// Returns the primary feature subwindow that owns `child`, or `None` for Dashboard-owned dialogs.
    fn primary_owner_of(child: WindowSurfaceId) -> Option<WindowSurfaceId> {
        match child {
            WindowSurfaceId::Personalization
            | WindowSurfaceId::Hotkeys
            | WindowSurfaceId::Diagnostics => Some(WindowSurfaceId::Settings),
            WindowSurfaceId::TuningSettings
            | WindowSurfaceId::NativeEcStageEditor => Some(WindowSurfaceId::ModeSettings),
            WindowSurfaceId::LightingSettings => Some(WindowSurfaceId::Keyboard),
            WindowSurfaceId::GameConfig | WindowSurfaceId::GameDiscovery => {
                Some(WindowSurfaceId::Games)
            }
            _ => None,
        }
    }

    fn record_hidden_paired_children(&mut self, children: &[WindowSurfaceId]) {
        for &child in children {
            if !self.hidden_paired_children.contains(&child) {
                self.hidden_paired_children.push(child);
            }
        }
    }

    /// Raises Dashboard along with any already-open primary subwindow and owned child
    /// windows to the foreground (e.g. Predator key / wake activation so companion
    /// windows are never left buried behind an external application).
    pub fn raise_dashboard_and_open_companions(
        &mut self,
        coord: &mut WindowCoordinator,
        view_ctx: impl Fn(WindowSurfaceId) -> ViewContext,
        hw_ctx: impl Fn(WindowSurfaceId) -> HwViewContext,
    ) {
        let already_visible_primary = coord.active_primary().filter(|&id| self.is_visible(id));
        let already_visible_children = self.visible_owned_children();
        self.open_surface(WindowSurfaceId::Dashboard, coord, &view_ctx, &hw_ctx);
        if let Some(primary) = already_visible_primary {
            self.show_surface_raw(primary, &view_ctx, &hw_ctx);
        }
        for child in already_visible_children {
            self.show_surface_raw(child, &view_ctx, &hw_ctx);
        }
    }

    /// Ensures the slot for `id` exists (constructing its view lazily) and displays it,
    /// enforcing `WindowCoordinator` single-primary and Group A/B exclusivity rules.
    pub fn open_surface(
        &mut self,
        id: WindowSurfaceId,
        coord: &mut WindowCoordinator,
        view_ctx: impl Fn(WindowSurfaceId) -> ViewContext,
        hw_ctx: impl Fn(WindowSurfaceId) -> HwViewContext,
    ) {
        let id = if id == WindowSurfaceId::FanCurve {
            WindowSurfaceId::ModeSettings
        } else {
            id
        };
        if id == WindowSurfaceId::Dashboard {
            let (dismiss_quick, restore) = coord.show_dashboard();
            if dismiss_quick {
                self.hide_surface(WindowSurfaceId::QuickGaming);
            }
            self.show_surface_raw(id, &view_ctx, &hw_ctx);
            if let Some(primary) = restore.restore_primary {
                self.show_surface_raw(primary, &view_ctx, &hw_ctx);
            }
            for &child in &restore.restore_children {
                self.show_surface_raw(child, &view_ctx, &hw_ctx);
            }
            for child in std::mem::take(&mut self.hidden_paired_children) {
                if !restore.restore_children.contains(&child) {
                    self.show_surface_raw(child, &view_ctx, &hw_ctx);
                }
            }
            return;
        }

        if id == WindowSurfaceId::QuickGaming {
            let children = self.visible_owned_children();
            let hide_actions = coord.show_quick_gaming();
            self.hide_surface(WindowSurfaceId::Dashboard);
            if let Some(p) = hide_actions.hide_primary {
                self.hide_surface(p);
            }
            self.record_hidden_paired_children(&children);
            for child in children {
                self.hide_surface(child);
            }
            self.show_surface_raw(WindowSurfaceId::QuickGaming, &view_ctx, &hw_ctx);
            return;
        }

        if spec_for(id).is_primary_subwindow {
            match coord.open_primary_subwindow(id, |_| true) {
                OpenPrimaryOutcome::Opened {
                    target,
                    dismissed_quick_gaming,
                    closed_previous,
                    ..
                } => {
                    if dismissed_quick_gaming {
                        self.hide_surface(WindowSurfaceId::QuickGaming);
                        self.show_surface_raw(WindowSurfaceId::Dashboard, &view_ctx, &hw_ctx);
                    }
                    if let Some(prev) = closed_previous {
                        for child in self.visible_owned_children() {
                            if Self::primary_owner_of(child) == Some(prev) {
                                self.close_slot_only(child);
                            }
                        }
                        let mut keep = Vec::new();
                        for child in std::mem::take(&mut self.hidden_paired_children) {
                            if Self::primary_owner_of(child) == Some(prev) {
                                self.close_slot_only(child);
                            } else {
                                keep.push(child);
                            }
                        }
                        self.hidden_paired_children = keep;
                        self.close_slot_only(prev);
                    }
                    self.show_surface_raw(target, &view_ctx, &hw_ctx);
                }
                OpenPrimaryOutcome::CancelledByPrevious { .. } => {}
            }
            return;
        }

        self.hidden_paired_children.retain(|&c| c != id);
        self.show_surface_raw(id, &view_ctx, &hw_ctx);
    }

    /// Ensures the lazy `Keyboard` window slot exists without showing it yet so
    /// cached device hints, zone count, and lighting config can be hydrated before
    /// the HWND is first sized and shown (preventing a visible launch resize).
    pub fn ensure_keyboard_slot(&mut self, ctx: HwViewContext, initial_zone_count: u8) {
        if let Some(w) = self.keyboard.as_mut() {
            w.set_context(ctx);
        } else {
            self.keyboard = Some(HwViewWindow::new(
                KeyboardLightingView::new(initial_zone_count, true),
                ctx,
            ));
        }
    }

    /// Ensures the lazy `Diagnostics` window slot exists without showing it yet so
    /// its initial report can be populated before the HWND is first sized and shown
    /// (preventing an empty flash and post-open resize jump).
    pub fn ensure_diagnostics_slot(&mut self, ctx: ViewContext) {
        if let Some(w) = self.diagnostics.as_mut() {
            w.set_context(ctx);
        } else {
            self.diagnostics = Some(NativeViewWindow::new(DiagnosticsWindowView::default(), ctx));
        }
    }

    /// Ensures the lazy `Settings` window slot exists and is hydrated with the
    /// latest snapshot before its HWND is first sized, shown, and painted.
    pub fn ensure_settings_slot(
        &mut self,
        snapshot: crate::views::settings::SettingsSnapshot,
        ctx: ViewContext,
    ) {
        if let Some(w) = self.settings.as_mut() {
            w.set_context(ctx);
            w.with_view_mut(|v| v.set_snapshot(snapshot));
        } else {
            self.settings = Some(NativeViewWindow::new(
                SettingsWindowView::new(snapshot),
                ctx,
            ));
        }
    }

    fn show_surface_raw(
        &mut self,
        id: WindowSurfaceId,
        view_ctx: &impl Fn(WindowSurfaceId) -> ViewContext,
        hw_ctx: &impl Fn(WindowSurfaceId) -> HwViewContext,
    ) {
        macro_rules! show_g1 {
            ($field:ident, $ctor:expr) => {{
                let ctx = view_ctx(id);
                if let Some(w) = self.$field.as_mut() {
                    w.set_context(ctx);
                    let _ = w.show();
                } else {
                    let mut w = NativeViewWindow::new($ctor, ctx);
                    let _ = w.show();
                    self.$field = Some(w);
                }
            }};
        }
        macro_rules! show_g2 {
            ($field:ident, $ctor:expr) => {{
                let ctx = hw_ctx(id);
                if let Some(w) = self.$field.as_mut() {
                    w.set_context(ctx);
                    let _ = w.show();
                } else {
                    let mut w = HwViewWindow::new($ctor, ctx);
                    let _ = w.show();
                    self.$field = Some(w);
                }
            }};
        }
        match id {
            WindowSurfaceId::Dashboard => show_g1!(dashboard, DashboardView::default()),
            WindowSurfaceId::Settings => show_g1!(settings, SettingsWindowView::default()),
            WindowSurfaceId::Personalization => {
                show_g1!(personalization, PersonalizationView::default())
            }
            WindowSurfaceId::Hotkeys => show_g1!(hotkeys, HotkeysView::default()),
            WindowSurfaceId::CustomModalDialog => {
                show_g1!(custom_modal, CustomModalView::default())
            }
            WindowSurfaceId::ModeToast => show_g1!(mode_toast, ModeToastView::new()),
            WindowSurfaceId::Update => show_g1!(update, UpdateWindowView::default()),
            WindowSurfaceId::Battery => show_g1!(battery, BatteryWindowView::default()),
            WindowSurfaceId::Diagnostics => {
                show_g1!(diagnostics, DiagnosticsWindowView::default())
            }
            WindowSurfaceId::ModeSettings | WindowSurfaceId::FanCurve => {
                show_g2!(mode_settings, TuningWorkspace::new())
            }
            WindowSurfaceId::TuningSettings => {
                show_g2!(tuning_settings, TuningSettingsView::new())
            }
            WindowSurfaceId::NativeEcStageEditor => show_g2!(
                native_ec_stage_editor,
                NativeEcStageEditorView::unavailable()
            ),
            WindowSurfaceId::Keyboard => {
                show_g2!(keyboard, KeyboardLightingView::new(4, true))
            }
            WindowSurfaceId::LightingSettings => {
                show_g2!(lighting_settings, LightingSettingsView::new())
            }
            WindowSurfaceId::Games => show_g2!(games, GamesLibraryView::new()),
            WindowSurfaceId::GameConfig => show_g2!(
                game_config,
                GameConfigView::new("", GameConfigView::default_draft("", ""))
            ),
            WindowSurfaceId::GameDiscovery => {
                show_g2!(game_discovery, GameDiscoveryView::new(false))
            }
            WindowSurfaceId::QuickGaming => show_g2!(quick_gaming, QuickGamingView::new()),
            WindowSurfaceId::Metrics => show_g2!(metrics, MetricsView::new()),
        }
    }

    /// Hides Dashboard together with the active primary subwindow and its owned children,
    /// releasing their GPU/Direct2D surfaces immediately.
    pub fn hide_dashboard(&mut self, coord: &mut WindowCoordinator) {
        let children = self.visible_owned_children();
        let actions = coord.hide_dashboard(&children);
        self.hide_surface(WindowSurfaceId::Dashboard);
        if let Some(primary) = actions.hide_primary {
            self.hide_surface(primary);
        }
        for &child in &actions.hide_children {
            self.hide_surface(child);
        }
        // When `active_primary` is `None`, `WindowCoordinator::hide_dashboard` returns
        // empty `hide_children`; preserve and hide any open child dialogs here so they
        // remain paired with Dashboard visibility and restore cleanly on reopen.
        let unpaired: Vec<WindowSurfaceId> = children
            .into_iter()
            .filter(|c| !actions.hide_children.contains(c))
            .collect();
        self.record_hidden_paired_children(&unpaired);
        for child in unpaired {
            self.hide_surface(child);
        }
    }

    /// Focuses an already-visible, non-exiting window without rebuilding or repainting it.
    pub fn focus_surface(&self, id: WindowSurfaceId) -> bool {
        let id = if id == WindowSurfaceId::FanCurve {
            WindowSurfaceId::ModeSettings
        } else {
            id
        };
        macro_rules! focus_win {
            ($field:ident) => {
                if let Some(w) = self.$field.as_ref()
                    && w.is_visible()
                    && !w.is_exiting()
                    && let Some(hwnd) = w.hwnd()
                {
                    preysense_ui::window::bring_window_to_foreground(hwnd);
                    true
                } else {
                    false
                }
            };
        }
        match id {
            WindowSurfaceId::Dashboard => focus_win!(dashboard),
            WindowSurfaceId::Settings => focus_win!(settings),
            WindowSurfaceId::Personalization => focus_win!(personalization),
            WindowSurfaceId::Hotkeys => focus_win!(hotkeys),
            WindowSurfaceId::CustomModalDialog => focus_win!(custom_modal),
            WindowSurfaceId::ModeToast => false,
            WindowSurfaceId::Update => focus_win!(update),
            WindowSurfaceId::Battery => focus_win!(battery),
            WindowSurfaceId::Diagnostics => focus_win!(diagnostics),
            WindowSurfaceId::ModeSettings | WindowSurfaceId::FanCurve => focus_win!(mode_settings),
            WindowSurfaceId::TuningSettings => focus_win!(tuning_settings),
            WindowSurfaceId::NativeEcStageEditor => focus_win!(native_ec_stage_editor),
            WindowSurfaceId::Keyboard => focus_win!(keyboard),
            WindowSurfaceId::LightingSettings => focus_win!(lighting_settings),
            WindowSurfaceId::Games => focus_win!(games),
            WindowSurfaceId::GameConfig => focus_win!(game_config),
            WindowSurfaceId::GameDiscovery => focus_win!(game_discovery),
            WindowSurfaceId::QuickGaming => focus_win!(quick_gaming),
            WindowSurfaceId::Metrics => focus_win!(metrics),
        }
    }

    /// Hides a single window and releases its graphics surface without destroying its view state.
    pub fn hide_surface(&mut self, id: WindowSurfaceId) {
        let id = if id == WindowSurfaceId::FanCurve {
            WindowSurfaceId::ModeSettings
        } else {
            id
        };
        macro_rules! hide {
            ($field:ident) => {
                if let Some(w) = self.$field.as_mut() {
                    w.hide();
                }
            };
        }
        match id {
            WindowSurfaceId::Dashboard => hide!(dashboard),
            WindowSurfaceId::Settings => hide!(settings),
            WindowSurfaceId::Personalization => hide!(personalization),
            WindowSurfaceId::Hotkeys => hide!(hotkeys),
            WindowSurfaceId::CustomModalDialog => hide!(custom_modal),
            WindowSurfaceId::ModeToast => hide!(mode_toast),
            WindowSurfaceId::Update => hide!(update),
            WindowSurfaceId::Battery => hide!(battery),
            WindowSurfaceId::Diagnostics => hide!(diagnostics),
            WindowSurfaceId::ModeSettings | WindowSurfaceId::FanCurve => hide!(mode_settings),
            WindowSurfaceId::TuningSettings => hide!(tuning_settings),
            WindowSurfaceId::NativeEcStageEditor => hide!(native_ec_stage_editor),
            WindowSurfaceId::Keyboard => hide!(keyboard),
            WindowSurfaceId::LightingSettings => hide!(lighting_settings),
            WindowSurfaceId::Games => hide!(games),
            WindowSurfaceId::GameConfig => hide!(game_config),
            WindowSurfaceId::GameDiscovery => hide!(game_discovery),
            WindowSurfaceId::QuickGaming => hide!(quick_gaming),
            WindowSurfaceId::Metrics => hide!(metrics),
        }
    }

    /// Closes and drops a window slot completely, freeing HWND, GPU, and view state.
    pub fn close_surface(&mut self, id: WindowSurfaceId, coord: &mut WindowCoordinator) {
        let id = if id == WindowSurfaceId::FanCurve {
            WindowSurfaceId::ModeSettings
        } else {
            id
        };
        self.hidden_paired_children.retain(|&c| c != id);
        if spec_for(id).is_primary_subwindow {
            let mut keep = Vec::new();
            for child in std::mem::take(&mut self.hidden_paired_children) {
                if Self::primary_owner_of(child) == Some(id) {
                    self.close_slot_only(child);
                } else {
                    keep.push(child);
                }
            }
            self.hidden_paired_children = keep;
        }
        self.close_slot_only(id);
        if id == WindowSurfaceId::QuickGaming {
            coord.hide_quick_gaming();
        } else if spec_for(id).is_primary_subwindow {
            coord.notify_primary_closed(id);
        }
    }

    fn close_slot_only(&mut self, id: WindowSurfaceId) {
        macro_rules! close {
            ($field:ident) => {
                if let Some(mut w) = self.$field.take() {
                    w.close();
                }
            };
        }
        match id {
            WindowSurfaceId::Dashboard => close!(dashboard),
            WindowSurfaceId::Settings => close!(settings),
            WindowSurfaceId::Personalization => close!(personalization),
            WindowSurfaceId::Hotkeys => close!(hotkeys),
            WindowSurfaceId::CustomModalDialog => close!(custom_modal),
            WindowSurfaceId::ModeToast => close!(mode_toast),
            WindowSurfaceId::Update => close!(update),
            WindowSurfaceId::Battery => close!(battery),
            WindowSurfaceId::Diagnostics => close!(diagnostics),
            WindowSurfaceId::ModeSettings | WindowSurfaceId::FanCurve => close!(mode_settings),
            WindowSurfaceId::TuningSettings => close!(tuning_settings),
            WindowSurfaceId::NativeEcStageEditor => close!(native_ec_stage_editor),
            WindowSurfaceId::Keyboard => close!(keyboard),
            WindowSurfaceId::LightingSettings => close!(lighting_settings),
            WindowSurfaceId::Games => close!(games),
            WindowSurfaceId::GameConfig => close!(game_config),
            WindowSurfaceId::GameDiscovery => close!(game_discovery),
            WindowSurfaceId::QuickGaming => close!(quick_gaming),
            WindowSurfaceId::Metrics => close!(metrics),
        }
    }

    /// Refreshes theme/locale/DPI contexts on every currently open window slot.
    pub fn refresh_open_contexts(
        &self,
        view_ctx: impl Fn(WindowSurfaceId) -> ViewContext,
        hw_ctx: impl Fn(WindowSurfaceId) -> HwViewContext,
    ) {
        macro_rules! sync_g1 {
            ($field:ident, $id:expr) => {
                if let Some(w) = self.$field.as_ref() {
                    w.set_context(view_ctx($id));
                }
            };
        }
        macro_rules! sync_g2 {
            ($field:ident, $id:expr) => {
                if let Some(w) = self.$field.as_ref() {
                    w.set_context(hw_ctx($id));
                }
            };
        }
        sync_g1!(dashboard, WindowSurfaceId::Dashboard);
        sync_g1!(settings, WindowSurfaceId::Settings);
        sync_g1!(personalization, WindowSurfaceId::Personalization);
        sync_g1!(hotkeys, WindowSurfaceId::Hotkeys);
        sync_g1!(custom_modal, WindowSurfaceId::CustomModalDialog);
        sync_g1!(mode_toast, WindowSurfaceId::ModeToast);
        sync_g1!(update, WindowSurfaceId::Update);
        sync_g1!(battery, WindowSurfaceId::Battery);
        sync_g1!(diagnostics, WindowSurfaceId::Diagnostics);
        sync_g2!(mode_settings, WindowSurfaceId::ModeSettings);
        sync_g2!(tuning_settings, WindowSurfaceId::TuningSettings);
        sync_g2!(native_ec_stage_editor, WindowSurfaceId::NativeEcStageEditor);
        sync_g2!(keyboard, WindowSurfaceId::Keyboard);
        sync_g2!(lighting_settings, WindowSurfaceId::LightingSettings);
        sync_g2!(games, WindowSurfaceId::Games);
        sync_g2!(game_config, WindowSurfaceId::GameConfig);
        sync_g2!(game_discovery, WindowSurfaceId::GameDiscovery);
        sync_g2!(quick_gaming, WindowSurfaceId::QuickGaming);
        sync_g2!(metrics, WindowSurfaceId::Metrics);
    }

    /// Propagates the user's Reduced Motion setting to all currently instantiated Group-2 windows
    /// (Group-1 windows receive it via `ViewContext::reduced_motion`).
    pub fn set_reduced_motion_group2(&self, enabled: bool) {
        macro_rules! rm_g2 {
            ($($field:ident),* $(,)?) => {
                $(if let Some(w) = self.$field.as_ref() { w.set_reduced_motion(enabled); })*
            };
        }
        rm_g2!(
            mode_settings,
            tuning_settings,
            native_ec_stage_editor,
            keyboard,
            lighting_settings,
            games,
            game_config,
            game_discovery,
            quick_gaming,
            metrics,
        );
    }

    /// Drains queued typed actions from every open Group-1 and Group-2 window.
    pub fn drain_actions(&mut self) -> (Vec<ViewAction>, Vec<HwViewAction>) {
        let mut g1 = Vec::new();
        let mut g2 = Vec::new();
        macro_rules! drain {
            ($out:ident, $($field:ident),* $(,)?) => {
                $(if let Some(w) = self.$field.as_ref() { append_actions(&mut $out, w.drain_actions()); })*
            };
        }
        drain!(
            g1,
            dashboard,
            settings,
            personalization,
            hotkeys,
            custom_modal,
            mode_toast,
            update,
            battery,
            diagnostics,
        );
        drain!(
            g2,
            mode_settings,
            tuning_settings,
            native_ec_stage_editor,
            keyboard,
            lighting_settings,
            games,
            game_config,
            game_discovery,
            quick_gaming,
            metrics,
        );
        (g1, g2)
    }

    /// Closes and releases all open window slots deterministically.
    pub fn close_all(&mut self) {
        self.hidden_paired_children.clear();
        macro_rules! close {
            ($($field:ident),* $(,)?) => {
                $(if let Some(mut w) = self.$field.take() { w.close(); })*
            };
        }
        close!(
            dashboard,
            settings,
            personalization,
            hotkeys,
            custom_modal,
            mode_toast,
            update,
            battery,
            diagnostics,
            mode_settings,
            tuning_settings,
            native_ec_stage_editor,
            keyboard,
            lighting_settings,
            games,
            game_config,
            game_discovery,
            quick_gaming,
            metrics,
        );
    }
}

impl Drop for WindowHostManager {
    fn drop(&mut self) {
        self.close_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drains_each_action_once_in_window_and_input_order() {
        let mut mgr = WindowHostManager::new();
        let mut metrics = MetricsView::new();
        metrics.overlay_enabled = false;
        metrics.set_overlay_enabled(true);
        metrics.set_overlay_enabled(false);
        metrics.settings.set_show_fps(true);
        mgr.metrics = Some(HwViewWindow::new(metrics, HwViewContext::default()));

        assert_eq!(
            mgr.drain_actions().1,
            [
                HwViewAction::SetOverlayEnabled(true),
                HwViewAction::SetOverlayEnabled(false),
                HwViewAction::SetOverlayShowFps(true),
            ]
        );
        assert!(mgr.drain_actions().1.is_empty());
    }

    #[test]
    fn starts_completely_dormant_with_zero_windows_or_graphics_surfaces() {
        let mut mgr = WindowHostManager::new();
        assert_eq!(mgr.open_count(), 0);
        assert!(!mgr.any_graphics_surface());
        let (g1, g2) = mgr.drain_actions();
        assert!(g1.is_empty());
        assert!(g2.is_empty());
        mgr.close_all();
        assert_eq!(mgr.open_count(), 0);
    }

    #[test]
    fn owned_children_include_update_survive_quick_gaming_and_hide_without_active_primary() {
        use preysense_i18n::Locale;
        use preysense_ui::theme::ThemeTokens;

        let view_ctx = |id| {
            let mut ctx = ViewContext::new(id, ThemeTokens::default(), Locale::EnUs);
            ctx.reduced_motion = true;
            ctx
        };
        let hw_ctx = |_id| HwViewContext::default();

        let mut mgr = WindowHostManager::new();
        let mut coord = WindowCoordinator::new();

        // Open Dashboard + Update child dialog with active_primary == None.
        mgr.open_surface(WindowSurfaceId::Dashboard, &mut coord, view_ctx, hw_ctx);
        mgr.open_surface(WindowSurfaceId::Update, &mut coord, view_ctx, hw_ctx);
        assert!(
            mgr.visible_owned_children()
                .contains(&WindowSurfaceId::Update)
        );

        // Hiding Dashboard when active_primary is None still hides & pairs Update.
        mgr.hide_dashboard(&mut coord);
        assert!(!mgr.is_visible(WindowSurfaceId::Dashboard));
        assert!(!mgr.is_visible(WindowSurfaceId::Update));

        // Restoring Dashboard restores Update cleanly.
        mgr.open_surface(WindowSurfaceId::Dashboard, &mut coord, view_ctx, hw_ctx);
        assert!(mgr.is_visible(WindowSurfaceId::Dashboard));
        assert!(mgr.is_visible(WindowSurfaceId::Update));

        // Opening QuickGaming hides Dashboard + Update without losing Update on return.
        mgr.open_surface(WindowSurfaceId::QuickGaming, &mut coord, view_ctx, hw_ctx);
        assert!(mgr.is_visible(WindowSurfaceId::QuickGaming));
        assert!(!mgr.is_visible(WindowSurfaceId::Update));

        // Predator-key companion raise restores Dashboard + Update and dismisses QuickGaming.
        mgr.raise_dashboard_and_open_companions(&mut coord, view_ctx, hw_ctx);
        assert!(!mgr.is_visible(WindowSurfaceId::QuickGaming));
        assert!(mgr.is_visible(WindowSurfaceId::Dashboard));
        assert!(mgr.is_visible(WindowSurfaceId::Update));

        mgr.close_all();
    }
}
