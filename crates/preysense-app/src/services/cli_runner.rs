//! Command-line execution layer for `--tune` converting validated
//! `crate::cli::TuningCommand` inputs into typed `preysense_contracts`
//! `CommandEnvelope`s without exposing raw EC/MSR/IOCTL access.

use preysense_contracts::{
    CommandEnvelope, CommandOutcome, CommandResult, HardwareCommand, HardwareEvent, RequestId,
    StateGeneration,
};
use preysense_core::hardware_runtime::HardwareRuntime;

use crate::cli::TuningCommand;
use crate::services::simulator::HardwareSimulator;

/// Converts a parsed `--tune` command into ordered high-level `CommandEnvelope`s.
pub fn build_tuning_envelopes(
    cmd: &TuningCommand,
    expected_generation: StateGeneration,
) -> Vec<CommandEnvelope> {
    let mut envelopes = Vec::new();
    let mut next_id = 1u64;

    if cmd.pl1_watts.is_some() || cmd.pl2_watts.is_some() || cmd.tau_seconds.is_some() {
        envelopes.push(CommandEnvelope {
            request_id: RequestId(next_id),
            expected_generation: Some(expected_generation),
            supersede_key: Some("cpu_power_limits".to_owned()),
            command: HardwareCommand::SetCpuPowerLimits {
                pl1_watts: cmd.pl1_watts,
                pl2_watts: cmd.pl2_watts,
                tau_seconds: cmd.tau_seconds,
            },
        });
        next_id += 1;
    }

    if cmd.clear_gpu_power_limit {
        envelopes.push(CommandEnvelope {
            request_id: RequestId(next_id),
            expected_generation: Some(expected_generation),
            supersede_key: Some("gpu_power_cap".to_owned()),
            command: HardwareCommand::SetGpuPowerCapWatts(None),
        });
    } else if let Some(watts) = cmd.gpu_power_cap_watts {
        envelopes.push(CommandEnvelope {
            request_id: RequestId(next_id),
            expected_generation: Some(expected_generation),
            supersede_key: Some("gpu_power_cap".to_owned()),
            command: HardwareCommand::SetGpuPowerCapWatts(Some(watts)),
        });
    }

    envelopes
}

/// Summary of executing a `--tune` invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuningExecutionReport {
    pub exit_code: i32,
    pub messages: Vec<String>,
}

/// Executes a `--tune` command deterministically against `HardwareSimulator`
/// for offline CLI validation and simulator mode.
pub fn run_tuning_on_simulator(
    cmd: &TuningCommand,
    sim: &mut HardwareSimulator,
) -> TuningExecutionReport {
    let mut envelopes = build_tuning_envelopes(cmd, sim.generation);
    if envelopes.is_empty() {
        return TuningExecutionReport {
            exit_code: 64,
            messages: vec!["No tuning parameters specified.".to_owned()],
        };
    }

    let mut exit_code = 0;
    let mut messages = Vec::new();
    for env in &mut envelopes {
        env.expected_generation = Some(sim.generation);
        let events = sim.handle_command(env.clone());
        for ev in events {
            if let HardwareEvent::CommandFinished(CommandResult {
                outcome, detail, ..
            }) = ev
            {
                let line = match detail {
                    Some(d) => format!("{outcome:?}: {d}"),
                    None => format!("{outcome:?}"),
                };
                messages.push(line);
                match outcome {
                    CommandOutcome::Applied | CommandOutcome::NoOp => {}
                    CommandOutcome::Rejected => {
                        exit_code = exit_code.max(64);
                    }
                    CommandOutcome::Unsupported | CommandOutcome::TemporarilyUnavailable => {
                        exit_code = exit_code.max(2);
                    }
                    CommandOutcome::Failed | CommandOutcome::PartialFailure => {
                        exit_code = exit_code.max(1);
                    }
                }
            }
        }
    }
    TuningExecutionReport {
        exit_code,
        messages,
    }
}

fn record_outcome(
    outcome: CommandOutcome,
    detail: Option<String>,
    exit_code: &mut i32,
    messages: &mut Vec<String>,
) {
    let line = match detail {
        Some(d) => format!("{outcome:?}: {d}"),
        None => format!("{outcome:?}"),
    };
    messages.push(line);
    match outcome {
        CommandOutcome::Applied | CommandOutcome::NoOp => {}
        CommandOutcome::Rejected => {
            *exit_code = (*exit_code).max(64);
        }
        CommandOutcome::Unsupported | CommandOutcome::TemporarilyUnavailable => {
            *exit_code = (*exit_code).max(2);
        }
        CommandOutcome::Failed | CommandOutcome::PartialFailure => {
            *exit_code = (*exit_code).max(1);
        }
    }
}

/// Executes a `--tune` command against a live or test-backed `HardwareRuntime`.
pub fn run_tuning_on_runtime(
    cmd: &TuningCommand,
    runtime: &mut HardwareRuntime,
) -> TuningExecutionReport {
    let initial_gen = runtime.coordinator().state().generation;
    let mut envelopes = build_tuning_envelopes(cmd, initial_gen);
    if envelopes.is_empty() {
        return TuningExecutionReport {
            exit_code: 64,
            messages: vec!["No tuning parameters specified.".to_owned()],
        };
    }

    let mut exit_code = 0;
    let mut messages = Vec::new();
    for env in &mut envelopes {
        env.expected_generation = Some(runtime.coordinator().state().generation);
        let res = runtime.handle_command(env.clone());
        record_outcome(res.outcome, res.detail, &mut exit_code, &mut messages);
    }
    TuningExecutionReport {
        exit_code,
        messages,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::simulator::SimulatorScenario;

    #[test]
    fn executes_independent_cpu_and_gpu_limits_on_simulator() {
        let mut sim = HardwareSimulator::new(SimulatorScenario::Phn16s71);
        let cmd = TuningCommand {
            pl1_watts: Some(120),
            pl2_watts: Some(60),
            tau_seconds: Some(28),
            gpu_power_cap_watts: Some(95),
            clear_gpu_power_limit: false,
        };
        let report = run_tuning_on_simulator(&cmd, &mut sim);
        assert_eq!(report.exit_code, 0);
        assert_eq!(sim.cpu_pl1_watts, 120);
        assert_eq!(sim.cpu_pl2_watts, 60);
        assert_eq!(sim.gpu_power_cap_watts, Some(95));
    }

    #[test]
    fn returns_nonzero_when_dgpu_is_asleep() {
        let mut sim = HardwareSimulator::new(SimulatorScenario::SleepingDgpu);
        let cmd = TuningCommand {
            pl1_watts: None,
            pl2_watts: None,
            tau_seconds: None,
            gpu_power_cap_watts: Some(95),
            clear_gpu_power_limit: false,
        };
        // On battery, the sleeping dGPU still hits the passive D3 guard without waking.
        let report = run_tuning_on_simulator(&cmd, &mut sim);
        assert_eq!(report.exit_code, 2);
        assert!(report.messages[0].contains("asleep"));
        assert_eq!(sim.gpu_power_cap_watts, None);
        assert_eq!(sim.dgpu_wake_count, 0);

        // Reconnecting AC while Eco stays selected reaches the passive D3 guard.
        sim.power_source = preysense_contracts::PowerSourceKind::Ac;
        let report = run_tuning_on_simulator(&cmd, &mut sim);
        assert_eq!(report.exit_code, 2);
        assert_eq!(sim.dgpu_wake_count, 0);
    }

    #[test]
    fn empty_tuning_command_returns_usage_error() {
        let mut sim = HardwareSimulator::new(SimulatorScenario::Phn16s71);
        let cmd = TuningCommand {
            pl1_watts: None,
            pl2_watts: None,
            tau_seconds: None,
            gpu_power_cap_watts: None,
            clear_gpu_power_limit: false,
        };
        let report = run_tuning_on_simulator(&cmd, &mut sim);
        assert_eq!(report.exit_code, 64);
        assert_eq!(report.messages, vec!["No tuning parameters specified."]);
    }

    #[test]
    fn clears_gpu_power_limit_on_simulator() {
        let mut sim = HardwareSimulator::new(SimulatorScenario::Phn16s71);
        sim.gpu_power_cap_watts = Some(115);
        let cmd = TuningCommand {
            pl1_watts: None,
            pl2_watts: None,
            tau_seconds: None,
            gpu_power_cap_watts: None,
            clear_gpu_power_limit: true,
        };
        let report = run_tuning_on_simulator(&cmd, &mut sim);
        assert_eq!(report.exit_code, 0);
        assert_eq!(sim.gpu_power_cap_watts, None);
    }
}
