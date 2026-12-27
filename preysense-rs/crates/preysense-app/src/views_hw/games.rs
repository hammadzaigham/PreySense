//! `Games.Window` — 5-column virtualized 2:3 portrait library (width 920, `ShowInTaskbar = true`).
//!
//! Contracts enforced (`DESIGN.md` §4):
//! - Single-row toolbar (`Search Games | Sort | Import | Add Game | Settings`) without game count.
//! - 5 columns × up to 3 complete rows of 165×248 2:3 `PortraitGameCard`s; whole-row scroll;
//!   work-area fallback reduces complete rows rather than clipping a partial row.
//! - NO card-level hover tooltip on `PortraitGameCard`.
//! - Anchored library settings popover (`RoundedPasswordBoxStyle` SteamGridDB key + Clear Cache).
//! - Lazy `PortraitArtworkCache` released immediately on hide/close.

use preysense_core::games::GameStorePlatform;
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, CardAction, GameCardItem, PasswordBox, PortraitGameCard, SearchBox,
    ThemedIcon, VirtualPortraitGrid, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};

use super::overlay_settings::PopupLayout;
use crate::automation_ids;
use crate::game_library_view_state::{
    GAMES_WINDOW_COLUMNS, GAMES_WINDOW_DEFAULT_ROWS, GameSortEntry, GameSortOrder, GameStoreKind,
    compute_portrait_grid_metrics, sort_games,
};
use crate::window_specs::WindowSurfaceId;
use preysense_ui::window::MouseButton;

use super::artwork_cache::PortraitArtworkCache;
use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, clamped_portrait_grid_viewport,
    draw_clamped_portrait_grid, draw_localized_title_bar, finish_uia_root, push_close_button_uia,
    push_uia_node, standard_content_rect,
};

/// Games and Quick Gaming use the same work-area clamping and slot_rect as
/// draw_clamped_portrait_grid, including centered incomplete launcher rows.
#[derive(Debug, Default)]
pub(super) struct GridPointer {
    hovered: Option<usize>,
    pressed: Option<(MouseButton, CardAction, String)>,
    wheel_remainder: f32,
}

impl GridPointer {
    pub(super) fn reset(&mut self, grid: &mut VirtualPortraitGrid) {
        if let Some(card) = self.hovered.take().and_then(|i| grid.items.get_mut(i)) {
            card.is_hovered = false;
            card.is_pressed = false;
            card.configure_hovered = false;
            card.favorite_hovered = false;
        }
        self.pressed = None;
        self.wheel_remainder = 0.0;
    }

    fn slot(grid: &VirtualPortraitGrid, area: DipRect, pt: DipPoint) -> Option<(usize, DipRect)> {
        if !area.contains(pt) {
            return None;
        }
        let (rows, scroll) = clamped_portrait_grid_viewport(grid, area.height);
        let cols = grid.layout.columns.max(1);
        for i in scroll * cols..((scroll + rows) * cols).min(grid.items.len()) {
            let r = grid.layout.slot_rect(i, grid.items.len(), scroll);
            let rect = DipRect::new(area.x + r.x, area.y + r.y, r.width, r.height);
            if rect.contains(pt) {
                return Some((i, rect));
            }
        }
        None
    }

    pub(super) fn hover(
        &mut self,
        grid: &mut VirtualPortraitGrid,
        area: DipRect,
        pt: DipPoint,
    ) -> bool {
        let slot = Self::slot(grid, area, pt);
        let next = slot.map(|(i, _)| i);
        let changed = self.hovered != next;
        if changed && let Some(card) = self.hovered.and_then(|i| grid.items.get_mut(i)) {
            card.is_hovered = false;
            card.configure_hovered = false;
            card.favorite_hovered = false;
            card.is_pressed = false;
        }
        self.hovered = next;
        let Some((i, r)) = slot else {
            return changed;
        };
        let card = &mut grid.items[i];
        card.is_hovered = true;
        let action = card.hit_test_action(r, pt);
        let configure = action == Some(CardAction::Configure);
        let favorite = action == Some(CardAction::ToggleFavorite);
        let repaint =
            changed || card.configure_hovered != configure || card.favorite_hovered != favorite;
        card.configure_hovered = configure;
        card.favorite_hovered = favorite;
        card.is_pressed = self
            .pressed
            .as_ref()
            .is_some_and(|(_, _, id)| *id == card.item.id);
        repaint
    }

    fn target(
        &mut self,
        grid: &mut VirtualPortraitGrid,
        area: DipRect,
        pt: DipPoint,
        button: MouseButton,
    ) -> Option<(MouseButton, CardAction, String)> {
        self.hover(grid, area, pt);
        let i = self.hovered?;
        let card = &mut grid.items[i];
        let action = if button == MouseButton::Right || card.configure_hovered {
            CardAction::Configure
        } else if card.favorite_hovered {
            CardAction::ToggleFavorite
        } else {
            CardAction::Launch
        };
        Some((button, action, card.item.id.clone()))
    }

    pub(super) fn down(
        &mut self,
        grid: &mut VirtualPortraitGrid,
        area: DipRect,
        pt: DipPoint,
        button: MouseButton,
    ) -> bool {
        self.pressed = self.target(grid, area, pt, button);
        if let Some(i) = self.hovered {
            grid.items[i].is_pressed = true;
        }
        self.pressed.is_some()
    }

    pub(super) fn up(
        &mut self,
        grid: &mut VirtualPortraitGrid,
        area: DipRect,
        pt: DipPoint,
        button: MouseButton,
    ) -> Option<(CardAction, String)> {
        let pressed = self.pressed.take()?;
        if self.target(grid, area, pt, button).as_ref() != Some(&pressed) {
            return None;
        }
        Some((pressed.1, pressed.2))
    }

    pub(super) fn wheel(
        &mut self,
        grid: &mut VirtualPortraitGrid,
        area: DipRect,
        pt: DipPoint,
        delta: f32,
    ) -> bool {
        if !area.contains(pt) || !delta.is_finite() {
            return false;
        }
        self.wheel_remainder += delta;
        let steps = self.wheel_remainder.trunc() as i32;
        self.wheel_remainder -= steps as f32;
        let (rows, scroll) = clamped_portrait_grid_viewport(grid, area.height);
        let next = grid
            .layout
            .scroll_by_wheel(scroll, steps, rows, grid.total_rows());
        if next == scroll {
            return false;
        }
        self.pressed = None;
        grid.scroll_row = next;
        self.hover(grid, area, pt);
        true
    }
}

const SORTS: [(GameSortOrder, StringKey); 6] = [
    (GameSortOrder::LastPlayed, StringKey::Last_Played),
    (GameSortOrder::NameAsc, StringKey::Name_A_Z),
    (GameSortOrder::NameDesc, StringKey::Name_Z_A),
    (GameSortOrder::Store, StringKey::Store),
    (GameSortOrder::Favorites, StringKey::Favorites),
    (GameSortOrder::RecentlyAdded, StringKey::Recently_Added),
];
const IMPORTS: [(Option<GameStorePlatform>, StringKey); 6] = [
    (None, StringKey::Import_All_Stores),
    (Some(GameStorePlatform::Steam), StringKey::Store_Steam),
    (Some(GameStorePlatform::Epic), StringKey::Store_Epic),
    (Some(GameStorePlatform::Gog), StringKey::Store_Gog),
    (Some(GameStorePlatform::Xbox), StringKey::Store_Xbox),
    (Some(GameStorePlatform::Standalone), StringKey::Scan_Folder),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Menu {
    Sort,
    Import,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Search,
    Menu(Menu),
    Item(usize),
    Add,
    Gear,
    Key,
    Clear,
}

struct Layout {
    toolbar: DipRect,
    search: DipRect,
    sort: DipRect,
    import: DipRect,
    add: DipRect,
    gear: DipRect,
    grid: DipRect,
    pop: DipRect,
    input: DipRect,
    clear: DipRect,
}
impl Layout {
    fn new(bounds: DipRect) -> Self {
        let toolbar = standard_content_rect(
            bounds,
            bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 10.0,
            56.0,
        );
        let y = toolbar.y + 12.0;
        let search = DipRect::new(
            toolbar.x + 12.0,
            y - 1.0,
            (toolbar.width - 430.0).max(120.0),
            34.0,
        );
        let sort = DipRect::new(search.right() + 8.0, y, 150.0, 32.0);
        let import = DipRect::new(sort.right() + 6.0, y, 92.0, 32.0);
        let add = DipRect::new(import.right() + 6.0, y, 106.0, 32.0);
        let gear = DipRect::new(add.right() + 6.0, y, 32.0, 32.0);
        let top = toolbar.bottom() + 10.0;
        let grid = DipRect::new(
            bounds.x + 16.0,
            top,
            bounds.width - 32.0,
            (bounds.bottom() - top).max(0.0),
        );
        let pop = DipRect::new(toolbar.right() - 280.0, toolbar.bottom() + 4.0, 280.0, 96.0);
        let input = DipRect::new(pop.x + 12.0, pop.y + 12.0, pop.width - 24.0, 30.0);
        let clear = DipRect::new(input.x, input.bottom() + 12.0, input.width, 30.0);
        Self {
            toolbar,
            search,
            sort,
            import,
            add,
            gear,
            grid,
            pop,
            input,
            clear,
        }
    }
    fn popup(&self, bounds: DipRect, menu: Menu) -> PopupLayout {
        match menu {
            Menu::Sort => PopupLayout::new(bounds, self.sort, SORTS.len()),
            Menu::Import => PopupLayout::new(bounds, self.import, IMPORTS.len()),
        }
    }
}

/// Library entry metadata displayed inside `Games.Window`.
#[derive(Debug, Clone)]
pub struct LibraryGameEntry {
    pub sort: GameSortEntry,
    pub artwork_path: Option<String>,
    pub has_app_icon: bool,
}

/// View state for `Games.Window`.
#[derive(Debug)]
pub struct GamesLibraryView {
    pub title_bar: WindowTitleBar,
    pub search_box: SearchBox,
    pub sort_order: GameSortOrder,
    pub settings_popover_open: bool,
    pub steam_grid_db_key_box: PasswordBox,
    pub grid: VirtualPortraitGrid,
    pub artwork_cache: PortraitArtworkCache,
    pub all_games: Vec<LibraryGameEntry>,
    pub status_text: Option<String>,
    pointer: GridPointer,
    menu: Option<Menu>,
    hover: Option<Target>,
    pressed: Option<Target>,
    pending_actions: Vec<HwViewAction>,
}

impl Default for GamesLibraryView {
    fn default() -> Self {
        Self::new()
    }
}

impl GamesLibraryView {
    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::games::WINDOW);
        let mut search_box = SearchBox::new("");
        search_box.inner.automation_id = "Games.SearchBox".to_string();
        let mut key_box = PasswordBox::new("");
        key_box.automation_id = "Games.SteamGridDbApiKeyBox".to_string();
        Self {
            title_bar,
            search_box,
            sort_order: GameSortOrder::LastPlayed,
            settings_popover_open: false,
            steam_grid_db_key_box: key_box,
            grid: VirtualPortraitGrid::games_library(),
            artwork_cache: PortraitArtworkCache::default(),
            all_games: Vec::new(),
            status_text: None,
            pointer: GridPointer::default(),
            menu: None,
            hover: None,
            pressed: None,
            pending_actions: Vec::new(),
        }
    }

    fn hit(&self, pt: DipPoint, bounds: DipRect) -> Option<Target> {
        let l = Layout::new(bounds);
        if let Some(menu) = self.menu {
            return l.popup(bounds, menu).hit(pt).map(Target::Item);
        }
        if l.gear.contains(pt) {
            return Some(Target::Gear);
        }
        if self.settings_popover_open {
            return if l.input.contains(pt) {
                Some(Target::Key)
            } else if l.clear.contains(pt) {
                Some(Target::Clear)
            } else {
                None
            };
        }
        [
            (l.search, Target::Search),
            (l.sort, Target::Menu(Menu::Sort)),
            (l.import, Target::Menu(Menu::Import)),
            (l.add, Target::Add),
        ]
        .into_iter()
        .find_map(|(r, t)| r.contains(pt).then_some(t))
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.artwork_cache.set_active(visible);
        if !visible {
            self.pointer.reset(&mut self.grid);
            self.settings_popover_open = false;
            self.search_box.inner.focused = false;
            self.steam_grid_db_key_box.focused = false;
            self.menu = None;
            self.hover = None;
            self.pressed = None;
        }
    }

    pub fn set_games(&mut self, games: Vec<LibraryGameEntry>) {
        self.all_games = games;
        self.rebuild_grid();
    }

    pub fn set_sort_order(&mut self, order: GameSortOrder) {
        self.sort_order = order;
        self.rebuild_grid();
    }

    pub fn set_search_query(&mut self, query: &str) {
        self.search_box.inner.set_text(query);
        self.rebuild_grid();
    }

    pub fn rebuild_grid(&mut self) {
        self.pointer.reset(&mut self.grid);
        let needle = self.search_box.inner.text().trim().to_ascii_lowercase();
        let mut sort_entries: Vec<GameSortEntry> = self
            .all_games
            .iter()
            .filter(|g| {
                needle.is_empty() || g.sort.display_name.to_ascii_lowercase().contains(&needle)
            })
            .map(|g| g.sort.clone())
            .collect();
        sort_games(&mut sort_entries, self.sort_order);

        self.grid.items = sort_entries
            .into_iter()
            .map(|entry| {
                let meta = self.all_games.iter().find(|g| g.sort.id == entry.id);
                let mut card = PortraitGameCard::new(
                    GameCardItem {
                        id: entry.id,
                        display_name: entry.display_name,
                        is_favorite: entry.favorite,
                        has_artwork: meta.is_some_and(|m| m.artwork_path.is_some()),
                        has_app_icon: meta.is_some_and(|m| m.has_app_icon),
                    },
                    false,
                );
                card.automation_prefix = "Games".to_string();
                card
            })
            .collect();
        self.grid.scroll_row = 0;
    }

    pub fn launch_game(&mut self, game_id: String) {
        self.pending_actions.push(HwViewAction::LaunchGame(game_id));
    }

    pub fn configure_game(&mut self, game_id: String) {
        self.pending_actions
            .push(HwViewAction::OpenGameConfig(game_id));
    }

    pub fn toggle_favorite(&mut self, game_id: String) {
        if let Some(g) = self.all_games.iter_mut().find(|g| g.sort.id == game_id) {
            g.sort.favorite = !g.sort.favorite;
        }
        let scroll = self.grid.scroll_row;
        self.rebuild_grid();
        self.grid.scroll_row = scroll;
        self.pending_actions
            .push(HwViewAction::ToggleFavorite(game_id));
    }

    pub fn open_discovery(&mut self, store: Option<GameStorePlatform>) {
        self.pending_actions
            .push(HwViewAction::OpenGameDiscovery(store));
    }

    pub fn add_game_manual(&mut self) {
        self.pending_actions.push(HwViewAction::AddGameManual);
    }

    pub fn toggle_settings_popover(&mut self) {
        self.pointer.reset(&mut self.grid);
        self.steam_grid_db_key_box.focused = false;
        self.settings_popover_open = !self.settings_popover_open;
    }

    pub fn update_steam_grid_db_key(&mut self, key: String) {
        self.steam_grid_db_key_box.set_secret(key.clone());
        self.pending_actions
            .push(HwViewAction::UpdateSteamGridDbApiKey(key));
    }

    pub fn clear_artwork_cache(&mut self) {
        self.artwork_cache.clear();
        self.pending_actions.push(HwViewAction::ClearArtworkCache);
    }

    pub fn convert_store_platform(platform: GameStorePlatform) -> GameStoreKind {
        match platform {
            GameStorePlatform::Epic => GameStoreKind::Epic,
            GameStorePlatform::Gog => GameStoreKind::Gog,
            GameStorePlatform::Steam => GameStoreKind::Steam,
            GameStorePlatform::Xbox => GameStoreKind::Xbox,
            GameStorePlatform::Standalone => GameStoreKind::Standalone,
        }
    }
}

impl HwViewSurface for GamesLibraryView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Games
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Games).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let chrome_h = SpacingTokens::TITLE_BAR_HEIGHT + 74.0 + 24.0;
        let body_h = if self.grid.items.is_empty() {
            240.0
        } else {
            let metrics = compute_portrait_grid_metrics(
                GAMES_WINDOW_COLUMNS,
                GAMES_WINDOW_DEFAULT_ROWS,
                ctx.max_work_height_dip() as f64,
                chrome_h as f64,
            );
            metrics.viewport_height_dip as f32
        };
        (chrome_h + body_h).min(ctx.max_work_height_dip())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, _ctx: &HwViewContext) -> bool {
        let next = self.hit(pt, bounds);
        let changed = std::mem::replace(&mut self.hover, next) != next;
        if self.menu.is_some() || self.settings_popover_open {
            return changed;
        }
        self.pointer
            .hover(&mut self.grid, Layout::new(bounds).grid, pt)
            || changed
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        let l = Layout::new(bounds);
        let target = self.hit(pt, bounds);
        let was_focused = self.search_box.inner.focused || self.steam_grid_db_key_box.focused;
        self.search_box.inner.focused = false;
        self.steam_grid_db_key_box.focused = false;
        self.pressed = target.filter(|_| button == MouseButton::Left);
        if self.pressed.is_some() {
            return true;
        }
        if self.menu.take().is_some() {
            return true;
        }
        if self.settings_popover_open {
            if !l.pop.contains(pt) {
                self.toggle_settings_popover();
            }
            return true;
        }
        self.pointer.down(&mut self.grid, l.grid, pt, button) || was_focused
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        let l = Layout::new(bounds);
        if let Some(target) = self.pressed.take() {
            if button != MouseButton::Left || self.hit(pt, bounds) != Some(target) {
                return true;
            }
            match target {
                Target::Search => {
                    self.search_box.inner.focused = true;
                    if self.search_box.handle_click(l.search, pt) {
                        self.rebuild_grid();
                    }
                }
                Target::Menu(menu) => {
                    self.pointer.reset(&mut self.grid);
                    self.menu = Some(menu);
                }
                Target::Item(i) => match self.menu.take() {
                    Some(Menu::Sort) => self.set_sort_order(SORTS[i].0),
                    Some(Menu::Import) => self.open_discovery(IMPORTS[i].0),
                    None => {}
                },
                Target::Add => self.add_game_manual(),
                Target::Gear => self.toggle_settings_popover(),
                Target::Key => self.steam_grid_db_key_box.focused = true,
                Target::Clear => self.clear_artwork_cache(),
            }
            return true;
        }
        if let Some((action, id)) = self.pointer.up(&mut self.grid, l.grid, pt, button) {
            match action {
                CardAction::Launch => self.launch_game(id),
                CardAction::Configure => self.configure_game(id),
                CardAction::ToggleFavorite => self.toggle_favorite(id),
            }
            return true;
        }
        false
    }

    fn handle_key_down(&mut self, vk: u16, _ctx: &HwViewContext) -> bool {
        if vk != 0x1b {
            return false;
        }
        if self.settings_popover_open {
            self.toggle_settings_popover();
            return true;
        }
        self.menu.take().is_some()
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if self.settings_popover_open || self.menu.is_some() {
            return false;
        }
        self.pointer
            .wheel(&mut self.grid, Layout::new(bounds).grid, pt, delta)
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn on_hidden(&mut self) {
        self.set_visible(false);
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1701;
        let mut children = Vec::new();
        push_uia_node(
            store,
            root_id,
            &mut children,
            1702,
            "Games.SearchBox",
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
            1703,
            "Games.SortDropdown",
            ctx.tr(StringKey::Sort),
            UiaControlKind::ComboBox,
            origin_px,
            true,
            Some(format!("{:?}", self.sort_order)),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1704,
            "Games.ImportToolbar",
            ctx.tr(StringKey::Import),
            UiaControlKind::Button,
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
            1705,
            "Games.BtnLibrarySettings",
            ctx.tr(StringKey::Game_Library),
            UiaControlKind::Button,
            origin_px,
            true,
            None,
            Some(self.settings_popover_open),
            None,
            None,
        );
        if self.settings_popover_open {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1706,
                "Games.SteamGridDbApiKeyBox",
                ctx.tr(StringKey::SteamGridDB_API_Key),
                UiaControlKind::PasswordEdit,
                origin_px,
                true,
                None,
                None,
                None,
                None,
            );
        }
        let chrome_h = SpacingTokens::TITLE_BAR_HEIGHT + 74.0 + 24.0;
        let metrics = compute_portrait_grid_metrics(
            GAMES_WINDOW_COLUMNS,
            GAMES_WINDOW_DEFAULT_ROWS,
            ctx.max_work_height_dip() as f64,
            chrome_h as f64,
        );
        let avail_grid_h = metrics.viewport_height_dip as f32;
        let (visible_rows, scroll_row) = clamped_portrait_grid_viewport(&self.grid, avail_grid_h);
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
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1720 + slot_i,
                    &format!("Games.Card.{}", item.item.id),
                    &item.item.display_name,
                    UiaControlKind::Button,
                    origin_px,
                    true,
                    None,
                    None,
                    None,
                    None,
                );
                slot_i += 1;
            }
        }
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::games::WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::games::WINDOW,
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
            ctx.tr(StringKey::Games),
        )?;

        // Toolbar card: Search | Sort | Import | Add Game | Settings gear
        let l = Layout::new(bounds);
        let toolbar = l.toolbar;
        canvas.fill_rounded_rect(toolbar, RadiiTokens::CARD, theme.card_bg)?;
        ctx.draw_game_search(&self.search_box, canvas, l.search)?;
        let sort_rect = l.sort;
        let color = |m| {
            if self.hover == Some(Target::Menu(m)) {
                theme.button_hover
            } else {
                theme.button_main
            }
        };
        canvas.fill_rounded_rect(sort_rect, RadiiTokens::CONTROL, color(Menu::Sort))?;
        let sort_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            loc,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        let selected = SORTS
            .iter()
            .position(|(s, _)| *s == self.sort_order)
            .unwrap_or(0);
        let sort_label = ctx.tr(SORTS[selected].1);
        canvas.draw_text(
            sort_label,
            DipRect::new(
                sort_rect.x + 12.0,
                sort_rect.y,
                (sort_rect.width - 36.0).max(0.0),
                sort_rect.height,
            ),
            &sort_fmt,
            theme.text_primary,
            None,
        )?;
        ThemedIcon::stroke("Lucide.ChevronDown").draw(
            canvas,
            DipRect::new(
                sort_rect.right() - 22.0,
                sort_rect.center_y() - 6.0,
                12.0,
                12.0,
            ),
            theme.text_secondary,
        )?;
        let import_rect = l.import;
        canvas.fill_rounded_rect(import_rect, RadiiTokens::CONTROL, color(Menu::Import))?;
        canvas.draw_text(
            ctx.tr(StringKey::Import),
            DipRect::new(
                import_rect.x + 12.0,
                import_rect.y,
                (import_rect.width - 32.0).max(0.0),
                import_rect.height,
            ),
            &sort_fmt,
            theme.text_primary,
            None,
        )?;
        ThemedIcon::stroke("Lucide.ChevronDown").draw(
            canvas,
            DipRect::new(
                import_rect.right() - 20.0,
                import_rect.center_y() - 6.0,
                12.0,
                12.0,
            ),
            theme.text_secondary,
        )?;
        let mut add_btn = Button::primary(ctx.tr(StringKey::Add_Game));
        add_btn.icon_key = Some("Lucide.Plus");
        add_btn.state.hovered = self.hover == Some(Target::Add);
        add_btn.draw(canvas, l.add, theme, loc)?;
        let mut gear = Button::new("", ButtonVariant::IconOnly);
        gear.icon_key = Some("Lucide.Settings");
        gear.state.hovered = self.hover == Some(Target::Gear);
        gear.draw(canvas, l.gear, theme, loc)?;
        let grid_origin = DipPoint::new(l.grid.x, l.grid.y);
        if self.grid.items.is_empty() {
            let avail_h = (bounds.bottom() - grid_origin.y - 16.0).max(120.0);
            let group_h = 64.0 + 14.0 + 26.0;
            let top_y = grid_origin.y + (avail_h - group_h) * 0.5;
            let badge_size = 64.0;
            let badge = DipRect::new(
                bounds.center_x() - badge_size * 0.5,
                top_y,
                badge_size,
                badge_size,
            );
            canvas.fill_rounded_rect(badge, badge_size * 0.5, theme.accent.with_alpha(36))?;
            ThemedIcon::stroke("Lucide.Gamepad2").draw(
                canvas,
                DipRect::new(badge.center_x() - 14.0, badge.center_y() - 14.0, 28.0, 28.0),
                theme.accent.with_alpha(230),
            )?;
            let empty_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_TITLE,
                TextWeight::SemiBold,
                loc,
            )
            .with_align(TextAlign::Center, VerticalAlign::Center);
            canvas.draw_text(
                ctx.tr(StringKey::No_games_in_your_library),
                DipRect::new(
                    bounds.x + 40.0,
                    badge.bottom() + 14.0,
                    bounds.width - 80.0,
                    26.0,
                ),
                &empty_fmt,
                theme.text_primary,
                None,
            )?;
        } else {
            let avail_h = l.grid.height;
            draw_clamped_portrait_grid(&self.grid, canvas, grid_origin, avail_h, theme, loc)?;
        }

        // Anchored Library Settings popover
        if self.settings_popover_open {
            let pop = l.pop;
            canvas.fill_rounded_rect(pop, RadiiTokens::POPUP, theme.popup_bg)?;
            canvas.stroke_rounded_rect(pop, RadiiTokens::POPUP, theme.popup_border, 1.0)?;
            let input = l.input;
            let key_box = &self.steam_grid_db_key_box;
            if key_box.secret().is_empty() {
                let mut empty = key_box.clone();
                empty.placeholder = ctx.tr(StringKey::SteamGridDB_API_Key).to_string();
                empty.draw(canvas, input, theme, loc)?;
            } else {
                key_box.draw(canvas, input, theme, loc)?;
            }
            let mut clear_btn =
                Button::new(ctx.tr(StringKey::Clear_Cache), ButtonVariant::Standard);
            clear_btn.icon_key = Some("Lucide.RotateCcw");
            clear_btn.state.hovered = self.hover == Some(Target::Clear);
            clear_btn.draw(canvas, l.clear, theme, loc)?;
        }
        if let Some(menu) = self.menu {
            let hovered = if let Some(Target::Item(i)) = self.hover {
                Some(i)
            } else {
                None
            };
            l.popup(bounds, menu).draw(
                canvas,
                ctx,
                (menu == Menu::Sort).then_some(selected),
                hovered,
                |i| {
                    ctx.tr(match menu {
                        Menu::Sort => SORTS[i].1,
                        Menu::Import => IMPORTS[i].1,
                    })
                    .to_string()
                },
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::overlay_settings::click;
    use super::*;

    #[test]
    fn toolbar_popups_focus_clear_and_dispatch_expected_actions() {
        let mut v = GamesLibraryView::new();
        let b = DipRect::new(0.0, 0.0, 920.0, 666.0);
        let l = Layout::new(b);
        click(&mut v, b, l.search);
        assert!(v.search_box.inner.focused);
        v.set_search_query("Title");
        let clear = v.search_box.clear_button_rect(l.search).unwrap();
        click(&mut v, b, clear);
        assert!(v.search_box.inner.text().is_empty());
        for (i, (sort, _)) in SORTS.iter().enumerate() {
            click(&mut v, b, l.sort);
            click(&mut v, b, l.popup(b, Menu::Sort).row(i));
            assert_eq!(v.sort_order, *sort);
            assert_eq!(v.menu, None);
        }
        for (i, (store, _)) in IMPORTS.iter().enumerate() {
            click(&mut v, b, l.import);
            click(&mut v, b, l.popup(b, Menu::Import).row(i));
            assert_eq!(
                v.drain_actions(),
                vec![HwViewAction::OpenGameDiscovery(*store)]
            );
        }
        click(&mut v, b, l.add);
        click(&mut v, b, l.gear);
        click(&mut v, b, l.input);
        assert!(v.steam_grid_db_key_box.focused);
        assert!(!v.search_box.inner.focused);
        click(&mut v, b, l.clear);
        click(&mut v, b, l.gear);
        assert!(!v.settings_popover_open);
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::AddGameManual, HwViewAction::ClearArtworkCache]
        );
    }

    #[test]
    fn scrolled_cards_route_overlays_and_cancel_mismatched_releases() {
        let mut v = GamesLibraryView::new();
        v.set_games(sample_games(20));
        let ctx = HwViewContext::default();
        let b = DipRect::new(0.0, 0.0, 920.0, 410.0);
        let l = Layout::new(b);
        let pt = DipPoint::new(l.grid.x + 70.0, l.grid.y + 100.0);
        assert!(v.handle_mouse_wheel(pt, -2.0, b, &ctx));
        assert_eq!(v.grid.scroll_row, 2);
        let (i, r) = GridPointer::slot(&v.grid, l.grid, pt).unwrap();
        assert_eq!(i, 10);
        let configure = v.grid.items[i].configure_button_rect(r);
        let favorite = v.grid.items[i].favorite_button_rect(r);
        click(&mut v, b, r);
        click(&mut v, b, configure);
        click(&mut v, b, favorite);
        assert!(v.grid.items[i].item.is_favorite);
        v.handle_pointer_down(pt, MouseButton::Right, b, &ctx);
        v.handle_pointer_up(pt, MouseButton::Right, b, &ctx);
        v.handle_pointer_down(pt, MouseButton::Left, b, &ctx);
        v.handle_pointer_up(
            DipPoint::new(l.grid.x + 220.0, pt.y),
            MouseButton::Left,
            b,
            &ctx,
        );
        click(&mut v, b, l.gear);
        click(&mut v, b, r);
        assert!(!v.settings_popover_open);
        assert_eq!(
            v.drain_actions(),
            vec![
                HwViewAction::LaunchGame("id-10".into()),
                HwViewAction::OpenGameConfig("id-10".into()),
                HwViewAction::ToggleFavorite("id-10".into()),
                HwViewAction::OpenGameConfig("id-10".into()),
            ]
        );
    }

    fn sample_games(count: usize) -> Vec<LibraryGameEntry> {
        (0..count)
            .map(|i| LibraryGameEntry {
                sort: GameSortEntry {
                    id: format!("id-{i}"),
                    display_name: format!("Title {i}"),
                    store: GameStoreKind::Steam,
                    favorite: i == 0,
                    last_played_unix_secs: 1000 - i as i64,
                    added_unix_secs: i as i64,
                },
                artwork_path: None,
                has_app_icon: false,
            })
            .collect()
    }

    #[test]
    fn games_5_col_grid_has_no_card_tooltip_and_releases_artwork_on_hide() {
        let mut view = GamesLibraryView::new();
        assert_eq!(view.spec().width_dip, 920);
        assert!(view.spec().show_in_taskbar);
        assert_eq!(view.grid.layout.columns, 5);
        assert!(!view.search_box.inner.focused); // NO auto-focus on open

        view.set_visible(true);
        view.set_games(sample_games(20));
        assert_eq!(view.grid.realized_slots(DipPoint::new(0.0, 0.0)).len(), 15);
        for card in &view.grid.items {
            assert_eq!(card.card_tooltip(), None);
        }

        // Password box masks secret and never exposes plaintext in Debug.
        view.update_steam_grid_db_key("sgdb_secret_123".into());
        assert!(!format!("{:?}", view.steam_grid_db_key_box).contains("sgdb_secret_123"));

        view.on_hidden();
        assert!(!view.artwork_cache.is_active());
    }

    #[test]
    fn uia_tracks_scrolled_realized_rows_and_work_area_clamps_whole_rows() {
        let mut view = GamesLibraryView::new();
        view.set_games(sample_games(20));
        view.grid.scroll_row = 1;
        let ctx = HwViewContext {
            work_area: PxRect::new(0, 0, 1280, 720),
            ..Default::default()
        };
        let (vis_rows, clamped_scroll) = clamped_portrait_grid_viewport(&view.grid, 560.0);
        assert_eq!(vis_rows, 2);
        assert_eq!(clamped_scroll, 1);

        let mut store = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 920, 680));
        // Realized cards start at row 1 (index 5 = "id-5"), NOT row 0 ("id-0").
        assert_eq!(
            store.get(1720).map(|n| n.automation_id.as_str()),
            Some("Games.Card.id-5")
        );
        assert!(store.get(1730).is_none());
    }
}
