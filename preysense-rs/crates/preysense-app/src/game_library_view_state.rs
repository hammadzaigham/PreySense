//! Games library sorting and whole-row portrait-card viewport math matching
//! `DESIGN.md` (Games: 920 DIP, 5×3 rows; QuickGaming: 560 DIP, 3×2 rows;
//! 165×248 DIP 2:3 slots, 12 DIP spacing, whole-row work-area fallback).

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GameSortOrder {
    #[default]
    LastPlayed,
    NameAsc,
    NameDesc,
    Store,
    Favorites,
    RecentlyAdded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameStoreKind {
    Epic,
    Gog,
    Steam,
    Xbox,
    Standalone,
}

impl GameStoreKind {
    pub const fn loc_key(self) -> &'static str {
        match self {
            Self::Epic => "Store_Epic",
            Self::Gog => "Store_Gog",
            Self::Steam => "Store_Steam",
            Self::Xbox => "Store_Xbox",
            Self::Standalone => "Store_Standalone",
        }
    }
}

pub const PORTRAIT_CARD_WIDTH_DIP: f64 = 165.0;
pub const PORTRAIT_CARD_HEIGHT_DIP: f64 = 247.5;
pub const PORTRAIT_CARD_SPACING_DIP: f64 = 12.0;

pub const GAMES_WINDOW_COLUMNS: usize = 5;
pub const GAMES_WINDOW_DEFAULT_ROWS: usize = 3;
pub const GAMES_WINDOW_WIDTH_DIP: f64 = 920.0;
pub const GAMES_WINDOW_BOTTOM_MARGIN_DIP: f64 = 16.0;

pub const LAUNCHER_COLUMNS: usize = 3;
pub const LAUNCHER_DEFAULT_ROWS: usize = 2;
pub const LAUNCHER_WIDTH_DIP: f64 = 560.0;
pub const LAUNCHER_OUTER_MARGIN_DIP: f64 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PortraitGridMetrics {
    pub columns: usize,
    pub visible_rows: usize,
    pub slot_height_dip: f64,
    pub viewport_height_dip: f64,
}

/// DPI-snapped row pitch matching `GamesLibraryViewport.RowHeightForDpi(scale)`.
pub fn row_height_for_dpi(scale: f64) -> f64 {
    let one_row = PORTRAIT_CARD_HEIGHT_DIP + PORTRAIT_CARD_SPACING_DIP;
    let effective = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    (one_row * effective).ceil() / effective
}

/// Computes whole-row viewport sizing matching `GamesLibraryViewport.FitVisibleRows`.
pub fn compute_portrait_grid_metrics(
    columns: usize,
    desired_rows: usize,
    available_height_dip: f64,
    chrome_height_dip: f64,
) -> PortraitGridMetrics {
    compute_portrait_grid_metrics_for_dpi(
        columns,
        desired_rows,
        available_height_dip,
        chrome_height_dip,
        1.0,
    )
}

/// DPI-aware whole-row viewport sizing matching `GamesWindow.ApplyContentBasedHeight`.
pub fn compute_portrait_grid_metrics_for_dpi(
    columns: usize,
    desired_rows: usize,
    available_height_dip: f64,
    chrome_height_dip: f64,
    dpi_scale: f64,
) -> PortraitGridMetrics {
    let slot_height = row_height_for_dpi(dpi_scale);
    let max_body = (available_height_dip - chrome_height_dip).max(0.0);
    let max_complete_rows = ((max_body + 0.0001) / slot_height).floor() as usize;
    let visible_rows = max_complete_rows.min(desired_rows);
    PortraitGridMetrics {
        columns,
        visible_rows,
        slot_height_dip: slot_height,
        viewport_height_dip: visible_rows as f64 * slot_height,
    }
}

/// Computes the inclusive `[start_row, end_row_exclusive)` range for row virtualization.
pub fn visible_row_range(
    total_items: usize,
    columns: usize,
    scroll_offset_dip: f64,
    viewport_height_dip: f64,
    overscan_rows: usize,
) -> (usize, usize) {
    if total_items == 0 || columns == 0 {
        return (0, 0);
    }
    let total_rows = total_items.div_ceil(columns);
    let slot_height = row_height_for_dpi(1.0);
    let first = (scroll_offset_dip.max(0.0) / slot_height).floor() as usize;
    let visible_count = (viewport_height_dip.max(0.0) / slot_height).ceil() as usize;
    let start = first.saturating_sub(overscan_rows).min(total_rows);
    let end = first
        .saturating_add(visible_count)
        .saturating_add(overscan_rows)
        .min(total_rows);
    (start, end)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameSortEntry {
    pub id: String,
    pub display_name: String,
    pub store: GameStoreKind,
    pub favorite: bool,
    pub last_played_unix_secs: i64,
    pub added_unix_secs: i64,
}

pub fn sort_games(entries: &mut [GameSortEntry], order: GameSortOrder) {
    entries.sort_by(|a, b| {
        let name_cmp = a
            .display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
            .then_with(|| a.display_name.cmp(&b.display_name))
            .then_with(|| a.id.cmp(&b.id));
        match order {
            GameSortOrder::LastPlayed => b
                .last_played_unix_secs
                .cmp(&a.last_played_unix_secs)
                .then(name_cmp),
            GameSortOrder::NameAsc => name_cmp,
            GameSortOrder::NameDesc => name_cmp.reverse(),
            GameSortOrder::Store => a.store.loc_key().cmp(b.store.loc_key()).then(name_cmp),
            GameSortOrder::Favorites => b.favorite.cmp(&a.favorite).then(name_cmp),
            GameSortOrder::RecentlyAdded => {
                b.added_unix_secs.cmp(&a.added_unix_secs).then(name_cmp)
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_whole_portrait_rows_without_clipping() {
        let normal = compute_portrait_grid_metrics(GAMES_WINDOW_COLUMNS, 3, 1080.0, 140.0);
        assert_eq!(normal.visible_rows, 3);
        assert_eq!(normal.viewport_height_dip, 3.0 * row_height_for_dpi(1.0));
        assert_eq!(row_height_for_dpi(1.0), 260.0);
        assert_eq!(row_height_for_dpi(1.25), 260.0);
        assert_eq!(row_height_for_dpi(1.5), 260.0);

        let tight = compute_portrait_grid_metrics(GAMES_WINDOW_COLUMNS, 3, 720.0, 140.0);
        assert_eq!(tight.visible_rows, 2);
        assert_eq!(visible_row_range(23, 5, 260.0, 520.0, 0), (1, 3));
    }

    #[test]
    fn sorts_by_last_played_favorites_and_store() {
        let mut items = vec![
            GameSortEntry {
                id: "1".into(),
                display_name: "Beta".into(),
                store: GameStoreKind::Steam,
                favorite: false,
                last_played_unix_secs: 100,
                added_unix_secs: 10,
            },
            GameSortEntry {
                id: "2".into(),
                display_name: "Alpha".into(),
                store: GameStoreKind::Epic,
                favorite: true,
                last_played_unix_secs: 50,
                added_unix_secs: 20,
            },
        ];
        sort_games(&mut items, GameSortOrder::LastPlayed);
        assert_eq!(items[0].id, "1");
        sort_games(&mut items, GameSortOrder::Favorites);
        assert_eq!(items[0].id, "2");
        sort_games(&mut items, GameSortOrder::Store);
        assert_eq!(items[0].id, "2");

        let mut unicode = vec![
            GameSortEntry {
                id: "1".into(),
                display_name: "café".into(),
                store: GameStoreKind::Standalone,
                favorite: false,
                last_played_unix_secs: 0,
                added_unix_secs: 0,
            },
            GameSortEntry {
                id: "2".into(),
                display_name: "CAFÉ".into(),
                store: GameStoreKind::Standalone,
                favorite: false,
                last_played_unix_secs: 0,
                added_unix_secs: 0,
            },
        ];
        sort_games(&mut unicode, GameSortOrder::NameAsc);
        assert_eq!(unicode[0].id, "2");
        assert_eq!(unicode[1].id, "1");
    }
}
