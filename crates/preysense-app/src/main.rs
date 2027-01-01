//! PreySense native Windows composition root, tray host, lifecycle coordinator,
//! and all 23 window/dialog surfaces (`MainWindow` + 22 `Views/`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent_transport;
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
pub mod game_tuning;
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
    if raw_args.iter().any(|arg| arg == "--agent") {
        std::process::exit(app_host::agent::run_cli(&raw_args));
    }
    let (args, simulate) = match app_host::extract_simulate_flag_checked(&raw_args) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(64);
        }
    };
    let (args, config_override, log_dir_override) = cli::extract_path_overrides(&args);
    let make_opts = |start_minimized: bool| {
        let mut opts = app_host::AppHostOptions::for_current_exe(start_minimized, simulate);
        if let Some(cfg_path) = &config_override {
            opts.config_path = std::path::PathBuf::from(cfg_path);
        }
        if let Some(dir) = &log_dir_override {
            opts.log_dir = Some(std::path::PathBuf::from(dir));
        }
        opts
    };
    let action = cli::parse_startup_args(&args, cfg!(feature = "experimental"));
    match action {
        cli::StartupAction::Version => {
            println!("PreySense {}", preysense_defs::APP_VERSION);
        }
        cli::StartupAction::Help => {
            println!(
                "PreySense {} — native Windows hardware and gaming utility\n\
                 Usage: PreySense.exe [--minimized] [--open=<surface>] [--trace-actions] [--config=<path>] [--log-dir=<dir>] [--simulate=<scenario>]\n\
                 \x20      PreySense.exe --selftest | --dump-state | --dump-ui-tree=<surface|all> | --render-bmp=<surface|all> --out=<dir>\n\
                 \x20      PreySense.exe --dump-layout=<surface|all> | --validate-layout=<surface|all> | --debug-layout[=<surface|all>] [--dpi=96|120|144|192]\n\
                 \x20      PreySense.exe --tune [--simulate=<scenario>] [--pl1 W] [--pl2 W] [--tau S] [--gpu-power-limit W | --clear-gpu-power-limit]\n\
                 \x20      PreySense.exe --agent help | status | overlay | sample | settings | fans | set ...\n\
                 \x20      PreySense.exe --version | --help",
                preysense_defs::APP_VERSION
            );
        }
        cli::StartupAction::SelfTest => {
            let (code, report) = services::agent_tools::run_selftest(simulate);
            println!(
                "{}",
                serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string())
            );
            if code != 0 {
                std::process::exit(code);
            }
        }
        cli::StartupAction::DumpState => {
            let report = services::agent_tools::build_redacted_state_json(&make_opts(true));
            let ok = report
                .get("ok")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            println!(
                "{}",
                serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string())
            );
            if !ok {
                std::process::exit(1);
            }
        }
        cli::StartupAction::DumpUiTree { target } => {
            match services::agent_tools::build_ui_tree_json(&make_opts(true), &target) {
                Ok(report) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report)
                            .unwrap_or_else(|_| report.to_string())
                    );
                }
                Err(err) => {
                    eprintln!("{err}");
                    std::process::exit(64);
                }
            }
        }
        cli::StartupAction::DumpLayout { target, dpi } => {
            match services::agent_tools::build_layout_report_json(
                &make_opts(true),
                &target,
                dpi,
                false,
            ) {
                Ok(report) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report)
                            .unwrap_or_else(|_| report.to_string())
                    );
                }
                Err(err) => {
                    eprintln!("{err}");
                    std::process::exit(64);
                }
            }
        }
        cli::StartupAction::ValidateLayout { target, dpi } => {
            match services::agent_tools::build_layout_report_json(
                &make_opts(true),
                &target,
                dpi,
                true,
            ) {
                Ok(report) => {
                    let ok = report
                        .get("ok")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report)
                            .unwrap_or_else(|_| report.to_string())
                    );
                    if !ok {
                        std::process::exit(1);
                    }
                }
                Err(err) => {
                    eprintln!("{err}");
                    std::process::exit(64);
                }
            }
        }
        cli::StartupAction::DebugLayout { target, dpi } => {
            // Enable opt-in D2D1_DEBUG_LEVEL_INFORMATION for diagnostic/debug builds.
            if std::env::var_os("PREYSENSE_D2D_DEBUG").is_none() {
                // SAFETY: Single-threaded startup before spawning worker threads.
                unsafe {
                    std::env::set_var("PREYSENSE_D2D_DEBUG", "1");
                }
            }
            match services::agent_tools::build_layout_report_json(
                &make_opts(true),
                &target,
                dpi,
                true,
            ) {
                Ok(report) => {
                    let ok = report
                        .get("ok")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report)
                            .unwrap_or_else(|_| report.to_string())
                    );
                    if !ok {
                        std::process::exit(1);
                    }
                }
                Err(err) => {
                    eprintln!("{err}");
                    std::process::exit(64);
                }
            }
        }
        cli::StartupAction::RenderBmp { target, out_dir } => {
            let dir = std::path::PathBuf::from(
                out_dir.unwrap_or_else(|| ".artifacts/dev/render-bmp".to_owned()),
            );
            match services::agent_tools::render_surfaces_bmp(&make_opts(true), &target, &dir) {
                Ok(report) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report)
                            .unwrap_or_else(|_| report.to_string())
                    );
                }
                Err(err) => {
                    eprintln!("{err}");
                    std::process::exit(1);
                }
            }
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
                let id = services::acer_model::cached_identity().clone();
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
                if cmd.pl1_watts.is_some() || cmd.pl2_watts.is_some() || cmd.tau_seconds.is_some() {
                    match std::fs::read_to_string(make_opts(true).config_path) {
                        Ok(text) => match preysense_config::schema::parse_config_str(&text) {
                            Ok(saved) => {
                                services::factory_limits::apply_static_floors(&mut cfg, &saved)
                            }
                            Err(_) => {
                                eprintln!(
                                    "Invalid PreySense configuration. CPU limits were left unchanged."
                                );
                                std::process::exit(1);
                            }
                        },
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(_) => {
                            eprintln!(
                                "Cannot read PreySense configuration. CPU limits were left unchanged."
                            );
                            std::process::exit(1);
                        }
                    }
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
        cli::StartupAction::RunApp {
            start_minimized,
            open_surface,
            trace_actions,
        } => {
            let parsed_surface = match open_surface {
                Some(ref raw) => match services::agent_tools::parse_surface_name(raw) {
                    Some(id) => Some(id),
                    None => {
                        eprintln!("Unknown --open surface '{raw}'.");
                        std::process::exit(64);
                    }
                },
                None => None,
            };
            let opts = make_opts(start_minimized);
            let code = app_host::run_native_app_with_options(opts, parsed_surface, trace_actions);
            if code != 0 {
                std::process::exit(code);
            }
        }
    }
}
