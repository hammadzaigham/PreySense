//! `GameDiscovery.Window` — multi-store & directory scan discovery dialog
//! (width 620, min 480, max 620, max_height 560, `ShowInTaskbar = true`).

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

pub const CANDIDATE_ROW_HEIGHT_DIP: f32 = 44.0;
pub const CANDIDATE_ROW_STRIDE_DIP: f32 = 48.0;
const CANDIDATE_LIST_PAD_V_DIP: f32 = 8.0;
const FOLDER_ROW_HEIGHT_DIP: f32 = 24.0;
const FOLDER_CARD_HEIGHT_DIP: f32 = 84.0;
const ACTION_BTN_HEIGHT_DIP: f32 = 30.0;
const SELECTION_BAR_HEIGHT_DIP: f32 = 30.0;
const STATUS_ROW_HEIGHT_DIP: f32 = 26.0;

#[derive(Debug, Clone, PartialEq, Eq)]
enum DiscoveryStatus {
    Ready,
    AddFoldersHint,
    DiscoveringStores,
    ScanningFolders(usize),
    Found {
        total: usize,
        new_count: usize,
        failed_stores: Vec<GameStorePlatform>,
    },
    NoGamesFound {
        failed_stores: Vec<GameStorePlatform>,
    },
    Cancelled {
        store_import: bool,
    },
}

fn store_label_key(store: GameStorePlatform) -> StringKey {
    match store {
        GameStorePlatform::Steam => StringKey::Store_Steam,
        GameStorePlatform::Epic => StringKey::Store_Epic,
        GameStorePlatform::Gog => StringKey::Store_Gog,
        GameStorePlatform::Xbox => StringKey::Store_Xbox,
        GameStorePlatform::Standalone => StringKey::Scan_Folder,
    }
}

impl DiscoveryStatus {
    fn format(&self, locale: Locale) -> String {
        match self {
            Self::Ready => preysense_i18n::get(locale, StringKey::Ready).to_string(),
            Self::AddFoldersHint => preysense_i18n::get(
                locale,
                StringKey::Add_one_or_more_folders_to_scan_for_games,
            )
            .to_string(),
            Self::DiscoveringStores => {
                preysense_i18n::get(locale, StringKey::Discovering_store_libraries).to_string()
            }
            Self::ScanningFolders(count) => preysense_i18n::format_key(
                locale,
                StringKey::Scanning_0_folders,
                &[&count.to_string()],
            ),
            Self::Found {
                total,
                new_count,
                failed_stores,
            } => {
                let mut text = if *total == 1 {
                    preysense_i18n::format_key(
                        locale,
                        StringKey::Discovery_Found_One,
                        &["1", &new_count.to_string()],
                    )
                } else {
                    preysense_i18n::format_key(
                        locale,
                        StringKey::Discovery_Found_Many,
                        &[&total.to_string(), &new_count.to_string()],
                    )
                };
                if !failed_stores.is_empty() {
                    let names: Vec<&str> = failed_stores
                        .iter()
                        .map(|s| preysense_i18n::get(locale, store_label_key(*s)))
                        .collect();
                    let joined = names.join(", ");
                    let warning = preysense_i18n::format_key(
                        locale,
                        StringKey::Store_Import_Partial_Failure,
                        &[&joined],
                    );
                    text.push(' ');
                    text.push_str(&warning);
                }
                text
            }
            Self::NoGamesFound { failed_stores } => {
                if failed_stores.is_empty() {
                    preysense_i18n::get(locale, StringKey::Discovery_No_Installed_Games).to_string()
                } else {
                    let names: Vec<&str> = failed_stores
                        .iter()
                        .map(|s| preysense_i18n::get(locale, store_label_key(*s)))
                        .collect();
                    let joined = names.join(", ");
                    preysense_i18n::format_key(
                        locale,
                        StringKey::Store_Import_Partial_Failure,
                        &[&joined],
                    )
                }
            }
            Self::Cancelled { store_import: true } => {
                preysense_i18n::get(locale, StringKey::Store_import_cancelled).to_string()
            }
            Self::Cancelled {
                store_import: false,
            } => preysense_i18n::get(locale, StringKey::Scan_cancelled).to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BtnId {
    AddFolder,
    RemoveFolder,
    ScanNow,
    CancelScan,
    SelectNew,
    DeselectAll,
    EmptyScanFolder,
    Confirm,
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
    pub failed_stores: Vec<GameStorePlatform>,
    pub candidates: Vec<DiscoveryCandidate>,
    pub scroll: ScrollViewState,
    hovered_btn: Option<BtnId>,
    pressed_btn: Option<BtnId>,
    hovered_candidate: Option<usize>,
    pressed_candidate: Option<usize>,
    hovered_folder: Option<usize>,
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
            failed_stores: Vec::new(),
            candidates: Vec::new(),
            scroll: ScrollViewState::default(),
            hovered_btn: None,
            pressed_btn: None,
            hovered_candidate: None,
            pressed_candidate: None,
            hovered_folder: None,
            motion: MotionEngine::default(),
            status_kind: DiscoveryStatus::Ready,
            last_auto_status: ready,
            pending_actions: Vec::new(),
        }
    }

    /// Re-hydrates discovery mode for a requested store filter (or folder scan when `Standalone`).
    pub fn open_for_store(&mut self, store: Option<GameStorePlatform>) {
        self.open_for_store_with_directories(store, &self.scan_directories.clone());
    }

    /// Re-hydrates discovery mode with saved scan directories from configuration.
    pub fn open_for_store_with_directories(
        &mut self,
        store: Option<GameStorePlatform>,
        saved_directories: &[String],
    ) {
        self.target_store = store;
        self.folder_scan_mode = store == Some(GameStorePlatform::Standalone);
        self.scan_directories = saved_directories
            .iter()
            .filter(|d| !d.trim().is_empty())
            .cloned()
            .collect();
        self.selected_directory_index = None;
        self.failed_stores.clear();
        self.candidates.clear();
        self.scroll.scroll_y = 0.0;
        self.hovered_btn = None;
        self.pressed_btn = None;
        self.hovered_candidate = None;
        self.pressed_candidate = None;
        self.hovered_folder = None;
        if self.folder_scan_mode {
            if self.scan_directories.is_empty() {
                self.scanning = false;
                self.set_status_kind(DiscoveryStatus::AddFoldersHint);
            } else {
                self.scanning = true;
                self.set_status_kind(DiscoveryStatus::ScanningFolders(
                    self.scan_directories.len(),
                ));
            }
        } else {
            self.scanning = true;
            self.set_status_kind(DiscoveryStatus::DiscoveringStores);
        }
    }

    /// Updates saved scan directories (for example after the Win32 folder picker returns).
    pub fn set_scan_directories(&mut self, dirs: Vec<String>) {
        self.scan_directories = dirs
            .into_iter()
            .filter(|d| !d.trim().is_empty())
            .collect();
        if self
            .selected_directory_index
            .is_some_and(|i| i >= self.scan_directories.len())
        {
            self.selected_directory_index = None;
        }
    }

    /// Marks the dialog as actively scanning folders.
    pub fn begin_folder_scan(&mut self, count: usize) {
        self.scanning = true;
        self.failed_stores.clear();
        self.candidates.clear();
        self.scroll.scroll_y = 0.0;
        self.set_status_kind(DiscoveryStatus::ScanningFolders(count));
    }

    /// Marks the dialog as actively discovering store libraries.
    pub fn begin_store_discovery(&mut self) {
        self.scanning = true;
        self.failed_stores.clear();
        self.candidates.clear();
        self.scroll.scroll_y = 0.0;
        self.set_status_kind(DiscoveryStatus::DiscoveringStores);
    }

    /// Reports a fatal discovery error while preserving any empty/non-scanning state.
    pub fn set_error(&mut self, message: String) {
        self.scanning = false;
        self.status_text = message;
    }

    fn folder_card_height(&self) -> f32 {
        let rows = self.scan_directories.len().clamp(1, 3) as f32;
        (rows * FOLDER_ROW_HEIGHT_DIP + 12.0).min(FOLDER_CARD_HEIGHT_DIP)
    }

    fn folder_card_rect(&self, bounds: DipRect) -> Option<DipRect> {
        if !self.folder_scan_mode {
            return None;
        }
        let y = bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 10.0;
        Some(standard_content_rect(bounds, y, self.folder_card_height()))
    }

    /// Returns `(add_btn, remove_btn, scan_now_btn)` for folder scan mode.
    fn folder_action_rects(&self, bounds: DipRect) -> Option<(DipRect, DipRect, DipRect)> {
        let card = self.folder_card_rect(bounds)?;
        let y = card.bottom() + 8.0;
        let left = card.x;
        let gap = SpacingTokens::CONTROL_GAP;
        let add_w = 128.0_f32;
        let rem_w = 96.0_f32;
        let scan_w = 122.0_f32;
        let add = DipRect::new(left, y, add_w, ACTION_BTN_HEIGHT_DIP);
        let remove = DipRect::new(add.right() + gap, y, rem_w, ACTION_BTN_HEIGHT_DIP);
        let scan = DipRect::new(card.right() - scan_w, y, scan_w, ACTION_BTN_HEIGHT_DIP);
        Some((add, remove, scan))
    }

    fn status_row_rect(&self, bounds: DipRect) -> DipRect {
        let y = if let Some((add, _, _)) = self.folder_action_rects(bounds) {
            add.bottom() + 8.0
        } else {
            bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 10.0
        };
        standard_content_rect(bounds, y, STATUS_ROW_HEIGHT_DIP)
    }

    fn cancel_button_rect(&self, bounds: DipRect) -> Option<DipRect> {
        if !self.scanning {
            return None;
        }
        let row = self.status_row_rect(bounds);
        let w = 88.0_f32;
        Some(DipRect::new(
            row.right() - w,
            row.y,
            w,
            STATUS_ROW_HEIGHT_DIP,
        ))
    }

    fn selection_bar_rects(&self, bounds: DipRect) -> Option<(DipRect, DipRect)> {
        if self.candidates.is_empty() {
            return None;
        }
        // Cohesive single-row toolbar: status count left, selection actions flush right.
        let row = self.status_row_rect(bounds);
        let select_new_w = 136.0_f32;
        let deselect_w = 104.0_f32;
        let gap = SpacingTokens::CONTROL_GAP;
        let deselect = DipRect::new(
            row.right() - deselect_w,
            row.y,
            deselect_w,
            SELECTION_BAR_HEIGHT_DIP,
        );
        let select_new = DipRect::new(
            deselect.x - gap - select_new_w,
            row.y,
            select_new_w,
            SELECTION_BAR_HEIGHT_DIP,
        );
        Some((select_new, deselect))
    }

    fn empty_scan_folder_rect(&self, bounds: DipRect) -> Option<DipRect> {
        if self.folder_scan_mode || self.scanning || !self.candidates.is_empty() {
            return None;
        }
        let list_rect = self.candidate_list_rect(bounds);
        let badge_size = 52.0_f32;
        let group_h = badge_size + 10.0 + 22.0 + 14.0 + ACTION_BTN_HEIGHT_DIP;
        let top_y = list_rect.y + (list_rect.height - group_h) * 0.5;
        let btn_w = 138.0_f32;
        Some(DipRect::new(
            list_rect.center_x() - btn_w * 0.5,
            top_y + badge_size + 10.0 + 22.0 + 14.0,
            btn_w,
            ACTION_BTN_HEIGHT_DIP,
        ))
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
        matches!(self.status_kind, DiscoveryStatus::NoGamesFound { .. })
            && self.status_text == self.last_auto_status
            && self.failed_stores.is_empty()
    }

    pub fn hide_status_row(&self) -> bool {
        !self.scanning
            && matches!(
                self.status_kind,
                DiscoveryStatus::Ready | DiscoveryStatus::NoGamesFound { .. }
            )
            && self.failed_stores.is_empty()
            && self.status_text == self.last_auto_status
    }

    pub fn candidate_list_rect(&self, bounds: DipRect) -> DipRect {
        let top = if self.hide_status_row() && self.candidates.is_empty() {
            if let Some((add, _, _)) = self.folder_action_rects(bounds) {
                add.bottom() + 10.0
            } else {
                bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 10.0
            }
        } else {
            self.status_row_rect(bounds).bottom() + 8.0
        };
        let footer_h = WindowFooterSurface::desired_height();
        let list_h =
            (bounds.bottom() - top - footer_h - SpacingTokens::WINDOW_FOOTER_MARGIN.vertical())
                .max(0.0);
        standard_content_rect(bounds, top, list_h)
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

    fn confirm_label(&self, ctx: &HwViewContext) -> String {
        let count = self.selected_count();
        if self.folder_scan_mode {
            if count > 0 {
                preysense_i18n::format_key(
                    ctx.locale,
                    StringKey::Add_Selected_0,
                    &[&count.to_string()],
                )
            } else {
                ctx.tr(StringKey::Add_Selected).to_string()
            }
        } else if count > 0 {
            preysense_i18n::format_key(
                ctx.locale,
                StringKey::Import_Selected_0,
                &[&count.to_string()],
            )
        } else {
            ctx.tr(StringKey::Import_Selected).to_string()
        }
    }

    /// Populates candidates marking duplicates against `existing` profiles using
    /// `GameImportIdentity` and deduplicating within the incoming batch.
    pub fn set_results(&mut self, discovered: Vec<GameProfile>, existing: &[GameProfile]) {
        self.set_results_with_failures(discovered, existing, Vec::new());
    }

    /// Populates candidates along with any stores that failed during parallel discovery.
    pub fn set_results_with_failures(
        &mut self,
        discovered: Vec<GameProfile>,
        existing: &[GameProfile],
        failed_stores: Vec<GameStorePlatform>,
    ) {
        let existing_identity = GameImportIdentity::new(existing);
        let mut batch_identity = GameImportIdentity::default();
        self.scanning = false;
        self.failed_stores = failed_stores.clone();

        let mut items: Vec<DiscoveryCandidate> = Vec::new();
        for profile in discovered {
            if profile.executable_path.trim().is_empty()
                && profile
                    .launch_target
                    .as_deref()
                    .is_none_or(|t| t.trim().is_empty())
            {
                continue;
            }
            if batch_identity.contains(&profile) {
                continue;
            }
            batch_identity.add(&profile);
            let already_exists = existing_identity.contains(&profile);
            let subtitle = if self.folder_scan_mode {
                profile.executable_path.clone()
            } else {
                let store = preysense_i18n::get(
                    Locale::EnUs,
                    store_label_key(profile.effective_store()),
                );
                let detail = profile
                    .install_directory
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        profile
                            .launch_target
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                    })
                    .unwrap_or(&profile.executable_path);
                if detail.trim().is_empty() {
                    store.to_string()
                } else {
                    format!("{store} \u{2022} {detail}")
                }
            };
            items.push(DiscoveryCandidate {
                profile,
                subtitle,
                already_exists,
                selected: !already_exists,
            });
        }

        items.sort_by(|a, b| {
            a.profile
                .effective_store()
                .as_str()
                .cmp(b.profile.effective_store().as_str())
                .then_with(|| {
                    a.profile
                        .display_name
                        .to_ascii_lowercase()
                        .cmp(&b.profile.display_name.to_ascii_lowercase())
                })
        });

        self.candidates = items;
        self.scroll.scroll_y = 0.0;
        let total = self.candidates.len();
        let new_count = self.candidates.iter().filter(|c| !c.already_exists).count();
        self.set_status_kind(if total == 0 {
            DiscoveryStatus::NoGamesFound { failed_stores }
        } else {
            DiscoveryStatus::Found {
                total,
                new_count,
                failed_stores,
            }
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
            self.pending_actions
                .push(HwViewAction::UpdateScanDirectories(
                    self.scan_directories.clone(),
                ));
        }
    }

    pub fn click_scan_now(&mut self) {
        if !self.scan_directories.is_empty() {
            self.begin_folder_scan(self.scan_directories.len());
            self.pending_actions.push(HwViewAction::StartDirectoryScan(
                self.scan_directories.clone(),
            ));
        } else {
            self.set_status_kind(DiscoveryStatus::AddFoldersHint);
        }
    }

    pub fn click_cancel_scan(&mut self) {
        self.scanning = false;
        self.set_status_kind(DiscoveryStatus::Cancelled {
            store_import: !self.folder_scan_mode,
        });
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

    fn hit_test_button(&self, pt: DipPoint, bounds: DipRect) -> Option<BtnId> {
        if let Some((add, remove, scan)) = self.folder_action_rects(bounds) {
            if add.contains(pt) {
                return Some(BtnId::AddFolder);
            }
            if remove.contains(pt) && self.selected_directory_index.is_some() {
                return Some(BtnId::RemoveFolder);
            }
            if scan.contains(pt) && !self.scanning && !self.scan_directories.is_empty() {
                return Some(BtnId::ScanNow);
            }
        }
        if let Some(cancel) = self.cancel_button_rect(bounds)
            && cancel.contains(pt)
        {
            return Some(BtnId::CancelScan);
        }
        if let Some((sel_new, deselect)) = self.selection_bar_rects(bounds) {
            if sel_new.contains(pt) {
                return Some(BtnId::SelectNew);
            }
            if deselect.contains(pt) {
                return Some(BtnId::DeselectAll);
            }
        }
        if let Some(empty_scan) = self.empty_scan_folder_rect(bounds)
            && empty_scan.contains(pt)
        {
            return Some(BtnId::EmptyScanFolder);
        }
        if self.selected_count() > 0 && self.confirm_button_rect(bounds).contains(pt) {
            return Some(BtnId::Confirm);
        }
        None
    }

    fn hit_test_folder_row(&self, pt: DipPoint, bounds: DipRect) -> Option<usize> {
        let card = self.folder_card_rect(bounds)?;
        if !card.contains(pt) || self.scan_directories.is_empty() {
            return None;
        }
        let rel_y = pt.y - card.y - 6.0;
        if rel_y < 0.0 {
            return None;
        }
        let idx = (rel_y / FOLDER_ROW_HEIGHT_DIP).floor() as usize;
        (idx < self.scan_directories.len()).then_some(idx)
    }

    fn hit_test_candidate(&self, pt: DipPoint, bounds: DipRect) -> Option<usize> {
        let list_rect = self.candidate_list_rect(bounds);
        if !list_rect.contains(pt) {
            return None;
        }
        let content_h = self.candidate_content_height();
        let max_scroll = (content_h - list_rect.height).max(0.0);
        let sy = self.scroll.scroll_y.clamp(0.0, max_scroll);
        let rel_y = pt.y - list_rect.y - CANDIDATE_LIST_PAD_V_DIP + sy;
        if rel_y < 0.0 {
            return None;
        }
        let idx = (rel_y / CANDIDATE_ROW_STRIDE_DIP).floor() as usize;
        let off = rel_y - idx as f32 * CANDIDATE_ROW_STRIDE_DIP;
        (idx < self.candidates.len() && off <= CANDIDATE_ROW_HEIGHT_DIP).then_some(idx)
    }

    fn btn_state(&self, id: BtnId, disabled: bool) -> InteractionState {
        InteractionState {
            disabled,
            hovered: !disabled && self.hovered_btn == Some(id),
            pressed: !disabled && self.pressed_btn == Some(id),
            keyboard_focused: false,
        }
    }
}

impl HwViewSurface for GameDiscoveryView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::GameDiscovery
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        let key = if self.folder_scan_mode {
            StringKey::Scan_Folder
        } else if let Some(store) = self.target_store {
            store_label_key(store)
        } else {
            StringKey::Import_All_Stores
        };
        ctx.tr(key).to_string()
    }

    fn measure_height_dip(&self, _ctx: &HwViewContext) -> f32 {
        let header = SpacingTokens::TITLE_BAR_HEIGHT + 10.0;
        let folder_h = if self.folder_scan_mode {
            self.folder_card_height() + 8.0 + ACTION_BTN_HEIGHT_DIP + 8.0
        } else {
            0.0
        };
        let status_h = if self.hide_status_row() && self.candidates.is_empty() {
            0.0
        } else {
            SELECTION_BAR_HEIGHT_DIP + 8.0
        };
        let list_h = if self.candidates.is_empty() {
            168.0
        } else {
            self.candidate_content_height().clamp(112.0, 380.0)
        };
        let footer = WindowFooterSurface::desired_height() + SpacingTokens::WINDOW_FOOTER_MARGIN.vertical();
        (header + folder_h + status_h + list_h + footer).clamp(280.0, 560.0)
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1901;
        let mut children = Vec::new();
        let bounds = ctx.client_bounds(origin_px);
        let screen = |rect| super::common::dip_rect_to_screen_px(rect, origin_px, ctx.dpi);
        if let Some(card) = self.folder_card_rect(bounds) {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1902,
                "GameDiscovery.FoldersListBox",
                ctx.tr(StringKey::Scan_Directories),
                UiaControlKind::Group,
                screen(card),
                true,
                Some(self.scan_directories.join("; ")),
                None,
                None,
                None,
            );
        }
        if let Some((add, remove, scan)) = self.folder_action_rects(bounds) {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1903,
                "GameDiscovery.AddFolderButton",
                ctx.tr(StringKey::Add_Folder),
                UiaControlKind::Button,
                screen(add),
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
                1906,
                "GameDiscovery.RemoveFolderButton",
                ctx.tr(StringKey::Remove),
                UiaControlKind::Button,
                screen(remove),
                self.selected_directory_index.is_some(),
                None,
                None,
                None,
                None,
            );
            push_uia_node(
                store,
                root_id,
                &mut children,
                1907,
                "GameDiscovery.ScanNowButton",
                ctx.tr(StringKey::Scan_Now),
                UiaControlKind::Button,
                screen(scan),
                !self.scanning && !self.scan_directories.is_empty(),
                None,
                None,
                None,
                None,
            );
        }
        if let Some(cancel) = self.cancel_button_rect(bounds) {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1908,
                "GameDiscovery.CancelScanButton",
                ctx.tr(StringKey::Cancel),
                UiaControlKind::Button,
                screen(cancel),
                true,
                None,
                None,
                None,
                None,
            );
        }
        if let Some((sel_new, deselect)) = self.selection_bar_rects(bounds) {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1909,
                "GameDiscovery.SelectNewButton",
                ctx.tr(StringKey::Select_New),
                UiaControlKind::Button,
                screen(sel_new),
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
                1910,
                "GameDiscovery.DeselectAllButton",
                ctx.tr(StringKey::Deselect_All),
                UiaControlKind::Button,
                screen(deselect),
                true,
                None,
                None,
                None,
                None,
            );
        }
        if let Some(empty_scan) = self.empty_scan_folder_rect(bounds) {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1911,
                "GameDiscovery.EmptyScanFolderButton",
                ctx.tr(StringKey::Scan_Folder),
                UiaControlKind::Button,
                screen(empty_scan),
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
                    "{} ({})",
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
                Some(c.subtitle.clone()),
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
            &self.confirm_label(ctx),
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
        let next_btn = self.hit_test_button(pt, bounds);
        let next_folder = self.hit_test_folder_row(pt, bounds);
        let next_candidate = self.hit_test_candidate(pt, bounds);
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
        let changed = self.hovered_btn != next_btn
            || self.hovered_folder != next_folder
            || cand_changed;
        self.hovered_btn = next_btn;
        self.hovered_folder = next_folder;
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
        if let Some(btn) = self.hit_test_button(pt, bounds) {
            self.pressed_btn = Some(btn);
            return true;
        }
        if let Some(idx) = self.hit_test_folder_row(pt, bounds) {
            self.selected_directory_index = Some(idx);
            return true;
        }
        if let Some(idx) = self.hit_test_candidate(pt, bounds) {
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
        ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        if let Some(pressed_idx) = self.pressed_candidate.take() {
            if self.hit_test_candidate(pt, bounds) == Some(pressed_idx) {
                let prev_checked = Some(self.candidates[pressed_idx].selected);
                self.toggle_candidate(pressed_idx);
                let next_checked = Some(self.candidates[pressed_idx].selected);
                let cb = Checkbox {
                    label: String::new(),
                    checked: next_checked,
                    state: InteractionState {
                        hovered: self.hovered_candidate == Some(pressed_idx),
                        ..Default::default()
                    },
                    automation_id: String::new(),
                };
                cb.animate_toggle(
                    &mut self.motion,
                    0x5100 + pressed_idx as u64,
                    prev_checked,
                    &ctx.theme,
                    std::time::Instant::now(),
                );
            }
            return true;
        }
        if let Some(pressed_btn) = self.pressed_btn.take() {
            if self.hit_test_button(pt, bounds) == Some(pressed_btn) {
                match pressed_btn {
                    BtnId::AddFolder => self
                        .pending_actions
                        .push(HwViewAction::BrowseDiscoveryFolder),
                    BtnId::RemoveFolder => self.remove_selected_directory(),
                    BtnId::ScanNow => self.click_scan_now(),
                    BtnId::CancelScan => self.click_cancel_scan(),
                    BtnId::SelectNew => self.select_new_only(),
                    BtnId::DeselectAll => self.deselect_all(),
                    BtnId::EmptyScanFolder => self
                        .pending_actions
                        .push(HwViewAction::OpenGameDiscovery(Some(
                            GameStorePlatform::Standalone,
                        ))),
                    BtnId::Confirm => self.click_import_selected(),
                }
            }
            return true;
        }
        false
    }

    fn handle_key_down(&mut self, vk: u16, _ctx: &HwViewContext) -> bool {
        // Escape cancels an active scan before letting the host close the window.
        if vk == 0x1B && self.scanning {
            self.click_cancel_scan();
            return true;
        }
        false
    }

    fn cancel_pointer(&mut self) {
        self.hovered_btn = None;
        self.pressed_btn = None;
        self.hovered_candidate = None;
        self.pressed_candidate = None;
        self.hovered_folder = None;
    }

    fn on_hidden(&mut self) {
        if self.scanning {
            self.scanning = false;
            self.pending_actions.push(HwViewAction::CancelDiscoveryScan);
        }
        self.cancel_pointer();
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
        draw_localized_title_bar(&self.title_bar, canvas, bar, theme, loc, &self.title(ctx))?;

        if let Some(card) = self.folder_card_rect(bounds) {
            canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;
            let dir_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CONTROL,
                TextWeight::Normal,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
            canvas.push_clip(card);
            if self.scan_directories.is_empty() {
                canvas.draw_text(
                    ctx.tr(StringKey::Add_one_or_more_folders_to_scan_for_games),
                    DipRect::new(card.x + 12.0, card.y, (card.width - 24.0).max(0.0), card.height),
                    &dir_fmt,
                    theme.text_muted,
                    None,
                )?;
            } else {
                for (i, dir) in self.scan_directories.iter().enumerate() {
                    let row = DipRect::new(
                        card.x + 6.0,
                        card.y + 6.0 + i as f32 * FOLDER_ROW_HEIGHT_DIP,
                        (card.width - 12.0).max(0.0),
                        FOLDER_ROW_HEIGHT_DIP,
                    );
                    if self.selected_directory_index == Some(i) {
                        canvas.fill_rounded_rect(row, RadiiTokens::CONTROL, theme.button_hover)?;
                    } else if self.hovered_folder == Some(i) {
                        canvas.fill_rounded_rect(row, RadiiTokens::CONTROL, theme.elevated_card_bg)?;
                    }
                    let fg = if self.selected_directory_index == Some(i) {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    };
                    canvas.draw_text(
                        dir,
                        DipRect::new(row.x + 8.0, row.y, (row.width - 16.0).max(0.0), row.height),
                        &dir_fmt,
                        fg,
                        None,
                    )?;
                }
            }
            canvas.pop_clip();
        }

        if let Some((add_rect, remove_rect, scan_rect)) = self.folder_action_rects(bounds) {
            let mut add_btn = Button::new(ctx.tr(StringKey::Add_Folder), ButtonVariant::Standard);
            add_btn.icon_key = Some("Lucide.FolderOpen");
            add_btn.automation_id = "GameDiscovery.AddFolderButton".to_string();
            add_btn.state = self.btn_state(BtnId::AddFolder, false);
            add_btn.draw(canvas, add_rect, theme, loc)?;

            let mut remove_btn = Button::new(ctx.tr(StringKey::Remove), ButtonVariant::Standard);
            remove_btn.automation_id = "GameDiscovery.RemoveFolderButton".to_string();
            remove_btn.state =
                self.btn_state(BtnId::RemoveFolder, self.selected_directory_index.is_none());
            remove_btn.draw(canvas, remove_rect, theme, loc)?;

            let mut scan_btn = Button::new(ctx.tr(StringKey::Scan_Now), ButtonVariant::Primary);
            scan_btn.icon_key = Some("Lucide.Search");
            scan_btn.automation_id = "GameDiscovery.ScanNowButton".to_string();
            scan_btn.state = self.btn_state(
                BtnId::ScanNow,
                self.scanning || self.scan_directories.is_empty(),
            );
            scan_btn.draw(canvas, scan_rect, theme, loc)?;
        }

        if !self.hide_status_row() {
            let row = self.status_row_rect(bounds);
            let cancel_rect = self.cancel_button_rect(bounds);
            let sel_rects = self.selection_bar_rects(bounds);
            let right_bound = match (cancel_rect, sel_rects) {
                (Some(cr), _) => cr.x - 8.0,
                (None, Some((sel_new, _))) => sel_new.x - 8.0,
                (None, None) => row.right(),
            };
            let text_w = (right_bound - row.x).max(0.0);
            let status_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_BODY,
                TextWeight::Normal,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
            let color = if !self.failed_stores.is_empty() {
                theme.warning_text
            } else {
                theme.text_secondary
            };
            canvas.draw_text(
                &self.localized_status(ctx),
                DipRect::new(row.x, row.y, text_w, row.height.max(SELECTION_BAR_HEIGHT_DIP)),
                &status_fmt,
                color,
                None,
            )?;
            if let Some(cr) = cancel_rect {
                let mut cancel_btn =
                    Button::new(ctx.tr(StringKey::Cancel), ButtonVariant::Standard);
                cancel_btn.automation_id = "GameDiscovery.CancelScanButton".to_string();
                cancel_btn.state = self.btn_state(BtnId::CancelScan, false);
                cancel_btn.draw(canvas, cr, theme, loc)?;
            }
        }

        if let Some((sel_new_rect, deselect_rect)) = self.selection_bar_rects(bounds) {
            let mut sel_new = Button::new(ctx.tr(StringKey::Select_New), ButtonVariant::Standard);
            sel_new.automation_id = "GameDiscovery.SelectNewButton".to_string();
            sel_new.state = self.btn_state(BtnId::SelectNew, false);
            sel_new.draw(canvas, sel_new_rect, theme, loc)?;

            let mut deselect =
                Button::new(ctx.tr(StringKey::Deselect_All), ButtonVariant::Standard);
            deselect.automation_id = "GameDiscovery.DeselectAllButton".to_string();
            deselect.state = self.btn_state(BtnId::DeselectAll, false);
            deselect.draw(canvas, deselect_rect, theme, loc)?;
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
            let empty_btn = self.empty_scan_folder_rect(bounds);
            let badge_size = 52.0_f32;
            let extra = if empty_btn.is_some() {
                14.0 + ACTION_BTN_HEIGHT_DIP
            } else {
                0.0
            };
            let group_h = badge_size + 10.0 + 22.0 + extra;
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
            let status_label = self.localized_status(ctx);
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
            if let Some(eb) = empty_btn {
                let mut scan_btn =
                    Button::new(ctx.tr(StringKey::Scan_Folder), ButtonVariant::Standard);
                scan_btn.icon_key = Some("Lucide.FolderOpen");
                scan_btn.automation_id = "GameDiscovery.EmptyScanFolderButton".to_string();
                scan_btn.state = self.btn_state(BtnId::EmptyScanFolder, false);
                scan_btn.draw(canvas, eb, theme, loc)?;
            }
        } else {
            let sub_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::Normal,
                loc,
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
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
                let top_row = DipRect::new(row.x, row.y + 1.0, row.width, 24.0);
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
                cb.draw_with_motion(canvas, top_row, theme, loc, &self.motion, 0x5100 + i as u64)?;
                if !c.subtitle.trim().is_empty() {
                    canvas.draw_text(
                        &c.subtitle,
                        DipRect::new(
                            row.x + 26.0,
                            row.y + 24.0,
                            (row.width - 28.0).max(0.0),
                            17.0,
                        ),
                        &sub_fmt,
                        theme.text_muted,
                        None,
                    )?;
                }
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

        let mut confirm = Button::new(self.confirm_label(ctx), ButtonVariant::Primary);
        confirm.automation_id = "GameDiscovery.ConfirmButton".to_string();
        confirm.state = self.btn_state(BtnId::Confirm, self.selected_count() == 0);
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
        let bounds = DipRect::new(0.0, 0.0, 480.0, 560.0);
        view.set_results(Vec::new(), &[]);
        let empty = view.candidate_list_rect(bounds);
        assert!(view.empty_result());
        assert_eq!(empty.y, SpacingTokens::TITLE_BAR_HEIGHT + 10.0);
        view.status_text = "Scan failed".to_string();
        let custom = view.candidate_list_rect(bounds);
        assert!(!view.empty_result());
        assert_eq!(custom.y, view.status_row_rect(bounds).bottom() + 8.0);
        assert_eq!(custom.bottom(), empty.bottom());
        assert!(custom.bottom() < view.confirm_button_rect(bounds).y);
    }

    #[test]
    fn marks_duplicates_dedupes_within_batch_and_imports_only_selected() {
        let existing = vec![GameProfile {
            id: "existing-steam".into(),
            display_name: "Portal 2".into(),
            steam_app_id: Some(620),
            store: Some(GameStorePlatform::Steam),
            store_id: Some("620".into()),
            launch_target: Some("steam://rungameid/620".into()),
            ..GameProfile::default()
        }];
        let ep = GameProfile {
            id: "new-epic".into(),
            display_name: "Alan Wake 2".into(),
            store: Some(GameStorePlatform::Epic),
            store_id: Some("aw2".into()),
            executable_path: r"D:\Epic\AW2\aw2.exe".into(),
            install_directory: Some(r"D:\Epic\AW2".into()),
            ..GameProfile::default()
        };
        let discovered = vec![existing[0].clone(), ep.clone(), ep];
        let mut view = GameDiscoveryView::new(false);
        assert_eq!(view.spec().width_dip, 620);
        assert!(view.spec().show_in_taskbar);
        view.set_results(discovered, &existing);
        assert_eq!(view.candidates.len(), 2);
        let aw2 = view
            .candidates
            .iter()
            .find(|c| c.profile.display_name == "Alan Wake 2")
            .unwrap();
        let p2 = view
            .candidates
            .iter()
            .find(|c| c.profile.display_name == "Portal 2")
            .unwrap();
        assert!(p2.already_exists);
        assert!(!p2.selected);
        assert!(!aw2.already_exists);
        assert!(aw2.selected);
        assert!(aw2.subtitle.contains(r"D:\Epic\AW2"));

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
    fn partial_failure_shows_warning_and_selection_buttons_work() {
        let mut view = GameDiscoveryView::new(false);
        let bounds = DipRect::new(0.0, 0.0, 620.0, 560.0);
        let ctx = HwViewContext::default();
        view.open_for_store_with_directories(None, &[]);
        assert_eq!(view.title(&ctx), ctx.tr(StringKey::Import_All_Stores));
        assert!(view.scanning);
        assert!(view.cancel_button_rect(bounds).is_some());

        view.set_results_with_failures(
            vec![GameProfile {
                id: "s1".into(),
                display_name: "Hades".into(),
                store: Some(GameStorePlatform::Steam),
                store_id: Some("1145360".into()),
                executable_path: r"D:\Steam\Hades\Hades.exe".into(),
                ..GameProfile::default()
            }],
            &[],
            vec![GameStorePlatform::Gog],
        );
        assert!(!view.scanning);
        assert!(view.localized_status(&ctx).contains("GOG"));
        assert_eq!(view.selected_count(), 1);
        assert!(view.confirm_label(&ctx).contains("1"));

        view.deselect_all();
        assert_eq!(view.selected_count(), 0);
        view.select_new_only();
        assert_eq!(view.selected_count(), 1);
    }

    #[test]
    fn scrolls_past_10_candidates_toggles_scrolled_row_and_localizes_status() {
        let mut view = GameDiscoveryView::new(false);
        let bounds = DipRect::new(0.0, 0.0, 620.0, 560.0);

        let discovered: Vec<GameProfile> = (0..25)
            .map(|i| GameProfile {
                id: format!("g-{i}"),
                display_name: format!("Game {i:02}"),
                store: Some(GameStorePlatform::Steam),
                store_id: Some(format!("{}", 1000 + i)),
                executable_path: format!(r"D:\Games\G{i}\g{i}.exe"),
                ..GameProfile::default()
            })
            .collect();
        view.set_results(discovered, &[]);
        let list_rect = view.candidate_list_rect(bounds);

        view.sync_scroll_metrics(list_rect.height);
        assert!(view.scroll.max_scroll() > 0.0);

        view.scroll_wheel(-25.0, list_rect.height);
        let visible = view.visible_candidate_range(list_rect.height);
        assert!(
            visible.start >= 10,
            "expected scrolled start >= 10, got {visible:?}"
        );
        assert_eq!(visible.end, 25);

        let row24_y = list_rect.y + CANDIDATE_LIST_PAD_V_DIP + 24.0 * CANDIDATE_ROW_STRIDE_DIP
            - view.scroll.scroll_y
            + 12.0;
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
    fn folder_scan_controls_add_select_remove_scan_and_cancel() {
        let ctx = HwViewContext::default();
        let bounds = DipRect::new(0.0, 0.0, 620.0, 560.0);
        let mut view = GameDiscoveryView::new(false);
        view.open_for_store_with_directories(
            Some(GameStorePlatform::Standalone),
            &[r"D:\Games".to_owned()],
        );
        assert!(view.folder_scan_mode);
        assert!(view.scanning);

        // Escape cancels active scan before closing dialog.
        assert!(view.handle_key_down(0x1B, &ctx));
        assert!(!view.scanning);
        assert_eq!(view.drain_actions(), vec![HwViewAction::CancelDiscoveryScan]);

        // Add Folder opens picker.
        let (add_rect, remove_rect, scan_rect) = view.folder_action_rects(bounds).unwrap();
        let apt = DipPoint::new(add_rect.center_x(), add_rect.center_y());
        assert!(view.handle_pointer_down(apt, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_up(apt, MouseButton::Left, bounds, &ctx));
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::BrowseDiscoveryFolder]
        );

        // Scan Now dispatches StartDirectoryScan.
        let spt = DipPoint::new(scan_rect.center_x(), scan_rect.center_y());
        assert!(view.handle_pointer_down(spt, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_up(spt, MouseButton::Left, bounds, &ctx));
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::StartDirectoryScan(vec![r"D:\Games".to_owned()])]
        );
        assert!(view.handle_key_down(0x1B, &ctx));
        let _ = view.drain_actions();

        // Select row 0 and remove it -> persists updated scan directories.
        let card = view.folder_card_rect(bounds).unwrap();
        let row0 = DipPoint::new(card.x + 20.0, card.y + 12.0);
        assert!(view.handle_pointer_down(row0, MouseButton::Left, bounds, &ctx));
        let rpt = DipPoint::new(remove_rect.center_x(), remove_rect.center_y());
        assert!(view.handle_pointer_down(rpt, MouseButton::Left, bounds, &ctx));
        assert!(view.handle_pointer_up(rpt, MouseButton::Left, bounds, &ctx));
        assert!(view.scan_directories.is_empty());
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::UpdateScanDirectories(Vec::new())]
        );
    }

    #[test]
    fn folder_scan_and_store_modes_draw_without_error_on_software_d2d() {
        use preysense_ui::dpi::{DpiScale, PxSize};
        use preysense_ui::renderer::{DashboardRenderer, RendererBackendMode};
        use preysense_ui::window::{WindowConfig, WindowEvent, WindowEventHandler, WindowHost, create_window};

        struct NoopHandler;
        impl WindowEventHandler for NoopHandler {
            fn on_event(&mut self, _host: &mut WindowHost, _event: WindowEvent) {}
        }

        let hwnd = create_window(
            WindowConfig {
                width_dip: 620.0,
                height_dip: 560.0,
                show_in_taskbar: false,
                ..Default::default()
            },
            RendererBackendMode::Software,
            Box::new(NoopHandler),
        )
        .expect("create hidden software test HWND");
        let mut renderer = DashboardRenderer::new(RendererBackendMode::Software);
        let ctx = HwViewContext::default();
        let bounds = DipRect::new(0.0, 0.0, 620.0, 560.0);

        // Folder scan mode with saved dirs + candidate row + scanning off.
        let mut folder_view = GameDiscoveryView::new(true);
        folder_view.open_for_store_with_directories(
            Some(GameStorePlatform::Standalone),
            &[r"D:\Games".to_owned(), r"E:\MoreGames".to_owned()],
        );
        folder_view.selected_directory_index = Some(0);
        folder_view.set_results(
            vec![GameProfile {
                id: "f1".into(),
                display_name: "Space Quest".into(),
                executable_path: r"D:\Games\SpaceQuest\SpaceQuest.exe".into(),
                store: Some(GameStorePlatform::Standalone),
                ..GameProfile::default()
            }],
            &[],
        );
        let folder_res = renderer.render_frame(
            hwnd,
            PxSize {
                width: 620,
                height: 560,
            },
            DpiScale::STANDARD,
            false,
            ctx.theme.window_shell_bg.with_alpha(255),
            |canvas| folder_view.draw(canvas, bounds, &ctx),
        );
        assert!(
            folder_res.is_ok(),
            "folder scan mode must draw cleanly without missing icons: {folder_res:?}"
        );

        // Store import mode with candidates + partial failure warning.
        let mut store_view = GameDiscoveryView::new(false);
        store_view.open_for_store_with_directories(None, &[]);
        store_view.set_results_with_failures(
            vec![GameProfile {
                id: "s1".into(),
                display_name: "Hades".into(),
                store: Some(GameStorePlatform::Steam),
                store_id: Some("1145360".into()),
                install_directory: Some(r"D:\Steam\steamapps\common\Hades".into()),
                executable_path: r"D:\Steam\steamapps\common\Hades\Hades.exe".into(),
                ..GameProfile::default()
            }],
            &[],
            vec![GameStorePlatform::Gog],
        );
        let store_res = renderer.render_frame(
            hwnd,
            PxSize {
                width: 620,
                height: 560,
            },
            DpiScale::STANDARD,
            false,
            ctx.theme.window_shell_bg.with_alpha(255),
            |canvas| store_view.draw(canvas, bounds, &ctx),
        );
        assert!(
            store_res.is_ok(),
            "store import mode must draw cleanly with partial failure warning: {store_res:?}"
        );
        renderer.release_all();
        // SAFETY: Destroys the test-owned hidden window handle created above.
        unsafe {
            let _ = preysense_platform::windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
        }
    }
}
