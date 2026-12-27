//! Production native Win32 composition root uniting:
//! - `SingleInstanceGuard` + `WakeListenerHandle`
//! - `ConfigSession` (`SchemaVersion = 5` sparse persistence + `CoalescedSaver`)
//! - `AppLogSession` (lazy bounded `preysense.log` + unwind-preserving panic hook)
//! - `OverlayServiceBridge` (lazy independent D2D HUD + ETW FPS)
//! - `TrayHost` (`HWND_MESSAGE` tray-only host with zero graphics resources)
//! - `WindowHostManager` (all 23 lazy native windows: 10 `NativeViewWindow` +
//!   13 `HwViewWindow`, synchronized via `WindowCoordinator`)
//! - Strictly lazy `HardwareBackendSlot`:
//!   - `HardwareSimulator` when `--simulate=<scenario>` is passed (safe hardware-free runs)
//!   - `HardwareRuntime` (`ProductionHardwareBackend` + lazy `ThreadedMtaWmiSession::acer_wmi()`)
//!     otherwise, resolving read-only SMBIOS `AcerSystemIdentity` only on first live hardware command.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use preysense_config::schema::{
    ConfigurationStore, GameProfile as ConfigGameProfile,
    GameStorePlatform as ConfigGameStorePlatform, OverlayOrientation as ConfigOverlayOrientation,
};
use preysense_contracts::{
    ApplicationTheme, CommandEnvelope, FanCommand, HardwareBackendError, HardwareCommand,
    HardwareEvent, PowerMode, PowerSourceKind, RequestId, RuntimeCapabilityState, SystemClock,
    TelemetryDemand, TransportDomain, TransportHealthState,
};
use preysense_core::battery::{BatteryPowerReader, BatteryService};
use preysense_core::display::DisplayManager;
use preysense_core::games::matcher::GameProfileMatcher;
use preysense_core::games::profile::{
    GameProfile as CoreGameProfile, GameStorePlatform as CoreGameStorePlatform,
};
use preysense_core::games::session::{GameSessionCoordinator, GlobalTuningSnapshot};
use preysense_core::hardware_runtime::{
    BoxBatteryConfigStore, BoxBatterySleepGuard, BoxBatteryTelemetrySource, BoxBatteryWmiTransport,
    BoxDisplayOsAdapter, HardwareRuntime, HardwareRuntimeConfig, HardwareRuntimeFactory,
    RuntimeSubsystems, ThreadedMtaWmiSession,
};
use preysense_core::telemetry::TelemetryDemandTracker;
use preysense_i18n::Locale;
use preysense_lighting::devices::{
    LightingControllerBackends, OemLightingController, Win32HidTransportOpener,
};
use preysense_platform::hid::{DeviceChangeKind, HidArrivalHub};
use preysense_platform::windows::Win32::Foundation::WAIT_OBJECT_0;
use preysense_platform::windows::Win32::System::Threading::INFINITE;
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    PM_REMOVE, PeekMessageW, QS_ALLINPUT, TranslateMessage, WM_QUIT,
};
use preysense_ui::dpi::enable_per_monitor_v2_dpi_awareness;
use preysense_ui::theme::ThemeTokens;
use preysense_ui::window::is_glass_backdrop_supported;

use crate::app_state::AppState;
use crate::cli::SHOW_APP_EVENT_NAME;
use crate::crash_report::format_startup_failure_report;
use crate::game_library_view_state::{GameSortEntry, GameStoreKind};
use crate::hotkey_codes::{HotkeyAction, HotkeyCoordinator};
use crate::services::acer_model::read_live_identity;
use crate::services::app_logger::AppLogSession;
use crate::services::battery_platform::{
    ConfigBatteryStore, SystemBatterySleepGuard, Win32BatteryTelemetrySource, WmiBatteryTransport,
};
use crate::services::boot_logo::{
    apply_custom_boot_logo_file, pick_boot_logo_file, probe_boot_logo_capability,
    restore_default_boot_logo,
};
use crate::services::config_sync::{
    apply_config_to_app_state, portable_config_path_for_exe, sync_app_state_to_config,
};
use crate::services::display_platform::Win32DisplayOsAdapter;
use crate::services::fan_window_telemetry::FanWindowTelemetry;
use crate::services::game_launch_watcher::{
    ForegroundActivation, ForegroundWinEventHook, query_process_image_path,
};
use crate::services::hid_arrival_watcher::HidDeviceArrivalWatcher;
use crate::services::hid_mode_key_loop::HidModeKeyLoop;
use crate::services::hotkey_host::HotkeyHostSync;
use crate::services::http_client::ParsedHttpsUrl;
use crate::services::keyboard_activity::KeyboardActivityMonitor;
use crate::services::lighting_host::{LightingHost, LightingHostCommand};
use crate::services::overlay_bridge::OverlayServiceBridge;
use crate::services::simulator::{HardwareSimulator, SimulatorScenario};
use crate::services::turbo_key_watcher::TurboKeyWatcher;
use crate::tray_host::{
    SessionPowerEvent, SingleInstanceGuard, TrayEvent, TrayHost, TrayHostConfig,
};
use crate::views::battery_window::BatterySnapshot;
use crate::views::common::{ViewAction, ViewContext};
use crate::views::dashboard::{BatteryCardState, DashboardSnapshot};
use crate::views::diagnostics_window::DiagnosticsSnapshot;
use crate::views::personalization::PersonalizationSnapshot;
use crate::views::settings::SettingsSnapshot;
use crate::views::update_window::UpdateSnapshot;
use crate::views_hw::common::{
    HwViewAction, HwViewContext, OverlayHorizontalAnchor, OverlayOrientation, OverlayVerticalAnchor,
};
use crate::views_hw::games::LibraryGameEntry;
use crate::window_host_manager::WindowHostManager;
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

fn power_mode_from_u8(raw: u8) -> Option<PowerMode> {
    match raw {
        0x06 => Some(PowerMode::Eco),
        0x00 => Some(PowerMode::Quiet),
        0x01 => Some(PowerMode::Balanced),
        0x04 => Some(PowerMode::Performance),
        0x05 => Some(PowerMode::Turbo),
        _ => None,
    }
}

fn next_power_mode(current: PowerMode, power_source: PowerSourceKind) -> PowerMode {
    let modes: &[PowerMode] = if power_source == PowerSourceKind::Battery {
        &[PowerMode::Eco, PowerMode::Quiet, PowerMode::Balanced]
    } else {
        &PowerMode::ALL
    };
    let idx = modes.iter().position(|&m| m == current).unwrap_or(0);
    modes[(idx + 1) % modes.len()]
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
            .filter(|v| v.is_finite())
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

/// Authoritative hardware backend slot — either the deterministic simulator
/// (`--simulate=<scenario>`) or the strictly lazy production runtime.
pub enum HardwareBackendSlot {
    Simulator(HardwareSimulator),
    Production {
        runtime: Box<HardwareRuntime>,
        events: Receiver<HardwareEvent>,
        identity_loaded: bool,
    },
}

impl std::fmt::Debug for HardwareBackendSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Simulator(sim) => f.debug_tuple("Simulator").field(&sim.scenario).finish(),
            Self::Production {
                identity_loaded, ..
            } => f
                .debug_struct("Production")
                .field("identity_loaded", identity_loaded)
                .finish(),
        }
    }
}

fn non_empty_opt(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn config_profile_to_core(g: &ConfigGameProfile) -> CoreGameProfile {
    CoreGameProfile {
        id: g.id.clone(),
        executable_path: g.executable_path.clone(),
        display_name: g.display_name.clone(),
        power_mode: g.power_mode,
        enabled: g.enabled,
        is_favorite: g.is_favorite,
        date_added_unix_ms: None,
        last_played_unix_ms: None,
        apply_fan_override: g.apply_fan_override,
        fan_mode: g.fan_mode,
        apply_cpu_limits: g.apply_cpu_limits,
        cpu_pl1_watts: g.cpu_pl1_watts.and_then(|v| i32::try_from(v).ok()),
        cpu_pl2_watts: g.cpu_pl2_watts.and_then(|v| i32::try_from(v).ok()),
        tau_seconds: g.tau_seconds.and_then(|v| i32::try_from(v).ok()),
        apply_gpu_limits: g.apply_gpu_limits,
        gpu_power_cap_watts: g.gpu_power_cap_watts.and_then(|v| i32::try_from(v).ok()),
        apply_cpu_boost: g.apply_cpu_boost,
        cpu_boost_mode: g.cpu_boost_mode.map(i32::from),
        apply_cpu_processor_policy: g.apply_cpu_processor_policy,
        cpu_p_core_max_frequency_mhz: g
            .cpu_p_core_max_frequency_mhz
            .and_then(|v| i32::try_from(v).ok()),
        cpu_e_core_max_frequency_mhz: g
            .cpu_e_core_max_frequency_mhz
            .and_then(|v| i32::try_from(v).ok()),
        runtime_executables: g.runtime_executables.clone(),
        launch_target: g.launch_target.clone(),
        launch_arguments: g.launch_arguments.clone(),
        working_directory: g.working_directory.clone(),
        run_as_administrator: g.run_as_administrator,
        steam_app_id: g.steam_app_id,
        store: g.store.map(|s| match s {
            ConfigGameStorePlatform::Epic => CoreGameStorePlatform::Epic,
            ConfigGameStorePlatform::Gog => CoreGameStorePlatform::Gog,
            ConfigGameStorePlatform::Xbox => CoreGameStorePlatform::Xbox,
            ConfigGameStorePlatform::Steam => CoreGameStorePlatform::Steam,
            ConfigGameStorePlatform::Standalone => CoreGameStorePlatform::Standalone,
        }),
        store_id: g.store_id.clone(),
        install_directory: g.install_directory.clone(),
        custom_artwork_path: g.custom_artwork_path.clone(),
        cached_artwork_path: g.cached_artwork_path.clone(),
        cached_landscape_artwork_path: g.cached_landscape_artwork_path.clone(),
    }
}

fn build_game_matcher(profiles: &[ConfigGameProfile]) -> GameProfileMatcher {
    let core_profiles: Vec<CoreGameProfile> = profiles.iter().map(config_profile_to_core).collect();
    GameProfileMatcher::new(&core_profiles, false)
}

impl HardwareBackendSlot {
    fn open_production_lazy_with_product(
        store: Arc<ConfigurationStore>,
        product_name: String,
        board_product: Option<String>,
        bios_version: Option<String>,
        ec_version: Option<String>,
    ) -> (Box<HardwareRuntime>, Receiver<HardwareEvent>) {
        let mut cfg = HardwareRuntimeConfig::new(product_name, Arc::new(SystemClock::new()));
        cfg.board_product = board_product;
        cfg.bios_version = bios_version;
        cfg.ec_version = ec_version;
        let mut subsystems = RuntimeSubsystems::production_lazy(&cfg);
        subsystems.wmi_session_factory =
            Some(Box::new(|| Ok(Box::new(ThreadedMtaWmiSession::acer_wmi()))));
        // All three production adapters are strictly lazy: zero COM, WMI, SetupDi,
        // or device-handle calls occur until a user action or demand-driven read.
        subsystems.display_manager = Some(DisplayManager::new(BoxDisplayOsAdapter(Box::new(
            Win32DisplayOsAdapter,
        ))));
        subsystems.battery_service = Some(BatteryService::new(
            BoxBatteryWmiTransport(Box::new(WmiBatteryTransport::new())),
            BoxBatteryConfigStore(Box::new(ConfigBatteryStore::new(store))),
            BoxBatterySleepGuard(Box::new(SystemBatterySleepGuard::default())),
        ));
        subsystems.battery_power_reader = Some(BatteryPowerReader::new(BoxBatteryTelemetrySource(
            Box::new(Win32BatteryTelemetrySource::new()),
        )));
        let (runtime, events) = HardwareRuntimeFactory::open_with_subsystems(cfg, subsystems);
        (Box::new(runtime), events)
    }

    fn open_production_lazy(store: Arc<ConfigurationStore>) -> Self {
        let (runtime, events) =
            Self::open_production_lazy_with_product(store, String::new(), None, None, None);
        Self::Production {
            runtime,
            events,
            identity_loaded: false,
        }
    }

    pub fn simulator(&self) -> Option<&HardwareSimulator> {
        match self {
            Self::Simulator(sim) => Some(sim),
            Self::Production { .. } => None,
        }
    }

    pub fn simulator_mut(&mut self) -> Option<&mut HardwareSimulator> {
        match self {
            Self::Simulator(sim) => Some(sim),
            Self::Production { .. } => None,
        }
    }

    fn ensure_production_identity(
        store: &Arc<ConfigurationStore>,
        runtime: &mut Box<HardwareRuntime>,
        events: &mut Receiver<HardwareEvent>,
        identity_loaded: &mut bool,
    ) {
        if *identity_loaded {
            return;
        }
        *identity_loaded = true;
        let id = read_live_identity();
        if !id.is_empty() {
            let board = non_empty_opt(id.board_product);
            let bios = non_empty_opt(id.bios_version);
            let ec = non_empty_opt(id.ec_version);
            let product = id.product_name.trim().to_owned();
            if !product.is_empty()
                && runtime
                    .coordinator()
                    .backend()
                    .config()
                    .product_name
                    .is_empty()
            {
                let (fresh_rt, fresh_rx) = Self::open_production_lazy_with_product(
                    Arc::clone(store),
                    product,
                    board,
                    bios,
                    ec,
                );
                *runtime = fresh_rt;
                *events = fresh_rx;
            } else {
                runtime
                    .coordinator_mut()
                    .backend_mut()
                    .refresh_identity(board, bios, ec);
            }
        }
    }
}

/// Core runtime state shared by headless tests and the live Win32 message loop.
pub struct AppRuntimeCore {
    pub store: Arc<ConfigurationStore>,
    pub log: AppLogSession,
    pub overlay: OverlayServiceBridge,
    pub state: AppState,
    pub backend: HardwareBackendSlot,
    pub locale: Locale,
    pub windows: WindowHostManager,
    pub demand_tracker: Arc<Mutex<TelemetryDemandTracker>>,
    pub fan_window_telemetry: FanWindowTelemetry,
    pub keyboard_activity: Arc<KeyboardActivityMonitor>,
    pub hid_hub: Arc<HidArrivalHub>,
    pub hid_arrival: HidDeviceArrivalWatcher,
    pub game_session: Arc<GameSessionCoordinator>,
    game_matcher: GameProfileMatcher,
    game_hook: Option<ForegroundWinEventHook>,
    lighting_host: Option<LightingHost>,
    last_telemetry_demand: TelemetryDemand,
    simulate_mode: bool,
    next_request_id: u64,
    shut_down: bool,
}

impl std::fmt::Debug for AppRuntimeCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppRuntimeCore")
            .field("active_mode", &self.state.active_mode)
            .field("locale", &self.locale)
            .field("open_windows", &self.windows.open_count())
            .field("any_graphics_surface", &self.windows.any_graphics_surface())
            .field("overlay_allocated", &self.overlay.is_allocated())
            .field("backend", &self.backend)
            .finish()
    }
}

impl AppRuntimeCore {
    /// Initializes config, lazy logger, dormant overlay, dormant 23-window host,
    /// and optional simulator. Creates ZERO windows, renderers, graphics devices,
    /// or ETW sessions.
    pub fn open(options: &AppHostOptions) -> Result<Self, String> {
        let log = match &options.log_dir {
            Some(dir) => AppLogSession::in_dir(dir, false),
            None => AppLogSession::beside_exe(false),
        };
        let (store, migration_report) =
            ConfigurationStore::open(&options.config_path).map_err(|err| {
                let log_path = log.active_log_path();
                let (entry, dialog) = format_startup_failure_report(
                    preysense_defs::APP_VERSION,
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
        let simulate_mode = options.simulate.is_some();
        let backend = match options.simulate {
            Some(scenario) => HardwareBackendSlot::Simulator(HardwareSimulator::new(scenario)),
            None => HardwareBackendSlot::open_production_lazy(Arc::clone(&store)),
        };
        let demand_tracker = Arc::new(Mutex::new(TelemetryDemandTracker::new()));
        let demand_sink: Arc<dyn crate::services::fan_window_telemetry::TelemetryDemandSink> =
            demand_tracker.clone();
        let fan_window_telemetry = FanWindowTelemetry::new(demand_sink);
        let keyboard_activity = Arc::new(KeyboardActivityMonitor::new(
            crate::services::keyboard_activity::Win32InputClock,
        ));
        let hid_hub = Arc::new(HidArrivalHub::new());
        let hid_arrival = HidDeviceArrivalWatcher::new_passive(Arc::clone(&hid_hub));
        let game_matcher = build_game_matcher(&cfg.games.profiles);

        Ok(Self {
            store,
            log,
            overlay,
            state,
            backend,
            locale,
            windows: WindowHostManager::new(),
            demand_tracker,
            fan_window_telemetry,
            keyboard_activity,
            hid_hub,
            hid_arrival,
            game_session: Arc::new(GameSessionCoordinator::new()),
            game_matcher,
            game_hook: None,
            lighting_host: None,
            last_telemetry_demand: TelemetryDemand::NONE,
            simulate_mode,
            next_request_id: 1,
            shut_down: false,
        })
    }

    fn compute_telemetry_demand(&self) -> TelemetryDemand {
        let mut demand = TelemetryDemand::NONE;
        if self
            .windows
            .dashboard
            .as_ref()
            .is_some_and(|w| w.is_visible())
        {
            demand = demand.union(TelemetryDemand::MAIN_WINDOW);
        }
        if self
            .windows
            .battery
            .as_ref()
            .is_some_and(|w| w.is_visible())
        {
            demand = demand.union(TelemetryDemand::BATTERY_WINDOW);
        }
        if self
            .windows
            .fan_curve
            .as_ref()
            .is_some_and(|w| w.is_visible())
            || self
                .windows
                .native_ec_stage_editor
                .as_ref()
                .is_some_and(|w| w.is_visible())
        {
            demand = demand.union(TelemetryDemand::FAN_WINDOW);
        }
        if self
            .windows
            .metrics
            .as_ref()
            .is_some_and(|w| w.is_visible())
        {
            demand = demand.union(TelemetryDemand::METRICS_WINDOW);
        }
        if self.overlay.is_active() {
            demand = demand.union(TelemetryDemand::OVERLAY);
        }
        demand
    }

    fn sync_telemetry_demand(&mut self) -> TelemetryDemand {
        let demand = self.compute_telemetry_demand();
        if demand == self.last_telemetry_demand {
            return demand;
        }
        self.last_telemetry_demand = demand;
        {
            let mut tracker = self
                .demand_tracker
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            tracker.set_consumer(
                TelemetryDemand::MAIN_WINDOW,
                demand.contains(TelemetryDemand::MAIN_WINDOW),
            );
            tracker.set_consumer(
                TelemetryDemand::BATTERY_WINDOW,
                demand.contains(TelemetryDemand::BATTERY_WINDOW),
            );
            tracker.set_consumer(
                TelemetryDemand::FAN_WINDOW,
                demand.contains(TelemetryDemand::FAN_WINDOW),
            );
            tracker.set_consumer(
                TelemetryDemand::METRICS_WINDOW,
                demand.contains(TelemetryDemand::METRICS_WINDOW),
            );
            tracker.set_consumer(
                TelemetryDemand::OVERLAY,
                demand.contains(TelemetryDemand::OVERLAY),
            );
        }
        if let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend {
            let expected = runtime.coordinator().state().generation;
            let _ = runtime.handle_command(CommandEnvelope {
                request_id: RequestId(self.next_request_id),
                expected_generation: Some(expected),
                supersede_key: Some("telemetry_demand".to_owned()),
                command: HardwareCommand::UpdateTelemetryDemand(demand),
            });
            self.next_request_id = self.next_request_id.wrapping_add(1);
        }
        demand
    }

    fn sync_fan_window_demand(&mut self) {
        let visible = self
            .windows
            .fan_curve
            .as_ref()
            .is_some_and(|w| w.is_visible())
            || self
                .windows
                .native_ec_stage_editor
                .as_ref()
                .is_some_and(|w| w.is_visible());
        self.fan_window_telemetry.set_visible(visible);
        let _ = self.sync_telemetry_demand();
    }

    fn sync_game_watcher_lifecycle(&mut self) {
        let profiles = self.store.snapshot().games.profiles.clone();
        self.game_matcher = build_game_matcher(&profiles);
        if self.simulate_mode {
            return;
        }
        let has_profiles = !profiles.is_empty();
        if has_profiles && self.game_hook.is_none() {
            match ForegroundWinEventHook::install() {
                Ok(hook) => self.game_hook = Some(hook),
                Err(err) => self
                    .log
                    .logger()
                    .warn(&format!("Game foreground watcher unavailable: {err}")),
            }
        } else if !has_profiles && self.game_hook.is_some() {
            self.game_hook = None;
        }
    }

    fn apply_game_profile_settings(&mut self, profile: &CoreGameProfile) {
        let now_ms = now_ns() / 1_000_000;
        if let Some(mode) = power_mode_from_u8(profile.power_mode) {
            if let Some(env) = self.state.request_power_mode(mode, now_ms) {
                self.dispatch_envelope(env, now_ms);
            } else {
                self.send_command(HardwareCommand::SetPowerMode(mode), Some("power_mode"));
            }
        }
        if profile.apply_cpu_limits
            && (profile.cpu_pl1_watts.is_some() || profile.cpu_pl2_watts.is_some())
        {
            self.send_command(
                HardwareCommand::SetCpuPowerLimits {
                    pl1_watts: profile.cpu_pl1_watts.and_then(|v| u32::try_from(v).ok()),
                    pl2_watts: profile.cpu_pl2_watts.and_then(|v| u32::try_from(v).ok()),
                    tau_seconds: profile.tau_seconds.and_then(|v| u32::try_from(v).ok()),
                },
                Some("cpu_power_limits"),
            );
        }
        if profile.apply_gpu_limits && profile.gpu_power_cap_watts.is_some() {
            self.send_command(
                HardwareCommand::SetGpuPowerCapWatts(
                    profile
                        .gpu_power_cap_watts
                        .and_then(|v| u32::try_from(v).ok()),
                ),
                Some("gpu_power_cap"),
            );
        }
        if profile.apply_fan_override {
            self.send_command(
                HardwareCommand::Fan(FanCommand::SetMode(profile.fan_mode)),
                Some("fan_mode"),
            );
        }
    }

    fn restore_active_game_session(&mut self) -> bool {
        let Some(captured) = self.game_session.captured_global_config() else {
            return true;
        };
        let active_profile = self.game_session.active_profile();
        let restore_mode = power_mode_from_u8(captured.power_mode);
        let session = Arc::clone(&self.game_session);
        session.restore_with(true, || {
            if let Some(mode) = restore_mode {
                self.send_command(HardwareCommand::SetPowerMode(mode), Some("power_mode"));
            }
            if active_profile.as_ref().is_some_and(|p| p.apply_cpu_limits)
                && (captured.cpu_pl1_watts > 0 || captured.cpu_pl2_watts > 0)
            {
                self.send_command(
                    HardwareCommand::SetCpuPowerLimits {
                        pl1_watts: u32::try_from(captured.cpu_pl1_watts)
                            .ok()
                            .filter(|v| *v > 0),
                        pl2_watts: u32::try_from(captured.cpu_pl2_watts)
                            .ok()
                            .filter(|v| *v > 0),
                        tau_seconds: u32::try_from(captured.cpu_tau_seconds)
                            .ok()
                            .filter(|v| *v > 0),
                    },
                    Some("cpu_power_limits"),
                );
            }
            if active_profile.as_ref().is_some_and(|p| p.apply_gpu_limits) {
                self.send_command(
                    HardwareCommand::SetGpuPowerCapWatts(
                        captured
                            .gpu_power_limit_watts
                            .and_then(|v| u32::try_from(v).ok()),
                    ),
                    Some("gpu_power_cap"),
                );
            }
            if active_profile
                .as_ref()
                .is_some_and(|p| p.apply_fan_override)
            {
                self.send_command(
                    HardwareCommand::Fan(FanCommand::SetMode(captured.fan_mode)),
                    Some("fan_mode"),
                );
            }
            true
        })
    }

    /// Processes one foreground window activation against enabled game profiles.
    /// Alt-tabbing away keeps the session active while the game PID remains alive;
    /// once the active game process exits, the pre-game baseline is restored.
    pub fn handle_foreground_activation_with(
        &mut self,
        activation: &ForegroundActivation,
        is_pid_alive: impl Fn(u32) -> bool,
    ) {
        let path_str = activation.executable_path.to_string_lossy();
        let matched = self
            .game_matcher
            .match_executable(Some(path_str.as_ref()))
            .cloned();
        if let Some(profile) = matched {
            if self.game_session.is_active() {
                let prev_pid = self.game_session.process_id();
                let same_profile = self
                    .game_session
                    .active_profile()
                    .as_ref()
                    .is_some_and(|p| p.id == profile.id);
                if same_profile && prev_pid == activation.process_id {
                    return;
                }
                if same_profile {
                    let _ = self.game_session.try_handoff(
                        prev_pid,
                        activation.process_id,
                        None,
                        Some(path_str.as_ref()),
                    );
                    return;
                }
                let _ = self.game_session.try_handoff(
                    prev_pid,
                    activation.process_id,
                    None,
                    Some(path_str.as_ref()),
                );
                self.game_session.update_active_profile(&profile);
                self.apply_game_profile_settings(&profile);
            } else {
                let captured = GlobalTuningSnapshot {
                    power_mode: self.state.active_mode.to_wmi_byte(),
                    cpu_pl1_watts: self
                        .backend
                        .simulator()
                        .map_or(0, |s| s.cpu_pl1_watts as i32),
                    cpu_pl2_watts: self
                        .backend
                        .simulator()
                        .map_or(0, |s| s.cpu_pl2_watts as i32),
                    cpu_tau_seconds: 0,
                    cpu_boost_mode: 1,
                    gpu_power_limit_watts: self
                        .backend
                        .simulator()
                        .and_then(|s| s.gpu_power_cap_watts.map(|v| v as i32)),
                    fan_mode: preysense_contracts::FanControlMode::Auto,
                };
                if self.game_session.try_begin(
                    &profile,
                    activation.process_id,
                    None,
                    Some(path_str.as_ref()),
                    Some(captured),
                ) {
                    self.game_session.complete_activation();
                    self.apply_game_profile_settings(&profile);
                }
            }
            if self
                .windows
                .dashboard
                .as_ref()
                .is_some_and(|w| w.is_visible())
            {
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
        } else if self.game_session.is_active() {
            let active_pid = self.game_session.process_id();
            if active_pid != 0 && !is_pid_alive(active_pid) {
                let _ = self.restore_active_game_session();
                if self
                    .windows
                    .dashboard
                    .as_ref()
                    .is_some_and(|w| w.is_visible())
                {
                    self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                }
            }
        }
    }

    pub fn poll_game_events(&mut self) {
        let Some(hook) = self.game_hook.as_ref() else {
            return;
        };
        let events = hook.drain();
        for activation in events {
            self.handle_foreground_activation_with(&activation, |pid| {
                query_process_image_path(pid).is_some()
            });
        }
    }

    fn ensure_lighting_host(&mut self) -> Option<&LightingHost> {
        if self.simulate_mode {
            return None;
        }
        if self.lighting_host.is_none() {
            let controller = Arc::new(OemLightingController::new(LightingControllerBackends {
                hid_opener: Some(Arc::new(Win32HidTransportOpener)),
                ..Default::default()
            }));
            self.lighting_host = Some(LightingHost::new(controller));
        }
        self.lighting_host.as_ref()
    }

    pub fn has_dashboard_graphics(&self) -> bool {
        self.windows
            .dashboard
            .as_ref()
            .is_some_and(|w| w.has_graphics_surface())
    }

    pub fn has_any_graphics_surface(&self) -> bool {
        self.windows.any_graphics_surface()
    }

    fn resolve_theme(&self) -> ThemeTokens {
        ThemeTokens::resolve(self.state.theme, None, None, is_glass_backdrop_supported())
    }

    fn refresh_open_contexts(&self) {
        let theme = self.resolve_theme();
        let locale = self.locale;
        let temp_unit = self.state.temperature_unit;
        self.windows.refresh_open_contexts(
            |surface| ViewContext::new(surface, theme.clone(), locale),
            |_surface| HwViewContext {
                locale,
                theme: theme.clone(),
                temperature_unit: temp_unit,
                ..HwViewContext::default()
            },
        );
    }

    fn persist_state(&self) {
        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
            sync_app_state_to_config(&self.state, cfg);
        });
    }

    fn refresh_telemetry_for_demand(&mut self, demand: TelemetryDemand) {
        let now_ms = now_ns() / 1_000_000;
        match &mut self.backend {
            HardwareBackendSlot::Simulator(sim) => {
                let snap = sim.snapshot(now_ns());
                self.state.apply_telemetry(snap);
            }
            HardwareBackendSlot::Production {
                runtime, events, ..
            } => {
                if demand.is_empty() {
                    return;
                }
                if let Some(snap) = runtime.poll_telemetry_if_demanded() {
                    self.state.apply_telemetry(snap);
                }
                while let Ok(ev) = events.try_recv() {
                    self.state.apply_hardware_event(ev, now_ms);
                }
            }
        }
    }

    fn dispatch_envelope(&mut self, mut env: CommandEnvelope, now_ms: u64) {
        match &mut self.backend {
            HardwareBackendSlot::Simulator(sim) => {
                env.expected_generation = Some(sim.generation);
                for ev in sim.handle_command(env) {
                    self.state.apply_hardware_event(ev, now_ms);
                }
            }
            HardwareBackendSlot::Production {
                runtime,
                events,
                identity_loaded,
            } => {
                HardwareBackendSlot::ensure_production_identity(
                    &self.store,
                    runtime,
                    events,
                    identity_loaded,
                );
                env.expected_generation = Some(runtime.coordinator().state().generation);
                let _ = runtime.handle_command(env);
                while let Ok(ev) = events.try_recv() {
                    self.state.apply_hardware_event(ev, now_ms);
                }
            }
        }
    }

    fn send_command(&mut self, command: HardwareCommand, supersede_key: Option<&str>) {
        let id = RequestId(self.next_request_id);
        self.next_request_id = self.next_request_id.wrapping_add(1);
        let env = CommandEnvelope {
            request_id: id,
            expected_generation: Some(self.state.state_generation),
            supersede_key: supersede_key.map(ToOwned::to_owned),
            command,
        };
        self.dispatch_envelope(env, now_ns() / 1_000_000);
    }

    /// Opens any of the 23 lazy native windows through `WindowCoordinator`.
    pub fn open_window(&mut self, surface: WindowSurfaceId) {
        let theme = self.resolve_theme();
        let locale = self.locale;
        let temp_unit = self.state.temperature_unit;
        self.windows.open_surface(
            surface,
            &mut self.state.window_coordinator,
            |s| ViewContext::new(s, theme.clone(), locale),
            |_s| HwViewContext {
                locale,
                theme: theme.clone(),
                temperature_unit: temp_unit,
                ..HwViewContext::default()
            },
        );
        let demand = self.sync_telemetry_demand();
        if matches!(
            surface,
            WindowSurfaceId::Dashboard
                | WindowSurfaceId::Battery
                | WindowSurfaceId::FanCurve
                | WindowSurfaceId::NativeEcStageEditor
                | WindowSurfaceId::Metrics
        ) {
            self.refresh_telemetry_for_demand(demand);
        }
        self.sync_open_window_snapshots(surface);
        if matches!(
            surface,
            WindowSurfaceId::FanCurve | WindowSurfaceId::NativeEcStageEditor
        ) {
            self.sync_fan_window_demand();
        }
    }

    fn sync_open_window_snapshots(&mut self, surface: WindowSurfaceId) {
        let cfg = self.store.snapshot();
        match surface {
            WindowSurfaceId::Dashboard => {
                if let Some(dash) = self.windows.dashboard.as_ref() {
                    let snap = build_dashboard_snapshot(&self.state);
                    dash.with_view_mut(|v| v.snapshot = snap);
                }
            }
            WindowSurfaceId::Settings => {
                if let Some(win) = self.windows.settings.as_ref() {
                    let snap = SettingsSnapshot {
                        update_frequency: cfg.general.update_check_frequency,
                        update_available: self.state.update_available,
                        battery_charge_limit_enabled: cfg.battery.charge_limit_enabled,
                        lcd_overdrive_available: matches!(
                            cfg.display.lcd_overdrive_supported,
                            preysense_config::schema::SparseField::Value(true)
                        ),
                        lcd_overdrive_enabled: cfg.display.lcd_overdrive_enabled,
                        usb_charging_cutoff_percent: cfg
                            .battery
                            .usb_power_off_charging_cutoff_percent
                            .min(100) as u8,
                        debug_logging_enabled: cfg.general.debug_logging,
                        ..SettingsSnapshot::default()
                    };
                    win.with_view_mut(|v| v.set_snapshot(snap));
                }
            }
            WindowSurfaceId::Personalization => {
                let (boot_enabled, boot_cap, logo_cap, logo_format) = match &mut self.backend {
                    HardwareBackendSlot::Production {
                        runtime,
                        events,
                        identity_loaded,
                    } => {
                        HardwareBackendSlot::ensure_production_identity(
                            &self.store,
                            runtime,
                            events,
                            identity_loaded,
                        );
                        let (be, bc) = match runtime.read_boot_animation_and_sound() {
                            Ok(v) => (Some(v), RuntimeCapabilityState::Available),
                            Err(HardwareBackendError::TemporarilyUnavailable(_)) => {
                                (None, RuntimeCapabilityState::TemporarilyInaccessible)
                            }
                            Err(_) => (None, RuntimeCapabilityState::Unavailable),
                        };
                        let probe = probe_boot_logo_capability();
                        let lf = probe.active_format.map(|f| f.label().to_owned());
                        (be, bc, probe.capability, lf)
                    }
                    HardwareBackendSlot::Simulator(_) => (
                        None,
                        RuntimeCapabilityState::Unavailable,
                        RuntimeCapabilityState::Unavailable,
                        None,
                    ),
                };
                if let Some(win) = self.windows.personalization.as_ref() {
                    let snap = PersonalizationSnapshot {
                        theme: self.state.theme,
                        custom_palette: cfg.general.custom_theme.clone(),
                        temperature_unit: self.state.temperature_unit,
                        glass_supported: is_glass_backdrop_supported(),
                        boot_animation_enabled: boot_enabled,
                        boot_animation_capability: boot_cap,
                        boot_logo_capability: logo_cap,
                        boot_logo_format: logo_format,
                        boot_logo_status: None,
                        ..PersonalizationSnapshot::default()
                    };
                    win.with_view_mut(|v| v.snapshot = snap);
                }
            }
            WindowSurfaceId::Battery => {
                if let Some(win) = self.windows.battery.as_ref() {
                    let t = self.state.latest_telemetry.as_ref();
                    let snap = BatterySnapshot {
                        charge_percent: t
                            .and_then(|s| s.battery.percent.value)
                            .filter(|v| v.is_finite())
                            .map(|v| v.clamp(0.0, 100.0).round() as u8),
                        signed_power_watts: t
                            .and_then(|s| s.battery.power_watts.value)
                            .map(f64::from),
                        power_source: self.state.power_source,
                        charge_limit_enabled: cfg.battery.charge_limit_enabled,
                        last_calibrated_text: match &cfg.battery.last_calibrated_utc {
                            preysense_config::schema::SparseField::Value(s) => Some(s.clone()),
                            _ => None,
                        },
                        ..BatterySnapshot::default()
                    };
                    win.with_view_mut(|v| v.snapshot = snap);
                }
            }
            WindowSurfaceId::Diagnostics => {
                let stalled_summary = match &self.backend {
                    HardwareBackendSlot::Production { runtime, .. } => {
                        let now_ms = runtime
                            .coordinator()
                            .backend()
                            .config()
                            .clock
                            .monotonic_nanos()
                            / 1_000_000;
                        let lanes = runtime.transport_health().snapshot_all(now_ms);
                        let mut parts = Vec::new();
                        for lane in lanes {
                            if lane.state == TransportHealthState::Stalled {
                                parts.push(format!(
                                    "{} ({} ms)",
                                    lane.domain.as_str(),
                                    lane.in_flight_elapsed_ms
                                ));
                            }
                        }
                        (!parts.is_empty())
                            .then(|| format!("Transport stalled: {}", parts.join(", ")))
                    }
                    HardwareBackendSlot::Simulator(_) => None,
                };
                if let Some(win) = self.windows.diagnostics.as_ref() {
                    let log_bytes =
                        std::fs::metadata(self.log.active_log_path()).map_or(0, |m| m.len());
                    let snap = DiagnosticsSnapshot {
                        error_message: stalled_summary,
                        debug_logging_enabled: cfg.general.debug_logging,
                        log_size_text: format!("{} KB", log_bytes / 1024),
                        ..DiagnosticsSnapshot::default()
                    };
                    win.with_view_mut(|v| v.apply_report_snapshot(snap));
                }
            }
            WindowSurfaceId::Update => {
                if let Some(win) = self.windows.update.as_ref() {
                    let snap = UpdateSnapshot {
                        current_version: preysense_defs::APP_VERSION.to_owned(),
                        ..UpdateSnapshot::default()
                    };
                    win.with_view_mut(|v| v.set_snapshot(snap));
                }
            }
            WindowSurfaceId::ModeSettings => {
                let active_mode = self.state.active_mode;
                let ctx = HwViewContext {
                    locale: self.locale,
                    theme: self.resolve_theme(),
                    temperature_unit: self.state.temperature_unit,
                    ..HwViewContext::default()
                };
                if let Some(win) = self.windows.mode_settings.as_ref() {
                    win.with_view_mut(|v| {
                        v.selected_mode = active_mode;
                        v.sync_locale(&ctx);
                    });
                }
            }
            WindowSurfaceId::FanCurve => {
                let active_mode = self.state.active_mode;
                let ctx = HwViewContext {
                    locale: self.locale,
                    theme: self.resolve_theme(),
                    temperature_unit: self.state.temperature_unit,
                    ..HwViewContext::default()
                };
                if let Some(win) = self.windows.fan_curve.as_ref() {
                    win.with_view_mut(|v| {
                        v.selected_mode = active_mode;
                        v.sync_locale(&ctx);
                    });
                }
            }
            WindowSurfaceId::Games => {
                if let Some(win) = self.windows.games.as_ref() {
                    let entries: Vec<LibraryGameEntry> = cfg
                        .games
                        .profiles
                        .iter()
                        .map(|g| LibraryGameEntry {
                            sort: GameSortEntry {
                                id: g.id.clone(),
                                display_name: g.display_name.clone(),
                                store: GameStoreKind::Standalone,
                                favorite: g.is_favorite,
                                last_played_unix_secs: 0,
                                added_unix_secs: 0,
                            },
                            artwork_path: None,
                            has_app_icon: false,
                        })
                        .collect();
                    let sort = self.state.game_sort;
                    win.with_view_mut(|v| {
                        v.set_sort_order(sort);
                        v.set_games(entries);
                        v.set_visible(true);
                    });
                }
            }
            WindowSurfaceId::GameDiscovery => {
                let ctx = HwViewContext {
                    locale: self.locale,
                    theme: self.resolve_theme(),
                    temperature_unit: self.state.temperature_unit,
                    ..HwViewContext::default()
                };
                if let Some(win) = self.windows.game_discovery.as_ref() {
                    win.with_view_mut(|v| v.sync_locale(&ctx));
                }
            }
            WindowSurfaceId::LightingSettings => {
                let ctx = HwViewContext {
                    locale: self.locale,
                    theme: self.resolve_theme(),
                    temperature_unit: self.state.temperature_unit,
                    ..HwViewContext::default()
                };
                if let Some(win) = self.windows.lighting_settings.as_ref() {
                    win.with_view_mut(|v| v.sync_locale(&ctx));
                }
            }
            WindowSurfaceId::OverlaySettings => {
                let ctx = HwViewContext {
                    locale: self.locale,
                    theme: self.resolve_theme(),
                    temperature_unit: self.state.temperature_unit,
                    ..HwViewContext::default()
                };
                let orient = match cfg.overlay.orientation {
                    ConfigOverlayOrientation::Horizontal => OverlayOrientation::Horizontal,
                    ConfigOverlayOrientation::Vertical => OverlayOrientation::Vertical,
                };
                let h = match cfg.overlay.position_horizontal.as_str() {
                    "Center" => OverlayHorizontalAnchor::Center,
                    "Right" => OverlayHorizontalAnchor::Right,
                    _ => OverlayHorizontalAnchor::Left,
                };
                let v = match cfg.overlay.position_vertical.as_str() {
                    "Center" => OverlayVerticalAnchor::Center,
                    "Bottom" => OverlayVerticalAnchor::Bottom,
                    _ => OverlayVerticalAnchor::Top,
                };
                if let Some(win) = self.windows.overlay_settings.as_ref() {
                    win.with_view_mut(|view| {
                        view.set_show_fps(cfg.overlay.show_fps);
                        view.set_orientation(orient);
                        view.set_position(h, v);
                        view.sync_locale(&ctx);
                    });
                }
            }
            WindowSurfaceId::Metrics => {
                let enabled = self.overlay.is_active();
                if let Some(win) = self.windows.metrics.as_ref() {
                    win.with_view_mut(|v| v.set_overlay_enabled(enabled));
                }
            }
            _ => {}
        }
    }

    /// Lazily constructs and displays the native Direct2D Dashboard window.
    pub fn show_dashboard(&mut self) {
        self.open_window(WindowSurfaceId::Dashboard);
    }

    /// Hides the Dashboard and its active primary subwindow + owned children,
    /// immediately releasing their GPU/Direct2D surfaces.
    pub fn hide_dashboard(&mut self) {
        self.windows
            .hide_dashboard(&mut self.state.window_coordinator);
        self.sync_fan_window_demand();
    }

    /// Routes a `TrayEvent` into lifecycle, hotkey, power-mode, or power-state handling.
    /// Returns `true` when the application should exit cleanly.
    pub fn handle_tray_event(&mut self, evt: TrayEvent) -> bool {
        match evt {
            TrayEvent::ShowDashboard | TrayEvent::WakeEventSignaled => {
                self.show_dashboard();
            }
            TrayEvent::QuitRequested => return true,
            TrayEvent::PowerEvent(p) => self.handle_power_event(p),
            TrayEvent::ModeKeyPressed => {
                let next = next_power_mode(self.state.active_mode, self.state.power_source);
                self.send_command(HardwareCommand::SetPowerMode(next), Some("power_mode"));
                self.persist_state();
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
            TrayEvent::GlobalHotkey(action) | TrayEvent::PredatorChord(action) => {
                match action {
                    HotkeyAction::Dashboard => self.show_dashboard(),
                    HotkeyAction::Games => self.open_window(WindowSurfaceId::Games),
                    HotkeyAction::Overlay => {
                        let _ = self.overlay.toggle();
                    }
                    HotkeyAction::ModeKey => {
                        let next = next_power_mode(self.state.active_mode, self.state.power_source);
                        self.send_command(HardwareCommand::SetPowerMode(next), Some("power_mode"));
                        self.persist_state();
                    }
                    other => {
                        if let Some(raw) = other.power_mode()
                            && let Some(mode) = power_mode_from_u8(raw)
                        {
                            let now_ms = now_ns() / 1_000_000;
                            if let Some(env) = self.state.request_power_mode(mode, now_ms) {
                                self.dispatch_envelope(env, now_ms);
                                self.persist_state();
                            }
                        }
                    }
                }
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
            TrayEvent::PowerStatusChanged => {
                let live_source = preysense_platform::power::read_system_power_source();
                if let HardwareBackendSlot::Production {
                    runtime, events, ..
                } = &mut self.backend
                {
                    let now_ms = now_ns() / 1_000_000;
                    let _ = runtime.notify_power_source(live_source);
                    while let Ok(ev) = events.try_recv() {
                        self.state.apply_hardware_event(ev, now_ms);
                    }
                }
                let demand = self.sync_telemetry_demand();
                self.refresh_telemetry_for_demand(demand);
                if self
                    .windows
                    .dashboard
                    .as_ref()
                    .is_some_and(|w| w.is_visible())
                {
                    self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                }
                if self
                    .windows
                    .battery
                    .as_ref()
                    .is_some_and(|w| w.is_visible())
                {
                    self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                }
            }
            TrayEvent::HidDeviceChanged { arrived } => {
                let kind = if arrived {
                    DeviceChangeKind::Arrived
                } else {
                    DeviceChangeKind::Removed
                };
                self.hid_arrival.notify_kind(kind);
                if arrived && let HardwareBackendSlot::Production { runtime, .. } = &self.backend {
                    runtime
                        .transport_health()
                        .clear_unavailable(TransportDomain::Hid);
                }
            }
            TrayEvent::TaskbarCreated
            | TrayEvent::BrightnessDelta(_)
            | TrayEvent::ShortcutCaptured(_)
            | TrayEvent::DisplaySessionStatus(_) => {}
        }
        false
    }

    /// Routes a `ViewAction` from any open Group-1 window through `AppState` and backend.
    pub fn handle_view_action(&mut self, action: ViewAction) -> bool {
        match action {
            ViewAction::CloseWindow(WindowSurfaceId::Dashboard) => {
                self.hide_dashboard();
            }
            ViewAction::CloseWindow(id) => {
                self.windows
                    .close_surface(id, &mut self.state.window_coordinator);
                if matches!(
                    id,
                    WindowSurfaceId::FanCurve | WindowSurfaceId::NativeEcStageEditor
                ) {
                    self.sync_fan_window_demand();
                } else {
                    let _ = self.sync_telemetry_demand();
                }
            }
            ViewAction::OpenWindow(id) => {
                self.open_window(id);
            }
            ViewAction::QuitApplication => {
                return true;
            }
            ViewAction::SetPowerMode(mode) => {
                let now_ms = now_ns() / 1_000_000;
                if let Some(env) = self.state.request_power_mode(mode, now_ms) {
                    self.dispatch_envelope(env, now_ms);
                    self.persist_state();
                    self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                }
            }
            ViewAction::SetGpuMuxMode(tile) => {
                self.send_command(HardwareCommand::SetGpuModeTile(tile), Some("gpu_mux"));
                self.persist_state();
            }
            ViewAction::SelectRefreshRateHz(hz) => {
                self.send_command(
                    HardwareCommand::SetDisplayRefreshHz {
                        display_id: "internal".to_owned(),
                        refresh_hz: hz,
                    },
                    Some("display_refresh"),
                );
            }
            ViewAction::SetLcdOverdrive(enabled) => {
                self.send_command(HardwareCommand::SetLcdOverdrive(enabled), Some("lcd_od"));
            }
            ViewAction::StartBatteryCalibration => {
                self.send_command(
                    HardwareCommand::SetBatteryCalibration(true),
                    Some("battery_cal"),
                );
            }
            ViewAction::StopBatteryCalibration => {
                self.send_command(
                    HardwareCommand::SetBatteryCalibration(false),
                    Some("battery_cal"),
                );
            }
            ViewAction::SetTemperatureUnit(unit) => {
                self.state.temperature_unit = unit;
                self.persist_state();
                self.refresh_open_contexts();
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
            ViewAction::SetApplicationTheme(theme) => {
                self.state.theme = theme;
                self.persist_state();
                self.refresh_open_contexts();
            }
            ViewAction::SetLanguage(locale) => {
                self.locale = locale;
                let code = locale.code();
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.language = code.to_owned();
                });
                self.refresh_open_contexts();
            }
            ViewAction::SetDebugLogging(enabled) => {
                self.log.set_debug_enabled(enabled);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.debug_logging = enabled;
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                self.sync_open_window_snapshots(WindowSurfaceId::Diagnostics);
            }
            ViewAction::SetBatteryChargeLimit(enabled) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.battery.charge_limit_enabled = enabled;
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                self.sync_open_window_snapshots(WindowSurfaceId::Battery);
            }
            ViewAction::SetUsbChargingCutoff(percent) => {
                let clamped = u32::from(percent.min(100));
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.battery.usb_power_off_charging_cutoff_percent = clamped;
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
            ViewAction::SetUpdateCheckFrequency(freq) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.update_check_frequency = freq;
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
            ViewAction::SetAutoRefreshRate(enabled) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.display.auto_refresh_rate = enabled;
                });
            }
            ViewAction::ApplyCustomTheme(palette) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.custom_theme = Some(palette);
                    cfg.general.theme = ApplicationTheme::Custom;
                });
                self.state.theme = ApplicationTheme::Custom;
                self.refresh_open_contexts();
                self.sync_open_window_snapshots(WindowSurfaceId::Personalization);
            }
            ViewAction::ResetCustomTheme => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.custom_theme = None;
                    if cfg.general.theme == ApplicationTheme::Custom {
                        cfg.general.theme = ApplicationTheme::Graphite;
                    }
                });
                if self.state.theme == ApplicationTheme::Custom {
                    self.state.theme = ApplicationTheme::Graphite;
                }
                self.refresh_open_contexts();
                self.sync_open_window_snapshots(WindowSurfaceId::Personalization);
            }
            ViewAction::ExportConfigV4 => {
                let export_path = self.store.path().with_file_name("preysense.v4.export.json");
                if let Err(err) = self.store.export_v4(&export_path) {
                    self.log
                        .logger()
                        .warn(&format!("Failed to export v4 config: {err}"));
                }
            }
            ViewAction::ResetConfigToDefaults => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let calibration = std::mem::take(&mut cfg.calibration);
                    *cfg = preysense_config::schema::PreySenseConfigV5::default();
                    cfg.calibration = calibration;
                });
                let cfg = self.store.snapshot();
                apply_config_to_app_state(&cfg, &mut self.state);
                self.locale = parse_locale(&cfg.general.language);
                self.refresh_open_contexts();
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
            ViewAction::OpenTrustedHttpsUrl(url) => {
                if ParsedHttpsUrl::parse(&url).is_err() {
                    self.log
                        .logger()
                        .warn("Rejected non-HTTPS or unsafe release URL.");
                }
            }
            ViewAction::OpenCustomThemeEditor => {
                self.open_window(WindowSurfaceId::CustomTheme);
            }
            ViewAction::SetBootAnimationAndSound(enabled) => {
                // Firmware readback is authoritative: never duplicate in preysense.json.
                let (state, cap) = match &mut self.backend {
                    HardwareBackendSlot::Production {
                        runtime,
                        events,
                        identity_loaded,
                    } => {
                        HardwareBackendSlot::ensure_production_identity(
                            &self.store,
                            runtime,
                            events,
                            identity_loaded,
                        );
                        match runtime.set_boot_animation_and_sound(enabled) {
                            Ok(actual) => (Some(actual), RuntimeCapabilityState::Available),
                            Err(HardwareBackendError::TemporarilyUnavailable(msg)) => {
                                self.log.logger().warn(&format!(
                                    "Boot Animation & Startup Sound temporarily unavailable: {msg}"
                                ));
                                (None, RuntimeCapabilityState::TemporarilyInaccessible)
                            }
                            Err(err) => {
                                self.log.logger().warn(&format!(
                                    "Boot Animation & Startup Sound update failed: {err}"
                                ));
                                (None, RuntimeCapabilityState::Unavailable)
                            }
                        }
                    }
                    HardwareBackendSlot::Simulator(_) => {
                        (None, RuntimeCapabilityState::Unavailable)
                    }
                };
                if let Some(win) = self.windows.personalization.as_ref() {
                    win.with_view_mut(|v| {
                        v.snapshot.boot_animation_enabled = state;
                        v.snapshot.boot_animation_capability = cap;
                    });
                }
            }
            ViewAction::ChooseCustomBootLogo => {
                let boot_on = self
                    .windows
                    .personalization
                    .as_ref()
                    .and_then(|w| w.with_view(|v| v.snapshot.boot_animation_enabled));
                if let Some(path) = pick_boot_logo_file() {
                    match apply_custom_boot_logo_file(&path, boot_on) {
                        Ok(info) => {
                            if let Some(win) = self.windows.personalization.as_ref() {
                                win.with_view_mut(|v| {
                                    v.snapshot.boot_logo_format =
                                        Some(info.format.label().to_owned());
                                    v.snapshot.boot_logo_status =
                                        Some("Restart to apply".to_owned());
                                });
                            }
                        }
                        Err(err) => {
                            self.log
                                .logger()
                                .warn(&format!("Custom boot logo apply rejected: {err}"));
                            if let Some(win) = self.windows.personalization.as_ref() {
                                win.with_view_mut(|v| {
                                    v.snapshot.boot_logo_status = Some(err);
                                });
                            }
                        }
                    }
                }
            }
            ViewAction::RestoreCustomBootLogo => match restore_default_boot_logo() {
                Ok(()) => {
                    // Preserve current firmware boot-sound setting matching PredatorSense reset.
                    if let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend
                        && let Ok(current) = runtime.read_boot_animation_and_sound()
                    {
                        let _ = runtime.set_boot_animation_and_sound(current);
                    }
                    if let Some(win) = self.windows.personalization.as_ref() {
                        win.with_view_mut(|v| {
                            v.snapshot.boot_logo_format = None;
                            v.snapshot.boot_logo_status = Some("Restart to apply".to_owned());
                        });
                    }
                }
                Err(err) => {
                    self.log
                        .logger()
                        .warn(&format!("Custom boot logo restore failed: {err}"));
                    if let Some(win) = self.windows.personalization.as_ref() {
                        win.with_view_mut(|v| {
                            v.snapshot.boot_logo_status = Some(err);
                        });
                    }
                }
            },
            ViewAction::ClearLogs => {
                self.log.logger().clear();
                self.sync_open_window_snapshots(WindowSurfaceId::Diagnostics);
            }
            ViewAction::ToggleDiagnosticsSection(sec) => {
                let next = !self.state.diagnostics_expansion.is_expanded(sec);
                self.state.diagnostics_expansion.set_expanded(sec, next);
            }
            _ => {}
        }
        false
    }

    /// Routes an `HwViewAction` from any open Group-2 window through `AppState` and backend.
    pub fn handle_hw_view_action(&mut self, action: HwViewAction) {
        match action {
            HwViewAction::CloseWindow(id) => {
                self.windows
                    .close_surface(id, &mut self.state.window_coordinator);
                if matches!(
                    id,
                    WindowSurfaceId::FanCurve | WindowSurfaceId::NativeEcStageEditor
                ) {
                    self.sync_fan_window_demand();
                } else {
                    let _ = self.sync_telemetry_demand();
                }
            }
            HwViewAction::OpenWindow(id) => {
                self.open_window(id);
            }
            HwViewAction::OpenGameConfig(_id) => {
                self.open_window(WindowSurfaceId::GameConfig);
            }
            HwViewAction::OpenGameDiscovery(_store) => {
                self.open_window(WindowSurfaceId::GameDiscovery);
            }
            HwViewAction::OpenNativeEcStageEditor => {
                self.open_window(WindowSurfaceId::NativeEcStageEditor);
            }
            HwViewAction::SelectPerformanceMode(mode) => {
                let now_ms = now_ns() / 1_000_000;
                if let Some(env) = self.state.request_power_mode(mode, now_ms) {
                    self.dispatch_envelope(env, now_ms);
                    self.persist_state();
                    self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                }
            }
            HwViewAction::ApplyTuningProfile {
                mode,
                pl1_watts,
                pl2_watts,
                tau_index: _,
                gpu_power_cap_watts,
                gpu_mode_tile,
            } => {
                let now_ms = now_ns() / 1_000_000;
                if let Some(env) = self.state.request_power_mode(mode, now_ms) {
                    self.dispatch_envelope(env, now_ms);
                }
                if pl1_watts.is_some() || pl2_watts.is_some() {
                    self.send_command(
                        HardwareCommand::SetCpuPowerLimits {
                            pl1_watts: pl1_watts.and_then(|v| u32::try_from(v).ok()),
                            pl2_watts: pl2_watts.and_then(|v| u32::try_from(v).ok()),
                            tau_seconds: None,
                        },
                        Some("cpu_power_limits"),
                    );
                }
                self.send_command(
                    HardwareCommand::SetGpuPowerCapWatts(gpu_power_cap_watts),
                    Some("gpu_power_cap"),
                );
                self.send_command(
                    HardwareCommand::SetGpuModeTile(gpu_mode_tile),
                    Some("gpu_mux"),
                );
                self.persist_state();
            }
            HwViewAction::SetGpuPowerCapWatts(watts) => {
                self.send_command(
                    HardwareCommand::SetGpuPowerCapWatts(watts),
                    Some("gpu_power_cap"),
                );
            }
            HwViewAction::SetGpuModeTile(tile) => {
                self.send_command(HardwareCommand::SetGpuModeTile(tile), Some("gpu_mux"));
            }
            HwViewAction::CommitCpuThermalLimit {
                enabled,
                target_celsius,
                reset,
            } => {
                self.send_command(
                    HardwareCommand::SetCpuThermalLimit {
                        enabled: enabled && !reset,
                        target_celsius: if reset {
                            None
                        } else {
                            target_celsius.and_then(|v| u8::try_from(v).ok())
                        },
                    },
                    Some("cpu_thermal_limit"),
                );
            }
            HwViewAction::SelectFanMode(mode) => {
                self.send_command(
                    HardwareCommand::Fan(FanCommand::SetMode(mode)),
                    Some("fan_mode"),
                );
            }
            HwViewAction::SetCoolBoost(enabled) => {
                self.send_command(
                    HardwareCommand::Fan(FanCommand::SetCoolBoost(enabled)),
                    Some("cool_boost"),
                );
            }
            HwViewAction::ResetFanProfile(_) => {
                self.send_command(
                    HardwareCommand::Fan(FanCommand::RestoreFactory),
                    Some("fan_mode"),
                );
            }
            HwViewAction::SetOverlayEnabled(enabled) => {
                if enabled {
                    let _ = self.overlay.start();
                } else {
                    self.overlay.stop();
                }
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.enabled = enabled;
                });
                let _ = self.sync_telemetry_demand();
                self.sync_open_window_snapshots(WindowSurfaceId::Metrics);
            }
            HwViewAction::SetOverlayTheme(theme) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.theme = theme;
                });
                self.overlay.refresh_appearance();
            }
            HwViewAction::SetOverlayScale(scale) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.scale_percent = u32::from(scale.clamp(50, 300));
                });
                self.overlay.refresh_appearance();
            }
            HwViewAction::SetOverlayOpacity(opacity) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.background_opacity_percent = u32::from(opacity.min(100));
                });
                self.overlay.refresh_appearance();
            }
            HwViewAction::SetOverlayTextOpacity(opacity) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.text_opacity_percent = u32::from(opacity.min(100));
                });
                self.overlay.refresh_appearance();
            }
            HwViewAction::SetOverlayPosition {
                horizontal,
                vertical,
            } => {
                let h = match horizontal {
                    OverlayHorizontalAnchor::Left => "Left",
                    OverlayHorizontalAnchor::Center => "Center",
                    OverlayHorizontalAnchor::Right => "Right",
                };
                let v = match vertical {
                    OverlayVerticalAnchor::Top => "Top",
                    OverlayVerticalAnchor::Center => "Center",
                    OverlayVerticalAnchor::Bottom => "Bottom",
                };
                self.overlay.reposition(h, v, true);
            }
            HwViewAction::SetOverlayOrientation(orient) => {
                let mapped = match orient {
                    OverlayOrientation::Horizontal => ConfigOverlayOrientation::Horizontal,
                    OverlayOrientation::Vertical => ConfigOverlayOrientation::Vertical,
                };
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.orientation = mapped;
                });
                self.overlay.refresh_appearance();
            }
            HwViewAction::SetOverlayEntryGap(gap) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.entry_gap_pixels = u32::from(gap.min(64));
                });
                self.overlay.refresh_appearance();
            }
            HwViewAction::SetOverlayShowFps(show) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.show_fps = show;
                });
                self.overlay.refresh_appearance();
            }
            HwViewAction::SetOverlayShowCpu(show) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.show_cpu_metrics = show;
                });
                self.overlay.refresh_appearance();
            }
            HwViewAction::SetOverlayShowGpu(show) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.show_gpu_metrics = show;
                });
                self.overlay.refresh_appearance();
            }
            HwViewAction::SetOverlayShowHeaders(show) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.show_headers = show;
                });
                self.overlay.refresh_appearance();
            }
            HwViewAction::SetOverlayShowLabels(show) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.show_labels = show;
                });
                self.overlay.refresh_appearance();
            }
            HwViewAction::UpdateSteamGridDbApiKey(raw_key) => {
                let trimmed = raw_key.trim();
                let opt = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                };
                if let Err(err) = self.store.set_steam_grid_db_api_key(opt) {
                    self.log
                        .logger()
                        .warn(&format!("Failed to seal API key: {err}"));
                }
            }
            HwViewAction::ToggleFavorite(game_id) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    if let Some(g) = cfg.games.profiles.iter_mut().find(|g| g.id == game_id) {
                        g.is_favorite = !g.is_favorite;
                    }
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Games);
            }
            HwViewAction::RemoveGame(game_id) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.games.profiles.retain(|g| g.id != game_id);
                });
                self.sync_game_watcher_lifecycle();
                self.sync_open_window_snapshots(WindowSurfaceId::Games);
            }
            HwViewAction::SetLightingBrightness { device, percent } => {
                let clamped = u32::from(percent.min(100));
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.mode_brightness = clamped;
                });
                let device_key = match device {
                    crate::views_hw::common::LightingTargetDevice::Keyboard => "keyboard",
                    crate::views_hw::common::LightingTargetDevice::TurboKey => "turbo_key",
                    crate::views_hw::common::LightingTargetDevice::CoverLogo => "cover",
                    crate::views_hw::common::LightingTargetDevice::LightBar => "light_bar",
                };
                let matching =
                    self.store
                        .snapshot()
                        .lighting
                        .devices
                        .iter()
                        .find_map(|(id, cfg)| {
                            id.eq_ignore_ascii_case(device_key).then(|| {
                                let mut next = cfg.clone();
                                next.brightness = clamped;
                                (id.clone(), next)
                            })
                        });
                if let Some((device_id, settings)) = matching
                    && let Some(host) = self.ensure_lighting_host()
                {
                    let _ = host.submit(LightingHostCommand::ApplyDevice {
                        device_id,
                        settings: Box::new(settings),
                    });
                }
            }
            HwViewAction::SaveLightingModeColor { mode, color } => {
                let key = format!("{mode:?}");
                let hex = format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.power_mode_colors.insert(key, hex);
                });
            }
            HwViewAction::ResetLightingModeColors => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.power_mode_colors.clear();
                });
            }
            HwViewAction::TriggerOverlayHotkey => {
                let _ = self.overlay.toggle();
            }
            _ => {}
        }
    }

    /// Drains actions from all open Group-1 and Group-2 windows.
    /// Returns `true` when the application should exit cleanly.
    pub fn drain_window_actions(&mut self) -> bool {
        let (g1, g2) = self.windows.drain_actions();
        for action in g1 {
            if self.handle_view_action(action) {
                return true;
            }
        }
        for action in g2 {
            self.handle_hw_view_action(action);
        }
        false
    }

    pub fn handle_power_event(&mut self, evt: SessionPowerEvent) {
        let now_ms = now_ns() / 1_000_000;
        match &mut self.backend {
            HardwareBackendSlot::Simulator(sim) => {
                let suspended = matches!(evt, SessionPowerEvent::Suspend);
                let ev = sim.set_suspended(suspended);
                self.state.apply_hardware_event(ev, now_ms);
            }
            HardwareBackendSlot::Production {
                runtime, events, ..
            } => {
                match evt {
                    SessionPowerEvent::Suspend => runtime.notify_suspend(),
                    SessionPowerEvent::ResumeCritical
                    | SessionPowerEvent::ResumeInteractive
                    | SessionPowerEvent::ResumeAutomatic => {
                        if let Err(err) = runtime.notify_resume() {
                            self.log
                                .logger()
                                .warn(&format!("Resume reconciliation reported: {err}"));
                        }
                        if let Some(host) = self.lighting_host.as_ref() {
                            let _ = host.submit(LightingHostCommand::ReassertResume);
                        }
                    }
                }
                while let Ok(ev) = events.try_recv() {
                    self.state.apply_hardware_event(ev, now_ms);
                }
            }
        }
    }

    /// Explicit ordered shutdown: close all 23 windows -> tear down overlay ->
    /// restore simulator/backend state -> flush coalesced config -> stop logger.
    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.game_hook = None;
        if let Some(host) = self.lighting_host.take() {
            let _ = host.shutdown();
        }
        if self.game_session.is_active() {
            let _ = self.restore_active_game_session();
        }
        self.fan_window_telemetry.dispose();
        self.windows.close_all();
        self.overlay.shutdown();
        match &mut self.backend {
            HardwareBackendSlot::Simulator(sim) => {
                let _ = sim.handle_command(CommandEnvelope {
                    request_id: RequestId(u64::MAX),
                    expected_generation: Some(sim.generation),
                    supersede_key: None,
                    command: HardwareCommand::ShutdownAndRestore,
                });
            }
            HardwareBackendSlot::Production { runtime, .. } => {
                let _ = runtime.shutdown_and_restore();
            }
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
    core.sync_game_watcher_lifecycle();

    let is_light_theme = matches!(
        core.state.theme,
        ApplicationTheme::Light | ApplicationTheme::Paper
    );
    let tray_cfg = TrayHostConfig {
        tooltip: format!("PreySense {}", preysense_defs::APP_VERSION),
        locale: core.locale,
        is_light_theme,
        icon_path: None,
        install_keyboard_hook: false,
        retain_d3d11_module: false,
        ..TrayHostConfig::default()
    };
    let Some(mut tray) = TrayHost::create(tray_cfg) else {
        core.log.logger().critical("Failed to create TrayHost.");
        core.shutdown();
        return 1;
    };
    let mut hotkey_sync = HotkeyHostSync::default();
    let mut hid_loop: Option<HidModeKeyLoop> = None;
    if options.simulate.is_none() {
        let report =
            hotkey_sync.sync_from_preferences(&core.store.snapshot().hotkeys, tray.hotkeys_mut());
        for err in report.errors {
            core.log
                .logger()
                .warn(&format!("Global hotkey registration issue: {err:?}"));
        }
        let coordinator = Arc::new(HotkeyCoordinator::default());
        let turbo_watcher = Arc::new(TurboKeyWatcher::new(Arc::clone(&coordinator)));
        let mode_tx = tray.event_sender();
        turbo_watcher.set_on_turbo_key(move |_| {
            let _ = mode_tx.try_send(TrayEvent::ModeKeyPressed);
        });
        let dash_tx = tray.event_sender();
        match HidModeKeyLoop::start(turbo_watcher, coordinator, move || {
            let _ = dash_tx.try_send(TrayEvent::ShowDashboard);
        }) {
            Ok(loop_handle) => hid_loop = Some(loop_handle),
            Err(err) => core
                .log
                .logger()
                .warn(&format!("HID mode key watcher unavailable: {err}")),
        }
    }
    let wake_handle = instance_guard.wake_event_handle();

    if !options.start_minimized {
        core.show_dashboard();
    }

    let mut msg = MSG::default();
    let mut quit = false;
    while !quit {
        if let Some(h) = wake_handle {
            let handles = [h];
            // SAFETY: Valid owned auto-reset kernel event handle kept alive by `instance_guard`;
            // blocks with 0% CPU and zero polling timers, eliminating the dedicated wake thread.
            let wait = unsafe {
                MsgWaitForMultipleObjectsEx(
                    Some(&handles),
                    INFINITE,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                )
            };
            if wait == WAIT_OBJECT_0 {
                core.show_dashboard();
            }
            // SAFETY: Standard Win32 message drain loop on the UI thread.
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() } {
                if msg.message == WM_QUIT {
                    quit = true;
                    break;
                }
                // SAFETY: Standard Win32 message translation and dispatch on the UI thread.
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        } else {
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
        }

        for evt in tray.drain_events() {
            if matches!(evt, TrayEvent::HidDeviceChanged { arrived: true })
                && let Some(loop_handle) = hid_loop.as_ref()
            {
                loop_handle.notify_device_arrived();
            }
            if core.handle_tray_event(evt) {
                quit = true;
            }
        }
        if core.drain_window_actions() {
            quit = true;
        }
        core.poll_game_events();
    }

    if let Some(mut loop_handle) = hid_loop.take() {
        let _ = loop_handle.stop();
    }
    hotkey_sync.unregister_all(tray.hotkeys_mut());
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
        assert_eq!(core.windows.open_count(), 0);
        assert!(!core.has_any_graphics_surface());
        assert!(!core.overlay.is_allocated());
        assert!(!core.log.logger().is_worker_started());

        let quit = core.handle_view_action(ViewAction::SetPowerMode(PowerMode::Performance));
        assert!(!quit);
        assert_eq!(core.state.active_mode, PowerMode::Performance);

        // Mode key cycles power mode deterministically through the simulator.
        assert!(!core.handle_tray_event(TrayEvent::ModeKeyPressed));
        assert_eq!(core.state.active_mode, PowerMode::Turbo);

        // Independent PL1/PL2 tuning action routes cleanly without clamping PL2 >= PL1
        // (mode switch to Balanced is queued safely by ManualModeScheduler cooldown).
        core.handle_hw_view_action(HwViewAction::ApplyTuningProfile {
            mode: PowerMode::Balanced,
            pl1_watts: Some(120),
            pl2_watts: Some(60),
            tau_index: 2,
            gpu_power_cap_watts: Some(115),
            gpu_mode_tile: preysense_contracts::GpuModeTile::Auto,
        });
        let sim = core.backend.simulator().expect("simulator active");
        assert_eq!(sim.cpu_pl1_watts, 120);
        assert_eq!(sim.cpu_pl2_watts, 60);
        assert_eq!(sim.gpu_power_cap_watts, Some(115));

        // Closing unknown/dormant surfaces is safe and leaves open_count at 0.
        core.handle_hw_view_action(HwViewAction::CloseWindow(WindowSurfaceId::FanCurve));
        assert_eq!(core.windows.open_count(), 0);

        // Exercise secondary window persistence, DPAPI sealing, and v4 rollback export.
        let _ = core.handle_view_action(ViewAction::SetUsbChargingCutoff(30));
        let _ = core.handle_view_action(ViewAction::ExportConfigV4);
        core.handle_hw_view_action(HwViewAction::UpdateSteamGridDbApiKey(
            "  test-secret  ".into(),
        ));
        core.handle_hw_view_action(HwViewAction::SetOverlayScale(125));
        core.handle_hw_view_action(HwViewAction::SetLightingBrightness {
            device: crate::views_hw::common::LightingTargetDevice::Keyboard,
            percent: 75,
        });
        assert!(dir.join("preysense.v4.export.json").exists());
        assert_eq!(
            core.store
                .snapshot()
                .battery
                .usb_power_off_charging_cutoff_percent,
            30
        );
        assert_eq!(core.store.snapshot().overlay.scale_percent, 125);
        assert_eq!(core.store.snapshot().lighting.mode_brightness, 75);

        core.shutdown();
        let saved = fs::read_to_string(dir.join("preysense.json")).expect("saved config");
        assert!(saved.contains("\"SchemaVersion\": 5"));
        assert!(!saved.contains("test-secret"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn production_lazy_open_and_shutdown_touches_zero_hardware_or_graphics() {
        let dir = std::env::temp_dir().join(format!(
            "preysense_app_host_prod_lazy_{}_{}",
            std::process::id(),
            now_ns()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");

        let opts = AppHostOptions {
            start_minimized: true,
            simulate: None,
            config_path: dir.join("preysense.json"),
            log_dir: Some(dir.clone()),
        };
        let mut core = AppRuntimeCore::open(&opts).expect("open lazy production core");
        assert!(matches!(
            core.backend,
            HardwareBackendSlot::Production { .. }
        ));
        assert_eq!(core.windows.open_count(), 0);
        assert_eq!(core.last_telemetry_demand, TelemetryDemand::NONE);
        assert!(!core.has_any_graphics_surface());
        assert!(!core.overlay.is_allocated());
        assert!(!core.log.logger().is_worker_started());
        // Zero-demand refresh must be a no-op with zero hardware probes.
        core.refresh_telemetry_for_demand(TelemetryDemand::NONE);
        assert!(core.state.latest_telemetry.is_none());
        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn foreground_activation_applies_game_mode_keeps_on_alt_tab_and_restores_on_exit() {
        let dir = std::env::temp_dir().join(format!(
            "preysense_app_host_game_session_{}_{}",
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
        core.state.active_mode = PowerMode::Balanced;
        core.store
            .update(|cfg| {
                let alpha: ConfigGameProfile = serde_json::from_value(serde_json::json!({
                    "Id": "game-a",
                    "ExecutablePath": r"C:\Games\Alpha\Alpha.exe",
                    "DisplayName": "Alpha",
                    "PowerMode": PowerMode::Turbo.to_wmi_byte(),
                    "Enabled": true,
                    "ApplyCpuLimits": true,
                    "CpuPl1Watts": 110,
                    "CpuPl2Watts": 70
                }))
                .expect("alpha profile");
                let beta: ConfigGameProfile = serde_json::from_value(serde_json::json!({
                    "Id": "game-b",
                    "ExecutablePath": r"C:\Games\Beta\Beta.exe",
                    "DisplayName": "Beta",
                    "PowerMode": PowerMode::Performance.to_wmi_byte(),
                    "Enabled": true
                }))
                .expect("beta profile");
                cfg.games.profiles.push(alpha);
                cfg.games.profiles.push(beta);
            })
            .expect("seed profiles");
        core.sync_game_watcher_lifecycle();

        // Game A launch applies Turbo and independent PL1/PL2.
        core.handle_foreground_activation_with(
            &ForegroundActivation {
                process_id: 1001,
                executable_path: PathBuf::from(r"C:\Games\Alpha\Alpha.exe"),
            },
            |_| true,
        );
        assert!(core.game_session.is_active());
        assert_eq!(core.state.active_mode, PowerMode::Turbo);
        assert_eq!(core.backend.simulator().expect("sim").cpu_pl1_watts, 110);
        assert_eq!(core.backend.simulator().expect("sim").cpu_pl2_watts, 70);

        // Alt-tab while Game A PID is still alive preserves the session.
        core.handle_foreground_activation_with(
            &ForegroundActivation {
                process_id: 2002,
                executable_path: PathBuf::from(r"C:\Windows\explorer.exe"),
            },
            |pid| pid == 1001,
        );
        assert!(core.game_session.is_active());
        assert_eq!(core.state.active_mode, PowerMode::Turbo);

        // Switch directly to Game B: keeps original pre-game baseline (Balanced).
        core.handle_foreground_activation_with(
            &ForegroundActivation {
                process_id: 3003,
                executable_path: PathBuf::from(r"C:\Games\Beta\Beta.exe"),
            },
            |pid| pid == 3003,
        );
        assert_eq!(
            core.game_session
                .active_profile()
                .as_ref()
                .map(|p| p.id.as_str()),
            Some("game-b")
        );
        assert_eq!(
            core.game_session
                .captured_global_config()
                .map(|g| g.power_mode),
            Some(PowerMode::Balanced.to_wmi_byte())
        );

        // Game B exit (PID no longer alive) restores Balanced.
        core.handle_foreground_activation_with(
            &ForegroundActivation {
                process_id: 2002,
                executable_path: PathBuf::from(r"C:\Windows\explorer.exe"),
            },
            |_| false,
        );
        assert!(!core.game_session.is_active());
        assert_eq!(core.state.active_mode, PowerMode::Balanced);

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}
