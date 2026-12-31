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
//! - P/E max-frequency rows inherit the selected mode's cap, then the Windows baseline.

use std::cell::RefCell;
use std::time::Instant;

use preysense_config::schema::WindowsPowerMode;
use preysense_contracts::{FanControlMode, PowerMode};
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, CollapsibleSection, CpuFrequencySliderRow, CpuPowerLimitSliderRow,
    GameCardItem, LabeledTabSwitcher, PortraitGameCard, RectangularSwitch, SegmentedTabs,
    SettingDropdownRow, SettingSliderRow, SettingSwitchRow, TextBox, WindowFooterSurface,
    WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaRangeState, UiaTreeStore};

use super::artwork_cache::{PortraitArtworkCache, earliest_deadline};
use super::games::RoundedArtworkCache;
use super::mode_settings::frequency::{
    FrequencyBaseline, ResolvedFrequency, frequency_override, resolve_game,
};
use super::overlay_settings::PopupLayout;
use crate::automation_ids;
use crate::game_config_state::{GameConfigDraft, GameConfigEditor};
use crate::game_tuning::Overrides;
use crate::tuning_view_state::{
    DEFAULT_GPU_POWER_CAP_WATTS, DEFAULT_UNPROBED_GPU_MAX_WATTS, USER_PL_MIN_WATTS,
};
use crate::window_specs::WindowSurfaceId;
use preysense_ui::window::MouseButton;

use super::common::{
    EditorViewport, HwViewAction, HwViewContext, HwViewSurface, draw_localized_title_bar,
    draw_separator, finish_uia_root, power_mode_label, power_mode_to_index, push_close_button_uia,
    push_footer_buttons_uia, push_uia_node, standard_content_rect,
};

const LAUNCH_DETECTION_REVEAL_ID: u64 = 0x3710;
const TUNING_REVEAL_ID: u64 = 0x3711;
const POLICY_REVEAL_ID: u64 = 0x3712;
const LAUNCH_DETECTION_BODY_HEIGHT: f32 = 4.0 * 38.0 + 4.0 + 28.0;
const SECTION_CARD_GAP: f32 = 10.0;
const GENERAL_MAIN_CARD_H: f32 = 132.0 + 2.0 * SpacingTokens::CARD_PADDING;
const ADVANCED_HEADER_H: f32 = 26.0;
/// Slider indices: PL1, PL2, then the P-core and E-core max-frequency rows.
const P_CORE_SLIDER: usize = 2;
const E_CORE_SLIDER: usize = 3;

/// Active tab in `GameConfigView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GameConfigTab {
    #[default]
    General,
    Performance,
}

use super::common::CPU_BOOST_MODE_KEYS as BOOST_MODE_KEYS;

fn tau_index_for_seconds(seconds: Option<i32>) -> usize {
    let steps = preysense_driver::msr::TAU_SLIDER_STEPS;
    let Some(sec) = seconds.filter(|&v| v >= 0) else {
        return 0;
    };
    let target = sec;
    steps
        .iter()
        .enumerate()
        .min_by_key(|(_, v)| (**v - target).unsigned_abs())
        .map(|(i, _)| i)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Tab(GameConfigTab),
    Field(usize),
    Art(usize),
    Expand,
    Admin,
    Profile,
    Mode,
    ModeItem(usize),
    WindowsOverride,
    WindowsMode(WindowsPowerMode),
    Boost,
    BoostMode,
    BoostItem(usize),
    Limits,
    Thermal,
    Policy,
    Slider(usize),
    Gpu,
    FanOverride,
    Fan(FanControlMode),
    Remove,
    Save,
}

pub(super) fn windows_mode_at(rect: DipRect, pt: DipPoint) -> Option<WindowsPowerMode> {
    let idx = SegmentedTabs::segment_at(rect, 3, SpacingTokens::SEGMENTED_TAB_GAP, pt)?;
    [
        WindowsPowerMode::Efficiency,
        WindowsPowerMode::Balanced,
        WindowsPowerMode::Performance,
    ]
    .get(idx)
    .copied()
}

pub(super) fn fan_at(rect: DipRect, pt: DipPoint) -> Option<FanControlMode> {
    let idx = SegmentedTabs::segment_at(rect, 3, SpacingTokens::SEGMENTED_TAB_GAP, pt)?;
    [
        FanControlMode::Auto,
        FanControlMode::Max,
        FanControlMode::Custom,
    ]
    .get(idx)
    .copied()
}

pub(super) fn drag_power(row: &mut CpuPowerLimitSliderRow, track: DipRect, x: f32, commit: bool) {
    row.slider.state.pressed = !commit;
    let watts = row.slider.drag_to_x(track, x, Instant::now());
    if commit {
        row.slider.end_drag();
        row.set_watts(Some(watts as u32));
    }
}

pub(super) fn cancel_power(row: &mut CpuPowerLimitSliderRow) {
    row.slider.state.pressed = false;
    row.slider.end_drag();
    row.set_watts(row.watts);
}

struct Layout {
    viewport: EditorViewport,
    card: DipRect,
    advanced_card: DipRect,
    perf_profile_card: DipRect,
    perf_mode_card: DipRect,
    perf_windows_card: DipRect,
    perf_cpu_card: DipRect,
    perf_gpu_card: DipRect,
    perf_fan_card: DipRect,
    tabs: DipRect,
    preview: DipRect,
    fields: [DipRect; 7],
    art: [DipRect; 1],
    expand: DipRect,
    admin: DipRect,
    profile: DipRect,
    mode: DipRect,
    windows_toggle: DipRect,
    windows_tabs: DipRect,
    boost: DipRect,
    boost_dropdown: DipRect,
    limits: DipRect,
    limits_open: bool,
    thermal: DipRect,
    thermal_open: bool,
    thermal_slider: DipRect,
    policy: DipRect,
    /// Revealed height of the P/E rows below `policy`.
    policy_body: f32,
    tracks: [DipRect; 7],
    tau: DipRect,
    gpu: DipRect,
    gpu_slider: DipRect,
    fan_toggle: DipRect,
    fan: DipRect,
}

const PERF_LIMITS_BODY_H: f32 = 168.0;
const PERF_THERMAL_BODY_H: f32 = 58.0;
const PERF_BOOST_BODY_H: f32 = 44.0;
const PERF_GPU_BODY_H: f32 = 58.0;
const TAU_SLIDER: usize = 4;
const GPU_SLIDER: usize = 5;
const THERMAL_SLIDER: usize = 6;

fn launch_detection_label_width(row_width: f32) -> f32 {
    ((row_width - 12.0) * 0.30).clamp(140.0, 172.0)
}

impl Layout {
    #[allow(clippy::too_many_arguments)]
    fn new(
        bounds: DipRect,
        viewport: EditorViewport,
        policy_body: f32,
        advanced_reveal: f32,
        profile_enabled: bool,
        windows_open: bool,
        boost_open: bool,
        limits_open: bool,
        thermal_supported: bool,
        thermal_open: bool,
        gpu_open: bool,
        fan_override_open: bool,
    ) -> Self {
        let card_top = viewport.rect.y - viewport.scroll.scroll_y;
        let full_card = standard_content_rect(
            bounds,
            card_top,
            viewport.scroll.content_height,
        );
        let card = DipRect::new(
            full_card.x,
            full_card.y,
            full_card.width,
            GENERAL_MAIN_CARD_H.min(full_card.height),
        );
        let pad = SpacingTokens::CARD_PADDING;
        let x = card.x + pad;
        let w = card.width - 2.0 * pad;
        let y = card.y + pad;
        let tabs = standard_content_rect(
            bounds,
            bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 8.0,
            38.0,
        );
        // General Card 1: 2:3 cover art preview on left
        // + Display Name (+ Refresh artwork button) and Game Executable on right.
        let preview = DipRect::new(x, y, 88.0, 132.0);
        let side_x = x + 104.0;
        let side_w = (w - 104.0).max(100.0);
        let art_btn = 34.0;
        let display_name = DipRect::new(
            side_x,
            y + 18.0,
            (side_w - art_btn - 8.0).max(60.0),
            34.0,
        );
        let art = [DipRect::new(
            side_x + side_w - art_btn,
            display_name.y,
            art_btn,
            art_btn,
        )];
        let exe_rect = DipRect::new(side_x, y + 86.0, side_w, 34.0);

        // General Card 2: Separate Advanced (Launch & Detection) card, collapsed by default.
        let adv_top = card.bottom() + SECTION_CARD_GAP;
        let adv_body_h = (LAUNCH_DETECTION_BODY_HEIGHT * advanced_reveal).max(0.0);
        let adv_inner_gap = if advanced_reveal > 0.001 { 8.0 * advanced_reveal } else { 0.0 };
        let advanced_card = DipRect::new(
            card.x,
            adv_top,
            card.width,
            pad * 2.0 + ADVANCED_HEADER_H + adv_inner_gap + adv_body_h,
        );
        let expand = DipRect::new(x, adv_top + pad, w, ADVANCED_HEADER_H);
        let adv_body_y = expand.bottom() + 8.0;
        let label_w = launch_detection_label_width(w);
        let adv_input = |i: f32| {
            DipRect::new(
                x + label_w + 12.0,
                adv_body_y + i * 38.0,
                w - label_w - 12.0,
                32.0,
            )
        };
        let fields = [
            display_name,
            DipRect::ZERO, // Install Directory removed from UI
            exe_rect,
            adv_input(2.0), // Launch Target override
            adv_input(0.0), // Launch Arguments
            adv_input(1.0), // Working Directory
            adv_input(3.0), // Additional Executables
        ];
        let admin = DipRect::new(x, adv_body_y + 4.0 * 38.0 + 4.0, w, 28.0);

        // Performance tab: grouped cards matching Tuning window (no fan curve).
        let profile = DipRect::new(x, card_top + pad, w, 28.0);
        let perf_profile_card = DipRect::new(card.x, card_top, card.width, pad * 2.0 + 28.0);
        let mode_top = perf_profile_card.bottom() + SECTION_CARD_GAP;
        let mode = DipRect::new(x, mode_top + pad, w, 34.0);
        let perf_mode_card = if profile_enabled {
            DipRect::new(card.x, mode_top, card.width, pad * 2.0 + 34.0)
        } else {
            DipRect::ZERO
        };

        let windows_top = perf_mode_card.bottom() + SECTION_CARD_GAP;
        let windows_toggle = DipRect::new(x, windows_top + pad, w, 28.0);
        let windows_tabs = if windows_open {
            DipRect::new(x, windows_toggle.bottom() + 12.0, w, 38.0)
        } else {
            DipRect::ZERO
        };
        let perf_windows_card = if profile_enabled {
            let h = if windows_open {
                pad * 2.0 + 28.0 + 12.0 + 38.0
            } else {
                pad * 2.0 + 28.0
            };
            DipRect::new(card.x, windows_top, card.width, h)
        } else {
            DipRect::ZERO
        };

        let cpu_top = if profile_enabled {
            perf_windows_card.bottom() + SECTION_CARD_GAP
        } else {
            perf_profile_card.bottom() + SECTION_CARD_GAP
        };
        let boost = DipRect::new(x, cpu_top + pad, w, 28.0);
        let boost_dropdown = if boost_open {
            DipRect::new(x, boost.bottom() + 10.0, w, 34.0)
        } else {
            DipRect::ZERO
        };
        let boost_extra = if boost_open { PERF_BOOST_BODY_H } else { 0.0 };
        let limits = DipRect::new(x, boost.bottom() + boost_extra + 12.0, w, 28.0);
        let pl1 = DipRect::new(x, limits.bottom() + 30.0, w, 28.0);
        let pl2 = DipRect::new(x, pl1.bottom() + 24.0, w, 28.0);
        let tau = DipRect::new(x, pl2.bottom() + 24.0, w, 28.0);
        let limits_extra = if limits_open { PERF_LIMITS_BODY_H } else { 0.0 };
        let thermal = if thermal_supported {
            DipRect::new(x, limits.bottom() + limits_extra + 12.0, w, 28.0)
        } else {
            DipRect::ZERO
        };
        let thermal_slider = if thermal_supported && thermal_open {
            DipRect::new(x, thermal.bottom() + 30.0, w, 28.0)
        } else {
            DipRect::ZERO
        };
        let thermal_extra = if thermal_supported {
            12.0 + 28.0 + if thermal_open { PERF_THERMAL_BODY_H } else { 0.0 }
        } else {
            0.0
        };
        let policy = DipRect::new(x, limits.bottom() + limits_extra + thermal_extra + 12.0, w, 28.0);
        let p_core = DipRect::new(x, policy.bottom() + 30.0, w, 28.0);
        let e_core = DipRect::new(x, p_core.bottom() + 24.0, w, 28.0);
        let perf_cpu_h = (policy.bottom() + policy_body + pad) - cpu_top;
        let perf_cpu_card = DipRect::new(card.x, cpu_top, card.width, perf_cpu_h);

        let gpu_top = perf_cpu_card.bottom() + SECTION_CARD_GAP;
        let gpu = DipRect::new(x, gpu_top + pad, w, 28.0);
        let gpu_slider = if gpu_open {
            DipRect::new(x, gpu.bottom() + 30.0, w, 28.0)
        } else {
            DipRect::ZERO
        };
        let gpu_extra = if gpu_open { PERF_GPU_BODY_H } else { 0.0 };
        let perf_gpu_card = DipRect::new(card.x, gpu_top, card.width, pad * 2.0 + 28.0 + gpu_extra);

        let fan_top = perf_gpu_card.bottom() + SECTION_CARD_GAP;
        let fan_toggle = DipRect::new(x, fan_top + pad, w, 28.0);
        let fan = if fan_override_open {
            DipRect::new(x, fan_toggle.bottom() + 12.0, w, 38.0)
        } else {
            DipRect::ZERO
        };
        let perf_fan_h = if fan_override_open {
            pad * 2.0 + 28.0 + 12.0 + 38.0
        } else {
            pad * 2.0 + 28.0
        };
        let perf_fan_card = DipRect::new(card.x, fan_top, card.width, perf_fan_h);

        Self {
            viewport,
            card: full_card,
            advanced_card,
            perf_profile_card,
            perf_mode_card,
            perf_windows_card,
            perf_cpu_card,
            perf_gpu_card,
            perf_fan_card,
            tabs,
            preview,
            fields,
            art,
            expand,
            admin,
            profile,
            mode,
            windows_toggle,
            windows_tabs,
            boost,
            boost_dropdown,
            limits,
            limits_open,
            thermal,
            thermal_open: thermal_supported && thermal_open,
            thermal_slider,
            policy,
            policy_body,
            tracks: [pl1, pl2, p_core, e_core, tau, gpu_slider, thermal_slider],
            tau,
            gpu,
            gpu_slider,
            fan_toggle,
            fan,
        }
    }

    fn policy_clip(&self) -> DipRect {
        DipRect::new(
            self.card.x,
            self.policy.bottom(),
            self.card.width,
            self.policy_body,
        )
    }

    fn popup(&self, bounds: DipRect, mode_count: usize) -> PopupLayout {
        PopupLayout::new_with_min_width(
            bounds,
            DipRect::new(
                self.mode.right() - 180.0,
                self.mode.y,
                180.0,
                self.mode.height,
            ),
            mode_count,
            180.0,
        )
    }

    fn boost_popup(&self, bounds: DipRect) -> PopupLayout {
        PopupLayout::new_with_min_width(
            bounds,
            DipRect::new(
                self.boost_dropdown.right() - 230.0,
                self.boost_dropdown.y,
                230.0,
                self.boost_dropdown.height,
            ),
            BOOST_MODE_KEYS.len(),
            230.0,
        )
    }
}

/// View state for `GameConfiguration.Window`.
#[derive(Debug)]
pub struct GameConfigView {
    pub title_bar: WindowTitleBar,
    pub game_id: String,
    pub active_tab: GameConfigTab,
    pub editor: GameConfigEditor,
    pub artwork_preview: PortraitGameCard,
    pub artwork_path: Option<String>,
    pub artwork_cache: PortraitArtworkCache,
    rounded_artwork_cache: RefCell<RoundedArtworkCache>,
    pub display_name_box: TextBox,
    pub install_dir_box: TextBox,
    pub exe_path_box: TextBox,
    pub launch_target_box: TextBox,
    pub launch_args_box: TextBox,
    pub working_dir_box: TextBox,
    pub additional_exes_box: TextBox,
    cover_hovered: bool,
    cpu_limits_open: bool,
    pub pl1_row: CpuPowerLimitSliderRow,
    pub pl2_row: CpuPowerLimitSliderRow,
    pub tau_slider: SettingSliderRow,
    tau_stops: Vec<u32>,
    factory_tau: [Option<u32>; 5],
    factory_pl: [(Option<i32>, Option<i32>); 5],
    pub gpu_slider: SettingSliderRow,
    pub thermal_limit_supported: bool,
    pub thermal_limit_editor: crate::tuning_view_state::CpuThermalLimitEditor,
    pub thermal_limit_tj_max_celsius: Option<i32>,
    pub thermal_limit_prochot_celsius: Option<i32>,
    pub thermal_slider: SettingSliderRow,
    pub p_core_max_freq: CpuFrequencySliderRow,
    pub e_core_max_freq: CpuFrequencySliderRow,
    frequency_baselines: [FrequencyBaseline; 2],
    pub hybrid_cpu: bool,
    /// Saved per-mode overrides, indexed by `power_mode_to_index`.
    mode_overrides: [Overrides; 5],
    available_modes: Vec<PowerMode>,
    /// Frequency core (0 = P, 1 = E) that receives arrow/Page/Home/End keys.
    frequency_focus: Option<usize>,
    pub artwork_status: Option<String>,
    pub status_text: Option<String>,
    mode_open: bool,
    boost_open: bool,
    pressed: Option<Target>,
    hover: Option<Target>,
    last_limits: [Option<u32>; 2],
    last_tau: Option<i32>,
    last_windows_mode: WindowsPowerMode,
    last_boost: u8,
    last_gpu: i32,
    last_fan_mode: FanControlMode,
    scroll_y: f32,
    popup_motion: preysense_ui::motion::MotionEngine,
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

        let mut additional_exes_box = TextBox::new("");
        additional_exes_box.set_text(initial.additional_executables.join("; "));
        additional_exes_box.automation_id = "GameConfiguration.AdditionalExecutablesBox".to_string();

        let cpu_limits_open = initial.cpu_pl1_watts.is_some()
            || initial.cpu_pl2_watts.is_some()
            || initial.cpu_tau_seconds.is_some_and(|t| t > 0);
        let mut pl1_row =
            CpuPowerLimitSliderRow::new("PL1", initial.cpu_pl1_watts.map(|w| w as u32), true);
        pl1_row.slider.automation_id = "GameConfiguration.Pl1Row".to_string();
        let mut pl2_row =
            CpuPowerLimitSliderRow::new("PL2", initial.cpu_pl2_watts.map(|w| w as u32), true);
        pl2_row.slider.automation_id = "GameConfiguration.Pl2Row".to_string();
        let mut p_core_max_freq = CpuFrequencySliderRow::new("", "");
        p_core_max_freq.slider.automation_id = "GameConfiguration.RowPCoreMaxFrequency".to_string();
        let mut e_core_max_freq = CpuFrequencySliderRow::new("", "");
        e_core_max_freq.slider.automation_id = "GameConfiguration.RowECoreMaxFrequency".to_string();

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

        let initial_gpu = initial
            .gpu_power_limit_watts
            .unwrap_or(DEFAULT_GPU_POWER_CAP_WATTS as i32);
        let initial_fan_mode = initial.fan_mode_override.unwrap_or(FanControlMode::Auto);
        let initial_windows_mode = match initial.windows_power_mode_override {
            Some(w @ (WindowsPowerMode::Efficiency | WindowsPowerMode::Balanced | WindowsPowerMode::Performance)) => w,
            _ => match initial.power_mode {
                PowerMode::Eco | PowerMode::Quiet => WindowsPowerMode::Efficiency,
                PowerMode::Balanced => WindowsPowerMode::Balanced,
                PowerMode::Performance | PowerMode::Turbo => WindowsPowerMode::Performance,
            },
        };
        let initial_boost = initial.cpu_boost_override.unwrap_or(1).min(6);
        let tau_idx = tau_index_for_seconds(initial.cpu_tau_seconds) as f64;
        let mut tau_slider = SettingSliderRow::new(
            "Tau",
            0.0,
            (preysense_driver::msr::TAU_SLIDER_STEPS.len() - 1) as f64,
            tau_idx,
        );
        tau_slider.small_change = 1.0;
        tau_slider.large_change = 1.0;
        tau_slider.drag_snap_step = 1.0;
        tau_slider.step_increment = 1.0;
        tau_slider.unit = "s".to_string();
        tau_slider.automation_id = "GameConfiguration.SliderTau".to_string();

        let gpu_max = initial_gpu.max(DEFAULT_UNPROBED_GPU_MAX_WATTS as i32) as f64;
        let mut gpu_slider = SettingSliderRow::new(
            "GPU",
            f64::from(USER_PL_MIN_WATTS),
            gpu_max,
            (initial_gpu as f64).clamp(f64::from(USER_PL_MIN_WATTS), gpu_max),
        );
        gpu_slider.small_change = 1.0;
        gpu_slider.large_change = 5.0;
        gpu_slider.drag_snap_step = 5.0;
        gpu_slider.step_increment = 1.0;
        gpu_slider.unit = "W".to_string();
        gpu_slider.automation_id = "GameConfiguration.SliderGpuPowerLimit".to_string();
        let mut thermal_slider = SettingSliderRow::new("PROCHOT", 70.0, 105.0, 95.0);
        thermal_slider.small_change = 1.0;
        thermal_slider.large_change = 5.0;
        thermal_slider.drag_snap_step = 1.0;
        thermal_slider.step_increment = 1.0;
        thermal_slider.unit = "°C".to_string();
        thermal_slider.automation_id = "GameConfiguration.SliderThermalLimit".to_string();
        let mut view = Self {
            title_bar,
            game_id: id,
            active_tab: GameConfigTab::General,
            editor: GameConfigEditor::new(initial),
            artwork_preview: preview,
            artwork_path: None,
            artwork_cache: PortraitArtworkCache::default(),
            rounded_artwork_cache: RefCell::new(RoundedArtworkCache::default()),
            display_name_box,
            install_dir_box,
            exe_path_box,
            launch_target_box,
            launch_args_box,
            working_dir_box,
            additional_exes_box,
            cover_hovered: false,
            cpu_limits_open,
            pl1_row,
            pl2_row,
            tau_slider,
            tau_stops: preysense_driver::msr::TAU_SLIDER_STEPS
                .iter()
                .map(|&s| s.max(0) as u32)
                .collect(),
            factory_tau: [None; 5],
            factory_pl: [(None, None); 5],
            gpu_slider,
            thermal_limit_supported: false,
            thermal_limit_editor: crate::tuning_view_state::CpuThermalLimitEditor::new(
                crate::tuning_view_state::CpuThermalLimitStatus {
                    can_write: false,
                    enabled: false,
                    tj_max_celsius: None,
                    factory_celsius: None,
                    target_celsius: None,
                    minimum_celsius: 70,
                    requires_reset: false,
                },
            ),
            thermal_limit_tj_max_celsius: None,
            thermal_limit_prochot_celsius: None,
            thermal_slider,
            p_core_max_freq,
            e_core_max_freq,
            frequency_baselines: [FrequencyBaseline::default(); 2],
            hybrid_cpu: true,
            mode_overrides: [Overrides::default(); 5],
            available_modes: PowerMode::ALL.to_vec(),
            frequency_focus: None,
            artwork_status: None,
            status_text: None,
            mode_open: false,
            boost_open: false,
            pressed: None,
            hover: None,
            // Keep previous overrides when toggled off; fresh toggles inherit the selected mode.
            last_limits: [None, None],
            last_tau: None,
            last_windows_mode: initial_windows_mode,
            last_boost: initial_boost,
            last_gpu: initial_gpu,
            last_fan_mode: initial_fan_mode,
            scroll_y: 0.0,
            popup_motion: preysense_ui::motion::MotionEngine::default(),
            pending_actions: Vec::new(),
        };
        view.refresh_frequency_rows();
        view
    }

    pub fn set_available_modes(&mut self, modes: Vec<PowerMode>) {
        if modes.is_empty() || self.available_modes == modes {
            return;
        }
        self.mode_open = false;
        self.available_modes = modes;
    }

    fn mode_index(&self, mode: PowerMode) -> usize {
        self.available_modes
            .iter()
            .position(|&m| m == mode)
            .unwrap_or(0)
    }

    /// Hydrates probed P/E limits, Windows or Intel EPO baselines, topology, and the saved
    /// per-mode overrides that a game cap inherits from its selected mode.
    pub fn set_cpu_frequency_baselines(
        &mut self,
        p_core: FrequencyBaseline,
        e_core: FrequencyBaseline,
        hybrid: bool,
        modes: [Overrides; 5],
    ) {
        self.frequency_baselines = [p_core, e_core];
        self.hybrid_cpu = hybrid;
        self.mode_overrides = modes;
        if !hybrid && self.frequency_focus == Some(1) {
            self.frequency_focus = None;
        }
        self.refresh_frequency_rows();
    }

    fn frequency_row(&self, core: usize) -> &CpuFrequencySliderRow {
        if core == 0 {
            &self.p_core_max_freq
        } else {
            &self.e_core_max_freq
        }
    }

    fn frequency_row_mut(&mut self, core: usize) -> &mut CpuFrequencySliderRow {
        if core == 0 {
            &mut self.p_core_max_freq
        } else {
            &mut self.e_core_max_freq
        }
    }

    fn frequency_cap_mut(&mut self, core: usize) -> &mut Option<u32> {
        let draft = &mut self.editor.draft;
        if core == 0 {
            &mut draft.p_core_max_mhz
        } else {
            &mut draft.e_core_max_mhz
        }
    }

    fn frequency_enabled(&self, core: usize) -> bool {
        self.active_tab == GameConfigTab::Performance
            && self.editor.tuning_visible()
            && self.editor.draft.apply_cpu_processor_policy
            && (core == 0 || self.hybrid_cpu)
    }

    fn resolve_frequency(&self, core: usize) -> ResolvedFrequency {
        let draft = &self.editor.draft;
        let mode = self.mode_overrides[power_mode_to_index(draft.power_mode)];
        let (mode_mhz, game) = if core == 0 {
            (mode.p_core, draft.p_core_max_mhz)
        } else {
            (mode.e_core, draft.e_core_max_mhz)
        };
        resolve_game(
            &self.frequency_baselines[core],
            mode_mhz.filter(|_| mode.frequency),
            game,
        )
    }

    fn refresh_frequency_rows(&mut self) {
        for core in 0..2 {
            let resolved = self.resolve_frequency(core);
            let baseline = self.frequency_baselines[core];
            let row = self.frequency_row_mut(core);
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

    /// Stores a committed slider position, clearing it when it matches a static inherited value.
    fn commit_frequency(&mut self, core: usize, value: f64) {
        let mhz = self.frequency_row(core).mhz_at(value);
        let cap = frequency_override(mhz, self.resolve_frequency(core).auto_clear_mhz);
        *self.frequency_cap_mut(core) = cap;
        self.refresh_frequency_rows();
    }

    fn p_core_title_key(&self) -> StringKey {
        if self.hybrid_cpu {
            StringKey::PCore_Max_Frequency
        } else {
            StringKey::Max_Frequency
        }
    }

    fn policy_reveal_progress(&self) -> f32 {
        self.popup_motion
            .reveal_progress(POLICY_REVEAL_ID, self.editor.draft.apply_cpu_processor_policy)
    }

    fn policy_body_height(&self) -> f32 {
        let full = if self.hybrid_cpu { 122.0 } else { 66.0 };
        full * self.policy_reveal_progress()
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
            windows_power_mode_override: None,
            cpu_boost_override: None,
            cpu_pl1_watts: None,
            cpu_pl2_watts: None,
            cpu_tau_seconds: None,
            apply_cpu_thermal_limit: false,
            cpu_thermal_limit_celsius: None,
            gpu_power_limit_watts: None,
            fan_mode_override: None,
            apply_cpu_processor_policy: false,
            p_core_max_mhz: None,
            e_core_max_mhz: None,
        }
    }

    pub fn set_run_as_admin(&mut self, enabled: bool) {
        self.editor.draft.run_as_admin = enabled;
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.popup_motion
            .set_animations_allowed(preysense_ui::motion::animations_allowed_for(reduced));
    }

    pub fn set_artwork(&mut self, has_artwork: bool, has_app_icon: bool) {
        self.artwork_preview.item.has_artwork = has_artwork;
        self.artwork_preview.item.has_app_icon = has_app_icon;
    }

    pub fn set_artwork_path(&mut self, path: Option<String>) {
        let normalized = path.filter(|p| !p.trim().is_empty());
        if self.artwork_path != normalized
            && let Some(ref old) = self.artwork_path
        {
            self.artwork_cache.invalidate_path(old);
        }
        // The shared store may still back another view; recheck the file instead.
        self.rounded_artwork_cache.get_mut().revalidate();
        self.artwork_preview.item.has_artwork = normalized.is_some();
        self.artwork_path = normalized;
    }

    pub fn set_artwork_cache_active(&mut self, active: bool) {
        self.artwork_cache.set_active(active);
        self.rounded_artwork_cache.borrow_mut().set_active(active);
    }

    pub fn invalidate_artwork_path(&mut self, path: &str) {
        self.artwork_cache.invalidate_path(path);
        self.rounded_artwork_cache
            .borrow_mut()
            .invalidate_path(path);
    }

    pub fn clear_decoded_artwork(&mut self) {
        self.artwork_cache.clear();
        self.rounded_artwork_cache.borrow_mut().clear();
    }

    /// Re-hydrates this configuration window for a selected game profile without recreating the window.
    pub fn hydrate_game(&mut self, game_id: impl Into<String>, mut draft: GameConfigDraft) {
        let id = game_id.into();
        if draft
            .explicit_launch_target
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            draft.explicit_launch_target = None;
        }
        if draft
            .explicit_working_directory
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            draft.explicit_working_directory = None;
        }
        self.game_id = id.clone();
        self.display_name_box.set_text(draft.display_name.clone());
        self.install_dir_box
            .set_text(draft.install_directory.clone());
        self.exe_path_box.set_text(draft.game_executable.clone());
        self.launch_target_box
            .set_text(draft.explicit_launch_target.clone().unwrap_or_default());
        self.launch_args_box
            .set_text(draft.launch_arguments.clone());
        self.working_dir_box
            .set_text(draft.explicit_working_directory.clone().unwrap_or_default());
        self.additional_exes_box
            .set_text(draft.additional_executables.join("; "));
        self.pl1_row
            .set_watts(draft.cpu_pl1_watts.map(|w| w as u32));
        self.pl2_row
            .set_watts(draft.cpu_pl2_watts.map(|w| w as u32));
        let hydrated_gpu = draft
            .gpu_power_limit_watts
            .unwrap_or(DEFAULT_GPU_POWER_CAP_WATTS as i32);
        self.last_gpu = hydrated_gpu;
        let next_max = self.gpu_slider.max.max(hydrated_gpu as f64);
        self.gpu_slider.max = next_max;
        self.gpu_slider
            .set_value_from_code((hydrated_gpu as f64).clamp(self.gpu_slider.min, next_max));
        self.artwork_path = None;
        self.artwork_preview = PortraitGameCard::new(
            GameCardItem {
                id,
                display_name: draft.display_name.clone(),
                is_favorite: false,
                has_artwork: false,
                has_app_icon: !draft.game_executable.trim().is_empty(),
            },
            true,
        );
        self.editor = GameConfigEditor::new(draft);
        self.cpu_limits_open = self.editor.draft.cpu_pl1_watts.is_some()
            || self.editor.draft.cpu_pl2_watts.is_some()
            || self.editor.draft.cpu_tau_seconds.is_some_and(|t| t > 0);
        self.last_limits = [
            self.editor.draft.cpu_pl1_watts.map(|w| w as u32),
            self.editor.draft.cpu_pl2_watts.map(|w| w as u32),
        ];
        self.last_tau = self.editor.draft.cpu_tau_seconds.filter(|&t| t > 0);
        let th_target = self
            .editor
            .draft
            .cpu_thermal_limit_celsius
            .unwrap_or_else(|| self.thermal_limit_editor.ui_state().draft_target_c);
        self.thermal_slider.set_value_from_code(
            f64::from(th_target).clamp(self.thermal_slider.min, self.thermal_slider.max),
        );
        self.active_tab = GameConfigTab::General;
        self.dismiss_popups();
        self.scroll_y = 0.0;
        self.focus(None);
        self.sync_tau_slider();
        self.refresh_frequency_rows();
    }

    pub fn set_factory_pl(&mut self, defaults: [(Option<i32>, Option<i32>); 5]) {
        self.factory_pl = defaults;
    }

    fn effective_pl_display(&self, is_pl2: bool) -> (Option<u32>, f64, String) {
        let mode_idx = power_mode_to_index(self.editor.draft.power_mode);
        let mode_ov = self.mode_overrides[mode_idx];
        let (row, mode_val, factory_val) = if is_pl2 {
            (
                &self.pl2_row,
                mode_ov.pl2.filter(|_| mode_ov.limits),
                self.factory_pl[mode_idx].1,
            )
        } else {
            (
                &self.pl1_row,
                mode_ov.pl1.filter(|_| mode_ov.limits),
                self.factory_pl[mode_idx].0,
            )
        };
        if let Some(w) = row.watts {
            return (Some(w), row.slider.draft_value, format!("{w} W"));
        }
        if let Some(mw) = mode_val {
            let v = f64::from(mw.clamp(
                CpuPowerLimitSliderRow::MIN_WATTS,
                CpuPowerLimitSliderRow::MAX_WATTS,
            ));
            return (Some(mw), v, format!("{mw} W"));
        }
        if let Some(fw) = factory_val {
            let v = f64::from(fw.clamp(
                CpuPowerLimitSliderRow::MIN_WATTS as i32,
                CpuPowerLimitSliderRow::MAX_WATTS as i32,
            ));
            return (u32::try_from(fw).ok(), v, format!("{fw} W"));
        }
        (None, row.slider.draft_value, preysense_i18n::EM_DASH.to_string())
    }

    pub fn set_factory_tau(&mut self, defaults: [Option<u32>; 5]) {
        if self.factory_tau == defaults {
            return;
        }
        self.factory_tau = defaults;
        if !self.tau_slider.debounce.is_drag_active() {
            self.sync_tau_slider();
        }
    }

    fn effective_tau_seconds(&self) -> Option<u32> {
        let mode_idx = power_mode_to_index(self.editor.draft.power_mode);
        let mode_ov = self.mode_overrides[mode_idx];
        self.editor
            .draft
            .cpu_tau_seconds
            .filter(|&v| v > 0)
            .map(|v| v as u32)
            .or_else(|| mode_ov.tau.filter(|&s| s > 0 && mode_ov.limits))
            .or_else(|| self.factory_tau[mode_idx].filter(|&s| s > 0))
    }

    fn sync_tau_slider(&mut self) {
        let max = preysense_driver::msr::INFINITE_TAU_SLIDER_VALUE as u32;
        let mode_idx = power_mode_to_index(self.editor.draft.power_mode);
        let factory = self.factory_tau[mode_idx].filter(|&s| s <= max);
        let selected = self.effective_tau_seconds().filter(|&s| s <= max);
        self.tau_stops.clear();
        self.tau_stops
            .extend(preysense_driver::msr::TAU_SLIDER_STEPS.iter().map(|&s| s.max(0) as u32));
        for seconds in [factory, selected].into_iter().flatten() {
            if let Err(idx) = self.tau_stops.binary_search(&seconds) {
                self.tau_stops.insert(idx, seconds);
            }
        }
        self.tau_slider.max = self.tau_stops.len().saturating_sub(1) as f64;
        let index = self
            .tau_stops
            .partition_point(|&s| s < selected.unwrap_or(0));
        self.tau_slider.set_value_from_code(index as f64);
    }

    pub fn launch_detection_reveal_progress(&self) -> f32 {
        self.popup_motion.reveal_progress(
            LAUNCH_DETECTION_REVEAL_ID,
            self.editor.launch_detection_expanded,
        )
    }

    pub fn toggle_launch_detection_at(&mut self, now: Instant) {
        self.editor.launch_detection_expanded = !self.editor.launch_detection_expanded;
        self.popup_motion.trigger_content_reveal(
            LAUNCH_DETECTION_REVEAL_ID,
            self.editor.launch_detection_expanded,
            now,
        );
    }

    pub fn set_fan_override(&mut self, mode: Option<FanControlMode>) {
        self.editor.draft.fan_mode_override = mode;
    }

    pub fn add_additional_executable(&mut self, path: &str) -> bool {
        self.editor.add_additional_executable(path)
    }

    fn sync_fields(&mut self) {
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
        self.editor.draft.additional_executables = self
            .additional_exes_box
            .text()
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if self.editor.draft.install_directory.trim().is_empty()
            && let Some(parent) = std::path::Path::new(&self.editor.draft.game_executable)
                .parent()
                .and_then(|p| p.to_str())
                .filter(|s| !s.trim().is_empty())
        {
            self.editor.draft.install_directory = parent.to_owned();
        }
        self.editor.draft.cpu_pl1_watts = self.pl1_row.watts.map(|w| w as i32);
        self.editor.draft.cpu_pl2_watts = self.pl2_row.watts.map(|w| w as i32);
    }

    pub fn click_save(&mut self) {
        self.sync_fields();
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

    pub fn set_gpu_power_cap_range(
        &mut self,
        min_watts: Option<u32>,
        max_watts: Option<u32>,
    ) {
        let lo = min_watts.unwrap_or(USER_PL_MIN_WATTS as u32).max(1) as f64;
        let hi = max_watts
            .unwrap_or(self.last_gpu.max(DEFAULT_UNPROBED_GPU_MAX_WATTS as i32) as u32)
            .max(lo as u32) as f64;
        self.gpu_slider.min = lo;
        self.gpu_slider.max = hi;
        let clamped = (self.editor.draft.gpu_power_limit_watts.unwrap_or(self.last_gpu) as f64)
            .clamp(lo, hi);
        self.gpu_slider.set_value_from_code(clamped);
        self.last_gpu = clamped.round() as i32;
        if self.editor.draft.gpu_power_limit_watts.is_some() {
            self.editor.draft.gpu_power_limit_watts = Some(self.last_gpu);
        }
    }

    pub fn set_thermal_limit_status(
        &mut self,
        mut status: crate::tuning_view_state::CpuThermalLimitStatus,
        effective_prochot_celsius: Option<i32>,
    ) {
        self.thermal_limit_supported =
            status.tj_max_celsius.is_some() || effective_prochot_celsius.is_some();
        self.thermal_limit_tj_max_celsius = status.tj_max_celsius;
        self.thermal_limit_prochot_celsius = effective_prochot_celsius
            .or(status.target_celsius)
            .or(status.factory_celsius);
        if let Some(tj_max) = status.tj_max_celsius {
            let min_c = status.minimum_celsius.min(tj_max);
            self.thermal_slider.min = f64::from(min_c);
            self.thermal_slider.max = f64::from(tj_max);
        }
        status.enabled = self.editor.draft.apply_cpu_thermal_limit;
        status.target_celsius = self
            .editor
            .draft
            .cpu_thermal_limit_celsius
            .or(status.factory_celsius)
            .or(self.thermal_limit_prochot_celsius);
        self.thermal_limit_editor.apply_status(status);
        let target = self
            .editor
            .draft
            .cpu_thermal_limit_celsius
            .unwrap_or_else(|| self.thermal_limit_editor.ui_state().draft_target_c);
        self.thermal_slider.set_value_from_code(
            f64::from(target).clamp(self.thermal_slider.min, self.thermal_slider.max),
        );
    }

    fn layout(&self, bounds: DipRect) -> Layout {
        Layout::new(
            bounds,
            self.viewport(bounds),
            self.policy_body_height(),
            self.launch_detection_reveal_progress(),
            self.editor.tuning_visible(),
            self.editor.draft.windows_power_mode_override.is_some(),
            self.editor.draft.cpu_boost_override.is_some(),
            self.cpu_limits_open,
            self.thermal_limit_supported,
            self.editor.draft.apply_cpu_thermal_limit,
            self.editor.draft.gpu_power_limit_watts.is_some(),
            self.editor.draft.fan_mode_override.is_some(),
        )
    }

    fn hit(&self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> Option<Target> {
        let l = self.layout(bounds);
        if self.mode_open {
            return l.popup(bounds, self.available_modes.len()).hit(pt).map(Target::ModeItem);
        }
        if self.boost_open && self.editor.draft.cpu_boost_override.is_some() {
            return l.boost_popup(bounds).hit(pt).map(Target::BoostItem);
        }
        if l.tabs.contains(pt) {
            return Some(Target::Tab(if pt.x < l.tabs.center_x() {
                GameConfigTab::General
            } else {
                GameConfigTab::Performance
            }));
        }
        if l.viewport.footer.contains(pt) {
            let buttons = self.footer(ctx).action_rects(l.viewport.footer);
            if buttons[0].contains(pt) {
                return Some(Target::Remove);
            }
            return (buttons[1].contains(pt) && self.editor.save_enabled()).then_some(Target::Save);
        }
        if !l.viewport.rect.contains(pt) {
            return None;
        }
        match self.active_tab {
            GameConfigTab::General => {
                let expanded = self.editor.launch_detection_expanded;
                if let Some(i) = l.art.iter().position(|r| r.contains(pt)) {
                    return Some(Target::Art(i));
                }
                if l.expand.contains(pt) {
                    return Some(Target::Expand);
                }
                if expanded && l.admin.contains(pt) {
                    return Some(Target::Admin);
                }
                for i in if expanded { &[0, 2, 3, 4, 5, 6][..] } else { &[0, 2][..] } {
                    if l.fields[*i].contains(pt) {
                        return Some(Target::Field(*i));
                    }
                }
                None
            }
            GameConfigTab::Performance => {
                if l.profile.contains(pt) {
                    return Some(Target::Profile);
                }
                if !self.editor.tuning_visible() {
                    return None;
                }
                if let Some(i) = l.tracks.iter().enumerate().position(|(i, r)| {
                    let visible = match i {
                        0 | 1 | TAU_SLIDER => l.limits_open,
                        THERMAL_SLIDER => l.thermal_open && self.thermal_limit_editor.can_set(),
                        GPU_SLIDER => self.editor.draft.gpu_power_limit_watts.is_some(),
                        _ => self.frequency_enabled(i - P_CORE_SLIDER) && l.policy_clip().contains(pt),
                    };
                    visible && r.contains(pt)
                }) {
                    return Some(Target::Slider(i));
                }
                if self.editor.draft.windows_power_mode_override.is_some()
                    && let Some(mode) = windows_mode_at(l.windows_tabs, pt)
                {
                    return Some(Target::WindowsMode(mode));
                }
                if self.editor.draft.fan_mode_override.is_some()
                    && let Some(mode) = fan_at(l.fan, pt)
                {
                    return Some(Target::Fan(mode));
                }
                [
                    (l.mode, Target::Mode),
                    (l.windows_toggle, Target::WindowsOverride),
                    (l.boost, Target::Boost),
                    (l.boost_dropdown, Target::BoostMode),
                    (l.limits, Target::Limits),
                    (l.thermal, Target::Thermal),
                    (l.policy, Target::Policy),
                    (l.gpu, Target::Gpu),
                    (l.fan_toggle, Target::FanOverride),
                ]
                .into_iter()
                .find_map(|(r, t)| r.contains(pt).then_some(t))
            }
        }
    }

    fn field_box_mut(&mut self, index: usize) -> &mut TextBox {
        match index {
            0 => &mut self.display_name_box,
            1 => &mut self.install_dir_box,
            2 => &mut self.exe_path_box,
            3 => &mut self.launch_target_box,
            4 => &mut self.launch_args_box,
            5 => &mut self.working_dir_box,
            _ => &mut self.additional_exes_box,
        }
    }

    fn focus(&mut self, target: Option<Target>) {
        for (i, field) in [
            &mut self.display_name_box,
            &mut self.install_dir_box,
            &mut self.exe_path_box,
            &mut self.launch_target_box,
            &mut self.launch_args_box,
            &mut self.working_dir_box,
            &mut self.additional_exes_box,
        ]
        .into_iter()
        .enumerate()
        {
            field.focused = target == Some(Target::Field(i));
        }
        self.frequency_focus = match target {
            Some(Target::Slider(i)) if matches!(i, P_CORE_SLIDER | E_CORE_SLIDER) => {
                Some(i - P_CORE_SLIDER)
            }
            _ => None,
        };
    }

    fn dismiss_popups(&mut self) -> bool {
        let had = self.mode_open || self.boost_open;
        self.mode_open = false;
        self.boost_open = false;
        had
    }

    fn drag(&mut self, i: usize, x: f32, bounds: DipRect, commit: bool) {
        let track = self.layout(bounds).tracks[i];
        if i == TAU_SLIDER {
            self.tau_slider.state.pressed = !commit;
            let idx = self.tau_slider.drag_to_x(track, x, Instant::now()).round() as usize;
            let clamped = idx.min(self.tau_stops.len().saturating_sub(1));
            self.tau_slider.draft_value = clamped as f64;
            if commit {
                let _ = self.tau_slider.end_drag();
                self.tau_slider.set_value_from_code(clamped as f64);
                let sec = self.tau_stops.get(clamped).copied().unwrap_or(0);
                let tau_val = (sec > 0).then_some(sec as i32);
                self.last_tau = tau_val;
                self.editor.draft.cpu_tau_seconds = tau_val;
            }
            return;
        }
        if i == THERMAL_SLIDER {
            self.thermal_slider.state.pressed = !commit;
            let c = self
                .thermal_slider
                .drag_to_x(track, x, Instant::now())
                .round()
                .clamp(self.thermal_slider.min, self.thermal_slider.max) as i32;
            self.thermal_slider.draft_value = f64::from(c);
            self.thermal_limit_editor.set_target_draft(c);
            if commit {
                let _ = self.thermal_slider.end_drag();
                self.thermal_slider.set_value_from_code(f64::from(c));
                self.editor.draft.cpu_thermal_limit_celsius = Some(c);
            }
            return;
        }
        if i == GPU_SLIDER {
            self.gpu_slider.state.pressed = !commit;
            let watts = self.gpu_slider.drag_to_x(track, x, Instant::now()).round() as i32;
            self.gpu_slider.draft_value = watts as f64;
            if commit {
                let _ = self.gpu_slider.end_drag();
                self.gpu_slider.set_value_from_code(watts as f64);
                self.last_gpu = watts;
                self.editor.draft.gpu_power_limit_watts = Some(watts);
            }
            return;
        }
        if i >= P_CORE_SLIDER {
            let core = i - P_CORE_SLIDER;
            let slider = &mut self.frequency_row_mut(core).slider;
            slider.state.pressed = !commit;
            slider.drag_to_x(track, x, Instant::now());
            if commit && let Some(value) = slider.end_drag() {
                self.commit_frequency(core, value);
            }
            return;
        }
        let (row, value) = if i == 0 {
            (&mut self.pl1_row, &mut self.editor.draft.cpu_pl1_watts)
        } else {
            (&mut self.pl2_row, &mut self.editor.draft.cpu_pl2_watts)
        };
        drag_power(row, track, x, commit);
        if commit {
            *value = row.watts.map(|v| v as i32);
        }
    }

    fn activate(&mut self, target: Target) {
        let draft = &mut self.editor.draft;
        match target {
            Target::Tab(tab) => {
                self.active_tab = tab;
                self.scroll_y = 0.0;
            }
            Target::Field(1) => {
                self.pending_actions
                    .push(HwViewAction::BrowseGameInstallDirectory(
                        self.game_id.clone(),
                    ))
            }
            Target::Field(2) => self
                .pending_actions
                .push(HwViewAction::BrowseGameExecutable(self.game_id.clone())),
            Target::Field(3) => self
                .pending_actions
                .push(HwViewAction::BrowseGameLaunchTarget(self.game_id.clone())),
            Target::Field(5) => self
                .pending_actions
                .push(HwViewAction::BrowseGameWorkingDirectory(self.game_id.clone())),
            Target::Field(6) => self
                .pending_actions
                .push(HwViewAction::BrowseGameAdditionalExecutable(
                    self.game_id.clone(),
                )),
            Target::Field(_) => self.focus(Some(target)),
            Target::Art(_) => self.click_refresh_artwork(),
            Target::Expand => {
                self.toggle_launch_detection_at(Instant::now());
            }
            Target::Admin => draft.run_as_admin = !draft.run_as_admin,
            Target::Profile => {
                draft.enable_game_profile = !draft.enable_game_profile;
                self.scroll_y = 0.0;
                self.popup_motion.trigger_content_reveal(
                    TUNING_REVEAL_ID,
                    draft.enable_game_profile,
                    Instant::now(),
                );
            }
            Target::Mode => {
                self.boost_open = false;
                self.mode_open = true;
                self.popup_motion
                    .trigger_popup_open(0x3700, true, Instant::now());
            }
            Target::ModeItem(i) => {
                self.mode_open = false;
                self.popup_motion
                    .trigger_popup_open(0x3700, false, Instant::now());
                if let Some(&mode) = self.available_modes.get(i) {
                    draft.power_mode = mode;
                    self.sync_tau_slider();
                    self.refresh_frequency_rows();
                }
            }
            Target::BoostMode => {
                self.mode_open = false;
                self.boost_open = true;
                self.popup_motion
                    .trigger_popup_open(0x3701, true, Instant::now());
            }
            Target::BoostItem(i) => {
                self.boost_open = false;
                self.popup_motion
                    .trigger_popup_open(0x3701, false, Instant::now());
                let clamped = i.min(BOOST_MODE_KEYS.len() - 1) as u8;
                self.last_boost = clamped;
                draft.cpu_boost_override = Some(clamped);
            }
            Target::Policy => {
                draft.apply_cpu_processor_policy = !draft.apply_cpu_processor_policy;
                self.popup_motion.trigger_content_reveal(
                    POLICY_REVEAL_ID,
                    draft.apply_cpu_processor_policy,
                    Instant::now(),
                );
                self.refresh_frequency_rows();
            }
            Target::WindowsOverride => {
                if let Some(prev) = draft.windows_power_mode_override.take() {
                    self.last_windows_mode = prev;
                } else {
                    draft.windows_power_mode_override = Some(self.last_windows_mode);
                }
            }
            Target::WindowsMode(mode) => {
                self.last_windows_mode = mode;
                draft.windows_power_mode_override = Some(mode);
            }
            Target::Boost => {
                self.boost_open = false;
                if let Some(v) = draft.cpu_boost_override.take() {
                    self.last_boost = v;
                } else {
                    draft.cpu_boost_override = Some(self.last_boost);
                }
            }
            Target::Limits => {
                if self.cpu_limits_open {
                    self.cpu_limits_open = false;
                    self.last_limits = [self.pl1_row.watts.take(), self.pl2_row.watts.take()];
                    self.last_tau = draft.cpu_tau_seconds.take().filter(|&t| t > 0);
                } else {
                    self.cpu_limits_open = true;
                    let ov = self.mode_overrides[power_mode_to_index(draft.power_mode)];
                    let pl1 = self.last_limits[0].or(ov.pl1);
                    let pl2 = self.last_limits[1].or(ov.pl2);
                    let tau = self
                        .last_tau
                        .or_else(|| ov.tau.filter(|&t| t > 0).map(|t| t as i32));
                    self.pl1_row.set_watts(pl1);
                    self.pl2_row.set_watts(pl2);
                    draft.cpu_tau_seconds = tau;
                }
                draft.cpu_pl1_watts = self.pl1_row.watts.map(|w| w as i32);
                draft.cpu_pl2_watts = self.pl2_row.watts.map(|w| w as i32);
                self.sync_tau_slider();
            }
            Target::Thermal => {
                if self.thermal_limit_supported && self.thermal_limit_editor.can_set() {
                    draft.apply_cpu_thermal_limit = !draft.apply_cpu_thermal_limit;
                    if draft.apply_cpu_thermal_limit && draft.cpu_thermal_limit_celsius.is_none() {
                        let c = self
                            .thermal_slider
                            .draft_value
                            .round()
                            .clamp(self.thermal_slider.min, self.thermal_slider.max)
                            as i32;
                        draft.cpu_thermal_limit_celsius = Some(c);
                    }
                }
            }
            Target::Gpu => {
                if let Some(v) = draft.gpu_power_limit_watts.take() {
                    self.last_gpu = v;
                } else {
                    let clamped = (self.last_gpu as f64)
                        .clamp(self.gpu_slider.min, self.gpu_slider.max)
                        .round() as i32;
                    self.last_gpu = clamped;
                    self.gpu_slider.set_value_from_code(clamped as f64);
                    draft.gpu_power_limit_watts = Some(clamped);
                }
            }
            Target::FanOverride => {
                if let Some(prev) = draft.fan_mode_override.take() {
                    self.last_fan_mode = prev;
                } else {
                    draft.fan_mode_override = Some(self.last_fan_mode);
                }
            }
            Target::Fan(mode) => {
                self.last_fan_mode = mode;
                self.set_fan_override(Some(mode));
            }
            Target::Remove => self.click_remove(),
            Target::Save => self.click_save(),
            Target::Slider(_) => {}
        }
    }

    fn state(&self, target: Target) -> preysense_ui::controls::InteractionState {
        preysense_ui::controls::InteractionState {
            hovered: self.hover == Some(target),
            pressed: self.pressed == Some(target),
            ..Default::default()
        }
    }

    fn footer(&self, ctx: &HwViewContext) -> WindowFooterSurface {
        let mut remove = Button::subtle_danger(ctx.tr(StringKey::Remove_Game));
        remove.automation_id = "GameConfiguration.RemoveButton".to_string();
        let mut save = Button::primary(ctx.tr(StringKey::Save));
        save.automation_id = "GameConfiguration.SaveButton".to_string();
        save.icon_key = Some("Lucide.Save");
        save.state.disabled = !self.editor.save_enabled();

        remove.state.hovered = self.hover == Some(Target::Remove);
        remove.state.pressed = self.pressed == Some(Target::Remove);
        save.state.hovered = !save.state.disabled && self.hover == Some(Target::Save);
        save.state.pressed = !save.state.disabled && self.pressed == Some(Target::Save);
        WindowFooterSurface {
            buttons: vec![remove, save],
        }
    }

    const BODY_TOP: f32 = SpacingTokens::TITLE_BAR_HEIGHT + 8.0 + 38.0 + 10.0;

    fn body_height(&self) -> f32 {
        match self.active_tab {
            GameConfigTab::General => {
                let pad = SpacingTokens::CARD_PADDING;
                let reveal = self.launch_detection_reveal_progress();
                let adv_gap = if reveal > 0.001 { 8.0 * reveal } else { 0.0 };
                let adv_card_h = pad * 2.0
                    + ADVANCED_HEADER_H
                    + adv_gap
                    + LAUNCH_DETECTION_BODY_HEIGHT * reveal;
                GENERAL_MAIN_CARD_H + SECTION_CARD_GAP + adv_card_h
            }
            GameConfigTab::Performance => {
                let pad = SpacingTokens::CARD_PADDING;
                let profile_h = pad * 2.0 + 28.0;
                if !self.editor.tuning_visible() {
                    return profile_h;
                }
                let mode_card_h = pad * 2.0 + 34.0;
                let windows_card_h = if self.editor.draft.windows_power_mode_override.is_some() {
                    pad * 2.0 + 28.0 + 12.0 + 38.0
                } else {
                    pad * 2.0 + 28.0
                };
                let boost_extra = if self.editor.draft.cpu_boost_override.is_some() {
                    PERF_BOOST_BODY_H
                } else {
                    0.0
                };
                let limits_extra = if self.cpu_limits_open {
                    PERF_LIMITS_BODY_H
                } else {
                    0.0
                };
                let thermal_extra = if self.thermal_limit_supported {
                    12.0 + 28.0
                        + if self.editor.draft.apply_cpu_thermal_limit {
                            PERF_THERMAL_BODY_H
                        } else {
                            0.0
                        }
                } else {
                    0.0
                };
                let cpu_card_h = pad * 2.0
                    + 28.0
                    + boost_extra
                    + 12.0
                    + 28.0
                    + limits_extra
                    + thermal_extra
                    + 12.0
                    + 28.0
                    + self.policy_body_height();
                let gpu_extra = if self.editor.draft.gpu_power_limit_watts.is_some() {
                    PERF_GPU_BODY_H
                } else {
                    0.0
                };
                let gpu_card_h = pad * 2.0 + 28.0 + gpu_extra;
                let fan_card_h = if self.editor.draft.fan_mode_override.is_some() {
                    pad * 2.0 + 28.0 + 12.0 + 38.0
                } else {
                    pad * 2.0 + 28.0
                };
                profile_h
                    + SECTION_CARD_GAP
                    + mode_card_h
                    + SECTION_CARD_GAP
                    + windows_card_h
                    + SECTION_CARD_GAP
                    + cpu_card_h
                    + SECTION_CARD_GAP
                    + gpu_card_h
                    + SECTION_CARD_GAP
                    + fan_card_h
            }
        }
    }

    fn viewport(&self, bounds: DipRect) -> EditorViewport {
        EditorViewport::new(bounds, Self::BODY_TOP, self.body_height(), self.scroll_y)
    }

    fn sync_switch_motions(&mut self, bounds: DipRect, ctx: &HwViewContext) {
        let now = Instant::now();
        let l = self.layout(bounds);
        let entries = [
            (0x4600_u64, Target::Admin, self.editor.draft.run_as_admin),
            (
                0x4601,
                Target::Profile,
                self.editor.draft.enable_game_profile,
            ),
            (
                0x4602,
                Target::WindowsOverride,
                self.editor.draft.windows_power_mode_override.is_some(),
            ),
            (
                0x4603,
                Target::Boost,
                self.editor.draft.cpu_boost_override.is_some(),
            ),
            (0x4604, Target::Limits, self.cpu_limits_open),
            (
                0x460a,
                Target::Thermal,
                self.editor.draft.apply_cpu_thermal_limit,
            ),
            (
                0x4605,
                Target::Policy,
                self.editor.draft.apply_cpu_processor_policy,
            ),
            (
                0x4606,
                Target::Gpu,
                self.editor.draft.gpu_power_limit_watts.is_some(),
            ),
            (
                0x4607,
                Target::FanOverride,
                self.editor.draft.fan_mode_override.is_some(),
            ),
        ];
        for (id, target, checked) in entries {
            let sw = RectangularSwitch {
                checked,
                on_text: None,
                off_text: None,
                state: self.state(target),
                automation_id: String::new(),
            };
            sw.sync_motion(&mut self.popup_motion, id, &ctx.theme, now);
        }
        let wm_selected = match self.editor.draft.windows_power_mode_override {
            Some(WindowsPowerMode::Balanced) => 1,
            Some(WindowsPowerMode::Performance) => 2,
            _ => 0,
        };
        let wm_states = [
            WindowsPowerMode::Efficiency,
            WindowsPowerMode::Balanced,
            WindowsPowerMode::Performance,
        ]
        .map(|m| self.state(Target::WindowsMode(m)));
        SegmentedTabs::sync_motion_states(
            &mut self.popup_motion,
            l.windows_tabs,
            SpacingTokens::SEGMENTED_TAB_GAP,
            0x4609,
            wm_selected,
            &wm_states,
            ctx.theme.button_main,
            &ctx.theme,
            now,
        );
        let fan_selected = match self.editor.draft.fan_mode_override {
            Some(FanControlMode::Max) => 1,
            Some(FanControlMode::Custom) => 2,
            _ => 0,
        };
        let fan_states = [
            FanControlMode::Auto,
            FanControlMode::Max,
            FanControlMode::Custom,
        ]
        .map(|m| self.state(Target::Fan(m)));
        SegmentedTabs::sync_motion_states(
            &mut self.popup_motion,
            l.fan,
            SpacingTokens::SEGMENTED_TAB_GAP,
            0x4608,
            fan_selected,
            &fan_states,
            ctx.theme.button_main,
            &ctx.theme,
            now,
        );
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

    fn wants_text_cursor(&self, pt: DipPoint, bounds: DipRect, _ctx: &HwViewContext) -> bool {
        if self.mode_open || self.active_tab != GameConfigTab::General {
            return false;
        }
        let l = self.layout(bounds);
        if !l.viewport.rect.contains(pt) {
            return false;
        }
        if l.fields[0].contains(pt) {
            return true;
        }
        self.editor.launch_detection_expanded && l.fields[4].contains(pt)
    }

    fn cursor_hint(
        &self,
        pt: DipPoint,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> Option<preysense_ui::window::CursorKind> {
        if self.mode_open
            || self.active_tab != GameConfigTab::General
            || !self.editor.launch_detection_expanded
        {
            return None;
        }
        let l = self.layout(bounds);
        if !l.viewport.rect.contains(pt) {
            return None;
        }
        let over_picker = l.fields[3].contains(pt)
            || l.fields[5].contains(pt)
            || l.fields[6].contains(pt);
        over_picker.then_some(preysense_ui::window::CursorKind::Hand)
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, ctx: &HwViewContext) -> bool {
        if let Some(Target::Slider(i)) = self.pressed {
            self.drag(i, pt.x, bounds, false);
            return true;
        }
        if let Some(Target::Field(i @ (0 | 4))) = self.pressed {
            let rect = self.layout(bounds).fields[i];
            return self.field_box_mut(i).handle_pointer_drag(rect, pt);
        }
        let next = self.hit(pt, bounds, ctx);
        let cover_next = self.active_tab == GameConfigTab::General
            && self.layout(bounds).preview.contains(pt);
        let cover_changed = std::mem::replace(&mut self.cover_hovered, cover_next) != cover_next;
        let hover_changed = std::mem::replace(&mut self.hover, next) != next;
        if hover_changed {
            self.sync_switch_motions(bounds, ctx);
        }
        hover_changed || cover_changed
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
        if self.display_name_box.focused
            || self.install_dir_box.focused
            || self.exe_path_box.focused
            || self.launch_target_box.focused
            || self.launch_args_box.focused
            || self.working_dir_box.focused
            || self.additional_exes_box.focused
        {
            self.sync_fields();
        }
        self.focus(None);
        self.pressed = self.hit(pt, bounds, ctx);
        if self.pressed.is_none() && (self.mode_open || self.boost_open) {
            self.mode_open = false;
            self.boost_open = false;
            return true;
        }
        if let Some(Target::Slider(i)) = self.pressed {
            self.focus(self.pressed);
            self.drag(i, pt.x, bounds, false);
        } else if let Some(Target::Field(i @ (0 | 4))) = self.pressed {
            let rect = self.layout(bounds).fields[i];
            self.field_box_mut(i)
                .handle_pointer_down(rect, pt, super::common::is_shift_held());
        }
        self.sync_switch_motions(bounds, ctx);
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
        let Some(target) = self.pressed.take() else {
            return false;
        };
        if let Target::Slider(i) = target {
            self.drag(i, pt.x, bounds, true);
        } else if matches!(target, Target::Field(0 | 4)) {
            // Focus and caret/selection were already applied on pointer down/drag.
        } else if self.hit(pt, bounds, ctx) == Some(target) {
            self.activate(target);
        }
        self.sync_switch_motions(bounds, ctx);
        true
    }

    fn handle_key_down(&mut self, vk: u16, _ctx: &HwViewContext) -> bool {
        if self.frequency_focus.is_some() {
            return false;
        }
        let focused = [
            &mut self.display_name_box,
            &mut self.install_dir_box,
            &mut self.exe_path_box,
            &mut self.launch_target_box,
            &mut self.launch_args_box,
            &mut self.working_dir_box,
            &mut self.additional_exes_box,
        ]
        .into_iter()
        .find(|b| b.focused);
        let Some(bx) = focused else {
            return false;
        };
        if vk == 0x0D {
            bx.focused = false;
            self.sync_fields();
            return true;
        }
        let before = bx.text().to_owned();
        let handled = bx.handle_key_down(
            vk,
            super::common::is_ctrl_held(),
            super::common::is_shift_held(),
        );
        if handled && bx.text() != before {
            self.sync_fields();
        }
        handled
    }

    fn handle_char(&mut self, ch: char) -> bool {
        if ch.is_control() {
            return false;
        }
        let focused = [
            &mut self.display_name_box,
            &mut self.install_dir_box,
            &mut self.exe_path_box,
            &mut self.launch_target_box,
            &mut self.launch_args_box,
            &mut self.working_dir_box,
            &mut self.additional_exes_box,
        ]
        .into_iter()
        .find(|b| b.focused);
        let Some(bx) = focused else {
            return false;
        };
        bx.insert_char(ch);
        self.sync_fields();
        true
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.popup_motion.set_animations_allowed(allowed);
    }

    fn cancel_pointer(&mut self) {
        match self.pressed.take() {
            Some(Target::Slider(i @ (P_CORE_SLIDER | E_CORE_SLIDER))) => {
                self.frequency_row_mut(i - P_CORE_SLIDER).slider.cancel_drag();
                self.refresh_frequency_rows();
            }
            Some(Target::Slider(TAU_SLIDER)) => {
                self.tau_slider.cancel_drag();
            }
            Some(Target::Slider(THERMAL_SLIDER)) => {
                self.thermal_slider.cancel_drag();
            }
            Some(Target::Slider(GPU_SLIDER)) => {
                self.gpu_slider.cancel_drag();
            }
            Some(Target::Slider(i)) => cancel_power(if i == 0 {
                &mut self.pl1_row
            } else {
                &mut self.pl2_row
            }),
            _ => {}
        }
        self.dismiss_popups();
        self.hover = None;
        self.cover_hovered = false;
    }

    fn on_shown(&mut self) {
        self.set_artwork_cache_active(true);
    }

    fn on_hidden(&mut self) {
        self.cancel_pointer();
        self.popup_motion.clear_all();
        self.focus(None);
        self.set_artwork_cache_active(false);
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
        if self.dismiss_popups() {
            return true;
        }
        self.viewport(bounds).wheel(pt, delta, &mut self.scroll_y)
    }

    fn poll_motion(&mut self, now: Instant) -> bool {
        let popup_changed = !self.popup_motion.tick(now).is_empty();
        let artwork_changed = self.rounded_artwork_cache.get_mut().poll();
        popup_changed || artwork_changed
    }

    fn next_deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        earliest_deadline(
            self.popup_motion.next_deadline(now),
            self.rounded_artwork_cache.borrow().next_deadline(now),
        )
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn handle_uia_edit(&mut self, id: &str, value: Option<&str>) -> bool {
        if self.active_tab != GameConfigTab::General {
            return false;
        }
        match id {
            "GameConfiguration.DisplayNameBox" => {
                self.focus(Some(Target::Field(0)));
                if let Some(name) = value {
                    self.display_name_box.set_text(name.to_owned());
                    self.sync_fields();
                }
                true
            }
            "GameConfiguration.LaunchArgsBox" if self.editor.launch_detection_expanded => {
                self.focus(Some(Target::Field(4)));
                if let Some(args) = value {
                    self.launch_args_box.set_text(args.to_owned());
                    self.sync_fields();
                }
                true
            }
            _ => false,
        }
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1801;
        let mut children = Vec::new();
        let l = self.layout(ctx.client_bounds(origin_px));
        let general = self.active_tab == GameConfigTab::General;
        let screen = |rect| super::common::dip_rect_to_screen_px(rect, origin_px, ctx.dpi);
        let body = |rect: DipRect, visible: bool| {
            screen(
                rect.intersect(l.viewport.rect)
                    .filter(|_| visible)
                    .unwrap_or(DipRect::ZERO),
            )
        };
        let tab = |x| screen(DipRect::new(x, l.tabs.y, l.tabs.width * 0.5, l.tabs.height));
        push_uia_node(
            store,
            root_id,
            &mut children,
            1802,
            automation_ids::games::CONFIG_TAB_GENERAL,
            ctx.tr(StringKey::General),
            UiaControlKind::TabItem,
            tab(l.tabs.x),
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
            tab(l.tabs.center_x()),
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
            body(l.fields[0], general),
            general,
            Some(self.display_name_box.text().to_string()),
            None,
            None,
            None,
        );
        let launch_open = general && self.editor.launch_detection_expanded;
        push_uia_node(
            store,
            root_id,
            &mut children,
            1823,
            "GameConfiguration.ExePathBox",
            ctx.tr(StringKey::Game_Executable),
            UiaControlKind::Edit,
            body(l.fields[2], general),
            general,
            Some(self.exe_path_box.text().to_string()).filter(|s| !s.is_empty()),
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
            body(l.expand, general),
            general,
            None,
            Some(self.editor.launch_detection_expanded),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1824,
            "GameConfiguration.LaunchArgsBox",
            ctx.tr(StringKey::Launch_Arguments),
            UiaControlKind::Edit,
            body(l.fields[4], launch_open),
            launch_open,
            Some(self.launch_args_box.text().to_string()).filter(|s| !s.is_empty()),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1825,
            "GameConfiguration.WorkingDirButton",
            ctx.tr(StringKey::Working_Directory),
            UiaControlKind::Button,
            body(l.fields[5], launch_open),
            launch_open,
            Some(self.working_dir_box.text().to_string()).filter(|s| !s.is_empty()),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1826,
            "GameConfiguration.LaunchTargetButton",
            ctx.tr(StringKey::Launch_Target),
            UiaControlKind::Button,
            body(l.fields[3], launch_open),
            launch_open,
            Some(self.launch_target_box.text().to_string()).filter(|s| !s.is_empty()),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1827,
            "GameConfiguration.AdditionalExesButton",
            ctx.tr(StringKey::Additional_Executables),
            UiaControlKind::Button,
            body(l.fields[6], launch_open),
            launch_open,
            Some(self.additional_exes_box.text().to_string()).filter(|s| !s.is_empty()),
            None,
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
            body(l.admin, launch_open),
            launch_open,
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
            body(l.profile, !general),
            !general,
            None,
            Some(self.editor.draft.enable_game_profile),
            None,
            None,
        );
        let tuning = !general && self.editor.tuning_visible();
        push_uia_node(
            store,
            root_id,
            &mut children,
            1813,
            "GameConfiguration.PerformanceModeDropdown",
            ctx.tr(StringKey::Performance_Mode),
            UiaControlKind::ComboBox,
            body(l.mode, tuning),
            tuning,
            Some(power_mode_label(self.editor.draft.power_mode, ctx).to_string()),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1830,
            "GameConfiguration.WindowsPowerModeSwitch",
            ctx.tr(StringKey::Game_Override_Windows_Power_Mode),
            UiaControlKind::CheckBox,
            body(l.windows_toggle, tuning),
            tuning,
            None,
            Some(self.editor.draft.windows_power_mode_override.is_some()),
            None,
            None,
        );
        let windows_open = tuning && self.editor.draft.windows_power_mode_override.is_some();
        let win_rects: [DipRect; 3] = [0, 1, 2].map(|i| {
            SegmentedTabs::segment_rect_at(
                l.windows_tabs,
                3,
                SpacingTokens::SEGMENTED_TAB_GAP,
                i,
            )
            .unwrap_or(l.windows_tabs)
        });
        for (i, (id, key, mode)) in [
            (
                "GameConfiguration.WindowsPowerEfficiency",
                StringKey::Windows_Power_Efficiency,
                WindowsPowerMode::Efficiency,
            ),
            (
                "GameConfiguration.WindowsPowerBalanced",
                StringKey::Balanced,
                WindowsPowerMode::Balanced,
            ),
            (
                "GameConfiguration.WindowsPowerPerformance",
                StringKey::Windows_Power_Performance,
                WindowsPowerMode::Performance,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1831 + i as u64,
                id,
                ctx.tr(key),
                UiaControlKind::TabItem,
                body(win_rects[i], windows_open),
                windows_open,
                None,
                None,
                None,
                Some(self.editor.draft.windows_power_mode_override == Some(mode)),
            );
        }
        push_uia_node(
            store,
            root_id,
            &mut children,
            1814,
            "GameConfiguration.OverrideCpuBoostSwitch",
            ctx.tr(StringKey::Game_Override_CPU_Boost),
            UiaControlKind::CheckBox,
            body(l.boost, tuning),
            tuning,
            None,
            Some(self.editor.draft.cpu_boost_override.is_some()),
            None,
            None,
        );
        let boost_open = tuning && self.editor.draft.cpu_boost_override.is_some();
        push_uia_node(
            store,
            root_id,
            &mut children,
            1815,
            "GameConfiguration.ComboCpuBoost",
            ctx.tr(StringKey::CPU_Boost),
            UiaControlKind::ComboBox,
            body(l.boost_dropdown, boost_open),
            boost_open,
            None,
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1816,
            "GameConfiguration.OverrideCpuLimitsSwitch",
            ctx.tr(StringKey::Game_Override_CPU_Limits),
            UiaControlKind::CheckBox,
            body(l.limits, tuning),
            tuning,
            None,
            Some(self.cpu_limits_open),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1808,
            "GameConfiguration.CpuProcessorPolicySwitch",
            ctx.tr(StringKey::Game_Override_CPU_Frequency),
            UiaControlKind::CheckBox,
            body(l.policy, tuning),
            tuning,
            None,
            Some(self.editor.draft.apply_cpu_processor_policy),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1817,
            "GameConfiguration.OverrideGpuLimitSwitch",
            ctx.tr(StringKey::Game_Override_GPU_Limit),
            UiaControlKind::CheckBox,
            body(l.gpu, tuning),
            tuning,
            None,
            Some(self.editor.draft.gpu_power_limit_watts.is_some()),
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1818,
            "GameConfiguration.OverrideFanControlSwitch",
            ctx.tr(StringKey::Game_Override_Fan_Control),
            UiaControlKind::CheckBox,
            body(l.fan_toggle, tuning),
            tuning,
            None,
            Some(self.editor.draft.fan_mode_override.is_some()),
            None,
            None,
        );
        let fan_open = tuning && self.editor.draft.fan_mode_override.is_some();
        for (i, (node_id, auto_id, label_key, mode)) in [
            (1819, "GameConfiguration.FanModeAuto", StringKey::Auto, FanControlMode::Auto),
            (1820, "GameConfiguration.FanModeMax", StringKey::Max, FanControlMode::Max),
            (1821, "GameConfiguration.FanModeCustom", StringKey::Custom, FanControlMode::Custom),
        ]
        .into_iter()
        .enumerate()
        {
            let seg = SegmentedTabs::segment_rect_at(
                l.fan,
                3,
                SpacingTokens::SEGMENTED_TAB_GAP,
                i,
            )
            .unwrap_or(DipRect::ZERO);
            push_uia_node(
                store,
                root_id,
                &mut children,
                node_id,
                auto_id,
                ctx.tr(label_key),
                UiaControlKind::TabItem,
                body(seg, fan_open),
                fan_open,
                None,
                None,
                None,
                Some(self.editor.draft.fan_mode_override == Some(mode)),
            );
        }
        push_uia_node(
            store,
            root_id,
            &mut children,
            1822,
            "GameConfiguration.RefreshArtworkButton",
            ctx.tr(StringKey::Refresh),
            UiaControlKind::Button,
            body(l.art[0], general),
            general,
            None,
            None,
            None,
            None,
        );
        let thermal_open = tuning && l.thermal_open && self.thermal_limit_editor.can_set();
        if self.thermal_limit_supported {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1844,
                "GameConfiguration.OverrideCpuThermalLimitSwitch",
                ctx.tr(StringKey::CPU_Thermal_Limit_Title),
                UiaControlKind::CheckBox,
                body(l.thermal, tuning),
                tuning && self.thermal_limit_editor.can_set(),
                None,
                Some(self.editor.draft.apply_cpu_thermal_limit),
                None,
                None,
            );
            push_uia_node(
                store,
                root_id,
                &mut children,
                1845,
                &self.thermal_slider.automation_id,
                ctx.tr(StringKey::CPU_Thermal_Limit_Title),
                UiaControlKind::Slider,
                body(l.thermal_slider, thermal_open),
                thermal_open,
                Some(format!("{} °C", self.thermal_slider.draft_value.round() as i32)),
                None,
                Some(UiaRangeState {
                    value: self.thermal_slider.draft_value,
                    min: self.thermal_slider.min,
                    max: self.thermal_slider.max,
                    small_change: self.thermal_slider.small_change,
                    large_change: self.thermal_slider.large_change,
                }),
                None,
            );
        }
        let limits_open = tuning && self.cpu_limits_open;
        let gpu_open = tuning && self.editor.draft.gpu_power_limit_watts.is_some();
        for (node_id, slider, track, enabled) in [
            (1840_u64, &self.pl1_row.slider, l.tracks[0], limits_open),
            (1841_u64, &self.pl2_row.slider, l.tracks[1], limits_open),
            (1842_u64, &self.tau_slider, l.tracks[4], limits_open),
            (1843_u64, &self.gpu_slider, l.gpu_slider, gpu_open),
        ] {
            let rect = track
                .intersect(l.policy_clip())
                .filter(|_| enabled)
                .unwrap_or(DipRect::ZERO);
            push_uia_node(
                store,
                root_id,
                &mut children,
                node_id,
                &slider.automation_id,
                &slider.title,
                UiaControlKind::Slider,
                body(rect, enabled),
                enabled,
                Some(slider.format_display_value()),
                None,
                Some(UiaRangeState {
                    value: slider.draft_value,
                    min: slider.min,
                    max: slider.max,
                    small_change: slider.small_change,
                    large_change: slider.large_change,
                }),
                None,
            );
        }
        let unlimited = ctx.tr(StringKey::Frequency_Unlimited);
        for (core, node_id, title) in [
            (0, 1809, self.p_core_title_key()),
            (1, 1810, StringKey::ECore_Max_Frequency),
        ] {
            if core == 1 && !self.hybrid_cpu {
                continue;
            }
            let mut slider = self.frequency_row(core).slider.clone();
            slider.max_value_text = Some(unlimited.to_string());
            let enabled = self.frequency_enabled(core);
            let rect = l.tracks[P_CORE_SLIDER + core]
                .intersect(l.policy_clip())
                .filter(|_| enabled)
                .unwrap_or(DipRect::ZERO);
            push_uia_node(
                store,
                root_id,
                &mut children,
                node_id,
                &slider.automation_id,
                ctx.tr(title),
                UiaControlKind::Slider,
                body(rect, enabled),
                enabled,
                Some(slider.format_display_value()),
                None,
                Some(UiaRangeState {
                    value: slider.draft_value,
                    min: slider.min,
                    max: slider.max,
                    small_change: slider.small_change,
                    large_change: slider.large_change,
                }),
                None,
            );
        }
        push_footer_buttons_uia(
            store,
            root_id,
            &mut children,
            1811,
            &self.footer(ctx),
            l.viewport.footer,
            ctx,
            origin_px,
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
            left_state: self.state(Target::Tab(GameConfigTab::General)),
            right_state: self.state(Target::Tab(GameConfigTab::Performance)),
        };
        let l = self.layout(bounds);
        tab_bar.draw(canvas, l.tabs, theme, loc)?;
        let viewport = &l.viewport;
        canvas.push_clip(viewport.rect);
        let card = l.card;

        match self.active_tab {
            GameConfigTab::General => {
                // Card 1: Minimal top-level game identity (Cover Art + Display Name + Executable)
                let main_card = DipRect::new(card.x, card.y, card.width, GENERAL_MAIN_CARD_H);
                canvas.fill_rounded_rect(main_card, RadiiTokens::CARD, theme.card_bg)?;
                let label_fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_CAPTION,
                    TextWeight::Medium,
                    loc,
                )
                .with_align(TextAlign::Leading, VerticalAlign::Center)
                .with_ellipsis(true);

                // Left: 2:3 Cover Art thumbnail with hover actions (Browse / Refresh / Reset)
                let preview_rect = l.preview;
                self.artwork_preview
                    .draw(canvas, preview_rect, theme, loc)?;
                if let Some(ref path) = self.artwork_path
                    && self.rounded_artwork_cache.borrow().is_active()
                {
                    let _ = self.rounded_artwork_cache.borrow_mut().draw_bitmap(
                        canvas,
                        path,
                        preview_rect,
                        RadiiTokens::PORTRAIT_CARD,
                        ctx.dpi,
                    )?;
                }
                // Right: Display Name (+ Refresh artwork button) + Game Executable
                let mut ab = Button::new("", ButtonVariant::IconOnly);
                ab.icon_key = Some("Lucide.RefreshCw");
                ab.tooltip = Some(ctx.tr(StringKey::Refresh).to_string());
                ab.state.hovered = self.hover == Some(Target::Art(0));
                ab.state.pressed = self.pressed == Some(Target::Art(0));
                ab.draw(canvas, l.art[0], theme, loc)?;
                let side_x = l.fields[0].x;
                let side_w = l.fields[0].width;
                canvas.draw_text(
                    ctx.tr(StringKey::Display_Name),
                    DipRect::new(side_x, main_card.y + pad, side_w, 16.0),
                    &label_fmt,
                    theme.text_primary,
                    None,
                )?;
                self.display_name_box
                    .draw(canvas, l.fields[0], theme, loc)?;

                canvas.draw_text(
                    ctx.tr(StringKey::Game_Executable),
                    DipRect::new(side_x, main_card.y + pad + 68.0, side_w, 16.0),
                    &label_fmt,
                    theme.text_primary,
                    None,
                )?;
                let mut exe_state = self.exe_path_box.state;
                exe_state.hovered = self.hover == Some(Target::Field(2));
                exe_state.pressed = self.pressed == Some(Target::Field(2));
                self.exe_path_box.draw_with(
                    canvas,
                    l.fields[2],
                    theme,
                    loc,
                    None,
                    Some(exe_state),
                )?;
                if let Some(ref status) = self.artwork_status {
                    canvas.draw_text(
                        status,
                        DipRect::new(side_x, l.fields[2].bottom() + 2.0, side_w, 16.0),
                        &label_fmt,
                        theme.text_muted,
                        None,
                    )?;
                }

                // Card 2: Separate collapsible Launch & Detection Settings card
                canvas.fill_rounded_rect(l.advanced_card, RadiiTokens::CARD, theme.card_bg)?;
                let reveal = self.launch_detection_reveal_progress();
                let chevron_rect = DipRect::new(l.expand.x, l.expand.y + 6.0, 14.0, 14.0);
                CollapsibleSection::draw_chevron_for_progress(
                    canvas,
                    chevron_rect,
                    theme.text_muted,
                    reveal,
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
                    DipRect::new(l.expand.x + 20.0, l.expand.y + 2.0, l.expand.width - 20.0, 22.0),
                    &hdr_fmt,
                    theme.text_primary,
                    None,
                )?;

                if reveal > 0.001 {
                    let body_y = l.expand.bottom() + 8.0;
                    let rw = l.expand.width;
                    let label_w = launch_detection_label_width(rw);
                    let clip_h = (LAUNCH_DETECTION_BODY_HEIGHT * reveal).max(0.0);
                    let reveal_clip = DipRect::new(l.expand.x - 2.0, body_y, rw + 4.0, clip_h);
                    let body_tx =
                        CollapsibleSection::push_body_transition(canvas, reveal_clip, reveal);
                    let body_res = (|| -> Result<(), RenderError> {
                        for (row_idx, (field_idx, label_key, placeholder_text)) in [
                            (4usize, StringKey::Launch_Arguments, ctx.tr(StringKey::Optional)),
                            (5usize, StringKey::Working_Directory, ctx.tr(StringKey::Working_Directory_Default_Placeholder)),
                            (3usize, StringKey::Launch_Target, ctx.tr(StringKey::Use_Game_Executable)),
                            (6usize, StringKey::Additional_Executables, ctx.tr(StringKey::Optional)),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let row_y = body_y + row_idx as f32 * 38.0;
                            canvas.draw_text(
                                ctx.tr(label_key),
                                DipRect::new(l.expand.x, row_y, label_w, 32.0),
                                &label_fmt,
                                theme.text_primary,
                                None,
                            )?;
                            let bx = match field_idx {
                                3 => &self.launch_target_box,
                                4 => &self.launch_args_box,
                                5 => &self.working_dir_box,
                                _ => &self.additional_exes_box,
                            };
                            if field_idx == 4 {
                                bx.draw_with(
                                    canvas,
                                    l.fields[field_idx],
                                    theme,
                                    loc,
                                    Some(placeholder_text),
                                    None,
                                )?;
                            } else {
                                let rect = l.fields[field_idx];
                                let st = self.state(Target::Field(field_idx));
                                let bg = if st.pressed {
                                    theme.control_active
                                } else if st.hovered {
                                    theme.button_hover
                                } else {
                                    theme.input_bg
                                };
                                let border = if st.hovered || st.pressed {
                                    theme.border_main
                                } else {
                                    theme.border_subtle
                                };
                                canvas.fill_rounded_rect(rect, RadiiTokens::CONTROL, bg)?;
                                canvas.stroke_rounded_rect(rect, RadiiTokens::CONTROL, border, 1.0)?;
                                let is_placeholder = bx.text().trim().is_empty();
                                let display_text = if is_placeholder {
                                    placeholder_text
                                } else {
                                    bx.text()
                                };
                                let val_fmt = TextFormatKey::new(
                                    TypographyTokens::FONT_FAMILY,
                                    TypographyTokens::FONT_SIZE_BODY,
                                    TextWeight::Normal,
                                    loc,
                                )
                                .with_align(TextAlign::Leading, VerticalAlign::Center)
                                .with_ellipsis(true);
                                canvas.draw_text(
                                    display_text,
                                    DipRect::new(
                                        rect.x + 10.0,
                                        rect.y,
                                        (rect.width - 20.0).max(0.0),
                                        rect.height,
                                    ),
                                    &val_fmt,
                                    if is_placeholder {
                                        theme.text_muted
                                    } else {
                                        theme.text_primary
                                    },
                                    None,
                                )?;
                            }
                        }

                        let admin = SettingSwitchRow {
                            title: ctx.tr(StringKey::Run_as_Administrator).to_string(),
                            icon_key: Some("Lucide.Zap"),
                            warning_tooltip: None,
                            switch: RectangularSwitch {
                                checked: self.editor.draft.run_as_admin,
                                on_text: None,
                                off_text: None,
                                state: self.state(Target::Admin),
                                automation_id: "GameConfiguration.RunAsAdminSwitch".to_string(),
                            },
                        };
                        admin.draw_with_motion(
                            canvas,
                            l.admin,
                            theme,
                            loc,
                            &self.popup_motion,
                            0x4600,
                        )
                    })();
                    CollapsibleSection::pop_body_transition(canvas, body_tx);
                    body_res?;
                }
            }
            GameConfigTab::Performance => {
                let rw = l.profile.width;
                let x = l.profile.x;

                // Card 1: Profile toggle & Performance Mode (matches Tuning window grouping)
                canvas.fill_rounded_rect(l.perf_profile_card, RadiiTokens::CARD, theme.card_bg)?;
                let en = SettingSwitchRow {
                    title: ctx.tr(StringKey::Enable_Game_Profile).to_string(),
                    icon_key: Some("Lucide.CircleCheck"),
                    warning_tooltip: None,
                    switch: RectangularSwitch {
                        checked: self.editor.draft.enable_game_profile,
                        on_text: None,
                        off_text: None,
                        state: self.state(Target::Profile),
                        automation_id: "GameConfiguration.EnabledSwitch".to_string(),
                    },
                };
                en.draw_with_motion(
                    canvas,
                    l.profile,
                    theme,
                    loc,
                    &self.popup_motion,
                    0x4601,
                )?;

                if self.editor.tuning_visible() {
                    // Card 2: Performance Mode (separate from Enable Game Profile card)
                    canvas.fill_rounded_rect(l.perf_mode_card, RadiiTokens::CARD, theme.card_bg)?;
                    let mode_dd = SettingDropdownRow {
                        title: ctx.tr(StringKey::Performance_Mode).to_string(),
                        state_text: String::new(),
                        is_overridden: false,
                        items: self
                            .available_modes
                            .iter()
                            .map(|&m| power_mode_label(m, ctx).to_string())
                            .collect(),
                        selected_index: self.mode_index(self.editor.draft.power_mode),
                        min_dropdown_width: 180.0,
                        popup_open: self.mode_open,
                        can_reset: false,
                        state: self.state(Target::Mode),
                        automation_id: "GameConfiguration.PerformanceModeDropdown".to_string(),
                    };
                    mode_dd.draw(canvas, l.mode, theme, loc)?;

                    // Card 3: Windows Power Mode override (matching Tuning & Game Tuning)
                    canvas.fill_rounded_rect(
                        l.perf_windows_card,
                        RadiiTokens::CARD,
                        theme.card_bg,
                    )?;
                    let wm_sw = SettingSwitchRow {
                        title: ctx.tr(StringKey::Game_Override_Windows_Power_Mode).to_string(),
                        icon_key: Some("Lucide.Zap"),
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: self.editor.draft.windows_power_mode_override.is_some(),
                            on_text: None,
                            off_text: None,
                            state: self.state(Target::WindowsOverride),
                            automation_id: "GameConfiguration.WindowsPowerModeSwitch".to_string(),
                        },
                    };
                    wm_sw.draw_with_motion(
                        canvas,
                        l.windows_toggle,
                        theme,
                        loc,
                        &self.popup_motion,
                        0x4602,
                    )?;

                    if let Some(wm) = self.editor.draft.windows_power_mode_override {
                        let wm_tabs = SegmentedTabs {
                            labels: vec![
                                ctx.tr(StringKey::Windows_Power_Efficiency).to_string(),
                                ctx.tr(StringKey::Balanced).to_string(),
                                ctx.tr(StringKey::Windows_Power_Performance).to_string(),
                            ],
                            selected_index: match wm {
                                WindowsPowerMode::Efficiency => 0,
                                WindowsPowerMode::Performance => 2,
                                _ => 1,
                            },
                            gap_dip: 6.0,
                            states: [
                                WindowsPowerMode::Efficiency,
                                WindowsPowerMode::Balanced,
                                WindowsPowerMode::Performance,
                            ]
                            .map(|m| self.state(Target::WindowsMode(m)))
                            .to_vec(),
                        };
                        wm_tabs.draw_with_motion(
                            canvas,
                            l.windows_tabs,
                            theme,
                            loc,
                            &self.popup_motion,
                            0x4609,
                        )?;
                    }

                    // Card 4: CPU Tuning (Boost + Power Limits + Frequency)
                    canvas.fill_rounded_rect(l.perf_cpu_card, RadiiTokens::CARD, theme.card_bg)?;
                    let boost_sw = SettingSwitchRow {
                        title: ctx.tr(StringKey::Game_Override_CPU_Boost).to_string(),
                        icon_key: Some("Lucide.Rocket"),
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: self.editor.draft.cpu_boost_override.is_some(),
                            on_text: None,
                            off_text: None,
                            state: self.state(Target::Boost),
                            automation_id: "GameConfiguration.OverrideCpuBoostSwitch".to_string(),
                        },
                    };
                    boost_sw.draw_with_motion(
                        canvas,
                        l.boost,
                        theme,
                        loc,
                        &self.popup_motion,
                        0x4603,
                    )?;

                    if let Some(boost_idx) = self.editor.draft.cpu_boost_override {
                        let boost_dd = SettingDropdownRow {
                            title: ctx.tr(StringKey::CPU_Boost).to_string(),
                            state_text: String::new(),
                            is_overridden: false,
                            items: BOOST_MODE_KEYS
                                .iter()
                                .map(|&k| ctx.tr(k).to_string())
                                .collect(),
                            selected_index: (boost_idx as usize).min(BOOST_MODE_KEYS.len() - 1),
                            min_dropdown_width: 230.0,
                            popup_open: self.boost_open,
                            can_reset: false,
                            state: self.state(Target::BoostMode),
                            automation_id: "GameConfiguration.ComboCpuBoost".to_string(),
                        };
                        boost_dd.draw(canvas, l.boost_dropdown, theme, loc)?;
                    }

                    draw_separator(canvas, x, l.limits.y - 6.0, rw, theme)?;
                    let cpu_limits_sw = SettingSwitchRow {
                        title: ctx.tr(StringKey::Game_Override_CPU_Limits).to_string(),
                        icon_key: Some("Lucide.Cpu"),
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: self.cpu_limits_open,
                            on_text: None,
                            off_text: None,
                            state: self.state(Target::Limits),
                            automation_id: "GameConfiguration.OverrideCpuLimitsSwitch".to_string(),
                        },
                    };
                    cpu_limits_sw.draw_with_motion(
                        canvas,
                        l.limits,
                        theme,
                        loc,
                        &self.popup_motion,
                        0x4604,
                    )?;

                    if l.limits_open {
                        let mut pl1 = self.pl1_row.slider.clone();
                        pl1.state.hovered = self.hover == Some(Target::Slider(0));
                        pl1.title = ctx.tr(StringKey::Sustained_Long_Power_PL1).to_string();
                        let (_, pl1_val, pl1_text) = self.effective_pl_display(false);
                        if self.pl1_row.watts.is_none() && !pl1.debounce.is_drag_active() {
                            pl1.set_value_from_code(pl1_val);
                        }
                        super::tuning_settings::draw_index_slider(
                            canvas,
                            ctx,
                            &pl1,
                            DipRect::new(x, l.tracks[0].y - 20.0, rw, 20.0),
                            l.tracks[0],
                            &pl1_text,
                        )?;

                        let mut pl2 = self.pl2_row.slider.clone();
                        pl2.state.hovered = self.hover == Some(Target::Slider(1));
                        pl2.title = ctx.tr(StringKey::Burst_Peak_Power_PL2).to_string();
                        let (_, pl2_val, pl2_text) = self.effective_pl_display(true);
                        if self.pl2_row.watts.is_none() && !pl2.debounce.is_drag_active() {
                            pl2.set_value_from_code(pl2_val);
                        }
                        super::tuning_settings::draw_index_slider(
                            canvas,
                            ctx,
                            &pl2,
                            DipRect::new(x, l.tracks[1].y - 20.0, rw, 20.0),
                            l.tracks[1],
                            &pl2_text,
                        )?;

                        let mut tau_sl = self.tau_slider.clone();
                        tau_sl.title = ctx.tr(StringKey::Turbo_Time_Limit_Tau).to_string();
                        let tau_idx = (tau_sl.draft_value.round() as usize)
                            .min(self.tau_stops.len().saturating_sub(1));
                        let tau_sec = self.tau_stops.get(tau_idx).copied().unwrap_or(0);
                        let tau_label = if tau_sec == 0 && !self.tau_slider.debounce.is_drag_active() {
                            ctx.tr(StringKey::Off).to_owned()
                        } else {
                            super::mode_settings::format_tau(tau_sec, ctx)
                        };
                        tau_sl.state.hovered = self.hover == Some(Target::Slider(TAU_SLIDER));
                        super::tuning_settings::draw_index_slider(
                            canvas,
                            ctx,
                            &tau_sl,
                            DipRect::new(x, l.tau.y - 20.0, rw, 20.0),
                            l.tau,
                            &tau_label,
                        )?;
                    }

                    if self.thermal_limit_supported {
                        draw_separator(canvas, x, l.thermal.y - 6.0, rw, theme)?;
                        let row = l.thermal;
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
                        let tj_str = self
                            .thermal_limit_tj_max_celsius
                            .map(|c| format!("{c} °C"))
                            .unwrap_or_else(|| preysense_i18n::EM_DASH.to_string());
                        let cur_text = preysense_i18n::format_key(
                            ctx.locale,
                            StringKey::CPU_Thermal_Limit_Tj_Max_0,
                            &[&tj_str],
                        );
                        let cur_w = canvas
                            .text_cache_mut()
                            .measure_text(&cur_text, &badge_fmt, 160.0, 20.0, None)?
                            .width
                            .ceil()
                            .clamp(48.0, 148.0)
                            + 12.0;
                        let sw_left = row.right() - sw_w;
                        let cur_pill = DipRect::new(
                            sw_left - 8.0 - cur_w,
                            row.center_y() - 10.0,
                            cur_w,
                            20.0,
                        );
                        let title_right = cur_pill.x - 8.0;
                        let can_set = self.thermal_limit_editor.can_set();
                        let fg = if can_set {
                            theme.text_primary
                        } else {
                            theme.text_muted
                        };
                        SettingSwitchRow::draw_leading_icon_and_title(
                            canvas,
                            row,
                            Some("Lucide.Thermometer"),
                            ctx.tr(StringKey::CPU_Thermal_Limit_Title),
                            title_right,
                            fg,
                            theme,
                            loc,
                            true,
                        )?;
                        canvas.fill_rounded_rect(
                            cur_pill,
                            RadiiTokens::TELEMETRY_PILL,
                            theme.elevated_card_bg,
                        )?;
                        canvas.draw_text(
                            &cur_text,
                            cur_pill,
                            &badge_fmt,
                            theme.text_primary,
                            None,
                        )?;
                        let mut th_state = self.state(Target::Thermal);
                        th_state.disabled = !can_set;
                        RectangularSwitch {
                            checked: self.editor.draft.apply_cpu_thermal_limit,
                            on_text: None,
                            off_text: None,
                            state: th_state,
                            automation_id: "GameConfiguration.OverrideCpuThermalLimitSwitch"
                                .to_string(),
                        }
                        .draw_with_motion(
                            canvas,
                            DipRect::new(sw_left, row.y, sw_w, row.height),
                            theme,
                            loc,
                            &self.popup_motion,
                            0x460a,
                        )?;
                        if l.thermal_open {
                            let mut th_sl = self.thermal_slider.clone();
                            th_sl.title = String::new();
                            th_sl.state.hovered =
                                self.hover == Some(Target::Slider(THERMAL_SLIDER));
                            th_sl.state.disabled = !can_set;
                            th_sl.draw(
                                canvas,
                                DipRect::new(x, l.thermal_slider.y - 20.0, rw, 20.0),
                                l.thermal_slider,
                                theme,
                                loc,
                            )?;
                        }
                    }

                    draw_separator(canvas, x, l.policy.y - 6.0, rw, theme)?;
                    SettingSwitchRow {
                        title: ctx.tr(StringKey::Game_Override_CPU_Frequency).to_string(),
                        icon_key: Some("Lucide.Activity"),
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: self.editor.draft.apply_cpu_processor_policy,
                            on_text: None,
                            off_text: None,
                            state: self.state(Target::Policy),
                            automation_id: "GameConfiguration.CpuProcessorPolicySwitch"
                                .to_string(),
                        },
                    }
                    .draw_with_motion(
                        canvas,
                        l.policy,
                        theme,
                        loc,
                        &self.popup_motion,
                        0x4605,
                    )?;

                    if l.policy_body > 0.001 {
                        canvas.push_clip(l.policy_clip());
                        let unlimited = ctx.tr(StringKey::Frequency_Unlimited);
                        let rows_res = (|| -> Result<(), RenderError> {
                            for (core, title) in [
                                (0, self.p_core_title_key()),
                                (1, StringKey::ECore_Max_Frequency),
                            ] {
                                if core == 1 && !self.hybrid_cpu {
                                    continue;
                                }
                                let i = P_CORE_SLIDER + core;
                                let mut row = self.frequency_row(core).slider.clone();
                                row.title = ctx.tr(title).to_string();
                                row.max_value_text = Some(unlimited.to_string());
                                row.state.hovered = self.hover == Some(Target::Slider(i));
                                row.draw(
                                    canvas,
                                    DipRect::new(x, l.tracks[i].y - 20.0, rw, 20.0),
                                    l.tracks[i],
                                    theme,
                                    loc,
                                )?;
                            }
                            Ok(())
                        })();
                        canvas.pop_clip();
                        rows_res?;
                    }

                    // Card 3: GPU Power Limit
                    canvas.fill_rounded_rect(l.perf_gpu_card, RadiiTokens::CARD, theme.card_bg)?;
                    let gpu_sw = SettingSwitchRow {
                        title: ctx.tr(StringKey::Game_Override_GPU_Limit).to_string(),
                        icon_key: Some("Lucide.CircuitBoard"),
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: self.editor.draft.gpu_power_limit_watts.is_some(),
                            on_text: None,
                            off_text: None,
                            state: self.state(Target::Gpu),
                            automation_id: "GameConfiguration.OverrideGpuLimitSwitch".to_string(),
                        },
                    };
                    gpu_sw.draw_with_motion(
                        canvas,
                        l.gpu,
                        theme,
                        loc,
                        &self.popup_motion,
                        0x4606,
                    )?;

                    if self.editor.draft.gpu_power_limit_watts.is_some() {
                        let mut gpu_sl = self.gpu_slider.clone();
                        gpu_sl.title = ctx.tr(StringKey::Power_Limit).to_string();
                        gpu_sl.state.hovered = self.hover == Some(Target::Slider(GPU_SLIDER));
                        gpu_sl.draw(
                            canvas,
                            DipRect::new(x, l.gpu_slider.y - 20.0, rw, 20.0),
                            l.gpu_slider,
                            theme,
                            loc,
                        )?;
                    }

                    // Card 4: Fan Control override switch + mode selector (no fan curve)
                    canvas.fill_rounded_rect(l.perf_fan_card, RadiiTokens::CARD, theme.card_bg)?;
                    let fan_sw = SettingSwitchRow {
                        title: ctx.tr(StringKey::Game_Override_Fan_Control).to_string(),
                        icon_key: Some("Lucide.Fan"),
                        warning_tooltip: None,
                        switch: RectangularSwitch {
                            checked: self.editor.draft.fan_mode_override.is_some(),
                            on_text: None,
                            off_text: None,
                            state: self.state(Target::FanOverride),
                            automation_id: "GameConfiguration.OverrideFanControlSwitch".to_string(),
                        },
                    };
                    fan_sw.draw_with_motion(
                        canvas,
                        l.fan_toggle,
                        theme,
                        loc,
                        &self.popup_motion,
                        0x4607,
                    )?;

                    if self.editor.draft.fan_mode_override.is_some() {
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
                            gap_dip: SpacingTokens::SEGMENTED_TAB_GAP,
                            states: [
                                FanControlMode::Auto,
                                FanControlMode::Max,
                                FanControlMode::Custom,
                            ]
                            .map(|m| self.state(Target::Fan(m)))
                            .to_vec(),
                        };
                        fan_tabs.draw_track_with_icons_with_motion(
                            canvas,
                            l.fan,
                            theme,
                            loc,
                            &[None, None, None],
                            &self.popup_motion,
                            0x4608,
                        )?;
                    }
                }
            }
        }

        canvas.pop_clip();
        viewport.draw_scrollbar(canvas, theme)?;
        self.footer(ctx).draw(canvas, viewport.footer, theme, loc)?;
        let mode_progress = self.popup_motion.popup_progress(0x3700, self.mode_open);
        if self.mode_open || mode_progress > 0.001 {
            let hovered = if self.mode_open
                && let Some(Target::ModeItem(i)) = self.hover
            {
                Some(i)
            } else {
                None
            };
            l.popup(bounds, self.available_modes.len()).draw_animated(
                canvas,
                ctx,
                Some(self.mode_index(self.editor.draft.power_mode)),
                hovered,
                mode_progress,
                |i| {
                    self.available_modes
                        .get(i)
                        .map(|&m| power_mode_label(m, ctx).to_string())
                        .unwrap_or_default()
                },
            )?;
        }
        let boost_progress = self.popup_motion.popup_progress(0x3701, self.boost_open);
        if (self.boost_open || boost_progress > 0.001)
            && self.editor.draft.cpu_boost_override.is_some()
        {
            let hovered = if self.boost_open
                && let Some(Target::BoostItem(i)) = self.hover
            {
                Some(i)
            } else {
                None
            };
            let selected = self
                .editor
                .draft
                .cpu_boost_override
                .map(|i| (i as usize).min(BOOST_MODE_KEYS.len() - 1));
            l.boost_popup(bounds).draw_animated(
                canvas,
                ctx,
                selected,
                hovered,
                boost_progress,
                |i| ctx.tr(BOOST_MODE_KEYS[i]).to_string(),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::overlay_settings::click;
    use super::*;

    #[test]
    fn general_actions_and_expanded_controls_use_scrolled_layout() {
        let mut v = GameConfigView::new("a", GameConfigView::default_draft("Demo", "demo.exe"));
        let ctx = HwViewContext::default();
        let b = DipRect::new(0.0, 0.0, 600.0, 475.0);
        let l = v.layout(b);
        click(&mut v, b, l.fields[0]);
        assert!(v.display_name_box.focused);
        assert!(v.wants_text_cursor(
            DipPoint::new(l.fields[0].center_x(), l.fields[0].center_y()),
            b,
            &ctx
        ));
        assert!(!v.wants_text_cursor(
            DipPoint::new(l.fields[1].center_x(), l.fields[1].center_y()),
            b,
            &ctx
        ));
        assert!(!v.wants_text_cursor(
            DipPoint::new(l.fields[2].center_x(), l.fields[2].center_y()),
            b,
            &ctx
        ));
        click(&mut v, b, l.fields[2]);
        for r in l.art {
            click(&mut v, b, r);
        }
        assert!(l.advanced_card.y >= l.card.y + GENERAL_MAIN_CARD_H + SECTION_CARD_GAP - 0.1);
        click(&mut v, b, l.expand);
        assert!(v.editor.launch_detection_expanded);
        let _ = v
            .popup_motion
            .tick(Instant::now() + preysense_ui::motion::DURATION_REVEAL_EXPAND);
        v.handle_mouse_wheel(DipPoint::new(100.0, 200.0), -10.0, b, &ctx);
        let l = v.layout(b);
        assert!(!v.wants_text_cursor(
            DipPoint::new(l.fields[5].center_x(), l.fields[5].center_y()),
            b,
            &ctx
        ));
        assert_eq!(
            v.cursor_hint(
                DipPoint::new(l.fields[3].center_x(), l.fields[3].center_y()),
                b,
                &ctx
            ),
            Some(preysense_ui::window::CursorKind::Hand)
        );
        assert_eq!(
            v.cursor_hint(
                DipPoint::new(l.fields[5].center_x(), l.fields[5].center_y()),
                b,
                &ctx
            ),
            Some(preysense_ui::window::CursorKind::Hand)
        );
        assert_eq!(
            v.cursor_hint(
                DipPoint::new(l.fields[6].center_x(), l.fields[6].center_y()),
                b,
                &ctx
            ),
            Some(preysense_ui::window::CursorKind::Hand)
        );
        assert!(!v.wants_text_cursor(
            DipPoint::new(l.fields[6].center_x(), l.fields[6].center_y()),
            b,
            &ctx
        ));
        assert!(v.wants_text_cursor(
            DipPoint::new(l.fields[4].center_x(), l.fields[4].center_y()),
            b,
            &ctx
        ));
        click(&mut v, b, l.fields[5]);
        click(&mut v, b, l.fields[3]);
        click(&mut v, b, l.fields[6]);
        click(&mut v, b, l.admin);
        assert!(v.editor.draft.run_as_admin);
        let buttons = v.footer(&ctx).action_rects(l.viewport.footer);
        click(&mut v, b, buttons[0]);
        assert_eq!(
            v.drain_actions(),
            vec![
                HwViewAction::BrowseGameExecutable("a".into()),
                HwViewAction::RefreshArtwork("a".into()),
                HwViewAction::BrowseGameWorkingDirectory("a".into()),
                HwViewAction::BrowseGameLaunchTarget("a".into()),
                HwViewAction::BrowseGameAdditionalExecutable("a".into()),
                HwViewAction::RemoveGame("a".into()),
            ]
        );
    }

    #[test]
    fn game_frequency_controls_keep_explicit_unlimited_over_a_mode_cap() {
        let mut draft = GameConfigView::default_draft("Demo","demo.exe");
        draft.apply_cpu_processor_policy = true;
        let mut v = GameConfigView::new("a",draft);
        v.set_reduced_motion(true);
        v.active_tab = GameConfigTab::Performance;
        let mut modes = [Overrides::default();5];
        modes[power_mode_to_index(PowerMode::Balanced)] = Overrides {
            frequency:true, p_core:Some(4200), e_core:Some(3000), ..Default::default()
        };
        let baseline = |min,max| FrequencyBaseline {hardware_min_mhz:Some(min),hardware_max_mhz:Some(max),..Default::default()};
        v.set_cpu_frequency_baselines(baseline(3100,5400),baseline(2100,4600),true,modes);
        assert_eq!(v.p_core_max_freq.mhz(),4200);
        assert_eq!(v.e_core_max_freq.mhz(),3000);
        let ctx = HwViewContext::default();
        let b = DipRect::new(0.0,0.0,600.0,840.0);
        let layout = v.layout(b);
        click(&mut v,b,layout.tracks[P_CORE_SLIDER+1]);
        assert!(!v.handle_key_down(0x24,&ctx));
        assert!(!v.handle_key_down(0x23,&ctx));
        v.commit_frequency(1,2100.0);
        assert_eq!(v.editor.draft.e_core_max_mhz,Some(2100));
        v.commit_frequency(1,4650.0);
        assert_eq!(v.e_core_max_freq.slider.draft_value,4650.0);
        assert_eq!(v.editor.draft.e_core_max_mhz,Some(0));
        let save = v.footer(&ctx).action_rects(layout.viewport.footer)[1];
        click(&mut v,b,save);
        let HwViewAction::SaveGameConfig { draft, .. } = v.drain_actions().remove(0) else {panic!("expected save")};
        assert_eq!(draft.p_core_max_mhz,None);
        assert_eq!(draft.e_core_max_mhz,Some(0));
        v.commit_frequency(1,3000.0);
        assert_eq!(v.editor.draft.e_core_max_mhz,None);
    }

    #[test]
    fn tuning_drag_is_draft_until_release_then_saved_with_selected_mode() {
        let mut v = GameConfigView::new("a", GameConfigView::default_draft("Demo", "demo.exe"));
        v.mode_overrides[0] = Overrides {
            pl1: Some(65),
            pl2: Some(115),
            tau: Some(56),
            ..Overrides::default()
        };
        let ctx = HwViewContext::default();
        let b = DipRect::new(0.0, 0.0, 600.0, 980.0);
        let l = v.layout(b);
        click(
            &mut v,
            b,
            DipRect::new(l.tabs.right() - 10.0, l.tabs.y, 6.0, 20.0),
        );
        assert_eq!(v.active_tab, GameConfigTab::Performance);
        let l = v.layout(b);
        click(&mut v, b, l.mode);
        let mode_row = l.popup(b, v.available_modes.len()).row(0);
        click(&mut v, b, mode_row);
        click(&mut v, b, l.boost);
        let l = v.layout(b);
        click(&mut v, b, l.gpu);
        let l = v.layout(b);
        click(&mut v, b, l.limits);
        let l = v.layout(b);
        let r = l.tracks[0];
        let pt = DipPoint::new(r.center_x(), r.center_y());
        let end = DipPoint::new(r.right() + 5.0, r.bottom());
        v.handle_pointer_down(pt, MouseButton::Left, b, &ctx);
        v.handle_pointer_move(end, b, &ctx);
        assert_eq!(v.pl1_row.slider.draft_value, 250.0);
        assert_ne!(v.pl1_row.watts, Some(250));
        v.handle_pointer_up(end, MouseButton::Left, b, &ctx);
        click(&mut v, b, l.limits);
        assert_eq!(v.editor.draft.cpu_pl1_watts, None);
        click(&mut v, b, l.limits);
        let l = v.layout(b);
        assert_eq!(v.editor.draft.fan_mode_override, None);
        click(&mut v, b, l.fan_toggle);
        assert_eq!(v.editor.draft.fan_mode_override, Some(FanControlMode::Auto));
        let l = v.layout(b);
        click(&mut v, b, l.fan);
        click(&mut v, b, l.profile);
        click(&mut v, b, r);
        assert_eq!(v.editor.draft.cpu_pl1_watts, Some(250));
        click(&mut v, b, l.profile);
        assert!(v.drain_actions().is_empty());
        let save = v.footer(&ctx).action_rects(l.viewport.footer)[1];
        click(&mut v, b, save);
        let HwViewAction::SaveGameConfig { draft, .. } = v.drain_actions().remove(0) else {
            panic!("expected save");
        };
        assert_eq!(draft.cpu_pl1_watts, Some(250));
        assert!(draft.cpu_pl2_watts.unwrap() < 250);
        assert_eq!(draft.power_mode, PowerMode::ALL[0]);
        assert!(draft.cpu_boost_override.is_some() && draft.gpu_power_limit_watts.is_some());
        assert_eq!(draft.fan_mode_override, Some(FanControlMode::Max));
    }

    #[test]
    fn gpu_power_slider_uses_250w_unprobed_fallback_and_respects_probed_vbios_range() {
        let mut view = GameConfigView::new(
            "g-gpu",
            GameConfigView::default_draft("Demo", r"D:\demo.exe"),
        );
        assert_eq!(view.gpu_slider.min, 5.0);
        assert_eq!(view.gpu_slider.max, 250.0);

        view.set_gpu_power_cap_range(None, None);
        assert_eq!(view.gpu_slider.min, 5.0);
        assert_eq!(view.gpu_slider.max, 250.0);

        view.set_gpu_power_cap_range(Some(50), Some(140));
        assert_eq!(view.gpu_slider.min, 50.0);
        assert_eq!(view.gpu_slider.max, 140.0);
        assert_eq!(view.gpu_slider.draft_value, 115.0);

        let mut high = GameConfigView::default_draft("High", r"D:\high.exe");
        high.gpu_power_limit_watts = Some(210);
        view.hydrate_game("g-high", high);
        assert_eq!(view.last_gpu, 210);
        assert_eq!(view.gpu_slider.max, 210.0);
        assert_eq!(view.gpu_slider.draft_value, 210.0);

        let mut normal = GameConfigView::default_draft("Normal", r"D:\normal.exe");
        normal.gpu_power_limit_watts = Some(100);
        view.set_gpu_power_cap_range(Some(50), Some(140));
        view.hydrate_game("g-norm", normal);
        assert_eq!(view.last_gpu, 100);
        assert_eq!(view.gpu_slider.max, 140.0);
        assert_eq!(view.gpu_slider.draft_value, 100.0);
    }

    #[test]
    fn defaults_run_as_admin_false_collapses_launch_detection_and_preview_has_no_overlays() {
        let draft = GameConfigView::default_draft("Hades II", r"D:\Games\Hades II\Hades2.exe");
        assert!(!draft.run_as_admin);
        let view = GameConfigView::new("hades-2", draft);
        assert_eq!(view.spec().width_dip, 600);
        assert!(view.spec().show_in_taskbar);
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
        assert_eq!(view.body_height() - collapsed, 192.0);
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

    #[test]
    fn launch_detection_expander_animates_with_motion_reveal_and_snaps_on_reduced_motion() {
        let mut view = GameConfigView::new(
            "g-anim",
            GameConfigView::default_draft("Demo", r"D:\demo.exe"),
        );
        view.popup_motion.set_animations_allowed(true);
        assert_eq!(view.launch_detection_reveal_progress(), 0.0);

        let t0 = Instant::now();
        view.toggle_launch_detection_at(t0);
        assert!(view.editor.launch_detection_expanded);
        assert!(view.next_deadline().is_some());
        let mid = t0 + std::time::Duration::from_millis(80);
        assert!(view.poll_motion(mid));
        let p_mid = view.launch_detection_reveal_progress();
        assert!(
            p_mid > 0.0 && p_mid < 1.0,
            "expected mid reveal progress, got {p_mid}"
        );

        let done = t0 + std::time::Duration::from_millis(200);
        view.poll_motion(done);
        assert_eq!(view.launch_detection_reveal_progress(), 1.0);
        assert!(
            view.next_deadline().is_none(),
            "zero idle timers after expand finishes"
        );

        // Collapse animates 120ms ease-in.
        let t1 = done + std::time::Duration::from_millis(50);
        view.toggle_launch_detection_at(t1);
        assert!(!view.editor.launch_detection_expanded);
        view.poll_motion(t1 + std::time::Duration::from_millis(140));
        assert_eq!(view.launch_detection_reveal_progress(), 0.0);
        assert!(view.next_deadline().is_none());

        // Reduced motion snaps immediately with zero timers.
        view.set_reduced_motion(true);
        view.toggle_launch_detection_at(t1 + std::time::Duration::from_millis(200));
        assert_eq!(view.launch_detection_reveal_progress(), 1.0);
        assert!(view.next_deadline().is_none());

        // Text input via handle_char updates draft live.
        view.display_name_box.focused = true;
        assert!(view.handle_char('!'));
        assert_eq!(view.editor.draft.display_name, "Demo!");
    }

    #[test]
    fn artwork_path_syncs_and_clears_cache_on_hidden() {
        let mut view = GameConfigView::new(
            "g-art",
            GameConfigView::default_draft("Demo", r"D:\demo.exe"),
        );
        assert!(!view.artwork_cache.is_active());
        assert!(!view.rounded_artwork_cache.borrow().is_active());
        assert_eq!(view.artwork_path, None);

        view.set_artwork_cache_active(true);
        view.set_artwork_path(Some(r"D:\Cache\demo.jpg".to_owned()));
        assert!(view.artwork_cache.is_active());
        assert!(view.rounded_artwork_cache.borrow().is_active());
        assert_eq!(view.artwork_path.as_deref(), Some(r"D:\Cache\demo.jpg"));
        assert!(view.artwork_preview.item.has_artwork);

        view.set_artwork_path(Some("   ".to_owned()));
        assert_eq!(view.artwork_path, None);
        assert!(!view.artwork_preview.item.has_artwork);

        view.on_hidden();
        assert!(!view.artwork_cache.is_active());
        assert!(!view.rounded_artwork_cache.borrow().is_active());
    }

    #[test]
    fn footer_buttons_register_in_uia_for_centralized_cursor_and_automation() {
        let mut view = GameConfigView::new(
            "g-footer",
            GameConfigView::default_draft("Demo", r"D:\demo.exe"),
        );
        let ctx = HwViewContext::default();
        let origin = PxRect::new(100, 100, 700, 478);
        let mut store = UiaTreeStore::new(Default::default(), 1801);
        view.register_uia(&mut store, &ctx, origin);

        let remove_node = store.get(1811).expect("RemoveButton registered in UIA");
        let save_node = store.get(1812).expect("SaveButton registered in UIA");
        assert_eq!(remove_node.automation_id, "GameConfiguration.RemoveButton");
        assert_eq!(save_node.automation_id, "GameConfiguration.SaveButton");
        assert!(remove_node.is_enabled);
        assert_eq!(
            store.hit_test_screen(
                (remove_node.bounds_screen_px.left + remove_node.bounds_screen_px.right) as f64
                    * 0.5,
                (remove_node.bounds_screen_px.top + remove_node.bounds_screen_px.bottom) as f64
                    * 0.5,
            ),
            Some(1811)
        );
        assert_eq!(
            crate::views::common::cursor_for_control(
                remove_node.control_type,
                remove_node.is_enabled,
            ),
            preysense_ui::window::CursorKind::Hand
        );
        assert_eq!(save_node.is_enabled, view.editor.save_enabled());
        assert!(save_node.bounds_screen_px.width() > 0 && save_node.bounds_screen_px.height() > 0);

        view.display_name_box.set_text("Demo Updated".to_owned());
        view.sync_fields();
        let mut store2 = UiaTreeStore::new(Default::default(), 1801);
        view.register_uia(&mut store2, &ctx, origin);
        let save_after = store2.get(1812).expect("SaveButton registered after edit");
        assert!(save_after.is_enabled);
        assert_eq!(
            store2.hit_test_screen(
                (save_after.bounds_screen_px.left + save_after.bounds_screen_px.right) as f64
                    * 0.5,
                (save_after.bounds_screen_px.top + save_after.bounds_screen_px.bottom) as f64
                    * 0.5,
            ),
            Some(1812)
        );
        assert_eq!(
            crate::views::common::cursor_for_control(
                save_after.control_type,
                save_after.is_enabled,
            ),
            preysense_ui::window::CursorKind::Hand
        );

        view.display_name_box.set_text(String::new());
        view.sync_fields();
        let mut store3 = UiaTreeStore::new(Default::default(), 1801);
        view.register_uia(&mut store3, &ctx, origin);
        let save_disabled = store3
            .get(1812)
            .expect("SaveButton registered when invalid");
        assert!(!save_disabled.is_enabled);
        assert_eq!(
            crate::views::common::cursor_for_control(
                save_disabled.control_type,
                save_disabled.is_enabled,
            ),
            preysense_ui::window::CursorKind::Arrow
        );
    }

    #[test]
    fn launch_detection_fields_register_uia_and_support_uia_edit() {
        let mut view = GameConfigView::new(
            "g-launch-uia",
            GameConfigView::default_draft("Demo", r"D:\demo.exe"),
        );
        view.editor.launch_detection_expanded = true;
        let ctx = HwViewContext::default();
        let origin = PxRect::new(0, 0, 700, 620);
        let mut store = UiaTreeStore::new(Default::default(), 1801);
        view.register_uia(&mut store, &ctx, origin);
        store
            .validate_integrity()
            .expect("GameConfig UIA tree must stay valid when Launch & Detection is expanded");

        for (id, expected_aid) in [
            (1823, "GameConfiguration.ExePathBox"),
            (1824, "GameConfiguration.LaunchArgsBox"),
            (1825, "GameConfiguration.WorkingDirButton"),
            (1826, "GameConfiguration.LaunchTargetButton"),
            (1827, "GameConfiguration.AdditionalExesButton"),
        ] {
            let node = store.get(id).expect("expected launch UIA node");
            assert_eq!(node.automation_id, expected_aid);
            assert!(node.is_enabled);
        }

        assert!(view.handle_uia_edit("GameConfiguration.LaunchArgsBox", Some("-windowed")));
        assert_eq!(view.editor.draft.launch_arguments, "-windowed");
    }

    #[test]
    fn thermal_limit_respects_hardware_range_capability_and_shared_save_lifecycle() {
        let mut view = GameConfigView::new(
            "g-th",
            GameConfigView::default_draft("Demo", r"D:\demo.exe"),
        );
        view.active_tab = GameConfigTab::Performance;
        // Unsupported hardware hides the section completely and reserves zero space.
        assert!(!view.thermal_limit_supported);
        let h_unsupported = view.body_height();

        view.set_thermal_limit_status(
            crate::tuning_view_state::CpuThermalLimitStatus {
                can_write: true,
                enabled: false,
                tj_max_celsius: Some(105),
                factory_celsius: Some(97),
                target_celsius: Some(97),
                minimum_celsius: 70,
                requires_reset: false,
            },
            Some(97),
        );
        assert!(view.thermal_limit_supported);
        assert_eq!(view.thermal_slider.min, 70.0);
        assert_eq!(view.thermal_slider.max, 105.0);
        assert!(view.body_height() > h_unsupported);

        let ctx = HwViewContext::default();
        let bounds = DipRect::new(0.0, 0.0, 600.0, 1200.0);
        let l = view.layout(bounds);
        assert!(!view.editor.save_enabled());
        click(&mut view, bounds, l.thermal);
        assert!(view.editor.draft.apply_cpu_thermal_limit);
        assert!(view.editor.save_enabled());

        // Dragging clamps strictly to min..=TjMax (never above Tj-Max).
        let l = view.layout(bounds);
        view.drag(THERMAL_SLIDER, l.thermal_slider.right() + 40.0, bounds, true);
        assert_eq!(view.editor.draft.cpu_thermal_limit_celsius, Some(105));
        view.drag(THERMAL_SLIDER, l.thermal_slider.x - 40.0, bounds, true);
        assert_eq!(view.editor.draft.cpu_thermal_limit_celsius, Some(70));

        // UIA exposes toggle + slider without inline Save/Reset buttons.
        let mut store = UiaTreeStore::new(Default::default(), 1801);
        view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 600, 1200));
        assert_eq!(
            store.get(1844).unwrap().automation_id,
            "GameConfiguration.OverrideCpuThermalLimitSwitch"
        );
        assert_eq!(
            store.get(1845).unwrap().automation_id,
            "GameConfiguration.SliderThermalLimit"
        );
    }

    #[test]
    fn unset_tau_inherits_factory_stop_without_creating_override() {
        let mut draft = GameConfigView::default_draft("Demo", r"D:\demo.exe");
        draft.power_mode = PowerMode::Performance;
        draft.cpu_pl1_watts = Some(80);
        draft.cpu_tau_seconds = None;
        let mut view = GameConfigView::new("demo", draft);

        // No factory Tau -> stops exclude 56 s and effective Tau is None.
        assert_eq!(view.effective_tau_seconds(), None);
        assert!(!view.tau_stops.contains(&56));

        // Setting factory Tau for Performance displays 56 s and positions thumb there,
        // without mutating `editor.draft.cpu_tau_seconds` or enabling Save.
        let mut defaults = [None; 5];
        defaults[power_mode_to_index(PowerMode::Performance)] = Some(56);
        view.set_factory_tau(defaults);
        assert_eq!(view.effective_tau_seconds(), Some(56));
        assert!(view.tau_stops.contains(&56));
        let idx = view.tau_slider.draft_value.round() as usize;
        assert_eq!(view.tau_stops[idx], 56);
        assert_eq!(view.editor.draft.cpu_tau_seconds, None);
        assert!(!view.editor.save_enabled());

        // Unset PL2 inherits Performance factory 140 W for slider position and readout
        // without creating a saved override.
        let mut pl_defaults = [(None, None); 5];
        pl_defaults[power_mode_to_index(PowerMode::Performance)] = (Some(75), Some(140));
        view.set_factory_pl(pl_defaults);
        view.pl2_row.set_watts(None);
        let (_, pl2_val, pl2_text) = view.effective_pl_display(true);
        assert_eq!(pl2_val, 140.0);
        assert_eq!(pl2_text, "140 W");
        assert_eq!(view.pl2_row.watts, None);
        assert_eq!(view.editor.draft.cpu_pl2_watts, None);
    }
}
