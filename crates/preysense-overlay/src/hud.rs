//! Native HUD overlay controller, foreground classification/tracking,
//! configured placement, lifecycle orchestration, and lazy manager.
//!
//! Mirrors:
//! - `PreySense.Overlay/HardwareOverlay.cs`
//! - `PreySense.Overlay/HardwareOverlay.Foreground.cs`
//! - `PreySense.Overlay/HardwareOverlay.Lifecycle.cs`
//! - `PreySense.Overlay/HardwareOverlay.PositionAndStyle.cs`
//! - `PreySense.Overlay/HardwareOverlay.Rendering.cs`
//! - `PreySense.Overlay/HardwareOverlayManager.cs`

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Instant;

use preysense_config::schema::{ConfigurationStore, OverlayOrientation, OverlayPreferences};
use preysense_config::themes::ApplicationPalette;
use preysense_contracts::{ApplicationTheme, TelemetryDemand, TemperatureUnit};
use preysense_platform::windows::Win32::Foundation::LRESULT;

use crate::config::{
    AppConfig, OverlayDemandState, OverlayMetricCoupling, OverlayTelemetrySelection,
};
use crate::etw_fps::EtwFpsMonitor;
use crate::graphs::GraphStore;
use crate::layout::{
    EstimatedTextMeasurer, FpsVisibilityState, LayoutInputs, LayoutWidthCache, MAX_SCALE_PERCENT,
    MIN_SCALE_PERCENT, OverlayLayoutMetrics, PointI, RectI, SizeI,
    clamp_to_display, compute_anchor_from_position, compute_overlay_layout_into, effective_scale,
    reposition_for_resize, snap_scale_percent,
};
use crate::native::{
    DibSurface, ForegroundWindowEvents, OsdWindow, OverlayWindowMessage, WM_OVERLAY_DISPLAY_CHANGED,
    WM_OVERLAY_FOREGROUND_CHANGED, WM_OVERLAY_REPAINT, WM_OVERLAY_TICK,
    foreground_window_and_pid, monitor_bounds_at, monitor_dpi_scale_at,
    primary_monitor_bounds, process_name_for_pid, window_dpi_scale,
};
use crate::renderer::OverlayRenderer;
use crate::studio::{
    ResolvedStudioConfig, StudioDemand, StudioPreset, StudioTelemetry, StudioTelemetryHistory,
    resolve_studio_config,
};
use crate::studio_renderer::{
    StudioOverlayRenderer, StudioRenderOptions, studio_dip_scale, studio_pixel_size,
};
use crate::telemetry::{FrameTelemetry, OverlayHardwareState, OverlayTelemetrySnapshot};
use crate::themes::ResolvedOverlayAppearance;

/// Desktop apps where focusing after our own UI keeps the overlay visible.
pub const DESKTOP_APPS: &[&str] = &[
    "chrome",
    "msedge",
    "firefox",
    "opera",
    "brave",
    "vivaldi",
    "iexplore",
    "chromium",
    "librewolf",
    "WindowsTerminal",
    "conhost",
    "cmd",
    "powershell",
    "pwsh",
    "alacritty",
    "wezterm-gui",
    "mintty",
    "discord",
    "slack",
    "Teams",
    "ms-teams",
    "Spotify",
    "WhatsApp",
    "Signal",
    "Telegram",
    "Code",
    "Notion",
    "obsidian",
    "zoom",
    "Skype",
    "steam",
    "steamwebhelper",
    "EpicGamesLauncher",
    "Battle.net",
    "GalaxyClient",
    "EADesktop",
    "UbisoftConnect",
    "vlc",
    "mpv",
    "mpc-hc64",
    "mpc-be64",
    "PotPlayerMini64",
    "wmplayer",
    "smplayer",
    "WINWORD",
    "EXCEL",
    "POWERPNT",
    "OUTLOOK",
    "Acrobat",
    "AcroRd32",
    "SumatraPDF",
    "explorer",
    "ShellExperienceHost",
    "SearchHost",
    "StartMenuExperienceHost",
    "ApplicationFrameHost",
    "SystemSettings",
    "Taskmgr",
];

/// Screenshot/capture tools that automatically hide the overlay while focused.
pub const SCREENSHOT_APPS: &[&str] = &[
    "SnippingTool",
    "ScreenSketch",
    "SnipSketch",
    "SnipAndSketch",
    "Photos",
    "Microsoft.Photos",
    "PhotosApp",
    "mspaint",
    "ShareX",
    "Greenshot",
    "Lightshot",
    "PicPick",
    "Snagit32",
    "SnagitEditor",
    "SnagitCapture",
    "ScreenClippingHost",
    "Facet",
];

pub fn is_desktop_app(process_name: &str) -> bool {
    DESKTOP_APPS
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(process_name))
}

pub fn is_screenshot_app(process_name: &str) -> bool {
    SCREENSHOT_APPS
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(process_name))
}

/// Result of processing a foreground window transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForegroundTransition {
    pub screenshot_hidden: bool,
    pub target_pid_update: Option<u32>,
    pub reset_fps_display: bool,
    pub demand_changed: bool,
}

/// Pure, testable foreground-window tracker matching `HardwareOverlay.Foreground.cs`.
#[derive(Debug, Default)]
pub struct ForegroundStateTracker {
    own_pid: u32,
    own_foreground: bool,
    desktop_foreground: bool,
    was_own_window: bool,
    keep_overlay_after_ui_hide: bool,
    screenshot_hidden: bool,
    last_fg_pid: u32,
    shown_pid: u32,
    classified_pid: u32,
    classified_process_name: Option<String>,
    fg_desktop: bool,
}

impl ForegroundStateTracker {
    pub fn new(own_pid: u32) -> Self {
        Self {
            own_pid,
            ..Default::default()
        }
    }

    pub fn reset(&mut self) {
        self.own_foreground = false;
        self.desktop_foreground = false;
        self.was_own_window = false;
        self.keep_overlay_after_ui_hide = false;
        self.screenshot_hidden = false;
        self.last_fg_pid = 0;
        self.shown_pid = 0;
        self.classified_pid = 0;
        self.classified_process_name = None;
        self.fg_desktop = false;
    }

    pub fn clear_keep_after_ui_hide(&mut self) {
        self.keep_overlay_after_ui_hide = false;
    }

    pub const fn own_foreground(&self) -> bool {
        self.own_foreground
    }

    pub const fn desktop_foreground(&self) -> bool {
        self.desktop_foreground
    }

    pub const fn keep_overlay_after_ui_hide(&self) -> bool {
        self.keep_overlay_after_ui_hide
    }

    pub const fn screenshot_hidden(&self) -> bool {
        self.screenshot_hidden
    }

    pub const fn last_fg_pid(&self) -> u32 {
        self.last_fg_pid
    }

    pub const fn shown_pid(&self) -> u32 {
        self.shown_pid
    }

    pub const fn is_fg_desktop(&self) -> bool {
        self.fg_desktop
    }

    /// Evaluates a foreground PID transition using a caller-supplied process-name resolver.
    pub fn evaluate(
        &mut self,
        fg_pid: u32,
        current_target_pid: Option<u32>,
        mut resolve_name: impl FnMut(u32) -> Option<String>,
    ) -> ForegroundTransition {
        let own_window = fg_pid == 0 || fg_pid == self.own_pid;
        let process_name = if own_window {
            None
        } else {
            if fg_pid != self.classified_pid {
                self.classified_pid = fg_pid;
                self.classified_process_name = resolve_name(fg_pid);
            }
            self.classified_process_name.as_deref()
        };

        let desktop_fg = process_name.is_some_and(is_desktop_app);
        self.own_foreground = own_window;
        self.desktop_foreground = desktop_fg;
        if self.was_own_window && desktop_fg {
            self.keep_overlay_after_ui_hide = true;
        } else if !own_window && !desktop_fg {
            self.keep_overlay_after_ui_hide = false;
        }

        let screenshot_active = process_name.is_some_and(is_screenshot_app);
        let prev_screenshot = self.screenshot_hidden;
        self.screenshot_hidden = screenshot_active;
        if screenshot_active {
            self.was_own_window = own_window;
            return ForegroundTransition {
                screenshot_hidden: true,
                target_pid_update: None,
                reset_fps_display: false,
                demand_changed: !prev_screenshot,
            };
        }

        let mut target_pid_update = None;
        let mut reset_fps_display = false;
        if let Some(current_target) = current_target_pid {
            if own_window || (self.keep_overlay_after_ui_hide && desktop_fg) {
                if self.shown_pid != 0 {
                    target_pid_update = Some(self.shown_pid);
                }
            } else if fg_pid != self.last_fg_pid || current_target != fg_pid {
                self.last_fg_pid = fg_pid;
                if fg_pid != self.shown_pid {
                    reset_fps_display = true;
                }
                target_pid_update = Some(fg_pid);
                if !desktop_fg {
                    self.shown_pid = fg_pid;
                }
                self.fg_desktop = desktop_fg;
            }
        }

        self.was_own_window = own_window;
        ForegroundTransition {
            screenshot_hidden: false,
            target_pid_update,
            reset_fps_display,
            demand_changed: prev_screenshot || target_pid_update.is_some(),
        }
    }
}

/// Persisted placement update emitted by scale or preset reposition actions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayPositionUpdate {
    pub anchor: i32,
    pub offset_x: i32,
    pub offset_y: i32,
    pub horizontal: Option<String>,
    pub vertical: Option<String>,
    pub scale_percent: Option<u32>,
}

impl OverlayPositionUpdate {
    pub fn apply_to(&self, prefs: &mut OverlayPreferences) {
        if let Some(sc) = self.scale_percent {
            prefs.scale_percent = sc;
            return;
        }
        prefs.anchor = self.anchor;
        prefs.offset_x = self.offset_x;
        prefs.offset_y = self.offset_y;
        if let Some(ref h) = self.horizontal {
            prefs.position_horizontal = h.clone();
        }
        if let Some(ref v) = self.vertical {
            prefs.position_vertical = v.clone();
        }
        if self.horizontal.is_none() && self.vertical.is_none() {
            prefs.position_horizontal.clear();
            prefs.position_vertical.clear();
        }
    }
}

/// Independent native HUD overlay controller.
///
/// Constructing `HardwareOverlay::new()` allocates **zero** Win32 windows,
/// **zero** Direct2D/DirectWrite devices, **zero** ETW sessions, and **zero**
/// foreground hooks. All native resources are created strictly on demand while
/// active and torn down cleanly on [`stop`](Self::stop) or drop.
pub struct HardwareOverlay {
    active: bool,
    hidden: bool,
    show_fps: bool,
    show_headers: bool,
    show_labels: bool,
    entry_gap_pixels: i32,
    orientation: OverlayOrientation,
    columns: usize,
    scale_percent: i32,
    dpi_scale: f32,
    temp_unit: TemperatureUnit,
    app_theme: ApplicationTheme,
    custom_app_palette: Option<ApplicationPalette>,

    column_cpu: Vec<String>,
    column_gpu: Vec<String>,
    slot_rows: Vec<Option<i32>>,
    slot_cols: Vec<Option<i32>>,
    selected_metrics: OverlayTelemetrySelection,

    appearance: ResolvedOverlayAppearance,
    hardware: OverlayHardwareState,
    graphs: GraphStore,
    fps_visibility: FpsVisibilityState,
    width_cache: LayoutWidthCache,
    foreground: ForegroundStateTracker,
    // Retain the selected alignment across scale and dynamic layout changes.
    alignment: Option<(String, String, i32)>,
    position_offset: PointI,
    // Older configurations can store a corner and two distances instead of a named alignment.
    saved_corner: Option<(i32, i32, i32)>,
    location: PointI,
    size: SizeI,

    start_instant: Instant,
    fps_monitor: Option<Arc<EtwFpsMonitor>>,
    etw_error_slot: Arc<AtomicU32>,
    etw_start_failed_code: Option<u32>,
    last_etw_error: Option<u32>,
    foreground_events: Option<ForegroundWindowEvents>,
    window: Option<OsdWindow>,
    renderer: Option<OverlayRenderer>,
    studio_renderer: Option<StudioOverlayRenderer>,
    studio_config: Option<ResolvedStudioConfig>,
    studio_demand: StudioDemand,
    studio_telemetry: StudioTelemetry,
    studio_history: StudioTelemetryHistory,
    last_painted_studio_telemetry: StudioTelemetry,
    pending_layout: Option<OverlayLayoutMetrics>,
    last_demand: OverlayDemandState,
    has_painted: bool,
    last_painted_hw: OverlayHardwareState,
    last_painted_fps: Option<i32>,
}

impl std::fmt::Debug for HardwareOverlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HardwareOverlay")
            .field("active", &self.active)
            .field("hidden", &self.hidden)
            .field("screenshot_hidden", &self.foreground.screenshot_hidden())
            .field("studio_mode", &self.studio_config.is_some())
            .field("show_fps", &self.show_fps)
            .field("scale_percent", &self.scale_percent)
            .field("has_window", &self.window.is_some())
            .field("has_renderer", &self.has_renderer())
            .field("has_fps_monitor", &self.fps_monitor.is_some())
            .field("location", &self.location)
            .field("size", &self.size)
            .finish()
    }
}

impl Default for HardwareOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl HardwareOverlay {
    /// Creates an inactive overlay with zero native handles, devices, or ETW sessions.
    pub fn new() -> Self {
        let default_prefs = OverlayPreferences::default();
        let appearance =
            ResolvedOverlayAppearance::resolve(&default_prefs, ApplicationTheme::Graphite, None);
        Self {
            active: false,
            hidden: false,
            show_fps: true,
            show_headers: true,
            show_labels: true,
            entry_gap_pixels: 6,
            orientation: OverlayOrientation::Horizontal,
            columns: 1,
            scale_percent: 100,
            dpi_scale: 1.0,
            temp_unit: TemperatureUnit::Celsius,
            app_theme: ApplicationTheme::Graphite,
            custom_app_palette: None,
            column_cpu: Vec::new(),
            column_gpu: Vec::new(),
            slot_rows: Vec::new(),
            slot_cols: Vec::new(),
            selected_metrics: OverlayTelemetrySelection::NONE,
            appearance,
            hardware: OverlayHardwareState::default(),
            graphs: GraphStore::new(),
            fps_visibility: FpsVisibilityState::new(),
            width_cache: LayoutWidthCache::new(),
            foreground: ForegroundStateTracker::new(std::process::id()),
            alignment: None,
            position_offset: PointI::default(),
            saved_corner: None,
            location: PointI::new(50, 50),
            size: SizeI::new(350, 50),
            start_instant: Instant::now(),
            fps_monitor: None,
            etw_error_slot: Arc::new(AtomicU32::new(0)),
            etw_start_failed_code: None,
            last_etw_error: None,
            foreground_events: None,
            window: None,
            renderer: None,
            studio_renderer: None,
            studio_config: None,
            studio_demand: StudioDemand::default(),
            studio_telemetry: StudioTelemetry::default(),
            studio_history: StudioTelemetryHistory::new(),
            last_painted_studio_telemetry: StudioTelemetry::default(),
            pending_layout: None,
            last_demand: OverlayDemandState::INACTIVE,
            has_painted: false,
            last_painted_hw: OverlayHardwareState::default(),
            last_painted_fps: None,
        }
    }

    pub const fn is_active(&self) -> bool {
        self.active
    }

    pub const fn is_showing(&self) -> bool {
        self.active && !self.hidden && !self.foreground.screenshot_hidden()
    }

    pub const fn is_studio_mode(&self) -> bool {
        self.studio_config.is_some()
    }

    pub fn active_studio_preset(&self) -> Option<&StudioPreset> {
        self.studio_config.as_ref().map(|c| &c.preset)
    }

    pub fn active_studio_config(&self) -> Option<&ResolvedStudioConfig> {
        self.studio_config.as_ref()
    }

    pub const fn studio_demand(&self) -> StudioDemand {
        self.studio_demand
    }

    pub const fn studio_telemetry(&self) -> &StudioTelemetry {
        &self.studio_telemetry
    }

    pub const fn studio_history(&self) -> &StudioTelemetryHistory {
        &self.studio_history
    }

    pub fn studio_surface(&self) -> Option<&DibSurface> {
        self.studio_renderer
            .as_ref()
            .and_then(StudioOverlayRenderer::surface)
    }

    pub const fn has_native_window(&self) -> bool {
        matches!(&self.window, Some(win) if win.has_handle())
    }

    pub const fn has_renderer(&self) -> bool {
        self.renderer.is_some() || self.studio_renderer.is_some()
    }

    pub const fn has_fps_monitor(&self) -> bool {
        self.fps_monitor.is_some()
    }

    pub fn take_last_etw_error(&mut self) -> Option<u32> {
        let async_err = self.etw_error_slot.swap(0, Ordering::AcqRel);
        if async_err != 0 {
            self.etw_start_failed_code = Some(async_err);
            return Some(async_err);
        }
        self.last_etw_error.take()
    }

    pub fn has_foreground_hook(&self) -> bool {
        self.foreground_events.is_some()
    }

    pub const fn location(&self) -> PointI {
        self.location
    }

    pub const fn size(&self) -> SizeI {
        self.size
    }

    pub const fn scale_percent(&self) -> i32 {
        self.scale_percent
    }

    pub const fn temperature_unit(&self) -> TemperatureUnit {
        self.temp_unit
    }

    pub const fn demand_state(&self) -> OverlayDemandState {
        self.last_demand
    }

    pub const fn telemetry_demand(&self) -> TelemetryDemand {
        self.last_demand.telemetry_demand
    }

    pub const fn hardware_state(&self) -> &OverlayHardwareState {
        &self.hardware
    }

    pub const fn graph_store(&self) -> &GraphStore {
        &self.graphs
    }

    pub const fn appearance(&self) -> &ResolvedOverlayAppearance {
        &self.appearance
    }

    pub const fn selected_metrics(&self) -> OverlayTelemetrySelection {
        self.selected_metrics
    }

    pub const fn current_fps(&self) -> i32 {
        self.fps_visibility.current_fps()
    }

    pub fn set_dpi_scale(&mut self, dpi_scale: f32) {
        self.dpi_scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
            dpi_scale.clamp(0.5, 4.0)
        } else {
            1.0
        };
    }

    pub fn set_temperature_unit(&mut self, unit: TemperatureUnit) {
        if self.temp_unit != unit {
            self.temp_unit = unit;
            self.has_painted = false;
        }
    }

    fn now_ms(&self) -> u64 {
        self.start_instant.elapsed().as_millis() as u64
    }

    /// Loads display slots, coupling, graph histories, and selected metric mask from `prefs`,
    /// or activates Overlay Studio mode whenever `prefs` resolves to a declarative Studio preset.
    pub fn load_display_configuration(&mut self, prefs: &OverlayPreferences) {
        if let Some(cfg) = resolve_studio_config(prefs) {
            let preset_changed = self
                .studio_config
                .as_ref()
                .is_none_or(|prev| prev.preset.id != cfg.preset.id);
            if preset_changed {
                self.studio_history.clear();
                self.studio_telemetry = StudioTelemetry::default();
                self.last_painted_studio_telemetry = StudioTelemetry::default();
            }
            let demand = cfg.preset.demand();
            let non_fps_hw = OverlayTelemetrySelection(
                demand.telemetry_selection.0 & !OverlayTelemetrySelection::FRAME_RATE.0,
            );
            self.studio_demand = demand;
            self.studio_config = Some(cfg);
            self.show_fps = demand.etw_fps;
            self.selected_metrics = non_fps_hw;
            self.column_cpu.clear();
            self.column_gpu.clear();
            self.slot_rows.clear();
            self.slot_cols.clear();
            self.graphs.clear_all();
            self.has_painted = false;
            self.sync_demand_state();
            return;
        }

        self.studio_config = None;
        self.studio_demand = StudioDemand::default();
        self.studio_history.clear();
        self.studio_telemetry = StudioTelemetry::default();
        self.last_painted_studio_telemetry = StudioTelemetry::default();

        let automatic = crate::presets::is_preysense_grid(prefs);
        let show_cpu = automatic || prefs.show_cpu_metrics;
        let show_gpu = automatic || prefs.show_gpu_metrics;
        let expanded = OverlayMetricCoupling::expand_for_layout(
            &prefs.slots,
            prefs.orientation,
            show_cpu,
            show_gpu,
        );
        self.column_cpu = expanded.iter().map(|s| s.cpu_metric.clone()).collect();
        self.column_gpu = expanded.iter().map(|s| s.gpu_metric.clone()).collect();
        self.slot_rows = expanded.iter().map(|s| s.row).collect();
        self.slot_cols = expanded.iter().map(|s| s.column).collect();
        self.graphs.configure(&expanded);
        self.selected_metrics = OverlayTelemetrySelection::from_expanded_slots(&expanded);
        self.show_fps = prefs.show_fps;
        self.show_headers = if automatic {
            prefs.orientation == OverlayOrientation::Horizontal
        } else {
            prefs.show_headers
        };
        self.show_labels = automatic || prefs.show_labels;
        self.entry_gap_pixels = if automatic {
            crate::presets::OverlayDesignPreset::PreySenseDefault.spec().entry_gap_pixels
        } else {
            prefs.entry_gap_pixels.min(24)
        } as i32;
        self.orientation = prefs.orientation;
        let coupled_count = prefs.slots.len().clamp(1, crate::config::MAX_METRIC_SLOTS);
        let device_bands = usize::from(show_cpu) + usize::from(show_gpu);
        self.columns = if prefs.orientation == OverlayOrientation::Horizontal {
            coupled_count
        } else {
            device_bands.max(1)
        };
        self.has_painted = false;
        self.sync_demand_state();
    }

    /// Applies appearance settings without altering metrics, layout, or polling.
    pub fn apply_colors(
        &mut self,
        prefs: &OverlayPreferences,
        app_theme: ApplicationTheme,
        custom_app_palette: Option<&ApplicationPalette>,
    ) {
        self.app_theme = app_theme;
        self.custom_app_palette = custom_app_palette.cloned();
        self.appearance = ResolvedOverlayAppearance::resolve(prefs, app_theme, custom_app_palette);
        if let Some(updated) = resolve_studio_config(prefs)
            && let Some(ref mut current) = self.studio_config
        {
            current.theme_id = updated.theme_id;
            current.background_opacity_percent = updated.background_opacity_percent;
            current.text_opacity_percent = updated.text_opacity_percent;
            current.corner_radius_override_dip = updated.corner_radius_override_dip;
            current.transparent_background = updated.transparent_background;
        }
        self.has_painted = false;
    }

    /// Computes overlay pixel size for `scale_percent` without creating any Win32 window.
    pub fn calculate_size(&mut self, scale_percent: i32) -> SizeI {
        if let Some(ref cfg) = self.studio_config {
            return studio_pixel_size(&cfg.preset, studio_dip_scale(scale_percent, self.dpi_scale));
        }
        let sc = effective_scale(scale_percent, self.dpi_scale);
        let mut layout = self.pending_layout.take().unwrap_or_default();
        self.compute_layout_into(sc, self.now_ms(), &mut layout);
        let size = layout.size();
        self.pending_layout = Some(layout);
        size
    }

    /// Computes complete layout geometry using the active DirectWrite renderer when
    /// available, or the deterministic headless `EstimatedTextMeasurer` otherwise.
    pub fn compute_layout(&mut self, scale: f32, now_ms: u64) -> OverlayLayoutMetrics {
        let mut layout = OverlayLayoutMetrics::default();
        self.compute_layout_into(scale, now_ms, &mut layout);
        layout
    }

    fn compute_layout_into(&mut self, scale: f32, now_ms: u64, out: &mut OverlayLayoutMetrics) {
        let show_fps = self.show_fps && self.fps_visibility.is_visible(now_ms);
        let inputs = LayoutInputs {
            scale,
            orientation: self.orientation,
            columns: self.columns,
            column_cpu: &self.column_cpu,
            column_gpu: &self.column_gpu,
            slot_rows: &self.slot_rows,
            slot_cols: &self.slot_cols,
            show_fps,
            fps_value: self.fps_visibility.current_fps(),
            show_headers: self.show_headers,
            show_labels: self.show_labels,
            entry_gap_pixels: self.entry_gap_pixels,
            temp_unit: self.temp_unit,
            hardware: &self.hardware,
            graphs: &self.graphs,
        };
        if let Some(ref mut renderer) = self.renderer {
            compute_overlay_layout_into(&inputs, renderer, &mut self.width_cache, out);
        } else {
            let mut estimated = EstimatedTextMeasurer;
            compute_overlay_layout_into(&inputs, &mut estimated, &mut self.width_cache, out);
        }
    }

    /// Restores overlay location from `prefs` onto `screen_bounds` without writing config.
    pub fn restore_position(&mut self, prefs: &OverlayPreferences, screen_bounds: RectI) {
        self.saved_corner = None;
        self.alignment = None;
        self.position_offset = PointI::new(prefs.position_offset_x, prefs.position_offset_y);
        let named = !prefs.position_horizontal.trim().is_empty()
            && !prefs.position_vertical.trim().is_empty();
        if let Some(ref cfg) = self.studio_config && (prefs.anchor < 0 || named) {
            let h = if prefs.position_horizontal.trim().is_empty() {
                cfg.preset.anchor.horizontal_str()
            } else {
                prefs.position_horizontal.as_str()
            };
            let v = if prefs.position_vertical.trim().is_empty() {
                cfg.preset.anchor.vertical_str()
            } else {
                prefs.position_vertical.as_str()
            };
            // Margins are display DIPs. HUD zoom affects only the panel contents.
            let margin = (cfg.preset.margin_dip * self.dpi_scale).round() as i32;
            self.alignment = Some((h.to_owned(), v.to_owned(), margin));
        } else if named {
            self.alignment = Some((prefs.position_horizontal.clone(), prefs.position_vertical.clone(),
                crate::layout::PRESET_EDGE_MARGIN));
        } else {
            self.saved_corner = Some((prefs.anchor, prefs.offset_x, prefs.offset_y));
        }
        self.update_location(screen_bounds);
    }

    fn current_monitor_bounds(&self) -> RectI {
        monitor_bounds_at(PointI::new(
            self.location.x + self.size.width / 2,
            self.location.y + self.size.height / 2,
        ))
    }

    fn update_location(&mut self, screen_bounds: RectI) {
        let pos = self.location_for_size(screen_bounds, self.size);
        self.location = pos;
        if let Some(ref mut win) = self.window {
            win.set_bounds_core(pos.x, pos.y, self.size.width, self.size.height);
        }
    }

    /// Places the overlay at a named alignment preset (`Left`/`Center`/`Right`,
    /// `Top`/`Center`/`Bottom`) and optionally returns a persistence update.
    pub fn set_configured_position(
        &mut self,
        horizontal: &str,
        vertical: &str,
        screen_bounds: RectI,
        persist: bool,
    ) -> Option<OverlayPositionUpdate> {
        let h = if horizontal.trim().is_empty() {
            "Left"
        } else {
            horizontal
        };
        let v = if vertical.trim().is_empty() {
            "Top"
        } else {
            vertical
        };
        self.saved_corner = None;
        let margin = self.studio_config.as_ref().map_or(crate::layout::PRESET_EDGE_MARGIN, |cfg| {
            (cfg.preset.margin_dip * self.dpi_scale).round() as i32
        });
        self.alignment = Some((h.to_owned(), v.to_owned(), margin));
        self.update_location(screen_bounds);
        persist.then(|| {
            let rect = RectI::new(self.location.x, self.location.y, self.size.width, self.size.height);
            let (anchor, offset_x, offset_y) = compute_anchor_from_position(screen_bounds, rect);
            OverlayPositionUpdate {
                anchor,
                offset_x,
                offset_y,
                horizontal: Some(h.to_owned()),
                vertical: Some(v.to_owned()),
                scale_percent: None,
            }
        })
    }

    /// Activates the overlay in headless state (no Win32 HWND, no D2D device, no live
    /// ETW session spawned) for deterministic testing and dry-run verification.
    pub fn start_headless(
        &mut self,
        prefs: &OverlayPreferences,
        app_theme: ApplicationTheme,
        custom_app_palette: Option<&ApplicationPalette>,
        screen_bounds: RectI,
    ) {
        self.load_display_configuration(prefs);
        self.hardware.reset_metrics();
        self.graphs.clear_all();
        self.studio_telemetry = StudioTelemetry::default();
        self.studio_history.clear();
        self.last_painted_studio_telemetry = StudioTelemetry::default();
        self.active = true;
        self.hidden = false;
        self.foreground.reset();
        self.fps_visibility.reset();
        self.scale_percent = prefs
            .scale_percent
            .clamp(MIN_SCALE_PERCENT as u32, MAX_SCALE_PERCENT as u32)
            as i32;
        self.apply_colors(prefs, app_theme, custom_app_palette);
        self.size = self.calculate_size(self.scale_percent);
        self.restore_position(prefs, screen_bounds);
        self.sync_demand_state();
    }

    /// The HWND can outlive this call and dispatch synchronously during Win32
    /// operations. A weak owner avoids a cycle and a reentrant mutable borrow.
    fn message_handler(owner: &Rc<RefCell<Self>>) -> impl FnMut(OverlayWindowMessage) -> Option<LRESULT> + 'static {
        let weak = Rc::downgrade(owner);
        move |msg| {
            let owner = weak.upgrade()?;
            let mut overlay = owner.try_borrow_mut().ok()?;
            overlay.handle_window_message(msg);
            match msg {
                OverlayWindowMessage::Repaint | OverlayWindowMessage::Tick
                | OverlayWindowMessage::DisplaySettingsChanged | OverlayWindowMessage::ForegroundChanged => Some(LRESULT(0)),
                OverlayWindowMessage::NcDestroy => None,
            }
        }
    }

    /// Activates the native HUD on its owning UI thread.
    pub fn start(
        owner: &Rc<RefCell<Self>>,
        prefs: &OverlayPreferences,
        app_theme: ApplicationTheme,
        custom_app_palette: Option<&ApplicationPalette>,
    ) -> OverlayDemandState {
        let mut overlay = owner.borrow_mut();
        let screen_bounds = primary_monitor_bounds();
        overlay.dpi_scale = monitor_dpi_scale_at(PointI::new(
            screen_bounds.left() + screen_bounds.width / 2,
            screen_bounds.top() + screen_bounds.height / 2,
        ));
        if resolve_studio_config(prefs).is_some() {
            overlay.renderer = None;
            if overlay.studio_renderer.is_none() {
                overlay.studio_renderer = StudioOverlayRenderer::new();
            }
        } else {
            overlay.studio_renderer = None;
            if overlay.renderer.is_none() {
                overlay.renderer = OverlayRenderer::new();
            }
        }
        overlay.start_headless(prefs, app_theme, custom_app_palette, screen_bounds);
        let mut win = overlay.window.take().unwrap_or_default();
        win.set_message_handler(Self::message_handler(owner));
        win.set_bounds(
            overlay.location.x,
            overlay.location.y,
            overlay.size.width,
            overlay.size.height,
        );
        if !win.show() {
            overlay.stop();
            return OverlayDemandState::INACTIVE;
        }
        let actual_dpi = window_dpi_scale(win.hwnd());
        overlay.window = Some(win);
        if (actual_dpi - overlay.dpi_scale).abs() > 0.01 {
            let scale_percent = overlay.scale_percent;
            overlay.dpi_scale = actual_dpi;
            overlay.size = overlay.calculate_size(scale_percent);
            overlay.restore_position(prefs, screen_bounds);
        }
        overlay.paint_now();
        overlay.ensure_fps_monitor(true);
        overlay.start_foreground_events();
        let (_, fg_pid) = foreground_window_and_pid();
        let _ = overlay.handle_foreground_pid(fg_pid, process_name_for_pid);
        overlay.sync_demand_state();
        overlay.last_demand
    }

    /// Tears down all native resources (WinEvent hook, ETW session, D2D/DWrite device,
    /// DIB surface, and HWND) and clears demand immediately.
    pub fn stop(&mut self) {
        self.active = false;
        self.hidden = false;
        self.stop_foreground_events();
        if let Some(mut win) = self.window.take() {
            win.hide();
            win.destroy();
        }
        if let Some(fps) = self.fps_monitor.take() {
            fps.request_stop();
            enqueue_etw_stop(fps);
        }
        self.etw_error_slot.store(0, Ordering::Release);
        self.etw_start_failed_code = None;
        self.last_etw_error = None;
        self.fps_visibility.reset();
        self.pending_layout = None;
        self.width_cache.clear();
        if let Some(mut renderer) = self.renderer.take() {
            renderer.clear_caches();
        }
        if let Some(mut studio_renderer) = self.studio_renderer.take() {
            studio_renderer.clear_caches();
        }
        self.studio_history.clear();
        self.studio_telemetry = StudioTelemetry::default();
        self.last_painted_studio_telemetry = StudioTelemetry::default();
        self.has_painted = false;
        self.last_painted_hw = OverlayHardwareState::default();
        self.last_painted_fps = None;
        self.last_demand = OverlayDemandState::INACTIVE;
    }

    fn sync_renderer_for_active_mode(&mut self) {
        if !self.has_renderer() && self.window.is_none() {
            return;
        }
        if self.studio_config.is_some() {
            if let Some(mut r) = self.renderer.take() {
                r.clear_caches();
            }
            if self.studio_renderer.is_none() {
                self.studio_renderer = StudioOverlayRenderer::new();
            }
        } else {
            if let Some(mut r) = self.studio_renderer.take() {
                r.clear_caches();
            }
            if self.renderer.is_none() {
                self.renderer = OverlayRenderer::new();
                self.width_cache.clear();
            }
        }
    }

    /// Refreshes display flags, slots, scale, and colors while running.
    pub fn refresh_display_flags(
        &mut self,
        prefs: &OverlayPreferences,
        app_theme: ApplicationTheme,
        custom_app_palette: Option<&ApplicationPalette>,
        screen_bounds: RectI,
        spawn_native_fps: bool,
    ) -> Option<OverlayPositionUpdate> {
        self.load_display_configuration(prefs);
        let configured_scale = prefs
            .scale_percent
            .clamp(MIN_SCALE_PERCENT as u32, MAX_SCALE_PERCENT as u32)
            as i32;
        let mut position_update = None;

        if configured_scale != self.scale_percent {
            position_update = Some(self.apply_scale(configured_scale, screen_bounds));
        } else {
            let new_size = self.calculate_size(self.scale_percent);
            if new_size != self.size {
                let new_loc =
                    self.location_for_size(screen_bounds, new_size);
                self.location = new_loc;
                self.size = new_size;
                if let Some(ref mut win) = self.window {
                    win.set_bounds(new_loc.x, new_loc.y, new_size.width, new_size.height);
                }
                let rect = RectI::new(new_loc.x, new_loc.y, new_size.width, new_size.height);
                let (anchor, offset_x, offset_y) =
                    compute_anchor_from_position(screen_bounds, rect);
                position_update = Some(OverlayPositionUpdate {
                    anchor,
                    offset_x,
                    offset_y,
                    horizontal: None,
                    vertical: None,
                    scale_percent: None,
                });
            }
        }

        self.apply_colors(prefs, app_theme, custom_app_palette);
        self.sync_renderer_for_active_mode();
        self.etw_start_failed_code = None;

        if self.active {
            self.foreground.clear_keep_after_ui_hide();
            if self.hidden {
                self.hidden = false;
                if let Some(ref mut win) = self.window {
                    let _ = win.show();
                }
            }
            if self.ensure_fps_monitor(spawn_native_fps) && self.window.is_some() {
                let (_, fg_pid) = foreground_window_and_pid();
                let _ = self.handle_foreground_pid(fg_pid, process_name_for_pid);
            }
            self.sync_demand_state();
            if self.has_renderer() {
                self.paint_now();
            }
        } else {
            let _ = self.ensure_fps_monitor(spawn_native_fps);
        }

        position_update
    }

    /// Apply a complete design without persisting a resize of the previous design
    /// or overriding temporary foreground/screenshot visibility.
    fn apply_preset_config(
        &mut self,
        prefs: &OverlayPreferences,
        app_theme: ApplicationTheme,
        custom_app_palette: Option<&ApplicationPalette>,
        screen_bounds: RectI,
    ) {
        self.load_display_configuration(prefs);
        self.width_cache.clear();
        self.scale_percent = prefs.scale_percent.clamp(MIN_SCALE_PERCENT as u32, MAX_SCALE_PERCENT as u32) as i32;
        self.apply_colors(prefs, app_theme, custom_app_palette);
        self.sync_renderer_for_active_mode();
        self.etw_start_failed_code = None;
        if self.ensure_fps_monitor(self.window.is_some()) && self.window.is_some() {
            let (_, fg_pid) = foreground_window_and_pid();
            let _ = self.handle_foreground_pid(fg_pid, process_name_for_pid);
        }
        self.sync_demand_state();
        self.size = self.calculate_size(self.scale_percent);
        self.restore_position(prefs, screen_bounds);
        if self.is_showing() && self.has_renderer() {
            self.paint_now();
        }
    }

    /// Updates only appearance colors/opacity/radius and requests a repaint if active.
    pub fn refresh_appearance(
        &mut self,
        prefs: &OverlayPreferences,
        app_theme: ApplicationTheme,
        custom_app_palette: Option<&ApplicationPalette>,
    ) {
        self.apply_colors(prefs, app_theme, custom_app_palette);
        if self.active && self.is_showing() && self.has_renderer() {
            self.paint_now();
        }
    }

    /// Applies one telemetry snapshot from the core coordinator.
    ///
    /// - Fan-only snapshots and snapshots while inactive/hidden are ignored.
    /// - FPS-only overlays consume only `frames_per_second` without copying any
    ///   other consumer's hardware sensor fields.
    pub fn on_telemetry_snapshot(&mut self, snapshot: &OverlayTelemetrySnapshot) {
        self.on_telemetry_snapshot_at(snapshot, self.now_ms());
    }

    pub fn on_telemetry_snapshot_at(&mut self, snapshot: &OverlayTelemetrySnapshot, now_ms: u64) {
        if !self.apply_telemetry_snapshot_at(snapshot, now_ms) {
            return;
        }
        if let Some(ref win) = self.window
            && win.has_handle()
        {
            let _ = win.post_message(WM_OVERLAY_REPAINT);
        }
    }

    fn apply_telemetry_snapshot_at(
        &mut self,
        snapshot: &OverlayTelemetrySnapshot,
        now_ms: u64,
    ) -> bool {
        if !self.active || !self.is_showing() || snapshot.is_fan_only {
            return false;
        }

        if let Some(ref cfg) = self.studio_config {
            if self.studio_demand.etw_fps {
                self.fps_visibility
                    .update(snapshot.frames_per_second.unwrap_or(f64::NAN), now_ms);
            }
            let next =
                StudioTelemetry::from_overlay_snapshot_with_demand(snapshot, self.studio_demand);
            let has_graphs = cfg.preset.has_graphs();
            if has_graphs {
                self.studio_history.record_for_preset(&cfg.preset, &next);
            }
            let changed = !self.has_painted || has_graphs || next != self.last_painted_studio_telemetry;
            self.studio_telemetry = next;
            return changed;
        }

        if self.selected_metrics.is_empty() && !self.show_fps {
            return false;
        }

        let mut fps_changed = false;
        if self.show_fps {
            self.fps_visibility
                .update(snapshot.frames_per_second.unwrap_or(f64::NAN), now_ms);
            let next_fps_shown = self
                .fps_visibility
                .is_visible_at(now_ms)
                .then_some(self.fps_visibility.current_fps());
            fps_changed = next_fps_shown != self.last_painted_fps;
        }

        let has_graphs = self.graphs.active_series_count() > 0;
        let mut hw_changed = false;
        if !self.selected_metrics.is_empty() {
            let prev_hw = (!has_graphs && self.has_painted).then_some(self.hardware);
            self.hardware.apply_snapshot(snapshot);
            self.graphs.record(snapshot);
            hw_changed = prev_hw.is_some_and(|prev| {
                self.hardware
                    .differs_in_selection(&prev, self.selected_metrics)
            });
        }

        !self.has_painted || has_graphs || fps_changed || hw_changed
    }

    /// Samples frame telemetry for the shared 1 s telemetry producer (no independent flush timer).
    pub fn sample_frame_telemetry(&self) -> FrameTelemetry {
        if !self.is_showing() || !self.show_fps {
            return FrameTelemetry::default();
        }
        let Some(ref fps) = self.fps_monitor else {
            return FrameTelemetry::default();
        };
        let pid = fps.target_pid();
        if pid == 0 {
            return FrameTelemetry::default();
        }
        enqueue_etw_flush(Arc::clone(fps));
        let process_id = Some(pid);
        if let Some(metrics) = fps.sample_metrics() {
            let valid_fps = (metrics.fps.is_finite() && metrics.fps >= 0.0).then_some(metrics.fps);
            let valid_ft = (metrics.frame_time_ms.is_finite() && metrics.frame_time_ms >= 0.0)
                .then_some(metrics.frame_time_ms);
            let valid_avg = (metrics.avg_frame_time_ms.is_finite()
                && metrics.avg_frame_time_ms > 0.0)
                .then_some(metrics.avg_frame_time_ms);
            FrameTelemetry {
                frames_per_second: valid_fps,
                frame_time_ms: valid_ft,
                avg_frame_time_ms: valid_avg,
                one_percent_low_fps: metrics
                    .one_percent_low_fps
                    .filter(|v| v.is_finite() && *v > 0.0),
                point_one_percent_low_fps: metrics
                    .point_one_percent_low_fps
                    .filter(|v| v.is_finite() && *v > 0.0),
                process_id,
            }
        } else {
            FrameTelemetry {
                process_id,
                ..Default::default()
            }
        }
    }

    /// Processes a foreground PID change (e.g. from WinEvent hook or fallback poll).
    pub fn handle_foreground_pid(
        &mut self,
        fg_pid: u32,
        resolve_name: impl FnMut(u32) -> Option<String>,
    ) -> ForegroundTransition {
        if !self.active {
            return ForegroundTransition {
                screenshot_hidden: false,
                target_pid_update: None,
                reset_fps_display: false,
                demand_changed: false,
            };
        }
        let current_target = self
            .fps_monitor
            .as_deref()
            .map(EtwFpsMonitor::target_pid)
            .or_else(|| {
                (self.window.is_some()
                    && self.show_fps
                    && !self.hidden
                    && self.etw_start_failed_code.is_none())
                .then_some(0)
            });
        let transition = self
            .foreground
            .evaluate(fg_pid, current_target, resolve_name);

        if transition.screenshot_hidden {
            if let Some(ref win) = self.window {
                win.hide();
            }
            if let Some(fps) = self.fps_monitor.take() {
                fps.request_stop();
                enqueue_etw_stop(fps);
            }
            self.fps_visibility.reset();
            self.sync_demand_state();
            return transition;
        }

        if transition.reset_fps_display {
            self.fps_visibility.reset();
        }
        if !self.hidden
            && let Some(ref mut win) = self.window
        {
            let _ = win.show();
        }
        if self.window.is_some() {
            self.ensure_fps_monitor(true);
        }
        if let Some(target_pid) = transition.target_pid_update
            && let Some(ref fps) = self.fps_monitor
        {
            fps.set_target_pid(target_pid);
        }
        self.sync_demand_state();
        transition
    }

    /// Keep the HUD topmost and check foreground changes only if WinEvent hooks are unavailable.
    pub fn tick(&mut self) {
        if !self.active {
            return;
        }
        if self
            .foreground_events
            .as_ref()
            .is_none_or(|e| !e.is_available())
        {
            let (_, fg_pid) = foreground_window_and_pid();
            let _ = self.handle_foreground_pid(fg_pid, process_name_for_pid);
        }
        if self.hidden || self.foreground.screenshot_hidden() {
            return;
        }

        if let Some(ref win) = self.window {
            win.ensure_topmost();
        }
    }

    /// Handles a window message routed from `OsdWindow`.
    pub fn handle_window_message(&mut self, msg: OverlayWindowMessage) {
        match msg {
            OverlayWindowMessage::Repaint => {
                if self.active && self.is_showing() {
                    self.paint_now();
                }
            }
            OverlayWindowMessage::Tick => {
                if self.active {
                    self.tick();
                }
            }
            OverlayWindowMessage::DisplaySettingsChanged => {
                if self.active {
                    let center = PointI::new(
                        self.location.x + self.size.width / 2,
                        self.location.y + self.size.height / 2,
                    );
                    let next_dpi = monitor_dpi_scale_at(center);
                    let dpi_changed = (next_dpi - self.dpi_scale).abs() > 0.01;
                    if dpi_changed {
                        self.dpi_scale = next_dpi;
                        self.width_cache.clear();
                        self.size = self.calculate_size(self.scale_percent);
                    }
                    let bounds = monitor_bounds_at(center);
                    self.location = PointI::new(
                        clamp_to_display(
                            self.location.x,
                            bounds.left(),
                            bounds.right(),
                            self.size.width,
                        ),
                        clamp_to_display(
                            self.location.y,
                            bounds.top(),
                            bounds.bottom(),
                            self.size.height,
                        ),
                    );
                    if let Some(ref mut win) = self.window {
                        win.set_bounds_core(
                            self.location.x,
                            self.location.y,
                            self.size.width,
                            self.size.height,
                        );
                    }
                    if dpi_changed && self.has_renderer() && self.is_showing() {
                        self.paint_now();
                    }
                }
            }
            OverlayWindowMessage::ForegroundChanged => {
                if self.active {
                    let (_, fg_pid) = foreground_window_and_pid();
                    let _ = self.handle_foreground_pid(fg_pid, process_name_for_pid);
                }
            }
            OverlayWindowMessage::NcDestroy => {
                // This is an external teardown. Keep the executing handler alive
                // until dispatch unwinds and never recreate a window during teardown.
                let mut window = self.window.take();
                if let Some(win) = &mut window {
                    win.reset_handle();
                }
                self.stop();
                self.window = window;
            }
        }
    }

    fn location_for_size(&self, bounds: RectI, size: SizeI) -> PointI {
        let base = if let Some((anchor, x, y)) = self.saved_corner {
            crate::layout::place_anchored_position(bounds, size, anchor, x, y)
        } else if let Some((h, v, margin)) = &self.alignment {
            place_aligned_position(bounds, size, h, v, *margin)
        } else {
            return reposition_for_resize(bounds, self.location, self.size, size);
        };
        let x = base.x.saturating_add(self.position_offset.x);
        let y = base.y.saturating_add(self.position_offset.y);
        PointI::new(
            clamp_to_display(x, bounds.left(), bounds.right(), size.width),
            clamp_to_display(y, bounds.top(), bounds.bottom(), size.height),
        )
    }

    /// Apply the configured scale while retaining the selected alignment or saved corner.
    pub fn apply_scale(
        &mut self,
        next_percent: i32,
        screen_bounds: RectI,
    ) -> OverlayPositionUpdate {
        let next = snap_scale_percent(next_percent);
        let new_size = self.calculate_size(next);
        if next != self.scale_percent || new_size != self.size {
            let new_loc = self.location_for_size(screen_bounds, new_size);
            self.scale_percent = next;
            self.location = new_loc;
            self.size = new_size;
            if let Some(ref mut win) = self.window {
                win.set_bounds(new_loc.x, new_loc.y, new_size.width, new_size.height);
            }
            if self.has_renderer() {
                self.paint_now();
            }
        }
        let rect = RectI::new(
            self.location.x,
            self.location.y,
            self.size.width,
            self.size.height,
        );
        let (anchor, offset_x, offset_y) = compute_anchor_from_position(screen_bounds, rect);
        OverlayPositionUpdate {
            anchor,
            offset_x,
            offset_y,
            horizontal: None,
            vertical: None,
            scale_percent: Some(self.scale_percent as u32),
        }
    }

    /// Computes layout, resizes the layered window anchored to its quadrant,
    /// renders into the independent Direct2D DIB surface, and presents with `ULW_ALPHA`.
    pub fn paint_now(&mut self) -> bool {
        if let Some(ref win) = self.window
            && win.has_handle()
        {
            let actual_dpi = window_dpi_scale(win.hwnd());
            if (actual_dpi - self.dpi_scale).abs() > 0.01 {
                self.dpi_scale = actual_dpi;
                self.width_cache.clear();
            }
        }
        if let Some(ref cfg) = self.studio_config {
            if self.studio_renderer.is_none() {
                return false;
            }
            let scale = studio_dip_scale(self.scale_percent, self.dpi_scale);
            let new_size = studio_pixel_size(&cfg.preset, scale);
            if new_size != self.size {
                let bounds = monitor_bounds_at(PointI::new(
                    self.location.x + self.size.width / 2,
                    self.location.y + self.size.height / 2,
                ));
                self.location = self.location_for_size(bounds, new_size);
                self.size = new_size;
                if let Some(ref mut win) = self.window {
                    win.set_bounds_core(
                        self.location.x,
                        self.location.y,
                        self.size.width,
                        self.size.height,
                    );
                }
            }
            let opts = StudioRenderOptions {
                theme_id: cfg.theme_id,
                scale,
                background_opacity_percent: cfg.background_opacity_percent,
                text_opacity_percent: cfg.text_opacity_percent,
                corner_radius_override_dip: cfg.corner_radius_override_dip,
                transparent_background: cfg.transparent_background,
                temp_unit: self.temp_unit,
            };
            let ok = if let Some(ref mut studio_renderer) = self.studio_renderer
                && let Some(surface) = studio_renderer.render_frame(
                    &cfg.preset,
                    &self.studio_telemetry,
                    &self.studio_history,
                    opts,
                ) {
                if let Some(ref win) = self.window
                    && win.has_handle()
                {
                    surface.present_to_layered_window(
                        win.hwnd(),
                        self.location.x,
                        self.location.y,
                        win.alpha(),
                    )
                } else {
                    true
                }
            } else {
                false
            };
            if ok {
                self.has_painted = true;
                self.last_painted_studio_telemetry = self.studio_telemetry;
            }
            return ok;
        }

        if self.renderer.is_none() {
            return false;
        }
        let sc = effective_scale(self.scale_percent, self.dpi_scale);
        let mut layout = self.pending_layout.take().unwrap_or_default();
        self.compute_layout_into(sc, self.now_ms(), &mut layout);
        let new_size = layout.size();
        if new_size != self.size {
            let bounds = monitor_bounds_at(PointI::new(
                self.location.x + self.size.width / 2,
                self.location.y + self.size.height / 2,
            ));
            self.location = self.location_for_size(bounds, new_size);
            self.size = new_size;
            if let Some(ref mut win) = self.window {
                win.set_bounds_core(
                    self.location.x,
                    self.location.y,
                    self.size.width,
                    self.size.height,
                );
            }
        }
        let fps_value = self.fps_visibility.current_fps();
        let painted_fps = layout.show_fps.then_some(fps_value);
        let ok = if let Some(ref mut renderer) = self.renderer
            && let Some(surface) = renderer.render_frame(
                &layout,
                &self.appearance,
                fps_value,
                &self.column_cpu,
                &self.column_gpu,
                &self.graphs,
            ) {
            if let Some(ref win) = self.window
                && win.has_handle()
            {
                surface.present_to_layered_window(
                    win.hwnd(),
                    self.location.x,
                    self.location.y,
                    win.alpha(),
                )
            } else {
                true
            }
        } else {
            false
        };
        // Retain the layout buffer so steady-state frames reuse its Vec/String capacities.
        self.pending_layout = Some(layout);
        if ok {
            self.has_painted = true;
            self.last_painted_hw = self.hardware;
            self.last_painted_fps = painted_fps;
        }
        ok
    }

    fn ensure_fps_monitor(&mut self, spawn_native: bool) -> bool {
        if !self.show_fps || !self.is_showing() {
            if let Some(fps) = self.fps_monitor.take() {
                fps.request_stop();
                enqueue_etw_stop(fps);
            }
            self.etw_error_slot.store(0, Ordering::Release);
            self.etw_start_failed_code = None;
            self.fps_visibility.reset();
            return false;
        }
        if self.fps_monitor.is_none()
            && self.active
            && spawn_native
            && self.etw_start_failed_code.is_none()
        {
            self.fps_visibility.reset();
            self.etw_error_slot.store(0, Ordering::Release);
            let fps = Arc::new(EtwFpsMonitor::new());
            enqueue_etw_start(Arc::clone(&fps), Arc::clone(&self.etw_error_slot));
            self.fps_monitor = Some(fps);
            return true;
        }
        false
    }

    fn start_foreground_events(&mut self) {
        self.stop_foreground_events();
        if let Some(ref win) = self.window
            && win.has_handle()
        {
            let hwnd_val = win.hwnd().0 as isize;
            let events = ForegroundWindowEvents::start(move |_| {
                let target = preysense_platform::windows::Win32::Foundation::HWND(
                    hwnd_val as *mut std::ffi::c_void,
                );
                // SAFETY: Posts a lightweight wakeup notification to the overlay window.
                unsafe {
                    let _ =
                        preysense_platform::windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                            Some(target),
                            WM_OVERLAY_FOREGROUND_CHANGED,
                            preysense_platform::windows::Win32::Foundation::WPARAM(0),
                            preysense_platform::windows::Win32::Foundation::LPARAM(0),
                        );
                }
            });
            let _ = events.current_window();
            self.foreground_events = Some(events);
        }
    }

    fn stop_foreground_events(&mut self) {
        self.foreground_events = None;
    }

    fn sync_demand_state(&mut self) {
        let showing = self.is_showing();
        if self.studio_config.is_some() {
            let etw_fps_active = showing && self.studio_demand.etw_fps;
            let non_fps_hw = OverlayTelemetrySelection(
                self.studio_demand.telemetry_selection.0 & !OverlayTelemetrySelection::FRAME_RATE.0,
            );
            let telemetry_demand = if !showing {
                TelemetryDemand::NONE
            } else if !non_fps_hw.is_empty() {
                TelemetryDemand::OVERLAY
            } else if self.studio_demand.battery {
                // Battery-only layouts (e.g. 08-portable-power) demand battery telemetry
                // without setting OVERLAY so an idle dGPU is never woken.
                TelemetryDemand::BATTERY_WINDOW
            } else {
                TelemetryDemand::NONE
            };
            self.last_demand = OverlayDemandState {
                etw_fps_active,
                telemetry_demand,
                selected_metrics: if showing {
                    non_fps_hw
                } else {
                    OverlayTelemetrySelection::NONE
                },
            };
            return;
        }

        let etw_fps_active = showing && self.show_fps;
        let wants_sensors = showing && !self.selected_metrics.is_empty();
        self.last_demand = OverlayDemandState {
            etw_fps_active,
            telemetry_demand: if wants_sensors {
                TelemetryDemand::OVERLAY
            } else {
                TelemetryDemand::NONE
            },
            selected_metrics: if wants_sensors {
                self.selected_metrics
            } else {
                OverlayTelemetrySelection::NONE
            },
        };
    }

    /// Posts a queued tick or display-settings notification to the native window if active.
    pub fn queue_tick(&self) -> bool {
        self.window
            .as_ref()
            .is_some_and(|w| w.post_message(WM_OVERLAY_TICK))
    }

    pub fn queue_display_settings_changed(&self) -> bool {
        self.window
            .as_ref()
            .is_some_and(|w| w.post_message(WM_OVERLAY_DISPLAY_CHANGED))
    }

    #[cfg(test)]
    pub(crate) fn set_fps_visible_for_test(&mut self, fps: i32) {
        self.fps_visibility.set_visible_for_test(fps, 0);
    }

    #[cfg(test)]
    pub(crate) fn set_hidden_for_test(&mut self, hidden: bool) {
        self.hidden = hidden;
        self.sync_demand_state();
    }

    #[cfg(test)]
    pub(crate) fn attach_idle_fps_monitor_for_test(&mut self) {
        self.fps_monitor = Some(Arc::new(EtwFpsMonitor::new()));
    }

    #[cfg(test)]
    pub(crate) fn apply_snapshot_needs_repaint_for_test(
        &mut self,
        snapshot: &OverlayTelemetrySnapshot,
        now_ms: u64,
    ) -> bool {
        self.apply_telemetry_snapshot_at(snapshot, now_ms)
    }

    #[cfg(test)]
    pub(crate) fn mark_painted_for_test(&mut self, fps_shown: Option<i32>) {
        self.has_painted = true;
        self.last_painted_hw = self.hardware;
        self.last_painted_fps = fps_shown;
    }
}

impl Drop for HardwareOverlay {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Lazy lifecycle manager mirroring `PreySense.Overlay/HardwareOverlayManager.cs`.
///
/// Updating preferences or position while the overlay is stopped never allocates
/// a `HardwareOverlay`, Win32 window, Direct2D device, or ETW session.
pub struct HardwareOverlayManager {
    overlay: RefCell<Option<Rc<RefCell<HardwareOverlay>>>>,
    store: Option<Arc<ConfigurationStore>>,
}

impl std::fmt::Debug for HardwareOverlayManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HardwareOverlayManager")
            .field("allocated", &self.is_allocated())
            .field("is_active", &self.is_active())
            .field("is_showing", &self.is_showing())
            .finish()
    }
}

impl Default for HardwareOverlayManager {
    fn default() -> Self {
        Self::new()
    }
}

impl HardwareOverlayManager {
    pub const fn new() -> Self {
        Self {
            overlay: RefCell::new(None),
            store: None,
        }
    }

    pub fn with_store(store: Arc<ConfigurationStore>) -> Self {
        Self {
            overlay: RefCell::new(None),
            store: Some(store),
        }
    }

    fn current(&self) -> Option<Rc<RefCell<HardwareOverlay>>> {
        self.overlay.borrow().clone()
    }

    pub fn is_allocated(&self) -> bool {
        self.overlay.borrow().is_some()
    }

    pub fn is_active(&self) -> bool {
        self.current().is_some_and(|overlay| overlay.borrow().is_active())
    }

    pub fn is_showing(&self) -> bool {
        self.current().is_some_and(|overlay| overlay.borrow().is_showing())
    }

    /// FPS uses the independent ETW monitor and contributes no hardware demand.
    pub fn telemetry_demand(&self) -> TelemetryDemand {
        self.current().map_or(TelemetryDemand::NONE, |overlay| overlay.borrow().telemetry_demand())
    }

    pub fn demand_state(&self) -> OverlayDemandState {
        self.current().map_or(OverlayDemandState::INACTIVE, |overlay| overlay.borrow().demand_state())
    }

    pub fn sample_frame_telemetry(&self) -> FrameTelemetry {
        self.current()
            .map_or_else(FrameTelemetry::default, |overlay| {
                overlay.borrow().sample_frame_telemetry()
            })
    }

    pub fn toggle(&self) -> Option<OverlayDemandState> {
        let store = self.store.as_ref()?;
        if AppConfig::is_overlay_enabled(store) {
            self.stop();
            Some(OverlayDemandState::INACTIVE)
        } else {
            Some(self.start())
        }
    }

    pub fn start(&self) -> OverlayDemandState {
        if let Some(ref store) = self.store {
            let _ = AppConfig::set_in_store(store, "overlay", 1);
        }
        self.sync_running_state()
    }

    pub fn stop(&self) {
        if let Some(ref store) = self.store {
            let _ = AppConfig::set_in_store(store, "overlay", 0);
        }
        self.shutdown();
    }

    pub fn sync_running_state(&self) -> OverlayDemandState {
        self.sync_running_state_with(
            HardwareOverlay::start,
            HardwareOverlay::current_monitor_bounds,
        )
    }

    fn sync_running_state_with(
        &self,
        start_overlay: impl FnOnce(
            &Rc<RefCell<HardwareOverlay>>,
            &OverlayPreferences,
            ApplicationTheme,
            Option<&ApplicationPalette>,
        ) -> OverlayDemandState,
        monitor_bounds: impl FnOnce(&HardwareOverlay) -> RectI,
    ) -> OverlayDemandState {
        let Some(ref store) = self.store else {
            return OverlayDemandState::INACTIVE;
        };
        let active_cfg = store.read(|cfg| {
            cfg.overlay.enabled.then(|| {
                (
                    cfg.overlay.clone(),
                    cfg.general.theme,
                    cfg.general.custom_theme.clone(),
                    cfg.general.temperature_unit,
                )
            })
        });
        let Some((prefs, theme, custom, temp_unit)) = active_cfg else {
            self.shutdown();
            return OverlayDemandState::INACTIVE;
        };
        let owner = self
            .overlay
            .borrow_mut()
            .get_or_insert_with(|| Rc::new(RefCell::new(HardwareOverlay::new())))
            .clone();
        if !owner.borrow().is_active() {
            owner.borrow_mut().set_temperature_unit(temp_unit);
            return start_overlay(&owner, &prefs, theme, custom.as_ref());
        }
        let mut overlay = owner.borrow_mut();
        overlay.set_temperature_unit(temp_unit);
        let bounds = monitor_bounds(&overlay);
        overlay.apply_preset_config(&prefs, theme, custom.as_ref(), bounds);
        overlay.demand_state()
    }

    /// Refresh a running HUD only. A stopped HUD remains unallocated.
    pub fn refresh_full_config(&self) {
        if self.is_active() {
            self.sync_running_state();
        }
    }

    /// The application also sends slot, visibility and preset edits through
    /// this entry point, so they must get the same refresh as a design switch.
    pub fn refresh_appearance(&self) {
        self.refresh_full_config();
    }

    /// Forwards live telemetry snapshots only when the HUD is active and showing.
    pub fn on_telemetry_snapshot(&self, snapshot: &OverlayTelemetrySnapshot) {
        if let Some(owner) = self.current().filter(|owner| owner.borrow().is_active()) {
            owner.borrow_mut().on_telemetry_snapshot(snapshot);
        }
    }

    pub fn tick(&self) {
        if let Some(owner) = self.current().filter(|owner| owner.borrow().is_active()) {
            owner.borrow_mut().tick();
        }
    }

    pub fn take_last_etw_error(&self) -> Option<u32> {
        self.current()
            .and_then(|owner| owner.borrow_mut().take_last_etw_error())
    }

    /// Move the existing window without rebuilding the renderer or restarting telemetry.
    pub fn set_position_offset(&self, x: i32, y: i32) {
        if let Some(owner) = self.current().filter(|owner| owner.borrow().is_active()) {
            let mut hud = owner.borrow_mut();
            hud.position_offset = PointI::new(x, y);
            let bounds = hud.current_monitor_bounds();
            hud.update_location(bounds);
        }
    }

    /// Repositions the overlay. When stopped, writes preferences without
    /// allocating a `HardwareOverlay` or any native graphics/ETW resources.
    pub fn reposition(&self, horizontal: &str, vertical: &str, persist: bool) {
        if let Some(owner) = self.current().filter(|owner| owner.borrow().is_active()) {
            let mut hud = owner.borrow_mut();
            let bounds = hud.current_monitor_bounds();
            let update = hud.set_configured_position(horizontal, vertical, bounds, persist);
            if let (Some(u), Some(store)) = (update, &self.store) {
                let _ = store.update(|doc| u.apply_to(&mut doc.overlay));
            }
            return;
        }
        if persist && let Some(ref store) = self.store {
            let h = horizontal.to_owned();
            let v = vertical.to_owned();
            let _ = store.update(|doc| {
                doc.overlay.position_horizontal = h;
                doc.overlay.position_vertical = v;
            });
        }
    }

    pub fn shutdown(&self) {
        let owner = self.overlay.take();
        if let Some(owner) = owner {
            owner.borrow_mut().stop();
        }
    }
}

impl Drop for HardwareOverlayManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

enum EtwLifecycleOp {
    Start {
        monitor: Arc<EtwFpsMonitor>,
        error_slot: Arc<AtomicU32>,
    },
    Flush(Arc<EtwFpsMonitor>),
    Stop(Arc<EtwFpsMonitor>),
}

#[derive(Default)]
struct EtwQueueState {
    ops: VecDeque<EtwLifecycleOp>,
    worker_running: bool,
    parked: bool,
}

#[derive(Default)]
struct EtwLifecycleQueue {
    state: Mutex<EtwQueueState>,
    idle: Condvar,
    work: Condvar,
}

impl EtwLifecycleQueue {
    fn enqueue(self: &Arc<Self>, op: EtwLifecycleOp) {
        let spawn = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.ops.push_back(op);
            if st.worker_running {
                self.work.notify_one();
                false
            } else {
                st.worker_running = true;
                true
            }
        };
        if spawn {
            let queue = Arc::clone(self);
            let spawned = std::thread::Builder::new()
                .name("preysense-etw-ctrl".to_owned())
                .spawn(move || queue.drain_loop(true));
            if spawned.is_err() {
                // Fall back inline only if spawning a thread fails so state stays consistent.
                self.drain_loop(false);
            }
        }
    }

    fn drain_loop(&self, background: bool) {
        let mut reuse = false;
        loop {
            let op = {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                // Keep one worker across 1 s FPS samples. Stop wakes it immediately,
                // and a gap in sampling releases it without a periodic timer.
                if background && reuse && st.ops.is_empty() {
                    st.parked = true;
                    self.idle.notify_all();
                    (st, _) = self
                        .work
                        .wait_timeout_while(st, std::time::Duration::from_secs(3), |s| s.ops.is_empty())
                        .unwrap_or_else(|e| e.into_inner());
                    st.parked = false;
                }
                match st.ops.pop_front() {
                    Some(op) => op,
                    None => {
                        st.worker_running = false;
                        self.idle.notify_all();
                        return;
                    }
                }
            };
            reuse = matches!(op, EtwLifecycleOp::Flush(_));
            match op {
                EtwLifecycleOp::Start {
                    monitor,
                    error_slot,
                } => {
                    if monitor.is_stopped() || monitor.is_cancel_requested() {
                        continue;
                    }
                    if let Err(code) = monitor.start(0, None::<fn()>)
                        && !monitor.is_stopped()
                        && !monitor.is_cancel_requested()
                    {
                        error_slot.store(code, Ordering::Release);
                    }
                }
                EtwLifecycleOp::Flush(monitor) => monitor.finish_claimed_flush(),
                EtwLifecycleOp::Stop(monitor) => {
                    monitor.stop();
                }
            }
        }
    }

    fn wait_idle(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while (st.worker_running && !st.parked) || !st.ops.is_empty() {
            st = self.idle.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }
}

fn etw_lifecycle_queue() -> &'static Arc<EtwLifecycleQueue> {
    static QUEUE: OnceLock<Arc<EtwLifecycleQueue>> = OnceLock::new();
    QUEUE.get_or_init(Arc::default)
}

fn enqueue_etw_start(monitor: Arc<EtwFpsMonitor>, error_slot: Arc<AtomicU32>) {
    etw_lifecycle_queue().enqueue(EtwLifecycleOp::Start {
        monitor,
        error_slot,
    });
}

fn enqueue_etw_flush(monitor: Arc<EtwFpsMonitor>) {
    if monitor.try_claim_flush() {
        etw_lifecycle_queue().enqueue(EtwLifecycleOp::Flush(monitor));
    }
}

fn enqueue_etw_stop(monitor: Arc<EtwFpsMonitor>) {
    etw_lifecycle_queue().enqueue(EtwLifecycleOp::Stop(monitor));
}

/// Blocks until all queued background ETW start/stop operations have completed.
/// Intended for application shutdown so no orphaned ETW session remains active.
pub fn wait_for_pending_etw_ops() {
    etw_lifecycle_queue().wait_idle();
}

fn place_aligned_position(
    screen_bounds: RectI,
    size: SizeI,
    horizontal: &str,
    vertical: &str,
    margin: i32,
) -> PointI {
    let h = horizontal.trim();
    let v = vertical.trim();
    let x = if h.eq_ignore_ascii_case("Center") {
        screen_bounds.left() + (screen_bounds.width - size.width) / 2
    } else if h.eq_ignore_ascii_case("Right") {
        screen_bounds.right() - size.width - margin
    } else {
        screen_bounds.left() + margin
    };
    let y = if v.eq_ignore_ascii_case("Center") {
        screen_bounds.top() + (screen_bounds.height - size.height) / 2
    } else if v.eq_ignore_ascii_case("Bottom") {
        screen_bounds.bottom() - size.height - margin
    } else {
        screen_bounds.top() + margin
    };
    PointI::new(
        clamp_to_display(x, screen_bounds.left(), screen_bounds.right(), size.width),
        clamp_to_display(y, screen_bounds.top(), screen_bounds.bottom(), size.height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_config::schema::OverlaySlot;
    use preysense_contracts::OverlayTheme;

    #[test]
    fn position_offsets_survive_zoom_and_clamp_without_accumulating() {
        let bounds = RectI::new(-2560, 0, 2560, 1440);
        for preset in [None, Some("studio:pill")] {
            let mut hud = HardwareOverlay::new();
            let mut prefs = OverlayPreferences {
                enabled: true,
                active_preset: preset.map(str::to_owned),
                position_horizontal: "Center".into(),
                position_vertical: "Center".into(),
                position_offset_x: -36,
                position_offset_y: 17,
                ..Default::default()
            };
            hud.start_headless(&prefs, ApplicationTheme::Dark, None, bounds);
            for scale in [100, 150, 75, 100] {
                hud.apply_scale(scale, bounds);
                let base = crate::layout::place_configured_position(bounds, hud.size(), "Center", "Center");
                assert_eq!(hud.location(), PointI::new(base.x - 36, base.y + 17));
            }
            prefs.position_offset_x = i32::MIN;
            prefs.position_offset_y = i32::MAX;
            hud.restore_position(&prefs, bounds);
            assert_eq!(hud.location().x, bounds.left() + crate::layout::DISPLAY_CLAMP_MARGIN);
            assert_eq!(hud.location().y, bounds.bottom() - hud.size().height - crate::layout::DISPLAY_CLAMP_MARGIN);
        }
    }

    #[test]
    fn zoom_preserves_studio_margin_center_alignment_and_manual_offsets() {
        let bounds = RectI::new(-2560, 0, 2560, 1440);
        let mut hud = HardwareOverlay::new();
        hud.set_dpi_scale(1.5);
        let mut prefs = OverlayPreferences {
            enabled: true,
            active_preset: Some("studio:01-fps-lite".into()),
            position_horizontal: "Right".into(),
            position_vertical: "Bottom".into(),
            ..Default::default()
        };
        hud.start_headless(&prefs, ApplicationTheme::Dark, None, bounds);
        let margin = (hud.active_studio_preset().unwrap().margin_dip * 1.5).round() as i32;
        for scale in [50, 200, 100] {
            prefs.scale_percent = scale;
            hud.apply_preset_config(&prefs, ApplicationTheme::Dark, None, bounds);
            assert_eq!(bounds.right() - hud.location.x - hud.size.width, margin);
            assert_eq!(bounds.bottom() - hud.location.y - hud.size.height, margin);
        }
        hud.set_configured_position("Center", "Center", bounds, true).unwrap().apply_to(&mut prefs);
        let saved = (prefs.anchor, prefs.offset_x, prefs.offset_y);
        hud.apply_scale(150, bounds).apply_to(&mut prefs);
        assert_eq!((prefs.anchor, prefs.offset_x, prefs.offset_y), saved);
        assert_eq!(hud.location(), crate::layout::place_configured_position(bounds, hud.size(), "Center", "Center"));
        prefs.position_horizontal.clear();
        prefs.position_vertical.clear();
        (prefs.anchor, prefs.offset_x, prefs.offset_y) = (0, 81, 115);
        hud.restore_position(&prefs, bounds);
        prefs.scale_percent = 75;
        hud.apply_preset_config(&prefs, ApplicationTheme::Dark, None, bounds);
        assert_eq!(hud.location(), PointI::new(bounds.left() + 81, 115));
        hud.apply_scale(125, bounds);
        assert_eq!(hud.location(), PointI::new(bounds.left() + 81, 115));
    }

    #[test]
    fn full_refresh_replaces_layout_graphs_anchor_and_demand() {
        use crate::presets::OverlayDesignPreset;
        let bounds = RectI::new(0, 0, 1920, 1080);
        let mut prefs = OverlayPreferences { enabled: true, ..Default::default() };
        let manager = HardwareOverlayManager::new();
        manager.refresh_full_config();
        assert!(!manager.is_allocated());
        assert_eq!(manager.telemetry_demand(), TelemetryDemand::NONE);
        let owner = Rc::new(RefCell::new(HardwareOverlay::new()));
        owner.borrow_mut().start_headless(&prefs, ApplicationTheme::Dark, None, bounds);
        manager.overlay.replace(Some(Rc::clone(&owner)));
        assert_eq!(manager.telemetry_demand(), TelemetryDemand::OVERLAY);

        OverlayDesignPreset::PresentMonCard.apply_to(&mut prefs);
        prefs.active_preset = Some(OverlayDesignPreset::PresentMonCard.spec().id.into());
        prefs.position_horizontal = "Right".into();
        prefs.position_vertical = "Bottom".into();
        prefs.scale_percent = 120;
        prefs.show_fps = false;
        prefs.show_gpu_metrics = false;
        {
            let mut hud = owner.borrow_mut();
            hud.apply_preset_config(&prefs, ApplicationTheme::Dark, None, bounds);
            assert_eq!(hud.orientation, OverlayOrientation::Vertical);
            assert_eq!(hud.scale_percent(), 120);
            assert_eq!(hud.graph_store().active_series_count(), 2);
            assert!(hud.selected_metrics().contains(OverlayTelemetrySelection::CPU_THROTTLE_REASONS));
            assert!(!hud.selected_metrics().contains(OverlayTelemetrySelection::GPU_USAGE));
            assert!(!hud.demand_state().etw_fps_active);
            assert_eq!(hud.location(), crate::layout::place_configured_position(bounds, hud.size(), "Right", "Bottom"));
        }
        OverlayDesignPreset::DynamicIsland.apply_to(&mut prefs);
        prefs.active_preset = Some(OverlayDesignPreset::DynamicIsland.spec().id.into());
        prefs.show_cpu_metrics = false;
        prefs.show_gpu_metrics = false;
        {
            let mut hud = owner.borrow_mut();
            hud.apply_preset_config(&prefs, ApplicationTheme::Dark, None, bounds);
            assert_eq!(hud.orientation, OverlayOrientation::Horizontal);
            assert_eq!(hud.graph_store().active_series_count(), 0);
            assert!(hud.demand_state().etw_fps_active);
            assert!(hud.selected_metrics().is_empty());
            assert_eq!(hud.location(), crate::layout::place_configured_position(bounds, hud.size(), "Center", "Top"));
        }
        assert_eq!(manager.telemetry_demand(), TelemetryDemand::NONE);
        assert!(!manager.telemetry_demand().needs_gpu());
        let mut hud = owner.borrow_mut();
        hud.set_hidden_for_test(true);
        hud.apply_preset_config(&prefs, ApplicationTheme::Dark, None, bounds);
        assert!(!hud.is_showing());
        assert_eq!(hud.demand_state(), OverlayDemandState::INACTIVE);
    }

    #[test]
    fn window_dispatch_is_weak_reentrancy_safe_and_stops_on_destruction() {
        let owner = Rc::new(RefCell::new(HardwareOverlay::new()));
        owner.borrow_mut().start_headless(&OverlayPreferences::default(), ApplicationTheme::Dark, None, RectI::new(0, 0, 1920, 1080));
        let mut dispatch = HardwareOverlay::message_handler(&owner);
        {
            let _busy = owner.borrow_mut();
            assert!(dispatch(OverlayWindowMessage::Repaint).is_none());
        }
        assert!(dispatch(OverlayWindowMessage::Repaint).is_some());
        assert!(dispatch(OverlayWindowMessage::NcDestroy).is_none());
        assert!(!owner.borrow().is_active());
        assert_eq!(owner.borrow().telemetry_demand(), TelemetryDemand::NONE);
        drop(owner);
        assert!(dispatch(OverlayWindowMessage::Repaint).is_none());
    }

    #[test]
    fn demand_driven_lifecycle_starts_and_stops_cleanly() {
        let mut overlay = HardwareOverlay::new();
        assert!(!overlay.is_active());
        assert!(!overlay.is_showing());
        assert!(!overlay.has_native_window());
        assert!(!overlay.has_renderer());
        assert!(!overlay.has_fps_monitor());
        assert!(!overlay.has_foreground_hook());
        assert_eq!(overlay.demand_state(), OverlayDemandState::INACTIVE);

        let prefs = OverlayPreferences {
            enabled: true,
            show_fps: true,
            show_cpu_metrics: true,
            show_gpu_metrics: true,
            slots: vec![OverlaySlot {
                row: Some(0),
                column: Some(0),
                cpu_metric: "Temperature".to_owned(),
                gpu_metric: "Temperature".to_owned(),
                show_graph: true,
            }],
            ..Default::default()
        };
        let bounds = RectI::new(0, 0, 1920, 1080);
        overlay.start_headless(&prefs, ApplicationTheme::Graphite, None, bounds);
        assert!(overlay.is_active());
        assert!(overlay.is_showing());
        assert!(overlay.demand_state().etw_fps_active);
        assert!(
            overlay
                .demand_state()
                .telemetry_demand
                .contains(TelemetryDemand::OVERLAY)
        );
        assert!(!overlay.has_native_window());
        assert!(!overlay.has_renderer());
        assert!(!overlay.has_fps_monitor());

        // Attach an idle monitor to verify screenshot hide stops it immediately.
        overlay.attach_idle_fps_monitor_for_test();
        assert!(overlay.has_fps_monitor());
        let tr = overlay.handle_foreground_pid(4242, |_| Some("SnippingTool".to_owned()));
        assert!(tr.screenshot_hidden);
        assert!(!overlay.is_showing());
        assert!(!overlay.has_fps_monitor());
        assert_eq!(overlay.demand_state(), OverlayDemandState::INACTIVE);

        // Returning to a non-screenshot process restores visibility and demand.
        let tr_back = overlay.handle_foreground_pid(5555, |_| Some("game".to_owned()));
        assert!(!tr_back.screenshot_hidden);
        assert!(overlay.is_showing());
        assert!(overlay.demand_state().etw_fps_active);

        // Hidden overlay drops demand too.
        overlay.set_hidden_for_test(true);
        assert!(!overlay.is_showing());
        assert_eq!(overlay.demand_state(), OverlayDemandState::INACTIVE);
        overlay.set_hidden_for_test(false);
        assert!(overlay.is_showing());

        // Attach an idle monitor to verify stop() tears it down without starting ETW.
        overlay.attach_idle_fps_monitor_for_test();
        assert!(overlay.has_fps_monitor());
        overlay.stop();
        assert!(!overlay.is_active());
        assert!(!overlay.is_showing());
        assert!(!overlay.has_fps_monitor());
        assert!(!overlay.has_native_window());
        assert!(!overlay.has_renderer());
        assert_eq!(overlay.demand_state(), OverlayDemandState::INACTIVE);
        wait_for_pending_etw_ops();
    }

    #[test]
    fn etw_flush_worker_parks_between_samples_and_exits_on_stop() {
        let queue = Arc::new(EtwLifecycleQueue::default());
        let monitor = Arc::new(EtwFpsMonitor::new());
        for _ in 0..2 {
            assert!(monitor.try_claim_flush());
            assert!(!monitor.try_claim_flush());
            queue.enqueue(EtwLifecycleOp::Flush(Arc::clone(&monitor)));
            queue.wait_idle();
            assert!(queue.state.lock().unwrap().parked);
        }
        monitor.request_stop();
        assert!(!monitor.try_claim_flush());
        queue.enqueue(EtwLifecycleOp::Stop(Arc::clone(&monitor)));
        queue.wait_idle();
        assert!(monitor.is_stopped());
        assert!(!queue.state.lock().unwrap().worker_running);
    }

    #[test]
    fn etw_cancel_before_start_skips_session_and_drains_cleanly() {
        let fps = Arc::new(EtwFpsMonitor::new());
        let err = Arc::new(AtomicU32::new(0));
        fps.request_stop();
        assert!(fps.is_cancel_requested());
        enqueue_etw_start(Arc::clone(&fps), Arc::clone(&err));
        enqueue_etw_stop(Arc::clone(&fps));
        wait_for_pending_etw_ops();
        assert!(fps.is_stopped());
        assert!(!fps.is_running());
        assert_eq!(err.load(Ordering::Acquire), 0);
    }

    #[test]
    fn fps_only_overlay_consumes_fps_without_copying_other_sensors() {
        let mut overlay = HardwareOverlay::new();
        let prefs = OverlayPreferences {
            enabled: true,
            show_fps: true,
            active_preset: Some("custom-fps-only".into()),
            show_cpu_metrics: false,
            show_gpu_metrics: false,
            ..Default::default()
        };
        overlay.start_headless(
            &prefs,
            ApplicationTheme::Dark,
            None,
            RectI::new(0, 0, 1920, 1080),
        );
        assert!(overlay.selected_metrics().is_empty());
        assert!(overlay.demand_state().etw_fps_active);
        assert!(overlay.demand_state().telemetry_demand.is_empty());

        let snap = OverlayTelemetrySnapshot {
            is_valid: true,
            gpu_in_use: true,
            cpu_temp: Some(67.0),
            gpu_temp: Some(72.0),
            frames_per_second: Some(60.0),
            ..Default::default()
        };
        overlay.on_telemetry_snapshot_at(&snap, 100);
        assert_eq!(overlay.hardware_state().cpu_temp, None);
        assert_eq!(overlay.hardware_state().gpu_temp, None);
        assert_eq!(overlay.current_fps(), 60);
    }

    #[test]
    fn preysense_grid_ignores_stale_visibility_and_geometry_overrides() {
        let bounds = RectI::new(0, 0, 1920, 1080);
        let mut hud = HardwareOverlay::new();
        let mut prefs = OverlayPreferences {
            show_fps: false, show_cpu_metrics: false, show_gpu_metrics: false,
            show_labels: false, show_headers: false, entry_gap_pixels: 24,
            corner_radius_pixels: 16, ..Default::default()
        };
        hud.start_headless(&prefs, ApplicationTheme::Dark, None, bounds);
        let horizontal = hud.compute_layout(2.0, 0);
        assert_eq!(horizontal.row_count, 2);
        assert!(horizontal.show_headers);
        assert_eq!(horizontal.entry_gap, 12);
        assert_eq!(hud.appearance.corner_radius_px, 6);
        prefs.active_preset = Some("classic".into());
        prefs.orientation = OverlayOrientation::Vertical;
        prefs.show_headers = true;
        hud.apply_preset_config(&prefs, ApplicationTheme::Dark, None, bounds);
        let vertical = hud.compute_layout(2.0, 0);
        assert_eq!(vertical.value_widths.len(), 2);
        assert!(vertical.show_labels && !vertical.show_headers);
        assert_eq!(vertical.device_header_height, 0);
    }

    #[test]
    fn vertical_fps_panel_sits_on_top_row_and_horizontal_sits_left() {
        let mut overlay = HardwareOverlay::new();
        let bounds = RectI::new(0, 0, 1920, 1080);

        let mut prefs = OverlayPreferences {
            enabled: true,
            show_fps: true,
            orientation: OverlayOrientation::Vertical,
            slots: vec![OverlaySlot {
                row: Some(0),
                column: Some(0),
                cpu_metric: "Temperature".to_owned(),
                gpu_metric: "Temperature".to_owned(),
                show_graph: false,
            }],
            ..Default::default()
        };
        overlay.start_headless(&prefs, ApplicationTheme::Dark, None, bounds);
        overlay.set_fps_visible_for_test(120);
        let v_layout = overlay.compute_layout(2.0, 5000);
        assert!(v_layout.fps_panel_rect.width > 0);
        assert!(v_layout.fps_panel_rect.height > 0);
        assert_eq!(v_layout.fps_panel_rect.x, 0);
        assert_eq!(v_layout.fps_panel_rect.width, v_layout.width);
        assert!(v_layout.fps_panel_rect.bottom() <= v_layout.metrics_origin_y);

        prefs.orientation = OverlayOrientation::Horizontal;
        overlay.refresh_display_flags(&prefs, ApplicationTheme::Dark, None, bounds, false);
        overlay.set_fps_visible_for_test(120);
        let h_layout = overlay.compute_layout(2.0, 5000);
        assert!(h_layout.separate_fps_panel());
        assert!(h_layout.fps_panel_rect.right() < h_layout.text_panel_rect.left());
        assert!(h_layout.fps_panel_rect.height >= h_layout.text_panel_rect.height);
        assert_eq!(prefs.theme, OverlayTheme::MatchApplication);
    }

    #[test]
    fn unchanged_telemetry_snapshot_skips_redundant_repaint_without_graphs() {
        let mut overlay = HardwareOverlay::new();
        let prefs = OverlayPreferences {
            enabled: true,
            show_fps: true,
            active_preset: Some("custom-cpu-only".into()),
            show_cpu_metrics: true,
            show_gpu_metrics: false,
            slots: vec![OverlaySlot {
                row: Some(0),
                column: Some(0),
                cpu_metric: "Temperature".to_owned(),
                gpu_metric: "None".to_owned(),
                show_graph: false,
            }],
            ..Default::default()
        };
        overlay.start_headless(
            &prefs,
            ApplicationTheme::Dark,
            None,
            RectI::new(0, 0, 1920, 1080),
        );
        assert_eq!(overlay.graph_store().active_series_count(), 0);

        let snap = OverlayTelemetrySnapshot {
            is_valid: true,
            cpu_temp: Some(65.0),
            frames_per_second: Some(60.0),
            ..Default::default()
        };
        // First snapshot always paints.
        assert!(overlay.apply_snapshot_needs_repaint_for_test(&snap, 100));
        overlay.mark_painted_for_test(None);

        // Identical readings before 3s FPS delay skip redundant repaint.
        assert!(!overlay.apply_snapshot_needs_repaint_for_test(&snap, 1000));

        // Once the 3s FPS visibility delay elapses, repaint triggers to show FPS.
        assert!(overlay.apply_snapshot_needs_repaint_for_test(&snap, 3200));
        overlay.mark_painted_for_test(Some(60));

        // Identical readings while FPS is visible skip redundant repaint.
        assert!(!overlay.apply_snapshot_needs_repaint_for_test(&snap, 4200));

        // Hardware reading change triggers repaint.
        let warmer = OverlayTelemetrySnapshot {
            cpu_temp: Some(66.0),
            ..snap.clone()
        };
        assert!(overlay.apply_snapshot_needs_repaint_for_test(&warmer, 5200));
        overlay.mark_painted_for_test(Some(60));

        // Unselected sensor changes (e.g., CPU power / GPU temp when only CPU temp is displayed)
        // must skip redundant repaints.
        let unrelated_sensor_change = OverlayTelemetrySnapshot {
            cpu_pkg_power_watts: Some(42.5),
            gpu_in_use: true,
            gpu_temp: Some(74.0),
            ..warmer.clone()
        };
        assert!(!overlay.apply_snapshot_needs_repaint_for_test(&unrelated_sensor_change, 5700));

        // Active graphs always trigger repaint because the rolling window advances.
        let graph_prefs = OverlayPreferences {
            slots: vec![OverlaySlot {
                row: Some(0),
                column: Some(0),
                cpu_metric: "Temperature".to_owned(),
                gpu_metric: "None".to_owned(),
                show_graph: true,
            }],
            ..prefs
        };
        overlay.load_display_configuration(&graph_prefs);
        overlay.mark_painted_for_test(Some(60));
        assert!(overlay.apply_snapshot_needs_repaint_for_test(&warmer, 6200));
    }

    #[test]
    fn etw_fast_sample_fps_matches_full_sample_metrics() {
        let freq = 10_000_000_i64;
        let mut buf = crate::etw_fps::FrameTimestampBuffer::new();
        let mut cursor = 1_000_000_i64;
        buf.record_present(77, true, cursor);
        for i in 0..75 {
            cursor += if i == 30 { freq / 25 } else { freq / 90 };
            buf.record_present(77, true, cursor);
        }
        let fast = buf.sample_fps(cursor + freq / 4, freq);
        let full = buf.sample_metrics(cursor + freq / 4, freq).map(|m| m.fps);
        assert_eq!(fast, full);
        assert!(fast.is_some());
    }

    #[test]
    fn overlay_paint_reuses_layout_scratch_and_clears_corners_on_repeated_frames() {
        let Some(renderer) = OverlayRenderer::new() else {
            return;
        };
        let mut overlay = HardwareOverlay::new();
        let prefs = OverlayPreferences {
            enabled: true,
            show_fps: false,
            corner_radius_pixels: 8,
            background_opacity_percent: 90,
            slots: vec![OverlaySlot {
                row: Some(0),
                column: Some(0),
                cpu_metric: "Temperature".to_owned(),
                gpu_metric: "Usage".to_owned(),
                show_graph: false,
            }],
            ..Default::default()
        };
        overlay.start_headless(
            &prefs,
            ApplicationTheme::Dark,
            None,
            RectI::new(0, 0, 1920, 1080),
        );
        overlay.renderer = Some(renderer);
        assert!(overlay.paint_now());
        let first_cap = overlay
            .pending_layout
            .as_ref()
            .expect("pending_layout retained")
            .cell_texts
            .capacity();
        assert!(first_cap >= 2);

        overlay.on_telemetry_snapshot_at(
            &OverlayTelemetrySnapshot {
                is_valid: true,
                gpu_in_use: true,
                cpu_temp: Some(71.0),
                gpu_usage: Some(88),
                ..Default::default()
            },
            1000,
        );
        assert!(overlay.paint_now());
        let surf = overlay
            .renderer
            .as_ref()
            .and_then(OverlayRenderer::surface)
            .expect("rendered surface");
        assert_eq!(surf.pixel_bgra(0, 0).unwrap().3, 0);
        assert_eq!(surf.pixel_bgra(surf.width() - 1, 0).unwrap().3, 0);
        overlay.stop();
        assert!(!overlay.has_renderer());
        assert!(overlay.pending_layout.is_none());
    }

    #[test]
    fn studio_fps_lite_and_portable_power_never_demand_gpu_sensors() {
        let bounds = RectI::new(0, 0, 1920, 1080);

        // 01-fps-lite: ETW FPS only, zero hardware/GPU demand.
        let mut overlay = HardwareOverlay::new();
        let fps_prefs = OverlayPreferences {
            enabled: true,
            active_preset: Some("studio:01-fps-lite".to_owned()),
            ..Default::default()
        };
        overlay.start_headless(&fps_prefs, ApplicationTheme::Dark, None, bounds);
        assert!(overlay.is_studio_mode());
        assert_eq!(
            overlay.active_studio_preset().map(|p| p.id.as_str()),
            Some("01-fps-lite")
        );
        assert!(overlay.demand_state().etw_fps_active);
        assert!(!overlay.studio_demand().gpu_sensors);
        assert!(!overlay.demand_state().telemetry_demand.needs_gpu());
        assert!(overlay.demand_state().telemetry_demand.is_empty());
        assert_eq!(overlay.size(), SizeI::new(142, 64));

        // Incoming snapshot with GPU sensors must NOT populate GPU fields for fps-lite.
        overlay.on_telemetry_snapshot_at(
            &OverlayTelemetrySnapshot {
                is_valid: true,
                gpu_in_use: true,
                gpu_usage: Some(95),
                gpu_temp: Some(74.0),
                frames_per_second: Some(144.0),
                frame_time_ms: Some(6.9),
                ..Default::default()
            },
            100,
        );
        assert_eq!(overlay.studio_telemetry().fps, Some(144.0));
        assert_eq!(overlay.studio_telemetry().gpu_load, None);
        assert_eq!(overlay.studio_telemetry().gpu_temp_c, None);

        // 08-portable-power: Battery + ETW FPS, strictly ZERO GPU demand!
        let battery_prefs = OverlayPreferences {
            enabled: true,
            active_preset: Some("08-portable-power".to_owned()),
            studio_theme_id: Some("amber".to_owned()),
            ..Default::default()
        };
        overlay.apply_preset_config(&battery_prefs, ApplicationTheme::Dark, None, bounds);
        assert!(overlay.is_studio_mode());
        assert_eq!(
            overlay.active_studio_config().map(|c| c.theme_id),
            Some(crate::studio::StudioThemeId::Amber)
        );
        assert!(overlay.demand_state().etw_fps_active);
        assert!(!overlay.studio_demand().gpu_sensors);
        assert!(overlay.studio_demand().battery);
        assert!(overlay.demand_state().telemetry_demand.needs_battery());
        assert!(!overlay.demand_state().telemetry_demand.needs_gpu());
        assert_eq!(overlay.size(), SizeI::new(258, 113));

        // Switching to "classic" exits Studio mode cleanly back to Classic Custom Grid.
        let classic_prefs = OverlayPreferences {
            enabled: true,
            active_preset: Some("classic".to_owned()),
            ..Default::default()
        };
        overlay.apply_preset_config(&classic_prefs, ApplicationTheme::Dark, None, bounds);
        assert!(!overlay.is_studio_mode());
    }

    #[test]
    fn studio_mode_records_rolling_history_and_paints_distinct_layout_frames() {
        let Some(studio_renderer) = StudioOverlayRenderer::new() else {
            return;
        };
        let bounds = RectI::new(0, 0, 1920, 1080);
        let mut overlay = HardwareOverlay::new();
        let prefs = OverlayPreferences {
            enabled: true,
            active_preset: Some("04-frametime-lab".to_owned()),
            ..Default::default()
        };
        overlay.start_headless(&prefs, ApplicationTheme::Dark, None, bounds);
        overlay.studio_renderer = Some(studio_renderer);
        assert!(overlay.paint_now());
        assert_eq!(overlay.size(), SizeI::new(352, 176));
        assert_eq!(overlay.studio_history().len(crate::studio::StudioMetricId::FrameMs), 0);

        for ms in [7.2, 6.8, 12.4, 7.0] {
            overlay.on_telemetry_snapshot_at(
                &OverlayTelemetrySnapshot {
                    is_valid: true,
                    frames_per_second: Some(1000.0 / ms),
                    frame_time_ms: Some(ms),
                    one_percent_low_fps: Some(98.0),
                    ..Default::default()
                },
                500,
            );
        }
        assert_eq!(
            overlay.studio_history().len(crate::studio::StudioMetricId::FrameMs),
            4
        );
        assert!(overlay.paint_now());
        let surf = overlay.studio_surface().expect("studio surface");
        assert_eq!(surf.width(), 352);
        assert_eq!(surf.height(), 176);
        assert_eq!(surf.pixel_bgra(0, 0).unwrap().3, 0);

        overlay.stop();
        assert!(!overlay.has_renderer());
        assert!(overlay.studio_history().is_empty(crate::studio::StudioMetricId::FrameMs));
    }

    #[test]
    fn sample_frame_telemetry_skips_zero_target_pid() {
        let mut overlay = HardwareOverlay::new();
        overlay.start_headless(
            &OverlayPreferences::default(),
            ApplicationTheme::Dark,
            None,
            RectI::new(0, 0, 1920, 1080),
        );
        overlay.attach_idle_fps_monitor_for_test();
        // Record synthetic frames under PID 77 while monitor target_pid is still 0.
        if let Some(ref fps) = overlay.fps_monitor {
            fps.record_present_timestamp(77, true, 1_000_000);
            fps.record_present_timestamp(77, true, 1_166_667);
        }
        assert_eq!(overlay.sample_frame_telemetry(), FrameTelemetry::default());
    }

    #[test]
    fn foreground_tracker_reacquires_target_pid_after_screenshot_return() {
        let mut tracker = ForegroundStateTracker::new(1000);
        let first = tracker.evaluate(2000, Some(0), |_| Some("game".to_owned()));
        assert_eq!(first.target_pid_update, Some(2000));

        let shot = tracker.evaluate(4000, Some(2000), |_| Some("SnippingTool".to_owned()));
        assert!(shot.screenshot_hidden);

        // Returning to the same game with a freshly created monitor (target_pid = 0)
        // must re-emit target_pid_update so the new ETW session binds PID 2000.
        let back = tracker.evaluate(2000, Some(0), |_| Some("game".to_owned()));
        assert!(!back.screenshot_hidden);
        assert_eq!(back.target_pid_update, Some(2000));
        assert!(!back.reset_fps_display);

        // Returning to own window with a freshly created monitor keeps shown_pid (2000).
        let back_own = tracker.evaluate(1000, Some(0), |_| Some("PreySense".to_owned()));
        assert_eq!(back_own.target_pid_update, Some(2000));
    }

    #[test]
    fn manager_sync_applies_saved_temperature_unit_on_startup_and_live_changes() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("preysense_overlay_temp_unit_{nanos}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store =
            ConfigurationStore::open(dir.join("preysense.json")).expect("open store");
        let store = Arc::new(store);
        let bounds = RectI::new(0, 0, 1920, 1080);

        store
            .update(|cfg| {
                cfg.general.temperature_unit = TemperatureUnit::Fahrenheit;
                cfg.overlay.enabled = false;
                cfg.overlay.active_preset = Some("classic".to_owned());
                cfg.overlay.show_fps = false;
                cfg.overlay.show_cpu_metrics = true;
                cfg.overlay.show_gpu_metrics = true;
                cfg.overlay.slots = vec![OverlaySlot {
                    row: Some(0),
                    column: Some(0),
                    cpu_metric: "Temperature".to_owned(),
                    gpu_metric: "Temperature".to_owned(),
                    show_graph: false,
                }];
            })
            .expect("update config");

        let manager = HardwareOverlayManager::with_store(Arc::clone(&store));
        // Stopped overlay stays unallocated across appearance refreshes.
        manager.refresh_appearance();
        assert!(!manager.is_allocated());

        // Enable overlay with Fahrenheit already persisted -> starts in Fahrenheit.
        store
            .update(|cfg| cfg.overlay.enabled = true)
            .expect("enable overlay");
        let demand = manager.sync_running_state_with(
            |owner, prefs, theme, custom| {
                let mut hud = owner.borrow_mut();
                hud.start_headless(prefs, theme, custom, bounds);
                hud.demand_state()
            },
            |_| bounds,
        );
        assert!(demand.is_active());

        let snap = OverlayTelemetrySnapshot {
            is_valid: true,
            gpu_in_use: true,
            cpu_temp: Some(54.0),
            gpu_temp: Some(45.0),
            ..Default::default()
        };
        let owner = manager.current().expect("allocated overlay");
        {
            let mut hud = owner.borrow_mut();
            assert_eq!(hud.temperature_unit(), TemperatureUnit::Fahrenheit);
            assert!(hud.apply_snapshot_needs_repaint_for_test(&snap, 100));
            let layout = hud.compute_layout(2.0, 100);
            let texts: Vec<_> = layout
                .cell_texts
                .iter()
                .map(|c| (c.value.as_str(), c.unit))
                .collect();
            assert_eq!(texts, vec![("129", "°F"), ("113", "°F")]);
            hud.mark_painted_for_test(None);
        }

        // Live toggle Fahrenheit -> Celsius invalidates paint state and updates layout immediately.
        store
            .update(|cfg| cfg.general.temperature_unit = TemperatureUnit::Celsius)
            .expect("set celsius");
        let _ = manager.sync_running_state_with(
            |_, _, _, _| panic!("active overlay must not restart"),
            |_| bounds,
        );
        {
            let mut hud = owner.borrow_mut();
            assert_eq!(hud.temperature_unit(), TemperatureUnit::Celsius);
            assert!(!hud.has_painted);
            let layout = hud.compute_layout(2.0, 200);
            let texts: Vec<_> = layout
                .cell_texts
                .iter()
                .map(|c| (c.value.as_str(), c.unit))
                .collect();
            assert_eq!(texts, vec![("54", "°C"), ("45", "°C")]);
            hud.mark_painted_for_test(None);
        }

        // Live toggle Celsius -> Fahrenheit switches back and also applies to Studio formatting.
        store
            .update(|cfg| cfg.general.temperature_unit = TemperatureUnit::Fahrenheit)
            .expect("set fahrenheit");
        let _ = manager.sync_running_state_with(
            |_, _, _, _| panic!("active overlay must not restart"),
            |_| bounds,
        );
        {
            let mut hud = owner.borrow_mut();
            assert_eq!(hud.temperature_unit(), TemperatureUnit::Fahrenheit);
            assert!(!hud.has_painted);
            let layout = hud.compute_layout(2.0, 300);
            let texts: Vec<_> = layout
                .cell_texts
                .iter()
                .map(|c| (c.value.as_str(), c.unit))
                .collect();
            assert_eq!(texts, vec![("129", "°F"), ("113", "°F")]);
        }

        // Studio preset inherits the same synced temperature unit.
        store
            .update(|cfg| cfg.overlay.active_preset = Some("studio:07-thermal-watch".to_owned()))
            .expect("switch to studio");
        let _ = manager.sync_running_state_with(
            |_, _, _, _| panic!("active overlay must not restart"),
            |_| bounds,
        );
        {
            let mut hud = owner.borrow_mut();
            assert!(hud.is_studio_mode());
            assert_eq!(hud.temperature_unit(), TemperatureUnit::Fahrenheit);
            assert!(hud.apply_snapshot_needs_repaint_for_test(&snap, 400));
            assert_eq!(
                hud.studio_telemetry().format_metric(
                    crate::studio::StudioMetricId::CpuTemp,
                    true,
                    hud.temperature_unit(),
                ),
                "129°F"
            );
            assert_eq!(
                hud.studio_telemetry().format_metric(
                    crate::studio::StudioMetricId::GpuTemp,
                    true,
                    hud.temperature_unit(),
                ),
                "113°F"
            );
        }

        // Stopping resets allocation; restarting reads the persisted unit again.
        store
            .update(|cfg| {
                cfg.overlay.enabled = false;
                cfg.general.temperature_unit = TemperatureUnit::Celsius;
            })
            .expect("disable overlay");
        manager.sync_running_state_with(
            |_, _, _, _| panic!("disabled overlay must shut down"),
            |_| bounds,
        );
        assert!(!manager.is_allocated());

        manager.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
