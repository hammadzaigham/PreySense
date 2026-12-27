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
    Button, ButtonVariant, CpuPowerLimitSliderRow, GameCardItem, PortraitGameCard,
    RectangularSwitch, SearchBox, SegmentedTabs, SettingSwitchRow, VirtualPortraitGrid,
    WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{Canvas, RenderError};
use preysense_ui::theme::{RadiiTokens, SpacingTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};

use crate::automation_ids;
use crate::controller_input::ControllerNavAction;
use crate::game_config_state::{GameConfigDraft, GameConfigEditor};
use crate::game_library_view_state::{
    LAUNCHER_COLUMNS, LAUNCHER_DEFAULT_ROWS, compute_portrait_grid_metrics,
};
use crate::window_specs::WindowSurfaceId;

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
        if active && self.mode == QuickGamingMode::Launcher && !self.grid.items.is_empty() {
            // Focus Search Games with caret ready for typing on Predator+G open.
            self.search_box.inner.focused = true;
            self.search_box.inner.state.keyboard_focused = false;
        }
    }

    pub fn set_launcher_items(&mut self, items: Vec<GameCardItem>) {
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

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        self.mode == QuickGamingMode::Tuning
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
                let search = standard_content_rect(bounds, bar.bottom() + 14.0, 34.0);
                ctx.draw_game_search(&self.search_box, canvas, search)?;
                let origin = DipPoint::new(
                    bounds.x + (bounds.width - self.grid.layout.grid_content_width()) * 0.5,
                    search.bottom() + 12.0,
                );
                let avail_h = (bounds.bottom() - origin.y).max(0.0);
                draw_clamped_portrait_grid(&self.grid, canvas, origin, avail_h, theme, loc)?;
            }
            QuickGamingMode::Tuning => {
                let pad = SpacingTokens::CARD_PADDING;
                let viewport = self.tuning_viewport(bounds);
                canvas.push_clip(viewport.rect);
                let card = standard_content_rect(
                    bounds,
                    viewport.rect.y - viewport.scroll.scroll_y,
                    Self::TUNING_CARD_HEIGHT,
                );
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
                            state: Default::default(),
                            automation_id: "QuickGaming.ProfileEnabled".to_string(),
                        },
                    };
                    en.draw(
                        canvas,
                        DipRect::new(card.x + pad + 50.0, card.y + pad + 16.0, rw - 50.0, 28.0),
                        theme,
                        loc,
                    )?;
                    let mut pl1 = self.pl1_row.slider.clone();
                    pl1.state.disabled = !enabled;
                    pl1.draw(
                        canvas,
                        DipRect::new(card.x + pad, card.y + pad + 78.0, rw, 22.0),
                        DipRect::new(card.x + pad, card.y + pad + 100.0, rw, 30.0),
                        theme,
                        loc,
                    )?;
                    let mut pl2 = self.pl2_row.slider.clone();
                    pl2.state.disabled = !enabled;
                    pl2.draw(
                        canvas,
                        DipRect::new(card.x + pad, card.y + pad + 136.0, rw, 22.0),
                        DipRect::new(card.x + pad, card.y + pad + 158.0, rw, 30.0),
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
                    tabs.draw(
                        canvas,
                        DipRect::new(card.x + pad, card.y + pad + 204.0, rw, 38.0),
                        theme,
                        loc,
                    )?;
                }
                canvas.pop_clip();
                viewport.draw_scrollbar(canvas, theme)?;
                let mut save = Button::new(
                    ctx.tr(StringKey::Save_To_Game_Profile),
                    ButtonVariant::Primary,
                );
                save.icon_key = Some("Lucide.Save");
                save.state.disabled = !self.tuning_editor.as_ref().is_some_and(|e| e.is_dirty());
                save.draw(canvas, viewport.footer, theme, loc)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
