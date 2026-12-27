//! `GameConfiguration.Window` — per-game General & Performance editor
//! (width 600, `ShowInTaskbar = false`, child dialog, 2-action footer Remove / Save).
//!
//! Contracts enforced (`DESIGN.md` §4):
//! - `Launch & Detection Settings` collapsed by default.
//! - `run_as_administrator` explicit toggle **defaults to `false`**.
//! - 2:3 `PortraitGameCard` preview (`is_preview = true`, NO interactive overlays).
//! - Deduplicated Additional Executables; Launch Target follows Game Executable
//!   unless explicitly overridden; Working Directory resolved separately from Install Dir.
//! - Disabling Game Profile collapses tuning while preserving all saved values.
//! - Independent 5–250 W PL1/PL2 sliders (5 W drag snap, 1 W step, no `PL2 >= PL1` clamp).

use preysense_contracts::{FanControlMode, PowerMode};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, CpuPowerLimitSliderRow, GameCardItem, LabeledTabSwitcher, PortraitGameCard,
    RectangularSwitch, SegmentedTabs, SettingSwitchRow, TextBox, WindowFooterSurface,
    WindowTitleBar,
};
use preysense_ui::dpi::{DipRect, PxRect};
use preysense_ui::renderer::{Canvas, RenderError};
use preysense_ui::theme::{RadiiTokens, SpacingTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};

use crate::automation_ids;
use crate::game_config_state::{GameConfigDraft, GameConfigEditor};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, draw_localized_title_bar, finish_uia_root,
    push_close_button_uia, push_uia_node, standard_content_rect,
};

/// Active tab in `GameConfigView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GameConfigTab {
    #[default]
    General,
    Performance,
}

/// View state for `GameConfiguration.Window`.
#[derive(Debug, Clone)]
pub struct GameConfigView {
    pub title_bar: WindowTitleBar,
    pub game_id: String,
    pub active_tab: GameConfigTab,
    pub editor: GameConfigEditor,
    pub artwork_preview: PortraitGameCard,
    pub display_name_box: TextBox,
    pub install_dir_box: TextBox,
    pub exe_path_box: TextBox,
    pub launch_target_box: TextBox,
    pub launch_args_box: TextBox,
    pub working_dir_box: TextBox,
    pub pl1_row: CpuPowerLimitSliderRow,
    pub pl2_row: CpuPowerLimitSliderRow,
    pub artwork_status: Option<String>,
    pub status_text: Option<String>,
    pending_actions: Vec<HwViewAction>,
}

impl GameConfigView {
    pub fn new(game_id: impl Into<String>, mut initial: GameConfigDraft) -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::games::CONFIG_WINDOW);
        let id = game_id.into();
        // Enforce safe default only on fresh construction when explicitly requested via `default_draft`.
        let mut display_name_box = TextBox::new("Display Name");
        display_name_box.set_text(initial.display_name.clone());
        display_name_box.automation_id = "GameConfiguration.DisplayNameBox".to_string();

        let mut install_dir_box = TextBox::new("Install Directory");
        install_dir_box.set_text(initial.install_directory.clone());
        install_dir_box.automation_id = "GameConfiguration.InstallDirBox".to_string();

        let mut exe_path_box = TextBox::new("Game Executable");
        exe_path_box.set_text(initial.game_executable.clone());
        exe_path_box.automation_id = "GameConfiguration.ExecutablePathBox".to_string();

        let mut launch_target_box = TextBox::new("Use Game Executable");
        if let Some(ref t) = initial.explicit_launch_target {
            launch_target_box.set_text(t.clone());
        }
        launch_target_box.automation_id = "GameConfiguration.LaunchTargetBox".to_string();

        let mut launch_args_box = TextBox::new("Optional");
        launch_args_box.set_text(initial.launch_arguments.clone());
        launch_args_box.automation_id = "GameConfiguration.LaunchArgsBox".to_string();

        let mut working_dir_box = TextBox::new("Automatic");
        if let Some(ref wd) = initial.explicit_working_directory {
            working_dir_box.set_text(wd.clone());
        }
        working_dir_box.automation_id = "GameConfiguration.WorkingDirBox".to_string();

        let mut pl1_row =
            CpuPowerLimitSliderRow::new("PL1", initial.cpu_pl1_watts.map(|w| w as u32), true);
        pl1_row.slider.automation_id = "GameConfiguration.Pl1Row".to_string();
        let mut pl2_row =
            CpuPowerLimitSliderRow::new("PL2", initial.cpu_pl2_watts.map(|w| w as u32), true);
        pl2_row.slider.automation_id = "GameConfiguration.Pl2Row".to_string();

        // Normalize empty optional path overrides to `None` so no redundant values persist.
        if initial
            .explicit_launch_target
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            initial.explicit_launch_target = None;
        }
        if initial
            .explicit_working_directory
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            initial.explicit_working_directory = None;
        }

        let preview = PortraitGameCard::new(
            GameCardItem {
                id: id.clone(),
                display_name: initial.display_name.clone(),
                is_favorite: false,
                has_artwork: false,
                has_app_icon: false,
            },
            true,
        );

        Self {
            title_bar,
            game_id: id,
            active_tab: GameConfigTab::General,
            editor: GameConfigEditor::new(initial),
            artwork_preview: preview,
            display_name_box,
            install_dir_box,
            exe_path_box,
            launch_target_box,
            launch_args_box,
            working_dir_box,
            pl1_row,
            pl2_row,
            artwork_status: None,
            status_text: None,
            pending_actions: Vec::new(),
        }
    }

    /// Creates a safe blank game configuration draft with `run_as_admin = false`.
    pub fn default_draft(
        display_name: impl Into<String>,
        exe: impl Into<String>,
    ) -> GameConfigDraft {
        GameConfigDraft {
            display_name: display_name.into(),
            install_directory: String::new(),
            game_executable: exe.into(),
            additional_executables: Vec::new(),
            explicit_launch_target: None,
            launch_arguments: String::new(),
            explicit_working_directory: None,
            run_as_admin: false,
            enable_game_profile: true,
            power_mode: PowerMode::Balanced,
            cpu_boost_override: None,
            cpu_pl1_watts: None,
            cpu_pl2_watts: None,
            cpu_tau_seconds: None,
            gpu_power_limit_watts: None,
            fan_mode_override: None,
        }
    }

    pub fn set_run_as_admin(&mut self, enabled: bool) {
        self.editor.draft.run_as_admin = enabled;
    }

    pub fn set_fan_override(&mut self, mode: Option<FanControlMode>) {
        self.editor.draft.fan_mode_override = mode;
    }

    pub fn add_additional_executable(&mut self, path: &str) -> bool {
        self.editor.add_additional_executable(path)
    }

    pub fn click_save(&mut self) {
        let non_empty = |text: &str| {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        self.editor.draft.display_name = self.display_name_box.text().to_string();
        self.editor.draft.install_directory = self.install_dir_box.text().to_string();
        self.editor.draft.game_executable = self.exe_path_box.text().to_string();
        self.editor.draft.explicit_launch_target = non_empty(self.launch_target_box.text());
        self.editor.draft.launch_arguments = self.launch_args_box.text().to_string();
        self.editor.draft.explicit_working_directory = non_empty(self.working_dir_box.text());
        self.editor.draft.cpu_pl1_watts = self.pl1_row.watts.map(|w| w as i32);
        self.editor.draft.cpu_pl2_watts = self.pl2_row.watts.map(|w| w as i32);
        if !self.editor.save_enabled() {
            return;
        }
        let draft = self.editor.draft.clone();
        self.pending_actions.push(HwViewAction::SaveGameConfig {
            game_id: self.game_id.clone(),
            draft: Box::new(draft),
        });
        self.editor.mark_saved();
    }

    pub fn click_remove(&mut self) {
        self.pending_actions
            .push(HwViewAction::RemoveGame(self.game_id.clone()));
    }

    pub fn click_browse_artwork(&mut self) {
        self.pending_actions
            .push(HwViewAction::BrowseArtwork(self.game_id.clone()));
    }

    pub fn click_refresh_artwork(&mut self) {
        self.pending_actions
            .push(HwViewAction::RefreshArtwork(self.game_id.clone()));
    }

    pub fn click_reset_artwork(&mut self) {
        self.pending_actions
            .push(HwViewAction::ResetArtwork(self.game_id.clone()));
    }

    pub fn click_open_folder(&mut self) {
        self.pending_actions
            .push(HwViewAction::OpenGameFolder(self.game_id.clone()));
    }
}

impl HwViewSurface for GameConfigView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::GameConfig
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Game_Configuration).to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        let body = match self.active_tab {
            GameConfigTab::General => {
                320.0
                    + if self.editor.launch_detection_expanded {
                        220.0
                    } else {
                        0.0
                    }
            }
            GameConfigTab::Performance => {
                64.0 + if self.editor.tuning_visible() {
                    340.0
                } else {
                    0.0
                }
            }
        };
        let total = SpacingTokens::TITLE_BAR_HEIGHT
            + 50.0 // 2-tab bar
            + body
            + SpacingTokens::WINDOW_FOOTER_MARGIN.vertical()
            + WindowFooterSurface::desired_height();
        total.min(ctx.max_work_height_dip())
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1801;
        let mut children = Vec::new();
        push_uia_node(
            store,
            root_id,
            &mut children,
            1802,
            automation_ids::games::CONFIG_TAB_GENERAL,
            ctx.tr(StringKey::General),
            UiaControlKind::TabItem,
            origin_px,
            true,
            None,
            None,
            None,
            Some(self.active_tab == GameConfigTab::General),
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1803,
            "GameConfiguration.TabPerformanceRadio",
            ctx.tr(StringKey::Performance),
            UiaControlKind::TabItem,
            origin_px,
            true,
            None,
            None,
            None,
            Some(self.active_tab == GameConfigTab::Performance),
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1804,
            "GameConfiguration.DisplayNameBox",
            ctx.tr(StringKey::Display_Name),
            UiaControlKind::Edit,
            origin_px,
            true,
            Some(self.display_name_box.text().to_string()),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1805,
            "GameConfiguration.ExpanderLaunchDetection",
            ctx.tr(StringKey::Launch_and_Detection_Settings),
            UiaControlKind::Button,
            origin_px,
            true,
            None,
            Some(self.editor.launch_detection_expanded),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1806,
            "GameConfiguration.RunAsAdminSwitch",
            ctx.tr(StringKey::Run_as_Administrator),
            UiaControlKind::CheckBox,
            origin_px,
            true,
            None,
            Some(self.editor.draft.run_as_admin),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1807,
            "GameConfiguration.EnabledSwitch",
            ctx.tr(StringKey::Enable_Game_Profile),
            UiaControlKind::CheckBox,
            origin_px,
            true,
            None,
            Some(self.editor.draft.enable_game_profile),
            None,
            None,
        );
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::games::CONFIG_WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::games::CONFIG_WINDOW,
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
        let pad = SpacingTokens::CARD_PADDING;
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
            ctx.tr(StringKey::Game_Configuration),
        )?;

        let tab_bar = LabeledTabSwitcher {
            left_text: ctx.tr(StringKey::General).to_string(),
            right_text: ctx.tr(StringKey::Performance).to_string(),
            left_icon: None,
            right_icon: None,
            selected_index: usize::from(self.active_tab == GameConfigTab::Performance),
            left_state: Default::default(),
            right_state: Default::default(),
        };
        let tab_rect = standard_content_rect(bounds, bar.bottom() + 8.0, 38.0);
        tab_bar.draw(canvas, tab_rect, theme, loc)?;

        let body_y = tab_rect.bottom() + 10.0;
        let footer_h = WindowFooterSurface::desired_height();
        let body_h =
            (bounds.bottom() - body_y - footer_h - SpacingTokens::WINDOW_FOOTER_MARGIN.vertical())
                .max(120.0);
        let card = standard_content_rect(bounds, body_y, body_h);
        canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;

        match self.active_tab {
            GameConfigTab::General => {
                let rw = card.width - pad * 2.0;
                self.display_name_box.draw(
                    canvas,
                    DipRect::new(card.x + pad, card.y + pad, rw, 34.0),
                    theme,
                    loc,
                )?;
                self.artwork_preview.draw(
                    canvas,
                    DipRect::new(card.x + pad, card.y + pad + 44.0, 88.0, 132.0),
                    theme,
                    loc,
                )?;
                self.exe_path_box.draw(
                    canvas,
                    DipRect::new(card.x + pad, card.y + pad + 188.0, rw, 34.0),
                    theme,
                    loc,
                )?;
                if self.editor.launch_detection_expanded {
                    let admin = SettingSwitchRow {
                        title: ctx.tr(StringKey::Run_as_Administrator).to_string(),
                        icon_key: Some("Lucide.Zap"),
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: self.editor.draft.run_as_admin,
                            on_text: None,
                            off_text: None,
                            state: Default::default(),
                            automation_id: "GameConfiguration.RunAsAdminSwitch".to_string(),
                        },
                    };
                    admin.draw(
                        canvas,
                        DipRect::new(card.x + pad, card.y + pad + 236.0, rw, 28.0),
                        theme,
                        loc,
                    )?;
                }
            }
            GameConfigTab::Performance => {
                let rw = card.width - pad * 2.0;
                let en = SettingSwitchRow {
                    title: ctx.tr(StringKey::Enable_Game_Profile).to_string(),
                    icon_key: Some("Lucide.CircleCheck"),
                    warning_tooltip: None,
                    switch: RectangularSwitch {
                        checked: self.editor.draft.enable_game_profile,
                        on_text: None,
                        off_text: None,
                        state: Default::default(),
                        automation_id: "GameConfiguration.EnabledSwitch".to_string(),
                    },
                };
                en.draw(
                    canvas,
                    DipRect::new(card.x + pad, card.y + pad, rw, 28.0),
                    theme,
                    loc,
                )?;
                if self.editor.tuning_visible() {
                    self.pl1_row.slider.draw(
                        canvas,
                        DipRect::new(card.x + pad, card.y + pad + 40.0, rw, 22.0),
                        DipRect::new(card.x + pad, card.y + pad + 62.0, rw, 30.0),
                        theme,
                        loc,
                    )?;
                    self.pl2_row.slider.draw(
                        canvas,
                        DipRect::new(card.x + pad, card.y + pad + 98.0, rw, 22.0),
                        DipRect::new(card.x + pad, card.y + pad + 120.0, rw, 30.0),
                        theme,
                        loc,
                    )?;
                    let fan_tabs = SegmentedTabs {
                        labels: vec![
                            ctx.tr(StringKey::Auto).to_string(),
                            ctx.tr(StringKey::Max).to_string(),
                            ctx.tr(StringKey::Custom).to_string(),
                        ],
                        selected_index: match self.editor.draft.fan_mode_override {
                            Some(FanControlMode::Max) => 1,
                            Some(FanControlMode::Custom) => 2,
                            _ => 0,
                        },
                        gap_dip: 0.0,
                        states: vec![Default::default(); 3],
                    };
                    fan_tabs.draw(
                        canvas,
                        DipRect::new(card.x + pad, card.y + pad + 162.0, rw, 38.0),
                        theme,
                        loc,
                    )?;
                }
            }
        }

        let mut remove = Button::subtle_danger(ctx.tr(StringKey::Remove_Game));
        remove.automation_id = "GameConfiguration.RemoveButton".to_string();
        let mut save = Button::primary(ctx.tr(StringKey::Save));
        save.automation_id = "GameConfiguration.SaveButton".to_string();
        save.icon_key = Some("Lucide.Save");
        save.state.disabled = !self.editor.save_enabled();
        let footer = WindowFooterSurface {
            buttons: vec![remove, save],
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

    #[test]
    fn defaults_run_as_admin_false_collapses_launch_detection_and_preview_has_no_overlays() {
        let draft = GameConfigView::default_draft("Hades II", r"D:\Games\Hades II\Hades2.exe");
        assert!(!draft.run_as_admin);
        let view = GameConfigView::new("hades-2", draft);
        assert_eq!(view.spec().width_dip, 600);
        assert!(!view.spec().show_in_taskbar);
        assert!(!view.editor.launch_detection_expanded);
        assert!(view.artwork_preview.is_preview);
        assert_eq!(view.artwork_preview.card_tooltip(), None);
        assert!(!view.artwork_preview.show_configure_overlay());
        assert!(!view.artwork_preview.show_favorite_overlay());
    }

    #[test]
    fn save_syncs_all_text_boxes_and_normalizes_blank_overrides_to_none() {
        let mut view =
            GameConfigView::new("g-1", GameConfigView::default_draft("Demo", r"D:\demo.exe"));
        view.install_dir_box.set_text(r"D:\Games\Demo");
        view.exe_path_box.set_text(r"D:\Games\Demo\bin\demo.exe");
        view.launch_target_box.set_text("   ");
        view.launch_args_box.set_text("-dx12");
        view.working_dir_box.set_text(r"D:\Games\Demo\bin");
        view.click_save();

        match view.drain_actions().pop().expect("SaveGameConfig emitted") {
            HwViewAction::SaveGameConfig { draft, .. } => {
                assert_eq!(draft.install_directory, r"D:\Games\Demo");
                assert_eq!(draft.game_executable, r"D:\Games\Demo\bin\demo.exe");
                assert_eq!(draft.explicit_launch_target, None);
                assert_eq!(draft.launch_arguments, "-dx12");
                assert_eq!(
                    draft.explicit_working_directory.as_deref(),
                    Some(r"D:\Games\Demo\bin")
                );
            }
            other => panic!("unexpected action: {other:?}"),
        }
    }
}
