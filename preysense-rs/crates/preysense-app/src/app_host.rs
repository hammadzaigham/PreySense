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

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use preysense_config::schema::{
    AccentColorMode, ConfigurationStore, GameProfile as ConfigGameProfile,
    GameStorePlatform as ConfigGameStorePlatform, ModeKeyBehaviorConfig, ModeTuningProfile,
    OverlayOrientation as ConfigOverlayOrientation, OverlaySlot as ConfigOverlaySlot,
    SoftwareFanResponseMode, SparseField, SparseOverride, V4NativeEcStage, V4SoftwareCoolingPoint,
    WindowsPowerMode, pack_native_stages, pack_software_curve,
};
use preysense_contracts::{
    ApplicationTheme, CommandEnvelope, CommandOutcome, FanCommand, GpuModeTile, GpuMuxMode,
    HardwareBackend, HardwareBackendError, HardwareCommand, HardwareEvent, ModeKeyBehavior,
    PowerMode, PowerSourceKind, RequestId, RuntimeCapabilityState, SystemClock, TelemetryDemand,
    TransportDomain, TransportHealthState,
};
use preysense_core::battery::{BatteryPowerReader, BatteryService};
use preysense_core::diagnostics::{
    BatteryAcDiagnosticsSection, CpuPowerDiagnosticsSection, DiagnosticCapabilityItem,
    DiagnosticCapabilityStatus, FansThermalDiagnosticsSection, GpuDisplayDiagnosticsSection,
    HardwareDiagnosticsReport, LightingEcDiagnosticsSection, format_diagnostics_markdown,
    sanitize_diagnostic_text,
};
use preysense_core::display::DisplayManager;
use preysense_core::games::launcher::GameLauncher;
use preysense_core::games::matcher::GameProfileMatcher;
use preysense_core::games::profile::{
    GameProfile as CoreGameProfile, GameStorePlatform as CoreGameStorePlatform,
};
use preysense_core::games::scanner::GameDirectoryScanner;
use preysense_core::games::session::{GameSessionCoordinator, GlobalTuningSnapshot};
use preysense_core::hardware_runtime::{
    BoxBatteryConfigStore, BoxBatterySleepGuard, BoxBatteryTelemetrySource, BoxBatteryWmiTransport,
    BoxDisplayOsAdapter, HardwareRuntime, HardwareRuntimeConfig, HardwareRuntimeFactory,
    RuntimeSubsystems, ThreadedMtaWmiSession,
};
use preysense_core::telemetry::TelemetryDemandTracker;
use preysense_core::updater::{UpdateCoordinator, UpdateSettings, UpdateState};
use preysense_i18n::Locale;
use preysense_lighting::devices::{
    LightingControllerBackends, OemLightingController, Win32HidTransportOpener,
};
use preysense_lighting::win32_adapters::{
    Win32NamedPipeTransport, WmiEcDiscoverySource, WmiSessionFactory,
};
use preysense_platform::hid::{DeviceChangeKind, HidArrivalHub};
use preysense_platform::windows::Win32::Foundation::{HWND, WAIT_OBJECT_0};
use preysense_platform::windows::Win32::System::Threading::INFINITE;
use preysense_platform::windows::Win32::UI::Shell::ShellExecuteW;
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    PM_REMOVE, PeekMessageW, QS_ALLINPUT, SW_SHOWNORMAL, TranslateMessage, WM_QUIT,
};
use preysense_platform::windows_core::HSTRING;
use preysense_ui::dpi::enable_per_monitor_v2_dpi_awareness;
use preysense_ui::theme::{CustomThemePalette, Rgba, ThemeTokens};
use preysense_ui::window::{BackdropMode, clipboard_set_text, is_glass_backdrop_supported};

use crate::app_state::AppState;
use crate::cli::SHOW_APP_EVENT_NAME;
use crate::crash_report::format_startup_failure_report;
use crate::game_config_state::GameConfigDraft;
use crate::game_library_view_state::{GameSortEntry, GameStoreKind};
use crate::hotkey_capture::KeyboardShortcut;
use crate::hotkey_codes::{HotkeyAction, HotkeyCoordinator, PredatorShortcutBindings};
use crate::services::acer_model::read_live_identity;
use crate::services::app_logger::AppLogSession;
use crate::services::battery_platform::{
    ConfigBatteryStore, SystemBatterySleepGuard, Win32BatteryTelemetrySource, WmiBatteryTransport,
    read_live_battery_details,
};
use crate::services::boot_logo::{
    apply_custom_boot_logo_file, pick_boot_logo_file, probe_boot_logo_capability,
    restore_default_boot_logo,
};
use crate::services::config_sync::{
    apply_config_to_app_state, portable_config_path_for_exe, sync_app_state_to_config,
};
use crate::services::display_platform::{Win32DisplayOsAdapter, read_active_display_summary};
use crate::services::fan_window_telemetry::FanWindowTelemetry;
use crate::services::game_launch_watcher::{
    ForegroundActivation, ForegroundWinEventHook, query_process_image_path,
};
use crate::services::game_platform::Win32GameProcessLauncher;
use crate::services::hid_arrival_watcher::HidDeviceArrivalWatcher;
use crate::services::hid_mode_key_loop::HidModeKeyLoop;
use crate::services::hotkey_host::HotkeyHostSync;
use crate::services::http_client::{ParsedHttpsUrl, WinHttpUpdateTransport};
use crate::services::keyboard_activity::KeyboardActivityMonitor;
use crate::services::lighting_host::{LightingHost, LightingHostCommand};
use crate::services::overlay_bridge::OverlayServiceBridge;
use crate::services::popup_glass_backdrop;
use crate::services::simulator::{HardwareSimulator, SimulatorScenario};
use crate::services::startup_service::{
    SystemSchtasksRunner, is_startup_task_registered, register_startup_task,
    unregister_startup_task,
};
use crate::services::turbo_key_watcher::TurboKeyWatcher;
use crate::tray_host::{
    SessionPowerEvent, SingleInstanceGuard, TrayEvent, TrayHost, TrayHostConfig,
};
use crate::update_policy::{
    ReleaseVersion as UiReleaseVersion, UpdateReleaseInfo as UiUpdateReleaseInfo,
    is_trusted_github_url,
};
use crate::views::battery_window::BatterySnapshot;
use crate::views::common::{NativeViewWindow, ViewAction, ViewContext};
use crate::views::dashboard::{BatteryCardState, DashboardSnapshot};
use crate::views::diagnostics_window::DiagnosticsSnapshot;
use crate::views::hotkeys::{HOTKEY_ROW_ORDER, HotkeyRowData, HotkeysSnapshot};
use crate::views::personalization::PersonalizationSnapshot;
use crate::views::settings::SettingsSnapshot;
use crate::views::update_window::UpdateSnapshot;
use crate::views::{CustomModalSpec, CustomModalView, ModalKind};
use crate::views_hw::common::{
    HwViewAction, HwViewContext, LightingTargetDevice, OverlayHorizontalAnchor, OverlayOrientation,
    OverlayVerticalAnchor,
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

fn read_cpu_model_name() -> Option<String> {
    use preysense_platform::windows::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
    };
    use preysense_platform::windows_core::w;
    let mut buf = [0u16; 256];
    let mut size_bytes = (buf.len() * 2) as u32;
    // SAFETY: Passive registry read of `ProcessorNameString` into writable stack buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size_bytes),
        )
    };
    if status.is_err() || size_bytes < 2 {
        return None;
    }
    let units = (size_bytes as usize / 2).min(buf.len());
    let end = buf[..units].iter().position(|&c| c == 0).unwrap_or(units);
    let name = String::from_utf16_lossy(&buf[..end]).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

fn format_utc_timestamp(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let secs_of_day = unix_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;
    // Howard Hinnant's civil-from-days conversion (proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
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

fn mode_config_key(mode: PowerMode) -> &'static str {
    match mode {
        PowerMode::Quiet => "Quiet",
        PowerMode::Eco => "Eco",
        PowerMode::Balanced => "Balanced",
        PowerMode::Performance => "Performance",
        PowerMode::Turbo => "Turbo",
    }
}

fn device_lighting_key(device: LightingTargetDevice) -> &'static str {
    match device {
        LightingTargetDevice::Keyboard => "keyboard",
        LightingTargetDevice::TurboKey => "turbo_key",
        LightingTargetDevice::CoverLogo => "cover",
        LightingTargetDevice::LightBar => "light_bar",
    }
}

fn rgba_to_hex(color: Rgba) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b)
}

fn snap_usb_cutoff(percent: u8) -> u32 {
    match percent {
        0..=5 => 0,
        6..=15 => 10,
        16..=25 => 20,
        _ => 30,
    }
}

fn shell_open_target(target: &str) {
    let verb = HSTRING::from("open");
    let file = HSTRING::from(target);
    // SAFETY: `verb` and `file` are valid NUL-terminated UTF-16 `HSTRING` buffers
    // owned for the full duration of `ShellExecuteW`.
    unsafe {
        let _ = ShellExecuteW(None, &verb, &file, None, None, SW_SHOWNORMAL);
    }
}

fn mode_key_behavior_to_config(b: ModeKeyBehavior) -> ModeKeyBehaviorConfig {
    match b {
        ModeKeyBehavior::Cycle => ModeKeyBehaviorConfig::Cycle,
        ModeKeyBehavior::ToggleTurbo => ModeKeyBehaviorConfig::ToggleTurbo,
        ModeKeyBehavior::TogglePerformance => ModeKeyBehaviorConfig::TogglePerformance,
    }
}

fn mode_key_behavior_from_config(b: ModeKeyBehaviorConfig) -> ModeKeyBehavior {
    match b {
        ModeKeyBehaviorConfig::Cycle => ModeKeyBehavior::Cycle,
        ModeKeyBehaviorConfig::ToggleTurbo => ModeKeyBehavior::ToggleTurbo,
        ModeKeyBehaviorConfig::TogglePerformance => ModeKeyBehavior::TogglePerformance,
    }
}

fn windows_power_mode_from_u8(raw: u8) -> WindowsPowerMode {
    match raw {
        0 => WindowsPowerMode::Efficiency,
        1 => WindowsPowerMode::Balanced,
        2 => WindowsPowerMode::Performance,
        _ => WindowsPowerMode::Unchanged,
    }
}

fn tau_seconds_from_index(idx: u8) -> u32 {
    const TAU_TABLE: [u32; 9] = [1, 2, 5, 10, 28, 56, 128, 256, 449];
    TAU_TABLE.get(usize::from(idx)).copied().unwrap_or(28)
}

fn apply_draft_to_config_profile(target: &mut ConfigGameProfile, draft: &GameConfigDraft) {
    target.display_name = draft.display_name.trim().to_owned();
    target.executable_path = draft.game_executable.trim().to_owned();
    target.install_directory = non_empty_opt(draft.install_directory.clone());
    target.runtime_executables = draft.additional_executables.clone();
    target.launch_target = draft.explicit_launch_target.clone().and_then(non_empty_opt);
    target.launch_arguments = non_empty_opt(draft.launch_arguments.clone());
    target.working_directory = draft
        .explicit_working_directory
        .clone()
        .and_then(non_empty_opt);
    target.run_as_administrator = draft.run_as_admin;
    target.enabled = draft.enable_game_profile;
    target.power_mode = draft.power_mode.to_wmi_byte();
    target.apply_cpu_boost = draft.cpu_boost_override.is_some();
    target.cpu_boost_mode = draft.cpu_boost_override;
    target.apply_cpu_limits = draft.cpu_pl1_watts.is_some() || draft.cpu_pl2_watts.is_some();
    target.cpu_pl1_watts = draft
        .cpu_pl1_watts
        .and_then(|v| u32::try_from(v).ok())
        .map(|w| w.clamp(5, 250));
    target.cpu_pl2_watts = draft
        .cpu_pl2_watts
        .and_then(|v| u32::try_from(v).ok())
        .map(|w| w.clamp(5, 250));
    target.tau_seconds = draft
        .cpu_tau_seconds
        .and_then(|v| u32::try_from(v).ok())
        .map(|t| t.min(449));
    target.apply_gpu_limits = draft.gpu_power_limit_watts.is_some();
    target.gpu_power_cap_watts = draft
        .gpu_power_limit_watts
        .and_then(|v| u32::try_from(v).ok())
        .map(|w| w.max(5));
    target.apply_fan_override = draft.fan_mode_override.is_some();
    if let Some(fan_mode) = draft.fan_mode_override {
        target.fan_mode = fan_mode;
    }
}

fn core_profile_to_config(g: &CoreGameProfile) -> ConfigGameProfile {
    let mut out = ConfigGameProfile {
        id: g.id.clone(),
        executable_path: g.executable_path.clone(),
        display_name: g.display_name.clone(),
        power_mode: g.power_mode,
        enabled: g.enabled,
        is_favorite: g.is_favorite,
        date_added_utc: None,
        last_played_utc: None,
        apply_fan_override: g.apply_fan_override,
        fan_mode: g.fan_mode,
        apply_cpu_limits: g.apply_cpu_limits,
        cpu_pl1_watts: g
            .cpu_pl1_watts
            .and_then(|v| u32::try_from(v).ok())
            .map(|w| w.clamp(5, 250)),
        cpu_pl2_watts: g
            .cpu_pl2_watts
            .and_then(|v| u32::try_from(v).ok())
            .map(|w| w.clamp(5, 250)),
        tau_seconds: g
            .tau_seconds
            .and_then(|v| u32::try_from(v).ok())
            .map(|t| t.min(449)),
        apply_gpu_limits: g.apply_gpu_limits,
        gpu_power_cap_watts: g
            .gpu_power_cap_watts
            .and_then(|v| u32::try_from(v).ok())
            .map(|w| w.max(5)),
        apply_cpu_boost: g.apply_cpu_boost,
        cpu_boost_mode: g.cpu_boost_mode.and_then(|v| u8::try_from(v).ok()),
        apply_cpu_processor_policy: g.apply_cpu_processor_policy,
        cpu_p_core_max_frequency_mhz: g
            .cpu_p_core_max_frequency_mhz
            .and_then(|v| u32::try_from(v).ok()),
        cpu_e_core_max_frequency_mhz: g
            .cpu_e_core_max_frequency_mhz
            .and_then(|v| u32::try_from(v).ok()),
        runtime_executables: g.runtime_executables.clone(),
        launch_target: g.launch_target.clone(),
        launch_arguments: g.launch_arguments.clone(),
        working_directory: g.working_directory.clone(),
        run_as_administrator: g.run_as_administrator,
        steam_app_id: g.steam_app_id,
        store: g.store.map(|s| match s {
            CoreGameStorePlatform::Epic => ConfigGameStorePlatform::Epic,
            CoreGameStorePlatform::Gog => ConfigGameStorePlatform::Gog,
            CoreGameStorePlatform::Xbox => ConfigGameStorePlatform::Xbox,
            CoreGameStorePlatform::Steam => ConfigGameStorePlatform::Steam,
            CoreGameStorePlatform::Standalone => ConfigGameStorePlatform::Standalone,
        }),
        store_id: g.store_id.clone(),
        install_directory: g.install_directory.clone(),
        custom_artwork_path: g.custom_artwork_path.clone(),
        cached_artwork_path: g.cached_artwork_path.clone(),
        cached_landscape_artwork_path: g.cached_landscape_artwork_path.clone(),
        extra: serde_json::Map::new(),
    };
    if out.id.trim().is_empty() {
        out.id = format!("game_{}", now_ns());
    }
    out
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

fn build_dashboard_snapshot(
    state: &AppState,
    accepted_refresh_rate_hz: Option<u32>,
    auto_refresh_enabled: bool,
    simulate_mode: bool,
) -> DashboardSnapshot {
    let disp = if simulate_mode {
        None
    } else {
        Some(read_active_display_summary())
    };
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
        active_gpu_tile: state.active_gpu_tile,
        auto_refresh_enabled,
        active_adapter_name: disp.as_ref().and_then(|d| d.adapter_name.clone()),
        refresh_rates_hz: disp
            .as_ref()
            .filter(|d| !d.refresh_rates_hz.is_empty())
            .map(|d| d.refresh_rates_hz.clone())
            .unwrap_or_else(|| vec![60, 165, 240]),
        selected_refresh_rate_hz: state
            .pending_refresh_rate_hz
            .or(accepted_refresh_rate_hz)
            .or_else(|| disp.as_ref().and_then(|d| d.current_refresh_hz))
            .or(Some(240)),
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveModalKind {
    Generic,
    RefreshRateConfirm,
}

const REFRESH_CONFIRM_TIMEOUT: Duration = Duration::from_secs(15);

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
    selected_display_id: String,
    accepted_refresh_rate_hz: Option<u32>,
    previous_refresh_rate_hz: Option<u32>,
    refresh_confirm_deadline: Option<Instant>,
    active_modal: ActiveModalKind,
    run_on_startup: bool,
    preferred_backdrop: BackdropMode,
    reduced_motion: bool,
    hotkeys_dirty: bool,
    update_check_rx: Option<Receiver<UpdateSnapshot>>,
    discovery_cancel: Option<Arc<AtomicBool>>,
    discovery_rx: Option<Receiver<Vec<CoreGameProfile>>>,
    last_diagnostics_report: Option<HardwareDiagnosticsReport>,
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
        let reduced_motion = cfg
            .general
            .extra
            .get("ReducedMotion")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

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
            selected_display_id: "internal".to_owned(),
            accepted_refresh_rate_hz: None,
            previous_refresh_rate_hz: None,
            refresh_confirm_deadline: None,
            active_modal: ActiveModalKind::Generic,
            run_on_startup: false,
            preferred_backdrop: if is_glass_backdrop_supported() {
                BackdropMode::GlassAcrylic
            } else {
                BackdropMode::Solid
            },
            reduced_motion,
            hotkeys_dirty: false,
            update_check_rx: None,
            discovery_cancel: None,
            discovery_rx: None,
            last_diagnostics_report: None,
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
        let (has_profiles, matcher) = self.store.read(|cfg| {
            (
                !cfg.games.profiles.is_empty(),
                build_game_matcher(&cfg.games.profiles),
            )
        });
        self.game_matcher = matcher;
        if self.simulate_mode {
            return;
        }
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
            let phys_mem_factory = match &self.backend {
                HardwareBackendSlot::Production { runtime, .. } => {
                    let phys: Arc<dyn preysense_lighting::devices::PhysicalMemoryByteAccess> =
                        runtime.coordinator().backend().lighting_physical_memory();
                    Some(Arc::new(move || Some(Arc::clone(&phys)))
                        as preysense_lighting::win32_adapters::PhysicalMemoryFactory)
                }
                HardwareBackendSlot::Simulator(_) => None,
            };
            let wmi_factory: WmiSessionFactory =
                Arc::new(|| Ok(Box::new(ThreadedMtaWmiSession::acer_wmi())));
            let ec_source = Arc::new(WmiEcDiscoverySource::new(wmi_factory, phys_mem_factory));
            let controller = Arc::new(OemLightingController::new(LightingControllerBackends {
                hid_opener: Some(Arc::new(Win32HidTransportOpener)),
                ec_source: Some(ec_source),
                pipe_transport: Some(Arc::new(Win32NamedPipeTransport::new())),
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
        let (custom, glass_accent) = self.store.read(|cfg| {
            let custom = cfg
                .general
                .custom_theme
                .as_ref()
                .map(|p| CustomThemePalette {
                    background: p.background.clone(),
                    surface: p.surface.clone(),
                    control: p.control.clone(),
                    text: p.text.clone(),
                    secondary: p.secondary.clone(),
                    border: p.border.clone(),
                    accent: p.accent.clone(),
                });
            let glass_accent = (cfg.general.accent_mode == AccentColorMode::Custom)
                .then(|| Rgba::from_hex(&cfg.general.custom_accent_color))
                .flatten();
            (custom, glass_accent)
        });
        let allow_glass =
            is_glass_backdrop_supported() && self.preferred_backdrop != BackdropMode::Solid;
        ThemeTokens::resolve(self.state.theme, custom.as_ref(), glass_accent, allow_glass)
    }

    fn refresh_open_contexts(&self) {
        let theme = self.resolve_theme();
        popup_glass_backdrop::refresh_theme(&theme);
        let locale = self.locale;
        let temp_unit = self.state.temperature_unit;
        let reduced_motion = self.reduced_motion;
        let backdrop = self.preferred_backdrop;
        self.windows.refresh_open_contexts(
            |surface| {
                let mut ctx = ViewContext::new(surface, theme.clone(), locale);
                ctx.reduced_motion = reduced_motion;
                ctx
            },
            |_surface| HwViewContext {
                locale,
                theme: theme.clone(),
                temperature_unit: temp_unit,
                backdrop,
                ..HwViewContext::default()
            },
        );
    }

    pub fn take_hotkeys_dirty(&mut self) -> bool {
        std::mem::take(&mut self.hotkeys_dirty)
    }

    fn submit_lighting_device_from_config(&mut self, device: LightingTargetDevice) {
        let device_key = device_lighting_key(device);
        let settings = self.store.read(|cfg| {
            cfg.lighting
                .devices
                .get(device_key)
                .cloned()
                .unwrap_or_default()
        });
        if let Some(host) = self.ensure_lighting_host() {
            if settings.enabled {
                let _ = host.submit(LightingHostCommand::ApplyDevice {
                    device_id: device_key.to_owned(),
                    settings: Box::new(settings),
                });
            } else {
                let _ = host.submit(LightingHostCommand::ApplyOff {
                    device_id: device_key.to_owned(),
                });
            }
        }
    }

    fn build_diagnostics_report(&self) -> HardwareDiagnosticsReport {
        let (mode_brightness, backlight_timeout) = self.store.read(|cfg| {
            (
                cfg.lighting.mode_brightness as i32,
                cfg.lighting.keyboard.backlight_timeout_seconds as i32,
            )
        });
        let (model, bios, board, ec, driver_status, capabilities, warnings) = match &self.backend {
            HardwareBackendSlot::Simulator(sim) => (
                format!("Simulator ({:?})", sim.scenario),
                "SIM-1.0".to_owned(),
                "SimulatorBoard".to_owned(),
                "SIM-EC".to_owned(),
                "Simulated (hardware-free)".to_owned(),
                vec![DiagnosticCapabilityItem {
                    key: "simulator".to_owned(),
                    status: DiagnosticCapabilityStatus::Supported,
                    details: Some(format!("{:?}", sim.scenario)),
                }],
                Vec::new(),
            ),
            HardwareBackendSlot::Production { runtime, .. } => {
                let rt_cfg = runtime.coordinator().backend().config();
                let now_ms = rt_cfg.clock.monotonic_nanos() / 1_000_000;
                let lanes = runtime.transport_health().snapshot_all(now_ms);
                let mut caps = Vec::with_capacity(lanes.len());
                let mut warns = Vec::new();
                for lane in lanes {
                    let status = match lane.state {
                        TransportHealthState::Healthy => DiagnosticCapabilityStatus::Supported,
                        TransportHealthState::Slow => {
                            warns.push(format!(
                                "Transport slow: {} ({} ms)",
                                lane.domain.as_str(),
                                lane.in_flight_elapsed_ms
                            ));
                            DiagnosticCapabilityStatus::Supported
                        }
                        TransportHealthState::Stalled => {
                            warns.push(format!(
                                "Transport stalled: {} ({} ms)",
                                lane.domain.as_str(),
                                lane.in_flight_elapsed_ms
                            ));
                            DiagnosticCapabilityStatus::Unavailable
                        }
                        TransportHealthState::Unavailable => {
                            DiagnosticCapabilityStatus::Unsupported
                        }
                    };
                    caps.push(DiagnosticCapabilityItem {
                        key: format!("transport_{}", lane.domain.as_str().to_ascii_lowercase()),
                        status,
                        details: Some(format!("{:?}", lane.state)),
                    });
                }
                let driver_msg = if runtime.coordinator().backend().is_driver_initialized() {
                    "Initialized".to_owned()
                } else {
                    "Lazy / Standby".to_owned()
                };
                (
                    if rt_cfg.product_name.is_empty() {
                        "Unprobed (lazy standby)".to_owned()
                    } else {
                        rt_cfg.product_name.clone()
                    },
                    rt_cfg
                        .bios_version
                        .clone()
                        .unwrap_or_else(|| "Unknown".to_owned()),
                    rt_cfg
                        .board_product
                        .clone()
                        .unwrap_or_else(|| "Unknown".to_owned()),
                    rt_cfg
                        .ec_version
                        .clone()
                        .unwrap_or_else(|| "Unknown".to_owned()),
                    driver_msg,
                    caps,
                    warns,
                )
            }
        };
        let lighting_ec = LightingEcDiagnosticsSection {
            configured_rgb_brightness: Some(mode_brightness),
            backlight_timeout_seconds: Some(backlight_timeout),
            ..Default::default()
        };

        let cpu_model = if self.simulate_mode {
            "Simulated CPU".to_owned()
        } else {
            read_cpu_model_name().unwrap_or_else(|| "Unknown".to_owned())
        };
        let gpu_models: Vec<String> = if self.simulate_mode {
            vec!["Simulated GPU".to_owned()]
        } else {
            preysense_ui::renderer::enumerate_dxgi_adapters()
                .into_iter()
                .filter(|a| {
                    !a.is_software && a.vendor_id != preysense_ui::renderer::VENDOR_MICROSOFT_WARP
                })
                .map(|a| a.description)
                .collect()
        };

        HardwareDiagnosticsReport {
            manufacturer: "Acer".to_owned(),
            model,
            bios_version: bios,
            motherboard: board,
            ec_firmware_version: ec,
            windows_version: format!("Windows ({})", std::env::consts::ARCH),
            preysense_version: preysense_defs::APP_VERSION.to_owned(),
            cpu_model,
            gpu_models,
            driver_status,
            active_performance_mode: format!("{:?}", self.state.active_mode),
            power_source: format!("{:?}", self.state.power_source),
            capabilities,
            runtime_warnings: warnings,
            failures: Vec::new(),
            cpu_power: CpuPowerDiagnosticsSection::default(),
            gpu_display: GpuDisplayDiagnosticsSection::default(),
            fans_thermal: FansThermalDiagnosticsSection::default(),
            battery_ac: BatteryAcDiagnosticsSection::default(),
            lighting_ec,
            commit_revision: option_env!("PREYSENSE_GIT_SHA")
                .unwrap_or("rewrite/rust")
                .to_owned(),
            supported_performance_modes: PowerMode::ALL.iter().map(|m| format!("{m:?}")).collect(),
            generated_at_utc: format_utc_timestamp(now_ns() / 1_000_000_000),
            telemetry_backend: Some(if self.simulate_mode {
                "HardwareSimulator".to_owned()
            } else {
                "ProductionLazy".to_owned()
            }),
            ec_compatibility_profile: None,
        }
    }

    fn sanitized_diagnostics_markdown(&mut self) -> String {
        if self.last_diagnostics_report.is_none() {
            self.last_diagnostics_report = Some(self.build_diagnostics_report());
        }
        let report = self.last_diagnostics_report.as_ref().expect("report built");
        let raw = format_diagnostics_markdown(report);
        let user = std::env::var("USERNAME").ok();
        let host = std::env::var("COMPUTERNAME").ok();
        let profile = std::env::var("USERPROFILE").ok();
        let local_app = std::env::var("LOCALAPPDATA").ok();
        let app_data = std::env::var("APPDATA").ok();
        sanitize_diagnostic_text(
            &raw,
            user.as_deref(),
            host.as_deref(),
            profile.as_deref(),
            local_app.as_deref(),
            app_data.as_deref(),
        )
    }

    fn start_background_update_check(&mut self) {
        if self.simulate_mode {
            if let Some(win) = self.windows.update.as_ref() {
                win.with_view_mut(|v| {
                    v.set_snapshot(UpdateSnapshot {
                        state: UpdateState::UpToDate,
                        current_version: preysense_defs::APP_VERSION.to_owned(),
                        ..UpdateSnapshot::default()
                    });
                });
            }
            return;
        }
        if let Some(win) = self.windows.update.as_ref() {
            win.with_view_mut(|v| {
                v.set_snapshot(UpdateSnapshot {
                    state: UpdateState::Checking,
                    current_version: preysense_defs::APP_VERSION.to_owned(),
                    ..UpdateSnapshot::default()
                });
            });
        }
        let (tx, rx) = mpsc::channel();
        self.update_check_rx = Some(rx);
        let (skipped, freq) = self.store.read(|cfg| {
            (
                cfg.general.skipped_update_version.as_option().cloned(),
                cfg.general.update_check_frequency,
            )
        });
        let _ = std::thread::Builder::new()
            .name("preysense-update-check".to_owned())
            .spawn(move || {
                let mut coord = UpdateCoordinator::new();
                let mut settings = UpdateSettings {
                    frequency: freq,
                    skipped_update_version: skipped,
                    ..UpdateSettings::default()
                };
                let mut transport = WinHttpUpdateTransport;
                let now_unix = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()) as i64;
                let state = coord.check_now(
                    &mut transport,
                    preysense_defs::APP_VERSION,
                    &mut settings,
                    now_unix,
                    true,
                );
                let release = coord.available_release().and_then(|rel| {
                    let ver = UiReleaseVersion::parse(&rel.version.format_display())?;
                    Some(UiUpdateReleaseInfo {
                        version: ver,
                        tag_name: rel.tag_name.clone(),
                        published_at: rel.published_at.clone(),
                        html_url: rel.html_url.clone(),
                        release_notes: rel.release_notes.clone(),
                        asset_name: rel.asset_name.clone(),
                        download_url: rel.download_url.clone(),
                        asset_size_bytes: rel.asset_size_bytes,
                        expected_sha256: rel.expected_sha256.clone(),
                    })
                });
                let snap = UpdateSnapshot {
                    state,
                    current_version: preysense_defs::APP_VERSION.to_owned(),
                    release,
                    error_message: coord.last_error().map(ToOwned::to_owned),
                    ..UpdateSnapshot::default()
                };
                let _ = tx.send(snap);
            });
    }

    fn start_background_directory_scan(&mut self, directories: Vec<String>) {
        if let Some(prev) = self.discovery_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.discovery_cancel = Some(Arc::clone(&cancel));
        let roots: Vec<PathBuf> = directories
            .into_iter()
            .filter(|d| !d.trim().is_empty())
            .map(PathBuf::from)
            .collect();
        let existing: Vec<CoreGameProfile> = self
            .store
            .snapshot()
            .games
            .profiles
            .iter()
            .map(config_profile_to_core)
            .collect();
        let (tx, rx) = mpsc::channel();
        self.discovery_rx = Some(rx);
        let _ = std::thread::Builder::new()
            .name("preysense-game-scan".to_owned())
            .spawn(move || {
                let candidates =
                    GameDirectoryScanner.scan(&roots, &existing, 4, Some(cancel.as_ref()));
                let discovered: Vec<CoreGameProfile> = candidates
                    .into_iter()
                    .map(|c| CoreGameProfile {
                        display_name: c.display_name,
                        executable_path: c.primary_executable_path,
                        install_directory: Some(c.install_directory),
                        working_directory: c.working_directory,
                        runtime_executables: c.executable_paths,
                        store: Some(CoreGameStorePlatform::Standalone),
                        ..Default::default()
                    })
                    .collect();
                let _ = tx.send(discovered);
            });
    }

    /// Polls any non-blocking background update check or game discovery results.
    pub fn poll_background_tasks(&mut self) {
        if let Some(rx) = self.update_check_rx.as_ref()
            && let Ok(snap) = rx.try_recv()
        {
            self.state.update_available = snap.state == UpdateState::UpdateAvailable;
            if let Some(win) = self.windows.update.as_ref() {
                win.with_view_mut(|v| v.set_snapshot(snap));
            }
            self.update_check_rx = None;
            self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            self.sync_open_window_snapshots(WindowSurfaceId::Settings);
        }
        if let Some(rx) = self.discovery_rx.as_ref()
            && let Ok(discovered) = rx.try_recv()
        {
            let existing: Vec<CoreGameProfile> = self
                .store
                .snapshot()
                .games
                .profiles
                .iter()
                .map(config_profile_to_core)
                .collect();
            if let Some(win) = self.windows.game_discovery.as_ref() {
                win.with_view_mut(|v| v.set_results(discovered, &existing));
            }
            self.discovery_rx = None;
            self.discovery_cancel = None;
        }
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

    fn dispatch_envelope(&mut self, mut env: CommandEnvelope, now_ms: u64) -> Option<CommandOutcome> {
        let mut last_outcome = None;
        let cmd_debug = format!("{:?}", env.command);
        match &mut self.backend {
            HardwareBackendSlot::Simulator(sim) => {
                env.expected_generation = Some(sim.generation);
                for ev in sim.handle_command(env) {
                    if let HardwareEvent::CommandFinished(ref res) = ev {
                        last_outcome = Some(res.outcome);
                        if !matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
                            let detail = res.detail.as_deref().unwrap_or("");
                            self.log.logger().warn(&format!(
                                "Command {cmd_debug} finished with {:?}: {detail}",
                                res.outcome
                            ));
                        }
                    }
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
                let res = runtime.handle_command(env);
                last_outcome = Some(res.outcome);
                if !matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
                    let detail = res.detail.as_deref().unwrap_or("");
                    self.log.logger().warn(&format!(
                        "Command {cmd_debug} finished with {:?}: {detail}",
                        res.outcome
                    ));
                }
                while let Ok(ev) = events.try_recv() {
                    if let HardwareEvent::CommandFinished(ref fin) = ev {
                        last_outcome = Some(fin.outcome);
                    }
                    self.state.apply_hardware_event(ev, now_ms);
                }
            }
        }
        last_outcome
    }

    fn send_command(
        &mut self,
        command: HardwareCommand,
        supersede_key: Option<&str>,
    ) -> Option<CommandOutcome> {
        let id = RequestId(self.next_request_id);
        self.next_request_id = self.next_request_id.wrapping_add(1);
        let env = CommandEnvelope {
            request_id: id,
            expected_generation: Some(self.state.state_generation),
            supersede_key: supersede_key.map(ToOwned::to_owned),
            command,
        };
        self.dispatch_envelope(env, now_ns() / 1_000_000)
    }

    pub fn poll_pending_power_mode(&mut self, now_ms: u64) {
        if let crate::manual_mode_scheduler::ModeSchedulerAction::ApplyNow { mode, .. } =
            self.state.mode_scheduler.poll(now_ms)
        {
            let id = RequestId(self.next_request_id);
            self.next_request_id = self.next_request_id.wrapping_add(1);
            let env = CommandEnvelope {
                request_id: id,
                expected_generation: Some(self.state.state_generation),
                supersede_key: Some("power_mode".to_owned()),
                command: HardwareCommand::SetPowerMode(mode),
            };
            let _ = self.dispatch_envelope(env, now_ms);
            if self.state.mode_scheduler.in_flight_mode() == Some(mode) {
                let _ = self
                    .state
                    .mode_scheduler
                    .complete_apply(mode, false, false, now_ms);
            }
            self.persist_state();
            self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
        }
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
        if surface == WindowSurfaceId::Dashboard {
            self.sync_live_dashboard_modes_read_only();
        }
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

    fn sync_live_dashboard_modes_read_only(&mut self) {
        let mux_to_tile = |mux: GpuMuxMode| match mux {
            GpuMuxMode::Automatic => GpuModeTile::Auto,
            GpuMuxMode::Optimus => GpuModeTile::Optimus,
            GpuMuxMode::Discrete => GpuModeTile::DgpuOnly,
        };
        match &mut self.backend {
            HardwareBackendSlot::Simulator(sim) => {
                if self.state.active_gpu_tile.is_none() {
                    self.state.active_mux_mode = Some(sim.gpu_mux);
                    self.state.active_gpu_tile = Some(mux_to_tile(sim.gpu_mux));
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
                let live_mode = runtime.coordinator_mut().backend_mut().read_power_mode();
                if let Ok(mode) = live_mode {
                    self.state.active_mode = mode;
                    self.state.dashboard_model.active_mode = mode;
                }
                if self.state.active_gpu_tile.is_none()
                    && let Ok(Some(mux)) = runtime.coordinator_mut().backend_mut().read_gpu_mux()
                {
                    self.state.active_mux_mode = Some(mux);
                    self.state.active_gpu_tile = Some(mux_to_tile(mux));
                }
            }
        }
    }

    fn sync_open_window_snapshots(&mut self, surface: WindowSurfaceId) {
        let cfg = self.store.snapshot();
        match surface {
            WindowSurfaceId::Dashboard => {
                if let Some(dash) = self.windows.dashboard.as_ref() {
                    let snap = build_dashboard_snapshot(
                        &self.state,
                        self.accepted_refresh_rate_hz,
                        cfg.display.auto_refresh_rate,
                        self.simulate_mode,
                    );
                    dash.with_view_mut(|v| v.set_snapshot(snap));
                    dash.invalidate();
                }
            }
            WindowSurfaceId::Settings => {
                if !self.simulate_mode {
                    let mut runner = SystemSchtasksRunner;
                    if let Ok(reg) = is_startup_task_registered(&mut runner) {
                        self.run_on_startup = reg;
                    }
                }
                if let Some(win) = self.windows.settings.as_ref() {
                    let snap = SettingsSnapshot {
                        run_on_startup: self.run_on_startup,
                        start_minimized: cfg
                            .general
                            .extra
                            .get("StartMinimized")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true),
                        minimize_to_tray_on_close: cfg
                            .general
                            .extra
                            .get("MinimizeToTrayOnClose")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true),
                        update_frequency: cfg.general.update_check_frequency,
                        update_available: self.state.update_available,
                        battery_charge_limit_enabled: cfg.battery.charge_limit_enabled,
                        lcd_overdrive_available: matches!(
                            cfg.display.lcd_overdrive_supported,
                            SparseField::Value(true)
                        ),
                        lcd_overdrive_enabled: cfg.display.lcd_overdrive_enabled,
                        usb_charging_cutoff_percent: cfg
                            .battery
                            .usb_power_off_charging_cutoff_percent
                            .min(100) as u8,
                        ac_auto_refresh_hz: cfg
                            .display
                            .extra
                            .get("AutoRefreshAcHz")
                            .and_then(|v| v.as_u64())
                            .and_then(|v| u32::try_from(v).ok()),
                        battery_auto_refresh_hz: cfg
                            .display
                            .extra
                            .get("AutoRefreshBatteryHz")
                            .and_then(|v| v.as_u64())
                            .and_then(|v| u32::try_from(v).ok()),
                        ac_default_mode: power_mode_from_u8(cfg.session.ac_power_mode)
                            .unwrap_or(PowerMode::Balanced),
                        battery_default_mode: power_mode_from_u8(cfg.session.battery_power_mode)
                            .unwrap_or(PowerMode::Eco),
                        debug_logging_enabled: cfg.general.debug_logging,
                        ..SettingsSnapshot::default()
                    };
                    win.with_view_mut(|v| v.set_snapshot(snap));
                    win.invalidate();
                }
            }
            WindowSurfaceId::Hotkeys => {
                if let Some(win) = self.windows.hotkeys.as_ref() {
                    let rows = HOTKEY_ROW_ORDER
                        .into_iter()
                        .map(|(action, _)| {
                            let field = match action {
                                HotkeyAction::Dashboard => &cfg.hotkeys.dashboard,
                                HotkeyAction::Games => &cfg.hotkeys.games,
                                HotkeyAction::Overlay => &cfg.hotkeys.overlay,
                                HotkeyAction::Eco => &cfg.hotkeys.eco,
                                HotkeyAction::Quiet => &cfg.hotkeys.quiet,
                                HotkeyAction::Balanced => &cfg.hotkeys.balanced,
                                HotkeyAction::Performance => &cfg.hotkeys.performance,
                                HotkeyAction::Turbo => &cfg.hotkeys.turbo,
                                HotkeyAction::ModeKey => &cfg.hotkeys.mode_key,
                            };
                            let shortcut = field
                                .as_option()
                                .and_then(|raw| KeyboardShortcut::parse(raw));
                            HotkeyRowData {
                                action,
                                global_shortcut: shortcut,
                                registered: true,
                                can_edit: true,
                            }
                        })
                        .collect();
                    let pk = &cfg.hotkeys.predator_keys;
                    let snap = HotkeysSnapshot {
                        rows,
                        predator_bindings: PredatorShortcutBindings {
                            games: pk.games,
                            overlay: pk.overlay,
                            eco: pk.eco,
                            quiet: pk.quiet,
                            balanced: pk.balanced,
                            performance: pk.performance,
                            turbo: pk.turbo,
                        },
                        mode_key_behavior: mode_key_behavior_from_config(
                            cfg.general.mode_key_behavior,
                        ),
                        ..HotkeysSnapshot::default()
                    };
                    win.with_view_mut(|v| v.snapshot = snap);
                    win.invalidate();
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
                        backdrop_mode: self.preferred_backdrop,
                        glass_supported: is_glass_backdrop_supported(),
                        reduced_motion: self.reduced_motion,
                        boot_animation_enabled: boot_enabled,
                        boot_animation_capability: boot_cap,
                        boot_logo_capability: logo_cap,
                        boot_logo_format: logo_format,
                        boot_logo_status: None,
                    };
                    win.with_view_mut(|v| v.snapshot = snap);
                    win.invalidate();
                }
            }
            WindowSurfaceId::Battery => {
                let (func_flags, cal_cap) = match &self.backend {
                    HardwareBackendSlot::Production { runtime, .. } => runtime
                        .battery_calibration_status()
                        .unwrap_or((0, RuntimeCapabilityState::Unavailable)),
                    HardwareBackendSlot::Simulator(_) => (0, RuntimeCapabilityState::Unavailable),
                };
                let details = if self.simulate_mode {
                    None
                } else {
                    Some(read_live_battery_details())
                };
                if let Some(win) = self.windows.battery.as_ref() {
                    let t = self.state.latest_telemetry.as_ref();
                    let d = details.as_ref();
                    let snap = BatterySnapshot {
                        charge_percent: d.and_then(|x| x.charge_percent).or_else(|| {
                            t.and_then(|s| s.battery.percent.value)
                                .filter(|v| v.is_finite())
                                .map(|v| v.clamp(0.0, 100.0).round() as u8)
                        }),
                        signed_power_watts: d
                            .and_then(|x| x.signed_power_watts)
                            .or_else(|| t.and_then(|s| s.battery.power_watts.value).map(f64::from)),
                        power_source: d
                            .and_then(|x| x.power_source)
                            .unwrap_or(self.state.power_source),
                        design_mwh: d.and_then(|x| x.design_mwh),
                        full_charge_mwh: d.and_then(|x| x.full_charge_mwh),
                        remaining_mwh: d.and_then(|x| x.remaining_mwh),
                        cycle_count: d.and_then(|x| x.cycle_count),
                        voltage_mv: d.and_then(|x| x.voltage_mv),
                        current_ma: d.and_then(|x| x.current_ma),
                        temperature_c: d.and_then(|x| x.temperature_c),
                        runtime_seconds: d.and_then(|x| x.runtime_seconds),
                        manufacturer: d.and_then(|x| x.manufacturer.clone()),
                        model: d.and_then(|x| x.model.clone()),
                        chemistry: d.and_then(|x| x.chemistry.clone()),
                        charge_limit_enabled: cfg.battery.charge_limit_enabled,
                        function_list_flags: u32::from(func_flags),
                        calibration_capability: cal_cap,
                        last_calibrated_text: match &cfg.battery.last_calibrated_utc {
                            preysense_config::schema::SparseField::Value(s) => Some(s.clone()),
                            _ => None,
                        },
                        ..BatterySnapshot::default()
                    };
                    win.with_view_mut(|v| v.snapshot = snap);
                    win.invalidate();
                }
            }
            WindowSurfaceId::Diagnostics => {
                if let HardwareBackendSlot::Production {
                    runtime,
                    events,
                    identity_loaded,
                } = &mut self.backend
                {
                    HardwareBackendSlot::ensure_production_identity(
                        &self.store,
                        runtime,
                        events,
                        identity_loaded,
                    );
                }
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
                    let report = self.build_diagnostics_report();
                    let collected = report.generated_at_utc.clone();
                    self.last_diagnostics_report = Some(report.clone());
                    let log_bytes =
                        std::fs::metadata(self.log.active_log_path()).map_or(0, |m| m.len());
                    let snap = DiagnosticsSnapshot {
                        report: Some(report),
                        last_collected_text: Some(collected),
                        error_message: stalled_summary,
                        debug_logging_enabled: cfg.general.debug_logging,
                        log_size_text: format!("{} KB", log_bytes / 1024),
                        ..DiagnosticsSnapshot::default()
                    };
                    win.with_view_mut(|v| v.apply_report_snapshot(snap));
                    win.invalidate();
                }
            }
            WindowSurfaceId::Update => {
                if let Some(win) = self.windows.update.as_ref() {
                    let snap = UpdateSnapshot {
                        current_version: preysense_defs::APP_VERSION.to_owned(),
                        ..UpdateSnapshot::default()
                    };
                    win.with_view_mut(|v| v.set_snapshot(snap));
                    win.invalidate();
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
                let t = self.state.latest_telemetry.as_ref();
                let cpu_temp_c = t.and_then(|s| s.cpu.temp_celsius.value).map(f64::from);
                let cpu_rpm = t.and_then(|s| s.fans.cpu_rpm.value);
                let gpu_temp_c = t.and_then(|s| s.gpu.temp_celsius.value).map(f64::from);
                let gpu_rpm = t.and_then(|s| s.fans.gpu_rpm.value);
                let ctx = HwViewContext {
                    locale: self.locale,
                    theme: self.resolve_theme(),
                    temperature_unit: self.state.temperature_unit,
                    ..HwViewContext::default()
                };
                if let Some(win) = self.windows.fan_curve.as_ref() {
                    win.with_view_mut(|v| {
                        v.selected_mode = active_mode;
                        v.cpu_temp_c = cpu_temp_c;
                        v.cpu_rpm = cpu_rpm;
                        v.gpu_temp_c = gpu_temp_c;
                        v.gpu_rpm = gpu_rpm;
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
                    let _ = self.dispatch_envelope(env, now_ms);
                    if self.state.mode_scheduler.in_flight_mode() == Some(mode) {
                        let _ = self
                            .state
                            .mode_scheduler
                            .complete_apply(mode, false, false, now_ms);
                    }
                    self.persist_state();
                    self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                }
            }
            ViewAction::SetGpuMuxMode(tile) => {
                let outcome =
                    self.send_command(HardwareCommand::SetGpuModeTile(tile), Some("gpu_mux"));
                if matches!(
                    outcome,
                    Some(CommandOutcome::Applied | CommandOutcome::NoOp)
                ) {
                    self.state.active_gpu_tile = Some(tile);
                    self.persist_state();
                }
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
            ViewAction::SelectDisplay(id) => {
                self.selected_display_id = id;
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
            ViewAction::SelectRefreshRateHz(hz) => {
                if self.previous_refresh_rate_hz.is_none() {
                    let prev = self
                        .windows
                        .dashboard
                        .as_ref()
                        .and_then(|w| w.with_view(|v| v.snapshot.selected_refresh_rate_hz))
                        .or(self.accepted_refresh_rate_hz)
                        .unwrap_or(240);
                    self.previous_refresh_rate_hz = Some(prev);
                }
                self.state.pending_refresh_rate_hz = Some(hz);
                self.refresh_confirm_deadline = Some(Instant::now() + REFRESH_CONFIRM_TIMEOUT);
                let display_id = self.selected_display_id.clone();
                self.send_command(
                    HardwareCommand::SetDisplayRefreshHz {
                        display_id,
                        refresh_hz: hz,
                    },
                    Some("display_refresh"),
                );
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                self.open_refresh_rate_confirm_dialog();
            }
            ViewAction::KeepRefreshRate => {
                self.keep_pending_refresh_rate();
            }
            ViewAction::RevertRefreshRate => {
                self.revert_pending_refresh_rate();
            }
            ViewAction::SetRunOnStartup(enabled) => {
                if !self.simulate_mode {
                    let mut runner = SystemSchtasksRunner;
                    let res = if enabled {
                        let exe = std::env::current_exe()
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let user = std::env::var("USERNAME").unwrap_or_default();
                        register_startup_task(&mut runner, &exe, &user)
                    } else {
                        unregister_startup_task(&mut runner)
                    };
                    match res {
                        Ok(()) => self.run_on_startup = enabled,
                        Err(err) => self
                            .log
                            .logger()
                            .warn(&format!("Startup task update failed: {err}")),
                    }
                } else {
                    self.run_on_startup = enabled;
                }
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
            ViewAction::SetStartMinimized(enabled) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.extra.insert(
                        "StartMinimized".to_owned(),
                        serde_json::Value::Bool(enabled),
                    );
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
            ViewAction::SetMinimizeToTrayOnClose(enabled) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.extra.insert(
                        "MinimizeToTrayOnClose".to_owned(),
                        serde_json::Value::Bool(enabled),
                    );
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
            ViewAction::SetAutoRefreshOnAc(hz) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    if let Some(rate) = hz {
                        cfg.display
                            .extra
                            .insert("AutoRefreshAcHz".to_owned(), serde_json::Value::from(rate));
                    } else {
                        cfg.display.extra.remove("AutoRefreshAcHz");
                    }
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
            ViewAction::SetAutoRefreshOnBattery(hz) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    if let Some(rate) = hz {
                        cfg.display.extra.insert(
                            "AutoRefreshBatteryHz".to_owned(),
                            serde_json::Value::from(rate),
                        );
                    } else {
                        cfg.display.extra.remove("AutoRefreshBatteryHz");
                    }
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
            ViewAction::SetAcDefaultMode(mode) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.session.ac_power_mode = mode.to_wmi_byte();
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
            ViewAction::SetBatteryDefaultMode(mode) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.session.battery_power_mode = mode.to_wmi_byte();
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
            ViewAction::SetLcdOverdrive(enabled) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.display.lcd_overdrive_enabled = enabled;
                });
                self.send_command(HardwareCommand::SetLcdOverdrive(enabled), Some("lcd_od"));
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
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
            ViewAction::RefreshBattery => {
                let demand = self
                    .sync_telemetry_demand()
                    .union(TelemetryDemand::BATTERY_WINDOW);
                self.refresh_telemetry_for_demand(demand);
                self.sync_open_window_snapshots(WindowSurfaceId::Battery);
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
            ViewAction::SetBackdropMode(mode) => {
                self.preferred_backdrop = mode;
                self.refresh_open_contexts();
                self.sync_open_window_snapshots(WindowSurfaceId::Personalization);
            }
            ViewAction::SetReducedMotion(enabled) => {
                self.reduced_motion = enabled;
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general
                        .extra
                        .insert("ReducedMotion".to_owned(), serde_json::Value::Bool(enabled));
                });
                self.refresh_open_contexts();
                self.sync_open_window_snapshots(WindowSurfaceId::Personalization);
            }
            ViewAction::SetGlassAccentHex(hex) => {
                if preysense_config::themes::is_rgb_hex(&hex) {
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        cfg.general.accent_mode = AccentColorMode::Custom;
                        cfg.general.custom_accent_color = hex.to_ascii_uppercase();
                    });
                    self.refresh_open_contexts();
                    self.sync_open_window_snapshots(WindowSurfaceId::Personalization);
                }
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
                let mut accepted = true;
                if let HardwareBackendSlot::Production {
                    runtime,
                    events,
                    identity_loaded,
                } = &mut self.backend
                {
                    HardwareBackendSlot::ensure_production_identity(
                        &self.store,
                        runtime,
                        events,
                        identity_loaded,
                    );
                    if let Err(err) = runtime.set_battery_charge_limit(enabled) {
                        accepted = false;
                        self.log.logger().warn(&format!(
                            "Battery charge limit hardware write failed: {err}"
                        ));
                    }
                }
                if accepted {
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        cfg.battery.charge_limit_enabled = enabled;
                    });
                }
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                self.sync_open_window_snapshots(WindowSurfaceId::Battery);
            }
            ViewAction::SetUsbChargingCutoff(percent) => {
                let snapped = snap_usb_cutoff(percent);
                let mut accepted = true;
                if let HardwareBackendSlot::Production {
                    runtime,
                    events,
                    identity_loaded,
                } = &mut self.backend
                {
                    HardwareBackendSlot::ensure_production_identity(
                        &self.store,
                        runtime,
                        events,
                        identity_loaded,
                    );
                    if let Err(err) = runtime.set_usb_power_off_charging_cutoff(snapped as u8) {
                        accepted = false;
                        self.log.logger().warn(&format!(
                            "USB Power-Off Charging hardware write failed: {err}"
                        ));
                    }
                }
                if accepted {
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        cfg.battery.usb_power_off_charging_cutoff_percent = snapped;
                    });
                }
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
            ViewAction::SetUpdateCheckFrequency(freq) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.update_check_frequency = freq;
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
            ViewAction::CheckForUpdates => {
                self.open_window(WindowSurfaceId::Update);
                self.start_background_update_check();
            }
            ViewAction::SetAutoRefreshRate(enabled) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.display.auto_refresh_rate = enabled;
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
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
                self.hotkeys_dirty = true;
                self.refresh_open_contexts();
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
            ViewAction::BeginHotkeyCapture { .. } | ViewAction::CancelHotkeyCapture => {}
            ViewAction::ClearHotkey(action) => {
                let _ = self
                    .store
                    .mark_dirty_update(Instant::now(), |cfg| match action {
                        HotkeyAction::Dashboard => cfg.hotkeys.dashboard = SparseField::Absent,
                        HotkeyAction::Games => cfg.hotkeys.games = SparseField::Absent,
                        HotkeyAction::Overlay => cfg.hotkeys.overlay = SparseField::Absent,
                        HotkeyAction::Eco => cfg.hotkeys.eco = SparseField::Absent,
                        HotkeyAction::Quiet => cfg.hotkeys.quiet = SparseField::Absent,
                        HotkeyAction::Balanced => cfg.hotkeys.balanced = SparseField::Absent,
                        HotkeyAction::Performance => cfg.hotkeys.performance = SparseField::Absent,
                        HotkeyAction::Turbo => cfg.hotkeys.turbo = SparseField::Absent,
                        HotkeyAction::ModeKey => cfg.hotkeys.mode_key = SparseField::Absent,
                    });
                self.hotkeys_dirty = true;
                self.sync_open_window_snapshots(WindowSurfaceId::Hotkeys);
            }
            ViewAction::AssignHotkey { action, shortcut } => {
                let formatted = shortcut.format_display();
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let field = match action {
                        HotkeyAction::Dashboard => &mut cfg.hotkeys.dashboard,
                        HotkeyAction::Games => &mut cfg.hotkeys.games,
                        HotkeyAction::Overlay => &mut cfg.hotkeys.overlay,
                        HotkeyAction::Eco => &mut cfg.hotkeys.eco,
                        HotkeyAction::Quiet => &mut cfg.hotkeys.quiet,
                        HotkeyAction::Balanced => &mut cfg.hotkeys.balanced,
                        HotkeyAction::Performance => &mut cfg.hotkeys.performance,
                        HotkeyAction::Turbo => &mut cfg.hotkeys.turbo,
                        HotkeyAction::ModeKey => &mut cfg.hotkeys.mode_key,
                    };
                    *field = SparseField::Value(formatted);
                    cfg.hotkeys.normalize();
                });
                self.hotkeys_dirty = true;
                self.sync_open_window_snapshots(WindowSurfaceId::Hotkeys);
            }
            ViewAction::AssignPredatorKey {
                action,
                virtual_key,
            } => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let pk = &mut cfg.hotkeys.predator_keys;
                    match action {
                        HotkeyAction::Games => pk.games = virtual_key,
                        HotkeyAction::Overlay => pk.overlay = virtual_key,
                        HotkeyAction::Eco => pk.eco = virtual_key,
                        HotkeyAction::Quiet => pk.quiet = virtual_key,
                        HotkeyAction::Balanced => pk.balanced = virtual_key,
                        HotkeyAction::Performance => pk.performance = virtual_key,
                        HotkeyAction::Turbo => pk.turbo = virtual_key,
                        HotkeyAction::Dashboard | HotkeyAction::ModeKey => {}
                    }
                    cfg.hotkeys.normalize();
                });
                self.hotkeys_dirty = true;
                self.sync_open_window_snapshots(WindowSurfaceId::Hotkeys);
            }
            ViewAction::SetModeKeyBehavior(behavior) => {
                let mapped = mode_key_behavior_to_config(behavior);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.mode_key_behavior = mapped;
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Hotkeys);
            }
            ViewAction::ResetHotkeysToDefault => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.hotkeys = Default::default();
                    cfg.general.mode_key_behavior = ModeKeyBehaviorConfig::Cycle;
                });
                self.hotkeys_dirty = true;
                self.sync_open_window_snapshots(WindowSurfaceId::Hotkeys);
            }
            ViewAction::ModalConfirm => {
                if self.active_modal == ActiveModalKind::RefreshRateConfirm {
                    self.revert_pending_refresh_rate();
                } else {
                    self.windows.close_surface(
                        WindowSurfaceId::CustomModalDialog,
                        &mut self.state.window_coordinator,
                    );
                }
            }
            ViewAction::ModalSecondary => {
                if self.active_modal == ActiveModalKind::RefreshRateConfirm {
                    self.keep_pending_refresh_rate();
                } else {
                    self.active_modal = ActiveModalKind::Generic;
                    self.windows.close_surface(
                        WindowSurfaceId::CustomModalDialog,
                        &mut self.state.window_coordinator,
                    );
                }
            }
            ViewAction::ModalCancel | ViewAction::ModalDismiss => {
                if self.active_modal == ActiveModalKind::RefreshRateConfirm {
                    self.revert_pending_refresh_rate();
                } else {
                    self.windows.close_surface(
                        WindowSurfaceId::CustomModalDialog,
                        &mut self.state.window_coordinator,
                    );
                }
            }
            ViewAction::ToastDismissed => {
                self.windows.close_surface(
                    WindowSurfaceId::ModeToast,
                    &mut self.state.window_coordinator,
                );
            }
            ViewAction::UpdateCheckNow | ViewAction::UpdateRetry => {
                self.start_background_update_check();
            }
            ViewAction::UpdateDownload | ViewAction::UpdateInstallAndRestart => {
                if let Some(url) = self
                    .windows
                    .update
                    .as_ref()
                    .and_then(|w| {
                        w.with_view(|v| v.snapshot.release.as_ref().map(|r| r.html_url.clone()))
                    })
                    .filter(|u| ParsedHttpsUrl::parse(u).is_ok() && is_trusted_github_url(u))
                    && !self.simulate_mode
                {
                    shell_open_target(&url);
                }
            }
            ViewAction::UpdateSkipVersion(ver) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.skipped_update_version = SparseField::Value(ver);
                });
                self.state.update_available = false;
                self.windows
                    .close_surface(WindowSurfaceId::Update, &mut self.state.window_coordinator);
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
            ViewAction::UpdateLater | ViewAction::UpdateCancel => {
                self.update_check_rx = None;
                self.windows
                    .close_surface(WindowSurfaceId::Update, &mut self.state.window_coordinator);
            }
            ViewAction::OpenTrustedHttpsUrl(url) => {
                if ParsedHttpsUrl::parse(&url).is_ok() && is_trusted_github_url(&url) {
                    if !self.simulate_mode {
                        shell_open_target(&url);
                    }
                } else {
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
            ViewAction::RefreshDiagnostics | ViewAction::GenerateDiagnosticsReport => {
                self.sync_open_window_snapshots(WindowSurfaceId::Diagnostics);
            }
            ViewAction::CopySanitizedDiagnosticsReport => {
                let md = self.sanitized_diagnostics_markdown();
                if !self.simulate_mode {
                    let _ = clipboard_set_text(HWND::default(), &md);
                }
            }
            ViewAction::ExportSanitizedDiagnosticsReport => {
                let md = self.sanitized_diagnostics_markdown();
                let out_path = self
                    .log
                    .active_log_path()
                    .with_file_name("preysense-diagnostics.md");
                if let Err(err) = std::fs::write(&out_path, md) {
                    self.log
                        .logger()
                        .warn(&format!("Failed to export diagnostics report: {err}"));
                }
            }
            ViewAction::OpenLogsFolder => {
                if !self.simulate_mode
                    && let Some(parent) = self.log.active_log_path().parent()
                {
                    shell_open_target(&parent.to_string_lossy());
                }
            }
            ViewAction::ClearLogs => {
                self.log.logger().clear();
                self.sync_open_window_snapshots(WindowSurfaceId::Diagnostics);
            }
            ViewAction::ToggleDiagnosticsSection(sec) => {
                let next = !self.state.diagnostics_expansion.is_expanded(sec);
                self.state.diagnostics_expansion.set_expanded(sec, next);
            }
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
            HwViewAction::SaveTuningProfile {
                mode,
                apply_windows_power_mode,
                windows_power_mode,
                apply_cpu_boost,
                cpu_boost_mode,
                apply_cpu_limits,
                pl1_watts,
                pl2_watts,
                tau_index,
                apply_cpu_processor_policy,
                p_core_max_mhz,
                e_core_max_mhz,
                apply_gpu_limits,
                gpu_power_cap_watts,
                gpu_mode_tile,
            } => {
                let key = mode_config_key(mode);
                let pl1_clamped = pl1_watts
                    .and_then(|v| u32::try_from(v).ok())
                    .map(|w| w.clamp(5, 250));
                let pl2_clamped = pl2_watts
                    .and_then(|v| u32::try_from(v).ok())
                    .map(|w| w.clamp(5, 250));
                let tau_s = tau_seconds_from_index(tau_index);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let t = &mut cfg.profiles.mode_mut(key).tuning;
                    t.apply_windows_power_mode = apply_windows_power_mode;
                    t.windows_power_mode =
                        SparseOverride::Value(windows_power_mode_from_u8(windows_power_mode));
                    t.apply_cpu_boost = apply_cpu_boost;
                    t.cpu_boost_mode =
                        cpu_boost_mode.map_or(SparseOverride::Inherit, SparseOverride::Value);
                    t.apply_cpu_limits = apply_cpu_limits;
                    t.cpu_pl1_watts =
                        pl1_clamped.map_or(SparseOverride::Inherit, SparseOverride::Value);
                    t.cpu_pl2_watts =
                        pl2_clamped.map_or(SparseOverride::Inherit, SparseOverride::Value);
                    t.tau_seconds = SparseOverride::Value(tau_s);
                    t.apply_cpu_processor_policy = apply_cpu_processor_policy;
                    t.cpu_p_core_max_frequency_mhz = if p_core_max_mhz > 0 {
                        SparseOverride::Value(p_core_max_mhz)
                    } else {
                        SparseOverride::Inherit
                    };
                    t.cpu_e_core_max_frequency_mhz = if e_core_max_mhz > 0 {
                        SparseOverride::Value(e_core_max_mhz)
                    } else {
                        SparseOverride::Inherit
                    };
                    t.apply_gpu_limits = apply_gpu_limits;
                    t.gpu_power_cap_watts = gpu_power_cap_watts
                        .map(|w| w.max(5))
                        .map_or(SparseOverride::Inherit, SparseOverride::Value);
                });
                if mode == self.state.active_mode {
                    if apply_cpu_limits && (pl1_clamped.is_some() || pl2_clamped.is_some()) {
                        self.send_command(
                            HardwareCommand::SetCpuPowerLimits {
                                pl1_watts: pl1_clamped,
                                pl2_watts: pl2_clamped,
                                tau_seconds: Some(tau_s),
                            },
                            Some("cpu_power_limits"),
                        );
                    }
                    if apply_gpu_limits {
                        self.send_command(
                            HardwareCommand::SetGpuPowerCapWatts(gpu_power_cap_watts),
                            Some("gpu_power_cap"),
                        );
                    }
                    let _ = gpu_mode_tile;
                }
            }
            HwViewAction::ApplyTuningProfile {
                mode,
                pl1_watts,
                pl2_watts,
                tau_index,
                gpu_power_cap_watts,
                gpu_mode_tile,
            } => {
                let _ = gpu_mode_tile;
                let now_ms = now_ns() / 1_000_000;
                if let Some(env) = self.state.request_power_mode(mode, now_ms) {
                    self.dispatch_envelope(env, now_ms);
                }
                if pl1_watts.is_some() || pl2_watts.is_some() {
                    self.send_command(
                        HardwareCommand::SetCpuPowerLimits {
                            pl1_watts: pl1_watts
                                .and_then(|v| u32::try_from(v).ok())
                                .map(|w| w.clamp(5, 250)),
                            pl2_watts: pl2_watts
                                .and_then(|v| u32::try_from(v).ok())
                                .map(|w| w.clamp(5, 250)),
                            tau_seconds: Some(tau_seconds_from_index(tau_index)),
                        },
                        Some("cpu_power_limits"),
                    );
                }
                if gpu_power_cap_watts.is_some() {
                    self.send_command(
                        HardwareCommand::SetGpuPowerCapWatts(gpu_power_cap_watts),
                        Some("gpu_power_cap"),
                    );
                }
                self.persist_state();
            }
            HwViewAction::ResetTuningProfile(mode) => {
                let key = mode_config_key(mode);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.mode_mut(key).tuning = ModeTuningProfile::default();
                });
            }
            HwViewAction::SetIntelEpoOwnership(enabled) => {
                // Keep global `hardware_tuning_enabled` untouched; only log ownership toggle.
                self.log.logger().info(&format!(
                    "Intel EPO ownership preference updated: {enabled} (global hardware tuning unchanged)."
                ));
            }
            HwViewAction::ApplyIntelEpoOverride => {
                self.log.logger().info(
                    "Intel EPO override apply requested; preserving driver-store safety gates.",
                );
            }
            HwViewAction::SetAdapterPowerLimitPreset(preset_idx) => {
                let watts = match preset_idx {
                    0 => None,
                    1 => Some(135),
                    2 => Some(180),
                    3 => Some(230),
                    4 => Some(330),
                    _ => None,
                };
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.adapter_power_limit_watts =
                        watts.map_or(SparseField::Absent, SparseField::Value);
                    cfg.profiles.adapter_power_limit_confirmed_watts = watts;
                });
                self.send_command(
                    HardwareCommand::SetAdapterPowerLimitWatts(watts),
                    Some("adapter_power_limit"),
                );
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
            HwViewAction::SelectFanMethod(method) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.custom_method = method;
                });
            }
            HwViewAction::SetCoolBoost(enabled) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.cool_boost_enabled = SparseField::Value(enabled);
                });
                self.send_command(
                    HardwareCommand::Fan(FanCommand::SetCoolBoost(enabled)),
                    Some("cool_boost"),
                );
            }
            HwViewAction::SetFanHysteresis(c) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.hysteresis_celsius = u32::from(c.min(126));
                });
            }
            HwViewAction::SetFanResponseLevel(level) => {
                let mode = match level {
                    0 => SoftwareFanResponseMode::Fast,
                    2 => SoftwareFanResponseMode::Smooth,
                    _ => SoftwareFanResponseMode::Balanced,
                };
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.software_response_mode = mode;
                });
            }
            HwViewAction::SaveFanProfile {
                mode,
                fan_mode,
                method,
                cpu_boost_pct,
                gpu_boost_pct,
                cpu_curve,
                gpu_curve,
                hysteresis_c,
                response_level,
            } => {
                let key = mode_config_key(mode);
                let resp = match response_level {
                    0 => SoftwareFanResponseMode::Fast,
                    2 => SoftwareFanResponseMode::Smooth,
                    _ => SoftwareFanResponseMode::Balanced,
                };
                let packed = (method == preysense_contracts::FanControlMethod::Software
                    && !cpu_curve.is_empty())
                .then(|| {
                    let pts: Vec<V4SoftwareCoolingPoint> = cpu_curve
                        .iter()
                        .enumerate()
                        .map(|(idx, &(cpu_t, cpu_rpm))| {
                            let (gpu_t, gpu_rpm) =
                                gpu_curve.get(idx).copied().unwrap_or((cpu_t, cpu_rpm));
                            V4SoftwareCoolingPoint {
                                cpu_temp_c: cpu_t.clamp(0, 125) as u16,
                                gpu_temp_c: gpu_t.clamp(0, 125) as u16,
                                cooling_percent: 0,
                                gpu_cooling_percent: None,
                                cpu_target_rpm: Some(cpu_rpm.max(0) as u16),
                                gpu_target_rpm: Some(gpu_rpm.max(0) as u16),
                            }
                        })
                        .collect();
                    pack_software_curve(&pts).ok()
                });
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.custom_method = method;
                    cfg.profiles.hysteresis_celsius = u32::from(hysteresis_c.min(126));
                    cfg.profiles.software_response_mode = resp;
                    let fan = &mut cfg.profiles.mode_mut(key).fan;
                    fan.control_mode = fan_mode;
                    fan.wmi_cpu_boost_percent =
                        SparseOverride::Value(u32::from(cpu_boost_pct.min(100)));
                    fan.wmi_gpu_boost_percent =
                        SparseOverride::Value(u32::from(gpu_boost_pct.min(100)));
                    if let Some(Some(table)) = packed {
                        fan.software_curve = Some(table);
                    }
                });
                if mode == self.state.active_mode {
                    self.send_command(
                        HardwareCommand::Fan(FanCommand::SetMode(fan_mode)),
                        Some("fan_mode"),
                    );
                    if fan_mode == preysense_contracts::FanControlMode::Custom
                        && method == preysense_contracts::FanControlMethod::Software
                        && cpu_curve.is_empty()
                    {
                        self.send_command(
                            HardwareCommand::Fan(FanCommand::SetBoostPercent {
                                cpu: cpu_boost_pct.min(100),
                                gpu: gpu_boost_pct.min(100),
                            }),
                            Some("fan_boost"),
                        );
                    }
                }
            }
            HwViewAction::ResetFanProfile(mode) => {
                let key = mode_config_key(mode);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.mode_mut(key).fan = Default::default();
                });
                self.send_command(
                    HardwareCommand::Fan(FanCommand::RestoreFactory),
                    Some("fan_mode"),
                );
            }
            HwViewAction::SaveNativeEcStages {
                stages,
                custom_cpu_ceiling_rpm,
                custom_gpu_ceiling_rpm,
            } => {
                let key = mode_config_key(self.state.active_mode);
                let v4_stages: Vec<V4NativeEcStage> = stages
                    .iter()
                    .map(|s| V4NativeEcStage {
                        cpu_rise_c: s.cpu_rise_c,
                        cpu_fall_c: s.cpu_fall_c,
                        gpu_rise_c: s.gpu_rise_c,
                        gpu_fall_c: s.gpu_fall_c,
                        cpu_target_rpm: s.cpu_target_rpm,
                        gpu_target_rpm: s.gpu_target_rpm,
                        transition_counter: i32::from(s.transition_counter_raw),
                        filter_enabled: s.filter_enabled,
                    })
                    .collect();
                let cpu_ceil = custom_cpu_ceiling_rpm.and_then(|v| u32::try_from(v).ok());
                let gpu_ceil = custom_gpu_ceiling_rpm.and_then(|v| u32::try_from(v).ok());
                let packed = pack_native_stages(&v4_stages, cpu_ceil, gpu_ceil);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.mode_mut(key).fan.native_stages = Some(packed);
                });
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
            HwViewAction::SetOverlaySlots(slots) => {
                let mapped: Vec<ConfigOverlaySlot> = slots
                    .into_iter()
                    .filter(|s| s.enabled)
                    .enumerate()
                    .map(|(idx, s)| ConfigOverlaySlot {
                        row: Some(0),
                        column: Some(idx as i32),
                        cpu_metric: s.metric_key.clone(),
                        gpu_metric: s.metric_key,
                        show_graph: s.show_graph,
                    })
                    .collect();
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.slots = mapped;
                    cfg.overlay.normalize_slots();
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
            HwViewAction::LaunchGame(game_id) | HwViewAction::RetryGameLaunch(game_id) => {
                if !self.simulate_mode
                    && let Some(profile) = self
                        .store
                        .snapshot()
                        .games
                        .profiles
                        .iter()
                        .find(|g| g.id == game_id)
                        .map(config_profile_to_core)
                {
                    let mut launcher = GameLauncher::new(Win32GameProcessLauncher);
                    let res = launcher.launch(&profile, None);
                    if !res.success
                        && let Some(msg) = res.error_message
                    {
                        self.log.logger().warn(&format!(
                            "Game launch failed for '{}': {msg}",
                            profile.display_name
                        ));
                    }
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
            HwViewAction::AddGameManual => {
                self.open_window(WindowSurfaceId::GameConfig);
            }
            HwViewAction::SaveGameConfig { game_id, draft }
            | HwViewAction::SaveQuickTuningProfile { game_id, draft } => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    if let Some(existing) = cfg.games.profiles.iter_mut().find(|g| g.id == game_id)
                    {
                        apply_draft_to_config_profile(existing, &draft);
                    } else if !draft.display_name.trim().is_empty() {
                        let core_p = CoreGameProfile {
                            id: if game_id.trim().is_empty() {
                                format!("game_{}", now_ns())
                            } else {
                                game_id.clone()
                            },
                            ..Default::default()
                        };
                        let mut next = core_profile_to_config(&core_p);
                        apply_draft_to_config_profile(&mut next, &draft);
                        cfg.games.profiles.push(next);
                    }
                });
                self.sync_game_watcher_lifecycle();
                self.sync_open_window_snapshots(WindowSurfaceId::Games);
            }
            HwViewAction::ApplyQuickTuningSession { game_id, draft } => {
                let core_p = CoreGameProfile {
                    id: game_id.clone(),
                    ..Default::default()
                };
                let mut cfg_p = core_profile_to_config(&core_p);
                apply_draft_to_config_profile(&mut cfg_p, &draft);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    if let Some(existing) = cfg.games.profiles.iter_mut().find(|g| g.id == game_id)
                    {
                        apply_draft_to_config_profile(existing, &draft);
                    }
                });
                self.apply_game_profile_settings(&config_profile_to_core(&cfg_p));
                self.sync_game_watcher_lifecycle();
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
            HwViewAction::RemoveGame(game_id) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.games.profiles.retain(|g| g.id != game_id);
                });
                self.sync_game_watcher_lifecycle();
                self.sync_open_window_snapshots(WindowSurfaceId::Games);
            }
            HwViewAction::BrowseArtwork(game_id) => {
                if !self.simulate_mode
                    && let Some(path) = pick_boot_logo_file()
                {
                    let chosen = path.to_string_lossy().into_owned();
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        if let Some(g) = cfg.games.profiles.iter_mut().find(|g| g.id == game_id) {
                            g.custom_artwork_path = Some(chosen);
                        }
                    });
                    self.sync_open_window_snapshots(WindowSurfaceId::Games);
                }
            }
            HwViewAction::RefreshArtwork(game_id) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    if let Some(g) = cfg.games.profiles.iter_mut().find(|g| g.id == game_id) {
                        g.cached_artwork_path = None;
                    }
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Games);
            }
            HwViewAction::ResetArtwork(game_id) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    if let Some(g) = cfg.games.profiles.iter_mut().find(|g| g.id == game_id) {
                        g.custom_artwork_path = None;
                        g.cached_artwork_path = None;
                        g.cached_landscape_artwork_path = None;
                    }
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Games);
            }
            HwViewAction::OpenGameFolder(game_id) => {
                if !self.simulate_mode
                    && let Some(folder) = self
                        .store
                        .snapshot()
                        .games
                        .profiles
                        .iter()
                        .find(|g| g.id == game_id)
                        .and_then(|g| {
                            g.install_directory.clone().or_else(|| {
                                Path::new(&g.executable_path)
                                    .parent()
                                    .map(|p| p.to_string_lossy().into_owned())
                            })
                        })
                {
                    shell_open_target(&folder);
                }
            }
            HwViewAction::ClearArtworkCache => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    for g in &mut cfg.games.profiles {
                        g.cached_artwork_path = None;
                        g.cached_landscape_artwork_path = None;
                    }
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Games);
            }
            HwViewAction::StartDirectoryScan(dirs) => {
                self.start_background_directory_scan(dirs);
            }
            HwViewAction::CancelDiscoveryScan => {
                if let Some(cancel) = self.discovery_cancel.take() {
                    cancel.store(true, Ordering::Relaxed);
                }
                self.discovery_rx = None;
            }
            HwViewAction::ImportDiscoveredGames(discovered) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    for item in discovered {
                        let exists = cfg.games.profiles.iter().any(|existing| {
                            (!item.id.is_empty() && existing.id == item.id)
                                || (!item.executable_path.is_empty()
                                    && existing
                                        .executable_path
                                        .eq_ignore_ascii_case(&item.executable_path))
                        });
                        if !exists {
                            cfg.games.profiles.push(core_profile_to_config(&item));
                        }
                    }
                });
                self.sync_game_watcher_lifecycle();
                self.sync_open_window_snapshots(WindowSurfaceId::Games);
            }
            HwViewAction::SetLightingOff { device, off } => {
                let device_key = device_lighting_key(device);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let entry = cfg
                        .lighting
                        .devices
                        .entry(device_key.to_owned())
                        .or_default();
                    entry.enabled = !off;
                    if device == LightingTargetDevice::Keyboard {
                        cfg.lighting.keyboard.enabled = !off;
                    } else if device == LightingTargetDevice::CoverLogo {
                        cfg.lighting.cover.enabled = !off;
                    }
                });
                self.submit_lighting_device_from_config(device);
            }
            HwViewAction::SetLightingBrightness { device, percent } => {
                let clamped = u32::from(percent.min(100));
                let device_key = device_lighting_key(device);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.mode_brightness = clamped;
                    let entry = cfg
                        .lighting
                        .devices
                        .entry(device_key.to_owned())
                        .or_default();
                    entry.brightness = clamped;
                    if device == LightingTargetDevice::Keyboard {
                        cfg.lighting.keyboard.brightness = clamped;
                    } else if device == LightingTargetDevice::CoverLogo {
                        cfg.lighting.cover.brightness = clamped;
                    }
                });
                self.submit_lighting_device_from_config(device);
            }
            HwViewAction::SetZoneBrightness { zone, percent } => {
                let clamped = u32::from(percent.min(100));
                let idx = usize::from(zone.saturating_sub(1).min(3));
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let list = cfg
                        .lighting
                        .keyboard
                        .zone_brightness
                        .get_or_insert_with(|| vec![100; 4]);
                    if list.len() < 4 {
                        list.resize(4, 100);
                    }
                    list[idx] = clamped;
                });
                self.submit_lighting_device_from_config(LightingTargetDevice::Keyboard);
            }
            HwViewAction::SelectLightingEffect { device, effect_id } => {
                let device_key = device_lighting_key(device);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let entry = cfg
                        .lighting
                        .devices
                        .entry(device_key.to_owned())
                        .or_default();
                    entry.software_effect_id = Some(effect_id.clone());
                    if device == LightingTargetDevice::Keyboard {
                        cfg.lighting.keyboard.effect_tag = effect_id;
                    }
                });
                self.submit_lighting_device_from_config(device);
            }
            HwViewAction::SelectLightingDirection { device, direction } => {
                let device_key = device_lighting_key(device);
                let dir = i32::from(direction);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let entry = cfg
                        .lighting
                        .devices
                        .entry(device_key.to_owned())
                        .or_default();
                    entry.direction = Some(dir);
                    if device == LightingTargetDevice::Keyboard {
                        cfg.lighting.keyboard.direction = Some(dir);
                    }
                });
                self.submit_lighting_device_from_config(device);
            }
            HwViewAction::SetLightingSpeed { device, speed } => {
                let clamped = u32::from(speed.min(100));
                let device_key = device_lighting_key(device);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let entry = cfg
                        .lighting
                        .devices
                        .entry(device_key.to_owned())
                        .or_default();
                    entry.speed = clamped;
                    if device == LightingTargetDevice::Keyboard {
                        cfg.lighting.keyboard.speed = clamped;
                    } else if device == LightingTargetDevice::CoverLogo {
                        cfg.lighting.cover.speed = clamped;
                    }
                });
                self.submit_lighting_device_from_config(device);
            }
            HwViewAction::SetLightingColorSlot {
                device,
                slot,
                color,
            } => {
                let hex = rgba_to_hex(color);
                let device_key = device_lighting_key(device);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let entry = cfg
                        .lighting
                        .devices
                        .entry(device_key.to_owned())
                        .or_default();
                    match slot {
                        0 => entry.color_hex = hex.clone(),
                        1 => entry.secondary_color_hex = hex.clone(),
                        2 => entry.third_color_hex = hex.clone(),
                        _ => entry.fourth_color_hex = hex.clone(),
                    }
                    if device == LightingTargetDevice::Keyboard {
                        match slot {
                            0 => cfg.lighting.keyboard.selected_color_hex = hex,
                            1 => cfg.lighting.keyboard.secondary_color_hex = hex,
                            2 => cfg.lighting.keyboard.third_color_hex = hex,
                            _ => cfg.lighting.keyboard.fourth_color_hex = hex,
                        }
                    } else if device == LightingTargetDevice::CoverLogo && slot == 0 {
                        cfg.lighting.cover.color_hex = hex;
                    }
                });
                self.submit_lighting_device_from_config(device);
            }
            HwViewAction::SetLightingAutoColor { device, enabled } => {
                let device_key = device_lighting_key(device);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let entry = cfg
                        .lighting
                        .devices
                        .entry(device_key.to_owned())
                        .or_default();
                    entry.auto_color = enabled;
                    if device == LightingTargetDevice::Keyboard {
                        cfg.lighting.keyboard.auto_color = enabled;
                    }
                });
                self.submit_lighting_device_from_config(device);
            }
            HwViewAction::SetSyncAllZones(sync) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.keyboard.sync_zones = sync;
                });
                self.submit_lighting_device_from_config(LightingTargetDevice::Keyboard);
            }
            HwViewAction::SetSyncAllBarLeds(sync) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let entry = cfg
                        .lighting
                        .devices
                        .entry("light_bar".to_owned())
                        .or_default();
                    entry.sync_leds = sync;
                });
                self.submit_lighting_device_from_config(LightingTargetDevice::LightBar);
            }
            HwViewAction::SetRandomColors(random) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let entry = cfg
                        .lighting
                        .devices
                        .entry("keyboard".to_owned())
                        .or_default();
                    entry.random_colors = random;
                });
                self.submit_lighting_device_from_config(LightingTargetDevice::Keyboard);
            }
            HwViewAction::FillAllKeys(color) => {
                let hex = rgba_to_hex(color);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.keyboard.selected_color_hex = hex.clone();
                    cfg.lighting.keyboard.zone1_color_hex = hex.clone();
                    cfg.lighting.keyboard.zone2_color_hex = hex.clone();
                    cfg.lighting.keyboard.zone3_color_hex = hex.clone();
                    cfg.lighting.keyboard.zone4_color_hex = hex.clone();
                    let entry = cfg
                        .lighting
                        .devices
                        .entry("keyboard".to_owned())
                        .or_default();
                    entry.color_hex = hex;
                });
                self.submit_lighting_device_from_config(LightingTargetDevice::Keyboard);
            }
            HwViewAction::ClearAllKeys => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    if let Some(painted) = cfg.lighting.keyboard.painted_keys.as_mut() {
                        painted.clear();
                    }
                    if let Some(dev) = cfg.lighting.devices.get_mut("keyboard") {
                        dev.led_colors.clear();
                    }
                });
                self.submit_lighting_device_from_config(LightingTargetDevice::Keyboard);
            }
            HwViewAction::PaintCell { cell, color } => {
                let cell_key = cell.to_string();
                let cell_idx = cell as i32;
                let hex = color.map(rgba_to_hex);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let painted = cfg
                        .lighting
                        .keyboard
                        .painted_keys
                        .get_or_insert_with(Default::default);
                    let entry = cfg
                        .lighting
                        .devices
                        .entry("keyboard".to_owned())
                        .or_default();
                    entry.individual_colors = true;
                    if let Some(h) = hex {
                        painted.insert(cell_key, h.clone());
                        entry.led_colors.insert(cell_idx, h);
                    } else {
                        painted.remove(&cell_key);
                        entry.led_colors.remove(&cell_idx);
                    }
                });
                self.submit_lighting_device_from_config(LightingTargetDevice::Keyboard);
            }
            HwViewAction::FillLightBarGradient => {
                self.submit_lighting_device_from_config(LightingTargetDevice::LightBar);
            }
            HwViewAction::SelectStaticPreset(preset) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.keyboard.preset_theme = preset;
                });
                self.submit_lighting_device_from_config(LightingTargetDevice::Keyboard);
            }
            HwViewAction::SaveLightingModeColor { mode, color } => {
                let key = format!("{mode:?}");
                let hex = rgba_to_hex(color);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.power_mode_colors.insert(key, hex);
                });
            }
            HwViewAction::ResetLightingModeColors => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.power_mode_colors.clear();
                });
            }
            HwViewAction::SetBacklightTimeoutSeconds(secs) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.keyboard.backlight_timeout_seconds = u32::from(secs);
                });
            }
            HwViewAction::SetDemoBeat(_) => {}
            HwViewAction::CommitAnimationFrames => {
                self.submit_lighting_device_from_config(LightingTargetDevice::Keyboard);
            }
            HwViewAction::TriggerOverlayHotkey => {
                let _ = self.overlay.toggle();
            }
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

    fn format_refresh_confirm_message(remaining_secs: u64) -> String {
        let word = if remaining_secs == 1 {
            "second"
        } else {
            "seconds"
        };
        format!("Reverting to previous display settings in {remaining_secs} {word}.")
    }

    fn open_refresh_rate_confirm_dialog(&mut self) {
        let spec = CustomModalSpec {
            kind: ModalKind::Confirm,
            subtitle: "Keep these display settings?".to_owned(),
            message: Self::format_refresh_confirm_message(REFRESH_CONFIRM_TIMEOUT.as_secs()),
            secondary_label: Some("Keep changes".to_owned()),
            confirm_label: Some("Revert".to_owned()),
            show_cancel: false,
            is_destructive: false,
            ..CustomModalSpec::default()
        };
        self.active_modal = ActiveModalKind::RefreshRateConfirm;
        self.windows.close_surface(
            WindowSurfaceId::CustomModalDialog,
            &mut self.state.window_coordinator,
        );
        let ctx = ViewContext::new(
            WindowSurfaceId::CustomModalDialog,
            self.resolve_theme(),
            self.locale,
        );
        self.windows.custom_modal = Some(NativeViewWindow::new(CustomModalView::new(spec), ctx));
        self.open_window(WindowSurfaceId::CustomModalDialog);
    }

    fn keep_pending_refresh_rate(&mut self) {
        if let Some(hz) = self.state.pending_refresh_rate_hz.take() {
            self.accepted_refresh_rate_hz = Some(hz);
        }
        self.previous_refresh_rate_hz = None;
        self.refresh_confirm_deadline = None;
        self.active_modal = ActiveModalKind::Generic;
        self.windows.close_surface(
            WindowSurfaceId::CustomModalDialog,
            &mut self.state.window_coordinator,
        );
        self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
    }

    fn revert_pending_refresh_rate(&mut self) {
        let target = self.previous_refresh_rate_hz.take();
        self.state.pending_refresh_rate_hz = None;
        self.refresh_confirm_deadline = None;
        self.active_modal = ActiveModalKind::Generic;
        if let Some(prev_hz) = target {
            self.accepted_refresh_rate_hz = Some(prev_hz);
            let display_id = self.selected_display_id.clone();
            self.send_command(
                HardwareCommand::SetDisplayRefreshHz {
                    display_id,
                    refresh_hz: prev_hz,
                },
                Some("display_refresh"),
            );
        }
        self.windows.close_surface(
            WindowSurfaceId::CustomModalDialog,
            &mut self.state.window_coordinator,
        );
        self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
    }

    pub fn check_refresh_confirm_timeout(&mut self, now: Instant) {
        let Some(deadline) = self.refresh_confirm_deadline else {
            return;
        };
        if now >= deadline {
            self.revert_pending_refresh_rate();
            return;
        }
        let secs = deadline.saturating_duration_since(now).as_secs_f64().ceil() as u64;
        if let Some(win) = self.windows.custom_modal.as_ref() {
            let next_msg = Self::format_refresh_confirm_message(secs.max(1));
            let changed = win.with_view_mut(|v| {
                if v.spec.message != next_msg {
                    v.set_message(next_msg);
                    true
                } else {
                    false
                }
            });
            if changed {
                win.invalidate();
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
        if let Some(cancel) = self.discovery_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.discovery_rx = None;
        self.update_check_rx = None;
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
        if let Err(err) = self.store.flush() {
            self.log.logger().error(&format!(
                "Failed to flush preysense.json on shutdown: {err}"
            ));
        }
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
        let now = Instant::now();
        let now_ms = now_ns() / 1_000_000;
        let refresh_tick = core.refresh_confirm_deadline.map(|dl| {
            let rem = dl.saturating_duration_since(now);
            let step = Duration::from_secs(1);
            now + rem.min(step)
        });
        let mode_tick = core.state.mode_scheduler.cooldown_deadline_ms().map(|ms| {
            let wait_ms = ms.saturating_sub(now_ms);
            now + Duration::from_millis(wait_ms)
        });
        let next_deadline = [core.store.next_flush_deadline(), refresh_tick, mode_tick]
            .into_iter()
            .flatten()
            .min();
        let timeout_ms = next_deadline.map_or(INFINITE, |dl| {
            dl.saturating_duration_since(now)
                .as_millis()
                .min(u32::MAX as u128) as u32
        });
        if let Some(h) = wake_handle {
            let handles = [h];
            // SAFETY: Valid owned auto-reset kernel event handle kept alive by `instance_guard`;
            // waits with `INFINITE` when config is clean (0% CPU, zero polling timers), or wakes
            // once at the coalesced config save deadline when dirty.
            let wait = unsafe {
                MsgWaitForMultipleObjectsEx(
                    Some(&handles),
                    timeout_ms,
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

        let now = Instant::now();
        if let Err(err) = core.store.flush_if_due(now) {
            core.log
                .logger()
                .error(&format!("Failed to persist preysense.json: {err}"));
        }
        core.check_refresh_confirm_timeout(now);
        core.poll_pending_power_mode(now_ns() / 1_000_000);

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
        if options.simulate.is_none() && core.take_hotkeys_dirty() {
            let report = hotkey_sync
                .sync_from_preferences(&core.store.snapshot().hotkeys, tray.hotkeys_mut());
            for err in report.errors {
                core.log
                    .logger()
                    .warn(&format!("Global hotkey update issue: {err:?}"));
            }
        }
        core.poll_game_events();
        core.poll_background_tasks();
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

    #[test]
    fn exhaustive_view_and_hw_actions_persist_and_keep_revert_display_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "preysense_app_host_exhaustive_{}_{}",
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

        // Display Keep / Revert modal dialog state (matches Windows: Keep changes | Revert,
        // Enter/Escape/X safely revert).
        let _ = core.handle_view_action(ViewAction::SelectDisplay("DISPLAY2".into()));
        let _ = core.handle_view_action(ViewAction::SelectRefreshRateHz(60));
        assert_eq!(core.state.pending_refresh_rate_hz, Some(60));
        assert_eq!(core.active_modal, ActiveModalKind::RefreshRateConfirm);
        assert!(core.windows.custom_modal.is_some());
        let _ = core.handle_view_action(ViewAction::ModalConfirm);
        assert_eq!(core.state.pending_refresh_rate_hz, None);
        assert_eq!(core.accepted_refresh_rate_hz, Some(240));
        assert!(core.windows.custom_modal.is_none());
        let _ = core.handle_view_action(ViewAction::SelectRefreshRateHz(165));
        assert_eq!(core.active_modal, ActiveModalKind::RefreshRateConfirm);
        let _ = core.handle_view_action(ViewAction::ModalSecondary);
        assert_eq!(core.state.pending_refresh_rate_hz, None);
        assert_eq!(core.accepted_refresh_rate_hz, Some(165));
        assert!(core.windows.custom_modal.is_none());

        // Hotkeys assignment marks dirty for live HotkeyHostSync re-registration.
        let sc = KeyboardShortcut::parse("Ctrl+Alt+F9").expect("shortcut");
        let _ = core.handle_view_action(ViewAction::AssignHotkey {
            action: HotkeyAction::Overlay,
            shortcut: sc,
        });
        assert!(core.take_hotkeys_dirty());
        assert!(!core.take_hotkeys_dirty());
        assert_eq!(
            core.store.snapshot().hotkeys.overlay,
            SparseField::Value("Ctrl+Alt+F9".to_owned())
        );

        // Diagnostics sanitized report export writes file beside log dir.
        let _ = core.handle_view_action(ViewAction::ExportSanitizedDiagnosticsReport);
        assert!(dir.join("preysense-diagnostics.md").exists());

        // Tuning save clamps user PL1/PL2 <= 250 W and persists profile.
        core.handle_hw_view_action(HwViewAction::SaveTuningProfile {
            mode: PowerMode::Turbo,
            apply_windows_power_mode: true,
            windows_power_mode: 2,
            apply_cpu_boost: true,
            cpu_boost_mode: Some(2),
            apply_cpu_limits: true,
            pl1_watts: Some(300),
            pl2_watts: Some(95),
            tau_index: 4,
            apply_cpu_processor_policy: true,
            p_core_max_mhz: 4800,
            e_core_max_mhz: 3600,
            apply_gpu_limits: true,
            gpu_power_cap_watts: Some(115),
            gpu_mode_tile: preysense_contracts::GpuModeTile::Auto,
        });
        let turbo_tuning = core.store.snapshot().profiles.turbo.tuning.clone();
        assert_eq!(turbo_tuning.cpu_pl1_watts, SparseOverride::Value(250));
        assert_eq!(turbo_tuning.cpu_pl2_watts, SparseOverride::Value(95));

        // Fan save + Lighting actions + Game import persist cleanly.
        core.handle_hw_view_action(HwViewAction::SaveFanProfile {
            mode: PowerMode::Balanced,
            fan_mode: preysense_contracts::FanControlMode::Custom,
            method: preysense_contracts::FanControlMethod::Software,
            cpu_boost_pct: 60,
            gpu_boost_pct: 65,
            cpu_curve: vec![(45, 0), (70, 50), (90, 100)],
            gpu_curve: vec![(45, 0), (70, 55), (85, 100)],
            hysteresis_c: 4,
            response_level: 2,
        });
        assert_eq!(core.store.snapshot().profiles.hysteresis_celsius, 4);
        assert!(
            core.store
                .snapshot()
                .profiles
                .balanced
                .fan
                .software_curve
                .is_some()
        );

        core.handle_hw_view_action(HwViewAction::SetLightingOff {
            device: LightingTargetDevice::Keyboard,
            off: true,
        });
        assert!(!core.store.snapshot().lighting.keyboard.enabled);

        let imported = CoreGameProfile {
            id: "imp-1".to_owned(),
            display_name: "Imported Game".to_owned(),
            executable_path: r"C:\Games\Imp\Imp.exe".to_owned(),
            ..Default::default()
        };
        core.handle_hw_view_action(HwViewAction::ImportDiscoveredGames(vec![imported]));
        assert_eq!(core.store.snapshot().games.profiles.len(), 1);

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "On-demand visual capture of all native Direct2D v4.0.0 views into .artifacts/dev/visual-audit"]
    fn capture_v4_visual_audit_bitmaps() {
        use preysense_platform::windows::Win32::Foundation::{LPARAM, RECT, WPARAM};
        use preysense_platform::windows::Win32::Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
        };
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
            GetClientRect, SendMessageW, WM_PRINTCLIENT,
        };

        let _ = enable_per_monitor_v2_dpi_awareness();
        let out_dir = PathBuf::from(r"D:\Development\PreySense\.artifacts\dev\visual-audit");
        let _ = fs::remove_dir_all(&out_dir);
        fs::create_dir_all(&out_dir).expect("visual-audit dir");
        let cfg_dir = out_dir.join("cfg");
        fs::create_dir_all(&cfg_dir).expect("cfg dir");

        let opts = AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::Phn16s71),
            config_path: cfg_dir.join("preysense.json"),
            log_dir: Some(cfg_dir.clone()),
        };
        let mut core = AppRuntimeCore::open(&opts).expect("open core");

        let dump_hwnd = |hwnd: HWND, name: &str| {
            let mut cr = RECT::default();
            // SAFETY: Valid HWND and stack RECT.
            unsafe {
                let _ = GetClientRect(hwnd, &mut cr);
            }
            let w = (cr.right - cr.left).max(1);
            let h = (cr.bottom - cr.top).max(1);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: h, // bottom-up DIB for direct BMP write
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = core::ptr::null_mut();
            // SAFETY: Creates 32-bpp BGRA DIB, renders via in-process WM_PRINTCLIENT, writes BMP, cleans up.
            unsafe {
                let hdc = CreateCompatibleDC(None);
                let hbmp =
                    CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
                let old = SelectObject(hdc, hbmp.into());
                let _ = SendMessageW(
                    hwnd,
                    WM_PRINTCLIENT,
                    Some(WPARAM(hdc.0 as usize)),
                    Some(LPARAM(4)),
                );
                let pixel_bytes = (w * h * 4) as usize;
                let pixels = core::slice::from_raw_parts(bits as *const u8, pixel_bytes);
                let file_size = (54 + pixel_bytes) as u32;
                let mut bmp = Vec::with_capacity(file_size as usize);
                bmp.extend_from_slice(b"BM");
                bmp.extend_from_slice(&file_size.to_le_bytes());
                bmp.extend_from_slice(&0u32.to_le_bytes());
                bmp.extend_from_slice(&54u32.to_le_bytes());
                bmp.extend_from_slice(&40u32.to_le_bytes());
                bmp.extend_from_slice(&w.to_le_bytes());
                bmp.extend_from_slice(&h.to_le_bytes());
                bmp.extend_from_slice(&1u16.to_le_bytes());
                bmp.extend_from_slice(&32u16.to_le_bytes());
                bmp.extend_from_slice(&0u32.to_le_bytes());
                bmp.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
                bmp.extend_from_slice(&[0u8; 16]);
                bmp.extend_from_slice(pixels);
                fs::write(out_dir.join(format!("{name}.bmp")), &bmp).expect("write bmp");
                let _ = SelectObject(hdc, old);
                let _ = DeleteObject(hbmp.into());
                let _ = DeleteDC(hdc);
            }
        };

        core.show_dashboard();
        if let Some(h) = core.windows.dashboard.as_ref().and_then(|w| w.hwnd()) {
            dump_hwnd(h, "Dashboard-Graphite");
        }
        if let Some(win) = core.windows.dashboard.as_ref() {
            win.with_view_mut(|v| v.set_refresh_dropdown_open(true));
            if let Some(h) = win.hwnd() {
                dump_hwnd(h, "Dashboard-Refresh-Dropdown");
            }
            win.with_view_mut(|v| v.set_refresh_dropdown_open(false));
        }
        core.open_refresh_rate_confirm_dialog();
        if let Some(h) = core.windows.custom_modal.as_ref().and_then(|w| w.hwnd()) {
            dump_hwnd(h, "Refresh-Confirm-Dialog");
        }
        core.keep_pending_refresh_rate();
        core.open_window(WindowSurfaceId::ModeSettings);
        if let Some(h) = core.windows.mode_settings.as_ref().and_then(|w| w.hwnd()) {
            dump_hwnd(h, "Tuning");
        }
        core.open_window(WindowSurfaceId::FanCurve);
        if let Some(h) = core.windows.fan_curve.as_ref().and_then(|w| w.hwnd()) {
            dump_hwnd(h, "Fans");
        }
        if let Some(win) = core.windows.fan_curve.as_ref() {
            win.with_view_mut(|v| v.fan_mode = preysense_contracts::FanControlMode::Custom);
            win.sync_height_to_content();
            if let Some(h) = win.hwnd() {
                dump_hwnd(h, "Fans-Custom");
            }
        }
        core.open_window(WindowSurfaceId::Keyboard);
        if let Some(h) = core.windows.keyboard.as_ref().and_then(|w| w.hwnd()) {
            dump_hwnd(h, "Lighting");
        }
        core.open_window(WindowSurfaceId::Metrics);
        if let Some(h) = core.windows.metrics.as_ref().and_then(|w| w.hwnd()) {
            dump_hwnd(h, "Metrics");
        }
        core.open_window(WindowSurfaceId::Games);
        if let Some(h) = core.windows.games.as_ref().and_then(|w| w.hwnd()) {
            dump_hwnd(h, "Games");
        }
        core.open_window(WindowSurfaceId::OverlaySettings);
        if let Some(h) = core
            .windows
            .overlay_settings
            .as_ref()
            .and_then(|w| w.hwnd())
        {
            dump_hwnd(h, "Overlay-Settings");
        }
        core.open_window(WindowSurfaceId::Settings);
        if let Some(h) = core.windows.settings.as_ref().and_then(|w| w.hwnd()) {
            dump_hwnd(h, "Settings");
        }
        core.open_window(WindowSurfaceId::Personalization);
        if let Some(h) = core.windows.personalization.as_ref().and_then(|w| w.hwnd()) {
            dump_hwnd(h, "Personalization");
        }

        core.shutdown();
    }
}
