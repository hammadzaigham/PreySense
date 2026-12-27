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
    Button, ButtonVariant, CpuPowerLimitSliderRow, GameCardItem, LabeledTabSwitcher,
    PortraitGameCard, RectangularSwitch, SegmentedTabs, SettingDropdownRow, SettingSwitchRow,
    TextBox, ThemedIcon, WindowFooterSurface, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};

use crate::automation_ids;
use crate::game_config_state::{GameConfigDraft, GameConfigEditor};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, draw_localized_title_bar,
    draw_separator, finish_uia_root, power_mode_label, power_mode_to_index, push_close_button_uia,
    push_uia_node, standard_content_rect,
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
    scroll_y: f32,
    pending_actions: Vec<HwViewAction>,
}

impl GameConfigView {
    pub fn new(game_id: impl Into<String>, mut initial: GameConfigDraft) -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::games::CONFIG_WINDOW);
        let id = game_id.into();
        // Enforce safe default only on fresh construction when explicitly requested via `default_draft`.
        let mut display_name_box = TextBox::new("");
        display_name_box.set_text(initial.display_name.clone());
        display_name_box.automation_id = "GameConfiguration.DisplayNameBox".to_string();

        let mut install_dir_box = TextBox::new("");
        install_dir_box.set_text(initial.install_directory.clone());
        install_dir_box.automation_id = "GameConfiguration.InstallDirBox".to_string();

        let mut exe_path_box = TextBox::new("");
        exe_path_box.set_text(initial.game_executable.clone());
        exe_path_box.automation_id = "GameConfiguration.ExecutablePathBox".to_string();

        let mut launch_target_box = TextBox::new("");
        if let Some(ref t) = initial.explicit_launch_target {
            launch_target_box.set_text(t.clone());
        }
        launch_target_box.automation_id = "GameConfiguration.LaunchTargetBox".to_string();

        let mut launch_args_box = TextBox::new("");
        launch_args_box.set_text(initial.launch_arguments.clone());
        launch_args_box.automation_id = "GameConfiguration.LaunchArgsBox".to_string();

        let mut working_dir_box = TextBox::new("");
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
            scroll_y: 0.0,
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

    const BODY_TOP: f32 = SpacingTokens::TITLE_BAR_HEIGHT + 8.0 + 38.0 + 10.0;

    fn body_height(&self) -> f32 {
        let rows = match self.active_tab {
            GameConfigTab::General => {
                // Two labelled fields, artwork, separator and expander.
                let base = 62.0 + 144.0 + 62.0 + 8.0;
                if self.editor.launch_detection_expanded {
                    base + 30.0 + 24.0 + 3.0 * 38.0 + 4.0 + 28.0
                } else {
                    base + 24.0
                }
            }
            GameConfigTab::Performance if self.editor.tuning_visible() => {
                // Profile, mode, boost, CPU limits, PL1/2, Tau, GPU and fan tabs.
                36.0 + 40.0 + 34.0 + 32.0 + 50.0 + 52.0 + 22.0 + 34.0 + 24.0 + 38.0
            }
            GameConfigTab::Performance => 28.0,
        };
        rows + 2.0 * SpacingTokens::CARD_PADDING
    }

    fn viewport(&self, bounds: DipRect) -> EditorViewport {
        EditorViewport::new(bounds, Self::BODY_TOP, self.body_height(), self.scroll_y)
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
        EditorViewport::height(Self::BODY_TOP, self.body_height()).min(ctx.max_work_height_dip())
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        self.viewport(bounds).wheel(pt, delta, &mut self.scroll_y)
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

        let viewport = self.viewport(bounds);
        canvas.push_clip(viewport.rect);
        let card = standard_content_rect(
            bounds,
            viewport.rect.y - viewport.scroll.scroll_y,
            viewport.scroll.content_height,
        );
        canvas.fill_rounded_rect(card, RadiiTokens::CARD, theme.card_bg)?;

        match self.active_tab {
            GameConfigTab::General => {
                let rw = card.width - pad * 2.0;
                let label_fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_CAPTION,
                    TextWeight::Medium,
                    loc,
                )
                .with_align(TextAlign::Leading, VerticalAlign::Center)
                .with_ellipsis(true);
                let mut gy = card.y + pad;

                // Display Name
                canvas.draw_text(
                    ctx.tr(StringKey::Display_Name),
                    DipRect::new(card.x + pad, gy, rw, 16.0),
                    &label_fmt,
                    theme.text_secondary,
                    None,
                )?;
                gy += 18.0;
                self.display_name_box.draw(
                    canvas,
                    DipRect::new(card.x + pad, gy, rw, 34.0),
                    theme,
                    loc,
                )?;
                gy += 44.0;

                // Artwork 2:3 preview + Install Directory & Open Folder + Browse/Refresh/Reset
                self.artwork_preview.draw(
                    canvas,
                    DipRect::new(card.x + pad, gy, 88.0, 132.0),
                    theme,
                    loc,
                )?;
                let side_x = card.x + pad + 102.0;
                let side_w = (rw - 102.0).max(100.0);
                canvas.draw_text(
                    ctx.tr(StringKey::Install_Directory),
                    DipRect::new(side_x, gy + 4.0, side_w, 16.0),
                    &label_fmt,
                    theme.text_secondary,
                    None,
                )?;
                self.install_dir_box.draw(
                    canvas,
                    DipRect::new(side_x, gy + 22.0, (side_w - 40.0).max(40.0), 34.0),
                    theme,
                    loc,
                )?;
                let mut open_folder = Button::new("", ButtonVariant::IconOnly);
                open_folder.icon_key = Some("Lucide.FolderOpen");
                open_folder.tooltip = Some(ctx.tr(StringKey::Open_Game_Folder).to_string());
                open_folder.draw(
                    canvas,
                    DipRect::new(side_x + side_w - 34.0, gy + 22.0, 34.0, 34.0),
                    theme,
                    loc,
                )?;
                let art_btn_w = ((side_w - 12.0) / 3.0).max(48.0);
                for (i, (key, icon)) in [
                    (StringKey::Browse, Some("Lucide.FolderOpen")),
                    (StringKey::Refresh, Some("Lucide.RefreshCw")),
                    (StringKey::Reset, Some("Lucide.RotateCcw")),
                ]
                .into_iter()
                .enumerate()
                {
                    let mut ab = Button::new(ctx.tr(key), ButtonVariant::Standard);
                    ab.icon_key = icon;
                    ab.draw(
                        canvas,
                        DipRect::new(
                            side_x + i as f32 * (art_btn_w + 6.0),
                            gy + 68.0,
                            art_btn_w,
                            32.0,
                        ),
                        theme,
                        loc,
                    )?;
                }
                if let Some(ref status) = self.artwork_status {
                    canvas.draw_text(
                        status,
                        DipRect::new(side_x, gy + 106.0, side_w, 20.0),
                        &label_fmt,
                        theme.text_muted,
                        None,
                    )?;
                }
                gy += 144.0;

                // Game Executable
                canvas.draw_text(
                    ctx.tr(StringKey::Game_Executable),
                    DipRect::new(card.x + pad, gy, rw, 16.0),
                    &label_fmt,
                    theme.text_secondary,
                    None,
                )?;
                gy += 18.0;
                self.exe_path_box.draw(
                    canvas,
                    DipRect::new(card.x + pad, gy, rw, 34.0),
                    theme,
                    loc,
                )?;
                gy += 44.0;

                // Launch & Detection collapsible expander
                draw_separator(canvas, card.x + pad, gy, rw, theme)?;
                gy += 8.0;
                let chevron = if self.editor.launch_detection_expanded {
                    "Lucide.ChevronDown"
                } else {
                    "Lucide.ChevronRight"
                };
                ThemedIcon::stroke(chevron).draw(
                    canvas,
                    DipRect::new(card.x + pad, gy + 6.0, 14.0, 14.0),
                    theme.text_muted,
                )?;
                let hdr_fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_SECTION,
                    TextWeight::SemiBold,
                    loc,
                )
                .with_align(TextAlign::Leading, VerticalAlign::Center)
                .with_ellipsis(true);
                canvas.draw_text(
                    ctx.tr(StringKey::Launch_and_Detection_Settings),
                    DipRect::new(card.x + pad + 20.0, gy + 2.0, rw - 20.0, 22.0),
                    &hdr_fmt,
                    theme.text_primary,
                    None,
                )?;
                gy += 30.0;

                if self.editor.launch_detection_expanded {
                    let add_summary = if self.editor.draft.additional_executables.is_empty() {
                        ctx.tr(StringKey::Optional).to_string()
                    } else {
                        self.editor.draft.additional_executables.join("; ")
                    };
                    let add_row = format!(
                        "{}: {add_summary}",
                        ctx.tr(StringKey::Additional_Executables)
                    );
                    canvas.draw_text(
                        &add_row,
                        DipRect::new(card.x + pad, gy, rw, 20.0),
                        &label_fmt,
                        theme.text_secondary,
                        None,
                    )?;
                    gy += 24.0;

                    for (bx, label_key, placeholder_key) in [
                        (
                            &self.launch_target_box,
                            StringKey::Launch_Target,
                            StringKey::Use_Game_Executable,
                        ),
                        (
                            &self.launch_args_box,
                            StringKey::Launch_Arguments,
                            StringKey::Optional,
                        ),
                        (
                            &self.working_dir_box,
                            StringKey::Working_Directory,
                            StringKey::Automatic,
                        ),
                    ] {
                        let half = (rw - 12.0) * 0.4;
                        canvas.draw_text(
                            ctx.tr(label_key),
                            DipRect::new(card.x + pad, gy, half, 32.0),
                            &label_fmt,
                            theme.text_secondary,
                            None,
                        )?;
                        let mut input = bx.clone();
                        input.placeholder = ctx.tr(placeholder_key).to_string();
                        input.draw(
                            canvas,
                            DipRect::new(card.x + pad + half + 12.0, gy, rw - half - 12.0, 32.0),
                            theme,
                            loc,
                        )?;
                        gy += 38.0;
                    }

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
                        DipRect::new(card.x + pad, gy + 4.0, rw, 28.0),
                        theme,
                        loc,
                    )?;
                }
            }
            GameConfigTab::Performance => {
                let rw = card.width - pad * 2.0;
                let mut py = card.y + pad;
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
                en.draw(canvas, DipRect::new(card.x + pad, py, rw, 28.0), theme, loc)?;
                py += 36.0;

                if self.editor.tuning_visible() {
                    draw_separator(canvas, card.x + pad, py - 4.0, rw, theme)?;
                    let mode_dd = SettingDropdownRow {
                        title: ctx.tr(StringKey::Performance_Mode).to_string(),
                        state_text: String::new(),
                        is_overridden: false,
                        items: PowerMode::ALL
                            .iter()
                            .map(|&m| power_mode_label(m, ctx).to_string())
                            .collect(),
                        selected_index: power_mode_to_index(self.editor.draft.power_mode),
                        min_dropdown_width: 180.0,
                        popup_open: false,
                        can_reset: false,
                        state: Default::default(),
                        automation_id: "GameConfiguration.PerformanceModeDropdown".to_string(),
                    };
                    mode_dd.draw(canvas, DipRect::new(card.x + pad, py, rw, 34.0), theme, loc)?;
                    py += 40.0;

                    let boost_sw = SettingSwitchRow {
                        title: ctx.tr(StringKey::Game_Override_CPU_Boost).to_string(),
                        icon_key: Some("Lucide.Rocket"),
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: self.editor.draft.cpu_boost_override.is_some(),
                            on_text: None,
                            off_text: None,
                            state: Default::default(),
                            automation_id: "GameConfiguration.OverrideCpuBoostSwitch".to_string(),
                        },
                    };
                    boost_sw.draw(canvas, DipRect::new(card.x + pad, py, rw, 28.0), theme, loc)?;
                    py += 34.0;

                    let cpu_limits_sw = SettingSwitchRow {
                        title: ctx.tr(StringKey::Game_Override_CPU_Limits).to_string(),
                        icon_key: Some("Lucide.Cpu"),
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: self.editor.draft.cpu_pl1_watts.is_some()
                                || self.editor.draft.cpu_pl2_watts.is_some(),
                            on_text: None,
                            off_text: None,
                            state: Default::default(),
                            automation_id: "GameConfiguration.OverrideCpuLimitsSwitch".to_string(),
                        },
                    };
                    cpu_limits_sw.draw(
                        canvas,
                        DipRect::new(card.x + pad, py, rw, 28.0),
                        theme,
                        loc,
                    )?;
                    py += 32.0;

                    let mut pl1 = self.pl1_row.slider.clone();
                    pl1.title = ctx.tr(StringKey::Sustained_Long_Power_PL1).to_string();
                    pl1.draw(
                        canvas,
                        DipRect::new(card.x + pad, py, rw, 20.0),
                        DipRect::new(card.x + pad, py + 20.0, rw, 28.0),
                        theme,
                        loc,
                    )?;
                    py += 50.0;

                    let mut pl2 = self.pl2_row.slider.clone();
                    pl2.title = ctx.tr(StringKey::Burst_Peak_Power_PL2).to_string();
                    pl2.draw(
                        canvas,
                        DipRect::new(card.x + pad, py, rw, 20.0),
                        DipRect::new(card.x + pad, py + 20.0, rw, 28.0),
                        theme,
                        loc,
                    )?;
                    py += 52.0;

                    let tau_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_CAPTION,
                        TextWeight::Normal,
                        loc,
                    )
                    .with_tabular(true)
                    .with_align(TextAlign::Leading, VerticalAlign::Center);
                    let tau_text = match self.editor.draft.cpu_tau_seconds {
                        Some(s) => format!("{}: {s} s", ctx.tr(StringKey::Turbo_Time_Limit_Tau)),
                        None => format!("{}: —", ctx.tr(StringKey::Turbo_Time_Limit_Tau)),
                    };
                    canvas.draw_text(
                        &tau_text,
                        DipRect::new(card.x + pad, py, rw, 18.0),
                        &tau_fmt,
                        theme.text_secondary,
                        None,
                    )?;
                    py += 22.0;

                    let gpu_sw = SettingSwitchRow {
                        title: ctx.tr(StringKey::Game_Override_GPU_Limit).to_string(),
                        icon_key: Some("Lucide.CircuitBoard"),
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: self.editor.draft.gpu_power_limit_watts.is_some(),
                            on_text: None,
                            off_text: None,
                            state: Default::default(),
                            automation_id: "GameConfiguration.OverrideGpuLimitSwitch".to_string(),
                        },
                    };
                    gpu_sw.draw(canvas, DipRect::new(card.x + pad, py, rw, 28.0), theme, loc)?;
                    py += 34.0;

                    let fan_hdr_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_BODY,
                        TextWeight::Medium,
                        loc,
                    )
                    .with_align(TextAlign::Leading, VerticalAlign::Center);
                    canvas.draw_text(
                        ctx.tr(StringKey::Game_Override_Fan_Control),
                        DipRect::new(card.x + pad, py, rw, 20.0),
                        &fan_hdr_fmt,
                        theme.text_primary,
                        None,
                    )?;
                    py += 24.0;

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
                    fan_tabs.draw(canvas, DipRect::new(card.x + pad, py, rw, 38.0), theme, loc)?;
                }
            }
        }

        canvas.pop_clip();
        viewport.draw_scrollbar(canvas, theme)?;
        let mut remove = Button::subtle_danger(ctx.tr(StringKey::Remove_Game));
        remove.automation_id = "GameConfiguration.RemoveButton".to_string();
        let mut save = Button::primary(ctx.tr(StringKey::Save));
        save.automation_id = "GameConfiguration.SaveButton".to_string();
        save.icon_key = Some("Lucide.Save");
        save.state.disabled = !self.editor.save_enabled();
        let footer = WindowFooterSurface {
            buttons: vec![remove, save],
        };
        footer.draw(canvas, viewport.footer, theme, loc)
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
    fn editor_content_scrolls_clear_of_tabs_and_footer_and_clamps_on_collapse() {
        let ctx = HwViewContext::default();
        let mut view = GameConfigView::new("g", GameConfigView::default_draft("Demo", "demo.exe"));
        assert!(view.display_name_box.placeholder.is_empty());
        assert!(view.install_dir_box.placeholder.is_empty());
        assert!(view.exe_path_box.placeholder.is_empty());
        let collapsed = view.body_height();
        view.editor.launch_detection_expanded = true;
        assert_eq!(view.body_height() - collapsed, 176.0);
        let bounds = DipRect::new(0.0, 0.0, 600.0, 320.0);
        let pt = DipPoint::new(120.0, 140.0);
        assert!(view.handle_mouse_wheel(pt, -20.0, bounds, &ctx));
        let vp = view.viewport(bounds);
        assert_eq!(vp.rect.y, GameConfigView::BODY_TOP);
        assert_eq!(
            vp.rect.bottom() + SpacingTokens::WINDOW_FOOTER_MARGIN.top,
            vp.footer.y
        );
        assert_eq!(
            vp.scroll.content_height - vp.scroll.scroll_y,
            vp.rect.height
        );
        assert!(!view.handle_mouse_wheel(
            DipPoint::new(100.0, vp.footer.center_y()),
            1.0,
            bounds,
            &ctx
        ));
        view.active_tab = GameConfigTab::Performance;
        view.editor.draft.enable_game_profile = false;
        let short = DipRect::new(0.0, 0.0, 600.0, view.measure_height_dip(&ctx));
        let vp = view.viewport(short);
        assert_eq!(vp.scroll.scroll_y, 0.0);
        assert_eq!(vp.rect.height, 28.0 + 2.0 * SpacingTokens::CARD_PADDING);
        assert!(view.drain_actions().is_empty());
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
