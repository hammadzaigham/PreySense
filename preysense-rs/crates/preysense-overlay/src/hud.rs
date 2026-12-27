//! Native HUD overlay controller, foreground classification/tracking,
//! drag/scale interaction, lifecycle orchestration, and lazy manager.
//!
//! Mirrors:
//! - `PreySense.Overlay/HardwareOverlay.cs`
//! - `PreySense.Overlay/HardwareOverlay.Foreground.cs`
//! - `PreySense.Overlay/HardwareOverlay.Lifecycle.cs`
//! - `PreySense.Overlay/HardwareOverlay.PositionAndStyle.cs`
//! - `PreySense.Overlay/HardwareOverlay.Rendering.cs`
//! - `PreySense.Overlay/HardwareOverlayManager.cs`

use std::sync::{Arc, Mutex};
use std::time::Instant;

use preysense_config::schema::{ConfigurationStore, OverlayOrientation, OverlayPreferences};
use preysense_config::themes::ApplicationPalette;
use preysense_contracts::{ApplicationTheme, TelemetryDemand, TemperatureUnit};

use crate::config::{
    AppConfig, OverlayDemandState, OverlayMetricCoupling, OverlayTelemetrySelection,
};
use crate::etw_fps::EtwFpsMonitor;
use crate::graphs::GraphStore;
use crate::layout::{
    EstimatedTextMeasurer, FpsVisibilityState, LayoutInputs, LayoutWidthCache, MAX_SCALE_PERCENT,
    MIN_SCALE_PERCENT, OverlayLayoutMetrics, PointI, RectI, SCALE_STEP_PERCENT, SizeI,
    clamp_to_display, compute_anchor_from_position, compute_overlay_layout_into, effective_scale,
    reposition_for_resize, resolve_restore_position, snap_scale_percent,
};
use crate::native::{
    ForegroundWindowEvents, OsdWindow, OverlayWindowMessage, WM_OVERLAY_DISPLAY_CHANGED,
    WM_OVERLAY_FOREGROUND_CHANGED, WM_OVERLAY_REPAINT, WM_OVERLAY_TICK, are_drag_keys_down,
    cursor_position, foreground_window_and_pid, monitor_bounds_at, primary_monitor_bounds,
    process_name_for_pid,
};
use crate::renderer::OverlayRenderer;
use crate::telemetry::{FrameTelemetry, OverlayHardwareState, OverlayTelemetrySnapshot};
use crate::themes::{DRAG_MIN_ALPHA, ResolvedOverlayAppearance};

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

/// Persisted placement update emitted by drag, scale, or preset reposition actions.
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
        prefs.anchor = self.anchor;
        prefs.offset_x = self.offset_x;
        prefs.offset_y = self.offset_y;
        if let Some(ref h) = self.horizontal {
            prefs.position_horizontal = h.clone();
        }
        if let Some(ref v) = self.vertical {
            prefs.position_vertical = v.clone();
        }
        if self.horizontal.is_none() && self.vertical.is_none() && self.scale_percent.is_none() {
            prefs.position_horizontal.clear();
            prefs.position_vertical.clear();
        }
        if let Some(sc) = self.scale_percent {
            prefs.scale_percent = sc;
        }
    }
}

/// Drag interaction state toggled only when hovering while holding `Ctrl+Shift+Alt`.
#[derive(Debug, Clone, Copy, Default)]
pub struct OverlayDragState {
    pub drag_mode_active: bool,
    pub dragging: bool,
    pub cursor_start: PointI,
    pub window_start: PointI,
}

impl OverlayDragState {
    pub fn reset(&mut self) {
        *self = Self::default();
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
    drag: OverlayDragState,
    location: PointI,
    size: SizeI,

    start_instant: Instant,
    fps_monitor: Option<EtwFpsMonitor>,
    foreground_events: Option<ForegroundWindowEvents>,
    window: Option<OsdWindow>,
    renderer: Option<OverlayRenderer>,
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
            .field("show_fps", &self.show_fps)
            .field("scale_percent", &self.scale_percent)
            .field("has_window", &self.window.is_some())
            .field("has_renderer", &self.renderer.is_some())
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
            drag: OverlayDragState::default(),
            location: PointI::new(50, 50),
            size: SizeI::new(350, 50),
            start_instant: Instant::now(),
            fps_monitor: None,
            foreground_events: None,
            window: None,
            renderer: None,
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

    pub const fn has_native_window(&self) -> bool {
        self.window.is_some()
    }

    pub const fn has_renderer(&self) -> bool {
        self.renderer.is_some()
    }

    pub const fn has_fps_monitor(&self) -> bool {
        self.fps_monitor.is_some()
    }

    pub const fn has_foreground_hook(&self) -> bool {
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

    pub const fn demand_state(&self) -> OverlayDemandState {
        self.last_demand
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

    /// Loads display slots, coupling, graph histories, and selected metric mask from `prefs`.
    pub fn load_display_configuration(&mut self, prefs: &OverlayPreferences) {
        let show_cpu = prefs.show_cpu_metrics;
        let show_gpu = prefs.show_gpu_metrics;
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
        self.show_headers = prefs.show_headers;
        self.show_labels = prefs.show_labels;
        self.entry_gap_pixels = prefs.entry_gap_pixels.min(24) as i32;
        self.orientation = prefs.orientation;
        let coupled_count = prefs.slots.len().clamp(1, crate::config::MAX_METRIC_SLOTS);
        let device_bands = usize::from(show_cpu) + usize::from(show_gpu);
        self.columns = if prefs.orientation == OverlayOrientation::Horizontal {
            coupled_count
        } else {
            device_bands.max(1)
        };
        self.has_painted = false;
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
        self.has_painted = false;
    }

    /// Computes overlay pixel size for `scale_percent` without creating any Win32 window.
    pub fn calculate_size(&mut self, scale_percent: i32) -> SizeI {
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
        let pos = resolve_restore_position(
            screen_bounds,
            self.size,
            &prefs.position_horizontal,
            &prefs.position_vertical,
            prefs.anchor,
            prefs.offset_x,
            prefs.offset_y,
        );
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
        let pos = crate::layout::place_configured_position(screen_bounds, self.size, h, v);
        self.location = pos;
        if let Some(ref mut win) = self.window {
            win.set_bounds_core(pos.x, pos.y, self.size.width, self.size.height);
        }
        persist.then(|| {
            let rect = RectI::new(pos.x, pos.y, self.size.width, self.size.height);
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

    /// Activates the native Win32 click-through overlay window, independent Direct2D
    /// renderer, foreground WinEvent hook, and demand-driven ETW FPS monitor.
    pub fn start(
        &mut self,
        prefs: &OverlayPreferences,
        app_theme: ApplicationTheme,
        custom_app_palette: Option<&ApplicationPalette>,
    ) -> OverlayDemandState {
        let screen_bounds = primary_monitor_bounds();
        self.start_headless(prefs, app_theme, custom_app_palette, screen_bounds);

        if self.renderer.is_none() {
            self.renderer = OverlayRenderer::new();
        }
        let mut win = self.window.take().unwrap_or_default();
        win.set_bounds(
            self.location.x,
            self.location.y,
            self.size.width,
            self.size.height,
        );
        let _ = win.show();
        self.window = Some(win);
        self.paint_now();

        self.ensure_fps_monitor(true);
        self.start_foreground_events();
        self.sync_demand_state();
        self.last_demand
    }

    /// Tears down all native resources (WinEvent hook, ETW session, D2D/DWrite device,
    /// DIB surface, and HWND) and clears demand immediately.
    pub fn stop(&mut self) {
        self.active = false;
        self.hidden = false;
        self.stop_foreground_events();
        if let Some(fps) = self.fps_monitor.take() {
            fps.stop();
        }
        self.fps_visibility.reset();
        self.drag.reset();
        self.pending_layout = None;
        self.width_cache.clear();
        if let Some(mut renderer) = self.renderer.take() {
            renderer.clear_caches();
        }
        if let Some(mut win) = self.window.take() {
            win.hide();
            win.destroy();
        }
        self.has_painted = false;
        self.last_painted_hw = OverlayHardwareState::default();
        self.last_painted_fps = None;
        self.last_demand = OverlayDemandState::INACTIVE;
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
                    reposition_for_resize(screen_bounds, self.location, self.size, new_size);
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
        self.ensure_fps_monitor(spawn_native_fps);

        if self.active {
            self.foreground.clear_keep_after_ui_hide();
            if self.hidden {
                self.hidden = false;
                if let Some(ref mut win) = self.window {
                    let _ = win.show();
                }
            }
            self.sync_demand_state();
            if self.renderer.is_some() {
                self.paint_now();
            }
        }

        position_update
    }

    /// Updates only appearance colors/opacity/radius and requests a repaint if active.
    pub fn refresh_appearance(
        &mut self,
        prefs: &OverlayPreferences,
        app_theme: ApplicationTheme,
        custom_app_palette: Option<&ApplicationPalette>,
    ) {
        self.apply_colors(prefs, app_theme, custom_app_palette);
        if self.active && self.is_showing() && self.renderer.is_some() {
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
        if self.foreground.own_foreground()
            || (self.foreground.keep_overlay_after_ui_hide()
                && self.foreground.desktop_foreground())
        {
            let cur = self.fps_visibility.current_fps();
            return FrameTelemetry {
                frames_per_second: (cur >= 0).then_some(f64::from(cur)),
                frame_time_ms: (cur > 0).then_some(1000.0 / f64::from(cur)),
                process_id: (self.foreground.shown_pid() > 0)
                    .then_some(self.foreground.shown_pid()),
            };
        }
        fps.flush_pending_frames();
        let sample = fps.sample_fps();
        let valid = sample.filter(|v| v.is_finite() && *v >= 0.0);
        let pid = fps.target_pid();
        FrameTelemetry {
            frames_per_second: valid,
            frame_time_ms: valid.filter(|v| *v > 0.0).map(|v| 1000.0 / v),
            process_id: (pid > 0).then_some(pid),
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
        let current_target = self.fps_monitor.as_ref().map(EtwFpsMonitor::target_pid);
        let transition = self
            .foreground
            .evaluate(fg_pid, current_target, resolve_name);

        if transition.screenshot_hidden {
            if let Some(ref win) = self.window {
                win.hide();
            }
            if let Some(fps) = self.fps_monitor.take() {
                fps.stop();
            }
            self.fps_visibility.reset();
            self.sync_demand_state();
            return transition;
        }

        if transition.reset_fps_display {
            self.fps_visibility.reset();
        }
        if let Some(target_pid) = transition.target_pid_update
            && let Some(ref fps) = self.fps_monitor
        {
            fps.set_target_pid(target_pid);
        }

        if !self.hidden
            && let Some(ref mut win) = self.window
        {
            let _ = win.show();
        }
        if self.window.is_some() {
            self.ensure_fps_monitor(true);
            if let Some(target_pid) = transition.target_pid_update
                && let Some(ref fps) = self.fps_monitor
            {
                fps.set_target_pid(target_pid);
            }
        }
        self.sync_demand_state();
        transition
    }

    /// Shared-heartbeat tick: polls foreground only when WinEvent hooks are unavailable,
    /// manages `Ctrl+Shift+Alt` drag mode `WS_EX_TRANSPARENT` toggle, and keeps `HWND_TOPMOST`.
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

        let rect = RectI::new(
            self.location.x,
            self.location.y,
            self.size.width,
            self.size.height,
        );
        let cursor = cursor_position();
        let keys_down = rect.contains(cursor) && are_drag_keys_down();
        if keys_down != self.drag.drag_mode_active && !self.drag.dragging {
            self.drag.drag_mode_active = keys_down;
            if let Some(ref win) = self.window {
                win.set_transparent_style(!keys_down);
                OsdWindow::set_cursor_shape(false);
            }
            if self.appearance.bg_alpha < DRAG_MIN_ALPHA && self.renderer.is_some() {
                self.paint_now();
            }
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
                    let bounds = primary_monitor_bounds();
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
                }
            }
            OverlayWindowMessage::ForegroundChanged => {
                if self.active {
                    let (_, fg_pid) = foreground_window_and_pid();
                    let _ = self.handle_foreground_pid(fg_pid, process_name_for_pid);
                }
            }
            OverlayWindowMessage::NcDestroy => {
                if self.active
                    && let Some(ref mut win) = self.window
                {
                    win.reset_handle();
                    let _ = win.show();
                }
            }
            OverlayWindowMessage::SetCursor => {
                OsdWindow::set_cursor_shape(self.drag.dragging);
            }
            OverlayWindowMessage::MouseWheel { delta } if are_drag_keys_down() => {
                let step = if delta > 0 {
                    SCALE_STEP_PERCENT
                } else {
                    -SCALE_STEP_PERCENT
                };
                let bounds = monitor_bounds_at(cursor_position());
                let _ = self.apply_scale(self.scale_percent + step, bounds);
            }
            OverlayWindowMessage::MiddleButtonDown if are_drag_keys_down() => {
                let bounds = monitor_bounds_at(cursor_position());
                let _ = self.apply_scale(100, bounds);
            }
            OverlayWindowMessage::LeftButtonDown if self.drag.drag_mode_active => {
                self.drag.dragging = true;
                self.drag.cursor_start = cursor_position();
                self.drag.window_start = self.location;
                if let Some(ref win) = self.window {
                    win.capture_mouse();
                }
            }
            OverlayWindowMessage::MouseMove if self.drag.dragging => {
                let cursor = cursor_position();
                let bounds = monitor_bounds_at(cursor);
                let new_x = clamp_to_display(
                    self.drag.window_start.x + cursor.x - self.drag.cursor_start.x,
                    bounds.left(),
                    bounds.right(),
                    self.size.width,
                );
                let new_y = clamp_to_display(
                    self.drag.window_start.y + cursor.y - self.drag.cursor_start.y,
                    bounds.top(),
                    bounds.bottom(),
                    self.size.height,
                );
                self.location = PointI::new(new_x, new_y);
                if let Some(ref mut win) = self.window {
                    win.set_bounds_core(new_x, new_y, self.size.width, self.size.height);
                }
            }
            OverlayWindowMessage::LeftButtonUp if self.drag.dragging => {
                self.drag.dragging = false;
                OsdWindow::release_mouse();
                if !are_drag_keys_down() {
                    self.drag.drag_mode_active = false;
                    if let Some(ref win) = self.window {
                        win.set_transparent_style(true);
                    }
                }
            }
            _ => {}
        }
    }

    /// Applies a snapped scale change (`50..=200`, step `5`) while keeping the
    /// nearest screen quadrant edge anchored.
    pub fn apply_scale(
        &mut self,
        next_percent: i32,
        screen_bounds: RectI,
    ) -> OverlayPositionUpdate {
        let next = snap_scale_percent(next_percent);
        let new_size = self.calculate_size(next);
        if next != self.scale_percent || new_size != self.size {
            let new_loc = reposition_for_resize(screen_bounds, self.location, self.size, new_size);
            self.scale_percent = next;
            self.location = new_loc;
            self.size = new_size;
            if let Some(ref mut win) = self.window {
                win.set_bounds(new_loc.x, new_loc.y, new_size.width, new_size.height);
            }
            if self.renderer.is_some() {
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
            self.location = reposition_for_resize(bounds, self.location, self.size, new_size);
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
                self.drag.drag_mode_active,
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

    fn ensure_fps_monitor(&mut self, spawn_native: bool) {
        if !self.show_fps || !self.is_showing() {
            if let Some(fps) = self.fps_monitor.take() {
                fps.stop();
            }
            self.fps_visibility.reset();
            return;
        }
        if self.fps_monitor.is_none() && self.active && spawn_native {
            self.fps_visibility.reset();
            let fps = EtwFpsMonitor::new();
            let _ = fps.start(0, None::<fn()>);
            self.fps_monitor = Some(fps);
        }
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
        self.fps_monitor = Some(EtwFpsMonitor::new());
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
    overlay: Mutex<Option<HardwareOverlay>>,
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
            overlay: Mutex::new(None),
            store: None,
        }
    }

    pub fn with_store(store: Arc<ConfigurationStore>) -> Self {
        Self {
            overlay: Mutex::new(None),
            store: Some(store),
        }
    }

    pub fn is_allocated(&self) -> bool {
        self.overlay
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub fn is_active(&self) -> bool {
        self.overlay
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(HardwareOverlay::is_active)
    }

    pub fn is_showing(&self) -> bool {
        self.overlay
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(HardwareOverlay::is_showing)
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
        let mut guard = self.overlay.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut overlay) = guard.take() {
            overlay.stop();
        }
    }

    pub fn sync_running_state(&self) -> OverlayDemandState {
        let Some(ref store) = self.store else {
            return OverlayDemandState::INACTIVE;
        };
        let active_cfg = store.read(|cfg| {
            cfg.overlay.enabled.then(|| {
                (
                    cfg.overlay.clone(),
                    cfg.general.theme,
                    cfg.general.custom_theme.clone(),
                )
            })
        });
        if let Some((overlay_prefs, app_theme, custom_theme)) = active_cfg {
            let mut guard = self.overlay.lock().unwrap_or_else(|e| e.into_inner());
            let overlay = guard.get_or_insert_with(HardwareOverlay::new);
            let custom = custom_theme.as_ref();
            if !overlay.is_active() {
                overlay.start(&overlay_prefs, app_theme, custom)
            } else {
                let bounds = primary_monitor_bounds();
                let update =
                    overlay.refresh_display_flags(&overlay_prefs, app_theme, custom, bounds, true);
                if let Some(u) = update {
                    let _ = store.update(|doc| u.apply_to(&mut doc.overlay));
                }
                overlay.demand_state()
            }
        } else {
            let mut guard = self.overlay.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mut overlay) = guard.take() {
                overlay.stop();
            }
            OverlayDemandState::INACTIVE
        }
    }

    pub fn refresh_appearance(&self) {
        let Some(ref store) = self.store else {
            return;
        };
        let mut guard = self.overlay.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut overlay) = *guard
            && overlay.is_active()
        {
            let (overlay_prefs, app_theme, custom_theme) = store.read(|cfg| {
                (
                    cfg.overlay.clone(),
                    cfg.general.theme,
                    cfg.general.custom_theme.clone(),
                )
            });
            overlay.refresh_appearance(&overlay_prefs, app_theme, custom_theme.as_ref());
        }
    }

    /// Repositions the overlay. When stopped, writes preferences without
    /// allocating a `HardwareOverlay` or any native graphics/ETW resources.
    pub fn reposition(&self, horizontal: &str, vertical: &str, persist: bool) {
        let mut guard = self.overlay.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut overlay) = *guard
            && overlay.is_active()
        {
            let bounds = primary_monitor_bounds();
            let update = overlay.set_configured_position(horizontal, vertical, bounds, persist);
            if let (Some(u), Some(store)) = (update, &self.store) {
                let _ = store.update(|doc| u.apply_to(&mut doc.overlay));
            }
            return;
        }
        drop(guard);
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
        let mut guard = self.overlay.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut overlay) = guard.take() {
            overlay.stop();
        }
    }
}

impl Drop for HardwareOverlayManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_config::schema::OverlaySlot;
    use preysense_contracts::OverlayTheme;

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
    }

    #[test]
    fn fps_only_overlay_consumes_fps_without_copying_other_sensors() {
        let mut overlay = HardwareOverlay::new();
        let prefs = OverlayPreferences {
            enabled: true,
            show_fps: true,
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
}
