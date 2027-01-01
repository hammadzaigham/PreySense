//! Unified application UI state store (`MainViewModel` successor) bridging all
//! 23 window view-state modules to `preysense-contracts` typed commands/events.
//! Tracks `DirtySections` so Direct2D repaints only changed surfaces per tick.

use crate::battery_view_state::{
    BatteryWindowInputs, BatteryWindowModel, CalibrationActionState, build_battery_window_model,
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
    ApplicationTheme, CommandEnvelope, CommandOutcome, FanCommand, FanControlMode, GpuModeTile,
    GpuMuxMode, HardwareCommand, HardwareEvent, PowerMode, PowerSourceKind, RequestId,
    StateGeneration, TelemetrySnapshot, TemperatureUnit,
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
    pub active_gpu_tile: Option<GpuModeTile>,
    pub fan_mode: FanControlMode,
    pub power_source: PowerSourceKind,
    pub update_available: bool,
    pub pending_refresh_rate_hz: Option<u32>,

    pub latest_telemetry: Option<TelemetrySnapshot>,
    pub telemetry_received_at: Option<std::time::Instant>,
    pub dashboard_model: DashboardHeaderModel,
    pub battery_model: BatteryWindowModel,
    pub mode_scheduler: ManualModeSchedulerState,
    pub(crate) mode_request_id: Option<RequestId>,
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
            theme: ApplicationTheme::Glass,
            temperature_unit: TemperatureUnit::Celsius,
            active_mode: PowerMode::Balanced,
            active_mux_mode: None,
            active_gpu_tile: None,
            fan_mode: FanControlMode::Auto,
            power_source: PowerSourceKind::Unknown,
            update_available: false,
            pending_refresh_rate_hz: None,
            latest_telemetry: None,
            telemetry_received_at: None,
            dashboard_model,
            battery_model,
            mode_scheduler: ManualModeSchedulerState::new(),
            mode_request_id: None,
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
                let env = self.envelope(HardwareCommand::SetPowerMode(target), Some("power_mode"));
                self.mode_request_id = Some(env.request_id);
                Some(env)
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
        let battery_percent = snap
            .battery
            .percent
            .value
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 100.0).round() as u8);
        let next_dashboard = build_dashboard_model(DashboardRawInputs {
            active_mode: self.active_mode,
            cpu_temp_c: snap.cpu.temp_celsius.value.map(|v| v as f64),
            gpu_temp_c: snap.gpu.temp_celsius.value.map(|v| v as f64),
            cpu_rpm: snap.fans.cpu_rpm.value,
            gpu_rpm: snap.fans.gpu_rpm.value,
            battery_percent,
            battery_power_watts: snap.battery.power_watts.value.map(|w| w as f64),
            power_source: snap.battery.power_source,
            unit: self.temperature_unit,
            update_available: self.update_available,
        });

        let power_source_changed = next_dashboard.power_source != self.dashboard_model.power_source;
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
            || power_source_changed
        {
            self.dirty = self
                .dirty
                .union(DirtySections::DASHBOARD_BATTERY)
                .union(DirtySections::BATTERY_WINDOW);
        }
        if power_source_changed {
            self.dirty = self.dirty.union(DirtySections::DASHBOARD_MODE_TILES);
        }
        self.battery_model.percent_text = battery_percent
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "—".to_string());
        self.battery_model.power_text = next_dashboard.battery_power_text.clone();
        self.sync_battery_calibration_for_power_source(snap.battery.power_source);
        self.power_source = snap.battery.power_source;
        self.dashboard_model = next_dashboard;
        self.latest_telemetry = Some(snap);
        self.telemetry_received_at = Some(std::time::Instant::now());
    }

    fn sync_battery_calibration_for_power_source(&mut self, source: PowerSourceKind) {
        self.battery_model.calibration_action = match self.battery_model.calibration_action {
            CalibrationActionState::StartEnabled | CalibrationActionState::StartDisabledNeedsAc => {
                if source == PowerSourceKind::Ac {
                    CalibrationActionState::StartEnabled
                } else {
                    CalibrationActionState::StartDisabledNeedsAc
                }
            }
            other => other,
        };
    }

    /// Processes confirmed hardware events from `preysense-core::orchestrator`.
    pub fn apply_hardware_event(&mut self, event: HardwareEvent, now_ms: u64) {
        match event {
            HardwareEvent::PowerModeChanged { mode, generation } => {
                if generation < self.state_generation {
                    return;
                }
                self.state_generation = generation;
                let switched = self.active_mode != mode;
                self.mode_scheduler
                    .complete_for_poll(mode, switched, true, now_ms);
                if switched {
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
                    self.sync_battery_calibration_for_power_source(source);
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
                if result.state_generation < self.state_generation {
                    return;
                }
                self.state_generation = result.state_generation;
                if self.mode_request_id == Some(result.request_id)
                    && result.outcome != CommandOutcome::Applied
                    && let Some(in_flight) = self.mode_scheduler.in_flight_mode()
                {
                    self.mode_scheduler
                        .complete_for_poll(in_flight, false, false, now_ms);
                }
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
    fn unrelated_failure_cannot_finish_mode_and_noop_does_not_lose_pending_click() {
        let mut state = AppState::new();
        let first = state.request_power_mode(PowerMode::Balanced, 1000).unwrap();
        assert!(state.request_power_mode(PowerMode::Quiet, 1001).is_none());
        state.apply_hardware_event(
            HardwareEvent::CommandFinished(preysense_contracts::CommandResult::failed(
                RequestId(98),
                StateGeneration(1),
                "fan failure",
            )),
            1002,
        );
        assert_eq!(
            state.mode_scheduler.in_flight_mode(),
            Some(PowerMode::Balanced)
        );
        state.apply_hardware_event(
            HardwareEvent::CommandFinished(preysense_contracts::CommandResult::no_op(
                first.request_id,
                StateGeneration(1),
                None,
            )),
            1003,
        );
        assert_eq!(state.mode_scheduler.cooldown_deadline_ms(), Some(1003));
        assert!(matches!(
            state.mode_scheduler.poll(1003),
            ModeSchedulerAction::ApplyNow {
                mode: PowerMode::Quiet,
                ..
            }
        ));
    }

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

    #[test]
    fn rejects_stale_generations_filters_nan_battery_and_syncs_models() {
        let mut state = AppState::new();
        state.battery_model.calibration_action = CalibrationActionState::StartDisabledNeedsAc;
        state.apply_hardware_event(
            HardwareEvent::PowerModeChanged {
                mode: PowerMode::Performance,
                generation: StateGeneration(5),
            },
            1000,
        );
        let _ = state.take_dirty();

        // Stale event must not revert generation or active mode.
        state.apply_hardware_event(
            HardwareEvent::PowerModeChanged {
                mode: PowerMode::Eco,
                generation: StateGeneration(4),
            },
            1100,
        );
        assert_eq!(state.state_generation, StateGeneration(5));
        assert_eq!(state.active_mode, PowerMode::Performance);
        assert!(state.take_dirty().is_empty());

        // Stale CommandFinished must not revert generation.
        state.apply_hardware_event(
            HardwareEvent::CommandFinished(preysense_contracts::CommandResult::applied(
                RequestId(1),
                StateGeneration(3),
                None,
            )),
            1200,
        );
        assert_eq!(state.state_generation, StateGeneration(5));

        // NaN battery percent becomes "—" instead of "0%", and AC updates calibration + mode tiles.
        let mut snap = TelemetrySnapshot::default();
        snap.battery.percent.value = Some(f32::NAN);
        snap.battery.power_watts.value = Some(-12.5);
        snap.battery.power_source = PowerSourceKind::Ac;
        state.apply_telemetry(snap);
        let dirty = state.take_dirty();
        assert!(dirty.contains(DirtySections::DASHBOARD_MODE_TILES));
        assert!(dirty.contains(DirtySections::BATTERY_WINDOW));
        assert_eq!(state.dashboard_model.battery_percent_text, "· —");
        assert_eq!(state.battery_model.percent_text, "—");
        assert_eq!(state.battery_model.power_text, "−12.5 W");
        assert_eq!(
            state.battery_model.calibration_action,
            CalibrationActionState::StartEnabled
        );

        // Confirming the in-flight mode releases the scheduler for follow-up requests.
        assert!(state.request_power_mode(PowerMode::Turbo, 2000).is_some());
        state.apply_hardware_event(
            HardwareEvent::PowerModeChanged {
                mode: PowerMode::Turbo,
                generation: StateGeneration(6),
            },
            2500,
        );
        assert!(matches!(
            state.mode_scheduler.poll(4000),
            ModeSchedulerAction::Idle
        ));

        // A failed or no-op CommandFinished must release in_flight so future clicks aren't locked out.
        let eco = state.request_power_mode(PowerMode::Eco, 5000).unwrap();
        state.apply_hardware_event(
            HardwareEvent::CommandFinished(preysense_contracts::CommandResult::failed(
                eco.request_id,
                StateGeneration(6),
                "simulated WMI failure",
            )),
            5100,
        );
        assert!(
            state.request_power_mode(PowerMode::Quiet, 5200).is_some(),
            "mode scheduler must recover after failed CommandFinished"
        );
    }
}
