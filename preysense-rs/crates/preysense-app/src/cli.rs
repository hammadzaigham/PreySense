//! Command-line parsing matching `PreySense.Frontend/Services/TuningCommand.cs`,
//! `App.xaml.cs` startup switches, and `ExperimentalBuild.cs`.

use std::collections::HashSet;

pub const SINGLE_INSTANCE_MUTEX_NAME: &str = "PreySenseApp_Unique_System_Mutex_999";
pub const SHOW_APP_EVENT_NAME: &str = "PreySense_Show_App_Event";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuningCommand {
    pub pl1_watts: Option<u32>,
    pub pl2_watts: Option<u32>,
    pub tau_seconds: Option<u32>,
    pub gpu_power_cap_watts: Option<u32>,
    pub clear_gpu_power_limit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupAction {
    RunApp { start_minimized: bool },
    Help,
    Version,
    Tune(TuningCommand),
    InvalidTune,
    Diagnostic(DiagnosticCommand),
    UnsupportedExperimentalDiagnostic(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticCommand {
    DiagnoseGpuPower,
    DiagnoseWmiFans,
    ValidateCompassEc,
    RecoverCompassEc { recovery_path: String },
    ValidateMacanEc,
    ZpcDiagnostic { args: Vec<String> },
}

pub fn is_help_flag(arg: &str) -> bool {
    arg.eq_ignore_ascii_case("--help") || arg.eq_ignore_ascii_case("-h") || arg == "-?"
}

pub fn is_version_flag(arg: &str) -> bool {
    arg.eq_ignore_ascii_case("--version")
}

pub fn is_minimized_arg(arg: &str) -> bool {
    arg.eq_ignore_ascii_case("--minimized")
        || arg.eq_ignore_ascii_case("-minimized")
        || arg.eq_ignore_ascii_case("-hidden")
        || arg.eq_ignore_ascii_case("--hidden")
        || arg.eq_ignore_ascii_case("/minimized")
        || arg.eq_ignore_ascii_case("/hidden")
        || arg.eq_ignore_ascii_case("--tray")
}

pub const ZPC_VALIDATE_FLAG: &str = "--validate-zpc-fan-write";
pub const ZPC_RECOVER_FLAG: &str = "--recover-zpc-fan-write";
pub const ZPC_DIAGNOSE_ACTP_FLAG: &str = "--diagnose-zpc-actp";
pub const ZPC_VALIDATE_ACTP_WRITE_FLAG: &str = "--validate-zpc-actp-write";
pub const ZPC_APPLY_ACTP_DOWNSHIFT_FLAG: &str = "--apply-zpc-actp-downshift";
pub const ZPC_RECOVER_ACTP_WRITE_FLAG: &str = "--recover-zpc-actp-write";
pub const MACAN_VALIDATE_ACTP_FLAG: &str = "--validate-macan-actp-write";
pub const MACAN_RECOVER_ACTP_FLAG: &str = "--recover-macan-actp-write";
pub const CONFIRM_EXPERIMENTAL_WRITE_FLAG: &str = "--confirm-experimental-write";
pub const CONFIRM_MACAN_BARREL_FLAG: &str = "--confirm-factory-barrel-330w-or-higher";

pub fn is_actp_write_command(cmd: &str) -> bool {
    let lower = cmd.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        ZPC_VALIDATE_ACTP_WRITE_FLAG
            | ZPC_APPLY_ACTP_DOWNSHIFT_FLAG
            | ZPC_RECOVER_ACTP_WRITE_FLAG
            | MACAN_VALIDATE_ACTP_FLAG
            | MACAN_RECOVER_ACTP_FLAG
    )
}

pub fn is_diagnostic_command(cmd: &str) -> bool {
    let lower = cmd.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "--diagnose-gpu-power"
            | "--diagnose-wmi-fans"
            | "--validate-compass-ec"
            | "--recover-compass-ec"
            | "--validate-macan-ec"
            | ZPC_VALIDATE_FLAG
            | ZPC_RECOVER_FLAG
            | ZPC_DIAGNOSE_ACTP_FLAG
    ) || is_actp_write_command(&lower)
}

pub fn parse_tuning_command(args: &[String]) -> Option<TuningCommand> {
    if args.len() < 2 || !args[0].eq_ignore_ascii_case("--tune") {
        return None;
    }

    let mut pl1 = None;
    let mut pl2 = None;
    let mut tau = None;
    let mut gpu_cap = None;
    let mut clear_gpu_cap = false;
    let mut seen: HashSet<String> = HashSet::new();

    let mut index = 1usize;
    while index < args.len() {
        let raw = &args[index];
        let (option, inline_value) = match raw.find('=') {
            Some(eq) if eq > 0 => (&raw[..eq], Some(&raw[eq + 1..])),
            _ => (raw.as_str(), None),
        };
        let normalized = option.to_ascii_lowercase();
        if normalized == "--clear-gpu-power-limit" {
            if inline_value.is_some() || !seen.insert("gpu-limit".to_string()) {
                return None;
            }
            clear_gpu_cap = true;
            index += 1;
            continue;
        }

        let canonical_key = if normalized == "--gpu-power-limit" {
            "gpu-limit".to_string()
        } else {
            normalized.clone()
        };
        if !seen.insert(canonical_key) {
            return None;
        }

        let value = match inline_value {
            Some(v) => v,
            None => {
                if index + 1 >= args.len() {
                    return None;
                }
                index += 1;
                args[index].as_str()
            }
        };

        if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let number: u32 = value.parse().ok()?;

        match normalized.as_str() {
            "--pl1" if (5..=250).contains(&number) => pl1 = Some(number),
            "--pl2" if (5..=250).contains(&number) => pl2 = Some(number),
            "--tau" if number <= 449 => tau = Some(number),
            "--gpu-power-limit" if (5..=999).contains(&number) => gpu_cap = Some(number),
            _ => return None,
        }
        index += 1;
    }

    if pl1.is_none() && pl2.is_none() && tau.is_none() && gpu_cap.is_none() && !clear_gpu_cap {
        return None;
    }

    Some(TuningCommand {
        pl1_watts: pl1,
        pl2_watts: pl2,
        tau_seconds: tau,
        gpu_power_cap_watts: gpu_cap,
        clear_gpu_power_limit: clear_gpu_cap,
    })
}

pub fn parse_startup_args(args: &[String], experimental_enabled: bool) -> StartupAction {
    if let Some(first) = args.first() {
        let lower = first.to_ascii_lowercase();
        if is_diagnostic_command(&lower) {
            if !experimental_enabled && !is_actp_write_command(&lower) {
                return StartupAction::UnsupportedExperimentalDiagnostic(first.clone());
            }
            return match lower.as_str() {
                "--diagnose-gpu-power" => {
                    StartupAction::Diagnostic(DiagnosticCommand::DiagnoseGpuPower)
                }
                "--diagnose-wmi-fans" => {
                    StartupAction::Diagnostic(DiagnosticCommand::DiagnoseWmiFans)
                }
                "--validate-compass-ec" => {
                    StartupAction::Diagnostic(DiagnosticCommand::ValidateCompassEc)
                }
                "--recover-compass-ec" if args.len() == 3 && args[1] == "--consent" => {
                    StartupAction::Diagnostic(DiagnosticCommand::RecoverCompassEc {
                        recovery_path: args[2].clone(),
                    })
                }
                "--validate-macan-ec" => {
                    StartupAction::Diagnostic(DiagnosticCommand::ValidateMacanEc)
                }
                _ => StartupAction::Diagnostic(DiagnosticCommand::ZpcDiagnostic {
                    args: args.to_vec(),
                }),
            };
        }

        if args.len() == 1 && is_help_flag(first) {
            return StartupAction::Help;
        }
        if args.len() == 1 && is_version_flag(first) {
            return StartupAction::Version;
        }
        if first.eq_ignore_ascii_case("--tune") {
            if args.iter().skip(1).any(|a| is_help_flag(a)) {
                return StartupAction::Help;
            }
            return match parse_tuning_command(args) {
                Some(cmd) => StartupAction::Tune(cmd),
                None => StartupAction::InvalidTune,
            };
        }
    }

    let start_minimized = args.iter().any(|a| is_minimized_arg(a));
    StartupAction::RunApp { start_minimized }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| (*x).to_string()).collect()
    }

    #[test]
    fn parses_valid_tuning_command() {
        let cmd = parse_tuning_command(&s(&["--tune", "--pl1", "45", "--pl2=65", "--tau", "28"]))
            .expect("should parse");
        assert_eq!(cmd.pl1_watts, Some(45));
        assert_eq!(cmd.pl2_watts, Some(65));
        assert_eq!(cmd.tau_seconds, Some(28));
        assert_eq!(cmd.gpu_power_cap_watts, None);
        assert!(!cmd.clear_gpu_power_limit);
    }

    #[test]
    fn allows_independent_pl1_and_pl2_within_5_to_250w() {
        let cmd = parse_tuning_command(&s(&["--tune", "--pl1", "120", "--pl2", "60"]))
            .expect("independent PL2 < PL1 must parse");
        assert_eq!(cmd.pl1_watts, Some(120));
        assert_eq!(cmd.pl2_watts, Some(60));
        assert!(parse_tuning_command(&s(&["--tune", "--pl1", "250", "--pl2", "5"])).is_some());
    }

    #[test]
    fn rejects_invalid_or_conflicting_tuning_commands() {
        assert!(parse_tuning_command(&s(&["--tune", "--pl1", "4"])).is_none());
        assert!(parse_tuning_command(&s(&["--tune", "--pl1", "251"])).is_none());
        assert!(parse_tuning_command(&s(&["--tune", "--pl2", "251"])).is_none());
        assert!(parse_tuning_command(&s(&["--tune", "--tau", "450"])).is_none());
        assert!(
            parse_tuning_command(&s(&[
                "--tune",
                "--gpu-power-limit",
                "100",
                "--clear-gpu-power-limit"
            ]))
            .is_none()
        );
        assert!(parse_tuning_command(&s(&["--tune", "--pl1", "+45"])).is_none());
        assert!(parse_tuning_command(&s(&["--tune"])).is_none());
    }

    #[test]
    fn handles_minimized_help_version_and_experimental_gates() {
        assert_eq!(
            parse_startup_args(&s(&["--minimized"]), false),
            StartupAction::RunApp {
                start_minimized: true
            }
        );
        assert_eq!(
            parse_startup_args(&s(&["--tray"]), false),
            StartupAction::RunApp {
                start_minimized: true
            }
        );
        assert_eq!(parse_startup_args(&s(&["-h"]), false), StartupAction::Help);
        assert_eq!(
            parse_startup_args(&s(&["--version"]), false),
            StartupAction::Version
        );
        assert_eq!(
            parse_startup_args(&s(&["--diagnose-gpu-power"]), false),
            StartupAction::UnsupportedExperimentalDiagnostic("--diagnose-gpu-power".to_string())
        );
        assert_eq!(
            parse_startup_args(&s(&["--diagnose-gpu-power"]), true),
            StartupAction::Diagnostic(DiagnosticCommand::DiagnoseGpuPower)
        );
    }
}
