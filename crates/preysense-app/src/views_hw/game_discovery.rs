//! `GameDiscovery.Window` — multi-store & directory scan discovery dialog
//! (width 620, min 480, max 620, max_height 560, `ShowInTaskbar = false`).

use preysense_core::games::{GameImportIdentity, GameProfile, GameStorePlatform};
use preysense_i18n::{Locale, StringKey};
use preysense_ui::controls::{
    Button, ButtonVariant, Checkbox, InteractionState, ScrollViewState, ThemedIcon,
    WindowFooterSurface, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::motion::MotionEngine;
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
    pub target_store: Option<GameStorePlatform>,
    pub scan_directories: Vec<String>,
    pub selected_directory_index: Option<usize>,
    pub scanning: bool,
    pub status_text: String,
    pub candidates: Vec<DiscoveryCandidate>,
    pub scroll: ScrollViewState,
    hovered_confirm: bool,
    pressed_confirm: bool,
    pressed_browse: bool,
    hovered_browse: bool,
    hovered_candidate: Option<usize>,
    pressed_candidate: Option<usize>,
    motion: MotionEngine,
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
            target_store: None,
            scan_directories: Vec::new(),
            selected_directory_index: None,
            scanning: false,
            status_text: ready.clone(),
            candidates: Vec::new(),
            scroll: ScrollViewState::default(),
            hovered_confirm: false,
            pressed_confirm: false,
            pressed_browse: false,
            hovered_browse: false,
            hovered_candidate: None,
            pressed_candidate: None,
            motion: MotionEngine::default(),
            status_kind: DiscoveryStatus::Ready,
            last_auto_status: ready,
            pending_actions: Vec::new(),
        }
    }

    /// Re-hydrates discovery mode for a requested store filter (or folder scan when `Standalone`).
    pub fn open_for_store(&mut self, store: Option<GameStorePlatform>) {
        self.target_store = store;
        self.folder_scan_mode = store == Some(GameStorePlatform::Standalone);
        self.scanning = false;
        self.candidates.clear();
        self.scroll.scroll_y = 0.0;
        self.hovered_confirm = false;
        self.pressed_confirm = false;
        self.set_status_kind(DiscoveryStatus::Ready);
    }

    fn folder_toolbar_rects(&self, bounds: DipRect) -> Option<DipRect> {
        if !self.folder_scan_mode {
            return None;
        }
        let bar_y = bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 10.0;
        let row = standard_content_rect(bounds, bar_y, 32.0);
        let btn_w = 148.0_f32;
        Some(DipRect::new(row.right() - btn_w, row.y, btn_w, row.height))
    }

    fn folder_summary_rect(bounds: DipRect, browse: DipRect) -> DipRect {
        let left = bounds.x + SpacingTokens::WINDOW_CONTENT_MARGIN.left;
        DipRect::new(
            left,
            browse.y,
            (browse.x - left - 8.0).max(0.0),
            browse.height,
        )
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

    fn hide_status_row(&self) -> bool {
        matches!(
            self.status_kind,
            DiscoveryStatus::Ready | DiscoveryStatus::NoGamesFound
        ) && self.status_text == self.last_auto_status
    }

    pub fn candidate_list_rect(&self, bounds: DipRect) -> DipRect {
        let status_h = if self.hide_status_row() { 0.0 } else { 28.0 };
        let folder_h = if self.folder_scan_mode { 40.0 } else { 0.0 };
        let y = bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 10.0 + folder_h + status_h;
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
        let bounds = ctx.client_bounds(origin_px);
        let screen = |rect| super::common::dip_rect_to_screen_px(rect, origin_px, ctx.dpi);
        if let Some(browse) = self.folder_toolbar_rects(bounds) {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1902,
                "GameDiscovery.FoldersListBox",
                ctx.tr(StringKey::Scan_Directories),
                UiaControlKind::Group,
                screen(Self::folder_summary_rect(bounds, browse)),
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
                "GameDiscovery.BrowseScanButton",
                ctx.tr(StringKey::Scan_Folder),
                UiaControlKind::Button,
                screen(browse),
                true,
                None,
                None,
                None,
                None,
            );
        }
        let list_rect = self.candidate_list_rect(bounds);
        push_uia_node(
            store,
            root_id,
            &mut children,
            1904,
            "GameDiscovery.CandidatesListBox",
            ctx.tr(StringKey::Discover_Games),
            UiaControlKind::Group,
            screen(list_rect),
            true,
            Some(self.localized_status(ctx)),
            None,
            None,
            None,
        );
        let content_h = self.candidate_content_height();
        let max_scroll = (content_h - list_rect.height).max(0.0);
        let sy = self.scroll.scroll_y.clamp(0.0, max_scroll);
        let right_gutter = if max_scroll > 0.5 { 12.0 } else { 0.0 };
        let range = self.visible_candidate_range(list_rect.height);
        for (slot_i, i) in range.enumerate() {
            let c = &self.candidates[i];
            let row = DipRect::new(
                list_rect.x + 12.0,
                list_rect.y + CANDIDATE_LIST_PAD_V_DIP + i as f32 * CANDIDATE_ROW_STRIDE_DIP - sy,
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
            push_uia_node(
                store,
                root_id,
                &mut children,
                1920 + slot_i as u64,
                &format!("GameDiscovery.Candidate.{i}"),
                &label,
                UiaControlKind::CheckBox,
                screen(row.intersect(list_rect).unwrap_or(DipRect::ZERO)),
                true,
                None,
                Some(c.selected),
                None,
                None,
            );
        }
        push_uia_node(
            store,
            root_id,
            &mut children,
            1905,
            "GameDiscovery.ConfirmButton",
            ctx.tr(StringKey::Add_Selected),
            UiaControlKind::Button,
            screen(self.confirm_button_rect(bounds)),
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

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let confirm_enabled = self.selected_count() > 0;
        let next_confirm = confirm_enabled && self.confirm_button_rect(bounds).contains(pt);
        let next_browse = self
            .folder_toolbar_rects(bounds)
            .is_some_and(|browse| browse.contains(pt));
        let list_rect = self.candidate_list_rect(bounds);
        let next_candidate = if list_rect.contains(pt) {
            let content_h = self.candidate_content_height();
            let max_scroll = (content_h - list_rect.height).max(0.0);
            let sy = self.scroll.scroll_y.clamp(0.0, max_scroll);
            let rel_y = pt.y - list_rect.y - CANDIDATE_LIST_PAD_V_DIP + sy;
            if rel_y >= 0.0 {
                let idx = (rel_y / CANDIDATE_ROW_STRIDE_DIP).floor() as usize;
                let off = rel_y - idx as f32 * CANDIDATE_ROW_STRIDE_DIP;
                (idx < self.candidates.len() && off <= CANDIDATE_ROW_HEIGHT_DIP).then_some(idx)
            } else {
                None
            }
        } else {
            None
        };
        let cand_changed = self.hovered_candidate != next_candidate;
        if cand_changed {
            let now = std::time::Instant::now();
            let prev_cand = std::mem::replace(&mut self.hovered_candidate, next_candidate);
            for idx in [prev_cand, next_candidate].into_iter().flatten() {
                if let Some(c) = self.candidates.get(idx) {
                    let cb = Checkbox {
                        label: String::new(),
                        checked: Some(c.selected),
                        state: InteractionState {
                            hovered: next_candidate == Some(idx),
                            ..Default::default()
                        },
                        automation_id: String::new(),
                    };
                    let prev_st = InteractionState {
                        hovered: prev_cand == Some(idx),
                        ..Default::default()
                    };
                    cb.animate_interaction(
                        &mut self.motion,
                        0x5100 + idx as u64,
                        prev_st,
                        &ctx.theme,
                        now,
                    );
                }
            }
        }
        let changed =
            self.hovered_confirm != next_confirm || self.hovered_browse != next_browse || cand_changed;
        self.hovered_confirm = next_confirm;
        self.hovered_browse = next_browse;
        changed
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
        if let Some(browse) = self.folder_toolbar_rects(bounds)
            && browse.contains(pt)
        {
            self.pressed_browse = true;
            return true;
        }
        let confirm_rect = self.confirm_button_rect(bounds);
        if confirm_rect.contains(pt) {
            if self.selected_count() > 0 {
                self.pressed_confirm = true;
                return true;
            }
            return false;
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
            self.pressed_candidate = Some(idx);
            return true;
        }
        false
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        if let Some(pressed_idx) = self.pressed_candidate.take() {
            let list_rect = self.candidate_list_rect(bounds);
            if list_rect.contains(pt) {
                let content_h = self.candidate_content_height();
                let max_scroll = (content_h - list_rect.height).max(0.0);
                let sy = self.scroll.scroll_y.clamp(0.0, max_scroll);
                let rel_y = pt.y - list_rect.y - CANDIDATE_LIST_PAD_V_DIP + sy;
                if rel_y >= 0.0 {
                    let idx = (rel_y / CANDIDATE_ROW_STRIDE_DIP).floor() as usize;
                    let offset_in_stride = rel_y - idx as f32 * CANDIDATE_ROW_STRIDE_DIP;
                    if idx == pressed_idx
                        && idx < self.candidates.len()
                        && offset_in_stride <= CANDIDATE_ROW_HEIGHT_DIP
                    {
                        let prev_checked = Some(self.candidates[idx].selected);
                        self.toggle_candidate(idx);
                        let next_checked = Some(self.candidates[idx].selected);
                        let cb = Checkbox {
                            label: String::new(),
                            checked: next_checked,
                            state: InteractionState {
                                hovered: self.hovered_candidate == Some(idx),
                                ..Default::default()
                            },
                            automation_id: String::new(),
                        };
                        cb.animate_toggle(
                            &mut self.motion,
                            0x5100 + idx as u64,
                            prev_checked,
                            &_ctx.theme,
                            std::time::Instant::now(),
                        );
                    }
                }
            }
            return true;
        }
        if self.pressed_browse {
            self.pressed_browse = false;
            if self
                .folder_toolbar_rects(bounds)
                .is_some_and(|r| r.contains(pt))
            {
                self.pending_actions
                    .push(HwViewAction::BrowseDiscoveryFolder);
            }
            return true;
        }
        if self.pressed_confirm {
            self.pressed_confirm = false;
            if self.confirm_button_rect(bounds).contains(pt) && self.selected_count() > 0 {
                self.click_import_selected();
            }
            return true;
        }
        false
    }

    fn handle_key_down(&mut self, vk: u16, _ctx: &HwViewContext) -> bool {
        if vk == 0x1B {
            self.pending_actions
                .push(HwViewAction::CloseWindow(WindowSurfaceId::GameDiscovery));
            return true;
        }
        false
    }

    fn cancel_pointer(&mut self) {
        self.hovered_confirm = false;
        self.pressed_confirm = false;
        self.hovered_browse = false;
        self.pressed_browse = false;
        self.hovered_candidate = None;
        self.pressed_candidate = None;
        self.motion.clear_all();
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
    }

    fn poll_motion(&mut self, now: std::time::Instant) -> bool {
        !self.motion.tick(now).is_empty()
    }

    fn next_deadline(&self) -> Option<std::time::Instant> {
        self.motion.next_deadline(std::time::Instant::now())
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

        if let Some(browse_rect) = self.folder_toolbar_rects(bounds) {
            let folder_summary = if self.scan_directories.is_empty() {
                ctx.tr(StringKey::Scan_Directories).to_string()
            } else {
                self.scan_directories.join("; ")
            };
            let label_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CONTROL,
                TextWeight::Normal,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
            canvas.draw_text(
                &folder_summary,
                Self::folder_summary_rect(bounds, browse_rect),
                &label_fmt,
                theme.text_secondary,
                None,
            )?;
            let mut browse_btn =
                Button::new(ctx.tr(StringKey::Scan_Folder), ButtonVariant::Primary);
            browse_btn.icon_key = Some("Lucide.FolderOpen");
            browse_btn.automation_id = "GameDiscovery.ScanFolderButton".to_string();
            browse_btn.state.hovered = self.hovered_browse;
            browse_btn.state.pressed = self.pressed_browse;
            browse_btn.draw(canvas, browse_rect, theme, loc)?;
        }

        let status_y = bar.bottom() + 12.0 + if self.folder_scan_mode { 40.0 } else { 0.0 };
        let status_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Normal,
            loc,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        let status_label = self.localized_status(ctx);
        if !self.hide_status_row() {
            canvas.draw_text(
                &status_label,
                standard_content_rect(bounds, status_y, 20.0),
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
            let badge_size = 52.0_f32;
            let group_h = badge_size + 10.0 + 22.0;
            let top_y = list_rect.y + (list_rect.height - group_h) * 0.5;
            let badge = DipRect::new(
                list_rect.center_x() - badge_size * 0.5,
                top_y,
                badge_size,
                badge_size,
            );
            canvas.fill_rounded_rect(badge, badge_size * 0.5, theme.elevated_card_bg)?;
            let icon_key = if self.empty_result() {
                "Lucide.Search"
            } else {
                "Lucide.Gamepad2"
            };
            ThemedIcon::stroke(icon_key).draw(
                canvas,
                DipRect::new(badge.center_x() - 12.0, badge.center_y() - 12.0, 24.0, 24.0),
                theme.text_muted,
            )?;
            let empty_title_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_SECTION,
                TextWeight::SemiBold,
                loc,
            )
            .with_align(TextAlign::Center, VerticalAlign::Center);
            canvas.draw_text(
                if self.empty_result() {
                    &status_label
                } else {
                    ctx.tr(StringKey::No_games_found)
                },
                DipRect::new(
                    list_rect.x + 24.0,
                    badge.bottom() + 10.0,
                    (list_rect.width - 48.0).max(40.0),
                    22.0,
                ),
                &empty_title_fmt,
                theme.text_primary,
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
                    state: InteractionState {
                        hovered: self.hovered_candidate == Some(i),
                        ..Default::default()
                    },
                    automation_id: format!("GameDiscovery.Candidate.{i}"),
                };
                cb.draw_with_motion(canvas, row, theme, loc, &self.motion, 0x5100 + i as u64)?;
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
            crate::views::common::record_scrollbar_track(track);
            scroll.draw_scrollbar_with_expand(
                canvas,
                track,
                theme,
                false,
                crate::views::common::active_scrollbar_expand(),
            )?;
        }

        let mut confirm = Button::new(ctx.tr(StringKey::Add_Selected), ButtonVariant::Primary);
        confirm.automation_id = "GameDiscovery.ConfirmButton".to_string();
        confirm.state.disabled = self.selected_count() == 0;
        confirm.state.hovered = !confirm.state.disabled && self.hovered_confirm;
        confirm.state.pressed = !confirm.state.disabled && self.pressed_confirm;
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
        assert!(view.spec().show_in_taskbar);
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
        let list_rect = view.candidate_list_rect(bounds);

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

        // Pressing on row #24 and dragging away cancels without toggling; releasing on row #24 toggles it.
        let row24_y = list_rect.y + CANDIDATE_LIST_PAD_V_DIP + 24.0 * CANDIDATE_ROW_STRIDE_DIP
            - view.scroll.scroll_y
            + 10.0;
        let ctx = HwViewContext::default();
        let row24_pt = DipPoint::new(list_rect.x + 24.0, row24_y);
        assert!(view.handle_pointer_down(row24_pt, MouseButton::Left, bounds, &ctx));
        assert!(view.candidates[24].selected);
        assert!(view.handle_pointer_up(
            DipPoint::new(list_rect.x + 24.0, row24_y - CANDIDATE_ROW_STRIDE_DIP),
            MouseButton::Left,
            bounds,
            &ctx,
        ));
        assert!(view.candidates[24].selected);
        assert!(view.handle_pointer_down(row24_pt, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_up(row24_pt, MouseButton::Left, bounds, &ctx));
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

    #[test]
    fn disabled_confirm_ignores_hover_and_merged_browse_scan_triggers_folder_picker() {
        let ctx = HwViewContext::default();
        let bounds = DipRect::new(0.0, 0.0, 620.0, 560.0);
        let mut view = GameDiscoveryView::new(false);
        view.open_for_store(Some(GameStorePlatform::Standalone));
        assert!(view.folder_scan_mode);
        assert!(view.hide_status_row());

        let confirm = view.confirm_button_rect(bounds);
        let cpt = DipPoint::new(confirm.center_x(), confirm.center_y());
        assert!(!view.handle_pointer_move(cpt, bounds, &ctx));
        assert!(!view.hovered_confirm);
        assert!(!view.handle_pointer_down(cpt, MouseButton::Left, bounds, &ctx));

        let browse = view.folder_toolbar_rects(bounds).unwrap();
        let bpt = DipPoint::new(browse.center_x(), browse.center_y());
        assert!(view.handle_pointer_move(bpt, bounds, &ctx));
        assert!(view.hovered_browse);
        assert!(view.handle_pointer_down(bpt, MouseButton::Left, bounds, &ctx));
        assert!(view.drain_actions().is_empty());
        assert!(view.handle_pointer_up(bpt, MouseButton::Left, bounds, &ctx));
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::BrowseDiscoveryFolder]
        );
        // Dragging off cancels the action.
        assert!(view.handle_pointer_down(bpt, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_up(DipPoint::new(0.0, 0.0), MouseButton::Left, bounds, &ctx));
        assert!(view.drain_actions().is_empty());
    }
}
