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
    Button, ButtonVariant, GameCardItem, PasswordBox, PortraitGameCard, SearchBox, ThemedIcon,
    VirtualPortraitGrid, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};

use crate::automation_ids;
use crate::game_library_view_state::{
    GAMES_WINDOW_COLUMNS, GAMES_WINDOW_DEFAULT_ROWS, GameSortEntry, GameSortOrder, GameStoreKind,
    compute_portrait_grid_metrics, sort_games,
};
use crate::window_specs::WindowSurfaceId;

use super::artwork_cache::PortraitArtworkCache;
use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, clamped_portrait_grid_viewport,
    draw_clamped_portrait_grid, draw_localized_title_bar, finish_uia_root, push_close_button_uia,
    push_uia_node, standard_content_rect,
};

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
            pending_actions: Vec::new(),
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.artwork_cache.set_active(visible);
        if !visible {
            self.settings_popover_open = false;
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
        self.rebuild_grid();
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
        let toolbar = standard_content_rect(bounds, bar.bottom() + 10.0, 56.0);
        canvas.fill_rounded_rect(toolbar, RadiiTokens::CARD, theme.card_bg)?;
        let search_w = (toolbar.width - 24.0 - 150.0 - 92.0 - 106.0 - 32.0 - 26.0).max(120.0);
        ctx.draw_game_search(
            &self.search_box,
            canvas,
            DipRect::new(toolbar.x + 12.0, toolbar.y + 11.0, search_w, 34.0),
        )?;
        let mut bx = toolbar.x + 12.0 + search_w + 8.0;
        let sort_rect = DipRect::new(bx, toolbar.y + 12.0, 150.0, 32.0);
        canvas.fill_rounded_rect(sort_rect, RadiiTokens::CONTROL, theme.button_main)?;
        let sort_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            loc,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        let sort_label = match self.sort_order {
            GameSortOrder::LastPlayed => ctx.tr(StringKey::Last_Played),
            GameSortOrder::NameAsc => ctx.tr(StringKey::Name_A_Z),
            GameSortOrder::NameDesc => ctx.tr(StringKey::Name_Z_A),
            GameSortOrder::Store => ctx.tr(StringKey::Store),
            GameSortOrder::Favorites => ctx.tr(StringKey::Favorites),
            GameSortOrder::RecentlyAdded => ctx.tr(StringKey::Recently_Added),
        };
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
        bx += 156.0;
        let import_rect = DipRect::new(bx, toolbar.y + 12.0, 92.0, 32.0);
        canvas.fill_rounded_rect(import_rect, RadiiTokens::CONTROL, theme.button_main)?;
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
        bx += 98.0;
        let mut add_btn = Button::primary(ctx.tr(StringKey::Add_Game));
        add_btn.icon_key = Some("Lucide.Plus");
        add_btn.draw(
            canvas,
            DipRect::new(bx, toolbar.y + 12.0, 106.0, 32.0),
            theme,
            loc,
        )?;
        bx += 112.0;
        let mut gear = Button::new("", ButtonVariant::IconOnly);
        gear.icon_key = Some("Lucide.Settings");
        gear.draw(
            canvas,
            DipRect::new(bx, toolbar.y + 12.0, 32.0, 32.0),
            theme,
            loc,
        )?;

        // Virtualized 5-column portrait grid (or compact centered empty state)
        let grid_origin = DipPoint::new(bounds.x + 16.0, toolbar.bottom() + 10.0);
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
            let avail_h = (bounds.bottom() - grid_origin.y).max(0.0);
            draw_clamped_portrait_grid(&self.grid, canvas, grid_origin, avail_h, theme, loc)?;
        }

        // Anchored Library Settings popover
        if self.settings_popover_open {
            let pop = DipRect::new(toolbar.right() - 280.0, toolbar.bottom() + 4.0, 280.0, 96.0);
            canvas.fill_rounded_rect(pop, RadiiTokens::POPUP, theme.popup_bg)?;
            canvas.stroke_rounded_rect(pop, RadiiTokens::POPUP, theme.popup_border, 1.0)?;
            let input = DipRect::new(pop.x + 12.0, pop.y + 12.0, pop.width - 24.0, 30.0);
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
            clear_btn.draw(
                canvas,
                DipRect::new(pop.x + 12.0, input.bottom() + 12.0, pop.width - 24.0, 30.0),
                theme,
                loc,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
