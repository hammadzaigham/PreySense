//! `Tuning.Window` — ModeSettingsWindow (width 540, `ShowInTaskbar = true`).
//!
//! Contracts enforced:
//! - Independent 5–250 W PL1/PL2 sliders (5 W drag snap, 1 W keyboard/stepper/entry,
//!   NO `PL2 >= PL1` UI clamp; nullable inheritance displays `—`).
//! - Never clamps measured/factory readouts.
//! - GPU power cap uses 1 W precision stepper/entry.
//! - PROCHOT CPU Thermal Limit Save is accented/enabled only while edits are pending;
//!   toggling off a saved override immediately emits factory restore and collapses rows.
//! - Top-right `X` close only; persistent 3-action footer (Reset / Apply / Save).

use std::time::Instant;

use super::tuning_settings::{ADAPTER_WATTS, cancel_slider, draw_index_slider, finish_slider};
use preysense_contracts::{GpuModeTile, PowerMode};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, CpuPowerLimitSliderRow, RectangularSwitch, SegmentedTabs,
    SettingDropdownRow, SettingSliderRow, SettingSwitchRow, ThemedIcon, WindowFooterSurface,
    WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};
use preysense_ui::window::MouseButton;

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

// Geometry shared by Tuning, Fans and their settings dialogs. These rows use
// the standard unlabeled switch, dropdown and gapless segmented controls.
pub(super) fn switch_rect(row: DipRect) -> DipRect {
    DipRect::new(
        row.right() - SpacingTokens::SWITCH_WIDTH,
        row.center_y() - SpacingTokens::SWITCH_HEIGHT * 0.5,
        SpacingTokens::SWITCH_WIDTH,
        SpacingTokens::SWITCH_HEIGHT,
    )
}

pub(super) fn combo_rect(row: DipRect, min_width: f32) -> DipRect {
    let width = min_width.max(110.0).min((row.width * 0.55).max(110.0));
    DipRect::new(
        row.right() - width,
        row.center_y() - SpacingTokens::DROPDOWN_HEIGHT * 0.5,
        width,
        SpacingTokens::DROPDOWN_HEIGHT,
    )
}

pub(super) fn segment_at(row: DipRect, count: usize, pt: DipPoint) -> Option<usize> {
    let rect = DipRect::new(
        row.x,
        row.y,
        row.width,
        SpacingTokens::COMPACT_SELECTION_HEIGHT,
    );
    rect.contains(pt)
        .then(|| (((pt.x - rect.x) / rect.width * count as f32) as usize).min(count - 1))
}

pub(super) struct DropdownPopup {
    rect: DipRect,
    count: usize,
}

impl DropdownPopup {
    pub(super) fn new(anchor: DipRect, clip: DipRect, count: usize) -> Self {
        let height = (SpacingTokens::DROPDOWN_HEIGHT * count as f32).min(clip.height);
        let below = anchor.bottom() + 4.0;
        let above = anchor.y - height - 4.0;
        let y = if below + height > clip.bottom() && above >= clip.y {
            above
        } else {
            below.min(clip.bottom() - height).max(clip.y)
        };
        Self {
            rect: DipRect::new(anchor.x, y, anchor.width, height),
            count,
        }
    }
    fn item(&self, index: usize) -> DipRect {
        let height = self.rect.height / self.count as f32;
        DipRect::new(
            self.rect.x,
            self.rect.y + index as f32 * height,
            self.rect.width,
            height,
        )
    }
    pub(super) fn hit(&self, pt: DipPoint) -> Option<usize> {
        (0..self.count).find(|&i| self.item(i).contains(pt))
    }
    pub(super) fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        ctx: &HwViewContext,
        dropdown: &SettingDropdownRow,
        hover: Option<usize>,
    ) -> Result<(), RenderError> {
        let theme = &ctx.theme;
        let fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CONTROL,
            TextWeight::Normal,
            ctx.locale_code(),
        )
        .with_align(TextAlign::Leading, VerticalAlign::Center)
        .with_ellipsis(true);
        canvas.fill_rounded_rect(self.rect, RadiiTokens::CONTROL, theme.elevated_card_bg)?;
        for (i, label) in dropdown.items.iter().enumerate() {
            let item = self.item(i);
            if Some(i) == hover || i == dropdown.selected_index {
                canvas.fill_rounded_rect(
                    item,
                    RadiiTokens::CONTROL,
                    if Some(i) == hover {
                        theme.button_hover
                    } else {
                        theme.button_main
                    },
                )?;
            }
            canvas.draw_text(
                label,
                DipRect::new(
                    item.x + 10.0,
                    item.y,
                    (item.width - 20.0).max(0.0),
                    item.height,
                ),
                &fmt,
                if i == dropdown.selected_index {
                    theme.accent
                } else {
                    theme.text_primary
                },
                None,
            )?;
        }
        Ok(())
    }
}

pub(super) fn slider_header(track: DipRect) -> DipRect {
    DipRect::new(track.x, track.y - 22.0, track.width, 22.0)
}

pub(super) fn card_row(card: DipRect, offset: f32, height: f32) -> DipRect {
    let pad = SpacingTokens::CARD_PADDING;
    DipRect::new(
        card.x + pad,
        card.y + offset,
        (card.width - 2.0 * pad).max(0.0),
        height,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TuningHit {
    Mode,
    Windows,
    WindowsChoice(usize),
    Boost,
    BoostMode,
    Limits,
    Policy,
    Gpu,
    Settings,
    Epo,
    Thermal,
    ThermalReset,
    ThermalSave,
    Slider(TuningSlider),
    Item(usize),
    Footer(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TuningSlider {
    Pl1,
    Pl2,
    Tau,
    PCore,
    ECore,
    Gpu,
    Thermal,
    Adapter,
}

struct TuningLayout {
    viewport: EditorViewport,
    mode_card: DipRect,
    mode: DipRect,
    windows_card: DipRect,
    windows: DipRect,
    windows_choices: DipRect,
    cpu: DipRect,
    boost: DipRect,
    boost_mode: DipRect,
    limits: DipRect,
    policy: DipRect,
    gpu_card: DipRect,
    gpu: DipRect,
    settings: DipRect,
    heading: DipRect,
    epo: DipRect,
    thermal: DipRect,
    thermal_reset: DipRect,
    thermal_save: DipRect,
    tracks: [(TuningSlider, DipRect); 8],
}

impl TuningLayout {
    fn track(&self, slider: TuningSlider) -> DipRect {
        self.tracks
            .iter()
            .find(|(id, _)| *id == slider)
            .expect("every tuning slider has a layout slot")
            .1
    }
}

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
    boost_open: bool,
    pressed: Option<TuningHit>,
    hover: Option<TuningHit>,
    focus: Option<TuningSlider>,
    original_watts: Option<u32>,
    thermal_slider: SettingSliderRow,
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
            boost_open: false,
            pressed: None,
            hover: None,
            focus: None,
            original_watts: None,
            thermal_slider: {
                let mut slider = SettingSliderRow::new("", 70.0, 105.0, 100.0);
                slider.drag_snap_step = 1.0;
                slider
            },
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
        self.apply_profile(
            (self.gpu_limits_supported && self.apply_gpu_limits)
                .then_some(self.gpu_power_cap.draft_value.round() as u32),
        );
    }

    fn apply_profile(&mut self, gpu_power_cap_watts: Option<u32>) {
        let limits = self.cpu_limits_supported && self.apply_cpu_limits;
        self.pending_actions.push(HwViewAction::ApplyTuningProfile {
            mode: self.selected_mode,
            pl1_watts: self.pl1_row.watts.filter(|_| limits).map(|w| w as i32),
            pl2_watts: self.pl2_row.watts.filter(|_| limits).map(|w| w as i32),
            tau_index: self.tau_slider.draft_value.round() as u8,
            gpu_power_cap_watts,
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

        let mut buttons = vec![reset, apply, save];
        for (i, button) in buttons.iter_mut().enumerate() {
            button.state.disabled |= !ctx.can_write_hardware;
            button.state.hovered = self.hover == Some(TuningHit::Footer(i));
            button.state.pressed = self.pressed == Some(TuningHit::Footer(i));
        }
        WindowFooterSurface { buttons }
    }

    pub fn sync_locale(&mut self, ctx: &HwViewContext) {
        self.mode_dropdown.selected_index = power_mode_to_index(self.selected_mode);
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

    const BOOST_WIDTH: f32 = 160.0;

    fn layout(&self, bounds: DipRect) -> TuningLayout {
        use TuningSlider::*;
        let viewport = self.viewport(bounds);
        let mut y = viewport.rect.y - viewport.scroll.scroll_y;
        let mut card = |height: f32| {
            let rect = standard_content_rect(bounds, y, height);
            if height > 0.0 {
                y = rect.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;
            }
            rect
        };
        let pad = SpacingTokens::CARD_PADDING;
        let mode_card = card(54.0);
        let mode = mode_card.inset(preysense_ui::dpi::Thickness::uniform(pad));
        let windows_card = card(self.windows_power_mode_card_height());
        let windows = card_row(windows_card, pad, 24.0);
        let windows_choices = card_row(windows_card, pad + 36.0, 38.0);
        let cpu = card(self.cpu_card_height());
        let boost = card_row(cpu, pad, 24.0);
        let boost_mode = card_row(cpu, pad + 38.0, 34.0);
        let limits_y = pad
            + if self.cpu_boost_supported {
                38.0 + if self.apply_cpu_boost { 42.0 } else { 0.0 }
            } else {
                0.0
            };
        let limits = card_row(cpu, limits_y, 24.0);
        let cpu_limits = self.cpu_limits_supported && self.apply_cpu_limits;
        let policy_y = limits_y
            + if self.cpu_limits_supported {
                38.0 + if cpu_limits { 188.0 } else { 0.0 }
            } else {
                0.0
            };
        let policy = card_row(cpu, policy_y, 24.0);
        let gpu_card = card(self.gpu_card_height());
        let gpu = card_row(gpu_card, pad, 24.0);
        let settings = card(self.global_tuning_card_height());
        let heading = DipRect::new(settings.x, settings.y, settings.width, 44.0);
        let epo = card_row(settings, 50.0, 26.0);
        let thermal_y = 50.0
            + if self.intel_epo_supported {
                self.epo_row_height()
            } else {
                0.0
            };
        let thermal = card_row(settings, thermal_y, 26.0);
        let details =
            self.thermal_limit_supported && self.thermal_limit_editor.ui_state().details_expanded;
        let thermal_track = DipRect::new(
            thermal.x,
            thermal.y + 58.0,
            (thermal.width - 72.0).max(40.0),
            30.0,
        );
        let thermal_reset = DipRect::new(
            thermal_track.right() + 8.0,
            thermal_track.y + 1.0,
            28.0,
            28.0,
        );
        let thermal_save = DipRect::new(
            thermal_track.right() + 42.0,
            thermal_track.y + 1.0,
            28.0,
            28.0,
        );
        let adapter_y = thermal_y - 6.0
            + if self.thermal_limit_supported {
                38.0 + if details { 68.0 } else { 0.0 }
            } else {
                0.0
            };
        let tracks = [
            (Pl1, card_row(cpu, limits_y + 60.0, 30.0)),
            (Pl2, card_row(cpu, limits_y + 116.0, 30.0)),
            (Tau, card_row(cpu, limits_y + 172.0, 30.0)),
            (PCore, card_row(cpu, policy_y + 60.0, 30.0)),
            (ECore, card_row(cpu, policy_y + 118.0, 30.0)),
            (Gpu, card_row(gpu_card, pad + 56.0, 30.0)),
            (Thermal, thermal_track),
            (Adapter, card_row(settings, adapter_y + 26.0, 30.0)),
        ];
        TuningLayout {
            viewport,
            mode_card,
            mode,
            windows_card,
            windows,
            windows_choices,
            cpu,
            boost,
            boost_mode,
            limits,
            policy,
            gpu_card,
            gpu,
            settings,
            heading,
            epo,
            thermal,
            thermal_reset,
            thermal_save,
            tracks,
        }
    }

    fn popup(&self, l: &TuningLayout) -> Option<DropdownPopup> {
        let (anchor, count) = if self.mode_dropdown.popup_open {
            (
                combo_rect(l.mode, self.mode_dropdown.min_dropdown_width),
                PowerMode::ALL.len(),
            )
        } else if self.boost_open && self.cpu_boost_supported && self.apply_cpu_boost {
            (combo_rect(l.boost_mode, Self::BOOST_WIDTH), 3)
        } else {
            return None;
        };
        Some(DropdownPopup::new(anchor, l.viewport.rect, count))
    }

    fn dismiss_popup(&mut self) -> bool {
        let was_open = self.mode_dropdown.popup_open || self.boost_open;
        self.mode_dropdown.popup_open = false;
        self.boost_open = false;
        self.hover = None;
        was_open
    }

    fn hit(&self, pt: DipPoint, l: &TuningLayout, ctx: &HwViewContext) -> Option<TuningHit> {
        use TuningHit::*;
        let enabled = self.hardware_tuning_enabled && ctx.can_write_hardware;
        if let Some(popup) = self.popup(l) {
            return popup.hit(pt).filter(|_| enabled).map(Item);
        }
        if enabled && l.viewport.footer.contains(pt) {
            return self
                .footer_surface(ctx)
                .action_rects(l.viewport.footer)
                .iter()
                .position(|r| r.contains(pt))
                .map(Footer);
        }
        if !l.viewport.rect.contains(pt) {
            return None;
        }
        if l.heading.contains(pt) {
            return Some(Settings);
        }
        if !enabled {
            return None;
        }
        if !self.mode_dropdown.state.disabled
            && combo_rect(l.mode, self.mode_dropdown.min_dropdown_width).contains(pt)
        {
            return Some(Mode);
        }
        if self.windows_power_mode_supported
            && self.apply_windows_power_mode
            && let Some(i) = segment_at(l.windows_choices, 3, pt)
        {
            return Some(WindowsChoice(i));
        }
        if self.cpu_boost_supported
            && self.apply_cpu_boost
            && combo_rect(l.boost_mode, Self::BOOST_WIDTH).contains(pt)
        {
            return Some(BoostMode);
        }
        let thermal = self.tuning_settings_expanded
            && self.thermal_limit_supported
            && self.thermal_limit_editor.can_set();
        for (visible, row, target) in [
            (self.windows_power_mode_supported, l.windows, Windows),
            (self.cpu_boost_supported, l.boost, Boost),
            (self.cpu_limits_supported, l.limits, Limits),
            (self.cpu_policy_supported, l.policy, Policy),
            (self.gpu_limits_supported, l.gpu, Gpu),
            (
                self.tuning_settings_expanded && self.intel_epo_supported,
                l.epo,
                Epo,
            ),
            (thermal, l.thermal, Thermal),
        ] {
            if visible && switch_rect(row).contains(pt) {
                return Some(target);
            }
        }
        let ui = self.thermal_limit_editor.ui_state();
        if thermal && ui.details_expanded {
            if ui.reset_enabled && l.thermal_reset.contains(pt) {
                return Some(ThermalReset);
            }
            if ui.save_enabled && l.thermal_save.contains(pt) {
                return Some(ThermalSave);
            }
        }
        l.tracks
            .iter()
            .find(|(id, r)| r.contains(pt) && self.slider_enabled(*id))
            .map(|(id, _)| Slider(*id))
    }

    fn activate(&mut self, hit: TuningHit) {
        use TuningHit::*;
        match hit {
            Mode => self.mode_dropdown.popup_open = true,
            BoostMode => self.boost_open = true,
            Item(i) => {
                if self.boost_open {
                    self.cpu_boost_mode = Some(i as u8);
                } else if self.selected_mode != power_mode_from_index(i) {
                    self.select_mode_index(i);
                }
                self.dismiss_popup();
            }
            Windows => self.apply_windows_power_mode = !self.apply_windows_power_mode,
            WindowsChoice(i) => {
                self.windows_power_mode = [
                    WindowsPowerModeChoice::BestPowerEfficiency,
                    WindowsPowerModeChoice::Balanced,
                    WindowsPowerModeChoice::BestPerformance,
                ][i]
            }
            Boost => self.apply_cpu_boost = !self.apply_cpu_boost,
            Limits => self.apply_cpu_limits = !self.apply_cpu_limits,
            Policy => self.apply_cpu_policy = !self.apply_cpu_policy,
            Gpu => self.apply_gpu_limits = !self.apply_gpu_limits,
            Settings => self.tuning_settings_expanded = !self.tuning_settings_expanded,
            Epo => {
                self.intel_epo_ownership_enabled = !self.intel_epo_ownership_enabled;
                self.pending_actions
                    .push(HwViewAction::SetIntelEpoOwnership(
                        self.intel_epo_ownership_enabled,
                    ));
            }
            Thermal => {
                self.set_prochot_enabled(!self.thermal_limit_editor.ui_state().toggle_checked)
            }
            ThermalReset => self.click_prochot_reset(),
            ThermalSave => self.click_prochot_save(),
            Footer(0) => self.click_reset(),
            Footer(1) => self.click_apply(),
            Footer(2) => self.click_save(),
            Footer(_) | Slider(_) => {}
        }
    }

    fn slider_enabled(&self, id: TuningSlider) -> bool {
        use TuningSlider::*;
        let cpu = self.cpu_limits_supported && self.apply_cpu_limits;
        let policy = self.cpu_policy_supported && self.apply_cpu_policy;
        match id {
            Pl1 => cpu && !self.pl1_row.slider.state.disabled,
            Pl2 => cpu && !self.pl2_row.slider.state.disabled,
            Tau => cpu && !self.tau_slider.state.disabled,
            PCore => policy && !self.p_core_max_freq.state.disabled,
            ECore => policy && self.hybrid_cpu && !self.e_core_max_freq.state.disabled,
            Gpu => {
                self.gpu_limits_supported
                    && self.apply_gpu_limits
                    && !self.gpu_power_cap.state.disabled
            }
            Thermal => {
                self.tuning_settings_expanded
                    && self.thermal_limit_supported
                    && self.thermal_limit_editor.ui_state().details_expanded
                    && self.thermal_limit_editor.can_set()
            }
            Adapter => {
                self.tuning_settings_expanded && !self.adapter_power_limit_slider.state.disabled
            }
        }
    }

    fn slider_mut(&mut self, id: TuningSlider) -> &mut SettingSliderRow {
        use TuningSlider::*;
        match id {
            Pl1 => &mut self.pl1_row.slider,
            Pl2 => &mut self.pl2_row.slider,
            Tau => &mut self.tau_slider,
            PCore => &mut self.p_core_max_freq,
            ECore => &mut self.e_core_max_freq,
            Gpu => &mut self.gpu_power_cap,
            Thermal => &mut self.thermal_slider,
            Adapter => &mut self.adapter_power_limit_slider,
        }
    }

    fn update_draft(&mut self, id: TuningSlider, value: f64) {
        match id {
            TuningSlider::Pl1 => self.pl1_row.watts = Some(value as u32),
            TuningSlider::Pl2 => self.pl2_row.watts = Some(value as u32),
            TuningSlider::Thermal => self.set_prochot_draft_celsius(value as i32),
            _ => {}
        }
    }

    fn drag(&mut self, id: TuningSlider, track: DipRect, x: f32) -> bool {
        let slider = self.slider_mut(id);
        let old = slider.draft_value;
        let value = slider.drag_to_x(track, x, Instant::now());
        self.update_draft(id, value);
        value != old
    }

    fn commit(&mut self, id: TuningSlider, value: f64) {
        use TuningSlider::*;
        match id {
            Pl1 | Pl2 | Tau => self.apply_profile(None),
            Gpu => self
                .pending_actions
                .push(HwViewAction::SetGpuPowerCapWatts(Some(value as u32))),
            Adapter => self
                .pending_actions
                .push(HwViewAction::SetAdapterPowerLimitPreset(value as usize)),
            // Frequency is a profile field. PROCHOT has its own Save button.
            PCore | ECore | Thermal => {}
        }
    }

    fn cancel_press(&mut self) {
        if let Some(TuningHit::Slider(id)) = self.pressed.take() {
            let slider = self.slider_mut(id);
            let value = slider.committed_value;
            cancel_slider(slider);
            self.update_draft(id, value);
            if id == TuningSlider::Pl1 {
                self.pl1_row.watts = self.original_watts;
            }
            if id == TuningSlider::Pl2 {
                self.pl2_row.watts = self.original_watts;
            }
        }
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

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        let l = self.layout(bounds);
        if let Some(TuningHit::Slider(id)) = self.pressed {
            let track = l.track(id);
            if !ctx.can_write_hardware
                || !self.hardware_tuning_enabled
                || track.is_empty()
                || !self.slider_enabled(id)
            {
                self.cancel_press();
                return true;
            }
            return self.drag(id, track, pt.x);
        }
        let hit = self.hit(pt, &l, ctx);
        std::mem::replace(&mut self.hover, hit) != hit
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }
        self.cancel_press();
        self.focus = None;
        let l = self.layout(bounds);
        let Some(hit) = self.hit(pt, &l, ctx) else {
            return self.dismiss_popup();
        };
        self.pressed = Some(hit);
        self.hover = Some(hit);
        if let TuningHit::Slider(id) = hit {
            self.focus = Some(id);
            self.original_watts = if id == TuningSlider::Pl1 {
                self.pl1_row.watts
            } else {
                self.pl2_row.watts
            };
            if id == TuningSlider::Thermal {
                self.thermal_slider.set_value_from_code(
                    self.thermal_limit_editor.ui_state().draft_target_c as f64,
                );
            }
            self.drag(id, l.track(id), pt.x);
        }
        true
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
        let Some(hit) = self.pressed else {
            return false;
        };
        if let TuningHit::Slider(id) = hit {
            self.handle_pointer_move(pt, bounds, ctx);
            if self.pressed.take().is_some() {
                let inherited = matches!(id, TuningSlider::Pl1 | TuningSlider::Pl2)
                    && self.original_watts.is_none();
                let slider = self.slider_mut(id);
                if let Some(value) =
                    finish_slider(slider).or_else(|| inherited.then_some(slider.draft_value))
                {
                    self.commit(id, value);
                }
            }
        } else {
            self.pressed = None;
            if self.hit(pt, &self.layout(bounds), ctx) == Some(hit) {
                self.activate(hit);
            } else {
                self.dismiss_popup();
            }
        }
        self.hover = None;
        true
    }

    fn handle_key_down(&mut self, vk: u16, ctx: &HwViewContext) -> bool {
        if vk == 0x1b {
            let pressed = self.pressed.is_some();
            self.cancel_press();
            self.focus = None;
            if !self.dismiss_popup() && !pressed {
                self.pending_actions
                    .push(HwViewAction::CloseWindow(self.surface_id()));
            }
            return true;
        }
        if !self.hardware_tuning_enabled || !ctx.can_write_hardware || self.pressed.is_some() {
            return false;
        }
        if self.mode_dropdown.popup_open || self.boost_open {
            let (current, count) = if self.boost_open {
                (self.cpu_boost_mode.unwrap_or(1).min(2) as usize, 3)
            } else {
                (self.mode_dropdown.selected_index, PowerMode::ALL.len())
            };
            let i = if let Some(TuningHit::Item(i)) = self.hover {
                i
            } else {
                current
            };
            match vk {
                0x26 => self.hover = Some(TuningHit::Item(i.saturating_sub(1))),
                0x28 => self.hover = Some(TuningHit::Item((i + 1).min(count - 1))),
                0x0d => self.activate(TuningHit::Item(i)),
                _ => return false,
            }
            return true;
        }
        let Some(id) = self.focus else {
            return false;
        };
        if !self.slider_enabled(id) {
            return false;
        }
        let dir = match vk {
            0x25 | 0x28 => -1,
            0x26 | 0x27 => 1,
            _ => return false,
        };
        if let Some(value) = self.slider_mut(id).step_by(dir, Instant::now(), true) {
            self.update_draft(id, value);
            self.commit(id, value);
            return true;
        }
        false
    }

    fn on_hidden(&mut self) {
        self.cancel_press();
        self.dismiss_popup();
        self.focus = None;
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if self.pressed.is_some() {
            return false;
        }
        if self.dismiss_popup() {
            return true;
        }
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

        let l = self.layout(bounds);
        let viewport = &l.viewport;
        let enabled = self.hardware_tuning_enabled && ctx.can_write_hardware;
        let state = |hit| preysense_ui::controls::InteractionState {
            hovered: self.hover == Some(hit),
            pressed: self.pressed == Some(hit),
            disabled: !enabled,
            keyboard_focused: false,
        };
        let mut boost_dropdown = None;
        canvas.push_clip(viewport.rect);
        let pad = SpacingTokens::CARD_PADDING;

        // Mode selector card
        let mode_card = l.mode_card;
        canvas.fill_rounded_rect(mode_card, RadiiTokens::CARD, theme.card_bg)?;
        let mut mode_dd = self.mode_dropdown.clone();
        mode_dd.title = ctx.tr(StringKey::Performance_Mode).to_string();
        mode_dd.items = PowerMode::ALL
            .iter()
            .map(|&m| power_mode_label(m, ctx).to_string())
            .collect();
        mode_dd.state = state(TuningHit::Mode);
        mode_dd.state.disabled |= self.mode_dropdown.state.disabled;
        mode_dd.draw(canvas, l.mode, theme, loc)?;

        // Windows Power Mode card
        if self.windows_power_mode_supported {
            let wm_card = l.windows_card;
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
                    state: state(TuningHit::Windows),
                    automation_id: "EnableWindowsPowerMode".to_string(),
                },
            };
            let wsr = l.windows;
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
                    states: (0..3).map(|i| state(TuningHit::WindowsChoice(i))).collect(),
                };
                wm_tabs.draw(canvas, l.windows_choices, theme, loc)?;
            }
        }

        // Unified CPU card (Boost / Power Limits / Frequency & Scheduling)
        let cpu_card = l.cpu;
        canvas.fill_rounded_rect(cpu_card, RadiiTokens::CARD, theme.card_bg)?;
        let cpu_rw = cpu_card.width - pad * 2.0;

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
                    state: state(TuningHit::Boost),
                    automation_id: "EnableCpuBoost".to_string(),
                },
            };
            boost_sw.draw(canvas, l.boost, theme, loc)?;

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
                    min_dropdown_width: Self::BOOST_WIDTH,
                    popup_open: self.boost_open,
                    can_reset: false,
                    state: state(TuningHit::BoostMode),
                    automation_id: "Tuning.ComboCpuBoost".to_string(),
                };
                boost_dd.draw(canvas, l.boost_mode, theme, loc)?;
                boost_dropdown = Some(boost_dd);
            }
            drew_cpu_section = true;
        }

        if self.cpu_limits_supported {
            if drew_cpu_section {
                draw_separator(canvas, cpu_card.x + pad, l.limits.y - 6.0, cpu_rw, theme)?;
            }
            let cpu_sw = SettingSwitchRow {
                title: ctx.tr(StringKey::CPU_Power_Limits).to_string(),
                icon_key: Some("Lucide.Cpu"),
                warning_tooltip: self.intel_epo_conflict_warning.clone(),
                switch: RectangularSwitch {
                    checked: self.apply_cpu_limits,
                    on_text: None,
                    off_text: None,
                    state: state(TuningHit::Limits),
                    automation_id: "EnableCpuPowerLimits".to_string(),
                },
            };
            cpu_sw.draw(canvas, l.limits, theme, loc)?;

            if self.apply_cpu_limits {
                draw_separator(
                    canvas,
                    cpu_card.x + pad,
                    l.track(TuningSlider::Pl1).y - 22.0 - 6.0,
                    cpu_rw,
                    theme,
                )?;
                let mut pl1 = self.pl1_row.slider.clone();
                pl1.title = ctx.tr(StringKey::Sustained_Long_Power_PL1).to_string();
                let track = l.track(TuningSlider::Pl1);
                pl1.state = state(TuningHit::Slider(TuningSlider::Pl1));
                pl1.state.disabled |= !self.slider_enabled(TuningSlider::Pl1);
                draw_index_slider(
                    canvas,
                    ctx,
                    &pl1,
                    slider_header(track),
                    track,
                    &self.pl1_row.display_text(),
                )?;

                let mut pl2 = self.pl2_row.slider.clone();
                pl2.title = ctx.tr(StringKey::Burst_Peak_Power_PL2).to_string();
                let track = l.track(TuningSlider::Pl2);
                pl2.state = state(TuningHit::Slider(TuningSlider::Pl2));
                pl2.state.disabled |= !self.slider_enabled(TuningSlider::Pl2);
                draw_index_slider(
                    canvas,
                    ctx,
                    &pl2,
                    slider_header(track),
                    track,
                    &self.pl2_row.display_text(),
                )?;

                let mut tau = self.tau_slider.clone();
                tau.title = ctx.tr(StringKey::Turbo_Time_Limit_Tau).to_string();
                let track = l.track(TuningSlider::Tau);
                tau.state = state(TuningHit::Slider(TuningSlider::Tau));
                tau.state.disabled |= !self.slider_enabled(TuningSlider::Tau);
                draw_index_slider(
                    canvas,
                    ctx,
                    &tau,
                    slider_header(track),
                    track,
                    &format!("{} s", self.tau_seconds()),
                )?;
            }
            drew_cpu_section = true;
        }

        if self.cpu_policy_supported {
            if drew_cpu_section {
                draw_separator(canvas, cpu_card.x + pad, l.policy.y - 6.0, cpu_rw, theme)?;
            }
            let freq_sw = SettingSwitchRow {
                title: ctx.tr(StringKey::CPU_Frequency_And_Scheduling).to_string(),
                icon_key: Some("Lucide.Activity"),
                warning_tooltip: None,
                switch: RectangularSwitch {
                    checked: self.apply_cpu_policy,
                    on_text: None,
                    off_text: None,
                    state: state(TuningHit::Policy),
                    automation_id: "EnableCpuFrequency".to_string(),
                },
            };
            freq_sw.draw(canvas, l.policy, theme, loc)?;

            if self.apply_cpu_policy {
                let mut p_core = self.p_core_max_freq.clone();
                p_core.title = ctx.tr(StringKey::PCore_Max_Frequency).to_string();
                p_core.zero_value_text = Some(ctx.tr(StringKey::Frequency_Unlimited).to_string());
                let track = l.track(TuningSlider::PCore);
                p_core.state = state(TuningHit::Slider(TuningSlider::PCore));
                p_core.state.disabled |= !self.slider_enabled(TuningSlider::PCore);
                p_core.draw(canvas, slider_header(track), track, theme, loc)?;

                if self.hybrid_cpu {
                    let mut e_core = self.e_core_max_freq.clone();
                    e_core.title = ctx.tr(StringKey::ECore_Max_Frequency).to_string();
                    e_core.zero_value_text =
                        Some(ctx.tr(StringKey::Frequency_Unlimited).to_string());
                    let track = l.track(TuningSlider::ECore);
                    e_core.state = state(TuningHit::Slider(TuningSlider::ECore));
                    e_core.state.disabled |= !self.slider_enabled(TuningSlider::ECore);
                    e_core.draw(canvas, slider_header(track), track, theme, loc)?;
                }
            }
        }

        // GPU Power Limit card
        if self.gpu_limits_supported {
            let gpu_card = l.gpu_card;
            canvas.fill_rounded_rect(gpu_card, RadiiTokens::CARD, theme.card_bg)?;
            let gpu_sw = SettingSwitchRow {
                title: ctx.tr(StringKey::GPU_Power_Limit).to_string(),
                icon_key: Some("Lucide.CircuitBoard"),
                warning_tooltip: self.gpu_override_warning.clone(),
                switch: RectangularSwitch {
                    checked: self.apply_gpu_limits,
                    on_text: None,
                    off_text: None,
                    state: state(TuningHit::Gpu),
                    automation_id: "EnableGpuPowerLimits".to_string(),
                },
            };
            let gsr = l.gpu;
            gpu_sw.draw(canvas, gsr, theme, loc)?;
            if self.apply_gpu_limits {
                let mut gpu_cap = self.gpu_power_cap.clone();
                gpu_cap.title = ctx.tr(StringKey::Power_Limit).to_string();
                let track = l.track(TuningSlider::Gpu);
                gpu_cap.state = state(TuningHit::Slider(TuningSlider::Gpu));
                gpu_cap.state.disabled |= !self.slider_enabled(TuningSlider::Gpu);
                gpu_cap.draw(canvas, slider_header(track), track, theme, loc)?;
            }
        }

        // Collapsible Global Tuning Settings expander
        let global_card = l.settings;
        canvas.fill_rounded_rect(global_card, RadiiTokens::CARD, theme.card_bg)?;
        let grw = global_card.width - pad * 2.0;
        let chevron = if self.tuning_settings_expanded {
            "Lucide.ChevronDown"
        } else {
            "Lucide.ChevronRight"
        };
        ThemedIcon::stroke(chevron).draw(
            canvas,
            DipRect::new(global_card.x + pad, l.heading.center_y() - 7.0, 14.0, 14.0),
            theme.text_muted,
        )?;
        draw_section_heading(
            canvas,
            DipRect::new(
                global_card.x + pad + 20.0,
                l.heading.center_y() - 12.0,
                grw - 20.0,
                24.0,
            ),
            ctx.tr(StringKey::Tuning_Settings),
            theme,
            loc,
        )?;
        if self.tuning_settings_expanded {
            if self.intel_epo_supported {
                draw_separator(canvas, global_card.x + pad, l.epo.y - 6.0, grw, theme)?;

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
                            disabled: !enabled,
                            ..state(TuningHit::Epo)
                        },
                        automation_id: "Tuning.IntelEpoToggle".to_string(),
                    },
                };
                epo_sw.draw(canvas, l.epo, theme, loc)?;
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
                        DipRect::new(global_card.x + pad, l.epo.bottom(), grw, 16.0),
                        &cap_fmt,
                        theme.text_secondary,
                        None,
                    )?;
                }
            }
            if self.thermal_limit_supported {
                draw_separator(canvas, global_card.x + pad, l.thermal.y - 6.0, grw, theme)?;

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
                            disabled: !enabled || !self.thermal_limit_editor.can_set(),
                            ..state(TuningHit::Thermal)
                        },
                        automation_id: "Tuning.CpuThermalLimitToggle".to_string(),
                    },
                };
                prochot_sw.draw(canvas, l.thermal, theme, loc)?;
                let gy = l.thermal.y + 32.0;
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
                    let mut p_slider = self.thermal_slider.clone();
                    p_slider.set_value_from_code(prochot_ui.draft_target_c as f64);
                    p_slider.state = state(TuningHit::Slider(TuningSlider::Thermal));
                    p_slider.state.disabled |= !self.thermal_limit_editor.can_set();
                    p_slider.draw(
                        canvas,
                        DipRect::ZERO,
                        l.track(TuningSlider::Thermal),
                        theme,
                        loc,
                    )?;
                    let mut reset_btn = Button::new("", ButtonVariant::IconOnly);
                    reset_btn.icon_key = Some("Lucide.RotateCcw");
                    reset_btn.tooltip =
                        Some(ctx.tr(StringKey::CPU_Thermal_Limit_Reset).to_string());
                    reset_btn.state = state(TuningHit::ThermalReset);
                    reset_btn.state.disabled |= !prochot_ui.reset_enabled;
                    reset_btn.draw(canvas, l.thermal_reset, theme, loc)?;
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
                    save_btn.state = state(TuningHit::ThermalSave);
                    save_btn.state.disabled |= !prochot_ui.save_enabled;
                    save_btn.draw(canvas, l.thermal_save, theme, loc)?;
                }
            }
            draw_separator(
                canvas,
                global_card.x + pad,
                l.track(TuningSlider::Adapter).y - 26.0,
                grw,
                theme,
            )?;
            let mut adapter_slider = self.adapter_power_limit_slider.clone();
            adapter_slider.title = ctx.tr(StringKey::AC_Adapter_Power_Limit).to_string();

            let track = l.track(TuningSlider::Adapter);
            adapter_slider.state = state(TuningHit::Slider(TuningSlider::Adapter));
            adapter_slider.state.disabled |= !self.slider_enabled(TuningSlider::Adapter);
            draw_index_slider(
                canvas,
                ctx,
                &adapter_slider,
                slider_header(track),
                track,
                &(adapter_slider.draft_value as usize)
                    .checked_sub(1)
                    .and_then(|i| ADAPTER_WATTS.get(i))
                    .map_or_else(|| ctx.tr(StringKey::Auto).to_string(), |w| format!("{w} W")),
            )?;
        }
        let y = global_card.bottom() + SpacingTokens::MAIN_SECTION_MARGIN;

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
        if let Some(popup) = self.popup(&l) {
            let hover = if let Some(TuningHit::Item(i)) = self.hover {
                Some(i)
            } else {
                None
            };
            popup.draw(
                canvas,
                ctx,
                if self.boost_open {
                    boost_dropdown.as_ref().unwrap_or(&mode_dd)
                } else {
                    &mode_dd
                },
                hover,
            )?;
        }
        canvas.pop_clip();
        viewport.draw_scrollbar(canvas, theme)?;
        self.footer_surface(ctx)
            .draw(canvas, viewport.footer, theme, loc)
    }
}

#[cfg(test)]
pub(super) fn click(v: &mut impl HwViewSurface, bounds: DipRect, rect: DipRect) {
    let pt = DipPoint::new(rect.center_x(), rect.center_y());
    let ctx = HwViewContext::default();
    v.handle_pointer_move(pt, bounds, &ctx);
    assert!(
        v.handle_pointer_down(pt, MouseButton::Left, bounds, &ctx),
        "{pt:?}"
    );
    assert!(
        v.handle_pointer_up(pt, MouseButton::Left, bounds, &ctx),
        "{pt:?}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_i18n::Locale;

    #[test]
    fn thermal_draft_requires_its_own_save_and_epo_uses_its_own_action() {
        let ctx = HwViewContext::default();
        let mut v = ModeSettingsView::new();
        v.tuning_settings_expanded = true;
        v.intel_epo_supported = true;
        v.thermal_limit_supported = true;
        v.thermal_limit_editor = CpuThermalLimitEditor::new(CpuThermalLimitStatus {
            can_write: true,
            enabled: true,
            tj_max_celsius: Some(105),
            factory_celsius: Some(100),
            target_celsius: Some(95),
            minimum_celsius: 70,
            requires_reset: false,
        });
        let bounds = DipRect::new(0.0, 0.0, 540.0, v.measure_height_dip(&ctx));
        let l = v.layout(bounds);
        click(&mut v, bounds, switch_rect(l.epo));
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::SetIntelEpoOwnership(true)]
        );
        click(&mut v, bounds, l.track(TuningSlider::Thermal));
        assert!(v.drain_actions().is_empty());
        click(&mut v, bounds, l.thermal_save);
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::CommitCpuThermalLimit {
                enabled: true,
                target_celsius: Some(88),
                reset: false
            }]
        );
        click(&mut v, bounds, l.thermal_reset);
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::CommitCpuThermalLimit {
                enabled: false,
                target_celsius: None,
                reset: true
            }]
        );
    }
    #[test]
    fn pointer_dropdown_switches_and_footer_follow_dynamic_layout() {
        let ctx = HwViewContext::default();
        let mut v = ModeSettingsView::new();
        let bounds = DipRect::new(0.0, 0.0, 540.0, 980.0);
        let l = v.layout(bounds);
        let mode = combo_rect(l.mode, v.mode_dropdown.min_dropdown_width);
        click(&mut v, bounds, mode);
        assert!(v.mode_dropdown.popup_open);
        assert!(v.handle_key_down(0x1b, &ctx));
        assert!(v.drain_actions().is_empty());
        click(&mut v, bounds, mode);
        let turbo = v.popup(&l).unwrap().item(4);
        click(&mut v, bounds, turbo);
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::SelectPerformanceMode(PowerMode::Turbo)]
        );
        assert!(!v.mode_dropdown.popup_open);
        click(&mut v, bounds, switch_rect(l.windows));
        assert!(v.apply_windows_power_mode);
        let l = v.layout(bounds);
        let choices = l.windows_choices;
        click(
            &mut v,
            bounds,
            DipRect::new(choices.x, choices.y, choices.width / 3.0, choices.height),
        );
        assert_eq!(
            v.windows_power_mode,
            WindowsPowerModeChoice::BestPowerEfficiency
        );
        click(&mut v, bounds, switch_rect(l.boost));
        assert!(v.apply_cpu_boost);
        let l = v.layout(bounds);
        click(
            &mut v,
            bounds,
            combo_rect(l.boost_mode, ModeSettingsView::BOOST_WIDTH),
        );
        let item = v.popup(&l).unwrap().item(2);
        click(&mut v, bounds, item);
        assert_eq!(v.cpu_boost_mode, Some(2));
        click(&mut v, bounds, switch_rect(l.limits));
        assert!(!v.apply_cpu_limits);
        let l = v.layout(bounds);
        click(&mut v, bounds, switch_rect(l.policy));
        let l = v.layout(bounds);
        click(&mut v, bounds, switch_rect(l.gpu));
        assert!(v.apply_cpu_policy && v.apply_gpu_limits);
        let footer = v.footer_surface(&ctx).action_rects(l.viewport.footer);
        for r in footer {
            click(&mut v, bounds, r);
        }
        assert!(matches!(
            v.drain_actions().as_slice(),
            [
                HwViewAction::ResetTuningProfile(PowerMode::Turbo),
                HwViewAction::ApplyTuningProfile {
                    pl1_watts: None,
                    pl2_watts: None,
                    ..
                },
                HwViewAction::SaveTuningProfile {
                    apply_cpu_boost: true,
                    cpu_boost_mode: Some(2),
                    apply_cpu_limits: false,
                    apply_cpu_processor_policy: true,
                    apply_gpu_limits: true,
                    windows_power_mode: 0,
                    ..
                }
            ]
        ));
    }

    #[test]
    fn pointer_sliders_commit_once_on_release_and_never_cross_apply_gpu() {
        let ctx = HwViewContext::default();
        let mut v = ModeSettingsView::new();
        v.apply_gpu_limits = true;
        let bounds = DipRect::new(0.0, 0.0, 540.0, v.measure_height_dip(&ctx));
        for id in [
            TuningSlider::Pl1,
            TuningSlider::Pl2,
            TuningSlider::Tau,
            TuningSlider::Gpu,
        ] {
            let r = v.layout(bounds).track(id);
            let start = DipPoint::new(r.x + 1.0, r.center_y());
            let end = DipPoint::new(bounds.right() + 20.0, r.center_y());
            let old = v.slider_mut(id).committed_value;
            assert!(v.handle_pointer_down(start, MouseButton::Left, bounds, &ctx));
            assert!(v.handle_pointer_move(end, bounds, &ctx));
            let slider = v.slider_mut(id);
            assert_eq!(slider.draft_value, slider.max);
            assert_eq!(slider.committed_value, old);
            assert!(v.drain_actions().is_empty());
            assert!(v.handle_pointer_up(end, MouseButton::Left, bounds, &ctx));
            assert!(!v.handle_pointer_up(end, MouseButton::Left, bounds, &ctx));
            let slider = v.slider_mut(id);
            assert_eq!(slider.committed_value, slider.max);
            let actions = v.drain_actions();
            if id == TuningSlider::Gpu {
                assert_eq!(actions, [HwViewAction::SetGpuPowerCapWatts(Some(175))]);
            } else {
                assert!(matches!(
                    actions.as_slice(),
                    [HwViewAction::ApplyTuningProfile {
                        pl1_watts: Some(250),
                        gpu_power_cap_watts: None,
                        ..
                    }]
                ));
            }
        }
        assert_eq!(v.pl2_row.watts, Some(250));
        assert_eq!(v.tau_seconds(), 128);
    }

    #[test]
    fn cancel_restores_inherited_pl_and_clears_capture() {
        let mut v = ModeSettingsView::new();
        let ctx = HwViewContext::default();
        v.set_pl1_manual(None);
        let bounds = DipRect::new(0.0, 0.0, 540.0, v.measure_height_dip(&ctx));
        let r = v.layout(bounds).track(TuningSlider::Pl1);
        let pt = DipPoint::new(r.center_x(), r.center_y());
        assert!(v.handle_pointer_down(pt, MouseButton::Left, bounds, &ctx));
        assert!(v.pl1_row.watts.is_some());
        v.handle_key_down(0x1b, &ctx);
        assert_eq!(v.pl1_row.watts, None);
        assert!(!v.pl1_row.slider.debounce.is_drag_active());
        assert!(!v.handle_pointer_up(pt, MouseButton::Left, bounds, &ctx));
        assert!(v.drain_actions().is_empty());
    }

    #[test]
    fn scrolled_expander_hits_visible_controls_and_respects_write_gate() {
        let ctx = HwViewContext::default();
        let mut v = ModeSettingsView::new();
        let bounds = DipRect::new(0.0, 0.0, 540.0, 330.0);
        let pt = DipPoint::new(200.0, 120.0);
        assert!(v.handle_mouse_wheel(pt, -25.0, bounds, &ctx));
        let heading = v.layout(bounds).heading;
        click(&mut v, bounds, heading);
        assert!(v.tuning_settings_expanded);
        assert!(v.handle_mouse_wheel(pt, -25.0, bounds, &ctx));
        let track = v.layout(bounds).track(TuningSlider::Adapter);
        click(&mut v, bounds, track);
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::SetAdapterPowerLimitPreset(2)]
        );
        let locked = HwViewContext {
            can_write_hardware: false,
            ..ctx
        };
        assert!(!v.handle_pointer_down(
            DipPoint::new(track.x, track.center_y()),
            MouseButton::Left,
            bounds,
            &locked
        ));
    }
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
