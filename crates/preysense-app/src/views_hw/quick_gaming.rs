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

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

use super::mode_settings::ModeSettingsView;
use super::mode_settings::frequency::FrequencyBaseline;
use crate::game_tuning::{GameEdit, GameTuning, Overrides};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    CardAction, CardMotionState, GameCardItem, PortraitGameCard, SearchBox, ThemedIcon,
    VirtualPortraitGrid, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::motion::animations_allowed_for;
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};

use super::games::{GridPointer, RoundedArtworkCache, draw_clamped_portrait_grid_with_artwork};
use crate::automation_ids;
use crate::controller_input::ControllerNavAction;
use crate::game_library_view_state::{
    LAUNCHER_COLUMNS, LAUNCHER_DEFAULT_ROWS,
};
use crate::window_specs::WindowSurfaceId;
use preysense_ui::window::MouseButton;

use super::artwork_cache::{PortraitArtworkCache, earliest_deadline};
use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, clamped_portrait_grid_viewport,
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
enum LauncherTarget {
    Search,
}

const LAUNCHER_BOTTOM_MARGIN_DIP: f32 = 16.0;

struct LauncherLayout {
    search: DipRect,
    grid: DipRect,
}

impl LauncherLayout {
    fn new(bounds: DipRect, grid: &VirtualPortraitGrid) -> Self {
        let mut search = standard_content_rect(
            bounds,
            bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 14.0,
            34.0,
        );
        let w = grid.layout.grid_content_width();
        search.x = bounds.center_x() - w * 0.5;
        search.width = w;
        let y = search.bottom() + 12.0;
        let grid_rect = DipRect::new(
            bounds.center_x() - w * 0.5,
            y,
            w,
            (bounds.bottom() - y - LAUNCHER_BOTTOM_MARGIN_DIP).max(0.0),
        );
        Self {
            search,
            grid: grid_rect,
        }
    }

    fn hit(&self, pt: DipPoint) -> Option<LauncherTarget> {
        self.search.contains(pt).then_some(LauncherTarget::Search)
    }
}

/// Cohesive internal state for the `Game Launcher` surface.
#[derive(Debug, Default)]
struct LauncherState {
    all_items: Vec<GameCardItem>,
    artwork: HashMap<String, String>,
    pointer: GridPointer,
    pressed: Option<LauncherTarget>,
}

/// View state for `QuickGaming.Window` (`Game Launcher` when idle, `Game Tuning`
/// during an active managed game session).
#[derive(Debug)]
pub struct QuickGamingView {
    pub title_bar: WindowTitleBar,
    pub mode: QuickGamingMode,
    pub search_box: SearchBox,
    pub grid: VirtualPortraitGrid,
    pub controller: DemandControllerPoller,
    pub artwork_cache: PortraitArtworkCache,
    rounded_artwork_cache: RefCell<RoundedArtworkCache>,
    launcher: LauncherState,

    // Active-game Tuning state
    pub active_game_id: Option<String>,
    pub active_artwork_path: Option<String>,
    pub active_preview_card: PortraitGameCard,
    pub tuning: Option<Box<ModeSettingsView>>,
    cpu_frequency_baselines: [FrequencyBaseline; 2],
    hybrid_cpu: bool,
    factory_tau: [Option<u32>; 5],
    gpu_range: Option<(u32, u32)>,
    reduced_motion: bool,
    pub status_text: Option<String>,
    pub show_retry: bool,
    pending_actions: Vec<HwViewAction>,
}

impl Default for QuickGamingView {
    fn default() -> Self {
        Self::new()
    }
}

impl QuickGamingView {
    fn launcher_layout(&self, bounds: DipRect) -> LauncherLayout {
        LauncherLayout::new(bounds, &self.grid)
    }

    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::games::QUICK_GAMING_WINDOW);
        let mut search_box = SearchBox::new("");
        search_box.inner.automation_id = "QuickGaming.Search".to_string();
        let mut grid = VirtualPortraitGrid::game_launcher();
        // Fit 3 x 2:3 cards + 2 x 12 DIP gaps across the 576 DIP window with ~15 DIP side margins
        // (matching Game Tuning's 14 DIP window margin and DESIGN.md's aligned search/grid edges).
        grid.layout.card_width = 174.0;
        grid.layout.card_height = 261.0;
        Self {
            title_bar,
            mode: QuickGamingMode::Launcher,
            search_box,
            grid,
            controller: DemandControllerPoller::new(),
            artwork_cache: PortraitArtworkCache::default(),
            rounded_artwork_cache: RefCell::new(RoundedArtworkCache::default()),
            launcher: LauncherState::default(),
            active_game_id: None,
            active_artwork_path: None,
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
            tuning: None,
            cpu_frequency_baselines: [FrequencyBaseline::default(); 2],
            hybrid_cpu: true,
            factory_tau: [None; 5],
            gpu_range: None,
            reduced_motion: false,
            status_text: None,
            show_retry: false,
            pending_actions: Vec::new(),
        }
    }

    /// Hydrates probed P/E limits and baselines for current and future Game Tuning views.
    pub fn set_cpu_frequency_baselines(
        &mut self,
        p_core: FrequencyBaseline,
        e_core: FrequencyBaseline,
        hybrid: bool,
    ) {
        self.hybrid_cpu = hybrid;
        self.cpu_frequency_baselines = [p_core, e_core];
        if let Some(t) = &mut self.tuning {
            t.hybrid_cpu = hybrid;
            t.set_cpu_frequency_baselines(p_core, e_core);
        }
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        let allowed = animations_allowed_for(reduced);
        self.launcher.pointer.set_animations_allowed(allowed);
        if let Some(t) = &mut self.tuning {
            t.set_motion_allowed(allowed);
        }
    }

    /// Shows or hides QuickGaming, activating/deactivating XInput polling and
    /// lazy artwork decoding strictly on demand.
    pub fn set_active(&mut self, active: bool, now: Instant) {
        self.controller
            .set_active(active && self.mode == QuickGamingMode::Launcher, now);
        self.artwork_cache.set_active(active);
        self.rounded_artwork_cache.borrow_mut().set_active(active);
        if !active {
            self.launcher_reset_pointer();
            if let Some(t) = &mut self.tuning {
                t.cancel_pointer();
            }
        }
        if active && self.mode == QuickGamingMode::Launcher && !self.grid.items.is_empty() {
            // Focus Search Games with caret ready for typing on Predator+G open.
            self.search_box.inner.focus_for_typing();
        }
    }

    pub fn set_launcher_items(&mut self, items: Vec<GameCardItem>) {
        self.launcher.all_items = items;
        self.rebuild_launcher_grid();
    }

    pub fn invalidate_artwork_path(&mut self, path: &str) {
        self.artwork_cache.invalidate_path(path);
        self.rounded_artwork_cache
            .borrow_mut()
            .invalidate_path(path);
    }

    pub fn clear_decoded_artwork(&mut self) {
        self.artwork_cache.clear();
        self.rounded_artwork_cache.borrow_mut().clear();
    }

    pub fn hydrate_launcher_from_config_profiles(
        &mut self,
        profiles: &[preysense_config::schema::GameProfile],
    ) {
        self.launcher.artwork.clear();
        self.rounded_artwork_cache.get_mut().revalidate();
        let items = profiles
            .iter()
            .map(|g| {
                let art = g
                    .custom_artwork_path
                    .clone()
                    .or_else(|| g.cached_artwork_path.clone())
                    .filter(|p| !p.trim().is_empty());
                if let Some(ref p) = art {
                    self.launcher.artwork.insert(g.id.clone(), p.clone());
                }
                if self.active_game_id.as_deref() == Some(g.id.as_str()) {
                    self.active_artwork_path = art.clone();
                    self.active_preview_card.item.has_artwork = art.is_some();
                }
                GameCardItem {
                    id: g.id.clone(),
                    display_name: g.display_name.clone(),
                    is_favorite: g.is_favorite,
                    has_artwork: art.is_some(),
                    has_app_icon: !g.executable_path.trim().is_empty(),
                }
            })
            .collect();
        self.set_launcher_items(items);
    }

    pub fn rebuild_launcher_grid(&mut self) {
        let prev_focused_id = self
            .grid
            .focused_index
            .and_then(|i| self.grid.items.get(i))
            .map(|c| c.item.id.clone());
        let prev_scroll = self.grid.scroll_row;
        self.launcher.pointer.reset(&mut self.grid);
        let needle = self.search_box.inner.text().trim().to_ascii_lowercase();
        self.grid.items = self
            .launcher
            .all_items
            .iter()
            .filter(|item| {
                needle.is_empty() || item.display_name.to_ascii_lowercase().contains(&needle)
            })
            .cloned()
            .map(|item| {
                let mut card = PortraitGameCard::new(item, false);
                card.automation_prefix = "QuickGaming".to_string();
                card
            })
            .collect();
        self.grid.focused_index = prev_focused_id.and_then(|id| {
            self.grid.items.iter().position(|c| c.item.id == id)
        });
        let cols = self.grid.layout.columns.max(1);
        let max_row = self.grid.items.len().div_ceil(cols).saturating_sub(1);
        self.grid.scroll_row = prev_scroll.min(max_row);
    }

    pub fn set_tuning_context(
        &mut self,
        factory_tau: [Option<u32>; 5],
        gpu_range: Option<(u32, u32)>,
    ) {
        self.factory_tau = factory_tau;
        self.gpu_range = gpu_range;
        if let Some(tuning) = self.tuning.as_mut() {
            tuning.hydrate_game_tuning_context(factory_tau, gpu_range);
        }
    }

    pub fn enter_tuning_mode(
        &mut self,
        edit: GameEdit,
        saved: GameTuning,
        modes: [Overrides; 5],
        name: String,
        now: Instant,
    ) {
        let game_id = edit.game_id.clone();
        self.launcher_reset_pointer();
        if let Some(t) = &mut self.tuning {
            t.cancel_pointer();
        }
        self.mode = QuickGamingMode::Tuning;
        self.controller.set_active(false, now);
        self.active_game_id = Some(game_id.clone());
        let art = self.launcher.artwork.get(&game_id).cloned();
        self.active_artwork_path = art.clone();
        self.active_preview_card = PortraitGameCard::new(
            GameCardItem {
                id: game_id,
                display_name: name.clone(),
                is_favorite: false,
                has_artwork: art.is_some(),
                has_app_icon: false,
            },
            true,
        );
        let mut tuning = ModeSettingsView::for_game(edit, saved, modes, name);
        let [p_core, e_core] = self.cpu_frequency_baselines;
        tuning.hybrid_cpu = self.hybrid_cpu;
        tuning.set_cpu_frequency_baselines(p_core, e_core);
        tuning.hydrate_game_tuning_context(self.factory_tau, self.gpu_range);
        tuning.set_motion_allowed(animations_allowed_for(self.reduced_motion));
        self.tuning = Some(Box::new(tuning));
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
            self.search_box.inner.focus_for_typing();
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
        self.launcher
            .pointer
            .sync_card_motion(&self.grid, Instant::now());
    }

    pub fn focus_launcher_search(&mut self) {
        self.set_focus_index(None);
        self.search_box.focus_for_typing();
    }

    fn launcher_reset_pointer(&mut self) {
        self.launcher.pressed = None;
        self.launcher.pointer.reset(&mut self.grid);
        self.search_box.inner.focused = false;
    }

    fn launcher_measure_height(&self, ctx: &HwViewContext) -> f32 {
        let top_chrome = SpacingTokens::TITLE_BAR_HEIGHT + 14.0 + 34.0 + 12.0;
        let max_work_h = ctx.max_work_height_dip();
        let desired_rows = self
            .launcher
            .all_items
            .len()
            .div_ceil(LAUNCHER_COLUMNS)
            .clamp(1, LAUNCHER_DEFAULT_ROWS);
        let avail = (max_work_h - top_chrome - LAUNCHER_BOTTOM_MARGIN_DIP).max(0.0);
        let visible_rows = self
            .grid
            .layout
            .fit_complete_rows(avail, desired_rows)
            .max(1);
        (top_chrome
            + self.grid.layout.viewport_height_for_rows(visible_rows)
            + LAUNCHER_BOTTOM_MARGIN_DIP)
            .min(max_work_h)
    }

    fn launcher_pointer_move(&mut self, pt: DipPoint, bounds: DipRect) -> bool {
        let layout = self.launcher_layout(bounds);
        if self.launcher.pressed == Some(LauncherTarget::Search) {
            return self.search_box.inner.handle_pointer_drag(layout.search, pt);
        }
        let hover = layout.search.contains(pt);
        let changed = std::mem::replace(&mut self.search_box.inner.state.hovered, hover) != hover;
        self.launcher.pointer.hover(&mut self.grid, layout.grid, pt) || changed
    }

    fn launcher_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
    ) -> bool {
        let l = self.launcher_layout(bounds);
        self.launcher.pressed = l.hit(pt).filter(|_| button == MouseButton::Left);
        self.set_focus_index(None);
        if self.launcher.pressed == Some(LauncherTarget::Search) {
            if self
                .search_box
                .handle_pointer_down(l.search, pt, super::common::is_shift_held())
            {
                self.rebuild_launcher_grid();
            }
            return true;
        }
        self.search_box.inner.focused = false;
        self.launcher
            .pointer
            .down(&mut self.grid, l.grid, pt, button);
        true
    }

    fn launcher_pointer_up(&mut self, pt: DipPoint, button: MouseButton, bounds: DipRect) -> bool {
        let l = self.launcher_layout(bounds);
        if self.launcher.pressed.take() == Some(LauncherTarget::Search)
            && button == MouseButton::Left
        {
            return true;
        }
        let Some((action, id)) = self.launcher.pointer.up(&mut self.grid, l.grid, pt, button)
        else {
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
        true
    }

    fn launcher_wheel(&mut self, pt: DipPoint, delta: f32, bounds: DipRect) -> bool {
        let grid = self.launcher_layout(bounds).grid;
        self.launcher.pointer.wheel(&mut self.grid, grid, pt, delta)
    }

    fn launcher_key_down(&mut self, vk: u16) -> bool {
        match vk {
            0x46 if super::common::is_ctrl_held() => {
                self.focus_launcher_search();
                true
            }
            0x1B => {
                if self.search_box.inner.focused && !self.search_box.inner.text().is_empty() {
                    self.search_box.inner.clear();
                    self.rebuild_launcher_grid();
                } else {
                    self.apply_nav_action(ControllerNavAction::Close);
                }
                true
            }
            _ if self.search_box.inner.focused && {
                let before = self.search_box.inner.text().to_owned();
                let handled = self.search_box.inner.handle_key_down(
                    vk,
                    super::common::is_ctrl_held(),
                    super::common::is_shift_held(),
                );
                if handled && self.search_box.inner.text() != before {
                    self.rebuild_launcher_grid();
                }
                handled
            } =>
            {
                true
            }
            0x26 => {
                self.move_focus(-1, 0);
                true
            }
            0x28 => {
                self.move_focus(1, 0);
                true
            }
            0x25 if !self.search_box.inner.focused => {
                self.move_focus(0, -1);
                true
            }
            0x27 if !self.search_box.inner.focused => {
                self.move_focus(0, 1);
                true
            }
            0x0D => {
                if self.grid.focused_index.is_some() {
                    self.apply_nav_action(ControllerNavAction::Confirm);
                    return true;
                }
                if self.grid.items.len() == 1 {
                    self.set_focus_index(Some(0));
                    self.apply_nav_action(ControllerNavAction::Confirm);
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    fn launcher_char(&mut self, ch: char) -> bool {
        if ch.is_control() || !self.search_box.inner.focused {
            return false;
        }
        self.search_box.inner.insert_char(ch);
        self.rebuild_launcher_grid();
        true
    }

    fn launcher_register_uia(
        &self,
        store: &mut UiaTreeStore,
        root_id: u64,
        children: &mut Vec<u64>,
        ctx: &HwViewContext,
        origin_px: PxRect,
    ) {
        let layout = self.launcher_layout(ctx.client_bounds(origin_px));
        push_uia_node(
            store,
            root_id,
            children,
            2002,
            "QuickGaming.Search",
            ctx.tr(StringKey::Search_games),
            UiaControlKind::Edit,
            super::common::dip_rect_to_screen_px(layout.search, origin_px, ctx.dpi),
            true,
            Some(self.search_box.inner.text().to_string()),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            children,
            2003,
            "QuickGaming.Library",
            ctx.tr(StringKey::Game_Launcher),
            UiaControlKind::Group,
            super::common::dip_rect_to_screen_px(layout.grid, origin_px, ctx.dpi),
            true,
            None,
            None,
            None,
            None,
        );
        let (visible_rows, scroll_row) =
            clamped_portrait_grid_viewport(&self.grid, layout.grid.height);
        let row_range =
            self.grid
                .layout
                .visible_row_range(scroll_row, visible_rows, self.grid.total_rows());
        let cols = self.grid.layout.columns.max(1);
        let mut slot_i = 0u64;
        for row in row_range {
            for col in 0..cols {
                let idx = row * cols + col;
                let Some(item) = self.grid.items.get(idx) else {
                    break;
                };
                let slot = self
                    .grid
                    .layout
                    .slot_rect(idx, self.grid.items.len(), scroll_row);
                let rect = DipRect::new(
                    layout.grid.x + slot.x,
                    layout.grid.y + slot.y,
                    slot.width,
                    slot.height,
                );
                push_uia_node(
                    store,
                    root_id,
                    children,
                    2020 + slot_i,
                    &format!("QuickGaming.Card.{}", item.item.id),
                    &item.item.display_name,
                    UiaControlKind::Button,
                    super::common::dip_rect_to_screen_px(
                        rect.intersect(layout.grid).unwrap_or(DipRect::ZERO),
                        origin_px,
                        ctx.dpi,
                    ),
                    true,
                    None,
                    None,
                    None,
                    None,
                );
                slot_i += 1;
            }
        }
    }

    fn launcher_draw(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError> {
        let theme = &ctx.theme;
        let loc = ctx.locale_code();
        let l = self.launcher_layout(bounds);
        ctx.draw_game_search(&self.search_box, canvas, l.search)?;
        if self.grid.items.is_empty() {
            let avail_h = (bounds.bottom() - l.grid.y - 16.0).max(120.0);
            let badge_size = 56.0_f32;
            let icon_to_title_gap = 10.0_f32;
            let group_h = badge_size + icon_to_title_gap + 24.0;
            let top_y = l.grid.y + (avail_h - group_h) * 0.5;
            let badge = DipRect::new(
                bounds.center_x() - badge_size * 0.5,
                top_y,
                badge_size,
                badge_size,
            );
            canvas.fill_rounded_rect(badge, badge_size * 0.5, theme.accent.with_alpha(36))?;
            ThemedIcon::stroke("Lucide.Gamepad2").draw(
                canvas,
                DipRect::new(badge.center_x() - 13.0, badge.center_y() - 13.0, 26.0, 26.0),
                theme.accent.with_alpha(230),
            )?;
            let title_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_TITLE,
                TextWeight::SemiBold,
                loc,
            )
            .with_align(TextAlign::Center, VerticalAlign::Center);
            canvas.draw_text(
                ctx.tr(if self.launcher.all_items.is_empty() {
                    StringKey::No_games_in_your_library
                } else {
                    StringKey::No_games_found
                }),
                DipRect::new(
                    bounds.x + 32.0,
                    badge.bottom() + icon_to_title_gap,
                    (bounds.width - 64.0).max(40.0),
                    24.0,
                ),
                &title_fmt,
                theme.text_primary,
                None,
            )?;
            return Ok(());
        }
        draw_clamped_portrait_grid_with_artwork(
            &self.grid,
            |id| self.launcher.artwork.get(id).map(String::as_str),
            |idx, card| self.launcher.pointer.card_motion(idx, card),
            &self.rounded_artwork_cache,
            canvas,
            DipPoint::new(l.grid.x, l.grid.y),
            l.grid.height,
            theme,
            loc,
            ctx.dpi,
        )
    }

    // -----------------------------------------------------------------------
    fn tuning_draw(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError> {
        let theme = &ctx.theme;
        let loc = ctx.locale_code();
        self.tuning.as_ref().unwrap().draw(canvas, bounds, ctx)?;
        let preview_rect = ModeSettingsView::game_cover(bounds);
        if let Some(ref path) = self.active_artwork_path
            && self.rounded_artwork_cache.borrow().is_active()
        {
            let mut cache_ref = self.rounded_artwork_cache.borrow_mut();
            let bmp = cache_ref.bitmap_for(
                path,
                preview_rect,
                RadiiTokens::PORTRAIT_CARD,
                ctx.dpi,
                false,
            );
            self.active_preview_card.draw_animated(
                canvas,
                preview_rect,
                theme,
                loc,
                bmp,
                CardMotionState::default(),
            )?;
        } else {
            self.active_preview_card
                .draw(canvas, preview_rect, theme, loc)?;
        }
        Ok(())
    }
}

impl HwViewSurface for QuickGamingView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::QuickGaming
    }

    fn spec(&self) -> &'static crate::window_specs::WindowSurfaceSpec {
        use crate::window_specs::{WindowSurfaceSpec, spec_for};
        static TUNING: std::sync::LazyLock<WindowSurfaceSpec> =
            std::sync::LazyLock::new(|| WindowSurfaceSpec {
                width_dip: 460,
                min_width_dip: None,
                max_width_dip: None,
                ..*spec_for(WindowSurfaceId::QuickGaming)
            });
        match self.mode {
            QuickGamingMode::Launcher => spec_for(self.surface_id()),
            QuickGamingMode::Tuning => &TUNING,
        }
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        match self.mode {
            QuickGamingMode::Launcher => ctx.tr(StringKey::Game_Launcher).to_string(),
            QuickGamingMode::Tuning => ctx.tr(StringKey::Game_Tuning).to_string(),
        }
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        match self.mode {
            QuickGamingMode::Launcher => self.launcher_measure_height(ctx),
            QuickGamingMode::Tuning => self.tuning.as_ref().unwrap().measure_height_dip(ctx),
        }
    }

    fn wants_text_cursor(&self, pt: DipPoint, bounds: DipRect, _ctx: &HwViewContext) -> bool {
        self.mode == QuickGamingMode::Launcher
            && self.launcher_layout(bounds).hit(pt) == Some(LauncherTarget::Search)
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, _ctx: &HwViewContext) -> bool {
        match self.mode {
            QuickGamingMode::Launcher => self.launcher_pointer_move(pt, bounds),
            QuickGamingMode::Tuning => self
                .tuning
                .as_mut()
                .unwrap()
                .handle_pointer_move(pt, bounds, _ctx),
        }
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        match self.mode {
            QuickGamingMode::Launcher => self.launcher_pointer_down(pt, button, bounds),
            QuickGamingMode::Tuning => self
                .tuning
                .as_mut()
                .unwrap()
                .handle_pointer_down(pt, button, bounds, _ctx),
        }
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        match self.mode {
            QuickGamingMode::Launcher => self.launcher_pointer_up(pt, button, bounds),
            QuickGamingMode::Tuning => self
                .tuning
                .as_mut()
                .unwrap()
                .handle_pointer_up(pt, button, bounds, _ctx),
        }
    }

    fn handle_pointer_leave(&mut self) {
        self.search_box.inner.state.hovered = false;
        match self.mode {
            QuickGamingMode::Launcher => {
                self.launcher.pointer.leave(&mut self.grid);
            }
            QuickGamingMode::Tuning => {
                self.tuning.as_mut().unwrap().handle_pointer_leave();
            }
        }
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        match self.mode {
            QuickGamingMode::Launcher => self.launcher_wheel(pt, delta, bounds),
            QuickGamingMode::Tuning => self
                .tuning
                .as_mut()
                .unwrap()
                .handle_mouse_wheel(pt, delta, bounds, _ctx),
        }
    }

    fn handle_key_down(&mut self, vk: u16, _ctx: &HwViewContext) -> bool {
        match self.mode {
            QuickGamingMode::Launcher => self.launcher_key_down(vk),
            QuickGamingMode::Tuning => self.tuning.as_mut().unwrap().handle_key_down(vk, _ctx),
        }
    }

    fn handle_uia_edit(&mut self, id: &str, value: Option<&str>) -> bool {
        if self.mode != QuickGamingMode::Launcher || id != "QuickGaming.Search" {
            return false;
        }
        self.search_box.inner.focus_for_typing();
        if let Some(query) = value {
            self.search_box.inner.set_text(query.to_owned());
            self.rebuild_launcher_grid();
        }
        true
    }

    fn handle_char(&mut self, ch: char) -> bool {
        match self.mode {
            QuickGamingMode::Launcher => self.launcher_char(ch),
            QuickGamingMode::Tuning => false,
        }
    }

    fn poll_motion(&mut self, now: Instant) -> bool {
        let motion_changed = if self.mode == QuickGamingMode::Launcher {
            self.launcher.pointer.poll_motion(now)
        } else {
            self.tuning.as_mut().unwrap().poll_motion(now)
        };
        let artwork_changed = self.rounded_artwork_cache.get_mut().poll();
        motion_changed || artwork_changed
    }

    fn next_deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        let motion = if self.mode == QuickGamingMode::Launcher {
            self.launcher.pointer.next_deadline(now)
        } else {
            self.tuning.as_ref().unwrap().next_deadline()
        };
        earliest_deadline(
            motion,
            self.rounded_artwork_cache.borrow().next_deadline(now),
        )
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        if let Some(t) = &mut self.tuning {
            self.pending_actions.extend(t.drain_actions());
        }
        std::mem::take(&mut self.pending_actions)
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        if let Some(t) = &mut self.tuning {
            t.set_motion_allowed(allowed);
        }
        self.launcher.pointer.set_animations_allowed(allowed);
    }

    fn cancel_pointer(&mut self) {
        self.launcher_reset_pointer();
        if let Some(t) = &mut self.tuning {
            t.cancel_pointer();
        }
    }

    fn on_shown(&mut self) {
        self.set_active(true, Instant::now());
    }

    fn on_hidden(&mut self) {
        self.set_active(false, Instant::now());
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 2001;
        let mut children = Vec::new();
        match self.mode {
            QuickGamingMode::Launcher => {
                self.launcher_register_uia(store, root_id, &mut children, ctx, origin_px);
            }
            QuickGamingMode::Tuning => {
                return self
                    .tuning
                    .as_ref()
                    .unwrap()
                    .register_uia(store, ctx, origin_px);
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
        if self.tuning.is_some() {
            return self.tuning_draw(canvas, bounds, ctx);
        }
        let bar = DipRect::new(
            bounds.x,
            bounds.y,
            bounds.width,
            SpacingTokens::TITLE_BAR_HEIGHT,
        );
        let title = self.title(ctx);
        draw_localized_title_bar(
            &self.title_bar,
            canvas,
            bar,
            &ctx.theme,
            ctx.locale_code(),
            &title,
        )?;
        self.launcher_draw(canvas, bounds, ctx)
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
        // Right-click on a launcher card opens Game Configuration.
        let ctx = HwViewContext::default();
        assert!(v.handle_pointer_down(pt, MouseButton::Right, b, &ctx));
        assert!(v.handle_pointer_up(pt, MouseButton::Right, b, &ctx));
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::OpenGameConfig("3".into())]
        );
        // Down-Arrow from focused search moves focus to first card.
        v.focus_launcher_search();
        assert!(v.search_box.inner.focused);
        assert!(v.handle_key_down(0x28, &ctx));
        assert_eq!(v.grid.focused_index, Some(0));
        assert!(!v.search_box.inner.focused);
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
        assert!(view.spec().show_in_taskbar);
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

        // Incomplete second row (1 card) is centered horizontally, and outer margins stay tight (~15 DIP).
        let launcher_bounds = DipRect::new(0.0, 0.0, view.spec().width_dip as f32, 620.0);
        let layout = view.launcher_layout(launcher_bounds);
        assert!((layout.search.x - layout.grid.x).abs() < 0.01);
        assert!((layout.search.width - layout.grid.width).abs() < 0.01);
        assert!(layout.grid.x <= 16.5, "got left margin {}", layout.grid.x);
        assert!(
            launcher_bounds.right() - layout.grid.right() <= 16.5,
            "got right margin {}",
            launcher_bounds.right() - layout.grid.right()
        );
        let single_row2 = view.grid.layout.slot_rect(3, 4, 0);
        let full_w = view.grid.layout.grid_content_width();
        assert!((single_row2.center_x() - full_w * 0.5).abs() < 0.01);

        // Measured height matches actual 261 DIP cards + exact top chrome + 16 DIP bottom margin.
        let ctx_1080 = HwViewContext {
            work_area: PxRect::new(0, 0, 1920, 1032),
            ..Default::default()
        };
        let h2 = view.measure_height_dip(&ctx_1080);
        let l2 = view.launcher_layout(DipRect::new(0.0, 0.0, 576.0, h2));
        assert_eq!(l2.grid.height, 2.0 * 261.0 + 12.0);
        assert_eq!(h2 - l2.grid.bottom(), LAUNCHER_BOTTOM_MARGIN_DIP);
        assert_eq!(
            view.grid.layout.fit_complete_rows(l2.grid.height, 2),
            2
        );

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
        assert!(!view.rounded_artwork_cache.borrow().is_active());
    }

    #[test]
    fn tuning_mode_uses_compact_width_and_hydrates_factory_tau_and_gpu_range() {
        let mut view = QuickGamingView::new();
        assert_eq!(view.spec().width_dip, 576);
        view.set_tuning_context(
            [Some(28), Some(32), Some(56), Some(64), Some(96)],
            Some((5, 140)),
        );
        let saved = GameTuning {
            enabled: true,
            mode: preysense_contracts::PowerMode::Turbo,
            overrides: Overrides {
                limits: true,
                gpu: true,
                ..Default::default()
            },
        };
        let edit = GameEdit {
            game_id: "g1".to_string(),
            generation: 1,
            tuning: saved,
        };
        view.enter_tuning_mode(edit, saved, [Overrides::default(); 5], "Test Game".into(), Instant::now());
        assert_eq!(view.spec().width_dip, 460);
        let tuning = view.tuning.as_ref().unwrap();
        assert_eq!(tuning.tau_seconds(), 96);
        assert_eq!(tuning.gpu_power_cap.min, 5.0);
        assert_eq!(tuning.gpu_power_cap.max, 140.0);
    }
}
