//! `GameDiscovery.Window` — multi-store & directory scan discovery dialog
//! (width 620, min 480, max 620, max_height 560, `ShowInTaskbar = false`).

use preysense_core::games::{GameImportIdentity, GameProfile};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, Checkbox, WindowFooterSurface, WindowTitleBar,
};
use preysense_ui::dpi::{DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};

use crate::automation_ids;
use crate::window_specs::WindowSurfaceId;

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, draw_localized_title_bar, finish_uia_root,
    push_close_button_uia, push_uia_node, standard_content_rect,
};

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
        Self {
            title_bar,
            folder_scan_mode,
            scan_directories: Vec::new(),
            selected_directory_index: None,
            scanning: false,
            status_text: "Ready".to_string(),
            candidates: Vec::new(),
            pending_actions: Vec::new(),
        }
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
            self.pending_actions.push(HwViewAction::StartDirectoryScan(
                self.scan_directories.clone(),
            ));
        }
    }

    pub fn click_cancel_scan(&mut self) {
        self.scanning = false;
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
            Some(format!("{} candidates", self.candidates.len())),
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

        let mut y = bar.bottom() + 10.0;
        let status_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_BODY,
            TextWeight::Normal,
            loc,
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center);
        canvas.draw_text(
            &self.status_text,
            standard_content_rect(bounds, y, 22.0),
            &status_fmt,
            theme.text_secondary,
            None,
        )?;
        y += 28.0;

        let footer_h = WindowFooterSurface::desired_height();
        let list_h =
            (bounds.bottom() - y - footer_h - SpacingTokens::WINDOW_FOOTER_MARGIN.vertical())
                .max(80.0);
        let list_rect = standard_content_rect(bounds, y, list_h);
        canvas.fill_rounded_rect(list_rect, RadiiTokens::CARD, theme.card_bg)?;

        for (i, c) in self.candidates.iter().take(10).enumerate() {
            let row = DipRect::new(
                list_rect.x + 12.0,
                list_rect.y + 8.0 + i as f32 * 34.0,
                list_rect.width - 24.0,
                30.0,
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

        let mut confirm = Button::new(ctx.tr(StringKey::Add_Selected), ButtonVariant::Primary);
        confirm.automation_id = "GameDiscovery.ConfirmButton".to_string();
        confirm.state.disabled = self.selected_count() == 0;
        let footer = WindowFooterSurface {
            buttons: vec![confirm],
        };
        let fr = standard_content_rect(
            bounds,
            bounds.bottom() - SpacingTokens::WINDOW_FOOTER_MARGIN.bottom - footer_h,
            footer_h,
        );
        footer.draw(canvas, fr, theme, loc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_core::games::GameStorePlatform;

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
}
