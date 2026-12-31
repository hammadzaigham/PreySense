//! `Tuning.Window` — ModeSettingsWindow (width 540, `ShowInTaskbar = true`).
//!
//! Contracts enforced:
//! - Independent 5–250 W PL1/PL2 sliders (5 W drag snap, 1 W keyboard/stepper/entry,
//!   NO `PL2 >= PL1` UI clamp; nullable inheritance displays `—`).
//! - Never clamps measured/factory readouts.
//! - GPU power cap uses 1 W precision stepper/entry.
//! - CPU max-frequency rows run from base to turbo MHz with Unlimited one 50 MHz stop
//!   past turbo; caps matching a static baseline clear (`ProcessorPolicyDisplayHelper.cs`).
//! - PROCHOT CPU Thermal Limit Save is accented/enabled only while edits are pending;
//!   toggling off a saved override immediately emits factory restore and collapses rows.
//! - Top-right `X` close only; persistent 3-action footer (Reset / Apply / Save).

use std::time::Instant;

use super::tuning_settings::{draw_index_slider, finish_slider};
use preysense_contracts::{GpuModeTile, PowerMode};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, CardSectionStack, CollapsibleSection, CpuFrequencySliderRow,
    CpuPowerLimitSliderRow, InteractionState, RectangularSwitch, SegmentedTabs, SettingDropdownRow,
    SettingSliderRow, SettingSwitchRow, ThemedIcon, Tooltip, TooltipMotionState,
    WindowFooterSurface, WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::motion::{MotionEngine, animations_allowed_for};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, Rgba, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};
use preysense_ui::window::MouseButton;

use crate::automation_ids;
use crate::tuning_view_state::{
    CpuThermalLimitEditor, CpuThermalLimitStatus, DEFAULT_GPU_POWER_CAP_WATTS,
    PROCHOT_FALLBACK_MAX_CELSIUS, USER_PL_MAX_WATTS, USER_PL_MIN_WATTS, WindowsPowerModeChoice,
    format_nullable_watts,
};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, draw_localized_title_bar,
    draw_section_heading, draw_separator, finish_uia_root, power_mode_label,
    power_mode_to_index, push_close_button_uia, push_uia_node, standard_content_rect,
};

use preysense_driver::msr::{INFINITE_TAU_SLIDER_VALUE, TAU_SLIDER_STEPS};

pub(super) fn format_tau(seconds: u32, ctx: &HwViewContext) -> String {
    match seconds {
        0 => ctx.tr(StringKey::Off).to_owned(),
        s if s >= INFINITE_TAU_SLIDER_VALUE as u32 => "∞".to_owned(),
        s => format!("{s} s"),
    }
}

const NODE_MODE_POPUP: u64 = 0x3100;
const NODE_BOOST_POPUP: u64 = 0x3101;
const NODE_WINDOWS_REVEAL: u64 = 0x3110;
const NODE_BOOST_REVEAL: u64 = 0x3111;
const NODE_LIMITS_REVEAL: u64 = 0x3112;
const NODE_POLICY_REVEAL: u64 = 0x3113;
const NODE_GPU_REVEAL: u64 = 0x3114;
const NODE_SETTINGS_REVEAL: u64 = 0x3115;
const NODE_PROCHOT_REVEAL: u64 = 0x3116;
const NODE_TUNING_MODE_COMBO: u64 = 0x3140;
const NODE_TUNING_WINDOWS_SW: u64 = 0x3141;
const NODE_TUNING_WINDOWS_TABS: u64 = 0x3142;
const NODE_TUNING_BOOST_SW: u64 = 0x3143;
const NODE_TUNING_BOOST_COMBO: u64 = 0x3144;
const NODE_TUNING_LIMITS_SW: u64 = 0x3145;
const NODE_TUNING_POLICY_SW: u64 = 0x3146;
const NODE_TUNING_GPU_SW: u64 = 0x3147;
const NODE_TUNING_SETTINGS_HDR: u64 = 0x3148;
const NODE_TUNING_EPO_SW: u64 = 0x3149;
const NODE_TUNING_THERMAL_SW: u64 = 0x314A;
const NODE_TUNING_COOLBOOST_SW: u64 = 0x314B;
const NODE_GAME_PROFILE_SW: u64 = 0x314C;
const NODE_GAME_FAN_SW: u64 = 0x314D;
const NODE_GAME_FAN_TABS: u64 = 0x314E;
const NODE_TUNING_TOOLTIP: u64 = 0x3160;

/// Draws a collapsible expander chevron (`Lucide.ChevronRight` -> `Lucide.ChevronDown`)
/// via the shared `CollapsibleSection::draw_chevron_for_progress` helper.
pub(super) fn draw_animated_chevron(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    progress: f32,
    color: Rgba,
) -> Result<(), RenderError> {
    preysense_ui::controls::CollapsibleSection::draw_chevron_for_progress(
        canvas, rect, color, progress,
    )
}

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

const fn windows_mode_index(choice: WindowsPowerModeChoice) -> usize {
    match choice {
        WindowsPowerModeChoice::BestPowerEfficiency => 0,
        WindowsPowerModeChoice::Balanced => 1,
        WindowsPowerModeChoice::BestPerformance => 2,
    }
}

pub(super) fn segment_at(row: DipRect, count: usize, pt: DipPoint) -> Option<usize> {
    SegmentedTabs::segment_at(row, count, SpacingTokens::SEGMENTED_TAB_GAP, pt)
}

pub(super) struct DropdownPopup {
    inner: preysense_ui::controls::DropdownPopup,
}

impl DropdownPopup {
    pub(super) fn new(anchor: DipRect, clip: DipRect, count: usize) -> Self {
        Self {
            inner: preysense_ui::controls::DropdownPopup::compute(
                anchor,
                clip,
                SpacingTokens::TITLE_BAR_HEIGHT,
                anchor.width,
                count,
                0.0,
            ),
        }
    }
    #[cfg(test)]
    fn item(&self, index: usize) -> DipRect {
        self.inner.row_rect(index)
    }
    pub(super) fn row_rect(&self, index: usize) -> DipRect {
        self.inner.row_rect(index)
    }
    pub(super) fn inner_rect(&self) -> DipRect {
        self.inner.inner_rect()
    }
    pub(super) fn hit(&self, pt: DipPoint) -> Option<usize> {
        self.inner.hit(pt)
    }
    pub(super) fn draw_animated(
        &self,
        canvas: &mut Canvas<'_>,
        ctx: &HwViewContext,
        dropdown: &SettingDropdownRow,
        hover: Option<usize>,
        progress: f32,
    ) -> Result<(), RenderError> {
        self.inner.draw_animated(
            canvas,
            &ctx.theme,
            ctx.locale_code(),
            &dropdown.items,
            Some(dropdown.selected_index),
            hover,
            progress,
        )
    }
}

pub(super) use super::common::slider_header_rect as slider_header;

fn policy_warning_rect(row: DipRect) -> DipRect {
    DipRect::new(
        row.right() - SpacingTokens::SWITCH_WIDTH - 22.0,
        row.center_y() - 7.0,
        14.0,
        14.0,
    )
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
    Profile,
    FanOverride,
    FanChoice(usize),
    Mode,
    Windows,
    WindowsChoice(usize),
    Boost,
    BoostMode,
    Limits,
    Policy,
    PolicyWarning,
    Gpu,
    GpuWarning,
    Settings,
    Epo,
    Thermal,
    CoolBoost,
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

pub mod frequency;
mod game;

use frequency::{FrequencyBaseline, ResolvedFrequency, frequency_override};

struct CpuCardGeometry {
    height: f32,
    boost_y: f32,
    boost_body: f32,
    limits_y: f32,
    limits_body: f32,
    thermal_show: bool,
    thermal_y: f32,
    thermal_body: f32,
    policy_y: f32,
    policy_body: f32,
}

struct TuningLayout {
    fan_controls: DipRect,
    profile: DipRect,
    viewport: EditorViewport,
    mode_card: DipRect,
    mode: DipRect,
    windows_card: DipRect,
    windows: DipRect,
    windows_choices: DipRect,
    cpu: DipRect,
    boost: DipRect,
    boost_mode: DipRect,
    boost_clip: DipRect,
    limits: DipRect,
    limits_clip: DipRect,
    policy: DipRect,
    policy_clip: DipRect,
    gpu_card: DipRect,
    gpu: DipRect,
    settings: DipRect,
    heading: DipRect,
    epo: DipRect,
    thermal: DipRect,
    thermal_clip: DipRect,
    coolboost: DipRect,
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

    fn visible_track(&self, slider: TuningSlider) -> DipRect {
        let clip = match slider {
            TuningSlider::Pl1 | TuningSlider::Pl2 | TuningSlider::Tau => self.limits_clip,
            TuningSlider::PCore | TuningSlider::ECore => self.policy_clip,
            TuningSlider::Gpu => self.gpu_card,
            TuningSlider::Thermal => self.thermal_clip,
            TuningSlider::Adapter => self.settings,
        };
        self.track(slider).intersect(clip).unwrap_or(DipRect::ZERO)
    }
}

/// View state for `Tuning.Window` (`ModeSettingsWindow`).
#[derive(Debug, Clone)]
pub struct ModeSettingsView {
    pub embedded: bool,
    pub(super) fan_height: std::cell::Cell<f32>,
    game: Option<Box<game::GamePanel>>,
    pub title_bar: WindowTitleBar,
    pub selected_mode: PowerMode,
    available_modes: Vec<PowerMode>,
    pub hardware_tuning_enabled: bool,
    /// Keeps unsaved tuning draft edits across same-mode background snapshot refreshes.
    pub unsaved_draft: bool,
    pub mode_dropdown: SettingDropdownRow,

    // Windows Power Mode
    pub windows_power_mode_supported: bool,
    pub apply_windows_power_mode: bool,
    pub windows_power_mode: WindowsPowerModeChoice,
    last_windows_choices: std::cell::Cell<Option<DipRect>>,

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
    tau_stops: Vec<u32>,
    factory_tau: [Option<u32>; 5],
    tau_selected: bool,
    /// Unclamped genuine factory/measured readouts (never clamped to 5..250 W).
    pub factory_pl1_readout_watts: Option<i32>,
    pub factory_pl2_readout_watts: Option<i32>,
    factory_pl_by_mode: [(Option<i32>, Option<i32>); 5],

    // CPU Frequency & Scheduling
    pub cpu_policy_supported: bool,
    pub apply_cpu_policy: bool,
    pub p_core_max_freq: CpuFrequencySliderRow,
    pub e_core_max_freq: CpuFrequencySliderRow,
    /// P-core then E-core probe and Windows baseline inputs.
    frequency_baselines: [FrequencyBaseline; 2],
    /// Saved mode caps, P-core then E-core (`None` follows the baseline, `Some(0)` = Unlimited).
    frequency_caps: [Option<u32>; 2],
    pub hybrid_cpu: bool,
    pub intel_epo_conflict_warning: Option<String>,

    // GPU Power Limit (1 W precision)
    pub gpu_limits_supported: bool,
    pub apply_gpu_limits: bool,
    pub on_battery: bool,
    pub gpu_power_cap: SettingSliderRow,
    pub gpu_override_warning: Option<String>,

    // GPU Mode / DDS Mux
    pub gpu_mux_supported: bool,
    pub selected_gpu_tile: GpuModeTile,

    // Collapsible Global Tuning Settings
    pub tuning_settings_expanded: bool,
    pub intel_epo_supported: bool,
    pub intel_epo_blocking: bool,
    pub intel_epo_ownership_enabled: bool,
    pub intel_epo_override_stale: bool,
    pub intel_epo_status_text: String,
    pub thermal_limit_supported: bool,
    pub thermal_limit_editor: CpuThermalLimitEditor,
    /// Hydrated live/factory PROCHOT activation temperature (`None` -> `—`).
    pub thermal_limit_prochot_celsius: Option<i32>,
    /// Hydrated CPU Tj-Max temperature (`None` -> `—`).
    pub thermal_limit_tj_max_celsius: Option<i32>,
    pub adapter_preset_watts: Vec<u32>,
    pub adapter_power_limit_slider: SettingSliderRow,
    pub adapter_power_limit_status: String,
    pub supports_coolboost: bool,
    pub coolboost_enabled: bool,

    pub verification_text: Option<String>,
    boost_open: bool,
    last_popup_boost: bool,
    pressed: Option<TuningHit>,
    hover: Option<TuningHit>,
    tooltip_motion: TooltipMotionState,
    last_warning_tip: Option<u64>,
    focus: Option<TuningSlider>,
    original_watts: Option<u32>,
    thermal_slider: SettingSliderRow,
    scroll_y: f32,
    motion: MotionEngine,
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

        let mut tau_slider =
            SettingSliderRow::new("Tau", 0.0, (TAU_SLIDER_STEPS.len() - 1) as f64, 0.0);
        tau_slider.small_change = 1.0;
        tau_slider.large_change = 1.0;
        tau_slider.drag_snap_step = 1.0;
        tau_slider.step_increment = 1.0;
        tau_slider.unit = "s".to_string();
        tau_slider.automation_id = "Tuning.SliderTau".to_string();

        let mut p_core_max_freq = CpuFrequencySliderRow::new("", "");
        p_core_max_freq.slider.automation_id = "Tuning.RowPCoreMaxFrequency".to_string();
        let mut e_core_max_freq = CpuFrequencySliderRow::new("", "");
        e_core_max_freq.slider.automation_id = "Tuning.RowECoreMaxFrequency".to_string();

        // GPU power cap: 5 W drag snap (matching CPU PL1/PL2), 1 W stepper/keyboard precision.
        let mut gpu_power_cap = SettingSliderRow::new(
            "",
            f64::from(USER_PL_MIN_WATTS),
            175.0,
            f64::from(DEFAULT_GPU_POWER_CAP_WATTS),
        );
        gpu_power_cap.small_change = 1.0;
        gpu_power_cap.large_change = 5.0;
        gpu_power_cap.drag_snap_step = 5.0;
        gpu_power_cap.step_increment = 1.0;
        gpu_power_cap.show_stepper = true;
        gpu_power_cap.allow_numeric_input = true;
        gpu_power_cap.unit = "W".to_string();
        gpu_power_cap.automation_id = "Tuning.RowGpuPowerCap".to_string();

        let adapter_preset_watts = vec![180, 230, 330];
        let mut adapter_power_limit_slider = SettingSliderRow::new(
            "",
            0.0,
            adapter_preset_watts.len().saturating_sub(1) as f64,
            0.0,
        );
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
            embedded: false,
            fan_height: Default::default(),
            game: None,
            selected_mode: PowerMode::Balanced,
            available_modes: PowerMode::ALL.to_vec(),
            hardware_tuning_enabled: true,
            unsaved_draft: false,
            mode_dropdown,
            windows_power_mode_supported: true,
            apply_windows_power_mode: true,
            windows_power_mode: WindowsPowerModeChoice::Balanced,
            last_windows_choices: std::cell::Cell::new(None),
            cpu_boost_supported: true,
            apply_cpu_boost: false,
            cpu_boost_mode: None,
            cpu_limits_supported: true,
            apply_cpu_limits: false,
            pl1_row,
            pl2_row,
            tau_slider,
            tau_stops: TAU_SLIDER_STEPS.iter().map(|&t| t as u32).collect(),
            factory_tau: [None; 5],
            tau_selected: false,
            factory_pl1_readout_watts: None,
            factory_pl2_readout_watts: None,
            factory_pl_by_mode: [(None, None); 5],
            cpu_policy_supported: true,
            apply_cpu_policy: false,
            p_core_max_freq,
            e_core_max_freq,
            frequency_baselines: [FrequencyBaseline::default(); 2],
            frequency_caps: [None; 2],
            hybrid_cpu: true,
            intel_epo_conflict_warning: None,
            gpu_limits_supported: true,
            apply_gpu_limits: false,
            on_battery: false,
            gpu_power_cap,
            gpu_override_warning: None,
            gpu_mux_supported: true,
            selected_gpu_tile: GpuModeTile::Auto,
            tuning_settings_expanded: false,
            intel_epo_supported: false,
            intel_epo_blocking: false,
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
            thermal_limit_prochot_celsius: None,
            thermal_limit_tj_max_celsius: None,
            adapter_preset_watts,
            adapter_power_limit_slider,
            adapter_power_limit_status: String::new(),
            supports_coolboost: false,
            coolboost_enabled: false,
            verification_text: None,
            boost_open: false,
            last_popup_boost: false,
            pressed: None,
            hover: None,
            tooltip_motion: TooltipMotionState::new(NODE_TUNING_TOOLTIP),
            last_warning_tip: None,
            focus: None,
            original_watts: None,
            thermal_slider: {
                let mut slider = SettingSliderRow::new("", 70.0, 105.0, 100.0);
                slider.drag_snap_step = 1.0;
                slider
            },
            scroll_y: 0.0,
            motion: MotionEngine::default(),
            pending_actions: Vec::new(),
        };
        view.refresh_frequency_rows();
        view.sync_locale(&HwViewContext::default());
        view
    }

    /// Hydrates probed P/E limits and the Windows or Intel EPO baselines.
    pub fn set_cpu_frequency_baselines(
        &mut self,
        p_core: FrequencyBaseline,
        e_core: FrequencyBaseline,
    ) {
        self.frequency_baselines = [p_core, e_core];
        self.refresh_frequency_rows();
    }

    /// Hydrates the saved mode caps (`None` follows the baseline, `Some(0)` = Unlimited).
    pub fn set_cpu_frequency_caps(&mut self, p_core: Option<u32>, e_core: Option<u32>) {
        self.frequency_caps = [p_core, e_core];
        self.refresh_frequency_rows();
    }

    pub fn cpu_frequency_caps(&self) -> [Option<u32>; 2] {
        self.frequency_caps
    }

    fn frequency_row(&self, core: usize) -> &CpuFrequencySliderRow {
        if core == 0 {
            &self.p_core_max_freq
        } else {
            &self.e_core_max_freq
        }
    }

    fn resolve_frequency(&self, core: usize) -> ResolvedFrequency {
        let baseline = &self.frequency_baselines[core];
        match self.game.as_deref() {
            Some(game) => {
                let t = game.edit.tuning;
                let mode = game.modes[power_mode_to_index(t.mode)];
                let pick = |o: crate::game_tuning::Overrides| {
                    if core == 0 { o.p_core } else { o.e_core }
                };
                frequency::resolve_game(
                    baseline,
                    pick(mode).filter(|_| mode.frequency),
                    pick(t.overrides),
                )
            }
            None => frequency::resolve_mode(baseline, self.frequency_caps[core]),
        }
    }

    fn refresh_frequency_rows(&mut self) {
        for core in 0..2 {
            let resolved = self.resolve_frequency(core);
            let baseline = self.frequency_baselines[core];
            let row = if core == 0 {
                &mut self.p_core_max_freq
            } else {
                &mut self.e_core_max_freq
            };
            row.slider.is_overridden = resolved.is_overridden;
            if !row.slider.debounce.is_drag_active() {
                row.set_range_and_mhz(
                    baseline.hardware_min_mhz,
                    baseline.hardware_max_mhz,
                    resolved.display_mhz,
                );
            }
        }
    }

    /// Converts a committed slider position into the saved cap, clearing it when it
    /// matches a static inherited value.
    fn frequency_cap_for(&self, core: usize, value: f64) -> Option<u32> {
        let mhz = self.frequency_row(core).mhz_at(value);
        frequency_override(mhz, self.resolve_frequency(core).auto_clear_mhz)
    }

    fn p_core_title_key(&self) -> StringKey {
        if self.hybrid_cpu {
            StringKey::PCore_Max_Frequency
        } else {
            StringKey::Max_Frequency
        }
    }

    pub fn set_available_modes(&mut self, modes: Vec<PowerMode>) {
        if modes.is_empty() || self.available_modes == modes {
            return;
        }
        self.mode_dropdown.popup_open = false;
        if !modes.contains(&self.selected_mode) {
            self.selected_mode = modes[0];
        }
        self.available_modes = modes;
        self.mode_dropdown.selected_index = self.selector_index(self.selected_mode);
        self.mode_dropdown.items = Vec::new();
    }

    fn selector_index(&self, mode: PowerMode) -> usize {
        self.available_modes
            .iter()
            .position(|&m| m == mode)
            .unwrap_or(0)
    }

    pub fn select_mode_index(&mut self, index: usize) {
        let Some(&mode) = self.available_modes.get(index) else {
            return;
        };
        self.selected_mode = mode;
        self.unsaved_draft = false;
        self.mode_dropdown.selected_index = index;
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
        if self.pl1_row.watts.is_none() && self.factory_pl1_readout_watts.is_some() {
            let (val, _) = self.effective_pl_display(false);
            self.pl1_row.slider.set_value_from_code(val);
        }
        let next = self.pl1_row.slider.step_by(direction, now, true)?.round() as u32;
        self.pl1_row.watts = Some(next);
        Some(next)
    }

    /// Steps PL2 by ±1 W (keyboard/stepper precision).
    pub fn step_pl2(&mut self, direction: i32, now: Instant) -> Option<u32> {
        if self.pl2_row.watts.is_none() && self.factory_pl2_readout_watts.is_some() {
            let (val, _) = self.effective_pl_display(true);
            self.pl2_row.slider.set_value_from_code(val);
        }
        let next = self.pl2_row.slider.step_by(direction, now, true)?.round() as u32;
        self.pl2_row.watts = Some(next);
        Some(next)
    }

    /// Sets GPU power-limit slider bounds from verified VBIOS/NVPCF discovery state.
    /// Falls back to `DEFAULT_UNPROBED_GPU_MAX_WATTS` when the range has not been probed yet
    /// so the slider does not collapse to a stuck `5 W` floor.
    pub fn set_gpu_power_cap_range(
        &mut self,
        min_watts: Option<u32>,
        max_watts: Option<u32>,
        saved_watts: Option<u32>,
    ) {
        let lo = min_watts.unwrap_or(USER_PL_MIN_WATTS as u32).max(1);
        let fallback_hi = crate::tuning_view_state::DEFAULT_UNPROBED_GPU_MAX_WATTS;
        let hi = max_watts
            .unwrap_or_else(|| saved_watts.unwrap_or(fallback_hi).max(fallback_hi))
            .max(lo);
        self.gpu_power_cap.min = f64::from(lo);
        self.gpu_power_cap.max = f64::from(hi);
        let target = saved_watts.unwrap_or(hi).clamp(lo, hi);
        if !self.gpu_power_cap.debounce.is_drag_active() {
            self.gpu_power_cap.set_value_from_code(f64::from(target));
        }
    }

    /// Battery blocks GPU power caps, so the control stays visible but locked there.
    fn gpu_limits_editable(&self) -> bool {
        self.gpu_limits_supported && !self.on_battery
    }

    fn gpu_warning(&self, ctx: &HwViewContext) -> Option<String> {
        if self.gpu_limits_supported && !self.gpu_limits_editable() {
            return Some(
                ctx.tr(StringKey::GPU_power_limit_control_is_unavailable_on_battery)
                    .to_string(),
            );
        }
        self.gpu_override_warning.clone()
    }

    /// Steps GPU power cap by ±1 W (draft-only until footer Save).
    pub fn step_gpu_power_cap(&mut self, direction: i32, now: Instant) -> Option<u32> {
        if !self.hardware_tuning_enabled || !self.gpu_limits_editable() || !self.apply_gpu_limits {
            return None;
        }
        let next = self.gpu_power_cap.step_by(direction, now, true)?.round() as u32;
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

    /// Returns `(slider_value, display_text)` matching what both rendering and UIA should
    /// expose: manual override when set, otherwise the factory readout clamped to the track.
    fn effective_pl_display(&self, is_pl2: bool) -> (f64, String) {
        let (row, factory) = if is_pl2 {
            (&self.pl2_row, self.factory_pl2_readout_watts)
        } else {
            (&self.pl1_row, self.factory_pl1_readout_watts)
        };
        match (row.watts, factory) {
            (Some(_), _) => (row.slider.draft_value, row.display_text()),
            (None, Some(fw)) => (
                f64::from(fw.clamp(
                    CpuPowerLimitSliderRow::MIN_WATTS as i32,
                    CpuPowerLimitSliderRow::MAX_WATTS as i32,
                )),
                format!("{fw} W"),
            ),
            (None, None) => (row.slider.draft_value, row.display_text()),
        }
    }

    pub fn set_factory_tau(&mut self, defaults: [Option<u32>; 5]) {
        if self.factory_tau == defaults {
            return;
        }
        self.factory_tau = defaults;
        if !self.tau_slider.debounce.is_drag_active() {
            self.set_tau_seconds(self.selected_tau());
        }
    }

    pub fn set_tau_seconds(&mut self, saved: Option<u32>) {
        let max = INFINITE_TAU_SLIDER_VALUE as u32;
        let factory =
            self.factory_tau[power_mode_to_index(self.selected_mode)].filter(|&s| s <= max);
        let selected = saved.filter(|&s| s <= max).or(factory);
        self.tau_selected = selected.is_some();
        self.tau_stops.clear();
        self.tau_stops
            .extend(TAU_SLIDER_STEPS.iter().map(|&s| s as u32));
        for seconds in [factory, selected].into_iter().flatten() {
            if let Err(index) = self.tau_stops.binary_search(&seconds) {
                self.tau_stops.insert(index, seconds);
            }
        }
        self.tau_slider.max = (self.tau_stops.len() - 1) as f64;
        let index = self
            .tau_stops
            .partition_point(|&s| s < selected.unwrap_or(0));
        self.tau_slider.set_value_from_code(index as f64);
    }

    fn selected_tau(&self) -> Option<u32> {
        (self.tau_selected || self.tau_slider.debounce.is_drag_active())
            .then(|| self.tau_seconds())
            .filter(|&s| s > 0)
    }

    fn tau_label(&self, ctx: &HwViewContext) -> String {
        self.selected_tau()
            .map_or_else(|| ctx.tr(StringKey::Off).to_owned(), |s| format_tau(s, ctx))
    }

    pub fn tau_seconds(&self) -> u32 {
        self.tau_stops[(self.tau_slider.draft_value.round() as usize).min(self.tau_stops.len() - 1)]
    }

    pub fn set_adapter_presets(&mut self, presets: Vec<u32>, active_watts: Option<u32>) {
        self.adapter_preset_watts = presets;
        if self.adapter_preset_watts.is_empty() {
            self.adapter_power_limit_slider.state.disabled = true;
            self.adapter_power_limit_slider.min = 0.0;
            self.adapter_power_limit_slider.max = 0.0;
            self.adapter_power_limit_slider.set_value_from_code(0.0);
        } else {
            let max_idx = self.adapter_preset_watts.len() - 1;
            let idx = active_watts
                .and_then(|w| self.adapter_preset_watts.iter().position(|&p| p == w))
                .unwrap_or(0);
            self.adapter_power_limit_slider.min = 0.0;
            self.adapter_power_limit_slider.max = max_idx as f64;
            self.adapter_power_limit_slider.state.disabled = false;
            self.adapter_power_limit_slider
                .set_value_from_code(idx as f64);
        }
    }

    pub fn adapter_power_limit_label(&self) -> String {
        let idx = self.adapter_power_limit_slider.draft_value.round() as usize;
        self.adapter_preset_watts
            .get(idx)
            .map(|w| format!("{w} W"))
            .unwrap_or_else(|| preysense_i18n::EM_DASH.to_owned())
    }

    /// Updates reduced-motion preference; when enabled, all reveal/popup tracks snap
    /// immediately with zero active timers.
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.motion
            .set_animations_allowed(animations_allowed_for(reduced));
    }

    /// Hydrates PROCHOT thermal-limit status, slider bounds, and live PROCHOT/Tj-Max readouts.
    pub fn set_thermal_limit_status(
        &mut self,
        status: CpuThermalLimitStatus,
        effective_prochot_celsius: Option<i32>,
    ) {
        self.thermal_limit_supported =
            status.tj_max_celsius.is_some() || effective_prochot_celsius.is_some();
        self.thermal_limit_tj_max_celsius = status.tj_max_celsius;
        self.thermal_limit_prochot_celsius = effective_prochot_celsius
            .or(status.target_celsius)
            .or(status.factory_celsius);
        let max_c = status
            .tj_max_celsius
            .unwrap_or(PROCHOT_FALLBACK_MAX_CELSIUS)
            .max(status.minimum_celsius);
        self.thermal_slider.min = f64::from(status.minimum_celsius);
        self.thermal_slider.max = f64::from(max_c);
        let dragging = self.thermal_slider.debounce.is_drag_active();
        self.thermal_limit_editor
            .apply_status_preserving_draft(status, dragging);
        if !dragging {
            self.thermal_slider.set_value_from_code(f64::from(
                self.thermal_limit_editor.ui_state().draft_target_c,
            ));
        }
    }

    #[cfg(test)]
    fn active_thermal_limit_text(&self) -> String {
        self.thermal_limit_prochot_celsius
            .map(|c| format!("{c} °C"))
            .unwrap_or_else(|| preysense_i18n::EM_DASH.to_string())
    }

    fn tj_max_label(&self, ctx: &HwViewContext) -> String {
        let tj_max_str = self
            .thermal_limit_tj_max_celsius
            .map(|c| format!("{c} °C"))
            .unwrap_or_else(|| preysense_i18n::EM_DASH.to_string());
        preysense_i18n::format_key(
            ctx.locale,
            StringKey::CPU_Thermal_Limit_Tj_Max_0,
            &[&tj_max_str],
        )
    }

    /// Toggles per-mode PROCHOT override; persisted and applied by footer Save.
    pub fn set_prochot_enabled(&mut self, checked: bool) {
        if !self.thermal_limit_supported {
            return;
        }
        let prev_expanded = self.thermal_limit_editor.ui_state().details_expanded;
        let _ = self.thermal_limit_editor.set_toggle(checked);
        let next_expanded = self.thermal_limit_editor.ui_state().details_expanded;
        if prev_expanded != next_expanded {
            self.motion
                .trigger_content_reveal(NODE_PROCHOT_REVEAL, next_expanded, Instant::now());
        }
        self.unsaved_draft = true;
    }

    pub fn set_prochot_draft_celsius(&mut self, celsius: i32) {
        if !self.thermal_limit_supported {
            return;
        }
        self.thermal_limit_editor.set_target_draft(celsius);
        self.unsaved_draft = true;
    }

    pub fn click_reset(&mut self) {
        if !self.hardware_tuning_enabled {
            return;
        }
        self.unsaved_draft = false;
        self.pending_actions
            .push(HwViewAction::ResetTuningProfile(self.selected_mode));
    }

    pub fn click_save(&mut self) {
        if !self.hardware_tuning_enabled {
            return;
        }
        self.unsaved_draft = false;
        let win_mode = match self.windows_power_mode {
            WindowsPowerModeChoice::BestPowerEfficiency => 0,
            WindowsPowerModeChoice::Balanced => 1,
            WindowsPowerModeChoice::BestPerformance => 2,
        };
        let prochot_ui = self.thermal_limit_editor.ui_state();
        self.pending_actions.push(HwViewAction::SaveTuningProfile {
            mode: self.selected_mode,
            apply_windows_power_mode: self.apply_windows_power_mode,
            windows_power_mode: win_mode,
            apply_cpu_boost: self.apply_cpu_boost,
            cpu_boost_mode: if self.apply_cpu_boost {
                Some(self.cpu_boost_mode.unwrap_or(1))
            } else {
                self.cpu_boost_mode
            },
            apply_cpu_limits: self.apply_cpu_limits,
            pl1_watts: self.pl1_row.watts.map(|w| w as i32),
            pl2_watts: self.pl2_row.watts.map(|w| w as i32),
            tau_seconds: self.selected_tau(),
            apply_cpu_thermal_limit: self.thermal_limit_supported && prochot_ui.toggle_checked,
            cpu_thermal_limit_celsius: (self.thermal_limit_supported && prochot_ui.toggle_checked)
                .then_some(prochot_ui.draft_target_c),
            apply_cpu_processor_policy: self.apply_cpu_policy,
            p_core_max_mhz: self.frequency_caps[0],
            e_core_max_mhz: self.frequency_caps[1],
            apply_gpu_limits: self.apply_gpu_limits,
            gpu_power_cap_watts: self
                .apply_gpu_limits
                .then_some(self.gpu_power_cap.draft_value.round() as u32),
        });
    }

    pub(super) fn footer_surface(&self, ctx: &HwViewContext) -> WindowFooterSurface {
        if let Some(game) = &self.game {
            let mut save = Button::primary(ctx.tr(StringKey::Save_To_Game_Profile));
            save.icon_key = Some("Lucide.Save");
            save.automation_id = "QuickGaming.Save".into();
            save.state.disabled = !ctx.can_write_hardware || game.edit.tuning == game.saved;
            save.state.hovered = !save.state.disabled && self.hover == Some(TuningHit::Footer(0));
            save.state.pressed = !save.state.disabled && self.pressed == Some(TuningHit::Footer(0));
            return WindowFooterSurface {
                buttons: vec![save],
            };
        }
        let mut reset = Button::new(ctx.tr(StringKey::Reset), ButtonVariant::Standard);
        reset.automation_id = "Tuning.BtnReset".to_string();
        reset.state.disabled = !self.hardware_tuning_enabled;

        let mut save = Button::primary(ctx.tr(StringKey::Save));
        save.automation_id = "Tuning.BtnSave".to_string();
        save.state.disabled = !self.hardware_tuning_enabled;

        let mut buttons = vec![reset, save];
        for (i, button) in buttons.iter_mut().enumerate() {
            button.state.disabled |= !ctx.can_write_hardware;
            let disabled = button.state.disabled;
            button.state.hovered = !disabled && self.hover == Some(TuningHit::Footer(i));
            button.state.pressed = !disabled && self.pressed == Some(TuningHit::Footer(i));
        }
        WindowFooterSurface { buttons }
    }

    pub fn sync_locale(&mut self, ctx: &HwViewContext) {
        self.mode_dropdown.selected_index = self.selector_index(self.selected_mode);
        self.mode_dropdown.title = ctx.tr(StringKey::Performance_Mode).to_string();
        self.mode_dropdown.items = self
            .available_modes
            .iter()
            .map(|&m| power_mode_label(m, ctx).to_string())
            .collect();
        self.pl1_row.slider.title = ctx.tr(StringKey::Sustained_Long_Power_PL1).to_string();
        self.pl2_row.slider.title = ctx.tr(StringKey::Burst_Peak_Power_PL2).to_string();
        self.tau_slider.title = ctx.tr(StringKey::Turbo_Time_Limit_Tau).to_string();
        self.p_core_max_freq.slider.title = ctx.tr(self.p_core_title_key()).to_string();
        self.e_core_max_freq.slider.title = ctx.tr(StringKey::ECore_Max_Frequency).to_string();
        for row in [&mut self.p_core_max_freq, &mut self.e_core_max_freq] {
            row.slider.max_value_text = Some(ctx.tr(StringKey::Frequency_Unlimited).to_string());
        }
        self.gpu_power_cap.title = ctx.tr(StringKey::Power_Limit).to_string();
        self.adapter_power_limit_slider.title =
            ctx.tr(StringKey::AC_Adapter_Power_Limit).to_string();
    }

    fn reveal_for(&self, node_id: u64, expanded: bool, animated: bool) -> f32 {
        if animated {
            self.motion.reveal_progress(node_id, expanded)
        } else if expanded {
            1.0
        } else {
            0.0
        }
    }

    fn windows_power_mode_card_height_for(&self, animated: bool) -> f32 {
        if !self.windows_power_mode_supported {
            return 0.0;
        }
        let mut stack = CardSectionStack::new();
        let body =
            50.0 * self.reveal_for(NODE_WINDOWS_REVEAL, self.apply_windows_power_mode, animated);
        stack.push(SpacingTokens::SETTING_HEADER_HEIGHT, body);
        stack.total_height()
    }

    fn windows_power_mode_card_height(&self) -> f32 {
        self.windows_power_mode_card_height_for(false)
    }

    fn cpu_card_geometry(&self, animated: bool) -> CpuCardGeometry {
        let header_h = SpacingTokens::SETTING_HEADER_HEIGHT;
        let mut stack = CardSectionStack::new();

        let boost_body = if self.cpu_boost_supported {
            50.0 * self.reveal_for(NODE_BOOST_REVEAL, self.apply_cpu_boost, animated)
        } else {
            0.0
        };
        let boost_y = if self.cpu_boost_supported {
            stack.push(header_h, boost_body)
        } else {
            0.0
        };

        let limits_body = if self.cpu_limits_supported {
            180.0 * self.reveal_for(NODE_LIMITS_REVEAL, self.apply_cpu_limits, animated)
        } else {
            0.0
        };
        let limits_y = if self.cpu_limits_supported {
            stack.push(header_h, limits_body)
        } else {
            0.0
        };

        let thermal_show = self.thermal_limit_supported;
        let thermal_body = if thermal_show {
            self.prochot_body_height_for(animated)
        } else {
            0.0
        };
        let thermal_y = if thermal_show {
            stack.push(header_h, thermal_body)
        } else {
            0.0
        };

        let policy_body = if self.cpu_policy_supported {
            let full = if self.hybrid_cpu { 122.0 } else { 66.0 };
            full * self.reveal_for(NODE_POLICY_REVEAL, self.apply_cpu_policy, animated)
        } else {
            0.0
        };
        let policy_y = if self.cpu_policy_supported {
            stack.push(header_h, policy_body)
        } else {
            0.0
        };

        CpuCardGeometry {
            height: stack.total_height(),
            boost_y,
            boost_body,
            limits_y,
            limits_body,
            thermal_show,
            thermal_y,
            thermal_body,
            policy_y,
            policy_body,
        }
    }

    fn cpu_card_height_for(&self, animated: bool) -> f32 {
        self.cpu_card_geometry(animated).height
    }

    fn cpu_card_height(&self) -> f32 {
        self.cpu_card_height_for(false)
    }

    fn gpu_card_height_for(&self, animated: bool) -> f32 {
        if !self.gpu_limits_supported {
            return 0.0;
        }
        let mut stack = CardSectionStack::new();
        let body = 66.0 * self.reveal_for(NODE_GPU_REVEAL, self.apply_gpu_limits, animated);
        stack.push(SpacingTokens::SETTING_HEADER_HEIGHT, body);
        stack.total_height()
    }

    fn gpu_card_height(&self) -> f32 {
        self.gpu_card_height_for(false)
    }

    fn epo_row_height(&self) -> f32 {
        if self.intel_epo_status_text.is_empty() {
            38.0
        } else {
            52.0
        }
    }

    fn prochot_body_height_for(&self, animated: bool) -> f32 {
        if !self.thermal_limit_supported {
            return 0.0;
        }
        let prochot_p = self.reveal_for(
            NODE_PROCHOT_REVEAL,
            self.thermal_limit_editor.ui_state().details_expanded,
            animated,
        );
        66.0 * prochot_p
    }

    fn global_tuning_body_height(&self, _animated: bool) -> f32 {
        let mut body = if self.adapter_preset_watts.is_empty() {
            0.0
        } else {
            68.0
        };
        if self.intel_epo_supported {
            body += self.epo_row_height();
        }
        if self.supports_coolboost {
            body += 38.0;
        }
        body
    }

    fn global_tuning_card_height_for(&self, animated: bool) -> f32 {
        if let Some(game) = &self.game {
            return if game.edit.tuning.overrides.fans.is_some() {
                98.0
            } else {
                48.0
            };
        }
        if self.embedded {
            return 0.0;
        }
        let p = self.reveal_for(
            NODE_SETTINGS_REVEAL,
            self.tuning_settings_expanded,
            animated,
        );
        44.0 + self.global_tuning_body_height(animated) * p
    }

    fn global_tuning_card_height(&self) -> f32 {
        self.global_tuning_card_height_for(false)
    }

    const BOOST_WIDTH: f32 = 220.0;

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
        let mode_card = card(if self.embedded { 0.0 } else { 54.0 });
        let mode = mode_card.inset(preysense_ui::dpi::Thickness::uniform(pad));
        let windows_card = card(self.windows_power_mode_card_height_for(true));
        let windows = card_row(windows_card, pad, 24.0);
        let windows_choices = card_row(windows_card, pad + 36.0, 38.0);
        let header_h = SpacingTokens::SETTING_HEADER_HEIGHT;
        let cpu_geo = self.cpu_card_geometry(true);
        let cpu = card(cpu_geo.height);
        let boost = card_row(cpu, cpu_geo.boost_y, header_h);
        let boost_mode = card_row(cpu, cpu_geo.boost_y + 38.0, 34.0);
        let limits_y = cpu_geo.limits_y;
        let limits = card_row(cpu, limits_y, header_h);
        let thermal_show = cpu_geo.thermal_show;
        let thermal_y = cpu_geo.thermal_y;
        let thermal = if thermal_show {
            card_row(cpu, thermal_y, header_h)
        } else {
            DipRect::ZERO
        };
        let thermal_track = card_row(cpu, thermal_y + 60.0, 30.0);
        let policy_y = cpu_geo.policy_y;
        let policy = card_row(cpu, policy_y, header_h);
        let gpu_card = card(self.gpu_card_height_for(true));
        let gpu = card_row(gpu_card, pad, header_h);
        let fan_controls = card(self.fan_height.get());
        let settings = card(self.global_tuning_card_height_for(true));
        let heading = DipRect::new(settings.x, settings.y, settings.width, 44.0);
        let mut cur_y = 44.0;
        let epo = card_row(settings, cur_y + 6.0, 26.0);
        if self.intel_epo_supported {
            cur_y += self.epo_row_height();
        }
        let adapter_y = cur_y;
        let adapter_track = if self.adapter_preset_watts.is_empty() {
            DipRect::ZERO
        } else {
            cur_y += 68.0;
            card_row(settings, adapter_y + 26.0, 30.0)
        };
        let coolboost = if self.supports_coolboost {
            card_row(settings, cur_y + 6.0, 26.0)
        } else {
            DipRect::ZERO
        };
        let tracks = [
            (Pl1, card_row(cpu, limits_y + 60.0, 30.0)),
            (Pl2, card_row(cpu, limits_y + 116.0, 30.0)),
            (Tau, card_row(cpu, limits_y + 172.0, 30.0)),
            (PCore, card_row(cpu, policy_y + 60.0, 30.0)),
            (ECore, card_row(cpu, policy_y + 116.0, 30.0)),
            (Gpu, card_row(gpu_card, pad + 60.0, 30.0)),
            (Thermal, thermal_track),
            (Adapter, adapter_track),
        ];
        // Reuse the same partially revealed regions for drawing, pointer input and UIA.
        let reveal_clip = |card: DipRect, row: DipRect, height: f32| {
            DipRect::new(card.x, row.bottom() + 4.0, card.width, height)
                .intersect(card)
                .unwrap_or(DipRect::ZERO)
        };
        TuningLayout {
            fan_controls,
            profile: Self::game_switch(bounds),
            viewport,
            mode_card,
            mode,
            windows_card,
            windows,
            windows_choices,
            cpu,
            boost,
            boost_mode,
            boost_clip: reveal_clip(cpu, boost, cpu_geo.boost_body),
            limits,
            limits_clip: reveal_clip(cpu, limits, cpu_geo.limits_body),
            policy,
            policy_clip: reveal_clip(cpu, policy, cpu_geo.policy_body),
            gpu_card,
            gpu,
            settings,
            heading,
            epo,
            thermal,
            thermal_clip: reveal_clip(cpu, thermal, cpu_geo.thermal_body),
            coolboost,
            tracks,
        }
    }

    pub(super) fn fan_slots(&self, bounds: DipRect, right: DipRect) -> super::fan_curve::FanSlots {
        let l = self.layout(bounds);
        super::fan_curve::FanSlots {
            controls: l.fan_controls,
            clip: l.viewport.rect,
            right,
        }
    }

    pub(super) fn has_dropdown(&self) -> bool {
        self.boost_open || self.mode_dropdown.popup_open
    }

    fn popup(&self, l: &TuningLayout) -> Option<DropdownPopup> {
        let (anchor, count) = if self.mode_dropdown.popup_open {
            (
                combo_rect(l.mode, self.mode_dropdown.min_dropdown_width),
                self.available_modes.len(),
            )
        } else if self.boost_open && self.cpu_boost_supported && self.apply_cpu_boost {
            (
                combo_rect(l.boost_mode, Self::BOOST_WIDTH),
                super::common::CPU_BOOST_MODE_KEYS.len(),
            )
        } else {
            return None;
        };
        Some(DropdownPopup::new(anchor, l.viewport.rect, count))
    }

    fn dismiss_popup(&mut self) -> bool {
        let now = Instant::now();
        let mode_was = self.mode_dropdown.popup_open;
        let boost_was = self.boost_open;
        if mode_was {
            self.last_popup_boost = false;
            self.motion.trigger_popup_open(NODE_MODE_POPUP, false, now);
        }
        if boost_was {
            self.last_popup_boost = true;
            self.motion.trigger_popup_open(NODE_BOOST_POPUP, false, now);
        }
        self.mode_dropdown.popup_open = false;
        self.boost_open = false;
        self.hover = None;
        mode_was || boost_was
    }

    fn hit(&self, pt: DipPoint, l: &TuningLayout, ctx: &HwViewContext) -> Option<TuningHit> {
        use TuningHit::*;
        let enabled = self.hardware_tuning_enabled && ctx.can_write_hardware;
        if let Some(popup) = self.popup(l) {
            return popup.hit(pt).filter(|_| enabled).map(Item);
        }
        if let Some(game) = &self.game {
            if !ctx.can_write_hardware {
                return None;
            }
            if switch_rect(l.profile).contains(pt) {
                return Some(Profile);
            }
            if l.viewport.footer.contains(pt) {
                return (game.edit.tuning != game.saved
                    && self.footer_surface(ctx).action_rects(l.viewport.footer)[0].contains(pt))
                .then_some(Footer(0));
            }
            if enabled && l.viewport.rect.contains(pt) && l.settings.contains(pt) {
                if switch_rect(card_row(l.settings, 12.0, 24.0)).contains(pt) {
                    return Some(FanOverride);
                }
                if game.edit.tuning.overrides.fans.is_some() {
                    return segment_at(card_row(l.settings, 48.0, 38.0), 3, pt).map(FanChoice);
                }
            }
        }
        if !self.embedded && enabled && l.viewport.footer.contains(pt) {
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
        if self.cpu_policy_supported
            && self.intel_epo_conflict_warning.is_some()
            && policy_warning_rect(l.policy).contains(pt)
        {
            return Some(PolicyWarning);
        }
        if self.gpu_limits_supported
            && self.gpu_warning(ctx).is_some()
            && policy_warning_rect(l.gpu).contains(pt)
        {
            return Some(GpuWarning);
        }
        if self.game.is_none() && l.heading.contains(pt) {
            return Some(Settings);
        }
        if !enabled {
            return None;
        }
        if !self.embedded
            && !self.mode_dropdown.state.disabled
            && combo_rect(l.mode, self.mode_dropdown.min_dropdown_width).contains(pt)
        {
            return Some(Mode);
        }
        if self.windows_power_mode_supported
            && self.apply_windows_power_mode
            && l.windows_card.contains(pt)
            && let Some(i) = segment_at(l.windows_choices, 3, pt)
        {
            return Some(WindowsChoice(i));
        }
        if self.cpu_boost_supported
            && self.apply_cpu_boost
            && l.boost_clip.contains(pt)
            && combo_rect(l.boost_mode, Self::BOOST_WIDTH).contains(pt)
        {
            return Some(BoostMode);
        }
        let policy_blocked = self.intel_epo_blocking;
        let settings_vis = !self.embedded && self.game.is_none() && self.tuning_settings_expanded;
        let thermal = self.thermal_limit_supported
            && self.thermal_limit_editor.can_set();
        for (visible, row, target) in [
            (self.windows_power_mode_supported, l.windows, Windows),
            (self.cpu_boost_supported, l.boost, Boost),
            (self.cpu_limits_supported, l.limits, Limits),
            (thermal, l.thermal, Thermal),
            (
                self.cpu_policy_supported && !policy_blocked,
                l.policy,
                Policy,
            ),
            (self.gpu_limits_editable(), l.gpu, Gpu),
            (
                settings_vis && self.intel_epo_supported && l.settings.contains(pt),
                l.epo,
                Epo,
            ),
            (
                settings_vis && self.supports_coolboost && l.settings.contains(pt),
                l.coolboost,
                CoolBoost,
            ),
        ] {
            if visible && switch_rect(row).contains(pt) {
                return Some(target);
            }
        }
        l.tracks
            .iter()
            .find(|(id, r)| {
                r.contains(pt) && self.slider_enabled(*id) && l.visible_track(*id).contains(pt)
            })
            .map(|(id, _)| Slider(*id))
    }

    fn activate(&mut self, hit: TuningHit) {
        use TuningHit::*;
        if self.game.is_some() && !matches!(hit, Mode | BoostMode) {
            self.game_action(hit);
            return;
        }
        let now = Instant::now();
        match hit {
            Mode => {
                if self.boost_open {
                    self.motion.trigger_popup_open(NODE_BOOST_POPUP, false, now);
                }
                self.boost_open = false;
                self.last_popup_boost = false;
                self.mode_dropdown.popup_open = true;
                self.motion.trigger_popup_open(NODE_MODE_POPUP, true, now);
            }
            BoostMode => {
                if self.mode_dropdown.popup_open {
                    self.motion.trigger_popup_open(NODE_MODE_POPUP, false, now);
                }
                self.mode_dropdown.popup_open = false;
                self.last_popup_boost = true;
                self.boost_open = true;
                self.motion.trigger_popup_open(NODE_BOOST_POPUP, true, now);
            }
            Item(i) => {
                if self.boost_open {
                    self.cpu_boost_mode = Some(i as u8);
                    self.unsaved_draft = true;
                } else if let Some(&mode) = self.available_modes.get(i)
                    && self.selected_mode != mode
                {
                    self.select_mode_index(i);
                }
                self.dismiss_popup();
            }
            Windows => {
                let prev = self.apply_windows_power_mode;
                let next = !prev;
                self.apply_windows_power_mode = next;
                self.unsaved_draft = true;
                self.motion
                    .trigger_switch_progress(NODE_TUNING_WINDOWS_SW, prev, next, now);
                self.motion
                    .trigger_content_reveal(NODE_WINDOWS_REVEAL, next, now);
            }
            WindowsChoice(i) => {
                self.windows_power_mode = [
                    WindowsPowerModeChoice::BestPowerEfficiency,
                    WindowsPowerModeChoice::Balanced,
                    WindowsPowerModeChoice::BestPerformance,
                ][i];
                self.unsaved_draft = true;
            }
            Boost => {
                let prev = self.apply_cpu_boost;
                let next = !prev;
                self.apply_cpu_boost = next;
                self.unsaved_draft = true;
                if !next {
                    self.boost_open = false;
                }
                self.motion
                    .trigger_switch_progress(NODE_TUNING_BOOST_SW, prev, next, now);
                self.motion
                    .trigger_content_reveal(NODE_BOOST_REVEAL, next, now);
            }
            Limits => {
                let prev = self.apply_cpu_limits;
                let next = !prev;
                self.apply_cpu_limits = next;
                self.unsaved_draft = true;
                self.motion
                    .trigger_switch_progress(NODE_TUNING_LIMITS_SW, prev, next, now);
                self.motion
                    .trigger_content_reveal(NODE_LIMITS_REVEAL, next, now);
            }
            Policy => {
                let prev = self.apply_cpu_policy;
                let next = !prev;
                self.apply_cpu_policy = next;
                self.unsaved_draft = true;
                self.motion
                    .trigger_switch_progress(NODE_TUNING_POLICY_SW, prev, next, now);
                self.motion
                    .trigger_content_reveal(NODE_POLICY_REVEAL, next, now);
            }
            Gpu => {
                let prev = self.apply_gpu_limits;
                let next = !prev;
                self.apply_gpu_limits = next;
                self.unsaved_draft = true;
                self.motion
                    .trigger_switch_progress(NODE_TUNING_GPU_SW, prev, next, now);
                self.motion
                    .trigger_content_reveal(NODE_GPU_REVEAL, next, now);
            }
            Settings => {
                self.tuning_settings_expanded = !self.tuning_settings_expanded;
                self.motion.trigger_content_reveal(
                    NODE_SETTINGS_REVEAL,
                    self.tuning_settings_expanded,
                    now,
                );
            }
            Epo => {
                let prev = self.intel_epo_ownership_enabled;
                let next = !prev;
                self.intel_epo_ownership_enabled = next;
                self.motion
                    .trigger_switch_progress(NODE_TUNING_EPO_SW, prev, next, now);
                self.pending_actions
                    .push(HwViewAction::SetIntelEpoOwnership(next));
            }
            Thermal => {
                let prev = self.thermal_limit_editor.ui_state().toggle_checked;
                self.set_prochot_enabled(!prev);
                let next = self.thermal_limit_editor.ui_state().toggle_checked;
                if prev != next {
                    self.motion
                        .trigger_switch_progress(NODE_TUNING_THERMAL_SW, prev, next, now);
                }
            }
            CoolBoost => {
                let prev = self.coolboost_enabled;
                let next = !prev;
                self.coolboost_enabled = next;
                self.motion
                    .trigger_switch_progress(NODE_TUNING_COOLBOOST_SW, prev, next, now);
                self.pending_actions
                    .push(HwViewAction::SetCoolBoost(next));
            }
            Footer(0) => self.click_reset(),
            Footer(1) => self.click_save(),
            Profile | FanOverride | FanChoice(_) | Footer(_) | Slider(_) | PolicyWarning
            | GpuWarning => {}
        }
    }

    fn slider_enabled(&self, id: TuningSlider) -> bool {
        use TuningSlider::*;
        let cpu = self.cpu_limits_supported && self.apply_cpu_limits;
        let policy = self.cpu_policy_supported
            && self.apply_cpu_policy
            && !self.intel_epo_blocking;
        match id {
            Pl1 => cpu && !self.pl1_row.slider.state.disabled,
            Pl2 => cpu && !self.pl2_row.slider.state.disabled,
            Tau => cpu && !self.tau_slider.state.disabled,
            PCore => policy && !self.p_core_max_freq.slider.state.disabled,
            ECore => policy && self.hybrid_cpu && !self.e_core_max_freq.slider.state.disabled,
            Gpu => {
                self.gpu_limits_editable()
                    && self.apply_gpu_limits
                    && !self.gpu_power_cap.state.disabled
            }
            Thermal => {
                self.thermal_limit_supported
                    && self.thermal_limit_editor.ui_state().details_expanded
                    && self.thermal_limit_editor.can_set()
            }
            Adapter => {
                !self.embedded
                    && self.tuning_settings_expanded
                    && !self.adapter_preset_watts.is_empty()
                    && !self.adapter_power_limit_slider.state.disabled
            }
        }
    }

    fn slider_mut(&mut self, id: TuningSlider) -> &mut SettingSliderRow {
        use TuningSlider::*;
        match id {
            Pl1 => &mut self.pl1_row.slider,
            Pl2 => &mut self.pl2_row.slider,
            Tau => &mut self.tau_slider,
            PCore => &mut self.p_core_max_freq.slider,
            ECore => &mut self.e_core_max_freq.slider,
            Gpu => &mut self.gpu_power_cap,
            Thermal => &mut self.thermal_slider,
            Adapter => &mut self.adapter_power_limit_slider,
        }
    }

    fn update_draft(&mut self, id: TuningSlider, value: f64) {
        match id {
            TuningSlider::Pl1 => {
                self.pl1_row.watts = Some(value.round() as u32);
                self.unsaved_draft = true;
            }
            TuningSlider::Pl2 => {
                self.pl2_row.watts = Some(value.round() as u32);
                self.unsaved_draft = true;
            }
            TuningSlider::Thermal => self.set_prochot_draft_celsius(value.round() as i32),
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
        if self.game.is_some() {
            self.game_slider(id, value);
            return;
        }
        use TuningSlider::*;
        match id {
            Pl1 | Pl2 | Tau => {
                if id == Tau {
                    self.tau_selected = true;
                }
                self.unsaved_draft = true;
            }
            // GPU power cap and frequency caps are staged until footer Save.
            Gpu => {
                self.unsaved_draft = true;
            }
            Adapter => {
                if !self.adapter_preset_watts.is_empty() {
                    let idx =
                        (value.round().max(0.0) as usize).min(self.adapter_preset_watts.len() - 1);
                    self.pending_actions
                        .push(HwViewAction::SetAdapterPowerLimitPreset(idx));
                }
            }
            // Frequency and PROCHOT are per-mode profile fields saved by the footer.
            PCore | ECore => {
                let core = usize::from(id == ECore);
                self.frequency_caps[core] = self.frequency_cap_for(core, value);
                self.refresh_frequency_rows();
                self.unsaved_draft = true;
            }
            Thermal => {
                self.unsaved_draft = true;
            }
        }
    }

    fn cancel_press(&mut self) {
        if let Some(TuningHit::Slider(id)) = self.pressed.take() {
            let slider = self.slider_mut(id);
            let value = slider.committed_value;
            slider.cancel_drag();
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
        let width = (self.spec().width_dip as f32).min(540.0)
            - SpacingTokens::WINDOW_CONTENT_MARGIN.horizontal();
        let lines = crate::views::common::estimate_wrapped_lines(msg, width, 6.8);
        Some((msg, lines as f32 * 18.0))
    }

    fn body_height(&self) -> f32 {
        let mut h = if self.embedded {
            0.0
        } else {
            54.0 + SpacingTokens::MAIN_SECTION_MARGIN
        };
        if self.windows_power_mode_supported {
            h += self.windows_power_mode_card_height() + SpacingTokens::MAIN_SECTION_MARGIN;
        }
        h += self.cpu_card_height() + SpacingTokens::MAIN_SECTION_MARGIN;
        if self.gpu_limits_supported {
            h += self.gpu_card_height() + SpacingTokens::MAIN_SECTION_MARGIN;
        }
        let fan_height = self.fan_height.get();
        if fan_height > 0.0 {
            h += fan_height + SpacingTokens::MAIN_SECTION_MARGIN;
        }
        h += self.global_tuning_card_height();
        if let Some((_, height)) = self.verification() {
            h += SpacingTokens::MAIN_SECTION_MARGIN + height;
        }
        h
    }

    fn viewport(&self, bounds: DipRect) -> EditorViewport {
        EditorViewport::new(bounds, self.body_top(), self.body_height(), self.scroll_y)
    }

    pub(crate) fn sync_windows_power_mode_selection(
        &mut self,
        applied: bool,
        mode: WindowsPowerModeChoice,
    ) {
        let was_applied = self.apply_windows_power_mode;
        let previous = self.windows_power_mode;
        self.apply_windows_power_mode = applied;
        self.windows_power_mode = mode;
        if !self.windows_power_mode_supported || !applied || !was_applied {
            self.motion.cancel_node(NODE_TUNING_WINDOWS_TABS);
            return;
        }
        if let Some(rect) = self.last_windows_choices.get() {
            let now = Instant::now();
            for choice in [previous, mode] {
                SegmentedTabs::sync_selection_at(
                    &mut self.motion,
                    rect,
                    3,
                    SpacingTokens::SEGMENTED_TAB_GAP,
                    NODE_TUNING_WINDOWS_TABS,
                    windows_mode_index(choice),
                    now,
                );
            }
        }
    }

    fn sync_tab_motions(&mut self, bounds: DipRect, ctx: &HwViewContext) {
        let l = self.layout(bounds);
        let now = Instant::now();
        if self.windows_power_mode_supported {
            self.last_windows_choices.set(Some(l.windows_choices));
            let dis = !(self.hardware_tuning_enabled && ctx.can_write_hardware)
                || !self.apply_windows_power_mode;
            let selected = windows_mode_index(self.windows_power_mode);
            let states = [0usize, 1, 2].map(|idx| InteractionState {
                hovered: !dis && self.hover == Some(TuningHit::WindowsChoice(idx)),
                pressed: !dis && self.pressed == Some(TuningHit::WindowsChoice(idx)),
                disabled: dis,
                keyboard_focused: false,
            });
            SegmentedTabs::sync_motion_states(
                &mut self.motion,
                l.windows_choices,
                SpacingTokens::SEGMENTED_TAB_GAP,
                NODE_TUNING_WINDOWS_TABS,
                selected,
                &states,
                ctx.theme.button_main,
                &ctx.theme,
                now,
            );
        }
        if let Some(game) = &self.game
            && let Some(mode) = game.edit.tuning.overrides.fans
        {
            let dis = !self.hardware_tuning_enabled || !ctx.can_write_hardware;
            let states = [0usize, 1, 2].map(|idx| InteractionState {
                hovered: !dis && self.hover == Some(TuningHit::FanChoice(idx)),
                pressed: !dis && self.pressed == Some(TuningHit::FanChoice(idx)),
                disabled: dis,
                keyboard_focused: false,
            });
            let fan_tabs_rect = DipRect::new(
                l.settings.x + SpacingTokens::CARD_PADDING,
                l.settings.y + 48.0,
                (l.settings.width - SpacingTokens::CARD_PADDING * 2.0).max(0.0),
                38.0,
            );
            SegmentedTabs::sync_motion_states(
                &mut self.motion,
                fan_tabs_rect,
                SpacingTokens::SEGMENTED_TAB_GAP,
                NODE_GAME_FAN_TABS,
                mode as usize,
                &states,
                ctx.theme.button_main,
                &ctx.theme,
                now,
            );
        }
    }

    fn animate_hover_change(
        &mut self,
        prev: Option<TuningHit>,
        next: Option<TuningHit>,
        ctx: &HwViewContext,
    ) {
        if prev == next {
            return;
        }
        let now = Instant::now();
        let enabled = self.hardware_tuning_enabled && ctx.can_write_hardware;
        let next_tip = match next {
            Some(TuningHit::PolicyWarning) => Some(1),
            Some(TuningHit::GpuWarning) => Some(2),
            _ => None,
        };
        if next_tip.is_some() {
            self.last_warning_tip = next_tip;
        }
        self.tooltip_motion
            .set_target(&mut self.motion, next_tip, now);
        for hit in [prev, next].into_iter().flatten() {
            let st = |h: Option<TuningHit>| InteractionState {
                hovered: enabled && h == Some(hit),
                pressed: enabled && self.pressed == Some(hit),
                disabled: !enabled,
                keyboard_focused: false,
            };
            let prev_st = st(prev);
            let next_st = st(next);
            match hit {
                TuningHit::Mode => {
                    let mut dd = self.mode_dropdown.clone();
                    dd.state = InteractionState {
                        disabled: !enabled || self.mode_dropdown.state.disabled,
                        ..next_st
                    };
                    dd.animate_interaction(
                        &mut self.motion,
                        NODE_TUNING_MODE_COMBO,
                        InteractionState {
                            disabled: !enabled || self.mode_dropdown.state.disabled,
                            ..prev_st
                        },
                        &ctx.theme,
                        now,
                    );
                }
                TuningHit::BoostMode => {
                    let dd = SettingDropdownRow {
                        title: String::new(),
                        state_text: String::new(),
                        is_overridden: false,
                        items: Vec::new(),
                        selected_index: 0,
                        min_dropdown_width: Self::BOOST_WIDTH,
                        popup_open: self.boost_open,
                        can_reset: false,
                        state: InteractionState {
                            disabled: !enabled || !self.apply_cpu_boost,
                            ..next_st
                        },
                        automation_id: String::new(),
                    };
                    dd.animate_interaction(
                        &mut self.motion,
                        NODE_TUNING_BOOST_COMBO,
                        InteractionState {
                            disabled: !enabled || !self.apply_cpu_boost,
                            ..prev_st
                        },
                        &ctx.theme,
                        now,
                    );
                }
                TuningHit::Windows
                | TuningHit::Boost
                | TuningHit::Limits
                | TuningHit::Policy
                | TuningHit::Gpu
                | TuningHit::Epo
                | TuningHit::Thermal
                | TuningHit::CoolBoost => {
                    let (node_id, checked, dis) = match hit {
                        TuningHit::Windows => (
                            NODE_TUNING_WINDOWS_SW,
                            self.apply_windows_power_mode,
                            !enabled,
                        ),
                        TuningHit::Boost => (NODE_TUNING_BOOST_SW, self.apply_cpu_boost, !enabled),
                        TuningHit::Limits => {
                            (NODE_TUNING_LIMITS_SW, self.apply_cpu_limits, !enabled)
                        }
                        TuningHit::Policy => (
                            NODE_TUNING_POLICY_SW,
                            self.apply_cpu_policy,
                            !enabled || self.intel_epo_blocking,
                        ),
                        TuningHit::Gpu => (NODE_TUNING_GPU_SW, self.apply_gpu_limits, !enabled),
                        TuningHit::Epo => (
                            NODE_TUNING_EPO_SW,
                            self.intel_epo_ownership_enabled,
                            !enabled,
                        ),
                        TuningHit::CoolBoost => {
                            (NODE_TUNING_COOLBOOST_SW, self.coolboost_enabled, !enabled)
                        }
                        _ => (
                            NODE_TUNING_THERMAL_SW,
                            self.thermal_limit_editor.ui_state().toggle_checked,
                            !enabled || !self.thermal_limit_editor.can_set(),
                        ),
                    };
                    let sw = RectangularSwitch {
                        checked,
                        on_text: None,
                        off_text: None,
                        state: InteractionState {
                            disabled: dis,
                            ..next_st
                        },
                        automation_id: String::new(),
                    };
                    sw.animate_interaction(
                        &mut self.motion,
                        node_id,
                        checked,
                        InteractionState {
                            disabled: dis,
                            ..prev_st
                        },
                        &ctx.theme,
                        now,
                    );
                }
                TuningHit::WindowsChoice(_) => {}
                TuningHit::Settings => {
                    let from = if prev == Some(TuningHit::Settings) {
                        ctx.theme.button_hover
                    } else {
                        ctx.theme.card_bg
                    };
                    let to = if next == Some(TuningHit::Settings) {
                        ctx.theme.button_hover
                    } else {
                        ctx.theme.card_bg
                    };
                    self.motion
                        .trigger_hover_color(NODE_TUNING_SETTINGS_HDR, from, to, now);
                }
                _ => {}
            }
        }
    }
}

impl HwViewSurface for ModeSettingsView {
    fn surface_id(&self) -> WindowSurfaceId {
        if self.game.is_some() {
            WindowSurfaceId::QuickGaming
        } else {
            WindowSurfaceId::ModeSettings
        }
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(if self.game.is_some() {
            StringKey::Game_Tuning
        } else {
            StringKey::AppTitle_Tuning
        })
        .to_string()
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        EditorViewport::height(self.body_top(), self.body_height()).min(ctx.max_work_height_dip())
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
        let prev = std::mem::replace(&mut self.hover, hit);
        if prev != hit {
            self.animate_hover_change(prev, hit, ctx);
        }
        self.sync_tab_motions(bounds, ctx);
        prev != hit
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
        let _prev_hover = self.hover;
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
        self.sync_tab_motions(bounds, ctx);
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
        self.hover = self.hit(pt, &self.layout(bounds), ctx);
        self.sync_tab_motions(bounds, ctx);
        true
    }

    fn handle_pointer_leave(&mut self) {
        self.hover = None;
        SegmentedTabs::cancel_segment_interactions(&mut self.motion, NODE_TUNING_WINDOWS_TABS, 3);
    }

    fn handle_key_down(&mut self, _vk: u16, _ctx: &HwViewContext) -> bool {
        false
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
    }

    fn cancel_pointer(&mut self) {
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

    fn poll_motion(&mut self, now: Instant) -> bool {
        !self.motion.tick(now).is_empty()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.motion.next_deadline(Instant::now())
    }

    fn cursor_hint(
        &self,
        pt: DipPoint,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Option<preysense_ui::window::CursorKind> {
        let l = self.layout(bounds);
        match self.hit(pt, &l, ctx)? {
            TuningHit::PolicyWarning | TuningHit::GpuWarning => None,
            _ => Some(preysense_ui::window::CursorKind::Hand),
        }
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1001;
        let mut children = Vec::new();
        let prochot_ui = self.thermal_limit_editor.ui_state();
        let l = self.layout(ctx.client_bounds(origin_px));
        let popup_open = self.mode_dropdown.popup_open || self.boost_open;
        let base_enabled = self.hardware_tuning_enabled && ctx.can_write_hardware;
        let enabled = base_enabled && !popup_open;
        let thermal = self.thermal_limit_supported;
        let screen = |rect| super::common::dip_rect_to_screen_px(rect, origin_px, ctx.dpi);
        let body = |rect: DipRect, visible: bool| {
            screen(
                rect.intersect(l.viewport.rect)
                    .filter(|_| visible)
                    .unwrap_or(DipRect::ZERO),
            )
        };
        let track = |id| body(l.visible_track(id), self.slider_enabled(id));
        let settings_body = |rect: DipRect, visible| {
            body(rect.intersect(l.settings).unwrap_or(DipRect::ZERO), visible)
        };
        let footer = self.footer_surface(ctx).action_rects(l.viewport.footer);

        if !self.embedded {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1002,
                "Tuning.ComboModeSelect",
                ctx.tr(StringKey::Performance_Mode),
                UiaControlKind::ComboBox,
                body(
                    combo_rect(l.mode, self.mode_dropdown.min_dropdown_width),
                    true,
                ),
                base_enabled && !self.mode_dropdown.state.disabled && !self.boost_open,
                Some(power_mode_label(self.selected_mode, ctx).to_string()),
                None,
                None,
                None,
            );
            if self.mode_dropdown.popup_open
                && let Some(popup) = self.popup(&l)
            {
                let inner = popup.inner_rect();
                for (i, &mode) in self.available_modes.iter().enumerate() {
                    if let Some(clipped) = popup.row_rect(i).intersect(inner) {
                        push_uia_node(
                            store,
                            root_id,
                            &mut children,
                            1060 + i as u64,
                            &format!("Tuning.ComboModeSelect.Item.{i}"),
                            power_mode_label(mode, ctx),
                            UiaControlKind::Button,
                            screen(clipped),
                            true,
                            None,
                            None,
                            None,
                            None,
                        );
                    }
                }
            }
        }
        push_uia_node(
            store,
            root_id,
            &mut children,
            1003,
            "EnableWindowsPowerMode",
            ctx.tr(if self.game.is_some() {
                StringKey::Game_Override_Windows_Power_Mode
            } else {
                StringKey::Windows_Power_Mode
            }),
            UiaControlKind::CheckBox,
            body(switch_rect(l.windows), self.windows_power_mode_supported),
            enabled && self.windows_power_mode_supported,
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
            ctx.tr(if self.game.is_some() {
                StringKey::Game_Override_CPU_Boost
            } else {
                StringKey::CPU_Boost_Tuning
            }),
            UiaControlKind::CheckBox,
            body(switch_rect(l.boost), self.cpu_boost_supported),
            enabled && self.cpu_boost_supported,
            None,
            Some(self.apply_cpu_boost),
            None,
            None,
        );
        if self.cpu_boost_supported {
            let boost_idx = self
                .cpu_boost_mode
                .unwrap_or(1)
                .min((super::common::CPU_BOOST_MODE_KEYS.len() - 1) as u8) as usize;
            let boost_val = ctx.tr(super::common::CPU_BOOST_MODE_KEYS[boost_idx]);
            push_uia_node(
                store,
                root_id,
                &mut children,
                1023,
                "Tuning.ComboCpuBoost",
                ctx.tr(StringKey::CPU_Boost),
                UiaControlKind::ComboBox,
                body(
                    combo_rect(l.boost_mode, Self::BOOST_WIDTH)
                        .intersect(l.boost_clip)
                        .unwrap_or(DipRect::ZERO),
                    self.apply_cpu_boost,
                ),
                base_enabled && self.apply_cpu_boost && !self.mode_dropdown.popup_open,
                Some(boost_val.to_string()),
                None,
                None,
                None,
            );
            if self.boost_open
                && self.apply_cpu_boost
                && let Some(popup) = self.popup(&l)
            {
                let inner = popup.inner_rect();
                for (i, &key) in super::common::CPU_BOOST_MODE_KEYS.iter().enumerate() {
                    if let Some(clipped) = popup.row_rect(i).intersect(inner) {
                        push_uia_node(
                            store,
                            root_id,
                            &mut children,
                            1070 + i as u64,
                            &format!("Tuning.ComboCpuBoost.Item.{i}"),
                            ctx.tr(key),
                            UiaControlKind::Button,
                            screen(clipped),
                            true,
                            None,
                            None,
                            None,
                            None,
                        );
                    }
                }
            }
        }
        if self.windows_power_mode_supported {
            let win_idx = windows_mode_index(self.windows_power_mode);
            let win_labels = [
                ctx.tr(StringKey::Windows_Power_Efficiency),
                ctx.tr(StringKey::Balanced),
                ctx.tr(StringKey::Windows_Power_Performance),
            ];
            for (i, label) in win_labels.into_iter().enumerate() {
                let seg_r = SegmentedTabs::segment_rect_at(
                    l.windows_choices,
                    3,
                    SpacingTokens::SEGMENTED_TAB_GAP,
                    i,
                )
                .unwrap_or(l.windows_choices);
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1024 + i as u64,
                    match i {
                        0 => "Tuning.WindowsPowerEfficiency",
                        1 => "Tuning.WindowsPowerBalanced",
                        _ => "Tuning.WindowsPowerPerformance",
                    },
                    label,
                    UiaControlKind::Button,
                    body(seg_r, self.apply_windows_power_mode),
                    enabled && self.apply_windows_power_mode,
                    Some(if i == win_idx {
                        "Selected".to_owned()
                    } else {
                        String::new()
                    }),
                    None,
                    None,
                    None,
                );
            }
        }
        if let Some(game) = &self.game {
            let fan_active = game.edit.tuning.overrides.fans;
            let fan_labels = [
                ctx.tr(StringKey::Auto),
                ctx.tr(StringKey::Max),
                ctx.tr(StringKey::Custom),
            ];
            let fan_rect = card_row(l.settings, 48.0, 38.0);
            let fan_seg_w = fan_rect.width / 3.0;
            for (i, label) in fan_labels.into_iter().enumerate() {
                let mode_i = [
                    preysense_contracts::FanControlMode::Auto,
                    preysense_contracts::FanControlMode::Max,
                    preysense_contracts::FanControlMode::Custom,
                ][i];
                let seg_r = DipRect::new(
                    fan_rect.x + i as f32 * fan_seg_w,
                    fan_rect.y,
                    fan_seg_w,
                    fan_rect.height,
                );
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1027 + i as u64,
                    match i {
                        0 => "Tuning.FanModeAuto",
                        1 => "Tuning.FanModeMax",
                        _ => "Tuning.FanModeCustom",
                    },
                    label,
                    UiaControlKind::Button,
                    body(seg_r, fan_active.is_some()),
                    enabled && fan_active.is_some(),
                    Some(if fan_active == Some(mode_i) {
                        "Selected".to_owned()
                    } else {
                        String::new()
                    }),
                    None,
                    None,
                    None,
                );
            }
        }
        push_uia_node(
            store,
            root_id,
            &mut children,
            1005,
            "EnableCpuPowerLimits",
            ctx.tr(if self.game.is_some() {
                StringKey::Game_Override_CPU_Limits
            } else {
                StringKey::CPU_Power_Limits
            }),
            UiaControlKind::CheckBox,
            body(switch_rect(l.limits), self.cpu_limits_supported),
            enabled && self.cpu_limits_supported,
            None,
            Some(self.apply_cpu_limits),
            None,
            None,
        );
        if self.game.is_none() || self.apply_cpu_limits {
            let (pl1_val, pl1_text) = self.effective_pl_display(false);
            push_uia_node(
                store,
                root_id,
                &mut children,
                1006,
                "ModePl1Value",
                ctx.tr(StringKey::Sustained_Long_Power_PL1),
                UiaControlKind::Slider,
                track(TuningSlider::Pl1),
                enabled && self.slider_enabled(TuningSlider::Pl1),
                Some(pl1_text),
                None,
                Some(UiaRangeState {
                    value: pl1_val,
                    min: USER_PL_MIN_WATTS as f64,
                    max: USER_PL_MAX_WATTS as f64,
                    small_change: 1.0,
                    large_change: 5.0,
                }),
                None,
            );
            let (pl2_val, pl2_text) = self.effective_pl_display(true);
            push_uia_node(
                store,
                root_id,
                &mut children,
                1007,
                "ModePl2Value",
                ctx.tr(StringKey::Burst_Peak_Power_PL2),
                UiaControlKind::Slider,
                track(TuningSlider::Pl2),
                enabled && self.slider_enabled(TuningSlider::Pl2),
                Some(pl2_text),
                None,
                Some(UiaRangeState {
                    value: pl2_val,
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
                track(TuningSlider::Tau),
                enabled && self.slider_enabled(TuningSlider::Tau),
                Some(self.tau_label(ctx)),
                None,
                Some(UiaRangeState {
                    value: self.tau_slider.draft_value,
                    min: 0.0,
                    max: self.tau_slider.max,
                    small_change: 1.0,
                    large_change: 1.0,
                }),
                None,
            );
        }
        push_uia_node(
            store,
            root_id,
            &mut children,
            1009,
            "EnableGpuPowerLimits",
            ctx.tr(if self.game.is_some() {
                StringKey::Game_Override_GPU_Limit
            } else {
                StringKey::GPU_Power_Limit
            }),
            UiaControlKind::CheckBox,
            body(switch_rect(l.gpu), self.gpu_limits_supported),
            enabled && self.gpu_limits_editable(),
            None,
            Some(self.apply_gpu_limits),
            None,
            None,
        );
        if self.game.is_none() || self.apply_gpu_limits {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1010,
                "Tuning.RowGpuPowerCap",
                ctx.tr(StringKey::Power_Limit),
                UiaControlKind::Slider,
                track(TuningSlider::Gpu),
                enabled && self.slider_enabled(TuningSlider::Gpu),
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
        }
        if let Some(game) = &self.game {
            let id = automation_ids::games::QUICK_GAMING_WINDOW;
            let fans = game.edit.tuning.overrides.fans;
            push_uia_node(
                store,
                root_id,
                &mut children,
                1011,
                "QuickGaming.ProfileEnabled",
                ctx.tr(StringKey::Enable_Game_Profile),
                UiaControlKind::CheckBox,
                screen(switch_rect(l.profile)),
                ctx.can_write_hardware && !popup_open,
                None,
                Some(game.edit.tuning.enabled),
                None,
                None,
            );
            push_uia_node(
                store,
                root_id,
                &mut children,
                1012,
                "QuickGaming.FanOverride",
                ctx.tr(StringKey::Game_Override_Fan_Control),
                UiaControlKind::CheckBox,
                body(switch_rect(card_row(l.settings, 12.0, 24.0)), true),
                enabled,
                None,
                Some(fans.is_some()),
                None,
                None,
            );
            push_uia_node(
                store,
                root_id,
                &mut children,
                1013,
                "QuickGaming.Save",
                ctx.tr(StringKey::Save_To_Game_Profile),
                UiaControlKind::Button,
                screen(footer[0]),
                ctx.can_write_hardware && !popup_open && game.edit.tuning != game.saved,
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
                "EnableCpuFrequency",
                ctx.tr(StringKey::Game_Override_CPU_Frequency),
                UiaControlKind::CheckBox,
                body(switch_rect(l.policy), self.cpu_policy_supported),
                enabled && self.cpu_policy_supported && !self.intel_epo_blocking,
                None,
                Some(self.apply_cpu_policy),
                None,
                None,
            );
            if self.cpu_policy_supported && self.apply_cpu_policy {
                let p_core = &self.p_core_max_freq.slider;
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1015,
                    "Tuning.RowPCoreMaxFrequency",
                    ctx.tr(self.p_core_title_key()),
                    UiaControlKind::Slider,
                    track(TuningSlider::PCore),
                    enabled && self.slider_enabled(TuningSlider::PCore),
                    Some(p_core.format_display_value()),
                    None,
                    Some(UiaRangeState {
                        value: p_core.draft_value,
                        min: p_core.min,
                        max: p_core.max,
                        small_change: p_core.small_change,
                        large_change: p_core.large_change,
                    }),
                    None,
                );
                if self.hybrid_cpu {
                    let e_core = &self.e_core_max_freq.slider;
                    push_uia_node(
                        store,
                        root_id,
                        &mut children,
                        1016,
                        "Tuning.RowECoreMaxFrequency",
                        ctx.tr(StringKey::ECore_Max_Frequency),
                        UiaControlKind::Slider,
                        track(TuningSlider::ECore),
                        enabled && self.slider_enabled(TuningSlider::ECore),
                        Some(e_core.format_display_value()),
                        None,
                        Some(UiaRangeState {
                            value: e_core.draft_value,
                            min: e_core.min,
                            max: e_core.max,
                            small_change: e_core.small_change,
                            large_change: e_core.large_change,
                        }),
                        None,
                    );
                }
            }
            if thermal {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1031,
                    "Tuning.CpuThermalLimitToggle",
                    ctx.tr(StringKey::CPU_Thermal_Limit_Title),
                    UiaControlKind::CheckBox,
                    body(switch_rect(l.thermal), true),
                    enabled && self.thermal_limit_editor.can_set(),
                    None,
                    Some(prochot_ui.toggle_checked),
                    None,
                    None,
                );
                if prochot_ui.details_expanded {
                    let th = &self.thermal_slider;
                    push_uia_node(
                        store,
                        root_id,
                        &mut children,
                        1032,
                        "Tuning.SliderThermal",
                        ctx.tr(StringKey::CPU_Thermal_Limit_Title),
                        UiaControlKind::Slider,
                        track(TuningSlider::Thermal),
                        enabled && self.slider_enabled(TuningSlider::Thermal),
                        Some(format!("{} °C", prochot_ui.draft_target_c)),
                        None,
                        Some(UiaRangeState {
                            value: f64::from(prochot_ui.draft_target_c),
                            min: th.min,
                            max: th.max,
                            small_change: 1.0,
                            large_change: 5.0,
                        }),
                        None,
                    );
                }
            }
            push_close_button_uia(store, root_id, &mut children, id, ctx, origin_px);
            finish_uia_root(store, root_id, id, &self.title(ctx), origin_px, children);
            return;
        }
        push_uia_node(
            store,
            root_id,
            &mut children,
            1011,
            "Tuning.ExpanderSettings",
            ctx.tr(StringKey::Tuning_Settings),
            UiaControlKind::Button,
            body(l.heading, true),
            !popup_open,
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
            ctx.tr(StringKey::CPU_Thermal_Limit_Title),
            UiaControlKind::CheckBox,
            body(switch_rect(l.thermal), thermal),
            enabled && thermal && self.thermal_limit_editor.can_set(),
            None,
            Some(prochot_ui.toggle_checked),
            None,
            None,
        );
        if thermal && prochot_ui.details_expanded {
            let th = &self.thermal_slider;
            push_uia_node(
                store,
                root_id,
                &mut children,
                1032,
                "Tuning.SliderThermal",
                ctx.tr(StringKey::CPU_Thermal_Limit_Title),
                UiaControlKind::Slider,
                track(TuningSlider::Thermal),
                enabled && self.slider_enabled(TuningSlider::Thermal),
                Some(format!("{} °C", prochot_ui.draft_target_c)),
                None,
                Some(UiaRangeState {
                    value: f64::from(prochot_ui.draft_target_c),
                    min: th.min,
                    max: th.max,
                    small_change: 1.0,
                    large_change: 5.0,
                }),
                None,
            );
        }
        if self.cpu_policy_supported {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1030,
                "EnableCpuFrequency",
                ctx.tr(StringKey::CPU_Frequency_And_Scheduling),
                UiaControlKind::CheckBox,
                body(switch_rect(l.policy), true),
                enabled && !self.intel_epo_blocking,
                None,
                Some(self.apply_cpu_policy),
                None,
                None,
            );
            let p_core = &self.p_core_max_freq.slider;
            push_uia_node(
                store,
                root_id,
                &mut children,
                1015,
                "Tuning.RowPCoreMaxFrequency",
                ctx.tr(self.p_core_title_key()),
                UiaControlKind::Slider,
                track(TuningSlider::PCore),
                enabled && self.slider_enabled(TuningSlider::PCore),
                Some(p_core.format_display_value()),
                None,
                Some(UiaRangeState {
                    value: p_core.draft_value,
                    min: p_core.min,
                    max: p_core.max,
                    small_change: p_core.small_change,
                    large_change: p_core.large_change,
                }),
                None,
            );
            if self.hybrid_cpu {
                let e_core = &self.e_core_max_freq.slider;
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1016,
                    "Tuning.RowECoreMaxFrequency",
                    ctx.tr(StringKey::ECore_Max_Frequency),
                    UiaControlKind::Slider,
                    track(TuningSlider::ECore),
                    enabled && self.slider_enabled(TuningSlider::ECore),
                    Some(e_core.format_display_value()),
                    None,
                    Some(UiaRangeState {
                        value: e_core.draft_value,
                        min: e_core.min,
                        max: e_core.max,
                        small_change: e_core.small_change,
                        large_change: e_core.large_change,
                    }),
                    None,
                );
            }
        }
        if !self.embedded && self.intel_epo_supported && self.tuning_settings_expanded {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1017,
                "Tuning.IntelEpoToggle",
                ctx.tr(StringKey::Intel_EPO_Ownership),
                UiaControlKind::CheckBox,
                settings_body(switch_rect(l.epo), true),
                enabled,
                None,
                Some(self.intel_epo_ownership_enabled),
                None,
                None,
            );
        }
        if !self.embedded && self.tuning_settings_expanded && !self.adapter_preset_watts.is_empty() {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1018,
                "Tuning.AdapterPowerLimitSlider",
                ctx.tr(StringKey::AC_Adapter_Power_Limit),
                UiaControlKind::Slider,
                track(TuningSlider::Adapter),
                enabled && self.slider_enabled(TuningSlider::Adapter),
                Some(self.adapter_power_limit_label()),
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
        if !self.embedded && self.tuning_settings_expanded && self.supports_coolboost {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1019,
                "Tuning.CoolBoostSwitch",
                ctx.tr(StringKey::CoolBoost),
                UiaControlKind::CheckBox,
                settings_body(switch_rect(l.coolboost), true),
                enabled,
                None,
                Some(self.coolboost_enabled),
                None,
                None,
            );
        }
        if !self.embedded {
            for (idx, (id, key)) in [
                ("Tuning.BtnReset", StringKey::Reset),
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
                    screen(footer[idx]),
                    enabled,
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
        }
        finish_uia_root(
            store,
            root_id,
            automation_ids::tuning::WINDOW,
            &self.title(ctx),
            origin_px,
            children,
        );
    }

    fn handle_uia_range_value(&mut self, id: &str, value: f64, ctx: &HwViewContext) -> bool {
        if !ctx.can_write_hardware || !self.hardware_tuning_enabled || !value.is_finite() {
            return false;
        }
        let slider_id = match id {
            "ModePl1Value" => TuningSlider::Pl1,
            "ModePl2Value" => TuningSlider::Pl2,
            "Tuning.SliderTau" => TuningSlider::Tau,
            "Tuning.SliderThermal" => TuningSlider::Thermal,
            "Tuning.RowGpuPowerCap" => TuningSlider::Gpu,
            "Tuning.RowPCoreMaxFrequency" => TuningSlider::PCore,
            "Tuning.RowECoreMaxFrequency" => TuningSlider::ECore,
            "Tuning.AdapterPowerLimitSlider" => TuningSlider::Adapter,
            _ => return false,
        };
        if !self.slider_enabled(slider_id) {
            return false;
        }
        let slider = self.slider_mut(slider_id);
        let clamped = value.clamp(slider.min, slider.max);
        let snapped = match slider_id {
            TuningSlider::Pl1
            | TuningSlider::Pl2
            | TuningSlider::Gpu
            | TuningSlider::Tau
            | TuningSlider::Adapter
            | TuningSlider::Thermal => clamped.round(),
            TuningSlider::PCore | TuningSlider::ECore => {
                let step = slider.small_change.max(1.0);
                (slider.min + ((clamped - slider.min) / step).round() * step)
                    .clamp(slider.min, slider.max)
            }
        };
        slider.set_value_from_code(snapped);
        self.update_draft(slider_id, snapped);
        self.commit(slider_id, snapped);
        true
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
        if !self.embedded {
            draw_localized_title_bar(
                &self.title_bar,
                canvas,
                bar,
                theme,
                loc,
                ctx.tr(if self.game.is_some() {
                    StringKey::Game_Tuning
                } else {
                    StringKey::Tuning
                }),
            )?;
        }
        if self.game.is_some() {
            self.draw_game_header(canvas, bounds, ctx)?;
        }

        let l = self.layout(bounds);
        let viewport = &l.viewport;
        let enabled = self.hardware_tuning_enabled && ctx.can_write_hardware;
        let state_for = |hit, disabled: bool| InteractionState {
            hovered: !disabled && self.hover == Some(hit),
            pressed: !disabled && self.pressed == Some(hit),
            disabled,
            keyboard_focused: false,
        };
        let state = |hit| state_for(hit, !enabled);
        let mut boost_dropdown = None;
        canvas.push_clip(viewport.rect);
        let pad = SpacingTokens::CARD_PADDING;

        // Mode selector card
        let mode_card = l.mode_card;
        let mode_dd = if !self.embedded || self.mode_dropdown.popup_open {
            let mut dd = self.mode_dropdown.clone();
            dd.title = ctx.tr(StringKey::Performance_Mode).to_string();
            dd.items = self
                .available_modes
                .iter()
                .map(|&m| power_mode_label(m, ctx).to_string())
                .collect();
            dd.state = state_for(
                TuningHit::Mode,
                !enabled || self.mode_dropdown.state.disabled,
            );
            Some(dd)
        } else {
            None
        };
        if !self.embedded
            && let Some(dd) = mode_dd.as_ref()
        {
            canvas.fill_rounded_rect(mode_card, RadiiTokens::CARD, theme.card_bg)?;
            dd.draw_with_motion(
                canvas,
                l.mode,
                theme,
                loc,
                &self.motion,
                NODE_TUNING_MODE_COMBO,
            )?;
        }

        // Windows Power Mode card
        if self.windows_power_mode_supported {
            let wm_card = l.windows_card;
            canvas.fill_rounded_rect(wm_card, RadiiTokens::CARD, theme.card_bg)?;
            let wm_sw = SettingSwitchRow {
                title: ctx
                    .tr(if self.game.is_some() {
                        StringKey::Game_Override_Windows_Power_Mode
                    } else {
                        StringKey::Windows_Power_Mode
                    })
                    .to_string(),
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
            wm_sw.draw_with_motion(
                canvas,
                l.windows,
                theme,
                loc,
                &self.motion,
                NODE_TUNING_WINDOWS_SW,
            )?;
            let wm_p = self.reveal_for(NODE_WINDOWS_REVEAL, self.apply_windows_power_mode, true);
            self.last_windows_choices.set(Some(l.windows_choices));
            if wm_p > 0.001 {
                let clip_top = l.windows.bottom() + 4.0;
                let clip_h = (wm_card.bottom() - clip_top).max(0.0);
                let tx = CollapsibleSection::push_body_transition(
                    canvas,
                    DipRect::new(wm_card.x, clip_top, wm_card.width, clip_h),
                    wm_p,
                );
                let mut wm_tabs = SegmentedTabs::new(vec![
                    ctx.tr(StringKey::Windows_Power_Efficiency).to_string(),
                    ctx.tr(StringKey::Balanced).to_string(),
                    ctx.tr(StringKey::Windows_Power_Performance).to_string(),
                ]);
                wm_tabs.selected_index = windows_mode_index(self.windows_power_mode);
                wm_tabs.states = (0..3)
                    .map(|i| {
                        state_for(
                            TuningHit::WindowsChoice(i),
                            !enabled || !self.apply_windows_power_mode,
                        )
                    })
                    .collect();
                wm_tabs.draw_with_motion(
                    canvas,
                    l.windows_choices,
                    theme,
                    loc,
                    &self.motion,
                    NODE_TUNING_WINDOWS_TABS,
                )?;
                CollapsibleSection::pop_body_transition(canvas, tx);
            }
        }

        // Unified CPU card (Boost / Power Limits / Frequency & Scheduling)
        let cpu_card = l.cpu;
        canvas.fill_rounded_rect(cpu_card, RadiiTokens::CARD, theme.card_bg)?;
        let cpu_rw = cpu_card.width - pad * 2.0;

        let mut drew_cpu_section = false;

        if self.cpu_boost_supported {
            let boost_sw = SettingSwitchRow {
                title: ctx
                    .tr(if self.game.is_some() {
                        StringKey::Game_Override_CPU_Boost
                    } else {
                        StringKey::CPU_Boost_Tuning
                    })
                    .to_string(),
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
            boost_sw.draw_with_motion(
                canvas,
                l.boost,
                theme,
                loc,
                &self.motion,
                NODE_TUNING_BOOST_SW,
            )?;

            if !l.boost_clip.is_empty() {
                let boost_p = self.reveal_for(NODE_BOOST_REVEAL, self.apply_cpu_boost, true);
                let tx = CollapsibleSection::push_body_transition(canvas, l.boost_clip, boost_p);
                let boost_dd = SettingDropdownRow {
                    title: ctx.tr(StringKey::CPU_Boost).to_string(),
                    state_text: String::new(),
                    is_overridden: false,
                    items: super::common::CPU_BOOST_MODE_KEYS
                        .iter()
                        .map(|&k| ctx.tr(k).to_string())
                        .collect(),
                    selected_index: self
                        .cpu_boost_mode
                        .unwrap_or(1)
                        .min((super::common::CPU_BOOST_MODE_KEYS.len() - 1) as u8) as usize,
                    min_dropdown_width: Self::BOOST_WIDTH,
                    popup_open: self.boost_open,
                    can_reset: false,
                    state: state_for(TuningHit::BoostMode, !enabled || !self.apply_cpu_boost),
                    automation_id: "Tuning.ComboCpuBoost".to_string(),
                };
                boost_dd.draw_with_motion(
                    canvas,
                    l.boost_mode,
                    theme,
                    loc,
                    &self.motion,
                    NODE_TUNING_BOOST_COMBO,
                )?;
                boost_dropdown = Some(boost_dd);
                CollapsibleSection::pop_body_transition(canvas, tx);
            }
            drew_cpu_section = true;
        }

        if self.cpu_limits_supported {
            if drew_cpu_section {
                draw_separator(
                    canvas,
                    cpu_card.x + pad,
                    l.limits.y - SpacingTokens::CARD_SEPARATOR_OFFSET,
                    cpu_rw,
                    theme,
                )?;
            }
            let cpu_sw = SettingSwitchRow {
                title: ctx
                    .tr(if self.game.is_some() {
                        StringKey::Game_Override_CPU_Limits
                    } else {
                        StringKey::CPU_Power_Limits
                    })
                    .to_string(),
                icon_key: Some("Lucide.Cpu"),
                warning_tooltip: None,
                switch: RectangularSwitch {
                    checked: self.apply_cpu_limits,
                    on_text: None,
                    off_text: None,
                    state: state(TuningHit::Limits),
                    automation_id: "EnableCpuPowerLimits".to_string(),
                },
            };
            cpu_sw.draw_with_motion(
                canvas,
                l.limits,
                theme,
                loc,
                &self.motion,
                NODE_TUNING_LIMITS_SW,
            )?;

            if !l.limits_clip.is_empty() {
                let limits_p = self.reveal_for(NODE_LIMITS_REVEAL, self.apply_cpu_limits, true);
                let tx = CollapsibleSection::push_body_transition(canvas, l.limits_clip, limits_p);
                let mut pl1 = self.pl1_row.slider.clone();
                let (pl1_val, pl1_text) = self.effective_pl_display(false);
                if self.pl1_row.watts.is_none()
                    && self.factory_pl1_readout_watts.is_some()
                    && !pl1.debounce.is_drag_active()
                {
                    pl1.set_value_from_code(pl1_val);
                }
                pl1.title = ctx.tr(StringKey::Sustained_Long_Power_PL1).to_string();
                let track = l.track(TuningSlider::Pl1);
                pl1.state = state_for(
                    TuningHit::Slider(TuningSlider::Pl1),
                    !enabled || !self.slider_enabled(TuningSlider::Pl1),
                );
                pl1.automation_id = "Tuning.SliderPl1".to_string();
                draw_index_slider(
                    canvas,
                    ctx,
                    &pl1,
                    slider_header(track),
                    track,
                    &pl1_text,
                )?;

                let mut pl2 = self.pl2_row.slider.clone();
                let (pl2_val, pl2_text) = self.effective_pl_display(true);
                if self.pl2_row.watts.is_none()
                    && self.factory_pl2_readout_watts.is_some()
                    && !pl2.debounce.is_drag_active()
                {
                    pl2.set_value_from_code(pl2_val);
                }
                pl2.title = ctx.tr(StringKey::Burst_Peak_Power_PL2).to_string();
                pl2.automation_id = "Tuning.SliderPl2".to_string();
                let track = l.track(TuningSlider::Pl2);
                pl2.state = state_for(
                    TuningHit::Slider(TuningSlider::Pl2),
                    !enabled || !self.slider_enabled(TuningSlider::Pl2),
                );
                draw_index_slider(
                    canvas,
                    ctx,
                    &pl2,
                    slider_header(track),
                    track,
                    &pl2_text,
                )?;

                let mut tau = self.tau_slider.clone();
                tau.title = ctx.tr(StringKey::Turbo_Time_Limit_Tau).to_string();
                tau.automation_id = "Tuning.SliderTau".to_string();
                let track = l.track(TuningSlider::Tau);
                tau.state = state_for(
                    TuningHit::Slider(TuningSlider::Tau),
                    !enabled || !self.slider_enabled(TuningSlider::Tau),
                );
                draw_index_slider(
                    canvas,
                    ctx,
                    &tau,
                    slider_header(track),
                    track,
                    &self.tau_label(ctx),
                )?;
                CollapsibleSection::pop_body_transition(canvas, tx);
            }
            drew_cpu_section = true;
        }

        if self.thermal_limit_supported {
            if drew_cpu_section {
                draw_separator(
                    canvas,
                    cpu_card.x + pad,
                    l.thermal.y - SpacingTokens::CARD_SEPARATOR_OFFSET,
                    cpu_rw,
                    theme,
                )?;
            }
            let row = l.thermal;
            let prochot_ui = self.thermal_limit_editor.ui_state();
            let sw_w = SpacingTokens::SWITCH_WIDTH;
            let badge_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::SemiBold,
                loc,
            )
            .with_tabular(true)
            .with_ellipsis(true)
            .with_align(TextAlign::Center, VerticalAlign::Center);
            let cur_text = self.tj_max_label(ctx);
            let cur_w = canvas
                .text_cache_mut()
                .measure_text(&cur_text, &badge_fmt, 160.0, 20.0, None)?
                .width
                .ceil()
                .clamp(48.0, 148.0)
                + 12.0;
            let sw_left = row.right() - sw_w;
            let cur_pill =
                DipRect::new(sw_left - 8.0 - cur_w, row.center_y() - 10.0, cur_w, 20.0);
            let locked_chip = if !self.thermal_limit_editor.can_set() {
                let locked_text = ctx.tr(StringKey::Diag_Locked);
                let lw = canvas
                    .text_cache_mut()
                    .measure_text(locked_text, &badge_fmt, 120.0, 20.0, None)?
                    .width
                    .ceil()
                    .clamp(46.0, 96.0)
                    + 12.0;
                Some(DipRect::new(
                    cur_pill.x - 6.0 - lw,
                    row.center_y() - 10.0,
                    lw,
                    20.0,
                ))
            } else {
                None
            };
            let title_right = locked_chip.map_or(cur_pill.x, |r| r.x) - 8.0;
            let thermal_disabled = !enabled || !self.thermal_limit_editor.can_set();
            let title_fg = if thermal_disabled {
                theme.text_muted
            } else {
                theme.text_primary
            };
            SettingSwitchRow::draw_leading_icon_and_title(
                canvas,
                row,
                Some("Lucide.Thermometer"),
                ctx.tr(StringKey::CPU_Thermal_Limit_Title),
                title_right,
                title_fg,
                theme,
                loc,
                true,
            )?;
            if let Some(chip) = locked_chip {
                canvas.fill_rounded_rect(chip, RadiiTokens::TELEMETRY_PILL, theme.elevated_card_bg)?;
                canvas.draw_text(
                    ctx.tr(StringKey::Diag_Locked),
                    chip,
                    &badge_fmt,
                    theme.text_muted,
                    None,
                )?;
            }
            canvas.fill_rounded_rect(cur_pill, RadiiTokens::TELEMETRY_PILL, theme.elevated_card_bg)?;
            canvas.draw_text(&cur_text, cur_pill, &badge_fmt, theme.text_primary, None)?;
            let sw = RectangularSwitch {
                checked: prochot_ui.toggle_checked,
                on_text: None,
                off_text: None,
                state: state_for(
                    TuningHit::Thermal,
                    !enabled || !self.thermal_limit_editor.can_set(),
                ),
                automation_id: "Tuning.CpuThermalLimitToggle".to_string(),
            };
            sw.draw_with_motion(
                canvas,
                switch_rect(row),
                theme,
                loc,
                &self.motion,
                NODE_TUNING_THERMAL_SW,
            )?;

            if !l.thermal_clip.is_empty() {
                let thermal_p = self.reveal_for(
                    NODE_PROCHOT_REVEAL,
                    self.thermal_limit_editor.ui_state().details_expanded,
                    true,
                );
                let tx = CollapsibleSection::push_body_transition(
                    canvas,
                    l.thermal_clip,
                    thermal_p,
                );
                let thermal_track = l.track(TuningSlider::Thermal);
                let th_hdr = slider_header(thermal_track);
                let hdr_val_fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_BODY,
                    TextWeight::SemiBold,
                    loc,
                )
                .with_tabular(true)
                .with_align(TextAlign::Trailing, VerticalAlign::Center);
                let hdr_fg = if !enabled || !self.thermal_limit_editor.can_set() {
                    theme.text_muted
                } else {
                    theme.text_primary
                };
                canvas.draw_text(
                    &format!("{} °C", prochot_ui.draft_target_c),
                    th_hdr,
                    &hdr_val_fmt,
                    hdr_fg,
                    None,
                )?;
                let mut p_slider = self.thermal_slider.clone();
                p_slider.automation_id = "Tuning.SliderThermal".to_string();
                p_slider.set_value_from_code(prochot_ui.draft_target_c as f64);
                p_slider.state = state_for(
                    TuningHit::Slider(TuningSlider::Thermal),
                    !enabled || !self.thermal_limit_editor.can_set(),
                );
                p_slider.draw(canvas, DipRect::ZERO, thermal_track, theme, loc)?;
                CollapsibleSection::pop_body_transition(canvas, tx);
            }
            drew_cpu_section = true;
        }

        if self.cpu_policy_supported {
            if drew_cpu_section {
                draw_separator(
                    canvas,
                    cpu_card.x + pad,
                    l.policy.y - SpacingTokens::CARD_SEPARATOR_OFFSET,
                    cpu_rw,
                    theme,
                )?;
            }
            let policy_blocked = self.intel_epo_blocking;
            let freq_sw = SettingSwitchRow {
                title: ctx
                    .tr(if self.game.is_some() {
                        StringKey::Game_Override_CPU_Frequency
                    } else {
                        StringKey::CPU_Frequency_And_Scheduling
                    })
                    .to_string(),
                icon_key: Some("Lucide.Activity"),
                warning_tooltip: self.intel_epo_conflict_warning.clone(),
                switch: RectangularSwitch {
                    checked: self.apply_cpu_policy,
                    on_text: None,
                    off_text: None,
                    state: state_for(TuningHit::Policy, !enabled || policy_blocked),
                    automation_id: "EnableCpuFrequency".to_string(),
                },
            };
            freq_sw.draw_with_motion(
                canvas,
                l.policy,
                theme,
                loc,
                &self.motion,
                NODE_TUNING_POLICY_SW,
            )?;

            if !l.policy_clip.is_empty() {
                let policy_p = self.reveal_for(NODE_POLICY_REVEAL, self.apply_cpu_policy, true);
                let tx = CollapsibleSection::push_body_transition(canvas, l.policy_clip, policy_p);
                let unlimited = ctx.tr(StringKey::Frequency_Unlimited);
                let mut p_core = self.p_core_max_freq.slider.clone();
                p_core.title = ctx.tr(self.p_core_title_key()).to_string();
                p_core.automation_id = "Tuning.SliderPCore".to_string();
                p_core.max_value_text = Some(unlimited.to_string());
                let track = l.track(TuningSlider::PCore);
                p_core.state = state_for(
                    TuningHit::Slider(TuningSlider::PCore),
                    !enabled || !self.slider_enabled(TuningSlider::PCore),
                );
                p_core.draw(canvas, slider_header(track), track, theme, loc)?;

                if self.hybrid_cpu {
                    let mut e_core = self.e_core_max_freq.slider.clone();
                    e_core.title = ctx.tr(StringKey::ECore_Max_Frequency).to_string();
                    e_core.automation_id = "Tuning.SliderECore".to_string();
                    e_core.max_value_text = Some(unlimited.to_string());
                    let track = l.track(TuningSlider::ECore);
                    e_core.state = state_for(
                        TuningHit::Slider(TuningSlider::ECore),
                        !enabled || !self.slider_enabled(TuningSlider::ECore),
                    );
                    e_core.draw(canvas, slider_header(track), track, theme, loc)?;
                }
                CollapsibleSection::pop_body_transition(canvas, tx);
            }
        }

        // GPU Power Limit card
        if self.gpu_limits_supported {
            let gpu_card = l.gpu_card;
            canvas.fill_rounded_rect(gpu_card, RadiiTokens::CARD, theme.card_bg)?;
            let gpu_sw = SettingSwitchRow {
                title: ctx
                    .tr(if self.game.is_some() {
                        StringKey::Game_Override_GPU_Limit
                    } else {
                        StringKey::GPU_Power_Limit
                    })
                    .to_string(),
                icon_key: Some("Lucide.CircuitBoard"),
                warning_tooltip: self.gpu_warning(ctx),
                switch: RectangularSwitch {
                    checked: self.apply_gpu_limits,
                    on_text: None,
                    off_text: None,
                    state: state_for(TuningHit::Gpu, !enabled || !self.gpu_limits_editable()),
                    automation_id: "EnableGpuPowerLimits".to_string(),
                },
            };
            let gsr = l.gpu;
            gpu_sw.draw_with_motion(canvas, gsr, theme, loc, &self.motion, NODE_TUNING_GPU_SW)?;
            let gpu_p = self.reveal_for(NODE_GPU_REVEAL, self.apply_gpu_limits, true);
            if gpu_p > 0.001 {
                let clip_top = gsr.bottom() + 4.0;
                let clip_h = (gpu_card.bottom() - clip_top).max(0.0);
                let tx = CollapsibleSection::push_body_transition(
                    canvas,
                    DipRect::new(gpu_card.x, clip_top, gpu_card.width, clip_h),
                    gpu_p,
                );
                let mut gpu_cap = self.gpu_power_cap.clone();
                gpu_cap.title = ctx.tr(StringKey::Power_Limit).to_string();
                gpu_cap.automation_id = "Tuning.SliderGpu".to_string();
                let track = l.track(TuningSlider::Gpu);
                gpu_cap.state = state_for(
                    TuningHit::Slider(TuningSlider::Gpu),
                    !enabled || !self.slider_enabled(TuningSlider::Gpu),
                );
                gpu_cap.draw(canvas, slider_header(track), track, theme, loc)?;
                CollapsibleSection::pop_body_transition(canvas, tx);
            }
        }

        // Collapsible Global Tuning Settings expander (Intel EPO Override -> PROCHOT -> AC Adapter)
        let global_card = l.settings;
        if self.game.is_some() {
            self.draw_game_fans(canvas, global_card, ctx)?;
        } else if !self.embedded {
            canvas.fill_rounded_rect(global_card, RadiiTokens::CARD, theme.card_bg)?;
            let grw = global_card.width - pad * 2.0;
            let settings_p =
                self.reveal_for(NODE_SETTINGS_REVEAL, self.tuning_settings_expanded, true);
            let hdr_bg = self
                .motion
                .current_color(preysense_ui::motion::TrackKey::new(
                    NODE_TUNING_SETTINGS_HDR,
                    preysense_ui::motion::AnimatedProperty::Background,
                ));
            if self.pressed == Some(TuningHit::Settings) {
                canvas.fill_rounded_rect(
                    l.heading.inset(preysense_ui::dpi::Thickness::uniform(4.0)),
                    RadiiTokens::CONTROL,
                    theme.button_second,
                )?;
            } else if let Some(bg) = hdr_bg {
                if bg != theme.card_bg {
                    canvas.fill_rounded_rect(
                        l.heading.inset(preysense_ui::dpi::Thickness::uniform(4.0)),
                        RadiiTokens::CONTROL,
                        bg,
                    )?;
                }
            } else if self.hover == Some(TuningHit::Settings) {
                canvas.fill_rounded_rect(
                    l.heading.inset(preysense_ui::dpi::Thickness::uniform(4.0)),
                    RadiiTokens::CONTROL,
                    theme.button_hover,
                )?;
            }
            draw_animated_chevron(
                canvas,
                DipRect::new(global_card.x + pad, l.heading.center_y() - 7.0, 14.0, 14.0),
                settings_p,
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
            if settings_p > 0.001 {
                let clip_top = l.heading.bottom();
                let clip_h = (global_card.bottom() - clip_top).max(0.0);
                canvas.push_clip(DipRect::new(
                    global_card.x,
                    clip_top,
                    global_card.width,
                    clip_h,
                ));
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
                            state: state_for(TuningHit::Epo, !enabled),
                            automation_id: "Tuning.IntelEpoToggle".to_string(),
                        },
                    };
                    epo_sw.draw_with_motion(
                        canvas,
                        l.epo,
                        theme,
                        loc,
                        &self.motion,
                        NODE_TUNING_EPO_SW,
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
                            DipRect::new(global_card.x + pad, l.epo.bottom(), grw, 16.0),
                            &cap_fmt,
                            theme.text_secondary,
                            None,
                        )?;
                    }
                }
                if !self.adapter_preset_watts.is_empty() {
                    draw_separator(
                        canvas,
                        global_card.x + pad,
                        l.track(TuningSlider::Adapter).y - 26.0,
                        grw,
                        theme,
                    )?;
                    let mut adapter_slider = self.adapter_power_limit_slider.clone();
                    adapter_slider.title = ctx.tr(StringKey::AC_Adapter_Power_Limit).to_string();
                    adapter_slider.automation_id = "Tuning.SliderAdapter".to_string();

                    let track = l.track(TuningSlider::Adapter);
                    let adapter_hdr = slider_header(track);
                    adapter_slider.state = state_for(
                        TuningHit::Slider(TuningSlider::Adapter),
                        !enabled || !self.slider_enabled(TuningSlider::Adapter),
                    );
                    ThemedIcon::stroke("Lucide.Zap").draw(
                        canvas,
                        DipRect::new(
                            adapter_hdr.x,
                            adapter_hdr.center_y() - SettingSwitchRow::ICON_SIZE * 0.5,
                            SettingSwitchRow::ICON_SIZE,
                            SettingSwitchRow::ICON_SIZE,
                        ),
                        theme.icon_foreground,
                    )?;
                    let icon_hdr = DipRect::new(
                        adapter_hdr.x + SettingSwitchRow::ICON_STEP,
                        adapter_hdr.y,
                        (adapter_hdr.width - SettingSwitchRow::ICON_STEP).max(0.0),
                        adapter_hdr.height,
                    );
                    draw_index_slider(
                        canvas,
                        ctx,
                        &adapter_slider,
                        icon_hdr,
                        track,
                        &self.adapter_power_limit_label(),
                    )?;
                }
                if self.supports_coolboost {
                    draw_separator(canvas, global_card.x + pad, l.coolboost.y - 6.0, grw, theme)?;
                    let cb_sw = SettingSwitchRow {
                        title: ctx.tr(StringKey::CoolBoost).to_string(),
                        icon_key: Some("Lucide.Fan"),
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: self.coolboost_enabled,
                            on_text: None,
                            off_text: None,
                            state: state_for(TuningHit::CoolBoost, !enabled),
                            automation_id: "Tuning.CoolBoostSwitch".to_string(),
                        },
                    };
                    cb_sw.draw_with_motion(
                        canvas,
                        l.coolboost,
                        theme,
                        loc,
                        &self.motion,
                        NODE_TUNING_COOLBOOST_SW,
                    )?;
                }
                canvas.pop_clip();
            }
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

        canvas.pop_clip();
        let active_popup = self.popup(&l);
        let is_open = active_popup.is_some();
        let draw_boost = if is_open {
            self.boost_open
        } else {
            self.last_popup_boost
        };
        let popup_node = if draw_boost {
            NODE_BOOST_POPUP
        } else {
            NODE_MODE_POPUP
        };
        let popup_progress = self.motion.popup_progress(popup_node, is_open);
        let popup_geom = active_popup.or_else(|| {
            if popup_progress <= 0.001 {
                return None;
            }
            let (anchor, count) = if draw_boost && self.cpu_boost_supported && self.apply_cpu_boost
            {
                (
                    combo_rect(l.boost_mode, Self::BOOST_WIDTH),
                    super::common::CPU_BOOST_MODE_KEYS.len(),
                )
            } else if !draw_boost {
                (
                    combo_rect(l.mode, self.mode_dropdown.min_dropdown_width),
                    self.available_modes.len(),
                )
            } else {
                return None;
            };
            Some(DropdownPopup::new(anchor, l.viewport.rect, count))
        });
        if let Some(popup) = popup_geom {
            let hover = if is_open
                && let Some(TuningHit::Item(i)) = self.hover
            {
                Some(i)
            } else {
                None
            };
            let popup_dd = if draw_boost {
                boost_dropdown.as_ref().or(mode_dd.as_ref())
            } else {
                mode_dd.as_ref()
            };
            if let Some(dd) = popup_dd {
                popup.draw_animated(canvas, ctx, dd, hover, popup_progress)?;
            }
        }
        let tip_p = self.tooltip_motion.progress(&self.motion);
        let active_tip = self.tooltip_motion.active_key().or(self.last_warning_tip);
        if tip_p > 0.005 {
            let warning_target = if active_tip == Some(1) {
                self.intel_epo_conflict_warning
                    .as_deref()
                    .map(|text| (policy_warning_rect(l.policy), text.to_string()))
            } else if active_tip == Some(2) {
                self.gpu_warning(ctx)
                    .map(|text| (policy_warning_rect(l.gpu), text))
            } else {
                None
            };
            if let Some((wr, warn_text)) = warning_target {
                let tip_max_w = (bounds.width - 32.0).clamp(180.0, 320.0);
                let mut tip = Tooltip {
                    text: warn_text,
                    anchor: DipPoint::default(),
                };
                let tip_size = tip.measure_size(canvas, tip_max_w, loc)?;
                tip.anchor = Tooltip::anchor_above_or_below(
                    wr,
                    tip_size,
                    bounds,
                    viewport.rect.y + Tooltip::TARGET_GAP,
                );
                tip.draw_animated(canvas, tip_max_w, theme, loc, tip_p)?;
            }
        }
        viewport.draw_scrollbar(canvas, theme)?;
        if self.embedded {
            return Ok(());
        }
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
    fn game_overrides_hide_inherited_rows_and_never_emit_global_actions() {
        use crate::game_tuning::{GameEdit, GameTuning, Overrides};
        let ctx = HwViewContext::default();
        let mut modes = [Overrides::default(); 5];
        modes[power_mode_to_index(PowerMode::Turbo)] = Overrides {
            limits: true,
            pl1: Some(95),
            pl2: Some(140),
            gpu: true,
            gpu_watts: Some(125),
            ..Default::default()
        };
        let saved = GameTuning {
            enabled: true,
            mode: PowerMode::Turbo,
            overrides: Overrides::default(),
        };
        let mut view = ModeSettingsView::for_game(
            GameEdit {
                game_id: "g".into(),
                generation: 7,
                tuning: saved,
            },
            saved,
            modes,
            "Game".into(),
        );
        view.set_motion_allowed(false);
        let b = DipRect::new(0.0, 0.0, 576.0, 950.0);
        let mut tree = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut tree, &ctx, PxRect::new(0, 0, 576, 950));
        assert!(tree.get(1006).is_none() && tree.get(1010).is_none());
        let l = view.layout(b);
        click(&mut view, b, switch_rect(l.limits));
        assert!(view.apply_cpu_limits);
        let track = view.layout(b).track(TuningSlider::Pl1);
        click(
            &mut view,
            b,
            DipRect::new(track.x, track.y, 2.0, track.height),
        );
        view.activate(TuningHit::Mode);
        view.activate(TuningHit::Item(power_mode_to_index(PowerMode::Balanced)));
        let applied = view.drain_actions();
        assert!(
            !applied.is_empty()
                && applied
                    .iter()
                    .all(|a| matches!(a, HwViewAction::ApplyQuickTuningSession(_)))
        );
        let edit = view.game.as_ref().unwrap().edit.clone();
        assert_eq!(edit.tuning.mode, PowerMode::Balanced);
        assert_eq!(edit.tuning.overrides.pl1, Some(5));
        assert!(!edit.tuning.overrides.gpu);
        click(&mut view, b, l.viewport.footer);
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::SaveQuickTuningProfile(edit.clone())]
        );
        view.game_saved(edit.tuning);
        assert!(view.footer_surface(&ctx).buttons[0].state.disabled);
        click(&mut view, b, switch_rect(l.profile));
        assert!(!view.hardware_tuning_enabled);
        assert!(matches!(
            view.drain_actions().as_slice(),
            [HwViewAction::ApplyQuickTuningSession(e)] if !e.tuning.enabled
        ));
        click(&mut view, b, l.viewport.footer);
        assert!(
            matches!(view.drain_actions().as_slice(),[HwViewAction::SaveQuickTuningProfile(e)] if !e.tuning.enabled)
        );
    }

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
        assert!(v.unsaved_draft);
        assert!(v.drain_actions().is_empty());
        v.click_save();
        assert!(matches!(
            v.drain_actions().as_slice(),
            [HwViewAction::SaveTuningProfile {
                apply_cpu_thermal_limit: true,
                cpu_thermal_limit_celsius: Some(88),
                ..
            }]
        ));
        v.click_reset();
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::ResetTuningProfile(v.selected_mode)]
        );
    }
    #[test]
    fn pointer_dropdown_switches_and_footer_follow_dynamic_layout() {
        let ctx = HwViewContext::default();
        let mut v = ModeSettingsView::new();
        v.set_motion_allowed(false);
        let bounds = DipRect::new(0.0, 0.0, 540.0, 980.0);
        let l = v.layout(bounds);
        let mode = combo_rect(l.mode, v.mode_dropdown.min_dropdown_width);
        click(&mut v, bounds, mode);
        assert!(v.mode_dropdown.popup_open);
        assert!(!v.handle_key_down(0x1b, &ctx));
        assert!(v.drain_actions().is_empty());
        assert!(v.mode_dropdown.popup_open);
        let turbo = v.popup(&l).unwrap().item(4);
        click(&mut v, bounds, turbo);
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::SelectPerformanceMode(PowerMode::Turbo)]
        );
        assert!(!v.mode_dropdown.popup_open);
        assert!(v.apply_windows_power_mode);
        click(&mut v, bounds, switch_rect(l.windows));
        assert!(!v.apply_windows_power_mode);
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
        assert!(!v.apply_cpu_limits);
        click(&mut v, bounds, switch_rect(l.limits));
        assert!(v.apply_cpu_limits);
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
                HwViewAction::SaveTuningProfile {
                    apply_cpu_boost: true,
                    cpu_boost_mode: Some(2),
                    apply_cpu_limits: true,
                    apply_cpu_processor_policy: true,
                    apply_gpu_limits: true,
                    windows_power_mode: 0,
                    ..
                }
            ]
        ));
    }

    #[test]
    fn cpu_frequency_warning_icon_hovers_even_when_read_only() {
        let mut v = ModeSettingsView::new();
        v.intel_epo_conflict_warning = Some("Intel EPO active".to_string());
        let ctx = HwViewContext {
            can_write_hardware: false,
            ..HwViewContext::default()
        };
        let bounds = DipRect::new(0.0, 0.0, 540.0, v.measure_height_dip(&ctx));
        let wr = policy_warning_rect(v.layout(bounds).policy);
        assert!(v.handle_pointer_move(DipPoint::new(wr.center_x(), wr.center_y()), bounds, &ctx));
        assert_eq!(v.hover, Some(TuningHit::PolicyWarning));
    }

    #[test]
    fn battery_locks_gpu_power_limit_and_explains_why() {
        let ctx = HwViewContext::default();
        let mut v = ModeSettingsView::new();
        v.apply_gpu_limits = true;
        v.select_mode_index(power_mode_to_index(PowerMode::Eco));
        v.drain_actions();
        assert!(v.slider_enabled(TuningSlider::Gpu));
        v.on_battery = true;
        let bounds = DipRect::new(0.0, 0.0, 540.0, v.measure_height_dip(&ctx));
        let l = v.layout(bounds);

        assert!(!v.slider_enabled(TuningSlider::Gpu));
        assert_eq!(v.step_gpu_power_cap(1, Instant::now()), None);
        let sw = switch_rect(l.gpu);
        assert_ne!(
            v.hit(DipPoint::new(sw.center_x(), sw.center_y()), &l, &ctx),
            Some(TuningHit::Gpu)
        );
        let wr = policy_warning_rect(l.gpu);
        assert!(v.handle_pointer_move(DipPoint::new(wr.center_x(), wr.center_y()), bounds, &ctx));
        assert_eq!(v.hover, Some(TuningHit::GpuWarning));
        v.click_save();
        assert!(matches!(
            v.drain_actions().as_slice(),
            [HwViewAction::SaveTuningProfile { .. }]
        ));

        v.on_battery = false;
        assert!(v.slider_enabled(TuningSlider::Gpu));
        assert!(v.gpu_warning(&ctx).is_none());
        assert_eq!(
            v.hit(DipPoint::new(sw.center_x(), sw.center_y()), &l, &ctx),
            Some(TuningHit::Gpu)
        );
    }

    #[test]
    fn pointer_sliders_commit_once_on_release_and_never_cross_apply_gpu() {
        let ctx = HwViewContext::default();
        let mut v = ModeSettingsView::new();
        v.apply_cpu_limits = true;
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
            assert!(
                v.drain_actions().is_empty(),
                "per-mode tuning sliders stage drafts until footer Save"
            );
        }
        assert_eq!(v.pl2_row.watts, Some(250));
        assert_eq!(v.tau_seconds(), 449);
        assert_eq!(v.gpu_power_cap.draft_value, 175.0);
        v.click_save();
        assert!(matches!(
            v.drain_actions().as_slice(),
            [HwViewAction::SaveTuningProfile {
                pl1_watts: Some(250),
                pl2_watts: Some(250),
                tau_seconds: Some(449),
                gpu_power_cap_watts: Some(175),
                ..
            }]
        ));
    }

    #[test]
    fn cancel_restores_inherited_pl_and_clears_capture() {
        let mut v = ModeSettingsView::new();
        v.apply_cpu_limits = true;
        let ctx = HwViewContext::default();
        v.set_pl1_manual(None);
        let bounds = DipRect::new(0.0, 0.0, 540.0, v.measure_height_dip(&ctx));
        let r = v.layout(bounds).track(TuningSlider::Pl1);
        let pt = DipPoint::new(r.center_x(), r.center_y());
        assert!(v.handle_pointer_down(pt, MouseButton::Left, bounds, &ctx));
        assert!(v.pl1_row.watts.is_some());
        assert!(!v.handle_key_down(0x1b, &ctx));
        assert!(v.pl1_row.watts.is_some());
        v.cancel_pointer();
        assert_eq!(v.pl1_row.watts, None);
        assert!(!v.pl1_row.slider.debounce.is_drag_active());
        assert!(!v.handle_pointer_up(pt, MouseButton::Left, bounds, &ctx));
        assert!(v.drain_actions().is_empty());

        assert!(v.handle_pointer_down(pt, MouseButton::Left, bounds, &ctx));
        assert!(v.pl1_row.watts.is_some());
        v.cancel_pointer();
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
        v.poll_motion(Instant::now() + std::time::Duration::from_millis(200));
        assert!(v.handle_mouse_wheel(pt, -25.0, bounds, &ctx));
        let track = v.layout(bounds).track(TuningSlider::Adapter);
        click(&mut v, bounds, track);
        assert_eq!(
            v.drain_actions(),
            [HwViewAction::SetAdapterPowerLimitPreset(1)]
        );
        assert_eq!(v.adapter_power_limit_label(), "230 W");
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
        assert!(view.drain_actions().is_empty());
        view.click_save();
        assert!(matches!(
            view.drain_actions().as_slice(),
            [HwViewAction::SaveTuningProfile {
                gpu_power_cap_watts: Some(116),
                ..
            }]
        ));

        // Disabled hardware tuning / unsupported GPU mux / unsupported PROCHOT emit nothing.
        view.hardware_tuning_enabled = false;
        assert_eq!(view.step_gpu_power_cap(1, now), None);
        view.select_gpu_tile(GpuModeTile::DgpuOnly);
        view.click_reset();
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
        assert!(!view.unsaved_draft);
        view.set_prochot_draft_celsius(88);
        assert!(view.unsaved_draft);
        view.click_save();
        assert!(view.drain_actions().iter().any(|a| matches!(
            a,
            HwViewAction::SaveTuningProfile {
                apply_cpu_thermal_limit: true,
                cpu_thermal_limit_celsius: Some(88),
                ..
            }
        )));

        view.set_prochot_enabled(false);
        assert!(view.unsaved_draft);
        assert!(view.drain_actions().is_empty());
        view.click_save();
        assert!(view.drain_actions().iter().any(|a| matches!(
            a,
            HwViewAction::SaveTuningProfile {
                apply_cpu_thermal_limit: false,
                cpu_thermal_limit_celsius: None,
                ..
            }
        )));
    }

    #[test]
    fn tuning_notice_has_its_own_space_above_the_fixed_footer() {
        let mut view = ModeSettingsView::new();
        view.tuning_settings_expanded = true;
        view.intel_epo_supported = true;
        let base = view.body_height();
        view.intel_epo_status_text = "Override verification failed".to_string();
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
        assert_eq!(view.spec().width_dip, 1056);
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

    #[test]
    fn prochot_toggle_and_slider_are_exposed_in_uia_for_mode_and_game_tuning() {
        let ctx = HwViewContext {
            can_write_hardware: true,
            ..Default::default()
        };
        let status = CpuThermalLimitStatus {
            can_write: true,
            enabled: true,
            tj_max_celsius: Some(105),
            factory_celsius: Some(97),
            target_celsius: Some(88),
            minimum_celsius: 70,
            requires_reset: false,
        };

        // Mode tuning exposes toggle (1012) and slider (1032).
        let mut mode_view = ModeSettingsView::new();
        mode_view.hardware_tuning_enabled = true;
        mode_view.set_thermal_limit_status(status, Some(88));
        let mut mode_store = UiaTreeStore::new(Default::default(), 1);
        mode_view.register_uia(&mut mode_store, &ctx, PxRect::new(0, 0, 540, 1200));
        assert_eq!(
            mode_store.get(1012).map(|n| n.automation_id.as_str()),
            Some("Tuning.CpuThermalLimitToggle")
        );
        assert_eq!(
            mode_store.get(1032).map(|n| n.automation_id.as_str()),
            Some("Tuning.SliderThermal")
        );
        assert_eq!(
            mode_store.get(1032).and_then(|n| n.value.as_deref()),
            Some("88 °C")
        );

        // Quick Game Tuning exposes toggle (1031) and slider (1032) and accepts UIA range updates.
        let tuning = crate::game_tuning::GameTuning {
            enabled: true,
            mode: PowerMode::Performance,
            overrides: crate::game_tuning::Overrides {
                thermal_limit: true,
                thermal_limit_celsius: Some(88),
                ..Default::default()
            },
        };
        let edit = crate::game_tuning::GameEdit {
            game_id: "demo".into(),
            generation: 1,
            tuning,
        };
        let mut game_view =
            ModeSettingsView::for_game(edit, tuning, [Default::default(); 5], "Demo".into());
        game_view.hardware_tuning_enabled = true;
        game_view.set_thermal_limit_status(status, Some(88));
        let mut game_store = UiaTreeStore::new(Default::default(), 1);
        game_view.register_uia(&mut game_store, &ctx, PxRect::new(0, 0, 460, 1200));
        assert_eq!(
            game_store.get(1031).map(|n| n.automation_id.as_str()),
            Some("Tuning.CpuThermalLimitToggle")
        );
        assert_eq!(
            game_store.get(1032).map(|n| n.automation_id.as_str()),
            Some("Tuning.SliderThermal")
        );
        assert!(game_view.handle_uia_range_value("Tuning.SliderThermal", 86.0, &ctx));
        assert_eq!(game_view.thermal_limit_editor.ui_state().draft_target_c, 86);
    }

    #[test]
    fn expanding_tuning_uses_painted_switches_and_clips_unrevealed_sliders() {
        let ctx = HwViewContext::default();
        let mut v = ModeSettingsView::new();
        v.set_motion_allowed(true);
        let origin = PxRect::new(0, 0, 540, 900);
        let bounds = ctx.client_bounds(origin);
        let before = v.layout(bounds);
        click(&mut v, bounds, switch_rect(before.limits));
        let opening = v.layout(bounds);
        let policy = switch_rect(opening.policy);
        let pt = DipPoint::new(policy.center_x(), policy.center_y());
        assert_eq!(opening.policy, before.policy);
        v.handle_pointer_move(pt, bounds, &ctx);
        assert_eq!(v.hover, Some(TuningHit::Policy));
        let mut store = UiaTreeStore::new(Default::default(), 1001);
        v.register_uia(&mut store, &ctx, origin);
        assert!(store.get(1006).unwrap().is_offscreen);
        v.poll_motion(Instant::now() + std::time::Duration::from_millis(200));
        let opened = v.layout(bounds);
        assert!(opened.policy.y > before.policy.y);
        v.register_uia(&mut store, &ctx, origin);
        assert_eq!(
            store.get(1006).unwrap().bounds_screen_px,
            ctx.dpi.dip_to_px_rect(opened.track(TuningSlider::Pl1))
        );
    }

    #[test]
    fn collapsible_sections_animate_165ms_expand_120ms_collapse_and_snap_on_reduced_motion() {
        let mut view = ModeSettingsView::new();
        view.motion.set_animations_allowed(true);
        let bounds = DipRect::new(0.0, 0.0, 540.0, 900.0);

        // Expand Global Tuning Settings -> active 165 ms ease-out track.
        let heading = view.layout(bounds).heading;
        click(&mut view, bounds, heading);
        assert!(view.tuning_settings_expanded);
        assert!(view.next_deadline().is_some());
        let mid_h = view.global_tuning_card_height_for(true);
        assert!((mid_h - 44.0).abs() < 0.5);
        assert!(view.poll_motion(Instant::now() + std::time::Duration::from_millis(80)));
        let partial_h = view.global_tuning_card_height_for(true);
        assert!(partial_h > 44.0 && partial_h < view.global_tuning_card_height());
        assert!(view.poll_motion(Instant::now() + std::time::Duration::from_millis(200)));
        assert_eq!(
            view.global_tuning_card_height_for(true),
            view.global_tuning_card_height()
        );
        assert!(view.next_deadline().is_none());

        // Collapse Global Tuning Settings -> active 120 ms ease-in track, then idle.
        let heading = view.layout(bounds).heading;
        click(&mut view, bounds, heading);
        assert!(!view.tuning_settings_expanded);
        assert!(view.next_deadline().is_some());
        assert!(view.poll_motion(Instant::now() + std::time::Duration::from_millis(150)));
        assert!(view.next_deadline().is_none());

        // Reduced motion snaps immediately with zero timers.
        view.set_reduced_motion(true);
        let limits = view.layout(bounds).limits;
        click(&mut view, bounds, switch_rect(limits));
        assert!(view.apply_cpu_limits);
        assert!(view.next_deadline().is_none());
        assert_eq!(view.cpu_card_height_for(true), view.cpu_card_height());
    }

    #[test]
    fn cpu_card_height_is_content_driven_without_double_section_gap() {
        let mut view = ModeSettingsView::new();
        view.cpu_boost_supported = true;
        view.cpu_limits_supported = true;
        view.thermal_limit_supported = true;
        view.cpu_policy_supported = true;
        view.hybrid_cpu = true;
        view.apply_cpu_boost = false;
        view.apply_cpu_limits = false;
        view.apply_cpu_policy = false;
        view.set_reduced_motion(true);

        let pad = SpacingTokens::CARD_PADDING;
        let hdr = SpacingTokens::SETTING_HEADER_HEIGHT;
        let gap = SpacingTokens::CARD_SECTION_GAP;
        let expected_collapsed = pad + 4.0 * hdr + 3.0 * gap + pad;
        assert_eq!(view.cpu_card_height(), expected_collapsed);

        let bounds = DipRect::new(0.0, 0.0, 960.0, 720.0);
        let l = view.layout(bounds);
        assert_eq!(l.cpu.height, expected_collapsed);
        assert_eq!(l.boost.y - l.cpu.y, pad);
        assert_eq!(l.limits.y - l.boost.bottom(), gap);
        assert_eq!(l.thermal.y - l.limits.bottom(), gap);
        assert_eq!(l.policy.y - l.thermal.bottom(), gap);
        assert_eq!(l.cpu.bottom() - l.policy.bottom(), pad);

        // Hiding PROCHOT removes both the row and its inter-section gap cleanly.
        view.thermal_limit_supported = false;
        let expected_three = pad + 3.0 * hdr + 2.0 * gap + pad;
        assert_eq!(view.cpu_card_height(), expected_three);
        let l3 = view.layout(bounds);
        assert_eq!(l3.policy.y - l3.limits.bottom(), gap);
        assert_eq!(l3.cpu.bottom() - l3.policy.bottom(), pad);

        // Expanding limits + thermal derives height directly from body heights.
        view.thermal_limit_supported = true;
        view.apply_cpu_limits = true;
        view.thermal_limit_editor
            .apply_status(CpuThermalLimitStatus {
                can_write: true,
                enabled: true,
                tj_max_celsius: Some(105),
                factory_celsius: Some(97),
                target_celsius: Some(90),
                minimum_celsius: 70,
                requires_reset: false,
            });
        let expected_expanded = expected_collapsed + 180.0 + 66.0;
        assert_eq!(view.cpu_card_height(), expected_expanded);
        let lx = view.layout(bounds);
        assert_eq!(lx.cpu.bottom() - lx.policy.bottom(), pad);
    }

    #[test]
    fn prochot_readout_hydrates_live_values_and_defaults_to_em_dash_when_absent() {
        let mut view = ModeSettingsView::new();
        let ctx = HwViewContext::default();
        assert!(!view.apply_cpu_limits);
        assert!(view.apply_windows_power_mode);

        assert_eq!(view.active_thermal_limit_text(), preysense_i18n::EM_DASH);
        assert!(view.tj_max_label(&ctx).contains(preysense_i18n::EM_DASH));

        view.set_thermal_limit_status(
            CpuThermalLimitStatus {
                can_write: true,
                enabled: true,
                tj_max_celsius: Some(105),
                factory_celsius: Some(100),
                target_celsius: Some(92),
                minimum_celsius: 70,
                requires_reset: false,
            },
            Some(92),
        );
        assert!(view.thermal_limit_supported);
        assert_eq!(view.thermal_slider.min, 70.0);
        assert_eq!(view.thermal_slider.max, 105.0);
        view.set_prochot_draft_celsius(88);
        assert_eq!(view.active_thermal_limit_text(), "92 °C");
        assert_eq!(view.tj_max_label(&ctx), "Tj-Max 105 °C");
        for locale in Locale::ALL {
            let ctx = HwViewContext {
                locale,
                ..Default::default()
            };
            let mut store = UiaTreeStore::new(Default::default(), 1);
            view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 540, 900));
            let title = &store.get(1012).unwrap().name;
            assert_eq!(title, ctx.tr(StringKey::CPU_Thermal_Limit_Title));
            assert!(!title.contains("PROCHOT"));
            let label = view.tj_max_label(&ctx);
            assert!(label.starts_with("Tj-Max"));
            assert!(label.contains("105 °C"));
            assert!(!label.contains("PROCHOT"));
        }
    }

    #[test]
    fn adapter_presets_filter_to_model_without_auto_or_135w_and_hide_when_empty() {
        let mut view = ModeSettingsView::new();
        let ctx = HwViewContext::default();
        let bounds = DipRect::new(0.0, 0.0, 540.0, 600.0);
        view.tuning_settings_expanded = true;

        assert_eq!(view.adapter_preset_watts, vec![180, 230, 330]);
        assert_eq!(view.adapter_power_limit_slider.min, 0.0);
        assert_eq!(view.adapter_power_limit_slider.max, 2.0);

        view.set_adapter_presets(vec![180, 230, 330], Some(230));
        assert!(!view.adapter_power_limit_slider.state.disabled);
        assert_eq!(view.adapter_power_limit_slider.draft_value, 1.0);
        assert_eq!(view.adapter_power_limit_label(), "230 W");
        for idx in 0..view.adapter_preset_watts.len() {
            view.adapter_power_limit_slider
                .set_value_from_code(idx as f64);
            let label = view.adapter_power_limit_label();
            assert_ne!(label, "Auto");
            assert_ne!(label, "135 W");
        }

        // Unmatched active wattage falls back to index 0 (first verified preset).
        view.set_adapter_presets(vec![180, 230, 330], Some(135));
        assert_eq!(view.adapter_power_limit_slider.draft_value, 0.0);
        assert_eq!(view.adapter_power_limit_label(), "180 W");

        // Out-of-range commit index clamps to 0..presets.len().
        view.commit(TuningSlider::Adapter, 99.0);
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::SetAdapterPowerLimitPreset(2)]
        );

        // Empty presets disable and hide the slider, its height slot, and UIA node.
        view.set_adapter_presets(vec![], None);
        assert!(view.adapter_power_limit_slider.state.disabled);
        assert_eq!(view.adapter_power_limit_slider.min, 0.0);
        assert_eq!(view.adapter_power_limit_slider.max, 0.0);
        assert_eq!(view.adapter_power_limit_slider.draft_value, 0.0);
        assert_eq!(view.adapter_power_limit_label(), preysense_i18n::EM_DASH);
        assert!(!view.slider_enabled(TuningSlider::Adapter));
        assert_eq!(view.global_tuning_body_height(false), 0.0);
        assert_eq!(
            view.layout(bounds).track(TuningSlider::Adapter),
            DipRect::ZERO
        );
        let mut store = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 540, 600));
        assert!(store.get(1018).is_none());
    }

    #[test]
    fn gpu_power_cap_range_follows_vbios_limits_and_tau_uses_dynamic_factory_stop() {
        let mut view = ModeSettingsView::new();
        let ctx = HwViewContext::default();

        // VBIOS range overrides the unhydrated 175 W default both downward and upward.
        view.set_gpu_power_cap_range(Some(50), Some(140), None);
        assert_eq!(view.gpu_power_cap.min, 50.0);
        assert_eq!(view.gpu_power_cap.max, 140.0);
        assert_eq!(view.gpu_power_cap.draft_value, 140.0);

        view.set_gpu_power_cap_range(Some(5), Some(200), Some(185));
        assert_eq!(view.gpu_power_cap.min, 5.0);
        assert_eq!(view.gpu_power_cap.max, 200.0);
        assert_eq!(view.gpu_power_cap.draft_value, 185.0);

        // Missing discovery falls back to unprobed default max (250 W) while preserving saved value.
        view.set_gpu_power_cap_range(None, None, Some(130));
        assert_eq!(view.gpu_power_cap.min, 5.0);
        assert_eq!(view.gpu_power_cap.max, 250.0);
        assert_eq!(view.gpu_power_cap.draft_value, 130.0);

        // Dynamic factory Tau stop is inserted only when supplied for the active mode (no fixed 56 s).
        view.set_factory_tau([None; 5]);
        view.set_tau_seconds(None);
        assert!(!view.tau_stops.contains(&56));
        assert_eq!(view.tau_label(&ctx), ctx.tr(StringKey::Off));

        let mut defaults = [None; 5];
        defaults[power_mode_to_index(view.selected_mode)] = Some(56);
        view.set_factory_tau(defaults);
        assert!(view.tau_stops.contains(&56));
        assert_eq!(view.tau_seconds(), 56);
        assert_eq!(view.tau_label(&ctx), "56 s");

        // Another mode without a 56 s factory default does not carry over 56 s.
        view.selected_mode = PowerMode::Turbo;
        view.set_tau_seconds(None);
        assert!(!view.tau_stops.contains(&56));
        assert_eq!(view.tau_label(&ctx), ctx.tr(StringKey::Off));
    }

    #[test]
    fn cpu_frequency_toggle_and_sliders_unlock_when_epo_warning_clears() {
        let ctx = HwViewContext::default();
        let mut view = ModeSettingsView::new();
        view.cpu_policy_supported = true;
        view.hybrid_cpu = true;
        view.apply_cpu_policy = false;
        view.intel_epo_supported = true;
        view.intel_epo_blocking = true;
        view.intel_epo_conflict_warning = Some("Intel EPO active".to_owned());

        let bounds = DipRect::new(0.0, 0.0, 540.0, view.measure_height_dip(&ctx));
        let policy_sw = switch_rect(view.layout(bounds).policy);

        // Locked while warning is present.
        assert_eq!(
            view.hit(
                DipPoint::new(policy_sw.center_x(), policy_sw.center_y()),
                &view.layout(bounds),
                &ctx
            ),
            None
        );
        assert!(!view.slider_enabled(TuningSlider::PCore));
        assert!(!view.slider_enabled(TuningSlider::ECore));
        let mut locked_uia = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut locked_uia, &ctx, PxRect::new(0, 0, 540, 600));
        assert!(!locked_uia.get(1015).unwrap().is_enabled);
        assert!(!locked_uia.get(1016).unwrap().is_enabled);

        // Toggling Intel EPO Override emits SetIntelEpoOwnership(true), then (false).
        view.tuning_settings_expanded = true;
        let epo_bounds = DipRect::new(0.0, 0.0, 540.0, view.measure_height_dip(&ctx));
        let epo_sw = switch_rect(view.layout(epo_bounds).epo);
        click(&mut view, epo_bounds, epo_sw);
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::SetIntelEpoOwnership(true)]
        );
        click(&mut view, epo_bounds, epo_sw);
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::SetIntelEpoOwnership(false)]
        );

        // Clearing warning without clearing blocking stays locked until blocking clears;
        // once blocking is false, warning text alone must NOT lock the sliders (#196).
        view.intel_epo_conflict_warning = Some("Transient EPO error".to_owned());
        view.intel_epo_blocking = false;
        let unlocked_bounds = DipRect::new(0.0, 0.0, 540.0, view.measure_height_dip(&ctx));
        let unlocked_policy_sw = switch_rect(view.layout(unlocked_bounds).policy);
        click(&mut view, unlocked_bounds, unlocked_policy_sw);
        assert!(view.apply_cpu_policy);
        assert!(view.slider_enabled(TuningSlider::PCore));
        assert!(view.slider_enabled(TuningSlider::ECore));
        let mut unlocked_uia = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut unlocked_uia, &ctx, PxRect::new(0, 0, 540, 600));
        assert!(unlocked_uia.get(1015).unwrap().is_enabled);
        assert!(unlocked_uia.get(1016).unwrap().is_enabled);
        view.intel_epo_conflict_warning = None;
    }

    fn probed(min: u32, max: u32, windows: Option<u32>) -> FrequencyBaseline {
        FrequencyBaseline {
            hardware_min_mhz: Some(min),
            hardware_max_mhz: Some(max),
            windows_baseline_ac: windows,
            ..Default::default()
        }
    }

    fn click_at_mhz(v: &mut ModeSettingsView, bounds: DipRect, id: TuningSlider, mhz: f64) {
        let track = v.layout(bounds).track(id);
        let x = v.slider_mut(id).stop_center_x(track, mhz);
        click(v, bounds, DipRect::new(x - 1.0, track.y, 2.0, track.height));
    }

    #[test]
    fn cpu_frequency_unlimited_sits_right_and_saves_csharp_caps() {
        let ctx = HwViewContext::default();
        let mut v = ModeSettingsView::new();
        v.set_motion_allowed(false);
        v.apply_cpu_policy = true;
        v.set_cpu_frequency_baselines(probed(2700, 5400, Some(0)), probed(2000, 4000, Some(3000)));
        v.set_cpu_frequency_caps(None, None);
        let p = &v.p_core_max_freq.slider;
        assert_eq!((p.min, p.max, p.draft_value), (2700.0, 5450.0, 5450.0));
        assert_eq!(p.format_display_value(), "Unlimited");
        assert_eq!(v.e_core_max_freq.slider.format_display_value(), "3000 MHz");
        let bounds = DipRect::new(0.0, 0.0, 540.0, 1200.0);

        // Left end is the base frequency, never Unlimited.
        let track = v.layout(bounds).track(TuningSlider::PCore);
        click(&mut v, bounds, DipRect::new(track.x, track.y, 2.0, track.height));
        assert_eq!(v.cpu_frequency_caps(), [Some(2700), None]);

        // Unlimited is explicit while Windows caps the E-cores; arrow/Home/End nav keys are disabled.
        click_at_mhz(&mut v, bounds, TuningSlider::ECore, 4050.0);
        assert_eq!(v.cpu_frequency_caps()[1], Some(0));
        assert_eq!(v.e_core_max_freq.slider.format_display_value(), "Unlimited");
        assert!(!v.handle_key_down(0x25, &ctx));
        assert!(!v.handle_key_down(0x22, &ctx));
        assert!(!v.handle_key_down(0x24, &ctx));
        assert!(!v.handle_key_down(0x23, &ctx));
        assert_eq!(v.cpu_frequency_caps()[1], Some(0));

        // Matching the static Windows baseline clears the override.
        click_at_mhz(&mut v, bounds, TuningSlider::ECore, 3000.0);
        assert_eq!(v.cpu_frequency_caps()[1], None);
        assert!(!v.e_core_max_freq.slider.is_overridden);
        assert!(v.drain_actions().is_empty());

        v.click_save();
        assert!(matches!(
            v.drain_actions().as_slice(),
            [HwViewAction::SaveTuningProfile {
                p_core_max_mhz: Some(2700),
                e_core_max_mhz: None,
                ..
            }]
        ));
    }

    #[test]
    fn non_hybrid_cpu_uses_the_plain_max_frequency_label() {
        let ctx = HwViewContext::default();
        let mut v = ModeSettingsView::new();
        v.hybrid_cpu = false;
        v.apply_cpu_policy = true;
        v.sync_locale(&ctx);
        assert_eq!(v.p_core_max_freq.slider.title, "Max Frequency");
        assert_eq!(
            v.p_core_max_freq.slider.max_value_text.as_deref(),
            Some("Unlimited")
        );
        let mut tree = UiaTreeStore::new(Default::default(), 1);
        v.register_uia(&mut tree, &ctx, PxRect::new(0, 0, 540, 1200));
        let node = tree.get(1015).unwrap();
        assert_eq!(node.name, "Max Frequency");
        assert_eq!(node.value.as_deref(), Some("Unlimited"));
        assert_eq!(node.range_value.unwrap().max, 10_050.0);
        assert!(tree.get(1016).is_none());
    }

    #[test]
    fn game_frequency_inherits_the_mode_cap_and_stores_only_real_overrides() {
        use crate::game_tuning::{GameEdit, GameTuning, Overrides};
        let ctx = HwViewContext::default();
        let mut modes = [Overrides::default(); 5];
        modes[power_mode_to_index(PowerMode::Turbo)] = Overrides {
            frequency: true,
            p_core: Some(4400),
            ..Default::default()
        };
        let saved = GameTuning {
            enabled: true,
            mode: PowerMode::Turbo,
            overrides: Overrides {
                frequency: true,
                ..Default::default()
            },
        };
        let edit = GameEdit {
            game_id: "g".into(),
            generation: 1,
            tuning: saved,
        };
        let mut v = ModeSettingsView::for_game(edit, saved, modes, "Game".into());
        v.set_motion_allowed(false);
        v.set_cpu_frequency_baselines(probed(2700, 5400, None), probed(2000, 4000, Some(3000)));
        assert_eq!(v.p_core_max_freq.mhz(), 4400);
        assert!(!v.p_core_max_freq.slider.is_overridden);
        assert_eq!(v.e_core_max_freq.mhz(), 3000);
        let bounds = DipRect::new(0.0, 0.0, 576.0, 1200.0);
        let p_core = |v: &ModeSettingsView| v.game.as_ref().unwrap().edit.tuning.overrides.p_core;

        click_at_mhz(&mut v, bounds, TuningSlider::PCore, 5450.0);
        assert_eq!(p_core(&v), Some(0));
        assert_eq!(v.p_core_max_freq.slider.format_display_value(), "Unlimited");
        assert!(!v.handle_key_down(0x25, &ctx));
        assert_eq!(p_core(&v), Some(0));
        click_at_mhz(&mut v, bounds, TuningSlider::PCore, 4400.0);
        assert_eq!(p_core(&v), None);
        assert_eq!(v.p_core_max_freq.mhz(), 4400);
        assert!(
            v.drain_actions()
                .iter()
                .all(|a| matches!(a, HwViewAction::ApplyQuickTuningSession(_)))
        );
    }

    #[test]
    fn windows_power_mode_dash_stays_within_embedded_pane_on_mode_switch() {
        let mut v = ModeSettingsView::new();
        v.embedded = true;
        v.set_motion_allowed(true);
        let pane_bounds = DipRect::new(0.0, 48.0, 448.0, 720.0);
        let l = v.layout(pane_bounds);

        // Painting records the pane geometry even before any pointer event seeds motion.
        v.last_windows_choices.set(Some(l.windows_choices));
        assert!(v.motion.indicator_x(NODE_TUNING_WINDOWS_TABS).is_none());

        // Switching performance modes from Balanced -> Best Performance must slide
        // strictly inside the 448 DIP embedded pane (never out to 1056 DIP).
        v.sync_windows_power_mode_selection(true, WindowsPowerModeChoice::BestPerformance);
        let mid_x = v
            .motion
            .indicator_x(NODE_TUNING_WINDOWS_TABS)
            .expect("indicator slide started");
        assert!(
            mid_x >= l.windows_choices.x && mid_x <= l.windows_choices.right(),
            "indicator x {mid_x} escaped embedded windows_choices {:?}",
            l.windows_choices
        );

        // Switching from disabled -> enabled snaps without animating from a stale tab.
        v.sync_windows_power_mode_selection(false, WindowsPowerModeChoice::BestPowerEfficiency);
        assert!(v.motion.indicator_x(NODE_TUNING_WINDOWS_TABS).is_none());
        v.sync_windows_power_mode_selection(true, WindowsPowerModeChoice::Balanced);
        assert!(v.motion.indicator_x(NODE_TUNING_WINDOWS_TABS).is_none());
    }
}
