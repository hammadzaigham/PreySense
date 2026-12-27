//! Unified application UI state store (`MainViewModel` successor) bridging all
//! 23 window view-state modules to `preysense-contracts` typed commands/events.
//! Tracks `DirtySections` so Direct2D repaints only changed surfaces per tick.

use crate::battery_view_state::{
    BatteryWindowInputs, BatteryWindowModel, build_battery_window_model,
};
use crate::dashboard_view_state::{
    DashboardHeaderModel, DashboardRawInputs, build_dashboard_model,
};
use crate::diagnostics_view_state::DiagnosticsExpansionState;
use crate::game_library_view_state::{GameSortEntry, GameSortOrder, sort_games};
use crate::lighting_editor_state::LightingEditorState;
use crate::manual_mode_scheduler::{ManualModeSchedulerState, ModeSchedulerAction};
use crate::mode_toast_state::ModeToastState;
use crate::navigation_focus::NavigationFocusTracker;
use crate::overlay_settings_state::OverlayAppearanceState;
use crate::window_coordinator::WindowCoordinator;
use preysense_contracts::{
    ApplicationTheme, CommandEnvelope, FanCommand, FanControlMode, GpuMuxMode, HardwareCommand,
    HardwareEvent, PowerMode, PowerSourceKind, RequestId, StateGeneration, TelemetrySnapshot,
    TemperatureUnit,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirtySections(pub u32);

impl DirtySections {
    pub const NONE: Self = Self(0);
    pub const DASHBOARD_HEADER: Self = Self(1 << 0);
    pub const DASHBOARD_MODE_TILES: Self = Self(1 << 1);
    pub const DASHBOARD_GPU_TILES: Self = Self(1 << 2);
    pub const DASHBOARD_DISPLAY: Self = Self(1 << 3);
    pub const DASHBOARD_BATTERY: Self = Self(1 << 4);
    pub const DASHBOARD_UPDATE_DOT: Self = Self(1 << 5);
    pub const BATTERY_WINDOW: Self = Self(1 << 6);
    pub const TUNING_WINDOW: Self = Self(1 << 7);
    pub const FANS_WINDOW: Self = Self(1 << 8);
    pub const LIGHTING_WINDOW: Self = Self(1 << 9);
    pub const GAMES_WINDOW: Self = Self(1 << 10);
    pub const OVERLAY_WINDOW: Self = Self(1 << 11);
    pub const SETTINGS_WINDOW: Self = Self(1 << 12);
    pub const TOAST: Self = Self(1 << 13);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

#[derive(Debug)]
pub struct AppState {
    next_request_id: u64,
    pub state_generation: StateGeneration,
    pub dirty: DirtySections,

    pub theme: ApplicationTheme,
    pub temperature_unit: TemperatureUnit,
    pub active_mode: PowerMode,
    pub active_mux_mode: Option<GpuMuxMode>,
    pub fan_mode: FanControlMode,
    pub power_source: PowerSourceKind,
    pub update_available: bool,
    pub pending_refresh_rate_hz: Option<u32>,

    pub latest_telemetry: Option<TelemetrySnapshot>,
    pub dashboard_model: DashboardHeaderModel,
    pub battery_model: BatteryWindowModel,
    pub mode_scheduler: ManualModeSchedulerState,
    pub window_coordinator: WindowCoordinator,
    pub nav_focus: NavigationFocusTracker,
    pub mode_toast: ModeToastState,
    pub overlay_appearance: OverlayAppearanceState,
    pub lighting_editor: LightingEditorState,
    pub diagnostics_expansion: DiagnosticsExpansionState,
    pub game_sort: GameSortOrder,
    pub games: Vec<GameSortEntry>,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub fn new() -> Self {
        let dashboard_model = build_dashboard_model(DashboardRawInputs {
            active_mode: PowerMode::Balanced,
            cpu_temp_c: None,
            gpu_temp_c: None,
            cpu_rpm: None,
            gpu_rpm: None,
            battery_percent: None,
            battery_power_watts: None,
            power_source: PowerSourceKind::Unknown,
            unit: TemperatureUnit::Celsius,
            update_available: false,
        });
        let battery_model = build_battery_window_model(BatteryWindowInputs {
            charge_percent: None,
            signed_power_watts: None,
            power_source: PowerSourceKind::Unknown,
            design_mwh: None,
            full_charge_mwh: None,
            cycle_count: None,
            function_list_flags: 0,
            calibration_active: false,
        });
        Self {
            next_request_id: 1,
            state_generation: StateGeneration(1),
            dirty: DirtySections::NONE,
            theme: ApplicationTheme::Graphite,
            temperature_unit: TemperatureUnit::Celsius,
            active_mode: PowerMode::Balanced,
            active_mux_mode: None,
            fan_mode: FanControlMode::Auto,
            power_source: PowerSourceKind::Unknown,
            update_available: false,
            pending_refresh_rate_hz: None,
            latest_telemetry: None,
            dashboard_model,
            battery_model,
            mode_scheduler: ManualModeSchedulerState::new(),
            window_coordinator: WindowCoordinator::new(),
            nav_focus: NavigationFocusTracker::new(),
            mode_toast: ModeToastState::new(),
            overlay_appearance: OverlayAppearanceState::default(),
            lighting_editor: LightingEditorState::new(),
            diagnostics_expansion: DiagnosticsExpansionState::default(),
            game_sort: GameSortOrder::LastPlayed,
            games: Vec::new(),
        }
    }

    pub fn take_dirty(&mut self) -> DirtySections {
        let d = self.dirty;
        self.dirty = DirtySections::NONE;
        d
    }

    fn envelope(
        &mut self,
        command: HardwareCommand,
        supersede_key: Option<&'static str>,
    ) -> CommandEnvelope {
        let id = RequestId(self.next_request_id);
        self.next_request_id = self.next_request_id.wrapping_add(1);
        CommandEnvelope {
            request_id: id,
            expected_generation: Some(self.state_generation),
            supersede_key: supersede_key.map(ToOwned::to_owned),
            command,
        }
    }

    /// Requests a power mode switch through the 2000 ms settle-window coalescer.
    /// Emits a typed `HardwareCommand` only when the scheduler approves immediate apply.
    pub fn request_power_mode(&mut self, mode: PowerMode, now_ms: u64) -> Option<CommandEnvelope> {
        match self.mode_scheduler.request(mode, now_ms) {
            ModeSchedulerAction::ApplyNow { mode: target, .. } => {
                Some(self.envelope(HardwareCommand::SetPowerMode(target), Some("power_mode")))
            }
            ModeSchedulerAction::Idle | ModeSchedulerAction::WaitCooldown { .. } => None,
        }
    }

    pub fn request_fan_mode(&mut self, mode: FanControlMode) -> CommandEnvelope {
        self.envelope(
            HardwareCommand::Fan(FanCommand::SetMode(mode)),
            Some("fan_mode"),
        )
    }

    pub fn request_gpu_mux(&mut self, mux: GpuMuxMode) -> CommandEnvelope {
        self.envelope(HardwareCommand::SetGpuMux(mux), Some("gpu_mux"))
    }

    pub fn set_update_available(&mut self, available: bool) {
        if self.update_available != available {
            self.update_available = available;
            self.dashboard_model.update_dot_visible = available;
            self.dirty = self
                .dirty
                .union(DirtySections::DASHBOARD_UPDATE_DOT)
                .union(DirtySections::SETTINGS_WINDOW);
        }
    }

    pub fn set_game_sort(&mut self, order: GameSortOrder) {
        if self.game_sort != order {
            self.game_sort = order;
            sort_games(&mut self.games, order);
            self.dirty = self.dirty.union(DirtySections::GAMES_WINDOW);
        }
    }

    /// Applies an authoritative telemetry snapshot and marks ONLY the changed
    /// UI sections dirty (zero wasted repaints on unchanged values).
    pub fn apply_telemetry(&mut self, snap: TelemetrySnapshot) {
        let next_dashboard = build_dashboard_model(DashboardRawInputs {
            active_mode: self.active_mode,
            cpu_temp_c: snap.cpu.temp_celsius.value.map(|v| v as f64),
            gpu_temp_c: snap.gpu.temp_celsius.value.map(|v| v as f64),
            cpu_rpm: snap.fans.cpu_rpm.value,
            gpu_rpm: snap.fans.gpu_rpm.value,
            battery_percent: snap
                .battery
                .percent
                .value
                .map(|v| v.clamp(0.0, 100.0).round() as u8),
            battery_power_watts: snap.battery.power_watts.value.map(|w| w as f64),
            power_source: snap.battery.power_source,
            unit: self.temperature_unit,
            update_available: self.update_available,
        });

        if next_dashboard.cpu_temp_text != self.dashboard_model.cpu_temp_text
            || next_dashboard.cpu_rpm_text != self.dashboard_model.cpu_rpm_text
        {
            self.dirty = self.dirty.union(DirtySections::DASHBOARD_HEADER);
        }
        if next_dashboard.gpu_temp_text != self.dashboard_model.gpu_temp_text
            || next_dashboard.gpu_rpm_text != self.dashboard_model.gpu_rpm_text
        {
            self.dirty = self.dirty.union(DirtySections::DASHBOARD_GPU_TILES);
        }
        if next_dashboard.battery_percent_text != self.dashboard_model.battery_percent_text
            || next_dashboard.battery_power_text != self.dashboard_model.battery_power_text
            || next_dashboard.power_source != self.dashboard_model.power_source
        {
            self.dirty = self
                .dirty
                .union(DirtySections::DASHBOARD_BATTERY)
                .union(DirtySections::BATTERY_WINDOW);
        }
        self.power_source = snap.battery.power_source;
        self.dashboard_model = next_dashboard;
        self.latest_telemetry = Some(snap);
    }

    /// Processes confirmed hardware events from `preysense-core::orchestrator`.
    pub fn apply_hardware_event(&mut self, event: HardwareEvent, now_ms: u64) {
        match event {
            HardwareEvent::PowerModeChanged { mode, generation } => {
                self.state_generation = generation;
                if self.active_mode != mode {
                    self.active_mode = mode;
                    self.dashboard_model.active_mode = mode;
                    self.mode_toast.show(mode.config_key(), "gauge", now_ms);
                    self.dirty = self
                        .dirty
                        .union(DirtySections::DASHBOARD_MODE_TILES)
                        .union(DirtySections::TUNING_WINDOW)
                        .union(DirtySections::FANS_WINDOW)
                        .union(DirtySections::TOAST);
                }
            }
            HardwareEvent::PowerSourceChanged { source } => {
                if self.power_source != source {
                    self.power_source = source;
                    self.dashboard_model.power_source = source;
                    self.dirty = self
                        .dirty
                        .union(DirtySections::DASHBOARD_BATTERY)
                        .union(DirtySections::DASHBOARD_MODE_TILES)
                        .union(DirtySections::BATTERY_WINDOW);
                }
            }
            HardwareEvent::TelemetryUpdated(snapshot) => {
                self.apply_telemetry(*snapshot);
            }
            HardwareEvent::CommandFinished(result) => {
                self.state_generation = result.state_generation;
                self.dirty = self
                    .dirty
                    .union(DirtySections::DASHBOARD_MODE_TILES)
                    .union(DirtySections::TUNING_WINDOW)
                    .union(DirtySections::FANS_WINDOW);
            }
            HardwareEvent::CapabilityUpdated { .. } => {
                self.dirty = self
                    .dirty
                    .union(DirtySections::DASHBOARD_MODE_TILES)
                    .union(DirtySections::DASHBOARD_GPU_TILES)
                    .union(DirtySections::TUNING_WINDOW)
                    .union(DirtySections::FANS_WINDOW)
                    .union(DirtySections::SETTINGS_WINDOW);
            }
            HardwareEvent::ShutdownComplete => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_mode_commands_and_marks_only_changed_sections_dirty() {
        let mut state = AppState::new();
        let env1 = state
            .request_power_mode(PowerMode::Performance, 1000)
            .expect("first switch dispatches immediately");
        assert_eq!(env1.expected_generation, Some(StateGeneration(1)));
        assert_eq!(env1.supersede_key.as_deref(), Some("power_mode"));
        // Rapidly pressing Turbo within the 2s settle window coalesces.
        assert!(state.request_power_mode(PowerMode::Turbo, 1200).is_none());

        state.set_update_available(true);
        let d = state.take_dirty();
        assert!(d.contains(DirtySections::DASHBOARD_UPDATE_DOT));
        assert!(!d.contains(DirtySections::DASHBOARD_BATTERY));

        // External mode change updates selector and triggers non-activating toast.
        state.apply_hardware_event(
            HardwareEvent::PowerModeChanged {
                mode: PowerMode::Turbo,
                generation: StateGeneration(2),
            },
            2000,
        );
        let d2 = state.take_dirty();
        assert!(d2.contains(DirtySections::DASHBOARD_MODE_TILES));
        assert!(d2.contains(DirtySections::TOAST));
        assert!(state.mode_toast.visible);
    }
}
