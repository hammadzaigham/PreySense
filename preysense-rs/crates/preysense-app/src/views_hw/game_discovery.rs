//! `GameDiscovery.Window` — multi-store & directory scan discovery dialog
//! (width 620, min 480, max 620, max_height 560, `ShowInTaskbar = false`).

use preysense_core::games::{GameImportIdentity, GameProfile};
use preysense_i18n::{Locale, StringKey};
use preysense_ui::controls::{
    Button, ButtonVariant, Checkbox, ScrollViewState, WindowFooterSurface, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};
use preysense_ui::window::MouseButton;

use crate::automation_ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, draw_localized_title_bar, finish_uia_root,
    push_close_button_uia, push_uia_node, standard_content_rect,
};

pub const CANDIDATE_ROW_HEIGHT_DIP: f32 = 30.0;
pub const CANDIDATE_ROW_STRIDE_DIP: f32 = 34.0;
const CANDIDATE_LIST_PAD_V_DIP: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiscoveryStatus {
    Ready,
    ScanningFolders(usize),
    Found { total: usize, new_count: usize },
    NoGamesFound,
    Cancelled,
}

impl DiscoveryStatus {
    fn format(self, locale: Locale) -> String {
        match self {
            Self::Ready => preysense_i18n::get(locale, StringKey::Ready).to_string(),
            Self::ScanningFolders(count) => preysense_i18n::format_key(
                locale,
                StringKey::Scanning_0_folders,
                &[&count.to_string()],
            ),
            Self::Found {
                total: 1,
                new_count,
            } => preysense_i18n::format_key(
                locale,
                StringKey::Discovery_Found_One,
                &["1", &new_count.to_string()],
            ),
            Self::Found { total, new_count } => preysense_i18n::format_key(
                locale,
                StringKey::Discovery_Found_Many,
                &[&total.to_string(), &new_count.to_string()],
            ),
            Self::NoGamesFound => {
                preysense_i18n::get(locale, StringKey::Discovery_No_Installed_Games).to_string()
            }
            Self::Cancelled => preysense_i18n::get(locale, StringKey::Scan_cancelled).to_string(),
        }
    }
}

/// Discovered game row inside `GameDiscoveryView`.
#[derive(Debug, Clone)]
pub struct DiscoveryCandidate {
    pub profile: GameProfile,
    pub subtitle: String,
    pub already_exists: bool,
    pub selected: bool,
}

/// View state for `GameDiscovery.Window`.
#[derive(Debug, Clone)]
pub struct GameDiscoveryView {
    pub title_bar: WindowTitleBar,
    pub folder_scan_mode: bool,
    pub scan_directories: Vec<String>,
    pub selected_directory_index: Option<usize>,
    pub scanning: bool,
    pub status_text: String,
    pub candidates: Vec<DiscoveryCandidate>,
    pub scroll: ScrollViewState,
    status_kind: DiscoveryStatus,
    last_auto_status: String,
    pending_actions: Vec<HwViewAction>,
}

impl Default for GameDiscoveryView {
    fn default() -> Self {
        Self::new(false)
    }
}

impl GameDiscoveryView {
    pub fn new(folder_scan_mode: bool) -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::games::DISCOVERY_WINDOW);
        let ready = DiscoveryStatus::Ready.format(Locale::EnUs);
        Self {
            title_bar,
            folder_scan_mode,
            scan_directories: Vec::new(),
            selected_directory_index: None,
            scanning: false,
            status_text: ready.clone(),
            candidates: Vec::new(),
            scroll: ScrollViewState::default(),
            status_kind: DiscoveryStatus::Ready,
            last_auto_status: ready,
            pending_actions: Vec::new(),
        }
    }

    pub fn localized_status(&self, ctx: &HwViewContext) -> String {
        if self.status_text != self.last_auto_status {
            self.status_text.clone()
        } else {
            self.status_kind.format(ctx.locale)
        }
    }

    pub fn sync_locale(&mut self, ctx: &HwViewContext) {
        if self.status_text == self.last_auto_status {
            let localized = self.status_kind.format(ctx.locale);
            self.status_text = localized.clone();
            self.last_auto_status = localized;
        }
    }

    pub fn candidate_content_height(&self) -> f32 {
        if self.candidates.is_empty() {
            0.0
        } else {
            CANDIDATE_LIST_PAD_V_DIP * 2.0 + self.candidates.len() as f32 * CANDIDATE_ROW_STRIDE_DIP
                - (CANDIDATE_ROW_STRIDE_DIP - CANDIDATE_ROW_HEIGHT_DIP)
        }
    }

    fn empty_result(&self) -> bool {
        self.status_kind == DiscoveryStatus::NoGamesFound
            && self.status_text == self.last_auto_status
    }

    pub fn candidate_list_rect(&self, bounds: DipRect) -> DipRect {
        let status_h = if self.empty_result() { 0.0 } else { 28.0 };
        let y = bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 10.0 + status_h;
        let footer_h = WindowFooterSurface::desired_height();
        let list_h =
            (bounds.bottom() - y - footer_h - SpacingTokens::WINDOW_FOOTER_MARGIN.vertical())
                .max(0.0);
        standard_content_rect(bounds, y, list_h)
    }

    pub fn sync_scroll_metrics(&mut self, viewport_height: f32) {
        self.scroll.viewport_height = viewport_height.max(0.0);
        self.scroll.content_height = self.candidate_content_height();
        self.scroll.scroll_y = self.scroll.scroll_y.clamp(0.0, self.scroll.max_scroll());
    }

    pub fn scroll_by(&mut self, delta_y: f32, viewport_height: f32) {
        self.sync_scroll_metrics(viewport_height);
        self.scroll.scroll_by(delta_y);
    }

    pub fn scroll_wheel(&mut self, delta_notches: f32, viewport_height: f32) -> bool {
        let before = self.scroll.scroll_y;
        self.scroll_by(
            -delta_notches * CANDIDATE_ROW_STRIDE_DIP * 2.0,
            viewport_height,
        );
        (self.scroll.scroll_y - before).abs() > 0.01
    }

    pub fn visible_candidate_range(&self, viewport_height: f32) -> std::ops::Range<usize> {
        let len = self.candidates.len();
        if len == 0 || viewport_height <= 0.0 {
            return 0..0;
        }
        let content_h = self.candidate_content_height();
        let max_scroll = (content_h - viewport_height).max(0.0);
        let sy = self.scroll.scroll_y.clamp(0.0, max_scroll);
        let first =
            ((sy - CANDIDATE_LIST_PAD_V_DIP).max(0.0) / CANDIDATE_ROW_STRIDE_DIP).floor() as usize;
        let end_y = sy + viewport_height - CANDIDATE_LIST_PAD_V_DIP;
        let last = if end_y <= 0.0 {
            0
        } else {
            (end_y / CANDIDATE_ROW_STRIDE_DIP).ceil() as usize
        };
        first.min(len)..last.min(len)
    }

    fn set_status_kind(&mut self, kind: DiscoveryStatus) {
        let text = kind.format(Locale::EnUs);
        self.status_kind = kind;
        self.status_text = text.clone();
        self.last_auto_status = text;
    }

    fn confirm_button_rect(&self, bounds: DipRect) -> DipRect {
        let footer_h = WindowFooterSurface::desired_height();
        standard_content_rect(
            bounds,
            bounds.bottom() - SpacingTokens::WINDOW_FOOTER_MARGIN.bottom - footer_h,
            footer_h,
        )
    }

    /// Populates candidates marking duplicates against `existing` profiles using
    /// `GameImportIdentity`. New games default selected; duplicates default unchecked.
    pub fn set_results(&mut self, discovered: Vec<GameProfile>, existing: &[GameProfile]) {
        let identity = GameImportIdentity::new(existing);
        self.scanning = false;
        self.candidates = discovered
            .into_iter()
            .map(|profile| {
                let already_exists = identity.contains(&profile);
                let subtitle = format!(
                    "{} · {}",
                    profile.effective_store().as_str(),
                    profile.executable_path
                );
                DiscoveryCandidate {
                    profile,
                    subtitle,
                    already_exists,
                    selected: !already_exists,
                }
            })
            .collect();
        self.scroll.scroll_y = 0.0;
        let total = self.candidates.len();
        let new_count = self.candidates.iter().filter(|c| !c.already_exists).count();
        self.set_status_kind(if total == 0 {
            DiscoveryStatus::NoGamesFound
        } else {
            DiscoveryStatus::Found { total, new_count }
        });
    }

    pub fn select_new_only(&mut self) {
        for c in &mut self.candidates {
            c.selected = !c.already_exists;
        }
    }

    pub fn deselect_all(&mut self) {
        for c in &mut self.candidates {
            c.selected = false;
        }
    }

    pub fn toggle_candidate(&mut self, index: usize) {
        if let Some(c) = self.candidates.get_mut(index) {
            c.selected = !c.selected;
        }
    }

    pub fn selected_count(&self) -> usize {
        self.candidates.iter().filter(|c| c.selected).count()
    }

    pub fn add_scan_directory(&mut self, dir: String) {
        let trimmed = dir.trim();
        if trimmed.is_empty() {
            return;
        }
        if !self
            .scan_directories
            .iter()
            .any(|d| d.eq_ignore_ascii_case(trimmed))
        {
            self.scan_directories.push(trimmed.to_string());
        }
    }

    pub fn remove_selected_directory(&mut self) {
        if let Some(idx) = self.selected_directory_index
            && idx < self.scan_directories.len()
        {
            self.scan_directories.remove(idx);
            self.selected_directory_index = None;
        }
    }

    pub fn click_scan_now(&mut self) {
        if !self.scan_directories.is_empty() {
            self.scanning = true;
            self.set_status_kind(DiscoveryStatus::ScanningFolders(
                self.scan_directories.len(),
            ));
            self.pending_actions.push(HwViewAction::StartDirectoryScan(
                self.scan_directories.clone(),
            ));
        }
    }

    pub fn click_cancel_scan(&mut self) {
        self.scanning = false;
        self.set_status_kind(DiscoveryStatus::Cancelled);
        self.pending_actions.push(HwViewAction::CancelDiscoveryScan);
    }

    pub fn click_import_selected(&mut self) {
        let chosen: Vec<GameProfile> = self
            .candidates
            .iter()
            .filter(|c| c.selected)
            .map(|c| c.profile.clone())
            .collect();
        if !chosen.is_empty() {
            self.pending_actions
                .push(HwViewAction::ImportDiscoveredGames(chosen));
        }
    }
}

impl HwViewSurface for GameDiscoveryView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::GameDiscovery
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Discover_Games).to_string()
    }

    fn measure_height_dip(&self, _ctx: &HwViewContext) -> f32 {
        560.0
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1901;
        let mut children = Vec::new();
        if self.folder_scan_mode {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1902,
                "GameDiscovery.FoldersListBox",
                ctx.tr(StringKey::Scan_Directories),
                UiaControlKind::Group,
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
                1903,
                "GameDiscovery.ScanNowButton",
                ctx.tr(StringKey::Scan_Now),
                UiaControlKind::Button,
                origin_px,
                !self.scan_directories.is_empty(),
                None,
                None,
                None,
                None,
            );
        }
        push_uia_node(
            store,
            root_id,
            &mut children,
            1904,
            "GameDiscovery.CandidatesListBox",
            ctx.tr(StringKey::Discover_Games),
            UiaControlKind::Group,
            origin_px,
            true,
            Some(self.localized_status(ctx)),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1905,
            "GameDiscovery.ConfirmButton",
            ctx.tr(StringKey::Add_Selected),
            UiaControlKind::Button,
            origin_px,
            self.selected_count() > 0,
            None,
            None,
            None,
            None,
        );
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::games::DISCOVERY_WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::games::DISCOVERY_WINDOW,
            &self.title(ctx),
            origin_px,
            children,
        );
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta_notches: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        let list_rect = self.candidate_list_rect(bounds);
        if list_rect.contains(pt) {
            self.scroll_wheel(delta_notches, list_rect.height)
        } else {
            false
        }
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        let confirm_rect = self.confirm_button_rect(bounds);
        if confirm_rect.contains(pt) && self.selected_count() > 0 {
            self.click_import_selected();
            return true;
        }
        let list_rect = self.candidate_list_rect(bounds);
        if !list_rect.contains(pt) {
            return false;
        }
        let content_h = self.candidate_content_height();
        let max_scroll = (content_h - list_rect.height).max(0.0);
        let sy = self.scroll.scroll_y.clamp(0.0, max_scroll);
        let rel_y = pt.y - list_rect.y - CANDIDATE_LIST_PAD_V_DIP + sy;
        if rel_y < 0.0 {
            return false;
        }
        let idx = (rel_y / CANDIDATE_ROW_STRIDE_DIP).floor() as usize;
        let offset_in_stride = rel_y - idx as f32 * CANDIDATE_ROW_STRIDE_DIP;
        if idx < self.candidates.len() && offset_in_stride <= CANDIDATE_ROW_HEIGHT_DIP {
            self.toggle_candidate(idx);
            return true;
        }
        false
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
            ctx.tr(StringKey::Discover_Games),
        )?;

        let status_y = bar.bottom() + 10.0;
        let status_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Normal,
            loc,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        let status_label = self.localized_status(ctx);
        if !self.empty_result() {
            canvas.draw_text(
                &status_label,
                standard_content_rect(bounds, status_y, 22.0),
                &status_fmt,
                theme.text_secondary,
                None,
            )?;
        }

        let list_rect = self.candidate_list_rect(bounds);
        canvas.fill_rounded_rect(list_rect, RadiiTokens::CARD, theme.card_bg)?;

        let mut scroll = self.scroll;
        scroll.viewport_height = list_rect.height;
        scroll.content_height = self.candidate_content_height();
        scroll.scroll_y = scroll.scroll_y.clamp(0.0, scroll.max_scroll());
        let has_scrollbar = scroll.max_scroll() > 0.5;
        let right_gutter = if has_scrollbar { 12.0 } else { 0.0 };

        canvas.push_clip(list_rect);
        if self.candidates.is_empty() && !self.scanning {
            let empty_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_BODY,
                TextWeight::Medium,
                loc,
            )
            .with_align(TextAlign::Center, VerticalAlign::Center);
            canvas.draw_text(
                if self.empty_result() {
                    &status_label
                } else {
                    ctx.tr(StringKey::No_games_found)
                },
                list_rect,
                &empty_fmt,
                theme.text_muted,
                None,
            )?;
        } else {
            let range = self.visible_candidate_range(list_rect.height);
            for i in range {
                let c = &self.candidates[i];
                let row = DipRect::new(
                    list_rect.x + 12.0,
                    list_rect.y + CANDIDATE_LIST_PAD_V_DIP + i as f32 * CANDIDATE_ROW_STRIDE_DIP
                        - scroll.scroll_y,
                    (list_rect.width - 24.0 - right_gutter).max(0.0),
                    CANDIDATE_ROW_HEIGHT_DIP,
                );
                let label = if c.already_exists {
                    format!(
                        "{}  ({})",
                        c.profile.display_name,
                        ctx.tr(StringKey::Already_Added)
                    )
                } else {
                    c.profile.display_name.clone()
                };
                let cb = Checkbox {
                    label,
                    checked: Some(c.selected),
                    state: Default::default(),
                    automation_id: format!("GameDiscovery.Candidate.{i}"),
                };
                cb.draw(canvas, row, theme, loc)?;
            }
        }
        canvas.pop_clip();

        if has_scrollbar {
            let track = DipRect::new(
                list_rect.right() - 10.0,
                list_rect.y + 4.0,
                8.0,
                (list_rect.height - 8.0).max(0.0),
            );
            scroll.draw_scrollbar(canvas, track, theme, false, false)?;
        }

        let mut confirm = Button::new(ctx.tr(StringKey::Add_Selected), ButtonVariant::Primary);
        confirm.automation_id = "GameDiscovery.ConfirmButton".to_string();
        confirm.state.disabled = self.selected_count() == 0;
        let footer = WindowFooterSurface {
            buttons: vec![confirm],
        };
        let fr = self.confirm_button_rect(bounds);
        footer.draw(canvas, fr, theme, loc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_core::games::GameStorePlatform;

    #[test]
    fn empty_results_use_one_message_and_leave_custom_status_visible() {
        let mut view = GameDiscoveryView::new(false);
        let bounds = DipRect::new(0.0, 0.0, 480.0, 190.0);
        view.set_results(Vec::new(), &[]);
        let empty = view.candidate_list_rect(bounds);
        assert!(view.empty_result());
        assert_eq!(empty.y, SpacingTokens::TITLE_BAR_HEIGHT + 10.0);
        view.status_text = "Scan failed".to_string();
        let custom = view.candidate_list_rect(bounds);
        assert!(!view.empty_result());
        assert_eq!(custom.y, empty.y + 28.0);
        assert_eq!(custom.bottom(), empty.bottom());
        assert!(custom.bottom() < view.confirm_button_rect(bounds).y);
    }

    #[test]
    fn marks_duplicates_and_imports_only_selected_candidates() {
        let existing = vec![GameProfile {
            id: "existing-steam".into(),
            display_name: "Portal 2".into(),
            steam_app_id: Some(620),
            store: Some(GameStorePlatform::Steam),
            store_id: Some("620".into()),
            ..GameProfile::default()
        }];
        let discovered = vec![
            existing[0].clone(),
            GameProfile {
                id: "new-epic".into(),
                display_name: "Alan Wake 2".into(),
                store: Some(GameStorePlatform::Epic),
                store_id: Some("aw2".into()),
                executable_path: r"D:\Epic\AW2\aw2.exe".into(),
                ..GameProfile::default()
            },
        ];
        let mut view = GameDiscoveryView::new(false);
        assert_eq!(view.spec().width_dip, 620);
        assert!(!view.spec().show_in_taskbar);
        view.set_results(discovered, &existing);
        assert!(view.candidates[0].already_exists);
        assert!(!view.candidates[0].selected);
        assert!(!view.candidates[1].already_exists);
        assert!(view.candidates[1].selected);

        view.click_import_selected();
        let imported = view
            .drain_actions()
            .into_iter()
            .find_map(|a| match a {
                HwViewAction::ImportDiscoveredGames(list) => Some(list),
                _ => None,
            })
            .unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].display_name, "Alan Wake 2");
    }

    #[test]
    fn scrolls_past_10_candidates_toggles_scrolled_row_and_localizes_status() {
        let mut view = GameDiscoveryView::new(false);
        let bounds = DipRect::new(0.0, 0.0, 620.0, 560.0);
        let list_rect = view.candidate_list_rect(bounds);

        let discovered: Vec<GameProfile> = (0..25)
            .map(|i| GameProfile {
                id: format!("g-{i}"),
                display_name: format!("Game {i}"),
                store: Some(GameStorePlatform::Steam),
                store_id: Some(format!("{}", 1000 + i)),
                executable_path: format!(r"D:\Games\G{i}\g{i}.exe"),
                ..GameProfile::default()
            })
            .collect();
        view.set_results(discovered, &[]);

        // Content height exceeds viewport height, enabling scrolling well past row 10.
        view.sync_scroll_metrics(list_rect.height);
        assert!(view.scroll.max_scroll() > 0.0);

        // Scroll to the very bottom and confirm rows >= 10 (through 24) are visible.
        view.scroll_wheel(-20.0, list_rect.height);
        let visible = view.visible_candidate_range(list_rect.height);
        assert!(
            visible.start >= 10,
            "expected scrolled start >= 10, got {visible:?}"
        );
        assert_eq!(visible.end, 25);

        // Clicking the bottom-most visible row toggles candidate #24 (not row #0).
        let row24_y = list_rect.y + CANDIDATE_LIST_PAD_V_DIP + 24.0 * CANDIDATE_ROW_STRIDE_DIP
            - view.scroll.scroll_y
            + 10.0;
        let ctx = HwViewContext::default();
        assert!(view.handle_pointer_down(
            DipPoint::new(list_rect.x + 24.0, row24_y),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(!view.candidates[24].selected);
        assert!(view.candidates[0].selected);

        // Automatic statuses localize across all 7 locales; custom overrides stay intact.
        for locale in Locale::ALL {
            let lctx = HwViewContext {
                locale,
                ..Default::default()
            };
            let expected =
                preysense_i18n::format_key(locale, StringKey::Discovery_Found_Many, &["25", "25"]);
            assert_eq!(view.localized_status(&lctx), expected);
        }
        view.status_text = "Custom error".to_string();
        assert_eq!(
            view.localized_status(&HwViewContext {
                locale: Locale::FrFr,
                ..Default::default()
            }),
            "Custom error"
        );
    }
}
