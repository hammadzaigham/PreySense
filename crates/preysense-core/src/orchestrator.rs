//! Authoritative hardware coordinator and centralized transaction engine.
//!
//! Enforces `plan -> validate -> capture baseline -> apply in qualified order
//! (skipping NoOp) -> verify readback -> commit or firmware-specific recovery /
//! PartialFailure` while preserving `RequestId`, `StateGeneration`, `supersede_key`,
//! bounded queues, demand-driven coalesced telemetry, explicit `shutdown_and_restore()`,
//! and strict honesty around non-reversible operations.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};

use preysense_contracts::{
    Clock, CommandEnvelope, CommandOutcome, CommandResult, FanCommand, FanControlMode,
    HardwareBackend, HardwareBackendError, HardwareCommand, HardwareEvent, HardwareTransactionPlan,
    HardwareTransactionReport, HardwareTransactionStep, PowerMode, RequestId,
    ResolvedHardwarePolicy, SettingState, StateGeneration, StepRecoveryKind, TelemetryDemand,
    TelemetrySnapshot, TransactionStepOutcome,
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
    pub active_policy: Option<ResolvedHardwarePolicy>,
    pub last_transaction: Option<HardwareTransactionReport>,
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

/// Action hooks for a single step inside a centralized hardware transaction.
pub trait TransactionStepHandler {
    /// Checks capabilities, ownership, and preconditions before any write occurs.
    fn validate(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// Captures recovery baseline prior to mutation (if reversible).
    fn capture_baseline(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// True when the requested target state is already active on hardware.
    fn is_already_applied(&mut self) -> bool {
        false
    }
    /// Writes the target state in qualified order.
    fn apply(&mut self) -> Result<(), String>;
    /// Reads back hardware state to confirm the write actually took effect.
    fn verify_readback(&mut self) -> Result<Option<String>, String>;
    /// Attempts rollback/recovery matching `StepRecoveryKind`.
    fn recover(&mut self, _kind: StepRecoveryKind) -> Result<(), String> {
        Ok(())
    }
}

/// Executes a validated multi-step hardware transaction honestly:
/// 1. Validates every step before ANY write occurs.
/// 2. Captures baselines for every reversible step.
/// 3. Applies in qualified order, skipping steps already applied as `SkippedNoOp`.
/// 4. Verifies readback after every applied step.
/// 5. On failure or readback mismatch, attempts reverse-order recovery for previously
///    applied steps (never pretending `NonReversible` steps rolled back!).
pub fn execute_transaction(
    plan: &HardwareTransactionPlan,
    handlers: &mut [Box<dyn TransactionStepHandler + '_>],
) -> (CommandOutcome, HardwareTransactionReport) {
    let mut report = HardwareTransactionReport {
        request_id: plan.request_id,
        generation: plan.generation,
        step_outcomes: Vec::with_capacity(plan.steps.len()),
        recovery_attempted: false,
        recovery_succeeded: true,
    };

    if plan.steps.len() != handlers.len() {
        report.recovery_succeeded = false;
        report.step_outcomes.push((
            "plan".into(),
            TransactionStepOutcome::Failed {
                error: "transaction plan/handler count mismatch".into(),
                rolled_back: false,
            },
        ));
        return (CommandOutcome::Rejected, report);
    }

    // Phase 1: Validate all steps before touching hardware.
    for (step, handler) in plan.steps.iter().zip(handlers.iter_mut()) {
        let validation =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler.validate()));
        match validation {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                report.step_outcomes.push((
                    step.step_id.clone(),
                    TransactionStepOutcome::Failed {
                        error: format!("validation failed: {err}"),
                        rolled_back: false,
                    },
                ));
                return (CommandOutcome::Rejected, report);
            }
            Err(_) => {
                report.step_outcomes.push((
                    step.step_id.clone(),
                    TransactionStepOutcome::Failed {
                        error: "validation panicked".into(),
                        rolled_back: false,
                    },
                ));
                return (CommandOutcome::Rejected, report);
            }
        }
    }

    // Phase 2: Capture baselines before any mutation.
    for (step, handler) in plan.steps.iter().zip(handlers.iter_mut()) {
        if step.recovery != StepRecoveryKind::NonReversible {
            let captured = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handler.capture_baseline()
            }));
            match captured {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    report.step_outcomes.push((
                        step.step_id.clone(),
                        TransactionStepOutcome::Failed {
                            error: format!("baseline capture failed: {err}"),
                            rolled_back: false,
                        },
                    ));
                    return (CommandOutcome::Failed, report);
                }
                Err(_) => {
                    report.step_outcomes.push((
                        step.step_id.clone(),
                        TransactionStepOutcome::Failed {
                            error: "baseline capture panicked".into(),
                            rolled_back: false,
                        },
                    ));
                    return (CommandOutcome::Failed, report);
                }
            }
        }
    }

    // Phase 3 & 4: Apply in order (skipping NoOps) and verify readback.
    let mut applied_indices: Vec<usize> = Vec::new();
    let mut any_applied = false;
    let mut failed_at: Option<(usize, String)> = None;

    for (idx, (step, handler)) in plan.steps.iter().zip(handlers.iter_mut()).enumerate() {
        if step.skip_if_already_applied {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handler.is_already_applied()
            })) {
                Ok(true) => {
                    report
                        .step_outcomes
                        .push((step.step_id.clone(), TransactionStepOutcome::SkippedNoOp));
                    continue;
                }
                Ok(false) => {}
                Err(_) => {
                    failed_at = Some((idx, "already-applied check panicked".into()));
                    break;
                }
            }
        }

        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler.apply())) {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                // Attempt recovery on the failing step because transport errors can follow partial mutation.
                applied_indices.push(idx);
                failed_at = Some((idx, format!("apply failed: {err}")));
                break;
            }
            Err(_) => {
                applied_indices.push(idx);
                failed_at = Some((idx, "apply panicked".into()));
                break;
            }
        }

        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler.verify_readback())) {
            Ok(Ok(detail)) => {
                any_applied = true;
                applied_indices.push(idx);
                report.step_outcomes.push((
                    step.step_id.clone(),
                    TransactionStepOutcome::AppliedAndVerified { detail },
                ));
            }
            Ok(Err(err)) => {
                // Attempt recovery on the step that may have mutated hardware before verification failed.
                applied_indices.push(idx);
                failed_at = Some((idx, format!("readback verification failed: {err}")));
                break;
            }
            Err(_) => {
                applied_indices.push(idx);
                failed_at = Some((idx, "readback verification panicked".into()));
                break;
            }
        }
    }

    // Phase 5: Commit or reverse-order recovery with honest PartialFailure reporting.
    if let Some((fail_idx, error)) = failed_at {
        let mut all_recovered = true;
        if !applied_indices.is_empty() {
            report.recovery_attempted = true;
            for &idx in applied_indices.iter().rev() {
                let kind = plan.steps[idx].recovery;
                if kind == StepRecoveryKind::NonReversible {
                    all_recovered = false;
                    continue;
                }
                let recovered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    handlers[idx].recover(kind)
                }));
                if !matches!(recovered, Ok(Ok(()))) {
                    all_recovered = false;
                }
            }
        }
        report.recovery_succeeded = all_recovered;
        let failed_step_id = plan.steps[fail_idx].step_id.clone();
        report.step_outcomes.push((
            failed_step_id,
            TransactionStepOutcome::Failed {
                error,
                rolled_back: report.recovery_attempted && all_recovered,
            },
        ));
        let outcome = if report.recovery_attempted && !all_recovered {
            CommandOutcome::PartialFailure
        } else {
            CommandOutcome::Failed
        };
        return (outcome, report);
    }

    let outcome = if any_applied {
        CommandOutcome::Applied
    } else {
        CommandOutcome::NoOp
    };
    (outcome, report)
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

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// Records a fan mode observed outside coordinator commands. `None` invalidates
    /// the cached mode so the next `SetMode` reaches the backend.
    pub fn sync_fan_mode(&mut self, actual: Option<FanControlMode>) {
        self.state.fan_mode.pending = None;
        self.state.fan_mode.confirmed = actual;
    }

    /// Firmware may have changed the active profile independently during sleep.
    pub fn sync_power_mode(&mut self, actual: Option<PowerMode>) {
        self.state.power_mode.pending = None;
        self.state.power_mode.confirmed = actual;
    }

    pub fn set_active_policy(&mut self, policy: ResolvedHardwarePolicy) {
        self.state.active_policy = Some(policy);
    }

    /// Advances the coordinator state generation monotonically and returns the new value.
    pub fn bump_generation(&mut self) -> StateGeneration {
        self.bump_gen();
        self.state.generation
    }

    /// Explicit transactional shutdown & factory restoration.
    pub fn shutdown_and_restore(&mut self) -> Result<(), HardwareBackendError> {
        let res = self.backend.shutdown_and_restore();
        self.state.shutdown_completed = true;
        self.bump_gen();
        let _ = self.event_tx.try_send(HardwareEvent::ShutdownComplete);
        res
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
                    let val = serde_json::to_value(actual).unwrap_or_default();
                    if actual == mux {
                        CommandResult::applied(env.request_id, self.state.generation, Some(val))
                    } else {
                        CommandResult::partial_failure(
                            env.request_id,
                            self.state.generation,
                            Some(val),
                            format!("requested {mux:?}, readback returned {actual:?}"),
                        )
                    }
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
            HardwareCommand::SetCpuPowerLimits {
                pl1_watts,
                pl2_watts,
                tau_seconds,
            } => {
                if let Err(msg) =
                    crate::cpu::validate_cpu_power_limits(pl1_watts, pl2_watts, tau_seconds)
                {
                    return self.finish_and_emit(CommandResult::rejected(
                        env.request_id,
                        self.state.generation,
                        msg,
                    ));
                }
                CommandResult::unsupported(
                    env.request_id,
                    self.state.generation,
                    format!(
                        "CPU power limit backend pending driver wiring (validated PL1={pl1_watts:?}, PL2={pl2_watts:?}, Tau={tau_seconds:?})."
                    ),
                )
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
                        self.bump_gen();
                        map_backend_err(env.request_id, self.state.generation, e)
                    }
                };
                self.emit_command_finished(&result);
                let _ = self.event_tx.try_send(HardwareEvent::ShutdownComplete);
                return result;
            }
            HardwareCommand::SetGpuModeTile(_)
            | HardwareCommand::SetGpuPowerCapWatts(_)
            | HardwareCommand::SetCpuThermalLimit { .. }
            | HardwareCommand::SetAdapterPowerLimitWatts(_)
            | HardwareCommand::SetLcdOverdrive(_)
            | HardwareCommand::SetDisplayRefreshHz { .. } => CommandResult::unsupported(
                env.request_id,
                self.state.generation,
                "Command handler pending Phase 1b subsystem wiring.",
            ),
        };

        self.emit_command_finished(&res);
        res
    }

    fn finish_and_emit(
        &self,
        res: CommandResult<serde_json::Value>,
    ) -> CommandResult<serde_json::Value> {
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
        let _ = self
            .event_tx
            .try_send(HardwareEvent::TelemetryUpdated(Box::new(snapshot.clone())));
        self.state.latest_telemetry = Some(snapshot.clone());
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
                        let req_id = cmd.request_id;
                        let is_shutdown =
                            matches!(cmd.command, HardwareCommand::ShutdownAndRestore);
                        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            self.handle_command(cmd);
                        }))
                        .is_err()
                        {
                            self.bump_gen();
                            let err = CommandResult::failed(
                                req_id,
                                self.state.generation,
                                "coordinator command panicked",
                            );
                            self.emit_command_finished(&err);
                        }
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
                // Switching power modes resets EC fan behavior on Acer laptops;
                // clear cached fan mode so follow-up SetMode(Auto/Max/Custom) writes through.
                self.state.fan_mode.confirmed = None;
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
                        let val = serde_json::to_value(actual).unwrap_or_default();
                        if actual == mode {
                            CommandResult::applied(request_id, generation, Some(val))
                        } else {
                            CommandResult::partial_failure(
                                request_id,
                                generation,
                                Some(val),
                                format!("requested {mode:?}, readback returned {actual:?}"),
                            )
                        }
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
                let req_cpu = cpu.min(100);
                let req_gpu = gpu.min(100);
                match self.backend.set_fan_boost(cpu, gpu) {
                    Ok((actual_cpu, actual_gpu)) => {
                        self.bump_gen();
                        self.state.fan_mode.confirmed = None;
                        let val = serde_json::json!({ "cpu": actual_cpu, "gpu": actual_gpu });
                        if actual_cpu == req_cpu && actual_gpu == req_gpu {
                            CommandResult::applied(request_id, self.state.generation, Some(val))
                        } else {
                            CommandResult::partial_failure(
                                request_id,
                                self.state.generation,
                                Some(val),
                                format!(
                                    "requested boost ({req_cpu}%, {req_gpu}%), readback returned ({actual_cpu}%, {actual_gpu}%)"
                                ),
                            )
                        }
                    }
                    Err(e) => map_backend_err(request_id, self.state.generation, e),
                }
            }
            FanCommand::SetCoolBoost(enabled) => match self.backend.set_cool_boost(enabled) {
                Ok(actual) => {
                    self.bump_gen();
                    let val = serde_json::json!(actual);
                    if actual == enabled {
                        CommandResult::applied(request_id, self.state.generation, Some(val))
                    } else {
                        CommandResult::partial_failure(
                            request_id,
                            self.state.generation,
                            Some(val),
                            format!("requested CoolBoost {enabled}, readback returned {actual}"),
                        )
                    }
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

pub(crate) fn map_backend_err(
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

/// Convenience builder for a single step in a `HardwareTransactionPlan`.
pub fn transaction_step(
    step_id: impl Into<String>,
    subsystem: impl Into<String>,
    description: impl Into<String>,
    recovery: StepRecoveryKind,
) -> HardwareTransactionStep {
    HardwareTransactionStep {
        step_id: step_id.into(),
        subsystem: subsystem.into(),
        description: description.into(),
        recovery,
        skip_if_already_applied: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{MockFault, MockHardwareBackend, RecordedOp};
    use preysense_contracts::{FakeClock, PowerSourceKind};
    use std::cell::RefCell;
    use std::rc::Rc;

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

    struct FakeStep {
        log: Rc<RefCell<Vec<String>>>,
        name: &'static str,
        already_applied: bool,
        fail_apply: bool,
        fail_verify: bool,
        fail_recover: bool,
    }

    impl TransactionStepHandler for FakeStep {
        fn capture_baseline(&mut self) -> Result<(), String> {
            self.log.borrow_mut().push(format!("capture:{}", self.name));
            Ok(())
        }
        fn is_already_applied(&mut self) -> bool {
            self.already_applied
        }
        fn apply(&mut self) -> Result<(), String> {
            self.log.borrow_mut().push(format!("apply:{}", self.name));
            if self.fail_apply {
                Err("write error".into())
            } else {
                Ok(())
            }
        }
        fn verify_readback(&mut self) -> Result<Option<String>, String> {
            self.log.borrow_mut().push(format!("verify:{}", self.name));
            if self.fail_verify {
                Err("mismatch".into())
            } else {
                Ok(Some("ok".into()))
            }
        }
        fn recover(&mut self, kind: StepRecoveryKind) -> Result<(), String> {
            self.log
                .borrow_mut()
                .push(format!("recover:{}:{kind:?}", self.name));
            if self.fail_recover {
                Err("rollback failed".into())
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn transaction_skips_noop_and_rolls_back_in_reverse_order() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let plan = HardwareTransactionPlan {
            request_id: RequestId(10),
            generation: StateGeneration(2),
            steps: vec![
                transaction_step("s1", "mode", "noop", StepRecoveryKind::RestoreCapturedValue),
                transaction_step(
                    "s2",
                    "fan",
                    "apply ok",
                    StepRecoveryKind::RestoreFactoryState,
                ),
                transaction_step(
                    "s3",
                    "ec",
                    "verify fail",
                    StepRecoveryKind::RestoreCapturedValue,
                ),
            ],
        };
        let mut handlers: Vec<Box<dyn TransactionStepHandler>> = vec![
            Box::new(FakeStep {
                log: log.clone(),
                name: "s1",
                already_applied: true,
                fail_apply: false,
                fail_verify: false,
                fail_recover: false,
            }),
            Box::new(FakeStep {
                log: log.clone(),
                name: "s2",
                already_applied: false,
                fail_apply: false,
                fail_verify: false,
                fail_recover: false,
            }),
            Box::new(FakeStep {
                log: log.clone(),
                name: "s3",
                already_applied: false,
                fail_apply: false,
                fail_verify: true,
                fail_recover: false,
            }),
        ];

        let (outcome, report) = execute_transaction(&plan, &mut handlers);
        assert_eq!(outcome, CommandOutcome::Failed);
        assert!(report.recovery_attempted);
        assert!(report.recovery_succeeded);
        assert_eq!(
            *log.borrow(),
            vec![
                "capture:s1",
                "capture:s2",
                "capture:s3",
                "apply:s2",
                "verify:s2",
                "apply:s3",
                "verify:s3",
                "recover:s3:RestoreCapturedValue",
                "recover:s2:RestoreFactoryState",
            ]
        );
    }

    #[test]
    fn transaction_reports_partial_failure_for_non_reversible_step() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let plan = HardwareTransactionPlan {
            request_id: RequestId(11),
            generation: StateGeneration(3),
            steps: vec![
                transaction_step(
                    "mux",
                    "gpu",
                    "irreversible",
                    StepRecoveryKind::NonReversible,
                ),
                transaction_step(
                    "post",
                    "fan",
                    "fails",
                    StepRecoveryKind::RestoreFactoryState,
                ),
            ],
        };
        let mut handlers: Vec<Box<dyn TransactionStepHandler>> = vec![
            Box::new(FakeStep {
                log: log.clone(),
                name: "mux",
                already_applied: false,
                fail_apply: false,
                fail_verify: false,
                fail_recover: false,
            }),
            Box::new(FakeStep {
                log: log.clone(),
                name: "post",
                already_applied: false,
                fail_apply: true,
                fail_verify: false,
                fail_recover: false,
            }),
        ];

        let (outcome, report) = execute_transaction(&plan, &mut handlers);
        assert_eq!(outcome, CommandOutcome::PartialFailure);
        assert!(report.recovery_attempted);
        assert!(!report.recovery_succeeded);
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

        let r2 = coord.handle_command(CommandEnvelope {
            request_id: RequestId(2),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::SetPowerMode(PowerMode::Turbo),
        });
        assert_eq!(r2.outcome, CommandOutcome::NoOp);
        assert_eq!(coord.backend().recorded.len(), 1);

        let r3 = coord.handle_command(CommandEnvelope {
            request_id: RequestId(3),
            expected_generation: Some(StateGeneration(0)),
            supersede_key: None,
            command: HardwareCommand::SetPowerMode(PowerMode::Quiet),
        });
        assert_eq!(r3.outcome, CommandOutcome::Rejected);
    }

    #[test]
    fn cpu_power_limits_reject_out_of_bounds_values() {
        let (mut coord, _rx, _clock) = make_coord(MockHardwareBackend::default());
        let r = coord.handle_command(CommandEnvelope {
            request_id: RequestId(5),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::SetCpuPowerLimits {
                pl1_watts: Some(300),
                pl2_watts: Some(90),
                tau_seconds: None,
            },
        });
        assert_eq!(r.outcome, CommandOutcome::Rejected);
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

    #[test]
    fn cpu_tau_above_infinite_sentinel_is_rejected() {
        let (mut coord, _rx, _clock) = make_coord(MockHardwareBackend::default());
        let r = coord.handle_command(CommandEnvelope {
            request_id: RequestId(6),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::SetCpuPowerLimits {
                pl1_watts: Some(45),
                pl2_watts: Some(80),
                tau_seconds: Some(450),
            },
        });
        assert_eq!(r.outcome, CommandOutcome::Rejected);
    }

    #[test]
    fn transaction_recovers_on_failed_apply_and_step_panic() {
        struct PanicStep {
            log: Rc<RefCell<Vec<String>>>,
        }
        impl TransactionStepHandler for PanicStep {
            fn apply(&mut self) -> Result<(), String> {
                self.log.borrow_mut().push("apply:panic".into());
                panic!("simulated step panic");
            }
            fn verify_readback(&mut self) -> Result<Option<String>, String> {
                Ok(None)
            }
            fn recover(&mut self, kind: StepRecoveryKind) -> Result<(), String> {
                self.log
                    .borrow_mut()
                    .push(format!("recover:panic:{kind:?}"));
                Ok(())
            }
        }

        let log = Rc::new(RefCell::new(Vec::new()));
        let plan = HardwareTransactionPlan {
            request_id: RequestId(12),
            generation: StateGeneration(4),
            steps: vec![
                transaction_step("s1", "fan", "ok", StepRecoveryKind::RestoreFactoryState),
                transaction_step("s2", "ec", "panic", StepRecoveryKind::RestoreCapturedValue),
            ],
        };
        let mut handlers: Vec<Box<dyn TransactionStepHandler>> = vec![
            Box::new(FakeStep {
                log: log.clone(),
                name: "s1",
                already_applied: false,
                fail_apply: false,
                fail_verify: false,
                fail_recover: false,
            }),
            Box::new(PanicStep { log: log.clone() }),
        ];

        let (outcome, report) = execute_transaction(&plan, &mut handlers);
        assert_eq!(outcome, CommandOutcome::Failed);
        assert!(report.recovery_attempted);
        assert!(report.recovery_succeeded);
        assert_eq!(
            *log.borrow(),
            vec![
                "capture:s1",
                "apply:s1",
                "verify:s1",
                "apply:panic",
                "recover:panic:RestoreCapturedValue",
                "recover:s1:RestoreFactoryState",
            ]
        );
    }

    #[test]
    fn mismatching_fan_and_mux_readbacks_report_partial_failure() {
        struct MismatchBackend(MockHardwareBackend);
        impl HardwareBackend for MismatchBackend {
            fn power_source(&self) -> PowerSourceKind {
                self.0.power_source()
            }
            fn supported_power_modes(&self) -> Vec<PowerMode> {
                self.0.supported_power_modes()
            }
            fn read_power_mode(&mut self) -> Result<PowerMode, HardwareBackendError> {
                self.0.read_power_mode()
            }
            fn write_power_mode(
                &mut self,
                mode: PowerMode,
            ) -> Result<PowerMode, HardwareBackendError> {
                self.0.write_power_mode(mode)
            }
            fn set_fan_mode(
                &mut self,
                _mode: FanControlMode,
            ) -> Result<FanControlMode, HardwareBackendError> {
                Ok(FanControlMode::Auto)
            }
            fn set_fan_boost(
                &mut self,
                _cpu: u8,
                _gpu: u8,
            ) -> Result<(u8, u8), HardwareBackendError> {
                Ok((10, 20))
            }
            fn set_cool_boost(&mut self, enabled: bool) -> Result<bool, HardwareBackendError> {
                Ok(!enabled)
            }
            fn restore_factory_fans(&mut self) -> Result<(), HardwareBackendError> {
                self.0.restore_factory_fans()
            }
            fn read_gpu_mux(
                &mut self,
            ) -> Result<Option<preysense_contracts::GpuMuxMode>, HardwareBackendError> {
                self.0.read_gpu_mux()
            }
            fn write_gpu_mux(
                &mut self,
                _mux: preysense_contracts::GpuMuxMode,
            ) -> Result<preysense_contracts::GpuMuxMode, HardwareBackendError> {
                Ok(preysense_contracts::GpuMuxMode::Optimus)
            }
            fn sample_telemetry(
                &mut self,
                demand: TelemetryDemand,
                now_ns: u64,
            ) -> TelemetrySnapshot {
                self.0.sample_telemetry(demand, now_ns)
            }
            fn battery_calibration_capability(
                &mut self,
            ) -> preysense_contracts::BatteryCalibrationCapability {
                self.0.battery_calibration_capability()
            }
            fn set_battery_calibration(
                &mut self,
                start: bool,
            ) -> Result<preysense_contracts::BatteryCalibrationState, HardwareBackendError>
            {
                self.0.set_battery_calibration(start)
            }
            fn shutdown_and_restore(&mut self) -> Result<(), HardwareBackendError> {
                self.0.shutdown_and_restore()
            }
        }

        let clock = Arc::new(FakeClock::new(1000, 1_700_000_000_000));
        let (tx, _rx) = mpsc::sync_channel(DEFAULT_EVENT_QUEUE_CAPACITY);
        let mut coord =
            HardwareCoordinator::new(MismatchBackend(MockHardwareBackend::default()), clock, tx);

        for (id, command) in [
            (
                1,
                HardwareCommand::Fan(FanCommand::SetMode(FanControlMode::Max)),
            ),
            (
                2,
                HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 80, gpu: 80 }),
            ),
            (3, HardwareCommand::Fan(FanCommand::SetCoolBoost(true))),
            (
                4,
                HardwareCommand::SetGpuMux(preysense_contracts::GpuMuxMode::Discrete),
            ),
        ] {
            let res = coord.handle_command(CommandEnvelope {
                request_id: RequestId(id),
                expected_generation: None,
                supersede_key: None,
                command,
            });
            assert_eq!(res.outcome, CommandOutcome::PartialFailure);
        }
    }

    #[test]
    fn spawned_coordinator_survives_panic_and_restores_on_shutdown() {
        struct PanicOnceBackend {
            inner: MockHardwareBackend,
            should_panic: bool,
        }
        impl HardwareBackend for PanicOnceBackend {
            fn power_source(&self) -> PowerSourceKind {
                self.inner.power_source()
            }
            fn supported_power_modes(&self) -> Vec<PowerMode> {
                self.inner.supported_power_modes()
            }
            fn read_power_mode(&mut self) -> Result<PowerMode, HardwareBackendError> {
                self.inner.read_power_mode()
            }
            fn write_power_mode(
                &mut self,
                mode: PowerMode,
            ) -> Result<PowerMode, HardwareBackendError> {
                if self.should_panic {
                    self.should_panic = false;
                    panic!("simulated backend panic");
                }
                self.inner.write_power_mode(mode)
            }
            fn set_fan_mode(
                &mut self,
                mode: FanControlMode,
            ) -> Result<FanControlMode, HardwareBackendError> {
                self.inner.set_fan_mode(mode)
            }
            fn set_fan_boost(
                &mut self,
                cpu: u8,
                gpu: u8,
            ) -> Result<(u8, u8), HardwareBackendError> {
                self.inner.set_fan_boost(cpu, gpu)
            }
            fn set_cool_boost(&mut self, enabled: bool) -> Result<bool, HardwareBackendError> {
                self.inner.set_cool_boost(enabled)
            }
            fn restore_factory_fans(&mut self) -> Result<(), HardwareBackendError> {
                self.inner.restore_factory_fans()
            }
            fn read_gpu_mux(
                &mut self,
            ) -> Result<Option<preysense_contracts::GpuMuxMode>, HardwareBackendError> {
                self.inner.read_gpu_mux()
            }
            fn write_gpu_mux(
                &mut self,
                mux: preysense_contracts::GpuMuxMode,
            ) -> Result<preysense_contracts::GpuMuxMode, HardwareBackendError> {
                self.inner.write_gpu_mux(mux)
            }
            fn sample_telemetry(
                &mut self,
                demand: TelemetryDemand,
                now_ns: u64,
            ) -> TelemetrySnapshot {
                self.inner.sample_telemetry(demand, now_ns)
            }
            fn battery_calibration_capability(
                &mut self,
            ) -> preysense_contracts::BatteryCalibrationCapability {
                self.inner.battery_calibration_capability()
            }
            fn set_battery_calibration(
                &mut self,
                start: bool,
            ) -> Result<preysense_contracts::BatteryCalibrationState, HardwareBackendError>
            {
                self.inner.set_battery_calibration(start)
            }
            fn shutdown_and_restore(&mut self) -> Result<(), HardwareBackendError> {
                self.inner.shutdown_and_restore()
            }
        }

        let clock = Arc::new(FakeClock::new(1000, 1_700_000_000_000));
        let (ev_tx, ev_rx) = mpsc::sync_channel(DEFAULT_EVENT_QUEUE_CAPACITY);
        let coord = HardwareCoordinator::new(
            PanicOnceBackend {
                inner: MockHardwareBackend::default(),
                should_panic: true,
            },
            clock,
            ev_tx,
        );
        let (handle, _unused, join) = coord.spawn().unwrap();
        handle
            .try_send(CommandEnvelope {
                request_id: RequestId(1),
                expected_generation: None,
                supersede_key: None,
                command: HardwareCommand::SetPowerMode(PowerMode::Turbo),
            })
            .unwrap();
        handle
            .try_send(CommandEnvelope {
                request_id: RequestId(2),
                expected_generation: None,
                supersede_key: None,
                command: HardwareCommand::ShutdownAndRestore,
            })
            .unwrap();
        let finished = join.join().unwrap();
        assert!(finished.backend().inner.restored_on_shutdown);
        let events: Vec<_> = ev_rx.try_iter().collect();
        assert!(matches!(
            events.first(),
            Some(HardwareEvent::CommandFinished(r)) if r.request_id == RequestId(1) && r.outcome == CommandOutcome::Failed
        ));
    }

    #[test]
    fn bump_generation_advances_monotonically() {
        let (mut coord, _rx, _clock) = make_coord(MockHardwareBackend::default());
        assert_eq!(coord.state().generation, StateGeneration(0));
        assert_eq!(coord.bump_generation(), StateGeneration(1));
        assert_eq!(coord.state().generation, StateGeneration(1));
        assert_eq!(coord.bump_generation(), StateGeneration(2));
        assert_eq!(coord.state().generation, StateGeneration(2));
    }

    #[test]
    fn fan_boost_clears_confirmed_fan_mode_preventing_stale_noop() {
        let (mut coord, _rx, _clock) = make_coord(MockHardwareBackend::default());

        for mode in [FanControlMode::Auto, FanControlMode::Max] {
            let set_res = coord.handle_command(CommandEnvelope {
                request_id: RequestId(1),
                expected_generation: None,
                supersede_key: None,
                command: HardwareCommand::Fan(FanCommand::SetMode(mode)),
            });
            assert_eq!(set_res.outcome, CommandOutcome::Applied);
            assert_eq!(coord.state().fan_mode.confirmed, Some(mode));

            let boost_res = coord.handle_command(CommandEnvelope {
                request_id: RequestId(2),
                expected_generation: None,
                supersede_key: None,
                command: HardwareCommand::Fan(FanCommand::SetBoostPercent { cpu: 40, gpu: 50 }),
            });
            assert_eq!(boost_res.outcome, CommandOutcome::Applied);
            assert_eq!(coord.state().fan_mode.confirmed, None);

            let recorded_before = coord.backend().recorded.len();
            let restore_mode_res = coord.handle_command(CommandEnvelope {
                request_id: RequestId(3),
                expected_generation: None,
                supersede_key: None,
                command: HardwareCommand::Fan(FanCommand::SetMode(mode)),
            });
            assert_eq!(restore_mode_res.outcome, CommandOutcome::Applied);
            assert_eq!(coord.state().fan_mode.confirmed, Some(mode));
            assert_eq!(coord.backend().recorded.len(), recorded_before + 1);
            assert!(matches!(
                coord.backend().recorded.last(),
                Some(RecordedOp::SetFanMode(m)) if *m == mode
            ));
        }
    }

    #[test]
    fn power_mode_change_clears_confirmed_fan_mode_preventing_stale_noop() {
        let (mut coord, _rx, _clock) = make_coord(MockHardwareBackend::default());

        let set_mode = coord.handle_command(CommandEnvelope {
            request_id: RequestId(1),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::SetPowerMode(PowerMode::Balanced),
        });
        assert_eq!(set_mode.outcome, CommandOutcome::Applied);

        let set_fan = coord.handle_command(CommandEnvelope {
            request_id: RequestId(2),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::Fan(FanCommand::SetMode(FanControlMode::Auto)),
        });
        assert_eq!(set_fan.outcome, CommandOutcome::Applied);
        assert_eq!(coord.state().fan_mode.confirmed, Some(FanControlMode::Auto));

        let switch_mode = coord.handle_command(CommandEnvelope {
            request_id: RequestId(3),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::SetPowerMode(PowerMode::Quiet),
        });
        assert_eq!(switch_mode.outcome, CommandOutcome::Applied);
        assert_eq!(coord.state().fan_mode.confirmed, None);

        let recorded_before = coord.backend().recorded.len();
        let reapply_auto = coord.handle_command(CommandEnvelope {
            request_id: RequestId(4),
            expected_generation: None,
            supersede_key: None,
            command: HardwareCommand::Fan(FanCommand::SetMode(FanControlMode::Auto)),
        });
        assert_eq!(reapply_auto.outcome, CommandOutcome::Applied);
        assert_eq!(coord.state().fan_mode.confirmed, Some(FanControlMode::Auto));
        assert_eq!(coord.backend().recorded.len(), recorded_before + 1);
        assert!(matches!(
            coord.backend().recorded.last(),
            Some(RecordedOp::SetFanMode(FanControlMode::Auto))
        ));
    }
}
