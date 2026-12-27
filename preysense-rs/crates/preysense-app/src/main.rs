//! PreySense native Windows composition root, tray host, lifecycle coordinator,
//! and all 23 window/dialog surfaces (`MainWindow` + 22 `Views/`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

pub mod app_host;
pub mod app_state;
pub mod automation_ids;
pub mod battery_view_state;
pub mod cli;
pub mod controller_input;
pub mod crash_report;
pub mod dashboard_view_state;
pub mod diagnostic_sanitizer;
pub mod diagnostics_view_state;
pub mod dwm_bounds;
pub mod fan_editor_state;
pub mod formatting;
pub mod game_config_state;
pub mod game_library_view_state;
pub mod game_session_guard;
pub mod hotkey_capture;
pub mod hotkey_codes;
pub mod lighting_device_state;
pub mod lighting_editor_state;
pub mod manual_mode_scheduler;
pub mod markdown_notes;
pub mod mode_toast_state;
pub mod navigation_focus;
pub mod overlay_settings_state;
pub mod personalization_state;
pub mod services;
pub mod slider_debounce;
pub mod startup_task;
pub mod theme_choices;
pub mod throttle_reasons;
pub mod tray_host;
pub mod tray_model;
pub mod tuning_view_state;
pub mod update_policy;
pub mod views;
pub mod views_hw;
pub mod visibility;
pub mod window_coordinator;
pub mod window_host_manager;
pub mod window_specs;

/// Embedded canonical Predator Neo logo SVG (`PreySense.Frontend/Assets/predator_neo_logo.svg`).
pub const PREDATOR_NEO_LOGO_SVG: &str =
    include_str!(concat!(env!("OUT_DIR"), "/predator_neo_logo.svg"));

/// Embedded canonical application icon (`PreySense.Frontend/appicon.ico`).
pub const APP_ICON_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/appicon.ico"));

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let (args, simulate) = app_host::extract_simulate_flag(&raw_args);
    let action = cli::parse_startup_args(&args, cfg!(feature = "experimental"));
    match action {
        cli::StartupAction::Version => {
            println!("PreySense {}", preysense_defs::APP_VERSION);
        }
        cli::StartupAction::Help => {
            println!(
                "PreySense {} — native Windows hardware and gaming utility\n\
                 Usage: PreySense.exe [--minimized] [--simulate=<scenario>] [--version] [--help]\n\
                 \x20      PreySense.exe --tune [--simulate=<scenario>] [--pl1 W] [--pl2 W] [--tau S] [--gpu-power-limit W | --clear-gpu-power-limit]",
                preysense_defs::APP_VERSION
            );
        }
        cli::StartupAction::InvalidTune => {
            eprintln!("Invalid --tune arguments.");
            std::process::exit(64);
        }
        cli::StartupAction::UnsupportedExperimentalDiagnostic(flag) => {
            eprintln!("Use the experimental executable for diagnostic command {flag}.");
            std::process::exit(64);
        }
        cli::StartupAction::Tune(cmd) => {
            let report = if let Some(scenario) = simulate {
                let mut sim = services::simulator::HardwareSimulator::new(scenario);
                services::cli_runner::run_tuning_on_simulator(&cmd, &mut sim)
            } else {
                let id = services::acer_model::read_live_identity();
                let mut cfg = preysense_core::hardware_runtime::HardwareRuntimeConfig::new(
                    id.product_name,
                    std::sync::Arc::new(preysense_contracts::SystemClock::new()),
                );
                if !id.board_product.trim().is_empty() {
                    cfg.board_product = Some(id.board_product);
                }
                if !id.bios_version.trim().is_empty() {
                    cfg.bios_version = Some(id.bios_version);
                }
                if !id.ec_version.trim().is_empty() {
                    cfg.ec_version = Some(id.ec_version);
                }
                let mut subsystems =
                    preysense_core::hardware_runtime::RuntimeSubsystems::production_lazy(&cfg);
                subsystems.wmi_session_factory = Some(Box::new(|| {
                    Ok(Box::new(
                        preysense_core::hardware_runtime::ThreadedMtaWmiSession::acer_wmi(),
                    ))
                }));
                let (mut runtime, _events) =
                    preysense_core::hardware_runtime::HardwareRuntimeFactory::open_with_subsystems(
                        cfg, subsystems,
                    );
                services::cli_runner::run_tuning_on_runtime(&cmd, &mut runtime)
            };
            for line in report.messages {
                println!("{line}");
            }
            if report.exit_code != 0 {
                std::process::exit(report.exit_code);
            }
        }
        cli::StartupAction::Diagnostic(_) => {
            eprintln!(
                "Diagnostic and Probe commands live in Acer-Firmware-Archive (see docs/diagnostic-distribution.md)."
            );
            std::process::exit(2);
        }
        cli::StartupAction::RunApp { start_minimized } => {
            let opts = app_host::AppHostOptions::for_current_exe(start_minimized, simulate);
            let code = app_host::run_native_app(opts);
            if code != 0 {
                std::process::exit(code);
            }
        }
    }
}
