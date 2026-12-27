//! Production native Win32 composition root uniting:
//! - `SingleInstanceGuard` + `WakeListenerHandle`
//! - `ConfigSession` (`SchemaVersion = 5` sparse persistence + `CoalescedSaver`)
//! - `AppLogSession` (lazy bounded `preysense.log` + unwind-preserving panic hook)
//! - `OverlayServiceBridge` (lazy independent D2D HUD + ETW FPS)
//! - `TrayHost` (`HWND_MESSAGE` tray-only host with zero graphics resources)
//! - `NativeViewWindow<DashboardView>` (lazy D2D dashboard created only on show,
//!   released immediately on hide/close)
//! - Optional `HardwareSimulator` (`--simulate=<scenario>`) for safe hardware-free runs.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use preysense_config::schema::ConfigurationStore;
use preysense_contracts::{
    ApplicationTheme, HardwareCommand, HardwareEvent, PowerMode, PowerSourceKind, RequestId,
};
use preysense_i18n::Locale;
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, TranslateMessage,
};
use preysense_ui::dpi::enable_per_monitor_v2_dpi_awareness;
use preysense_ui::theme::ThemeTokens;
use preysense_ui::window::is_glass_backdrop_supported;

use crate::app_state::AppState;
use crate::cli::SHOW_APP_EVENT_NAME;
use crate::crash_report::format_startup_failure_report;
use crate::services::app_logger::AppLogSession;
use crate::services::config_sync::{
    apply_config_to_app_state, portable_config_path_for_exe, sync_app_state_to_config,
};
use crate::services::overlay_bridge::OverlayServiceBridge;
use crate::services::simulator::{HardwareSimulator, SimulatorScenario};
use crate::tray_host::{
    SessionPowerEvent, SingleInstanceGuard, TrayEvent, TrayHost, TrayHostConfig,
};
use crate::views::common::{NativeViewWindow, ViewAction, ViewContext};
use crate::views::dashboard::{BatteryCardState, DashboardSnapshot, DashboardView};
use crate::window_specs::WindowSurfaceId;

/// Startup parameters resolved from CLI flags.
#[derive(Debug, Clone)]
pub struct AppHostOptions {
    pub start_minimized: bool,
    pub simulate: Option<SimulatorScenario>,
    pub config_path: PathBuf,
    pub log_dir: Option<PathBuf>,
}

impl AppHostOptions {
    pub fn for_current_exe(start_minimized: bool, simulate: Option<SimulatorScenario>) -> Self {
        let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("PreySense.exe"));
        let config_path = portable_config_path_for_exe(&exe_path);
        Self {
            start_minimized,
            simulate,
            config_path,
            log_dir: None,
        }
    }
}

/// Parses `--simulate=<scenario>` or `--simulate <scenario>` from raw CLI args,
/// returning `(remaining_args, optional_scenario)`.
pub fn extract_simulate_flag(args: &[String]) -> (Vec<String>, Option<SimulatorScenario>) {
    let mut rest = Vec::with_capacity(args.len());
    let mut scenario = None;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if let Some(val) = arg.strip_prefix("--simulate=") {
            scenario = SimulatorScenario::parse_cli(val);
            i += 1;
            continue;
        }
        if arg.eq_ignore_ascii_case("--simulate") && i + 1 < args.len() {
            scenario = SimulatorScenario::parse_cli(&args[i + 1]);
            i += 2;
            continue;
        }
        rest.push(arg.clone());
        i += 1;
    }
    (rest, scenario)
}

fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos().min(u128::from(u64::MAX)) as u64)
}

fn parse_locale(code: &str) -> Locale {
    match code.trim().to_ascii_lowercase().as_str() {
        "zh-cn" => Locale::ZhCn,
        "zh-tw" => Locale::ZhTw,
        "hi-in" => Locale::HiIn,
        "es-es" => Locale::EsEs,
        "fr-fr" => Locale::FrFr,
        "tr-tr" => Locale::TrTr,
        _ => Locale::EnUs,
    }
}

fn build_dashboard_snapshot(state: &AppState) -> DashboardSnapshot {
    let snap = state.latest_telemetry.as_ref();
    let battery_state = match state.power_source {
        PowerSourceKind::Ac => {
            if snap
                .and_then(|s| s.battery.power_watts.value)
                .is_some_and(|w| w > 0.5)
            {
                BatteryCardState::Charging
            } else if snap
                .and_then(|s| s.battery.power_watts.value)
                .is_some_and(|w| w < -0.5)
            {
                BatteryCardState::DischargingOnAc
            } else {
                BatteryCardState::Idle
            }
        }
        PowerSourceKind::Battery => BatteryCardState::Discharging,
        PowerSourceKind::Unknown => BatteryCardState::Unavailable,
    };
    DashboardSnapshot {
        active_mode: state.active_mode,
        supported_modes: PowerMode::ALL.to_vec(),
        available_modes: if state.power_source == PowerSourceKind::Battery {
            vec![PowerMode::Eco, PowerMode::Quiet, PowerMode::Balanced]
        } else {
            PowerMode::ALL.to_vec()
        },
        cpu_temp_c: snap.and_then(|s| s.cpu.temp_celsius.value).map(f64::from),
        cpu_rpm: snap.and_then(|s| s.fans.cpu_rpm.value),
        gpu_temp_c: snap.and_then(|s| s.gpu.temp_celsius.value).map(f64::from),
        gpu_rpm: snap.and_then(|s| s.fans.gpu_rpm.value),
        battery_percent: snap
            .and_then(|s| s.battery.percent.value)
            .map(|v| v.clamp(0.0, 100.0).round() as u8),
        battery_power_watts: snap
            .and_then(|s| s.battery.power_watts.value)
            .map(f64::from),
        power_source: state.power_source,
        battery_state,
        temperature_unit: state.temperature_unit,
        update_available: state.update_available,
        ..DashboardSnapshot::default()
    }
}

/// Core runtime state shared by headless tests and the live Win32 message loop.
pub struct AppRuntimeCore {
    pub store: Arc<ConfigurationStore>,
    pub log: AppLogSession,
    pub overlay: OverlayServiceBridge,
    pub state: AppState,
    pub simulator: Option<HardwareSimulator>,
    pub locale: Locale,
    dashboard: Option<NativeViewWindow<DashboardView>>,
    shut_down: bool,
}

impl std::fmt::Debug for AppRuntimeCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppRuntimeCore")
            .field("active_mode", &self.state.active_mode)
            .field("locale", &self.locale)
            .field("has_dashboard", &self.dashboard.is_some())
            .field("overlay_allocated", &self.overlay.is_allocated())
            .field("has_simulator", &self.simulator.is_some())
            .finish()
    }
}

impl AppRuntimeCore {
    /// Initializes config, lazy logger, dormant overlay, and optional simulator.
    /// Creates ZERO windows, renderers, graphics devices, or ETW sessions.
    pub fn open(options: &AppHostOptions) -> Result<Self, String> {
        let log = match &options.log_dir {
            Some(dir) => AppLogSession::in_dir(dir, false),
            None => AppLogSession::beside_exe(false),
        };
        let (store, migration_report) =
            ConfigurationStore::open(&options.config_path).map_err(|err| {
                let log_path = log.active_log_path();
                let (entry, dialog) = format_startup_failure_report(
                    preysense_defs::BASELINE_VERSION,
                    "ConfigError",
                    &err.to_string(),
                    std::env::consts::OS,
                    &log_path,
                );
                log.logger().critical(&entry);
                log.shutdown();
                dialog
            })?;
        let store = Arc::new(store);
        let cfg = store.snapshot();
        log.set_debug_enabled(cfg.general.debug_logging);
        if let Some(report) = migration_report {
            log.logger().info(&format!(
                "Migrated preysense.json from v{} to v{} (backup saved).",
                report.from_version, report.to_version
            ));
        }

        let mut state = AppState::new();
        apply_config_to_app_state(&cfg, &mut state);
        let locale = parse_locale(&cfg.general.language);
        let overlay = OverlayServiceBridge::new(Arc::clone(&store));
        let simulator = options.simulate.map(HardwareSimulator::new);

        Ok(Self {
            store,
            log,
            overlay,
            state,
            simulator,
            locale,
            dashboard: None,
            shut_down: false,
        })
    }

    pub fn has_dashboard_graphics(&self) -> bool {
        self.dashboard
            .as_ref()
            .is_some_and(NativeViewWindow::has_graphics_surface)
    }

    fn view_context(&self, surface: WindowSurfaceId) -> ViewContext {
        let theme =
            ThemeTokens::resolve(self.state.theme, None, None, is_glass_backdrop_supported());
        ViewContext::new(surface, theme, self.locale)
    }

    /// Lazily constructs and displays the native Direct2D Dashboard window.
    pub fn show_dashboard(&mut self) {
        if let Some(sim) = self.simulator.as_mut() {
            let snap = sim.snapshot(now_ns());
            self.state.apply_telemetry(snap);
        }
        let ctx = self.view_context(WindowSurfaceId::Dashboard);
        let snap = build_dashboard_snapshot(&self.state);
        if let Some(win) = self.dashboard.as_mut() {
            win.set_context(ctx);
            win.with_view_mut(|v| v.snapshot = snap);
            let _ = win.show();
        } else {
            let mut win = NativeViewWindow::new(DashboardView::new(snap), ctx);
            let _ = win.show();
            self.dashboard = Some(win);
        }
    }

    /// Hides the Dashboard and immediately releases its GPU/Direct2D surface.
    pub fn hide_dashboard(&mut self) {
        if let Some(win) = self.dashboard.as_mut() {
            win.hide();
        }
    }

    /// Routes a `ViewAction` from an open view through `AppState` and backend.
    pub fn handle_view_action(&mut self, action: ViewAction) -> bool {
        match action {
            ViewAction::CloseWindow(WindowSurfaceId::Dashboard) => {
                self.hide_dashboard();
            }
            ViewAction::QuitApplication => {
                return true;
            }
            ViewAction::SetPowerMode(mode) => {
                let now_ms = now_ns() / 1_000_000;
                if let Some(env) = self.state.request_power_mode(mode, now_ms) {
                    if let Some(sim) = self.simulator.as_mut() {
                        let mut sim_env = env;
                        sim_env.expected_generation = Some(sim.generation);
                        for ev in sim.handle_command(sim_env) {
                            self.state.apply_hardware_event(ev, now_ms);
                        }
                    } else {
                        self.state.apply_hardware_event(
                            HardwareEvent::PowerModeChanged {
                                mode,
                                generation: self.state.state_generation,
                            },
                            now_ms,
                        );
                    }
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        sync_app_state_to_config(&self.state, cfg);
                    });
                }
            }
            ViewAction::SetTemperatureUnit(unit) => {
                self.state.temperature_unit = unit;
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    sync_app_state_to_config(&self.state, cfg);
                });
            }
            ViewAction::SetApplicationTheme(theme) => {
                self.state.theme = theme;
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    sync_app_state_to_config(&self.state, cfg);
                });
            }
            ViewAction::SetLanguage(locale) => {
                self.locale = locale;
                let code = locale.code();
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.language = code.to_owned();
                });
            }
            ViewAction::OpenWindow(WindowSurfaceId::Metrics) => {
                let _ = self.overlay.toggle();
            }
            _ => {}
        }
        false
    }

    pub fn drain_dashboard_actions(&mut self) -> bool {
        let actions = self
            .dashboard
            .as_ref()
            .map(NativeViewWindow::drain_actions)
            .unwrap_or_default();
        for action in actions {
            if self.handle_view_action(action) {
                return true;
            }
        }
        false
    }

    pub fn handle_power_event(&mut self, evt: SessionPowerEvent) {
        if let Some(sim) = self.simulator.as_mut() {
            let suspended = matches!(evt, SessionPowerEvent::Suspend);
            let ev = sim.set_suspended(suspended);
            self.state.apply_hardware_event(ev, now_ns() / 1_000_000);
        }
    }

    /// Explicit ordered shutdown: close UI surfaces -> tear down overlay ->
    /// restore simulator/backend state -> flush coalesced config -> stop logger.
    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        if let Some(mut win) = self.dashboard.take() {
            win.close();
        }
        self.overlay.shutdown();
        if let Some(sim) = self.simulator.as_mut() {
            let _ = sim.handle_command(preysense_contracts::CommandEnvelope {
                request_id: RequestId(u64::MAX),
                expected_generation: Some(sim.generation),
                supersede_key: None,
                command: HardwareCommand::ShutdownAndRestore,
            });
        }
        let _ = self.store.flush();
        self.log.shutdown();
    }
}

impl Drop for AppRuntimeCore {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Runs the native Win32 application lifecycle with tray-only zero-graphics startup.
pub fn run_native_app(options: AppHostOptions) -> i32 {
    let _ = enable_per_monitor_v2_dpi_awareness();

    let instance_guard = match SingleInstanceGuard::acquire() {
        Ok(guard) => guard,
        Err(_) => {
            let _ = SingleInstanceGuard::signal_existing_instance(SHOW_APP_EVENT_NAME);
            return 0;
        }
    };

    let mut core = match AppRuntimeCore::open(&options) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("{msg}");
            return 1;
        }
    };
    core.log.install_panic_hook();

    let is_light_theme = matches!(
        core.state.theme,
        ApplicationTheme::Light | ApplicationTheme::Paper
    );
    let tray_cfg = TrayHostConfig {
        tooltip: format!("PreySense {}", preysense_defs::BASELINE_VERSION),
        locale: core.locale,
        is_light_theme,
        icon_path: None,
        install_keyboard_hook: false,
        retain_d3d11_module: false,
        ..TrayHostConfig::default()
    };
    let Some(tray) = TrayHost::create(tray_cfg) else {
        core.log.logger().critical("Failed to create TrayHost.");
        core.shutdown();
        return 1;
    };
    let _wake = instance_guard.spawn_wake_listener(tray.event_sender());

    if !options.start_minimized {
        core.show_dashboard();
    }

    let mut msg = MSG::default();
    loop {
        // SAFETY: Blocking `GetMessageW` sleeps with 0% CPU and zero polling timers.
        let status = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if status.0 <= 0 {
            break;
        }
        // SAFETY: Standard Win32 message translation and dispatch on the UI thread.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let mut quit = false;
        for evt in tray.drain_events() {
            match evt {
                TrayEvent::ShowDashboard | TrayEvent::WakeEventSignaled => {
                    core.show_dashboard();
                }
                TrayEvent::PowerEvent(p) => {
                    core.handle_power_event(p);
                }
                TrayEvent::QuitRequested => {
                    quit = true;
                }
                _ => {}
            }
        }
        if core.drain_dashboard_actions() {
            quit = true;
        }
        if quit {
            break;
        }
    }

    drop(_wake);
    drop(tray);
    core.shutdown();
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn parses_simulate_cli_flag_cleanly() {
        let args = vec![
            "--minimized".to_owned(),
            "--simulate=sleeping-dgpu".to_owned(),
        ];
        let (rest, sim) = extract_simulate_flag(&args);
        assert_eq!(rest, vec!["--minimized"]);
        assert_eq!(sim, Some(SimulatorScenario::SleepingDgpu));
    }

    #[test]
    fn tray_idle_lifecycle_allocates_zero_graphics_and_flushes_on_shutdown() {
        let dir = std::env::temp_dir().join(format!(
            "preysense_app_host_test_{}_{}",
            std::process::id(),
            now_ns()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");

        let opts = AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::Phn16s71),
            config_path: dir.join("preysense.json"),
            log_dir: Some(dir.clone()),
        };
        let mut core = AppRuntimeCore::open(&opts).expect("open core");
        assert!(!core.has_dashboard_graphics());
        assert!(!core.overlay.is_allocated());
        assert!(!core.log.logger().is_worker_started());

        let quit = core.handle_view_action(ViewAction::SetPowerMode(PowerMode::Performance));
        assert!(!quit);
        assert_eq!(core.state.active_mode, PowerMode::Performance);

        core.shutdown();
        let saved = fs::read_to_string(dir.join("preysense.json")).expect("saved config");
        assert!(saved.contains("\"SchemaVersion\": 5"));
        let _ = fs::remove_dir_all(&dir);
    }
}
