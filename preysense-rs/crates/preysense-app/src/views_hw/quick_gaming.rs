//! `QuickGaming.Window` — 3-column virtualized Game Launcher & active-session
//! Game Tuning flyout (width 576, `ShowInTaskbar = false`, Group B).
//!
//! Contracts enforced (`DESIGN.md` §4):
//! - 3-column virtualized 2:3 portrait launcher grid (`VirtualPortraitGrid::game_launcher()`),
//!   **centered incomplete rows**, up to 2 complete rows before scrolling.
//! - NO card-level hover tooltip on `PortraitGameCard`.
//! - Keyboard + strictly demand-driven 65 ms XInput navigation via `controller_poll.rs`
//!   (inactive / zero polling when closed).
//! - Dual mode: `Launcher` (idle) and `Tuning` (during managed game session) with
//!   full-width `Save to Game Profile` button (`QuickGaming.Save`).

use std::time::Instant;

use preysense_contracts::FanControlMode;
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, CardAction, CpuPowerLimitSliderRow, GameCardItem, PortraitGameCard,
    RectangularSwitch, SearchBox, SegmentedTabs, SettingSwitchRow, VirtualPortraitGrid,
    WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{Canvas, RenderError};
use preysense_ui::theme::{RadiiTokens, SpacingTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};

use super::game_config::{cancel_power, drag_power, fan_at};
use super::games::GridPointer;
use crate::automation_ids;
use crate::controller_input::ControllerNavAction;
use crate::game_config_state::{GameConfigDraft, GameConfigEditor};
use crate::game_library_view_state::{
    LAUNCHER_COLUMNS, LAUNCHER_DEFAULT_ROWS, compute_portrait_grid_metrics,
};
use crate::window_specs::WindowSurfaceId;
use preysense_ui::window::MouseButton;

use super::artwork_cache::PortraitArtworkCache;
use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, draw_clamped_portrait_grid,
    draw_localized_title_bar, finish_uia_root, push_close_button_uia, push_uia_node,
    standard_content_rect,
};
use super::controller_poll::{DemandControllerPoller, XInputReader};

/// Active QuickGaming surface mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuickGamingMode {
    #[default]
    Launcher,
    Tuning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Search,
    Profile,
    Slider(usize),
    Fan(FanControlMode),
    Save,
}

struct LauncherLayout {
    search: DipRect,
    grid: DipRect,
}
struct TuningLayout {
    viewport: EditorViewport,
    card: DipRect,
    profile: DipRect,
    tracks: [DipRect; 2],
    fan: DipRect,
}

impl QuickGamingView {
    fn launcher_layout(&self, bounds: DipRect) -> LauncherLayout {
        let search = standard_content_rect(
            bounds,
            bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 14.0,
            34.0,
        );
        let w = self.grid.layout.grid_content_width();
        let y = search.bottom() + 12.0;
        let grid = DipRect::new(
            bounds.center_x() - w * 0.5,
            y,
            w,
            (bounds.bottom() - y).max(0.0),
        );
        LauncherLayout { search, grid }
    }

    fn tuning_layout(&self, bounds: DipRect) -> TuningLayout {
        let viewport = self.tuning_viewport(bounds);
        let card = standard_content_rect(
            bounds,
            viewport.rect.y - viewport.scroll.scroll_y,
            Self::TUNING_CARD_HEIGHT,
        );
        let pad = SpacingTokens::CARD_PADDING;
        let x = card.x + pad;
        let y = card.y + pad;
        let w = card.width - pad * 2.0;
        let profile = DipRect::new(x + 50.0, y + 16.0, w - 50.0, 28.0);
        let tracks = [100.0, 158.0].map(|dy| DipRect::new(x, y + dy, w, 30.0));
        let fan = DipRect::new(x, y + 204.0, w, 38.0);
        TuningLayout {
            viewport,
            card,
            profile,
            tracks,
            fan,
        }
    }

    fn hit(&self, pt: DipPoint, bounds: DipRect) -> Option<Target> {
        if self.mode == QuickGamingMode::Launcher {
            return self
                .launcher_layout(bounds)
                .search
                .contains(pt)
                .then_some(Target::Search);
        }
        let editor = self.tuning_editor.as_ref()?;
        let l = self.tuning_layout(bounds);
        if l.viewport.footer.contains(pt) && editor.is_dirty() {
            return Some(Target::Save);
        }
        if !l.viewport.rect.contains(pt) {
            return None;
        }
        if l.profile.contains(pt) {
            return Some(Target::Profile);
        }
        if !editor.tuning_visible() {
            return None;
        }
        if let Some(i) = l.tracks.iter().position(|r| r.contains(pt)) {
            return Some(Target::Slider(i));
        }
        fan_at(l.fan, pt).map(Target::Fan)
    }

    fn drag(&mut self, i: usize, x: f32, bounds: DipRect, commit: bool) {
        let track = self.tuning_layout(bounds).tracks[i];
        let Some(ed) = self.tuning_editor.as_mut() else {
            return;
        };
        let (row, value) = if i == 0 {
            (&mut self.pl1_row, &mut ed.draft.cpu_pl1_watts)
        } else {
            (&mut self.pl2_row, &mut ed.draft.cpu_pl2_watts)
        };
        drag_power(row, track, x, commit);
        if commit {
            *value = row.watts.map(|v| v as i32);
        }
    }

    fn reset_pointer(&mut self) {
        if let Some(Target::Slider(i)) = self.pressed.take() {
            cancel_power(if i == 0 {
                &mut self.pl1_row
            } else {
                &mut self.pl2_row
            });
        }
        self.hover = None;
        self.pointer.reset(&mut self.grid);
        self.search_box.inner.focused = false;
    }
}

/// View state for `QuickGaming.Window`.
#[derive(Debug)]
pub struct QuickGamingView {
    pub title_bar: WindowTitleBar,
    pub mode: QuickGamingMode,
    pub search_box: SearchBox,
    pub grid: VirtualPortraitGrid,
    pub controller: DemandControllerPoller,
    pub artwork_cache: PortraitArtworkCache,

    // Active-game Tuning state
    pub active_game_id: Option<String>,
    pub active_preview_card: PortraitGameCard,
    pub tuning_editor: Option<GameConfigEditor>,
    pub pl1_row: CpuPowerLimitSliderRow,
    pub pl2_row: CpuPowerLimitSliderRow,
    pub status_text: Option<String>,
    pub show_retry: bool,
    pointer: GridPointer,
    pressed: Option<Target>,
    hover: Option<Target>,
    tuning_scroll_y: f32,
    pending_actions: Vec<HwViewAction>,
}

impl Default for QuickGamingView {
    fn default() -> Self {
        Self::new()
    }
}

impl QuickGamingView {
    const TUNING_CARD_HEIGHT: f32 = 2.0 * SpacingTokens::CARD_PADDING + 204.0 + 38.0;

    fn tuning_viewport(&self, bounds: DipRect) -> EditorViewport {
        EditorViewport::with_footer_height(
            bounds,
            SpacingTokens::TITLE_BAR_HEIGHT + 14.0,
            Self::TUNING_CARD_HEIGHT,
            self.tuning_scroll_y,
            SpacingTokens::STANDARD_ACTION_HEIGHT,
        )
    }

    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::games::QUICK_GAMING_WINDOW);
        let mut search_box = SearchBox::new("");
        search_box.inner.automation_id = "QuickGaming.Search".to_string();
        let mut pl1_row = CpuPowerLimitSliderRow::new("PL1", None, true);
        pl1_row.slider.automation_id = "QuickGaming.Pl1".to_string();
        let mut pl2_row = CpuPowerLimitSliderRow::new("PL2", None, true);
        pl2_row.slider.automation_id = "QuickGaming.Pl2".to_string();

        Self {
            title_bar,
            mode: QuickGamingMode::Launcher,
            search_box,
            grid: VirtualPortraitGrid::game_launcher(),
            controller: DemandControllerPoller::new(),
            artwork_cache: PortraitArtworkCache::default(),
            active_game_id: None,
            active_preview_card: PortraitGameCard::new(
                GameCardItem {
                    id: String::new(),
                    display_name: String::new(),
                    is_favorite: false,
                    has_artwork: false,
                    has_app_icon: false,
                },
                true,
            ),
            tuning_editor: None,
            pl1_row,
            pl2_row,
            status_text: None,
            show_retry: false,
            pointer: GridPointer::default(),
            pressed: None,
            hover: None,
            tuning_scroll_y: 0.0,
            pending_actions: Vec::new(),
        }
    }

    /// Shows or hides QuickGaming, activating/deactivating XInput polling and
    /// lazy artwork decoding strictly on demand.
    pub fn set_active(&mut self, active: bool, now: Instant) {
        self.controller
            .set_active(active && self.mode == QuickGamingMode::Launcher, now);
        self.artwork_cache.set_active(active);
        if !active {
            self.reset_pointer();
        }
        if active && self.mode == QuickGamingMode::Launcher && !self.grid.items.is_empty() {
            // Focus Search Games with caret ready for typing on Predator+G open.
            self.search_box.inner.focused = true;
            self.search_box.inner.state.keyboard_focused = false;
        }
    }

    pub fn set_launcher_items(&mut self, items: Vec<GameCardItem>) {
        self.pointer.reset(&mut self.grid);
        self.grid.items = items
            .into_iter()
            .map(|item| {
                let mut card = PortraitGameCard::new(item, false);
                card.automation_prefix = "QuickGaming".to_string();
                card
            })
            .collect();
        self.grid.focused_index = None;
        self.grid.scroll_row = 0;
    }

    pub fn enter_tuning_mode(&mut self, game_id: String, draft: GameConfigDraft, now: Instant) {
        self.reset_pointer();
        self.mode = QuickGamingMode::Tuning;
        self.tuning_scroll_y = 0.0;
        self.controller.set_active(false, now);
        self.active_game_id = Some(game_id.clone());
        self.active_preview_card = PortraitGameCard::new(
            GameCardItem {
                id: game_id,
                display_name: draft.display_name.clone(),
                is_favorite: false,
                has_artwork: false,
                has_app_icon: false,
            },
            true,
        );
        self.pl1_row
            .set_watts(draft.cpu_pl1_watts.map(|w| w as u32));
        self.pl2_row
            .set_watts(draft.cpu_pl2_watts.map(|w| w as u32));
        self.tuning_editor = Some(GameConfigEditor::new(draft));
    }

    pub fn poll_controller<R: XInputReader>(&mut self, now: Instant, reader: &mut R) {
        let Some(action) = self.controller.poll_if_due(now, reader) else {
            return;
        };
        self.apply_nav_action(action);
    }

    pub fn apply_nav_action(&mut self, action: ControllerNavAction) {
        match action {
            ControllerNavAction::None => {}
            ControllerNavAction::Close => {
                self.pending_actions
                    .push(HwViewAction::CloseWindow(WindowSurfaceId::QuickGaming));
            }
            ControllerNavAction::Confirm => {
                if let Some(idx) = self.grid.focused_index
                    && let Some(card) = self.grid.items.get(idx)
                {
                    self.pending_actions
                        .push(HwViewAction::LaunchGame(card.item.id.clone()));
                }
            }
            ControllerNavAction::ToggleFavorite => {
                if let Some(idx) = self.grid.focused_index
                    && let Some(card) = self.grid.items.get_mut(idx)
                {
                    card.item.is_favorite = !card.item.is_favorite;
                    self.pending_actions
                        .push(HwViewAction::ToggleFavorite(card.item.id.clone()));
                }
            }
            ControllerNavAction::Move {
                row_delta,
                col_delta,
            } => self.move_focus(row_delta, col_delta),
        }
    }

    pub fn move_focus(&mut self, row_delta: i32, col_delta: i32) {
        let count = self.grid.items.len();
        if count == 0 {
            return;
        }
        let cols = LAUNCHER_COLUMNS as i32;
        let current = match self.grid.focused_index {
            Some(i) => i as i32,
            None => {
                if row_delta > 0 || col_delta > 0 {
                    self.set_focus_index(Some(0));
                }
                return;
            }
        };
        let cur_row = current / cols;
        let cur_col = current % cols;
        let next_row = cur_row + row_delta;
        let next_col = cur_col + col_delta;
        if next_row < 0 {
            self.set_focus_index(None);
            self.search_box.inner.focused = true;
            return;
        }
        let total_rows = count.div_ceil(LAUNCHER_COLUMNS) as i32;
        if next_row >= total_rows || next_col < 0 || next_col >= cols {
            return;
        }
        let row_start = next_row as usize * LAUNCHER_COLUMNS;
        let row_len = count.saturating_sub(row_start).min(LAUNCHER_COLUMNS);
        let target = row_start + (next_col as usize).min(row_len - 1);
        self.set_focus_index(Some(target));
    }

    fn set_focus_index(&mut self, next: Option<usize>) {
        if let Some(prev) = self.grid.focused_index
            && let Some(card) = self.grid.items.get_mut(prev)
        {
            card.is_navigation_focused = false;
        }
        self.grid.focused_index = next;
        if let Some(idx) = next {
            self.search_box.inner.focused = false;
            if let Some(card) = self.grid.items.get_mut(idx) {
                card.is_navigation_focused = true;
            }
            let row = idx / LAUNCHER_COLUMNS;
            if row < self.grid.scroll_row {
                self.grid.scroll_row = row;
            } else if row >= self.grid.scroll_row + self.grid.viewport_rows {
                self.grid.scroll_row = row + 1 - self.grid.viewport_rows;
            }
        }
    }

    pub fn save_tuning_profile(&mut self) {
        let Some(ref game_id) = self.active_game_id else {
            return;
        };
        let Some(ref mut ed) = self.tuning_editor else {
            return;
        };
        ed.draft.cpu_pl1_watts = self.pl1_row.watts.map(|w| w as i32);
        ed.draft.cpu_pl2_watts = self.pl2_row.watts.map(|w| w as i32);
        if ed.is_dirty() {
            self.pending_actions
                .push(HwViewAction::SaveQuickTuningProfile {
                    game_id: game_id.clone(),
                    draft: Box::new(ed.draft.clone()),
                });
            ed.mark_saved();
        }
    }
}

impl HwViewSurface for QuickGamingView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::QuickGaming
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::Game_Launcher).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        match self.mode {
            QuickGamingMode::Launcher => {
                let chrome_h = SpacingTokens::TITLE_BAR_HEIGHT + 16.0 + 46.0 + 16.0;
                let metrics = compute_portrait_grid_metrics(
                    LAUNCHER_COLUMNS,
                    LAUNCHER_DEFAULT_ROWS,
                    ctx.max_work_height_dip() as f64,
                    chrome_h as f64,
                );
                (chrome_h + metrics.viewport_height_dip as f32).min(ctx.max_work_height_dip())
            }
            QuickGamingMode::Tuning => (SpacingTokens::TITLE_BAR_HEIGHT
                + 14.0
                + Self::TUNING_CARD_HEIGHT
                + SpacingTokens::WINDOW_FOOTER_MARGIN.vertical()
                + SpacingTokens::STANDARD_ACTION_HEIGHT)
                .min(ctx.max_work_height_dip()),
        }
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, _ctx: &HwViewContext) -> bool {
        if self.mode == QuickGamingMode::Launcher {
            let grid = self.launcher_layout(bounds).grid;
            return self.pointer.hover(&mut self.grid, grid, pt);
        }
        if let Some(Target::Slider(i)) = self.pressed {
            self.drag(i, pt.x, bounds, false);
            return true;
        }
        let next = self.hit(pt, bounds);
        std::mem::replace(&mut self.hover, next) != next
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        self.pressed = self.hit(pt, bounds).filter(|_| button == MouseButton::Left);
        if self.mode == QuickGamingMode::Launcher {
            let grid = self.launcher_layout(bounds).grid;
            self.set_focus_index(None);
            self.search_box.inner.focused = self.pressed == Some(Target::Search);
            self.pointer.down(&mut self.grid, grid, pt, button);
            return true;
        }
        if let Some(Target::Slider(i)) = self.pressed {
            self.drag(i, pt.x, bounds, false);
        }
        self.pressed.is_some()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if self.mode == QuickGamingMode::Launcher {
            let l = self.launcher_layout(bounds);
            if self.pressed.take() == Some(Target::Search)
                && button == MouseButton::Left
                && l.search.contains(pt)
            {
                self.search_box.handle_click(l.search, pt);
                return true;
            }
            let Some((action, id)) = self.pointer.up(&mut self.grid, l.grid, pt, button) else {
                return false;
            };
            self.pending_actions.push(match action {
                CardAction::Launch => HwViewAction::LaunchGame(id),
                CardAction::Configure => HwViewAction::OpenGameConfig(id),
                CardAction::ToggleFavorite => {
                    if let Some(card) = self.grid.items.iter_mut().find(|c| c.item.id == id) {
                        card.item.is_favorite = !card.item.is_favorite;
                    }
                    HwViewAction::ToggleFavorite(id)
                }
            });
            return true;
        }
        if button != MouseButton::Left {
            return false;
        }
        let Some(target) = self.pressed.take() else {
            return false;
        };
        if let Target::Slider(i) = target {
            self.drag(i, pt.x, bounds, true);
            return true;
        }
        if self.hit(pt, bounds) != Some(target) {
            return true;
        }
        if let Some(ed) = &mut self.tuning_editor {
            match target {
                Target::Profile => ed.draft.enable_game_profile = !ed.draft.enable_game_profile,
                Target::Fan(mode) => ed.draft.fan_mode_override = Some(mode),
                Target::Save => self.save_tuning_profile(),
                _ => {}
            }
        }
        true
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if self.mode == QuickGamingMode::Launcher {
            let grid = self.launcher_layout(bounds).grid;
            return self.pointer.wheel(&mut self.grid, grid, pt, delta);
        }
        self.pressed.is_none()
            && self
                .tuning_viewport(bounds)
                .wheel(pt, delta, &mut self.tuning_scroll_y)
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn on_hidden(&mut self) {
        self.set_active(false, Instant::now());
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 2001;
        let mut children = Vec::new();
        match self.mode {
            QuickGamingMode::Launcher => {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    2002,
                    "QuickGaming.Search",
                    ctx.tr(StringKey::Search_games),
                    UiaControlKind::Edit,
                    origin_px,
                    true,
                    Some(self.search_box.inner.text().to_string()),
                    None,
                    None,
                    None,
                );
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    2003,
                    "QuickGaming.Library",
                    ctx.tr(StringKey::Game_Launcher),
                    UiaControlKind::Group,
                    origin_px,
                    true,
                    None,
                    None,
                    None,
                    None,
                );
            }
            QuickGamingMode::Tuning => {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    2010,
                    "QuickGaming.ProfileEnabled",
                    ctx.tr(StringKey::Enable_Game_Profile),
                    UiaControlKind::CheckBox,
                    origin_px,
                    true,
                    None,
                    self.tuning_editor
                        .as_ref()
                        .map(|e| e.draft.enable_game_profile),
                    None,
                    None,
                );
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    2011,
                    "QuickGaming.Save",
                    ctx.tr(StringKey::Save_To_Game_Profile),
                    UiaControlKind::Button,
                    origin_px,
                    self.tuning_editor.as_ref().is_some_and(|e| e.is_dirty()),
                    None,
                    None,
                    None,
                    None,
                );
            }
        }
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::games::QUICK_GAMING_WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::games::QUICK_GAMING_WINDOW,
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
            ctx.tr(StringKey::Game_Launcher),
        )?;

        match self.mode {
            QuickGamingMode::Launcher => {
                let l = self.launcher_layout(bounds);
                ctx.draw_game_search(&self.search_box, canvas, l.search)?;
                draw_clamped_portrait_grid(
                    &self.grid,
                    canvas,
                    DipPoint::new(l.grid.x, l.grid.y),
                    l.grid.height,
                    theme,
                    loc,
                )?;
            }
            QuickGamingMode::Tuning => {
                let pad = SpacingTokens::CARD_PADDING;
                let l = self.tuning_layout(bounds);
                let viewport = &l.viewport;
                canvas.push_clip(viewport.rect);
                let card = l.card;
                canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
                self.active_preview_card.draw(
                    canvas,
                    DipRect::new(card.x + pad, card.y + pad, 40.0, 60.0),
                    theme,
                    loc,
                )?;
                let rw = card.width - pad * 2.0;
                if let Some(ref ed) = self.tuning_editor {
                    let enabled = ed.draft.enable_game_profile;
                    let en = SettingSwitchRow {
                        title: ctx.tr(StringKey::Enable_Game_Profile).to_string(),
                        icon_key: None,
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: enabled,
                            on_text: None,
                            off_text: None,
                            state: preysense_ui::controls::InteractionState {
                                hovered: self.hover == Some(Target::Profile),
                                ..Default::default()
                            },
                            automation_id: "QuickGaming.ProfileEnabled".to_string(),
                        },
                    };
                    en.draw(canvas, l.profile, theme, loc)?;
                    let mut pl1 = self.pl1_row.slider.clone();
                    pl1.state.disabled = !enabled;
                    pl1.state.hovered = self.hover == Some(Target::Slider(0));
                    pl1.draw(
                        canvas,
                        DipRect::new(card.x + pad, card.y + pad + 78.0, rw, 22.0),
                        l.tracks[0],
                        theme,
                        loc,
                    )?;
                    let mut pl2 = self.pl2_row.slider.clone();
                    pl2.state.disabled = !enabled;
                    pl2.state.hovered = self.hover == Some(Target::Slider(1));
                    pl2.draw(
                        canvas,
                        DipRect::new(card.x + pad, card.y + pad + 136.0, rw, 22.0),
                        l.tracks[1],
                        theme,
                        loc,
                    )?;
                    let disabled_state = preysense_ui::controls::InteractionState {
                        disabled: !enabled,
                        ..Default::default()
                    };
                    let tabs = SegmentedTabs {
                        labels: vec![
                            ctx.tr(StringKey::Auto).to_string(),
                            ctx.tr(StringKey::Max).to_string(),
                            ctx.tr(StringKey::Custom).to_string(),
                        ],
                        selected_index: match ed.draft.fan_mode_override {
                            Some(FanControlMode::Max) => 1,
                            Some(FanControlMode::Custom) => 2,
                            _ => 0,
                        },
                        gap_dip: 0.0,
                        states: vec![disabled_state; 3],
                    };
                    tabs.draw(canvas, l.fan, theme, loc)?;
                }
                canvas.pop_clip();
                viewport.draw_scrollbar(canvas, theme)?;
                let mut save = Button::new(
                    ctx.tr(StringKey::Save_To_Game_Profile),
                    ButtonVariant::Primary,
                );
                save.icon_key = Some("Lucide.Save");
                save.state.disabled = !self.tuning_editor.as_ref().is_some_and(|e| e.is_dirty());
                save.state.hovered = self.hover == Some(Target::Save);
                save.state.pressed = self.pressed == Some(Target::Save);
                save.draw(canvas, viewport.footer, theme, loc)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::overlay_settings::click;
    use super::*;

    #[test]
    fn launcher_clicks_follow_centered_short_row_after_scroll() {
        let mut v = QuickGamingView::new();
        v.set_launcher_items(
            (0..4)
                .map(|i| GameCardItem {
                    id: i.to_string(),
                    display_name: "Demo".into(),
                    is_favorite: false,
                    has_artwork: false,
                    has_app_icon: false,
                })
                .collect(),
        );
        let b = DipRect::new(0.0, 0.0, 576.0, 390.0);
        let l = v.launcher_layout(b);
        click(&mut v, b, l.search);
        assert!(v.search_box.inner.focused);
        let pt = DipPoint::new(l.grid.center_x(), l.grid.center_y());
        assert!(v.handle_mouse_wheel(pt, -1.0, b, &HwViewContext::default()));
        click(&mut v, b, l.grid);
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::LaunchGame("3".into())]
        );
    }

    #[test]
    fn tuning_enforces_disabled_state_then_commits_drag_and_saves() {
        let mut v = QuickGamingView::new();
        let draft = super::super::game_config::GameConfigView::default_draft("Demo", "demo.exe");
        v.enter_tuning_mode("g".into(), draft, Instant::now());
        let ctx = HwViewContext::default();
        let b = DipRect::new(0.0, 0.0, 576.0, v.measure_height_dip(&ctx));
        let l = v.tuning_layout(b);
        click(&mut v, b, l.profile);
        click(&mut v, b, l.tracks[1]);
        assert_eq!(v.pl2_row.watts, None);
        click(&mut v, b, l.profile);
        let r = l.tracks[1];
        let end = DipPoint::new(r.x - 12.0, r.y);
        v.handle_pointer_down(
            DipPoint::new(r.center_x(), r.center_y()),
            MouseButton::Left,
            b,
            &ctx,
        );
        v.handle_pointer_move(end, b, &ctx);
        assert_eq!(v.pl2_row.watts, None);
        v.handle_pointer_up(end, MouseButton::Left, b, &ctx);
        assert_eq!(v.pl2_row.watts, Some(5));
        click(&mut v, b, l.fan);
        assert!(v.drain_actions().is_empty());
        click(&mut v, b, l.viewport.footer);
        let HwViewAction::SaveQuickTuningProfile { draft, .. } = v.drain_actions().remove(0) else {
            panic!("expected save");
        };
        assert_eq!(draft.cpu_pl1_watts, None);
        assert_eq!(draft.cpu_pl2_watts, Some(5));
        assert_eq!(draft.fan_mode_override, Some(FanControlMode::Max));
        click(&mut v, b, l.viewport.footer);
        assert!(v.drain_actions().is_empty());
    }

    use crate::controller_input::{RawControllerSample, XINPUT_CONFIRM_A, XINPUT_DOWN};

    struct SeqReader {
        sample: [Option<RawControllerSample>; 4],
    }
    impl XInputReader for SeqReader {
        fn read_slots(&mut self) -> [Option<RawControllerSample>; 4] {
            self.sample
        }
    }

    #[test]
    fn quick_gaming_3_col_centers_incomplete_rows_and_stops_polling_on_hide() {
        let mut view = QuickGamingView::new();
        assert_eq!(view.spec().width_dip, 576);
        assert!(!view.spec().show_in_taskbar);
        assert_eq!(view.grid.layout.columns, 3);
        assert!(view.grid.layout.center_incomplete_rows);
        assert!(!view.controller.is_active());

        let items: Vec<GameCardItem> = (0..4)
            .map(|i| GameCardItem {
                id: format!("g{i}"),
                display_name: format!("Game {i}"),
                is_favorite: false,
                has_artwork: false,
                has_app_icon: false,
            })
            .collect();
        view.set_launcher_items(items);
        assert_eq!(view.grid.items[0].card_tooltip(), None);

        // Incomplete second row (1 card) is centered horizontally.
        let single_row2 = view.grid.layout.slot_rect(3, 4, 0);
        let full_w = view.grid.layout.grid_content_width();
        assert!((single_row2.center_x() - full_w * 0.5).abs() < 0.01);

        let t0 = Instant::now();
        view.set_active(true, t0);
        assert!(view.controller.is_active());
        let mut reader = SeqReader { sample: [None; 4] };
        view.poll_controller(t0, &mut reader); // prime
        reader.sample[0] = Some(RawControllerSample {
            buttons: XINPUT_DOWN,
            left_x: 0,
            left_y: 0,
        });
        view.poll_controller(t0 + std::time::Duration::from_millis(65), &mut reader);
        assert_eq!(view.grid.focused_index, Some(0));

        reader.sample[0] = Some(RawControllerSample {
            buttons: XINPUT_CONFIRM_A,
            left_x: 0,
            left_y: 0,
        });
        view.poll_controller(t0 + std::time::Duration::from_millis(130), &mut reader);
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::LaunchGame("g0".to_string())]
        );

        view.on_hidden();
        assert!(!view.controller.is_active());
        assert!(!view.artwork_cache.is_active());
    }
}
