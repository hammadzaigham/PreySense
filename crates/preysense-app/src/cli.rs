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
    RunApp {
        start_minimized: bool,
        open_surface: Option<String>,
        trace_actions: bool,
    },
    Help,
    Version,
    SelfTest,
    DumpState,
    DumpUiTree {
        target: String,
    },
    DumpLayout {
        target: String,
        dpi: u32,
    },
    ValidateLayout {
        target: String,
        dpi: u32,
    },
    DebugLayout {
        target: String,
        dpi: u32,
    },
    RenderBmp {
        target: String,
        out_dir: Option<String>,
    },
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
        if args.iter().any(|a| a.eq_ignore_ascii_case("--selftest")) {
            return StartupAction::SelfTest;
        }
        if args.iter().any(|a| a.eq_ignore_ascii_case("--dump-state")) {
            return StartupAction::DumpState;
        }
        if let Some(target) = find_flag_value(args, "--dump-ui-tree") {
            return StartupAction::DumpUiTree { target };
        }
        if let Some(target) = find_flag_value(args, "--dump-layout") {
            return StartupAction::DumpLayout {
                target,
                dpi: parse_layout_dpi(args),
            };
        }
        if let Some(target) = find_flag_value(args, "--validate-layout") {
            return StartupAction::ValidateLayout {
                target,
                dpi: parse_layout_dpi(args),
            };
        }
        if args.iter().any(|a| {
            a.eq_ignore_ascii_case("--debug-layout")
                || a.to_ascii_lowercase().starts_with("--debug-layout=")
        }) {
            let target = find_flag_value(args, "--debug-layout").unwrap_or_else(|| "all".to_owned());
            return StartupAction::DebugLayout {
                target,
                dpi: parse_layout_dpi(args),
            };
        }
        if let Some(target) = find_flag_value(args, "--render-bmp") {
            return StartupAction::RenderBmp {
                target,
                out_dir: find_flag_value(args, "--out"),
            };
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
    let open_surface = find_flag_value(args, "--open");
    let trace_actions = args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("--trace-actions"));
    StartupAction::RunApp {
        start_minimized,
        open_surface,
        trace_actions,
    }
}

/// Extracts `--flag=value` or `--flag value` (case-insensitive) from `args`.
fn parse_layout_dpi(args: &[String]) -> u32 {
    find_flag_value(args, "--dpi")
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|&d| matches!(d, 96 | 120 | 144 | 168 | 192))
        .unwrap_or(96)
}

pub fn find_flag_value(args: &[String], flag: &str) -> Option<String> {
    let prefix = format!("{flag}=");
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a.len() >= prefix.len() && a[..prefix.len()].eq_ignore_ascii_case(&prefix) {
            let val = a[prefix.len()..].trim();
            return (!val.is_empty()).then(|| val.to_owned());
        }
        if a.eq_ignore_ascii_case(flag)
            && let Some(next) = args.get(i + 1)
        {
            let val = next.trim();
            return (!val.is_empty() && !val.starts_with("--")).then(|| val.to_owned());
        }
        i += 1;
    }
    None
}

/// Strips `--config=<path>` and `--log-dir=<path>` overrides for isolated test runs.
pub fn extract_path_overrides(args: &[String]) -> (Vec<String>, Option<String>, Option<String>) {
    let mut rest = Vec::with_capacity(args.len());
    let mut config_path = None;
    let mut log_dir = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some(rest_val) = a
            .get(.."--config=".len())
            .filter(|p| p.eq_ignore_ascii_case("--config="))
            .map(|_| &a["--config=".len()..])
        {
            if !rest_val.trim().is_empty() {
                config_path = Some(rest_val.trim().to_owned());
            }
            i += 1;
            continue;
        }
        if a.eq_ignore_ascii_case("--config")
            && let Some(next) = args.get(i + 1)
        {
            if !next.trim().is_empty() {
                config_path = Some(next.trim().to_owned());
            }
            i += 2;
            continue;
        }
        if let Some(rest_val) = a
            .get(.."--log-dir=".len())
            .filter(|p| p.eq_ignore_ascii_case("--log-dir="))
            .map(|_| &a["--log-dir=".len()..])
        {
            if !rest_val.trim().is_empty() {
                log_dir = Some(rest_val.trim().to_owned());
            }
            i += 1;
            continue;
        }
        if a.eq_ignore_ascii_case("--log-dir")
            && let Some(next) = args.get(i + 1)
        {
            if !next.trim().is_empty() {
                log_dir = Some(next.trim().to_owned());
            }
            i += 2;
            continue;
        }
        rest.push(a.clone());
        i += 1;
    }
    (rest, config_path, log_dir)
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
                start_minimized: true,
                open_surface: None,
                trace_actions: false,
            }
        );
        assert_eq!(
            parse_startup_args(&s(&["--tray"]), false),
            StartupAction::RunApp {
                start_minimized: true,
                open_surface: None,
                trace_actions: false,
            }
        );
        assert_eq!(
            parse_startup_args(&s(&["--open=Battery", "--trace-actions"]), false),
            StartupAction::RunApp {
                start_minimized: false,
                open_surface: Some("Battery".to_string()),
                trace_actions: true,
            }
        );
        assert_eq!(
            parse_startup_args(&s(&["--dump-ui-tree=Dashboard"]), false),
            StartupAction::DumpUiTree {
                target: "Dashboard".to_string()
            }
        );
        assert_eq!(
            parse_startup_args(&s(&["--selftest"]), false),
            StartupAction::SelfTest
        );
        assert_eq!(
            extract_path_overrides(&s(&[
                "--config=C:\\tmp\\a.json",
                "--log-dir",
                "C:\\tmp",
                "--open=Fans"
            ])),
            (
                s(&["--open=Fans"]),
                Some("C:\\tmp\\a.json".to_string()),
                Some("C:\\tmp".to_string()),
            )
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

    #[test]
    fn parses_layout_and_dpi_flags() {
        assert_eq!(
            parse_startup_args(&s(&["--dump-layout=OverlaySettings", "--dpi=144"]), false),
            StartupAction::DumpLayout {
                target: "OverlaySettings".to_string(),
                dpi: 144,
            }
        );
        assert_eq!(
            parse_startup_args(&s(&["--validate-layout", "all", "--dpi=999"]), false),
            StartupAction::ValidateLayout {
                target: "all".to_string(),
                dpi: 96,
            }
        );
        assert_eq!(
            parse_startup_args(&s(&["--debug-layout"]), false),
            StartupAction::DebugLayout {
                target: "all".to_string(),
                dpi: 96,
            }
        );
        assert_eq!(
            parse_startup_args(
                &s(&["--debug-layout", "--dpi=144", "--simulate=phn16s-71"]),
                false
            ),
            StartupAction::DebugLayout {
                target: "all".to_string(),
                dpi: 144,
            }
        );
        assert_eq!(
            parse_startup_args(&s(&["--debug-layout=Games", "--dpi", "192"]), false),
            StartupAction::DebugLayout {
                target: "Games".to_string(),
                dpi: 192,
            }
        );
    }
}
