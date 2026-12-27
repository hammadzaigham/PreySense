//! `Tuning.Window` — ModeSettingsWindow (width 540, `ShowInTaskbar = true`).
//!
//! Contracts enforced:
//! - Independent 5–250 W PL1/PL2 sliders (5 W drag snap, 1 W keyboard/stepper/entry,
//!   NO `PL2 >= PL1` UI clamp; nullable inheritance displays `—`).
//! - Never clamps measured/factory readouts.
//! - GPU power cap uses 1 W precision stepper/entry.
//! - GPU Mux / DDS selector (`Auto`, `Optimus`, `dGPU`, `iGPU Only`, `dGPU Only`).
//! - PROCHOT CPU Thermal Limit Save is accented/enabled only while edits are pending;
//!   toggling off a saved override immediately emits factory restore and collapses rows.
//! - Top-right `X` close only; persistent 3-action footer (Reset / Apply / Save).

use std::time::Instant;

use preysense_contracts::{GpuModeTile, PowerMode};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, CpuPowerLimitSliderRow, ModeTile, RectangularSwitch, SegmentedTabs,
    SettingDropdownRow, SettingSliderRow, SettingSwitchRow, ThemedIcon, WindowFooterSurface,
    WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};

use crate::automation_ids;
use crate::tuning_view_state::{
    CpuThermalLimitEditor, CpuThermalLimitStatus, USER_PL_MAX_WATTS, USER_PL_MIN_WATTS,
    WindowsPowerModeChoice, format_nullable_watts,
};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, draw_localized_title_bar,
    draw_section_heading, draw_separator, finish_uia_root, power_mode_from_index, power_mode_label,
    power_mode_to_index, push_close_button_uia, push_uia_node, standard_content_rect,
};

/// Canonical discrete Tau duration stops (seconds).
pub const TAU_STOPS_SECONDS: [u32; 12] = [1, 2, 4, 8, 12, 16, 20, 28, 40, 56, 80, 128];

/// View state for `Tuning.Window` (`ModeSettingsWindow`).
#[derive(Debug, Clone)]
pub struct ModeSettingsView {
    pub title_bar: WindowTitleBar,
    pub selected_mode: PowerMode,
    pub hardware_tuning_enabled: bool,
    pub mode_dropdown: SettingDropdownRow,

    // Windows Power Mode
    pub windows_power_mode_supported: bool,
    pub apply_windows_power_mode: bool,
    pub windows_power_mode: WindowsPowerModeChoice,

    // CPU Boost
    pub cpu_boost_supported: bool,
    pub apply_cpu_boost: bool,
    pub cpu_boost_mode: Option<u8>,

    // CPU Power Limits (independent PL1/PL2 5–250 W + Tau)
    pub cpu_limits_supported: bool,
    pub apply_cpu_limits: bool,
    pub pl1_row: CpuPowerLimitSliderRow,
    pub pl2_row: CpuPowerLimitSliderRow,
    pub tau_slider: SettingSliderRow,
    /// Unclamped genuine factory/measured readouts (never clamped to 5..250 W).
    pub factory_pl1_readout_watts: Option<i32>,
    pub factory_pl2_readout_watts: Option<i32>,

    // CPU Frequency & Scheduling
    pub cpu_policy_supported: bool,
    pub apply_cpu_policy: bool,
    pub p_core_max_freq: SettingSliderRow,
    pub e_core_max_freq: SettingSliderRow,
    pub hybrid_cpu: bool,
    pub intel_epo_conflict_warning: Option<String>,

    // GPU Power Limit (1 W precision)
    pub gpu_limits_supported: bool,
    pub apply_gpu_limits: bool,
    pub gpu_power_cap: SettingSliderRow,
    pub gpu_override_warning: Option<String>,

    // GPU Mode / DDS Mux
    pub gpu_mux_supported: bool,
    pub selected_gpu_tile: GpuModeTile,

    // Collapsible Global Tuning Settings
    pub tuning_settings_expanded: bool,
    pub intel_epo_supported: bool,
    pub intel_epo_ownership_enabled: bool,
    pub intel_epo_override_stale: bool,
    pub intel_epo_status_text: String,
    pub thermal_limit_supported: bool,
    pub thermal_limit_editor: CpuThermalLimitEditor,
    pub adapter_power_limit_slider: SettingSliderRow,
    pub adapter_power_limit_status: String,

    pub verification_text: Option<String>,
    scroll_y: f32,
    pending_actions: Vec<HwViewAction>,
}

impl Default for ModeSettingsView {
    fn default() -> Self {
        Self::new()
    }
}

impl ModeSettingsView {
    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::tuning::WINDOW);

        let mut pl1_row = CpuPowerLimitSliderRow::new("PL1", Some(45), true);
        pl1_row.slider.automation_id = "ModePl1Value".to_string();
        let mut pl2_row = CpuPowerLimitSliderRow::new("PL2", Some(90), true);
        pl2_row.slider.automation_id = "ModePl2Value".to_string();

        let mut tau_slider = SettingSliderRow::new("Tau", 0.0, 11.0, 7.0);
        tau_slider.small_change = 1.0;
        tau_slider.large_change = 1.0;
        tau_slider.drag_snap_step = 1.0;
        tau_slider.step_increment = 1.0;
        tau_slider.unit = "s".to_string();
        tau_slider.automation_id = "Tuning.SliderTau".to_string();

        let mut p_core_max_freq = SettingSliderRow::new("", 0.0, 6000.0, 0.0);
        p_core_max_freq.small_change = 50.0;
        p_core_max_freq.large_change = 250.0;
        p_core_max_freq.drag_snap_step = 100.0;
        p_core_max_freq.step_increment = 50.0;
        p_core_max_freq.show_stepper = true;
        p_core_max_freq.unit = "MHz".to_string();
        p_core_max_freq.automation_id = "Tuning.RowPCoreMaxFrequency".to_string();

        let mut e_core_max_freq = SettingSliderRow::new("", 0.0, 5000.0, 0.0);
        e_core_max_freq.small_change = 50.0;
        e_core_max_freq.large_change = 250.0;
        e_core_max_freq.drag_snap_step = 100.0;
        e_core_max_freq.step_increment = 50.0;
        e_core_max_freq.show_stepper = true;
        e_core_max_freq.unit = "MHz".to_string();
        e_core_max_freq.automation_id = "Tuning.RowECoreMaxFrequency".to_string();

        // GPU power cap: 1 W precision per spec.
        let mut gpu_power_cap = SettingSliderRow::new("", 5.0, 175.0, 115.0);
        gpu_power_cap.small_change = 1.0;
        gpu_power_cap.large_change = 5.0;
        gpu_power_cap.drag_snap_step = 1.0;
        gpu_power_cap.step_increment = 1.0;
        gpu_power_cap.show_stepper = true;
        gpu_power_cap.allow_numeric_input = true;
        gpu_power_cap.unit = "W".to_string();
        gpu_power_cap.automation_id = "Tuning.RowGpuPowerCap".to_string();

        let mut adapter_power_limit_slider = SettingSliderRow::new("", 0.0, 4.0, 0.0);
        adapter_power_limit_slider.small_change = 1.0;
        adapter_power_limit_slider.large_change = 1.0;
        adapter_power_limit_slider.drag_snap_step = 1.0;
        adapter_power_limit_slider.step_increment = 1.0;
        adapter_power_limit_slider.automation_id = "Tuning.AdapterPowerLimitSlider".to_string();

        let mode_dropdown = SettingDropdownRow {
            title: String::new(),
            state_text: String::new(),
            is_overridden: false,
            items: Vec::new(),
            selected_index: power_mode_to_index(PowerMode::Balanced),
            min_dropdown_width: 180.0,
            popup_open: false,
            can_reset: false,
            state: Default::default(),
            automation_id: "Tuning.ComboModeSelect".to_string(),
        };

        let mut view = Self {
            title_bar,
            selected_mode: PowerMode::Balanced,
            hardware_tuning_enabled: true,
            mode_dropdown,
            windows_power_mode_supported: true,
            apply_windows_power_mode: false,
            windows_power_mode: WindowsPowerModeChoice::Balanced,
            cpu_boost_supported: true,
            apply_cpu_boost: false,
            cpu_boost_mode: None,
            cpu_limits_supported: true,
            apply_cpu_limits: true,
            pl1_row,
            pl2_row,
            tau_slider,
            factory_pl1_readout_watts: None,
            factory_pl2_readout_watts: None,
            cpu_policy_supported: true,
            apply_cpu_policy: false,
            p_core_max_freq,
            e_core_max_freq,
            hybrid_cpu: true,
            intel_epo_conflict_warning: None,
            gpu_limits_supported: true,
            apply_gpu_limits: false,
            gpu_power_cap,
            gpu_override_warning: None,
            gpu_mux_supported: true,
            selected_gpu_tile: GpuModeTile::Auto,
            tuning_settings_expanded: false,
            intel_epo_supported: false,
            intel_epo_ownership_enabled: false,
            intel_epo_override_stale: false,
            intel_epo_status_text: String::new(),
            thermal_limit_supported: false,
            thermal_limit_editor: CpuThermalLimitEditor::new(CpuThermalLimitStatus {
                can_write: false,
                enabled: false,
                tj_max_celsius: Some(105),
                factory_celsius: Some(100),
                target_celsius: Some(100),
                minimum_celsius: 70,
                requires_reset: false,
            }),
            adapter_power_limit_slider,
            adapter_power_limit_status: String::new(),
            verification_text: None,
            scroll_y: 0.0,
            pending_actions: Vec::new(),
        };
        view.sync_locale(&HwViewContext::default());
        view
    }

    pub fn select_mode_index(&mut self, index: usize) {
        let mode = power_mode_from_index(index);
        self.selected_mode = mode;
        self.mode_dropdown.selected_index = power_mode_to_index(mode);
        self.pending_actions
            .push(HwViewAction::SelectPerformanceMode(mode));
    }

    /// Sets PL1 independently of PL2 (5–250 W user clamp; NEVER clamps PL2 >= PL1).
    pub fn set_pl1_manual(&mut self, watts: Option<u32>) {
        let clamped = watts.map(|w| w.clamp(USER_PL_MIN_WATTS as u32, USER_PL_MAX_WATTS as u32));
        self.pl1_row.set_watts(clamped);
    }

    /// Sets PL2 independently of PL1 (5–250 W user clamp; NEVER clamps PL2 >= PL1).
    pub fn set_pl2_manual(&mut self, watts: Option<u32>) {
        let clamped = watts.map(|w| w.clamp(USER_PL_MIN_WATTS as u32, USER_PL_MAX_WATTS as u32));
        self.pl2_row.set_watts(clamped);
    }

    /// Drags PL1 along `track_rect` (5 W snap) without touching PL2.
    pub fn drag_pl1_to(&mut self, track_rect: DipRect, x: f32, now: Instant) -> u32 {
        let snapped = self.pl1_row.slider.drag_to_x(track_rect, x, now).round() as u32;
        self.pl1_row.watts = Some(snapped);
        snapped
    }

    /// Drags PL2 along `track_rect` (5 W snap) without touching PL1.
    pub fn drag_pl2_to(&mut self, track_rect: DipRect, x: f32, now: Instant) -> u32 {
        let snapped = self.pl2_row.slider.drag_to_x(track_rect, x, now).round() as u32;
        self.pl2_row.watts = Some(snapped);
        snapped
    }

    /// Steps PL1 by ±1 W (keyboard/stepper precision).
    pub fn step_pl1(&mut self, direction: i32, now: Instant) -> Option<u32> {
        let next = self.pl1_row.slider.step_by(direction, now, true)?.round() as u32;
        self.pl1_row.watts = Some(next);
        Some(next)
    }

    /// Steps PL2 by ±1 W (keyboard/stepper precision).
    pub fn step_pl2(&mut self, direction: i32, now: Instant) -> Option<u32> {
        let next = self.pl2_row.slider.step_by(direction, now, true)?.round() as u32;
        self.pl2_row.watts = Some(next);
        Some(next)
    }

    /// Steps GPU power cap by ±1 W.
    pub fn step_gpu_power_cap(&mut self, direction: i32, now: Instant) -> Option<u32> {
        if !self.hardware_tuning_enabled || !self.gpu_limits_supported || !self.apply_gpu_limits {
            return None;
        }
        let next = self.gpu_power_cap.step_by(direction, now, true)?.round() as u32;
        self.pending_actions
            .push(HwViewAction::SetGpuPowerCapWatts(Some(next)));
        Some(next)
    }

    /// Selects one of the 5 canonical GPU mode/DDS mux tiles.
    pub fn select_gpu_tile(&mut self, tile: GpuModeTile) {
        if !self.hardware_tuning_enabled || !self.gpu_mux_supported {
            return;
        }
        self.selected_gpu_tile = tile;
        self.pending_actions
            .push(HwViewAction::SetGpuModeTile(tile));
    }

    /// Formats genuine measured/factory PL readouts without clamping.
    pub fn factory_pl_summary(&self) -> String {
        format!(
            "PL1 {} · PL2 {}",
            format_nullable_watts(self.factory_pl1_readout_watts),
            format_nullable_watts(self.factory_pl2_readout_watts)
        )
    }

    pub fn tau_seconds(&self) -> u32 {
        let idx = (self.tau_slider.draft_value.round() as usize).min(TAU_STOPS_SECONDS.len() - 1);
        TAU_STOPS_SECONDS[idx]
    }

    /// Toggles PROCHOT override; turning off a saved override emits immediate factory restore.
    pub fn set_prochot_enabled(&mut self, checked: bool) {
        if !self.thermal_limit_supported {
            return;
        }
        let restore_now = self.thermal_limit_editor.set_toggle(checked);
        if restore_now {
            self.pending_actions
                .push(HwViewAction::CommitCpuThermalLimit {
                    enabled: false,
                    target_celsius: None,
                    reset: false,
                });
        }
    }

    pub fn set_prochot_draft_celsius(&mut self, celsius: i32) {
        self.thermal_limit_editor.set_target_draft(celsius);
    }

    pub fn click_prochot_save(&mut self) {
        if !self.thermal_limit_supported {
            return;
        }
        let ui = self.thermal_limit_editor.ui_state();
        if ui.save_enabled {
            self.pending_actions
                .push(HwViewAction::CommitCpuThermalLimit {
                    enabled: true,
                    target_celsius: Some(ui.draft_target_c),
                    reset: false,
                });
        }
    }

    pub fn click_prochot_reset(&mut self) {
        if !self.thermal_limit_supported {
            return;
        }
        if self.thermal_limit_editor.ui_state().reset_enabled {
            self.pending_actions
                .push(HwViewAction::CommitCpuThermalLimit {
                    enabled: false,
                    target_celsius: None,
                    reset: true,
                });
        }
    }

    pub fn click_reset(&mut self) {
        if !self.hardware_tuning_enabled {
            return;
        }
        self.pending_actions
            .push(HwViewAction::ResetTuningProfile(self.selected_mode));
    }

    pub fn click_apply(&mut self) {
        if !self.hardware_tuning_enabled {
            return;
        }
        self.pending_actions.push(HwViewAction::ApplyTuningProfile {
            mode: self.selected_mode,
            pl1_watts: self.pl1_row.watts.map(|w| w as i32),
            pl2_watts: self.pl2_row.watts.map(|w| w as i32),
            tau_index: self.tau_slider.draft_value.round() as u8,
            gpu_power_cap_watts: self
                .apply_gpu_limits
                .then_some(self.gpu_power_cap.draft_value.round() as u32),
            gpu_mode_tile: self.selected_gpu_tile,
        });
    }

    pub fn click_save(&mut self) {
        if !self.hardware_tuning_enabled {
            return;
        }
        let win_mode = match self.windows_power_mode {
            WindowsPowerModeChoice::BestPowerEfficiency => 0,
            WindowsPowerModeChoice::Balanced => 1,
            WindowsPowerModeChoice::BestPerformance => 2,
        };
        self.pending_actions.push(HwViewAction::SaveTuningProfile {
            mode: self.selected_mode,
            apply_windows_power_mode: self.apply_windows_power_mode,
            windows_power_mode: win_mode,
            apply_cpu_boost: self.apply_cpu_boost,
            cpu_boost_mode: self.cpu_boost_mode,
            apply_cpu_limits: self.apply_cpu_limits,
            pl1_watts: self.pl1_row.watts.map(|w| w as i32),
            pl2_watts: self.pl2_row.watts.map(|w| w as i32),
            tau_index: self.tau_slider.draft_value.round() as u8,
            apply_cpu_processor_policy: self.apply_cpu_policy,
            p_core_max_mhz: self.p_core_max_freq.draft_value.round() as u32,
            e_core_max_mhz: self.e_core_max_freq.draft_value.round() as u32,
            apply_gpu_limits: self.apply_gpu_limits,
            gpu_power_cap_watts: self
                .apply_gpu_limits
                .then_some(self.gpu_power_cap.draft_value.round() as u32),
            gpu_mode_tile: self.selected_gpu_tile,
        });
    }

    fn footer_surface(&self, ctx: &HwViewContext) -> WindowFooterSurface {
        let mut reset = Button::new(ctx.tr(StringKey::Reset), ButtonVariant::Standard);
        reset.automation_id = "Tuning.BtnReset".to_string();
        reset.state.disabled = !self.hardware_tuning_enabled;

        let mut apply = Button::new(ctx.tr(StringKey::Apply), ButtonVariant::Standard);
        apply.automation_id = "Tuning.BtnApply".to_string();
        apply.state.disabled = !self.hardware_tuning_enabled;

        let mut save = Button::primary(ctx.tr(StringKey::Save));
        save.automation_id = "Tuning.BtnSave".to_string();
        save.state.disabled = !self.hardware_tuning_enabled;

        WindowFooterSurface {
            buttons: vec![reset, apply, save],
        }
    }

    pub fn sync_locale(&mut self, ctx: &HwViewContext) {
        self.mode_dropdown.title = ctx.tr(StringKey::Performance_Mode).to_string();
        self.mode_dropdown.items = PowerMode::ALL
            .iter()
            .map(|&m| power_mode_label(m, ctx).to_string())
            .collect();
        self.pl1_row.slider.title = ctx.tr(StringKey::Sustained_Long_Power_PL1).to_string();
        self.pl2_row.slider.title = ctx.tr(StringKey::Burst_Peak_Power_PL2).to_string();
        self.tau_slider.title = ctx.tr(StringKey::Turbo_Time_Limit_Tau).to_string();
        self.p_core_max_freq.title = ctx.tr(StringKey::PCore_Max_Frequency).to_string();
        self.p_core_max_freq.zero_value_text =
            Some(ctx.tr(StringKey::Frequency_Unlimited).to_string());
        self.e_core_max_freq.title = ctx.tr(StringKey::ECore_Max_Frequency).to_string();
        self.e_core_max_freq.zero_value_text =
            Some(ctx.tr(StringKey::Frequency_Unlimited).to_string());
        self.gpu_power_cap.title = ctx.tr(StringKey::Power_Limit).to_string();
        self.adapter_power_limit_slider.title =
            ctx.tr(StringKey::AC_Adapter_Power_Limit).to_string();
    }

    fn windows_power_mode_card_height(&self) -> f32 {
        if self.windows_power_mode_supported {
            48.0 + if self.apply_windows_power_mode {
                44.0
            } else {
                0.0
            }
        } else {
            0.0
        }
    }

    fn cpu_card_height(&self) -> f32 {
        let mut cpu_h = 24.0;
        if self.cpu_boost_supported {
            cpu_h += 38.0 + if self.apply_cpu_boost { 42.0 } else { 0.0 };
        }
        if self.cpu_limits_supported {
            cpu_h += 38.0 + if self.apply_cpu_limits { 188.0 } else { 0.0 };
        }
        if self.cpu_policy_supported {
            cpu_h += 38.0
                + if self.apply_cpu_policy {
                    if self.hybrid_cpu { 124.0 } else { 64.0 }
                } else {
                    0.0
                };
        }
        cpu_h
    }

    fn gpu_card_height(&self) -> f32 {
        if self.gpu_limits_supported {
            48.0 + if self.apply_gpu_limits { 72.0 } else { 0.0 }
        } else {
            0.0
        }
    }

    fn epo_row_height(&self) -> f32 {
        if self.intel_epo_status_text.is_empty() {
            38.0
        } else {
            52.0
        }
    }

    fn global_tuning_card_height(&self) -> f32 {
        let mut h = 44.0;
        if self.tuning_settings_expanded {
            if self.intel_epo_supported {
                h += self.epo_row_height();
            }
            if self.thermal_limit_supported {
                h += 38.0
                    + if self.thermal_limit_editor.ui_state().details_expanded {
                        68.0
                    } else {
                        0.0
                    };
            }
            h += 60.0;
        }
        h
    }

    fn build_gpu_tiles(&self, ctx: &HwViewContext) -> [ModeTile; 5] {
        let entries = [
            (
                GpuModeTile::Auto,
                ctx.tr(StringKey::Auto),
                "Lucide.Sparkles",
                "Tuning.GpuTile.Auto",
            ),
            (
                GpuModeTile::Optimus,
                ctx.tr(StringKey::Optimus),
                "Lucide.Monitor",
                "Tuning.GpuTile.Optimus",
            ),
            (
                GpuModeTile::Dgpu,
                ctx.tr(StringKey::Advanced_Optimus),
                "Lucide.CircuitBoard",
                "Tuning.GpuTile.Dgpu",
            ),
            (
                GpuModeTile::IgpuOnly,
                ctx.tr(StringKey::iGPU_Only),
                "Lucide.Cpu",
                "Tuning.GpuTile.IgpuOnly",
            ),
            (
                GpuModeTile::DgpuOnly,
                ctx.tr(StringKey::dGPU_Only),
                "Lucide.Zap",
                "Tuning.GpuTile.DgpuOnly",
            ),
        ];
        entries.map(|(tile, label, icon, id)| ModeTile {
            label: label.to_string(),
            icon_key: icon,
            selected: self.selected_gpu_tile == tile,
            state: Default::default(),
            automation_id: id.to_string(),
            tooltip: None,
        })
    }

    const BODY_TOP: f32 = SpacingTokens::TITLE_BAR_HEIGHT + 8.0;

    fn verification(&self) -> Option<(&str, f32)> {
        let msg = self
            .verification_text
            .as_deref()
            .filter(|msg| !msg.is_empty())?;
        let width =
            self.spec().width_dip as f32 - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal();
        let lines = crate::views::common::estimate_wrapped_lines(msg, width, 6.8);
        Some((msg, lines as f32 * 18.0))
    }

    fn body_height(&self) -> f32 {
        let mut h = 54.0 + SpacingTokens::MAIN_SECTION_MARGIN;
        if self.windows_power_mode_supported {
            h += self.windows_power_mode_card_height() + SpacingTokens::MAIN_SECTION_MARGIN;
        }
        h += self.cpu_card_height() + SpacingTokens::MAIN_SECTION_MARGIN;
        if self.gpu_limits_supported {
            h += self.gpu_card_height() + SpacingTokens::MAIN_SECTION_MARGIN;
        }
        if self.gpu_mux_supported {
            h += 108.0 + SpacingTokens::MAIN_SECTION_MARGIN;
        }
        h += self.global_tuning_card_height();
        if let Some((_, height)) = self.verification() {
            h += SpacingTokens::MAIN_SECTION_MARGIN + height;
        }
        h
    }

    fn viewport(&self, bounds: DipRect) -> EditorViewport {
        EditorViewport::new(bounds, Self::BODY_TOP, self.body_height(), self.scroll_y)
    }
}

impl HwViewSurface for ModeSettingsView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::ModeSettings
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Tuning).to_string()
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
        let root_id = 1001;
        let mut children = Vec::new();
        let prochot_ui = self.thermal_limit_editor.ui_state();

        push_uia_node(
            store,
            root_id,
            &mut children,
            1002,
            "Tuning.ComboModeSelect",
            ctx.tr(StringKey::Performance_Mode),
            UiaControlKind::ComboBox,
            origin_px,
            self.hardware_tuning_enabled,
            Some(power_mode_label(self.selected_mode, ctx).to_string()),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1003,
            "EnableWindowsPowerMode",
            ctx.tr(StringKey::Windows_Power_Mode),
            UiaControlKind::CheckBox,
            origin_px,
            self.windows_power_mode_supported,
            None,
            Some(self.apply_windows_power_mode),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1004,
            "EnableCpuBoost",
            ctx.tr(StringKey::CPU_Boost_Tuning),
            UiaControlKind::CheckBox,
            origin_px,
            self.cpu_boost_supported,
            None,
            Some(self.apply_cpu_boost),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1005,
            "EnableCpuPowerLimits",
            ctx.tr(StringKey::CPU_Power_Limits),
            UiaControlKind::CheckBox,
            origin_px,
            self.cpu_limits_supported,
            None,
            Some(self.apply_cpu_limits),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1006,
            "ModePl1Value",
            ctx.tr(StringKey::Sustained_Long_Power_PL1),
            UiaControlKind::Slider,
            origin_px,
            self.apply_cpu_limits,
            Some(self.pl1_row.display_text()),
            None,
            Some(UiaRangeState {
                value: self.pl1_row.slider.draft_value,
                min: USER_PL_MIN_WATTS as f64,
                max: USER_PL_MAX_WATTS as f64,
                small_change: 1.0,
                large_change: 5.0,
            }),
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1007,
            "ModePl2Value",
            ctx.tr(StringKey::Burst_Peak_Power_PL2),
            UiaControlKind::Slider,
            origin_px,
            self.apply_cpu_limits,
            Some(self.pl2_row.display_text()),
            None,
            Some(UiaRangeState {
                value: self.pl2_row.slider.draft_value,
                min: USER_PL_MIN_WATTS as f64,
                max: USER_PL_MAX_WATTS as f64,
                small_change: 1.0,
                large_change: 5.0,
            }),
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1008,
            "Tuning.SliderTau",
            ctx.tr(StringKey::Turbo_Time_Limit_Tau),
            UiaControlKind::Slider,
            origin_px,
            self.apply_cpu_limits,
            Some(format!("{} s", self.tau_seconds())),
            None,
            Some(UiaRangeState {
                value: self.tau_slider.draft_value,
                min: 0.0,
                max: 11.0,
                small_change: 1.0,
                large_change: 1.0,
            }),
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1009,
            "EnableGpuPowerLimits",
            ctx.tr(StringKey::GPU_Power_Limit),
            UiaControlKind::CheckBox,
            origin_px,
            self.gpu_limits_supported,
            None,
            Some(self.apply_gpu_limits),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1010,
            "Tuning.RowGpuPowerCap",
            ctx.tr(StringKey::Power_Limit),
            UiaControlKind::Slider,
            origin_px,
            self.apply_gpu_limits,
            Some(self.gpu_power_cap.format_display_value()),
            None,
            Some(UiaRangeState {
                value: self.gpu_power_cap.draft_value,
                min: self.gpu_power_cap.min,
                max: self.gpu_power_cap.max,
                small_change: 1.0,
                large_change: 5.0,
            }),
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1011,
            "Tuning.ExpanderSettings",
            ctx.tr(StringKey::Tuning_Settings),
            UiaControlKind::Button,
            origin_px,
            true,
            None,
            Some(self.tuning_settings_expanded),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1012,
            "Tuning.CpuThermalLimitToggle",
            ctx.tr(StringKey::CPU_Thermal_Limit),
            UiaControlKind::CheckBox,
            origin_px,
            self.thermal_limit_editor.can_set(),
            None,
            Some(prochot_ui.toggle_checked),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1013,
            "Tuning.SaveCpuThermalLimit",
            ctx.tr(StringKey::CPU_Thermal_Limit_Save),
            UiaControlKind::Button,
            origin_px,
            prochot_ui.save_enabled,
            None,
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1014,
            "Tuning.ResetCpuThermalLimit",
            ctx.tr(StringKey::CPU_Thermal_Limit_Reset),
            UiaControlKind::Button,
            origin_px,
            prochot_ui.reset_enabled,
            None,
            None,
            None,
            None,
        );
        if self.cpu_policy_supported {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1015,
                "Tuning.RowPCoreMaxFrequency",
                ctx.tr(StringKey::PCore_Max_Frequency),
                UiaControlKind::Slider,
                origin_px,
                self.apply_cpu_policy,
                Some(self.p_core_max_freq.format_display_value()),
                None,
                Some(UiaRangeState {
                    value: self.p_core_max_freq.draft_value,
                    min: self.p_core_max_freq.min,
                    max: self.p_core_max_freq.max,
                    small_change: self.p_core_max_freq.small_change,
                    large_change: self.p_core_max_freq.large_change,
                }),
                None,
            );
            if self.hybrid_cpu {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1016,
                    "Tuning.RowECoreMaxFrequency",
                    ctx.tr(StringKey::ECore_Max_Frequency),
                    UiaControlKind::Slider,
                    origin_px,
                    self.apply_cpu_policy,
                    Some(self.e_core_max_freq.format_display_value()),
                    None,
                    Some(UiaRangeState {
                        value: self.e_core_max_freq.draft_value,
                        min: self.e_core_max_freq.min,
                        max: self.e_core_max_freq.max,
                        small_change: self.e_core_max_freq.small_change,
                        large_change: self.e_core_max_freq.large_change,
                    }),
                    None,
                );
            }
        }
        if self.intel_epo_supported && self.tuning_settings_expanded {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1017,
                "Tuning.IntelEpoToggle",
                ctx.tr(StringKey::Intel_EPO_Ownership),
                UiaControlKind::CheckBox,
                origin_px,
                self.hardware_tuning_enabled,
                None,
                Some(self.intel_epo_ownership_enabled),
                None,
                None,
            );
        }
        if self.tuning_settings_expanded {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1018,
                "Tuning.AdapterPowerLimitSlider",
                ctx.tr(StringKey::AC_Adapter_Power_Limit),
                UiaControlKind::Slider,
                origin_px,
                self.hardware_tuning_enabled,
                Some(self.adapter_power_limit_slider.format_display_value()),
                None,
                Some(UiaRangeState {
                    value: self.adapter_power_limit_slider.draft_value,
                    min: self.adapter_power_limit_slider.min,
                    max: self.adapter_power_limit_slider.max,
                    small_change: 1.0,
                    large_change: 1.0,
                }),
                None,
            );
        }
        for (idx, (id, key)) in [
            ("Tuning.BtnReset", StringKey::Reset),
            ("Tuning.BtnApply", StringKey::Apply),
            ("Tuning.BtnSave", StringKey::Save),
        ]
        .into_iter()
        .enumerate()
        {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1020 + idx as u64,
                id,
                ctx.tr(key),
                UiaControlKind::Button,
                origin_px,
                self.hardware_tuning_enabled,
                None,
                None,
                None,
                None,
            );
        }
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::tuning::WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::tuning::WINDOW,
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
            ctx.tr(StringKey::Tuning),
        )?;

        let viewport = self.viewport(bounds);
        canvas.push_clip(viewport.rect);
        let mut y = viewport.rect.y - viewport.scroll.scroll_y;
        let pad = SpacingTokens::CARD_PADDING;

        // Mode selector card
        let mode_card = standard_content_rect(bounds, y, 54.0);
        canvas.fill_rounded_rect(mode_card, RadiiTokens::CARD, theme.card_bg)?;
        let mut mode_dd = self.mode_dropdown.clone();
        mode_dd.title = ctx.tr(StringKey::Performance_Mode).to_string();
        mode_dd.items = PowerMode::ALL
            .iter()
            .map(|&m| power_mode_label(m, ctx).to_string())
            .collect();
        mode_dd.draw(
            canvas,
            mode_card.inset(preysense_ui::dpi::Thickness::uniform(pad)),
            theme,
            loc,
        )?;
        y = mode_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;

        // Windows Power Mode card
        if self.windows_power_mode_supported {
            let wm_card = standard_content_rect(bounds, y, self.windows_power_mode_card_height());
            canvas.fill_rounded_rect(wm_card, RadiiTokens::CARD, theme.card_bg)?;
            let rw = wm_card.width - pad * 2.0;
            let wm_sw = SettingSwitchRow {
                title: ctx.tr(StringKey::Windows_Power_Mode).to_string(),
                icon_key: Some("Lucide.Zap"),
                warning_tooltip: None,
                switch: RectangularSwitch {
                    checked: self.apply_windows_power_mode,
                    on_text: None,
                    off_text: None,
                    state: Default::default(),
                    automation_id: "EnableWindowsPowerMode".to_string(),
                },
            };
            let wsr = DipRect::new(wm_card.x + pad, wm_card.y + pad, rw, 24.0);
            wm_sw.draw(canvas, wsr, theme, loc)?;
            if self.apply_windows_power_mode {
                draw_separator(canvas, wm_card.x + pad, wsr.bottom() + 6.0, rw, theme)?;
                let wm_tabs = SegmentedTabs {
                    labels: vec![
                        ctx.tr(StringKey::Windows_Power_Efficiency).to_string(),
                        ctx.tr(StringKey::Balanced).to_string(),
                        ctx.tr(StringKey::Windows_Power_Performance).to_string(),
                    ],
                    selected_index: match self.windows_power_mode {
                        WindowsPowerModeChoice::BestPowerEfficiency => 0,
                        WindowsPowerModeChoice::Balanced => 1,
                        WindowsPowerModeChoice::BestPerformance => 2,
                    },
                    gap_dip: 0.0,
                    states: vec![Default::default(); 3],
                };
                wm_tabs.draw(
                    canvas,
                    DipRect::new(wm_card.x + pad, wsr.bottom() + 12.0, rw, 38.0),
                    theme,
                    loc,
                )?;
            }
            y = wm_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
        }

        // Unified CPU card (Boost / Power Limits / Frequency & Scheduling)
        let cpu_card = standard_content_rect(bounds, y, self.cpu_card_height());
        canvas.fill_rounded_rect(cpu_card, RadiiTokens::CARD, theme.card_bg)?;
        let cpu_rw = cpu_card.width - pad * 2.0;
        let mut cy = cpu_card.y + pad;
        let mut drew_cpu_section = false;

        if self.cpu_boost_supported {
            let boost_sw = SettingSwitchRow {
                title: ctx.tr(StringKey::CPU_Boost_Tuning).to_string(),
                icon_key: Some("Lucide.Rocket"),
                warning_tooltip: None,
                switch: RectangularSwitch {
                    checked: self.apply_cpu_boost,
                    on_text: None,
                    off_text: None,
                    state: Default::default(),
                    automation_id: "EnableCpuBoost".to_string(),
                },
            };
            boost_sw.draw(
                canvas,
                DipRect::new(cpu_card.x + pad, cy, cpu_rw, 24.0),
                theme,
                loc,
            )?;
            cy += 38.0;
            if self.apply_cpu_boost {
                let boost_dd = SettingDropdownRow {
                    title: ctx.tr(StringKey::CPU_Boost).to_string(),
                    state_text: String::new(),
                    is_overridden: false,
                    items: vec![
                        ctx.tr(StringKey::Disabled).to_string(),
                        ctx.tr(StringKey::Enabled).to_string(),
                        ctx.tr(StringKey::Aggressive).to_string(),
                    ],
                    selected_index: self.cpu_boost_mode.unwrap_or(1).min(2) as usize,
                    min_dropdown_width: 160.0,
                    popup_open: false,
                    can_reset: false,
                    state: Default::default(),
                    automation_id: "Tuning.ComboCpuBoost".to_string(),
                };
                boost_dd.draw(
                    canvas,
                    DipRect::new(cpu_card.x + pad, cy, cpu_rw, 34.0),
                    theme,
                    loc,
                )?;
                cy += 42.0;
            }
            drew_cpu_section = true;
        }

        if self.cpu_limits_supported {
            if drew_cpu_section {
                draw_separator(canvas, cpu_card.x + pad, cy - 6.0, cpu_rw, theme)?;
            }
            let cpu_sw = SettingSwitchRow {
                title: ctx.tr(StringKey::CPU_Power_Limits).to_string(),
                icon_key: Some("Lucide.Cpu"),
                warning_tooltip: self.intel_epo_conflict_warning.clone(),
                switch: RectangularSwitch {
                    checked: self.apply_cpu_limits,
                    on_text: None,
                    off_text: None,
                    state: Default::default(),
                    automation_id: "EnableCpuPowerLimits".to_string(),
                },
            };
            cpu_sw.draw(
                canvas,
                DipRect::new(cpu_card.x + pad, cy, cpu_rw, 24.0),
                theme,
                loc,
            )?;
            cy += 38.0;
            if self.apply_cpu_limits {
                draw_separator(canvas, cpu_card.x + pad, cy - 6.0, cpu_rw, theme)?;
                let mut pl1 = self.pl1_row.slider.clone();
                pl1.title = ctx.tr(StringKey::Sustained_Long_Power_PL1).to_string();
                pl1.draw(
                    canvas,
                    DipRect::new(cpu_card.x + pad, cy, cpu_rw, 22.0),
                    DipRect::new(cpu_card.x + pad, cy + 22.0, cpu_rw, 30.0),
                    theme,
                    loc,
                )?;
                cy += 56.0;
                let mut pl2 = self.pl2_row.slider.clone();
                pl2.title = ctx.tr(StringKey::Burst_Peak_Power_PL2).to_string();
                pl2.draw(
                    canvas,
                    DipRect::new(cpu_card.x + pad, cy, cpu_rw, 22.0),
                    DipRect::new(cpu_card.x + pad, cy + 22.0, cpu_rw, 30.0),
                    theme,
                    loc,
                )?;
                cy += 56.0;
                let mut tau = self.tau_slider.clone();
                tau.title = ctx.tr(StringKey::Turbo_Time_Limit_Tau).to_string();
                tau.draw(
                    canvas,
                    DipRect::new(cpu_card.x + pad, cy, cpu_rw, 22.0),
                    DipRect::new(cpu_card.x + pad, cy + 22.0, cpu_rw, 30.0),
                    theme,
                    loc,
                )?;
                cy += 76.0;
            }
            drew_cpu_section = true;
        }

        if self.cpu_policy_supported {
            if drew_cpu_section {
                draw_separator(canvas, cpu_card.x + pad, cy - 6.0, cpu_rw, theme)?;
            }
            let freq_sw = SettingSwitchRow {
                title: ctx.tr(StringKey::CPU_Frequency_And_Scheduling).to_string(),
                icon_key: Some("Lucide.Activity"),
                warning_tooltip: None,
                switch: RectangularSwitch {
                    checked: self.apply_cpu_policy,
                    on_text: None,
                    off_text: None,
                    state: Default::default(),
                    automation_id: "EnableCpuFrequency".to_string(),
                },
            };
            freq_sw.draw(
                canvas,
                DipRect::new(cpu_card.x + pad, cy, cpu_rw, 24.0),
                theme,
                loc,
            )?;
            cy += 38.0;
            if self.apply_cpu_policy {
                let mut p_core = self.p_core_max_freq.clone();
                p_core.title = ctx.tr(StringKey::PCore_Max_Frequency).to_string();
                p_core.zero_value_text = Some(ctx.tr(StringKey::Frequency_Unlimited).to_string());
                p_core.draw(
                    canvas,
                    DipRect::new(cpu_card.x + pad, cy, cpu_rw, 22.0),
                    DipRect::new(cpu_card.x + pad, cy + 22.0, cpu_rw, 30.0),
                    theme,
                    loc,
                )?;
                cy += 58.0;
                if self.hybrid_cpu {
                    let mut e_core = self.e_core_max_freq.clone();
                    e_core.title = ctx.tr(StringKey::ECore_Max_Frequency).to_string();
                    e_core.zero_value_text =
                        Some(ctx.tr(StringKey::Frequency_Unlimited).to_string());
                    e_core.draw(
                        canvas,
                        DipRect::new(cpu_card.x + pad, cy, cpu_rw, 22.0),
                        DipRect::new(cpu_card.x + pad, cy + 22.0, cpu_rw, 30.0),
                        theme,
                        loc,
                    )?;
                }
            }
        }
        y = cpu_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;

        // GPU Power Limit card
        if self.gpu_limits_supported {
            let gpu_card = standard_content_rect(bounds, y, self.gpu_card_height());
            canvas.fill_rounded_rect(gpu_card, RadiiTokens::CARD, theme.card_bg)?;
            let gpu_sw = SettingSwitchRow {
                title: ctx.tr(StringKey::GPU_Power_Limit).to_string(),
                icon_key: Some("Lucide.CircuitBoard"),
                warning_tooltip: self.gpu_override_warning.clone(),
                switch: RectangularSwitch {
                    checked: self.apply_gpu_limits,
                    on_text: None,
                    off_text: None,
                    state: Default::default(),
                    automation_id: "EnableGpuPowerLimits".to_string(),
                },
            };
            let gsr = DipRect::new(
                gpu_card.x + pad,
                gpu_card.y + pad,
                gpu_card.width - pad * 2.0,
                24.0,
            );
            gpu_sw.draw(canvas, gsr, theme, loc)?;
            if self.apply_gpu_limits {
                let rw = gpu_card.width - pad * 2.0;
                let mut gpu_cap = self.gpu_power_cap.clone();
                gpu_cap.title = ctx.tr(StringKey::Power_Limit).to_string();
                gpu_cap.draw(
                    canvas,
                    DipRect::new(gpu_card.x + pad, gsr.bottom() + 10.0, rw, 22.0),
                    DipRect::new(gpu_card.x + pad, gsr.bottom() + 32.0, rw, 30.0),
                    theme,
                    loc,
                )?;
            }
            y = gpu_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
        }

        // GPU Mux / DDS selector card
        if self.gpu_mux_supported {
            let mux_card = standard_content_rect(bounds, y, 108.0);
            canvas.fill_rounded_rect(mux_card, RadiiTokens::CARD, theme.card_bg)?;
            draw_section_heading(
                canvas,
                DipRect::new(
                    mux_card.x + pad,
                    mux_card.y + 8.0,
                    mux_card.width - pad * 2.0,
                    20.0,
                ),
                ctx.tr(StringKey::GPU_Mode),
                theme,
                loc,
            )?;
            let tiles = self.build_gpu_tiles(ctx);
            let gap = 6.0_f32;
            let tw = ((mux_card.width - pad * 2.0 - gap * 4.0) / 5.0).max(0.0);
            for (i, tile) in tiles.iter().enumerate() {
                let tr = DipRect::new(
                    mux_card.x + pad + i as f32 * (tw + gap),
                    mux_card.y + 32.0,
                    tw,
                    SpacingTokens::MODE_TILE_HEIGHT,
                );
                tile.draw(canvas, tr, theme, loc)?;
            }
            y = mux_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
        }

        // Collapsible Global Tuning Settings expander
        let global_card = standard_content_rect(bounds, y, self.global_tuning_card_height());
        canvas.fill_rounded_rect(global_card, RadiiTokens::CARD, theme.card_bg)?;
        let grw = global_card.width - pad * 2.0;
        let chevron = if self.tuning_settings_expanded {
            "Lucide.ChevronDown"
        } else {
            "Lucide.ChevronRight"
        };
        ThemedIcon::stroke(chevron).draw(
            canvas,
            DipRect::new(global_card.x + pad, global_card.y + 15.0, 14.0, 14.0),
            theme.text_muted,
        )?;
        draw_section_heading(
            canvas,
            DipRect::new(
                global_card.x + pad + 20.0,
                global_card.y + 10.0,
                grw - 20.0,
                24.0,
            ),
            ctx.tr(StringKey::Tuning_Settings),
            theme,
            loc,
        )?;
        if self.tuning_settings_expanded {
            let mut gy = global_card.y + 44.0;
            if self.intel_epo_supported {
                draw_separator(canvas, global_card.x + pad, gy, grw, theme)?;
                gy += 6.0;
                let epo_sw = SettingSwitchRow {
                    title: ctx.tr(StringKey::Intel_EPO_Ownership).to_string(),
                    icon_key: Some("Lucide.ShieldCheck"),
                    warning_tooltip: self.intel_epo_override_stale.then(|| {
                        ctx.tr(StringKey::Intel_EPO_Override_Stale_Warning)
                            .to_string()
                    }),
                    switch: RectangularSwitch {
                        checked: self.intel_epo_ownership_enabled,
                        on_text: None,
                        off_text: None,
                        state: preysense_ui::controls::InteractionState {
                            disabled: !self.hardware_tuning_enabled,
                            ..Default::default()
                        },
                        automation_id: "Tuning.IntelEpoToggle".to_string(),
                    },
                };
                epo_sw.draw(
                    canvas,
                    DipRect::new(global_card.x + pad, gy, grw, 26.0),
                    theme,
                    loc,
                )?;
                if !self.intel_epo_status_text.is_empty() {
                    let cap_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_CAPTION,
                        TextWeight::Normal,
                        loc,
                    )
                    .with_align(TextAlign::Leading, VerticalAlign::Center)
                    .with_ellipsis(true);
                    canvas.draw_text(
                        &self.intel_epo_status_text,
                        DipRect::new(global_card.x + pad, gy + 26.0, grw, 16.0),
                        &cap_fmt,
                        theme.text_secondary,
                        None,
                    )?;
                }
                gy += self.epo_row_height() - 6.0;
            }
            if self.thermal_limit_supported {
                draw_separator(canvas, global_card.x + pad, gy, grw, theme)?;
                gy += 6.0;
                let prochot_ui = self.thermal_limit_editor.ui_state();
                let prochot_sw = SettingSwitchRow {
                    title: ctx.tr(StringKey::CPU_Thermal_Limit).to_string(),
                    icon_key: Some("Lucide.Thermometer"),
                    warning_tooltip: None,
                    switch: RectangularSwitch {
                        checked: prochot_ui.toggle_checked,
                        on_text: None,
                        off_text: None,
                        state: preysense_ui::controls::InteractionState {
                            disabled: !self.thermal_limit_editor.can_set(),
                            ..Default::default()
                        },
                        automation_id: "Tuning.CpuThermalLimitToggle".to_string(),
                    },
                };
                prochot_sw.draw(
                    canvas,
                    DipRect::new(global_card.x + pad, gy, grw, 26.0),
                    theme,
                    loc,
                )?;
                gy += 32.0;
                if prochot_ui.details_expanded {
                    let left_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_CAPTION,
                        TextWeight::Normal,
                        loc,
                    )
                    .with_align(TextAlign::Leading, VerticalAlign::Center)
                    .with_ellipsis(true);
                    let right_fmt = TextFormatKey::new(
                        TypographyTokens::FONT_FAMILY,
                        TypographyTokens::FONT_SIZE_CONTROL,
                        TextWeight::SemiBold,
                        loc,
                    )
                    .with_tabular(true)
                    .with_align(TextAlign::Trailing, VerticalAlign::Center);
                    let info = format!(
                        "{} · {}",
                        preysense_i18n::format_key(
                            ctx.locale,
                            StringKey::CPU_Thermal_Limit_Prochot_0,
                            &[preysense_i18n::EM_DASH],
                        ),
                        preysense_i18n::format_key(
                            ctx.locale,
                            StringKey::CPU_Thermal_Limit_Tj_Max_0,
                            &[preysense_i18n::EM_DASH],
                        ),
                    );
                    canvas.draw_text(
                        &info,
                        DipRect::new(global_card.x + pad, gy, (grw - 64.0).max(0.0), 20.0),
                        &left_fmt,
                        theme.text_secondary,
                        None,
                    )?;
                    canvas.draw_text(
                        &format!("{} °C", prochot_ui.draft_target_c),
                        DipRect::new(global_card.x + pad + grw - 64.0, gy, 64.0, 20.0),
                        &right_fmt,
                        theme.text_primary,
                        None,
                    )?;
                    gy += 24.0;
                    let slider_w = (grw - 72.0).max(40.0);
                    let mut p_slider =
                        SettingSliderRow::new("", 70.0, 105.0, prochot_ui.draft_target_c as f64);
                    p_slider.unit = "°C".to_string();
                    p_slider.state.disabled = !self.thermal_limit_editor.can_set();
                    p_slider.draw(
                        canvas,
                        DipRect::new(global_card.x + pad, gy, 0.0, 0.0),
                        DipRect::new(global_card.x + pad, gy + 2.0, slider_w, 30.0),
                        theme,
                        loc,
                    )?;
                    let mut reset_btn = Button::new("", ButtonVariant::IconOnly);
                    reset_btn.icon_key = Some("Lucide.RotateCcw");
                    reset_btn.tooltip =
                        Some(ctx.tr(StringKey::CPU_Thermal_Limit_Reset).to_string());
                    reset_btn.state.disabled = !prochot_ui.reset_enabled;
                    reset_btn.draw(
                        canvas,
                        DipRect::new(global_card.x + pad + slider_w + 8.0, gy + 3.0, 28.0, 28.0),
                        theme,
                        loc,
                    )?;
                    let mut save_btn = Button::new(
                        "",
                        if prochot_ui.save_enabled {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::IconOnly
                        },
                    );
                    save_btn.icon_key = Some("Lucide.Save");
                    save_btn.tooltip = Some(ctx.tr(StringKey::CPU_Thermal_Limit_Save).to_string());
                    save_btn.state.disabled = !prochot_ui.save_enabled;
                    save_btn.draw(
                        canvas,
                        DipRect::new(global_card.x + pad + slider_w + 42.0, gy + 3.0, 28.0, 28.0),
                        theme,
                        loc,
                    )?;
                    gy += 44.0;
                }
            }
            draw_separator(canvas, global_card.x + pad, gy, grw, theme)?;
            gy += 4.0;
            let mut adapter_slider = self.adapter_power_limit_slider.clone();
            adapter_slider.title = ctx.tr(StringKey::AC_Adapter_Power_Limit).to_string();
            adapter_slider.state.disabled = !self.hardware_tuning_enabled;
            adapter_slider.draw(
                canvas,
                DipRect::new(global_card.x + pad, gy, grw, 22.0),
                DipRect::new(global_card.x + pad, gy + 22.0, grw, 30.0),
                theme,
                loc,
            )?;
        }
        y = global_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;

        // Footer verification text
        if let Some((msg, height)) = self.verification() {
            let fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::Normal,
                loc,
            )
            .with_wrap(true)
            .with_align(TextAlign::Center, VerticalAlign::Center);
            canvas.draw_text(
                msg,
                standard_content_rect(bounds, y, height),
                &fmt,
                theme.text_secondary,
                None,
            )?;
        }

        // Pinned 3-action footer (Reset / Apply / Save)
        canvas.pop_clip();
        viewport.draw_scrollbar(canvas, theme)?;
        self.footer_surface(ctx)
            .draw(canvas, viewport.footer, theme, loc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_i18n::Locale;

    #[test]
    fn pl1_and_pl2_are_independent_with_5w_drag_snap_and_1w_step() {
        let mut view = ModeSettingsView::new();
        let now = Instant::now();
        let track = DipRect::new(0.0, 0.0, 500.0, 30.0);

        // PL1 = 120 W and PL2 = 60 W MUST be allowed (no PL2 >= PL1 UI clamp).
        view.set_pl1_manual(Some(120));
        view.set_pl2_manual(Some(60));
        assert_eq!(view.pl1_row.watts, Some(120));
        assert_eq!(view.pl2_row.watts, Some(60));

        // 1 W keyboard step precision.
        assert_eq!(view.step_pl1(1, now), Some(121));
        assert_eq!(view.step_pl2(-1, now), Some(59));

        // 5 W drag snapping.
        let dragged = view.drag_pl1_to(track, track.x + 15.0 + 470.0 * 0.25, now);
        assert_eq!(dragged % 5, 0);

        // Factory/measured readouts are NEVER clamped.
        view.factory_pl1_readout_watts = Some(300);
        view.factory_pl2_readout_watts = Some(0);
        assert_eq!(view.factory_pl_summary(), "PL1 300 W · PL2 0 W");
    }

    #[test]
    fn gpu_power_cap_uses_1w_precision_and_prochot_toggle_restores_factory() {
        let mut view = ModeSettingsView::new();
        let now = Instant::now();
        view.apply_gpu_limits = true;
        assert_eq!(view.gpu_power_cap.step_increment, 1.0);
        assert_eq!(view.step_gpu_power_cap(1, now), Some(116));
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::SetGpuPowerCapWatts(Some(116))]
        );

        // Disabled hardware tuning / unsupported GPU mux / unsupported PROCHOT emit nothing.
        view.hardware_tuning_enabled = false;
        assert_eq!(view.step_gpu_power_cap(1, now), None);
        view.select_gpu_tile(GpuModeTile::DgpuOnly);
        view.click_reset();
        view.click_apply();
        view.click_save();
        assert!(view.drain_actions().is_empty());
        view.hardware_tuning_enabled = true;
        view.gpu_mux_supported = false;
        view.select_gpu_tile(GpuModeTile::IgpuOnly);
        assert!(view.drain_actions().is_empty());
        view.gpu_mux_supported = true;

        view.thermal_limit_supported = true;
        view.thermal_limit_editor = CpuThermalLimitEditor::new(CpuThermalLimitStatus {
            can_write: true,
            enabled: true,
            tj_max_celsius: Some(105),
            factory_celsius: Some(100),
            target_celsius: Some(92),
            minimum_celsius: 70,
            requires_reset: false,
        });
        assert!(!view.thermal_limit_editor.ui_state().save_enabled);
        view.set_prochot_draft_celsius(88);
        assert!(view.thermal_limit_editor.ui_state().save_enabled);
        view.click_prochot_save();
        assert!(view.drain_actions().iter().any(|a| matches!(
            a,
            HwViewAction::CommitCpuThermalLimit {
                enabled: true,
                target_celsius: Some(88),
                reset: false
            }
        )));

        view.set_prochot_enabled(false);
        assert!(view.drain_actions().iter().any(|a| matches!(
            a,
            HwViewAction::CommitCpuThermalLimit {
                enabled: false,
                target_celsius: None,
                reset: false
            }
        )));
    }

    #[test]
    fn tuning_notice_has_its_own_space_above_the_fixed_footer() {
        let mut view = ModeSettingsView::new();
        view.tuning_settings_expanded = true;
        view.intel_epo_supported = true;
        let base = view.body_height();
        view.intel_epo_status_text = "Active".to_string();
        assert_eq!(view.body_height(), base + 14.0);
        let notice = preysense_i18n::format_key(
            Locale::EnUs,
            StringKey::AdapterPreset_ConfirmRatedAdapter,
            &["230"],
        );
        view.verification_text = Some(notice.clone());
        let (msg, height) = view.verification().unwrap();
        assert_eq!(msg, notice);
        assert!(height >= 36.0);
        assert_eq!(
            view.body_height(),
            base + 14.0 + SpacingTokens::MAIN_SECTION_MARGIN + height
        );
        let bounds = DipRect::new(0.0, 0.0, 540.0, 320.0);
        assert!(view.handle_mouse_wheel(
            DipPoint::new(60.0, 90.0),
            -100.0,
            bounds,
            &HwViewContext::default()
        ));
        let vp = view.viewport(bounds);
        assert_eq!(
            vp.rect.y + view.body_height() - vp.scroll.scroll_y,
            vp.rect.bottom()
        );
        assert!(vp.rect.bottom() < vp.footer.y);
        assert!(view.drain_actions().is_empty());
    }

    #[test]
    fn spec_uia_and_all_7_locales_match_contract() {
        let view = ModeSettingsView::new();
        assert_eq!(view.spec().width_dip, 540);
        assert!(view.spec().show_in_taskbar);
        assert_eq!(view.spec().automation_id, automation_ids::tuning::WINDOW);

        for loc in Locale::ALL {
            let ctx = HwViewContext {
                locale: loc,
                ..Default::default()
            };
            assert!(!view.title(&ctx).is_empty());
            let tiles = view.build_gpu_tiles(&ctx);
            assert_eq!(tiles[2].automation_id, "Tuning.GpuTile.Dgpu");
            assert_eq!(tiles[2].label, ctx.tr(StringKey::Advanced_Optimus));
            let mut store = UiaTreeStore::new(Default::default(), 1);
            view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 540, 600));
            assert_eq!(
                store.get(1001).map(|n| n.automation_id.as_str()),
                Some("Tuning.Window")
            );
            assert_eq!(
                store.get(1006).map(|n| n.automation_id.as_str()),
                Some("ModePl1Value")
            );
            assert_eq!(
                store.get(1007).map(|n| n.automation_id.as_str()),
                Some("ModePl2Value")
            );
        }
    }
}
