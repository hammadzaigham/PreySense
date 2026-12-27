//! Authoritative hardware coordinator running on a dedicated blocking worker
//! with bounded command queues, superseding keys, optimistic generation checks,
//! demand-driven coalesced telemetry, and explicit transactional shutdown.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};

use preysense_contracts::{
    Clock, CommandEnvelope, CommandOutcome, CommandResult, FanCommand, FanControlMode,
    HardwareBackend, HardwareBackendError, HardwareCommand, HardwareEvent, PowerMode, RequestId,
    SettingState, StateGeneration, TelemetryDemand, TelemetrySnapshot,
};

pub const DEFAULT_COMMAND_QUEUE_CAPACITY: usize = 64;
pub const DEFAULT_EVENT_QUEUE_CAPACITY: usize = 128;

#[derive(Debug, Clone, Default)]
pub struct CoordinatorRuntimeState {
    pub generation: StateGeneration,
    pub power_mode: SettingState<PowerMode>,
    pub fan_mode: SettingState<FanControlMode>,
    pub telemetry_demand: TelemetryDemand,
    pub latest_telemetry: Option<TelemetrySnapshot>,
    pub shutdown_completed: bool,
}

#[derive(Debug, Clone)]
pub struct CoordinatorHandle {
    tx: SyncSender<CommandEnvelope>,
}

impl CoordinatorHandle {
    pub fn try_send(&self, env: CommandEnvelope) -> Result<(), TrySendError<CommandEnvelope>> {
        self.tx.try_send(env)
    }
}

/// Owns the authoritative hardware backend state machine.
pub struct HardwareCoordinator<B: HardwareBackend> {
    backend: B,
    clock: Arc<dyn Clock>,
    state: CoordinatorRuntimeState,
    event_tx: SyncSender<HardwareEvent>,
}

impl<B: HardwareBackend + std::fmt::Debug> std::fmt::Debug for HardwareCoordinator<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HardwareCoordinator")
            .field("backend", &self.backend)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl<B: HardwareBackend + 'static> HardwareCoordinator<B> {
    pub fn new(backend: B, clock: Arc<dyn Clock>, event_tx: SyncSender<HardwareEvent>) -> Self {
        Self {
            backend,
            clock,
            state: CoordinatorRuntimeState::default(),
            event_tx,
        }
    }

    pub fn state(&self) -> &CoordinatorRuntimeState {
        &self.state
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// Processes a single command envelope immediately (useful for deterministic unit tests).
    pub fn handle_command(&mut self, env: CommandEnvelope) -> CommandResult<serde_json::Value> {
        if let Some(expected) = env.expected_generation
            && expected != self.state.generation
        {
            let res = CommandResult::rejected(
                env.request_id,
                self.state.generation,
                format!(
                    "stale state generation: expected {}, current {}",
                    expected.0, self.state.generation.0
                ),
            );
            self.emit_command_finished(&res);
            return res;
        }

        let res = match env.command {
            HardwareCommand::SetPowerMode(mode) => self.exec_set_power_mode(env.request_id, mode),
            HardwareCommand::CyclePowerMode => {
                let modes = self.backend.supported_power_modes();
                let current = self
                    .state
                    .power_mode
                    .confirmed
                    .unwrap_or(PowerMode::Balanced);
                let next = next_mode(current, &modes, self.backend.power_source());
                self.exec_set_power_mode(env.request_id, next)
            }
            HardwareCommand::Fan(fan_cmd) => self.exec_fan(env.request_id, fan_cmd),
            HardwareCommand::SetGpuMux(mux) => match self.backend.write_gpu_mux(mux) {
                Ok(actual) => {
                    self.bump_gen();
                    CommandResult::applied(
                        env.request_id,
                        self.state.generation,
                        Some(serde_json::to_value(actual).unwrap_or_default()),
                    )
                }
                Err(e) => map_backend_err(env.request_id, self.state.generation, e),
            },
            HardwareCommand::UpdateTelemetryDemand(demand) => {
                self.state.telemetry_demand = demand;
                CommandResult::applied(
                    env.request_id,
                    self.state.generation,
                    Some(serde_json::json!({ "demand": demand.0 })),
                )
            }
            HardwareCommand::SetBatteryCalibration(start) => {
                match self.backend.set_battery_calibration(start) {
                    Ok(actual) => {
                        self.bump_gen();
                        CommandResult::applied(
                            env.request_id,
                            self.state.generation,
                            Some(serde_json::to_value(actual).unwrap_or_default()),
                        )
                    }
                    Err(e) => map_backend_err(env.request_id, self.state.generation, e),
                }
            }
            HardwareCommand::ShutdownAndRestore => {
                let result = match self.backend.shutdown_and_restore() {
                    Ok(()) => {
                        self.state.shutdown_completed = true;
                        self.bump_gen();
                        CommandResult::applied(env.request_id, self.state.generation, None)
                    }
                    Err(e) => {
                        self.state.shutdown_completed = true;
                        map_backend_err(env.request_id, self.state.generation, e)
                    }
                };
                self.emit_command_finished(&result);
                let _ = self.event_tx.try_send(HardwareEvent::ShutdownComplete);
                return result;
            }
            HardwareCommand::SetGpuModeTile(_)
            | HardwareCommand::SetGpuPowerCapWatts(_)
            | HardwareCommand::SetCpuPowerLimits { .. }
            | HardwareCommand::SetCpuThermalLimit { .. }
            | HardwareCommand::SetAdapterPowerLimitWatts(_)
            | HardwareCommand::SetLcdOverdrive(_)
            | HardwareCommand::SetDisplayRefreshHz { .. } => CommandResult::unsupported(
                env.request_id,
                self.state.generation,
                "Command handler pending Phase 1 subsystem integration.",
            ),
        };

        self.emit_command_finished(&res);
        res
    }

    /// Samples telemetry only when active demand flags are non-empty, coalescing stale snapshots.
    pub fn poll_telemetry_if_demanded(&mut self) -> Option<TelemetrySnapshot> {
        if self.state.telemetry_demand.is_empty() {
            return None;
        }
        let now = self.clock.monotonic_nanos();
        let snapshot = self
            .backend
            .sample_telemetry(self.state.telemetry_demand, now);
        self.state.latest_telemetry = Some(snapshot.clone());
        let _ = self
            .event_tx
            .try_send(HardwareEvent::TelemetryUpdated(Box::new(snapshot.clone())));
        Some(snapshot)
    }

    /// Spawns a dedicated blocking worker thread owning this coordinator.
    pub fn spawn(
        mut self,
    ) -> std::io::Result<(
        CoordinatorHandle,
        Receiver<CommandEnvelope>,
        JoinHandle<Self>,
    )> {
        let (tx, rx) = mpsc::sync_channel::<CommandEnvelope>(DEFAULT_COMMAND_QUEUE_CAPACITY);
        let (_unused_tx, unused_rx) = mpsc::sync_channel::<CommandEnvelope>(1);
        let handle = thread::Builder::new()
            .name("preysense-hw-coord".into())
            .spawn(move || {
                let mut pending = VecDeque::<CommandEnvelope>::new();
                while let Ok(first) = rx.recv() {
                    enqueue_superseding(&mut pending, first);
                    while let Ok(more) = rx.try_recv() {
                        enqueue_superseding(&mut pending, more);
                    }
                    let mut should_stop = false;
                    while let Some(cmd) = pending.pop_front() {
                        let is_shutdown =
                            matches!(cmd.command, HardwareCommand::ShutdownAndRestore);
                        self.handle_command(cmd);
                        if is_shutdown {
                            should_stop = true;
                            break;
                        }
                    }
                    if should_stop {
                        break;
                    }
                }
                if !self.state.shutdown_completed {
                    let _ = self.backend.shutdown_and_restore();
                    self.state.shutdown_completed = true;
                }
                self
            })?;
        Ok((CoordinatorHandle { tx }, unused_rx, handle))
    }

    fn exec_set_power_mode(
        &mut self,
        request_id: RequestId,
        mode: PowerMode,
    ) -> CommandResult<serde_json::Value> {
        if self.state.power_mode.confirmed == Some(mode) && self.state.power_mode.pending.is_none()
        {
            return CommandResult::no_op(
                request_id,
                self.state.generation,
                Some(serde_json::to_value(mode).unwrap_or_default()),
            );
        }
        self.bump_gen();
        let generation = self.state.generation;
        self.state.power_mode.mark_requested(mode, generation);
        match self.backend.write_power_mode(mode) {
            Ok(actual) => {
                self.state.power_mode.confirm(actual, generation);
                let _ = self.event_tx.try_send(HardwareEvent::PowerModeChanged {
                    mode: actual,
                    generation,
                });
                if actual == mode {
                    CommandResult::applied(
                        request_id,
                        generation,
                        Some(serde_json::to_value(actual).unwrap_or_default()),
                    )
                } else {
                    CommandResult::partial_failure(
                        request_id,
                        generation,
                        Some(serde_json::to_value(actual).unwrap_or_default()),
                        format!("requested {mode:?}, readback returned {actual:?}"),
                    )
                }
            }
            Err(e) => {
                let actual = self.backend.read_power_mode().ok();
                self.state
                    .power_mode
                    .clear_pending_with_actual(actual, generation);
                map_backend_err(request_id, generation, e)
            }
        }
    }

    fn exec_fan(
        &mut self,
        request_id: RequestId,
        cmd: FanCommand,
    ) -> CommandResult<serde_json::Value> {
        match cmd {
            FanCommand::SetMode(mode) => {
                if self.state.fan_mode.confirmed == Some(mode)
                    && self.state.fan_mode.pending.is_none()
                {
                    return CommandResult::no_op(
                        request_id,
                        self.state.generation,
                        Some(serde_json::to_value(mode).unwrap_or_default()),
                    );
                }
                self.bump_gen();
                let generation = self.state.generation;
                self.state.fan_mode.mark_requested(mode, generation);
                match self.backend.set_fan_mode(mode) {
                    Ok(actual) => {
                        self.state.fan_mode.confirm(actual, generation);
                        CommandResult::applied(
                            request_id,
                            generation,
                            Some(serde_json::to_value(actual).unwrap_or_default()),
                        )
                    }
                    Err(e) => {
                        self.state
                            .fan_mode
                            .clear_pending_with_actual(None, generation);
                        map_backend_err(request_id, generation, e)
                    }
                }
            }
            FanCommand::SetBoostPercent { cpu, gpu } => {
                match self.backend.set_fan_boost(cpu, gpu) {
                    Ok((actual_cpu, actual_gpu)) => {
                        self.bump_gen();
                        CommandResult::applied(
                            request_id,
                            self.state.generation,
                            Some(serde_json::json!({ "cpu": actual_cpu, "gpu": actual_gpu })),
                        )
                    }
                    Err(e) => map_backend_err(request_id, self.state.generation, e),
                }
            }
            FanCommand::SetCoolBoost(enabled) => match self.backend.set_cool_boost(enabled) {
                Ok(actual) => {
                    self.bump_gen();
                    CommandResult::applied(
                        request_id,
                        self.state.generation,
                        Some(serde_json::json!(actual)),
                    )
                }
                Err(e) => map_backend_err(request_id, self.state.generation, e),
            },
            FanCommand::RestoreFactory => match self.backend.restore_factory_fans() {
                Ok(()) => {
                    self.bump_gen();
                    self.state
                        .fan_mode
                        .confirm(FanControlMode::Auto, self.state.generation);
                    CommandResult::applied(request_id, self.state.generation, None)
                }
                Err(e) => map_backend_err(request_id, self.state.generation, e),
            },
        }
    }

    fn bump_gen(&mut self) {
        self.state.generation = StateGeneration(self.state.generation.0.saturating_add(1));
    }

    fn emit_command_finished(&self, res: &CommandResult<serde_json::Value>) {
        let _ = self
            .event_tx
            .try_send(HardwareEvent::CommandFinished(res.clone()));
    }
}

/// Replaces any queued envelope carrying the same `supersede_key`.
pub fn enqueue_superseding(queue: &mut VecDeque<CommandEnvelope>, env: CommandEnvelope) {
    if let Some(key) = &env.supersede_key {
        queue.retain(|existing| existing.supersede_key.as_deref() != Some(key.as_str()));
    }
    queue.push_back(env);
}

fn next_mode(
    current: PowerMode,
    supported: &[PowerMode],
    source: preysense_contracts::PowerSourceKind,
) -> PowerMode {
    let available: Vec<PowerMode> = PowerMode::ALL
        .into_iter()
        .filter(|m| {
            supported.contains(m)
                && !(source == preysense_contracts::PowerSourceKind::Battery && m.requires_ac())
        })
        .collect();
    if available.is_empty() {
        return current;
    }
    if let Some(idx) = available.iter().position(|m| *m == current) {
        available[(idx + 1) % available.len()]
    } else if available.contains(&PowerMode::Balanced) {
        PowerMode::Balanced
    } else {
        available[0]
    }
}

fn map_backend_err(
    request_id: RequestId,
    generation: StateGeneration,
    err: HardwareBackendError,
) -> CommandResult<serde_json::Value> {
    match err {
        HardwareBackendError::Unsupported(d) => {
            CommandResult::unsupported(request_id, generation, d)
        }
        HardwareBackendError::TemporarilyUnavailable(d) => {
            CommandResult::temp_unavailable(request_id, generation, d)
        }
        HardwareBackendError::Rejected(d) => CommandResult::rejected(request_id, generation, d),
        HardwareBackendError::Failed(d) => CommandResult::failed(request_id, generation, d),
        HardwareBackendError::PartialFailure(d) => {
            CommandResult::partial_failure(request_id, generation, None, d)
        }
    }
}

/// Helper for tests verifying outcomes without repeating imports.
pub fn is_applied_or_noop(outcome: CommandOutcome) -> bool {
    matches!(outcome, CommandOutcome::Applied | CommandOutcome::NoOp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{MockFault, MockHardwareBackend, RecordedOp};
    use preysense_contracts::{FakeClock, PowerSourceKind};

    fn make_coord(
        backend: MockHardwareBackend,
    ) -> (
        HardwareCoordinator<MockHardwareBackend>,
        Receiver<HardwareEvent>,
        Arc<FakeClock>,
    ) {
        let clock = Arc::new(FakeClock::new(1000, 1_700_000_000_000));
        let (tx, rx) = mpsc::sync_channel(DEFAULT_EVENT_QUEUE_CAPACITY);
        let coord = HardwareCoordinator::new(backend, clock.clone(), tx);
        (coord, rx, clock)
    }

    #[test]
    fn power_mode_applies_skips_noop_and_checks_generation() {
        let (mut coord, _rx, _clock) = make_coord(MockHardwareBackend::default());

        let r1 = coord.handle_command(CommandEnvelope {
            request_id: RequestId(1),
            expected_generation: Some(StateGeneration(0)),
            supersede_key: None,
            command: HardwareCommand::SetPowerMode(PowerMode::Turbo),
        });
        assert_eq!(r1.outcome, CommandOutcome::Applied);
        assert_eq!(coord.state().power_mode.confirmed, Some(PowerMode::Turbo));

        // Redundant write skipped cleanly as NoOp.
        let r2 = coord.handle_command(CommandEnvelope {
            request_id: RequestId(2),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::SetPowerMode(PowerMode::Turbo),
        });
        assert_eq!(r2.outcome, CommandOutcome::NoOp);
        assert_eq!(coord.backend().recorded.len(), 1);

        // Stale generation rejected.
        let r3 = coord.handle_command(CommandEnvelope {
            request_id: RequestId(3),
            expected_generation: Some(StateGeneration(0)),
            supersede_key: None,
            command: HardwareCommand::SetPowerMode(PowerMode::Quiet),
        });
        assert_eq!(r3.outcome, CommandOutcome::Rejected);
    }

    #[test]
    fn battery_blocks_turbo_and_partial_failure_surfaces() {
        let mock = MockHardwareBackend {
            power_source: PowerSourceKind::Battery,
            ..Default::default()
        };
        let (mut coord, _rx, _clock) = make_coord(mock);
        let r = coord.handle_command(CommandEnvelope {
            request_id: RequestId(1),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::SetPowerMode(PowerMode::Turbo),
        });
        assert_eq!(r.outcome, CommandOutcome::TemporarilyUnavailable);
        assert!(coord.state().power_mode.pending.is_none());

        let mock2 = MockHardwareBackend {
            next_fan_fault: Some(MockFault::PartialFailure("half-written".into())),
            ..Default::default()
        };
        let (mut coord2, _rx2, _clock2) = make_coord(mock2);
        let r2 = coord2.handle_command(CommandEnvelope {
            request_id: RequestId(2),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 50, gpu: 50 }),
        });
        assert_eq!(r2.outcome, CommandOutcome::PartialFailure);
    }

    #[test]
    fn demand_telemetry_skips_when_idle_and_releases_on_zero() {
        let (mut coord, _rx, clock) = make_coord(MockHardwareBackend::default());
        assert!(coord.poll_telemetry_if_demanded().is_none());
        assert!(coord.backend().recorded.is_empty());

        coord.handle_command(CommandEnvelope {
            request_id: RequestId(1),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::UpdateTelemetryDemand(TelemetryDemand::MAIN_WINDOW),
        });
        clock.advance_ms(500);
        let snap = coord
            .poll_telemetry_if_demanded()
            .expect("snapshot expected");
        assert_eq!(snap.cpu.temp_celsius.value, Some(48));
        assert_eq!(
            snap.gpu.supply,
            preysense_contracts::GpuSensorSupply::ConfirmedAsleep
        );

        coord.handle_command(CommandEnvelope {
            request_id: RequestId(2),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::UpdateTelemetryDemand(TelemetryDemand::NONE),
        });
        assert!(coord.poll_telemetry_if_demanded().is_none());
    }

    #[test]
    fn supersede_key_replaces_stale_queued_command() {
        let mut q = VecDeque::new();
        enqueue_superseding(
            &mut q,
            CommandEnvelope {
                request_id: RequestId(1),
                expected_generation: None,
                supersede_key: Some("fan-boost".into()),
                command: HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 10, gpu: 10 }),
            },
        );
        enqueue_superseding(
            &mut q,
            CommandEnvelope {
                request_id: RequestId(2),
                expected_generation: None,
                supersede_key: Some("fan-boost".into()),
                command: HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 80, gpu: 80 }),
            },
        );
        assert_eq!(q.len(), 1);
        assert_eq!(q.front().unwrap().request_id, RequestId(2));
    }

    #[test]
    fn shutdown_restores_hardware_explicitly() {
        let (mut coord, _rx, _clock) = make_coord(MockHardwareBackend::default());
        let r = coord.handle_command(CommandEnvelope {
            request_id: RequestId(99),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::ShutdownAndRestore,
        });
        assert_eq!(r.outcome, CommandOutcome::Applied);
        assert!(coord.backend().restored_on_shutdown);
        assert!(
            coord
                .backend()
                .recorded
                .contains(&RecordedOp::ShutdownAndRestore)
        );
    }
}
