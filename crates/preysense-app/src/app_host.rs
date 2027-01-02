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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use preysense_config::schema::{
    AccentColorMode, ConfigurationStore, CoverLightingConfig,
    DeviceLightingConfig, GameProfile as ConfigGameProfile,
    GameStorePlatform as ConfigGameStorePlatform, HotkeyPreferences, KeyboardLightingConfig,
    ModeKeyBehaviorConfig, ModeTuningProfile, OverlayOrientation as ConfigOverlayOrientation,
    OverlayPreferences as ConfigOverlayPreferences, OverlaySlot as ConfigOverlaySlot,
    SoftwareFanResponseMode, SparseField, SparseOverride, V4NativeEcStage, V4SoftwareCoolingPoint,
    WindowsPowerMode, pack_native_stages, pack_software_curve, unpack_native_stages,
    unpack_software_curve,
};
use preysense_contracts::{
    ApplicationTheme, CommandEnvelope, CommandOutcome, FanCommand, GpuModeTile, GpuMuxMode,
    GpuSensorSupply, HardwareBackend, HardwareBackendError, HardwareCommand, HardwareEvent,
    ModeKeyBehavior, PowerMode, PowerSourceKind, RequestId, RuntimeCapabilityState, SystemClock,
    TelemetryDemand, TransportDomain, TransportHealthState,
};
use preysense_core::battery::{BatteryPowerReader, BatteryService};
use preysense_core::diagnostics::{
    BatteryAcDiagnosticsSection, CpuPowerDiagnosticsSection, DiagnosticCapabilityItem,
    DiagnosticCapabilityStatus, FansThermalDiagnosticsSection, GpuDisplayDiagnosticsSection,
    HardwareDiagnosticsReport, LightingEcDiagnosticsSection, format_diagnostics_markdown,
    sanitize_diagnostic_text,
};
use preysense_core::display::DisplayManager;
use preysense_core::fans::{
    FanCurveProfile, NativeEcStageConfig, SoftwareCoolingPoint,
    SoftwareFanResponseMode as CoreSoftwareFanResponseMode,
};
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
    RuntimeDiagnosticsInput, RuntimeSubsystems, ThreadedMtaWmiSession,
};
use preysense_core::telemetry::TelemetryDemandTracker;
use preysense_i18n::Locale;
use preysense_lighting::devices::{
    LightingControllerBackends, OemLightingController, Win32HidTransportOpener,
};
use preysense_lighting::transports::ModeKeyLighting;
use preysense_lighting::win32_adapters::{
    Win32NamedPipeTransport, WmiEcDiscoverySource, WmiSessionFactory,
};
use preysense_platform::hid::{DeviceChangeKind, HidArrivalHub};
use preysense_platform::windows::Win32::Foundation::{HWND, WAIT_OBJECT_0};
use preysense_platform::windows::Win32::System::Threading::INFINITE;
use preysense_platform::windows::Win32::UI::Shell::ShellExecuteW;
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, SW_SHOWNORMAL, TranslateMessage, WM_QUIT,
};
use preysense_platform::windows_core::HSTRING;
use preysense_ui::dpi::enable_per_monitor_v2_dpi_awareness;
use preysense_ui::theme::{CustomThemePalette, Rgba, ThemeTokens};
use preysense_ui::window::is_glass_backdrop_supported;

use crate::app_state::AppState;
use crate::cli::SHOW_APP_EVENT_NAME;
use crate::crash_report::format_startup_failure_report;
use crate::game_config_state::GameConfigDraft;
use crate::hotkey_capture::KeyboardShortcut;
use crate::hotkey_codes::{
    HotkeyAction, LightingBrightnessTarget, PredatorShortcutBindings, step_fn_brightness,
    step_software_brightness,
};
use crate::lighting_editor_state::LightingDeviceTab;
use crate::services::acer_model::cached_identity;
use crate::services::app_logger::AppLogSession;
use crate::services::battery_platform::{
    BatteryDetailsReader, ConfigBatteryStore, LiveBatteryDetails, SystemBatterySleepGuard,
    Win32BatteryTelemetrySource, WmiBatteryTransport,
};
use crate::services::boot_logo::BootLogoProbeResult;
use crate::services::boot_logo::{
    apply_custom_boot_logo_file, pick_boot_logo_file, probe_boot_logo_capability,
    restore_default_boot_logo,
};
use crate::services::built_in_keyboard_watcher::BuiltInKeyboardWatcher;
use crate::services::config_sync::{
    apply_config_to_app_state, portable_config_path_for_exe, sync_app_state_to_config,
};
use crate::services::display_platform::{ActiveDisplaySummary, Win32DisplayOsAdapter};
use crate::services::fan_window_telemetry::FanWindowTelemetry;
use crate::services::game_launch_watcher::{
    ForegroundActivation, ForegroundWinEventHook, find_replacement, foreground_activation,
    query_process_activation,
};
use crate::services::game_platform::Win32GameProcessLauncher;
use crate::services::gpu_worker::{
    DisplayWrite, DisplayWriter, GpuJob, GpuJobContext, GpuJobHandle, GpuJobPoll, GpuJobReport,
    spawn_display_summary, spawn_gpu_job,
};
use crate::services::hid_arrival_watcher::HidDeviceArrivalWatcher;
use crate::services::hid_mode_key_loop::HidModeKeyLoop;
use crate::services::hotkey_host::{HotkeyBackend, HotkeyHostSync};
use crate::services::http_client::ParsedHttpsUrl;
use crate::services::keyboard_activity::KeyboardActivityMonitor;
use crate::services::lighting_host::{LightingHost, LightingHostCommand};
use crate::services::os_probe_worker::{EpoProbe, OsQuery, startup_task_cancellable};
use crate::services::overlay_bridge::OverlayServiceBridge;
use crate::services::popup_glass_backdrop;
use crate::services::simulator::{HardwareSimulator, SimulatorScenario};
use crate::services::turbo_key_watcher::TurboKeyWatcher;
use crate::tray_host::{
    SessionPowerEvent, SingleInstanceGuard, TrayEvent, TrayHost, TrayHostConfig,
};
use crate::update_policy::is_trusted_github_url;
use crate::views::battery_window::BatterySnapshot;
use crate::views::common::{NativeViewWindow, ViewAction, ViewContext};
use crate::views::dashboard::{BatteryCardState, DashboardSnapshot};
use crate::views::diagnostics_window::DiagnosticsSnapshot;
use crate::views::hotkeys::{HOTKEY_ROW_ORDER, HotkeyRowData, HotkeysSnapshot};
use crate::views::settings::SettingsSnapshot;
use crate::views::{CustomModalSpec, CustomModalView, ModalKind};
use crate::views_hw::common::{
    HwViewAction, HwViewContext, LightingTargetDevice, OverlayHorizontalAnchor, OverlayOrientation,
    OverlayVerticalAnchor,
};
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
/// rejecting missing values, flag-like values, and unknown scenario names.
pub fn extract_simulate_flag_checked(
    args: &[String],
) -> Result<(Vec<String>, Option<SimulatorScenario>), String> {
    let mut rest = Vec::with_capacity(args.len());
    let mut scenario = None;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if let Some(val) = arg.strip_prefix("--simulate=") {
            let parsed = SimulatorScenario::parse_cli(val)
                .ok_or_else(|| format!("Unknown --simulate scenario '{val}'."))?;
            scenario = Some(parsed);
            i += 1;
            continue;
        }
        if arg.eq_ignore_ascii_case("--simulate") {
            let Some(val) = args.get(i + 1) else {
                return Err("Missing scenario value after --simulate.".to_owned());
            };
            if val.starts_with('-') {
                return Err(format!(
                    "Missing scenario value after --simulate (got flag '{val}')."
                ));
            }
            let parsed = SimulatorScenario::parse_cli(val)
                .ok_or_else(|| format!("Unknown --simulate scenario '{val}'."))?;
            scenario = Some(parsed);
            i += 2;
            continue;
        }
        rest.push(arg.clone());
        i += 1;
    }
    Ok((rest, scenario))
}

fn format_display_refresh_outcome(
    outcome: &preysense_core::display::DisplayRefreshOutcome,
) -> String {
    use preysense_core::display::DisplayRefreshOutcome as O;
    match outcome {
        O::Partial {
            refresh_hz,
            message,
            ..
        } => format!(
            "Partial ({refresh_hz} Hz): {}",
            sanitize_local_text(message)
        ),
        O::Rejected(msg) => format!("Rejected: {}", sanitize_local_text(msg)),
        O::TemporarilyUnavailable(msg) => {
            format!("TemporarilyUnavailable: {}", sanitize_local_text(msg))
        }
        O::Failed(msg) => format!("Failed: {}", sanitize_local_text(msg)),
        other => format!("{other:?}"),
    }
}

pub fn sanitize_local_text(raw: &str) -> String {
    struct LocalEnv {
        user: Option<String>,
        host: Option<String>,
        profile: Option<String>,
        local_app: Option<String>,
        app_data: Option<String>,
    }
    static ENV: std::sync::OnceLock<LocalEnv> = std::sync::OnceLock::new();
    let env = ENV.get_or_init(|| LocalEnv {
        user: std::env::var("USERNAME").ok(),
        host: std::env::var("COMPUTERNAME").ok(),
        profile: std::env::var("USERPROFILE").ok(),
        local_app: std::env::var("LOCALAPPDATA").ok(),
        app_data: std::env::var("APPDATA").ok(),
    });
    sanitize_diagnostic_text(
        raw,
        env.user.as_deref(),
        env.host.as_deref(),
        env.profile.as_deref(),
        env.local_app.as_deref(),
        env.app_data.as_deref(),
    )
}

fn next_mode_for_behavior(
    current: PowerMode,
    source: PowerSourceKind,
    supported: &[PowerMode],
    behavior: ModeKeyBehaviorConfig,
    previous_mode: &mut Option<PowerMode>,
) -> PowerMode {
    if source == PowerSourceKind::Battery {
        *previous_mode = None;
    }
    let available = preysense_core::cpu::profile_manager::get_available_modes(supported, source);
    preysense_core::cpu::profile_manager::resolve_mode_key_target(
        current,
        &available,
        mode_key_behavior_from_config(behavior),
        previous_mode,
    )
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

fn civil_utc_parts(unix_secs: u64) -> (i64, i64, i64, u64, u64, u64) {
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
    (year, month, day, hour, minute, second)
}

fn format_utc_timestamp(unix_secs: u64) -> String {
    let (year, month, day, hour, minute, second) = civil_utc_parts(unix_secs);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

fn format_iso_utc_timestamp(unix_secs: u64) -> String {
    let (year, month, day, hour, minute, second) = civil_utc_parts(unix_secs);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn format_local_human_timestamp() -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // SAFETY: `GetLocalTime` returns the current local wall-clock `SYSTEMTIME` by value.
    let st =
        unsafe { preysense_platform::windows::Win32::System::SystemInformation::GetLocalTime() };
    let month_idx = usize::from(st.wMonth).saturating_sub(1).min(11);
    let month = MONTHS[month_idx];
    let (hour12, meridiem) = match st.wHour {
        0 => (12, "AM"),
        1..=11 => (st.wHour, "AM"),
        12 => (12, "PM"),
        _ => (st.wHour - 12, "PM"),
    };
    format!(
        "{month} {}, {} · {hour12}:{:02} {meridiem}",
        st.wDay, st.wYear, st.wMinute
    )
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

fn battery_mode_from_u8(raw: u8) -> PowerMode {
    power_mode_from_u8(raw)
        .filter(|mode| !mode.requires_ac())
        .unwrap_or(PowerMode::Eco)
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

mod frequency;
mod game_session_tuning;
mod game_tracking;
mod gpu_cap;
#[cfg(test)]
mod hardware_validation;
pub(crate) mod agent;
mod lighting_restore;
mod manual_mode;
mod mode_tuning;
mod optimus_guard;
mod processor_snapshot;
mod session_restore;
use session_restore::format_command_issue;
mod update_flow;
mod windows_power;
use crate::game_tuning::{GameEdit, GameTuning, Overrides};
use preysense_core::cpu::windows_policy::ProcessorPolicySnapshot;
use preysense_core::telemetry::DisplayReturnGuard;
use preysense_driver::msr::CpuTurboFrequencyLimits;

fn mode_config_key(mode: PowerMode) -> &'static str {
    match mode {
        PowerMode::Quiet => "Quiet",
        PowerMode::Eco => "Eco",
        PowerMode::Balanced => "Balanced",
        PowerMode::Performance => "Performance",
        PowerMode::Turbo => "Turbo",
    }
}

fn mode_toast_label_and_icon(mode: PowerMode, locale: Locale) -> (&'static str, &'static str) {
    use preysense_i18n::StringKey;
    match mode {
        PowerMode::Eco => (preysense_i18n::get(locale, StringKey::Eco), "Lucide.Leaf"),
        PowerMode::Quiet => (preysense_i18n::get(locale, StringKey::Quiet), "Lucide.Wind"),
        PowerMode::Balanced => (
            preysense_i18n::get(locale, StringKey::Balanced),
            "Lucide.Scale",
        ),
        PowerMode::Performance => (
            preysense_i18n::get(locale, StringKey::Performance),
            "Lucide.Gauge",
        ),
        PowerMode::Turbo => (preysense_i18n::get(locale, StringKey::Turbo), "Lucide.Zap"),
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

fn follow_mode_lighting_targets(
    lighting: &preysense_config::schema::LightingSection,
) -> Vec<LightingTargetDevice> {
    [
        LightingTargetDevice::Keyboard,
        LightingTargetDevice::TurboKey,
        LightingTargetDevice::CoverLogo,
        LightingTargetDevice::LightBar,
    ]
    .into_iter()
    .filter(
        |&device| match lighting.devices.get(device_lighting_key(device)) {
            Some(s) => {
                s.enabled
                    && s.software_effect_id.as_deref().is_none_or(str::is_empty)
                    && ModeKeyLighting::is_follow_mode(s.mode)
            }
            None => {
                device == LightingTargetDevice::Keyboard
                    && lighting.power_mode_colors.iter().any(|(key, hex)| {
                        u8::from_str_radix(key.trim(), 16).is_ok_and(|mode| {
                            ModeKeyLighting::default_hex(mode).is_some()
                                && !ModeKeyLighting::is_default(mode, hex)
                        })
                    })
            }
        },
    )
    .collect()
}

fn snap_usb_cutoff(percent: u8) -> u32 {
    match percent {
        0..=5 => 0,
        6..=15 => 10,
        16..=25 => 20,
        _ => 30,
    }
}

#[derive(Default, Clone, Copy)]
struct TuningProbe {
    policy_key: Option<crate::services::dtt_apat::DttApatCacheKey>,
    thermal: Option<preysense_core::hardware_runtime::CpuProchotStatusSnapshot>,
    gpu_range: Option<(i32, i32)>,
    gpu_baseline: Option<i32>,
}

type TuningProbeReply = (
    bool,
    TuningProbe,
    Option<Option<crate::services::factory_limits::FactoryLimits>>,
);

#[derive(Default)]
struct EpoUiState {
    supported: bool,
    blocking: bool,
    ownership_enabled: bool,
    override_stale: bool,
    warning: Option<String>,
    status_text: String,
}

fn compute_epo_ui_state(
    locale: Locale,
    status: preysense_driver::epo::IntelEpoOverrideStatus,
    _epo_installed: bool,
    epo_running: bool,
    epo_header_ok: bool,
    epo_header_invalid: bool,
    last_error: Option<&str>,
) -> EpoUiState {
    use preysense_driver::epo::IntelEpoOverrideStatus;
    use preysense_i18n::StringKey;

    match status {
        IntelEpoOverrideStatus::ActiveUpToDate => EpoUiState {
            supported: true,
            blocking: false,
            ownership_enabled: true,
            override_stale: false,
            warning: last_error.map(ToOwned::to_owned),
            status_text: last_error.map(ToOwned::to_owned).unwrap_or_default(),
        },
        IntelEpoOverrideStatus::StaleDriverUpdated | IntelEpoOverrideStatus::ModifiedExternally => {
            let warn = last_error.map(ToOwned::to_owned).unwrap_or_else(|| {
                preysense_i18n::get(locale, StringKey::Intel_EPO_Override_Stale_Warning).to_owned()
            });
            EpoUiState {
                supported: true,
                blocking: true,
                ownership_enabled: status == IntelEpoOverrideStatus::StaleDriverUpdated,
                override_stale: true,
                warning: Some(warn.clone()),
                status_text: warn,
            }
        }
        IntelEpoOverrideStatus::Inactive => {
            let epo_active = epo_running || epo_header_ok;
            let warn = last_error.map(ToOwned::to_owned).or_else(|| {
                if epo_active {
                    Some(
                        preysense_i18n::get(locale, StringKey::Intel_EPO_Conflict_Warning)
                            .to_owned(),
                    )
                } else if epo_header_invalid {
                    Some("Config header invalid or unrecognized.".to_owned())
                } else {
                    None
                }
            });
            let status_text = last_error
                .map(ToOwned::to_owned)
                .or_else(|| {
                    (epo_header_invalid && !epo_running)
                        .then(|| "Config header invalid or unrecognized.".to_owned())
                })
                .unwrap_or_default();
            EpoUiState {
                supported: true,
                blocking: epo_active,
                ownership_enabled: false,
                override_stale: false,
                warning: warn,
                status_text,
            }
        }
        IntelEpoOverrideStatus::NotAvailable => {
            // Match C# (`HasIntelEpoSupport => status != NotAvailable`,
            // `IsIntelEpoBlockingFrequencyControls => HasIntelEpoSupport && IsIntelEpoActive && !IsIntelEpoOverrideActive`):
            // never expose the override toggle or lock P-Core/E-Core sliders when unavailable.
            let warn = last_error.map(ToOwned::to_owned).or_else(|| {
                epo_header_invalid.then(|| "Config header invalid or unrecognized.".to_owned())
            });
            let status_text = last_error
                .map(ToOwned::to_owned)
                .or_else(|| {
                    epo_header_invalid.then(|| "Config header invalid or unrecognized.".to_owned())
                })
                .unwrap_or_default();
            EpoUiState {
                supported: false,
                blocking: false,
                ownership_enabled: false,
                override_stale: false,
                warning: warn,
                status_text,
            }
        }
    }
}

#[derive(Debug)]
struct ConfigBackedEpoStateStore {
    store: Arc<ConfigurationStore>,
}

impl preysense_driver::epo::EpoStateStore for ConfigBackedEpoStateStore {
    fn load(&self) -> Option<preysense_driver::epo::IntelEpoOverrideState> {
        let cfg_state = self
            .store
            .read(|cfg| cfg.session.intel_epo_override.clone())?;
        config_epo_state_to_driver(&cfg_state)
    }

    fn save(&self, state: Option<preysense_driver::epo::IntelEpoOverrideState>) {
        let converted = state.as_ref().map(driver_epo_state_to_config);
        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
            cfg.session.intel_epo_override = converted;
        });
    }
}

fn driver_epo_state_to_config(
    s: &preysense_driver::epo::IntelEpoOverrideState,
) -> preysense_config::schema::IntelEpoOverrideState {
    let encoded = s
        .pre_existing_external_override
        .as_deref()
        .map(encode_base64);
    preysense_config::schema::IntelEpoOverrideState {
        source_driver_store_path: s.source_driver_store_path.clone(),
        source_oem_sha256: s.source_oem_sha256.clone(),
        generated_override_sha256: s.generated_override_sha256.clone(),
        had_pre_existing_external_override: s.pre_existing_external_override.is_some(),
        pre_existing_external_override_base64: encoded,
        pending_apply: s.pending_apply,
    }
}

fn config_epo_state_to_driver(
    s: &preysense_config::schema::IntelEpoOverrideState,
) -> Option<preysense_driver::epo::IntelEpoOverrideState> {
    if s.generated_override_sha256.is_empty() && !s.pending_apply {
        return None;
    }
    let backup = if s.had_pre_existing_external_override {
        s.pre_existing_external_override_base64
            .as_deref()
            .and_then(decode_base64)
    } else {
        None
    };
    Some(preysense_driver::epo::IntelEpoOverrideState {
        source_driver_store_path: s.source_driver_store_path.clone(),
        source_oem_sha256: s.source_oem_sha256.clone(),
        generated_override_sha256: s.generated_override_sha256.clone(),
        pre_existing_external_override: backup,
        pending_apply: s.pending_apply,
    })
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map(u32::from).unwrap_or(0);
        let b2 = chunk.get(2).copied().map(u32::from).unwrap_or(0);
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some(u32::from(b - b'A')),
            b'a'..=b'z' => Some(u32::from(b - b'a' + 26)),
            b'0'..=b'9' => Some(u32::from(b - b'0' + 52)),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        let c = if chunk[2] == b'=' {
            None
        } else {
            Some(val(chunk[2])?)
        };
        let d = if chunk[3] == b'=' {
            None
        } else {
            Some(val(chunk[3])?)
        };
        let triple = (a << 18) | (b << 12) | (c.unwrap_or(0) << 6) | d.unwrap_or(0);
        out.push((triple >> 16) as u8);
        if c.is_some() {
            out.push((triple >> 8) as u8);
        }
        if d.is_some() {
            out.push(triple as u8);
        }
    }
    Some(out)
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

fn windows_power_mode_to_u8(mode: WindowsPowerMode) -> u8 {
    match mode {
        WindowsPowerMode::Efficiency => 0,
        WindowsPowerMode::Balanced => 1,
        WindowsPowerMode::Performance => 2,
        WindowsPowerMode::Unchanged => 3,
    }
}

fn game_draft(g: ConfigGameProfile) -> GameConfigDraft {
    GameConfigDraft {
        display_name: g.display_name,
        install_directory: g.install_directory.unwrap_or_default(),
        game_executable: g.executable_path,
        additional_executables: g.runtime_executables,
        explicit_launch_target: g.launch_target,
        launch_arguments: g.launch_arguments.unwrap_or_default(),
        explicit_working_directory: g.working_directory,
        run_as_admin: g.run_as_administrator,
        enable_game_profile: g.enabled,
        power_mode: power_mode_from_u8(g.power_mode).unwrap_or(PowerMode::Balanced),
        windows_power_mode_override: g
            .windows_power_mode
            .filter(|_| g.apply_windows_power_mode),
        cpu_boost_override: g.cpu_boost_mode.filter(|_| g.apply_cpu_boost),
        apply_cpu_processor_policy: g.apply_cpu_processor_policy,
        p_core_max_mhz: g.cpu_p_core_max_frequency_mhz,
        e_core_max_mhz: g.cpu_e_core_max_frequency_mhz,
        cpu_pl1_watts: g
            .cpu_pl1_watts
            .filter(|_| g.apply_cpu_limits)
            .map(|v| v as i32),
        cpu_pl2_watts: g
            .cpu_pl2_watts
            .filter(|_| g.apply_cpu_limits)
            .map(|v| v as i32),
        cpu_tau_seconds: g
            .tau_seconds
            .filter(|_| g.apply_cpu_limits)
            .map(|v| v as i32),
        apply_cpu_thermal_limit: g.apply_cpu_thermal_limit,
        cpu_thermal_limit_celsius: g.cpu_thermal_limit_celsius.map(|v| v as i32),
        gpu_power_limit_watts: g
            .gpu_power_cap_watts
            .filter(|_| g.apply_gpu_limits)
            .map(|v| v as i32),
        fan_mode_override: g.apply_fan_override.then_some(g.fan_mode),
    }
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
    target.apply_windows_power_mode = draft.windows_power_mode_override.is_some();
    if let Some(windows) = draft.windows_power_mode_override {
        target.windows_power_mode = Some(windows);
    }
    target.apply_cpu_processor_policy = draft.apply_cpu_processor_policy;
    target.cpu_p_core_max_frequency_mhz = draft.p_core_max_mhz;
    target.cpu_e_core_max_frequency_mhz = draft.e_core_max_mhz;
    target.apply_cpu_boost = draft.cpu_boost_override.is_some();
    if target.apply_cpu_boost {
        target.cpu_boost_mode = draft.cpu_boost_override;
    }
    target.apply_cpu_limits = draft.cpu_pl1_watts.is_some()
        || draft.cpu_pl2_watts.is_some()
        || draft.cpu_tau_seconds.is_some_and(|t| t > 0);
    if target.apply_cpu_limits {
        target.cpu_pl1_watts = draft
            .cpu_pl1_watts
            .and_then(|v| u32::try_from(v).ok())
            .map(|w| {
                w.clamp(
                    preysense_defs::USER_POWER_LIMIT_MIN_WATTS,
                    preysense_defs::USER_POWER_LIMIT_MAX_WATTS,
                )
            });
        target.cpu_pl2_watts = draft
            .cpu_pl2_watts
            .and_then(|v| u32::try_from(v).ok())
            .map(|w| {
                w.clamp(
                    preysense_defs::USER_POWER_LIMIT_MIN_WATTS,
                    preysense_defs::USER_POWER_LIMIT_MAX_WATTS,
                )
            });
        target.tau_seconds = draft
            .cpu_tau_seconds
            .and_then(|v| u32::try_from(v).ok())
            .map(|t| t.min(preysense_config::schema::MAX_TAU_SECONDS));
    }
    target.apply_cpu_thermal_limit = draft.apply_cpu_thermal_limit;
    if draft.apply_cpu_thermal_limit {
        target.cpu_thermal_limit_celsius = draft
            .cpu_thermal_limit_celsius
            .and_then(|v| u32::try_from(v.clamp(50, 125)).ok());
    }
    target.apply_gpu_limits = draft.gpu_power_limit_watts.is_some();
    if target.apply_gpu_limits {
        target.gpu_power_cap_watts = draft
            .gpu_power_limit_watts
            .and_then(|v| u32::try_from(v).ok())
            .map(|w| w.max(5));
    }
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
        date_added_utc: g
            .date_added_unix_ms
            .and_then(|ms| u64::try_from(ms / 1_000).ok())
            .map(format_iso_utc_timestamp),
        last_played_utc: g
            .last_played_unix_ms
            .and_then(|ms| u64::try_from(ms / 1_000).ok())
            .map(format_iso_utc_timestamp),
        apply_windows_power_mode: g.apply_windows_power_mode,
        windows_power_mode: g.windows_power_mode.map(windows_power_mode_from_u8),
        apply_fan_override: g.apply_fan_override,
        fan_mode: g.fan_mode,
        apply_cpu_limits: g.apply_cpu_limits,
        cpu_pl1_watts: g
            .cpu_pl1_watts
            .and_then(|v| u32::try_from(v).ok())
            .map(|w| {
                w.clamp(
                    preysense_defs::USER_POWER_LIMIT_MIN_WATTS,
                    preysense_defs::USER_POWER_LIMIT_MAX_WATTS,
                )
            }),
        cpu_pl2_watts: g
            .cpu_pl2_watts
            .and_then(|v| u32::try_from(v).ok())
            .map(|w| {
                w.clamp(
                    preysense_defs::USER_POWER_LIMIT_MIN_WATTS,
                    preysense_defs::USER_POWER_LIMIT_MAX_WATTS,
                )
            }),
        tau_seconds: g
            .tau_seconds
            .and_then(|v| u32::try_from(v).ok())
            .map(|t| t.min(preysense_config::schema::MAX_TAU_SECONDS)),
        apply_cpu_thermal_limit: g.apply_cpu_thermal_limit,
        cpu_thermal_limit_celsius: g
            .cpu_thermal_limit_celsius
            .and_then(|v| u32::try_from(v.clamp(50, 125)).ok()),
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
    };
    if out.id.trim().is_empty() {
        out.id = format!("game_{}", now_ns());
    }
    out
}

fn enabled_gpu_tiles_from_caps(caps: &preysense_gpu::dds::GpuModeCapabilities) -> Vec<GpuModeTile> {
    let mut out = Vec::with_capacity(5);
    if caps.auto.is_enabled() {
        out.push(GpuModeTile::Auto);
    }
    if caps.optimus.is_enabled() {
        out.push(GpuModeTile::Optimus);
    }
    if caps.advanced_optimus.is_enabled() {
        out.push(GpuModeTile::Dgpu);
    }
    if caps.igpu_only.is_enabled() {
        out.push(GpuModeTile::IgpuOnly);
    }
    if caps.dgpu_only.is_enabled() {
        out.push(GpuModeTile::DgpuOnly);
    }
    out
}

fn effective_mode_power_source(raw: PowerSourceKind, usb_c_pd_active: bool) -> PowerSourceKind {
    if raw == PowerSourceKind::Ac && usb_c_pd_active {
        PowerSourceKind::Battery
    } else {
        raw
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AcInletState {
    Unknown,
    Barrel,
    UsbCPd { watts: Option<u32> },
}

type PowerInletProbeReply = Option<(bool, Option<u32>)>;

struct DashboardSnapshotFlags {
    auto_refresh_enabled: bool,
    usb_c_pd_active: bool,
    battery_is_charging: Option<bool>,
    battery_is_discharging: Option<bool>,
}

fn build_dashboard_snapshot(
    state: &AppState,
    supported: &[PowerMode],
    gpu_caps: Option<&preysense_gpu::dds::GpuModeCapabilities>,
    dashboard_gpu_tile: Option<GpuModeTile>,
    accepted_refresh_rate_hz: Option<u32>,
    disp: Option<&ActiveDisplaySummary>,
    flags: DashboardSnapshotFlags,
) -> DashboardSnapshot {
    let snap = state.latest_telemetry.as_ref();
    let power_w = snap.and_then(|s| s.battery.power_watts.value);
    let charging = flags.battery_is_charging == Some(true) || power_w.is_some_and(|w| w > 0.5);
    let discharging =
        flags.battery_is_discharging == Some(true) || power_w.is_some_and(|w| w < -0.5);
    let battery_state = if charging {
        BatteryCardState::Charging
    } else {
        match state.power_source {
            PowerSourceKind::Ac if discharging => BatteryCardState::DischargingOnAc,
            PowerSourceKind::Ac => BatteryCardState::Idle,
            PowerSourceKind::Battery => BatteryCardState::Discharging,
            PowerSourceKind::Unknown => BatteryCardState::Unavailable,
        }
    };
    DashboardSnapshot {
        active_mode: state.active_mode,
        supported_modes: supported.to_vec(),
        available_modes: preysense_core::cpu::profile_manager::get_available_modes(
            supported,
            effective_mode_power_source(state.power_source, flags.usb_c_pd_active),
        ),
        cpu_temp_c: snap.and_then(|s| s.cpu.temp_celsius.value).map(f64::from),
        cpu_power_watts: snap
            .and_then(|s| s.cpu.package_power_watts.value)
            .map(f64::from),
        cpu_rpm: snap.and_then(|s| s.fans.cpu_rpm.value),
        gpu_temp_c: snap.and_then(|s| s.gpu.temp_celsius.value).map(f64::from),
        gpu_power_watts: snap
            .filter(|s| {
                !matches!(
                    s.gpu.supply,
                    GpuSensorSupply::ConfirmedAsleep | GpuSensorSupply::IdleSuppressed
                )
            })
            .and_then(|s| s.gpu.power_watts.value)
            .map(f64::from),
        gpu_rpm: snap.and_then(|s| s.fans.gpu_rpm.value),
        battery_percent: snap
            .and_then(|s| s.battery.percent.value)
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 100.0).round() as u8),
        battery_power_watts: snap
            .and_then(|s| s.battery.power_watts.value)
            .map(f64::from),
        power_source: state.power_source,
        usb_c_pd_active: flags.usb_c_pd_active,
        battery_state,
        temperature_unit: state.temperature_unit,
        update_available: state.update_available,
        active_gpu_tile: dashboard_gpu_tile,
        enabled_gpu_tiles: if let Some(caps) = gpu_caps {
            enabled_gpu_tiles_from_caps(caps)
        } else {
            let bios_discrete = state.active_gpu_tile == Some(GpuModeTile::DgpuOnly)
                || state.active_mux_mode == Some(GpuMuxMode::Discrete);
            let igpu_only = state.active_gpu_tile == Some(GpuModeTile::IgpuOnly);
            let fallback = preysense_gpu::dds::GpuModeCapabilityEvaluator::evaluate(
                preysense_gpu::dds::GpuModeEvalInput {
                    is_bios_discrete_active: bios_discrete,
                    nvidia_display_disabled: Some(igpu_only),
                    is_bios_mux_supported: Some(true),
                    is_dds_available: Some(true),
                    was_dds_supported: Some(true),
                    nvidia_adapter_present: true,
                    ..Default::default()
                },
            );
            enabled_gpu_tiles_from_caps(&fallback)
        },
        auto_refresh_enabled: flags.auto_refresh_enabled,
        active_adapter_name: disp.and_then(|d| d.adapter_name.clone()),
        refresh_rates_hz: disp
            .filter(|d| !d.refresh_rates_hz.is_empty())
            .map(|d| d.refresh_rates_hz.clone())
            .unwrap_or_default(),
        selected_refresh_rate_hz: state
            .pending_refresh_rate_hz
            .or(accepted_refresh_rate_hz)
            .or_else(|| disp.and_then(|d| d.current_refresh_hz)),
        ..DashboardSnapshot::default()
    }
}

fn simulated_display_summary() -> ActiveDisplaySummary {
    ActiveDisplaySummary::from_targets(vec![preysense_core::display::DisplayTarget {
        binding: Some(preysense_core::display::DisplayRouteBinding {
            monitor_path: r"\\?\DISPLAY#SIM0001#simulated".to_owned(),
            source_adapter: 1,
            source_id: 0,
            source_name: r"\\.\DISPLAY1".to_owned(),
            target_adapter: 1,
            target_id: 1,
            mode: Some(preysense_core::display::DisplayMode {
                width: 2560,
                height: 1600,
                bits_per_pel: 32,
                display_orientation: 0,
                display_fixed_output: 0,
                display_flags: 0,
                display_frequency: 240,
            }),
        }),
        name: Some("Built-in Display (Simulated)".to_owned()),
        is_internal: true,
        gpu_name: Some("Simulated GPU".to_owned()),
        is_primary: true,
        current_rate: 240,
        compatible_rates: vec![60, 120, 240],
        write_block: preysense_core::display::DisplayWriteBlock::None,
    }])
}

/// Authoritative hardware backend slot — either the deterministic simulator
/// (`--simulate=<scenario>`) or the strictly lazy production runtime.
pub enum HardwareBackendSlot {
    Simulator(HardwareSimulator),
    Production {
        runtime: crate::services::hardware_owner::RuntimeSlot,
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

fn predator_bindings_from_config(
    cfg: &preysense_config::schema::PreySenseConfigV5,
) -> PredatorShortcutBindings {
    let pk = &cfg.hotkeys.predator_keys;
    PredatorShortcutBindings {
        games: pk.games,
        overlay: pk.overlay,
        eco: pk.eco,
        quiet: pk.quiet,
        balanced: pk.balanced,
        performance: pk.performance,
        turbo: pk.turbo,
    }
}

fn pick_win32_file(
    title: &str,
    filter: &str,
    default_ext: &str,
    default_name: &str,
    save: bool,
) -> Option<PathBuf> {
    const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
    const OFN_HIDEREADONLY: u32 = 0x0000_0004;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;

    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: *mut std::ffi::c_void,
        h_instance: *mut std::ffi::c_void,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_custom_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: isize,
        lpfn_hook: Option<unsafe extern "system" fn()>,
        lp_template_name: *const u16,
        pv_reserved: *mut std::ffi::c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
        fn GetSaveFileNameW(lpofn: *mut OpenFileNameW) -> i32;
    }

    let filter: Vec<u16> = filter.encode_utf16().collect();
    let title: Vec<u16> = title.encode_utf16().collect();
    let def_ext: Vec<u16> = default_ext.encode_utf16().collect();
    let mut file_buf = vec![0u16; 1024];
    if !default_name.is_empty() {
        for (dst, src) in file_buf.iter_mut().zip(default_name.encode_utf16()) {
            *dst = src;
        }
    }
    let flags = if save {
        OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR
    } else {
        OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR
    };
    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: std::ptr::null_mut(),
        h_instance: std::ptr::null_mut(),
        lpstr_filter: filter.as_ptr(),
        lpstr_custom_filter: std::ptr::null_mut(),
        n_max_custom_filter: 0,
        n_filter_index: 1,
        lpstr_file: file_buf.as_mut_ptr(),
        n_max_file: file_buf.len() as u32,
        lpstr_file_title: std::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: std::ptr::null(),
        lpstr_title: title.as_ptr(),
        flags,
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: def_ext.as_ptr(),
        l_cust_data: 0,
        lpfn_hook: None,
        lp_template_name: std::ptr::null(),
        pv_reserved: std::ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };
    // SAFETY: All pointers reference live local buffers for the duration of the modal call;
    // `l_struct_size` matches Win64 `OPENFILENAMEW`.
    let ok = unsafe {
        if save {
            GetSaveFileNameW(&mut ofn)
        } else {
            GetOpenFileNameW(&mut ofn)
        }
    };
    if ok == 0 {
        return None;
    }
    let nul = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    (nul > 0).then(|| PathBuf::from(String::from_utf16_lossy(&file_buf[..nul])))
}

fn pick_game_executable_file() -> Option<PathBuf> {
    pick_win32_file(
        "Select a game executable\0",
        "Executable files (*.exe)\0*.exe\0All files (*.*)\0*.*\0\0",
        "exe\0",
        "",
        false,
    )
}

fn pick_animation_file(save: bool, default_name: &str) -> Option<PathBuf> {
    pick_win32_file(
        if save {
            "Export Lighting Animation\0"
        } else {
            "Import Lighting Animation\0"
        },
        "Lighting Animation (*.json)\0*.json\0\0",
        "json\0",
        default_name,
        save,
    )
}

fn pick_win32_folder(title: &str) -> Option<PathBuf> {
    const BIF_RETURNONLYFSDIRS: u32 = 0x0000_0001;
    const BIF_NEWDIALOGSTYLE: u32 = 0x0000_0040;
    const MAX_PATH: usize = 260;

    #[repr(C)]
    struct BrowseInfoW {
        hwnd_owner: *mut std::ffi::c_void,
        pidl_root: *mut std::ffi::c_void,
        psz_display_name: *mut u16,
        lpsz_title: *const u16,
        ul_flags: u32,
        lpfn: Option<unsafe extern "system" fn()>,
        l_param: isize,
        i_image: i32,
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHBrowseForFolderW(lpbi: *mut BrowseInfoW) -> *mut std::ffi::c_void;
        fn SHGetPathFromIDListW(pidl: *const std::ffi::c_void, psz_path: *mut u16) -> i32;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoTaskMemFree(pv: *mut std::ffi::c_void);
    }

    let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let mut display_buf = [0u16; MAX_PATH];
    let mut bi = BrowseInfoW {
        hwnd_owner: std::ptr::null_mut(),
        pidl_root: std::ptr::null_mut(),
        psz_display_name: display_buf.as_mut_ptr(),
        lpsz_title: title_w.as_ptr(),
        ul_flags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        lpfn: None,
        l_param: 0,
        i_image: 0,
    };
    // SAFETY: `bi` references live local buffers for the duration of the modal call;
    // any non-null PIDL returned by `SHBrowseForFolderW` is freed via `CoTaskMemFree`.
    let pidl = unsafe { SHBrowseForFolderW(&mut bi) };
    if pidl.is_null() {
        return None;
    }
    let mut path_buf = [0u16; 1024];
    // SAFETY: `pidl` is non-null from `SHBrowseForFolderW` and `path_buf` has at least `MAX_PATH` elements.
    let ok = unsafe { SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr()) };
    // SAFETY: `pidl` was allocated by the shell allocator in `SHBrowseForFolderW` and is freed once here.
    unsafe { CoTaskMemFree(pidl) };
    if ok == 0 {
        return None;
    }
    let nul = path_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(path_buf.len());
    (nul > 0).then(|| PathBuf::from(String::from_utf16_lossy(&path_buf[..nul])))
}

fn record_active_overlay_override(ov: &mut ConfigOverlayPreferences) {
    let Some(active_id) = ov.active_preset.clone() else {
        return;
    };
    if let Some(idx) = ov.custom_presets.iter().position(|p| p.id == active_id) {
        let base_id = &ov.custom_presets[idx].base_preset;
        if let Some(base) = preysense_overlay::OverlayDesignPreset::from_id(base_id) {
            ov.custom_presets[idx].overrides = base.compute_sparse_override(ov);
        }
        return;
    }
    if let Some(base) = preysense_overlay::OverlayDesignPreset::from_id(&active_id) {
        let diff = base.compute_sparse_override(ov);
        if diff.is_empty() {
            ov.preset_overrides.remove(&active_id);
        } else {
            ov.preset_overrides.insert(active_id, diff);
        }
    }
}

fn read_bounded_utf8_file(path: &Path, max_bytes: usize) -> Result<String, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    file.take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() > max_bytes {
        return Err(format!("Preset file exceeds {max_bytes} bytes."));
    }
    String::from_utf8(buf).map_err(|e| e.to_string())
}

fn overlay_couple_id_for_cpu_metric(cpu_metric: &str) -> String {
    preysense_overlay::ALL_METRIC_COUPLES
        .iter()
        .find(|c| c.cpu_metric == cpu_metric)
        .map(|c| c.id.to_owned())
        .unwrap_or_else(|| cpu_metric.to_owned())
}

fn sync_overlay_settings_view(
    view: &mut crate::views_hw::OverlaySettingsView,
    ov: &preysense_config::schema::OverlayPreferences,
    ctx: &HwViewContext,
) {
    let orient = match ov.orientation {
        ConfigOverlayOrientation::Horizontal => OverlayOrientation::Horizontal,
        ConfigOverlayOrientation::Vertical => OverlayOrientation::Vertical,
    };
    let h = match ov.position_horizontal.as_str() {
        "Center" => OverlayHorizontalAnchor::Center,
        "Right" => OverlayHorizontalAnchor::Right,
        _ => OverlayHorizontalAnchor::Left,
    };
    let v = match ov.position_vertical.as_str() {
        "Center" => OverlayVerticalAnchor::Center,
        "Bottom" => OverlayVerticalAnchor::Bottom,
        _ => OverlayVerticalAnchor::Top,
    };
    // Read-only sync: write fields directly so opening never emits write actions.
    view.sync_presets(ov);
    view.appearance.saved_opacity = (ov.background_opacity_percent as f32 / 100.0).clamp(0.0, 1.0);
    view.appearance.set_theme(ov.theme);
    view.theme_dropdown.selected_index = crate::views_hw::overlay_settings::ALL_OVERLAY_THEMES
        .iter()
        .position(|&t| t == ov.theme)
        .unwrap_or(0);
    view.hud_scale_slider
        .set_value_from_code(f64::from(ov.scale_percent));
    view.opacity_slider
        .set_value_from_code(f64::from(ov.background_opacity_percent));
    view.text_opacity_slider
        .set_value_from_code(f64::from(ov.text_opacity_percent));
    view.show_fps = ov.show_fps;
    view.orientation = orient;
    view.horizontal_anchor = h;
    view.vertical_anchor = v;
    view.slots = ov
        .slots
        .iter()
        .enumerate()
        .map(|(i, s)| crate::views_hw::common::OverlayMetricSlot {
            slot_id: (i + 1) as u32,
            metric_key: overlay_couple_id_for_cpu_metric(&s.cpu_metric),
            show_graph: s.show_graph,
            enabled: true,
        })
        .collect();
    view.sync_locale(ctx);
}

fn non_empty_opt(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn resolve_existing_artwork_path(g: &ConfigGameProfile) -> Option<String> {
    if let Some(custom) = g.custom_artwork_path.as_deref()
        && !custom.trim().is_empty()
        && std::fs::metadata(custom).is_ok_and(|m| m.is_file() && m.len() > 0)
    {
        return Some(custom.to_owned());
    }
    if let Some(cached) = g.cached_artwork_path.as_deref()
        && !cached.trim().is_empty()
        && std::fs::metadata(cached).is_ok_and(|m| m.is_file() && m.len() > 0)
    {
        return Some(cached.to_owned());
    }
    None
}

fn config_profile_to_core(g: &ConfigGameProfile) -> CoreGameProfile {
    CoreGameProfile {
        id: g.id.clone(),
        executable_path: g.executable_path.clone(),
        display_name: g.display_name.clone(),
        power_mode: g.power_mode,
        enabled: g.enabled,
        is_favorite: g.is_favorite,
        date_added_unix_ms: g
            .date_added_utc
            .as_deref()
            .and_then(preysense_core::games::parse_iso_utc_unix_ms),
        last_played_unix_ms: g
            .last_played_utc
            .as_deref()
            .and_then(preysense_core::games::parse_iso_utc_unix_ms),
        apply_windows_power_mode: g.apply_windows_power_mode,
        windows_power_mode: g.windows_power_mode.map(windows_power_mode_to_u8),
        apply_fan_override: g.apply_fan_override,
        fan_mode: g.fan_mode,
        apply_cpu_limits: g.apply_cpu_limits,
        cpu_pl1_watts: g.cpu_pl1_watts.and_then(|v| i32::try_from(v).ok()),
        cpu_pl2_watts: g.cpu_pl2_watts.and_then(|v| i32::try_from(v).ok()),
        tau_seconds: g.tau_seconds.and_then(|v| i32::try_from(v).ok()),
        apply_cpu_thermal_limit: g.apply_cpu_thermal_limit,
        cpu_thermal_limit_celsius: g
            .cpu_thermal_limit_celsius
            .and_then(|v| i32::try_from(v).ok()),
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
    GameProfileMatcher::new(&core_profiles, true)
}

impl HardwareBackendSlot {
    // The native dialog runs its own message loop. Keep the cooling controller
    // sampling throughout that loop, including while a user leaves it open.
    fn with_picker(
        &mut self,
        suspended: bool,
        pick: impl FnOnce() -> Option<PathBuf>,
    ) -> Option<PathBuf> {
        let Self::Production { runtime, .. } = self else {
            return pick();
        };
        if !runtime.running() {
            return None;
        }
        runtime.park(suspended);
        let result = pick();
        let mut quit = None;
        while runtime.running() && !runtime.try_resume() {
            let mut msg = MSG::default();
            // SAFETY: Same UI-thread Win32 dispatch as the outer loop. The
            // window procedures enqueue their actions until we own the runtime.
            unsafe {
                MsgWaitForMultipleObjectsEx(None, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        quit = Some(msg.wParam.0 as i32);
                    } else {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
        }
        // Dialog dispatch may have consumed a wake for other queued work.
        runtime.wake_host();
        if let Some(code) = quit {
            preysense_ui::window::post_quit(code);
        }
        if !runtime.running() {
            runtime.stop();
            return None;
        }
        if quit.is_none() { result } else { None }
    }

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
        cfg.intel_cpu_family_model =
            preysense_driver::msr::IntelTccTempMasks::try_get_intel_family_model();
        store.read(|saved| crate::services::factory_limits::apply_static_floors(&mut cfg, saved));
        // Gate Battery Calibration on live firmware uFunctionList & 0x02 + AC power,
        // matching PreySense.Core/Battery/BatteryCalibration.cs.
        cfg.battery_calibration_write_qualified = true;
        cfg.allow_sleep_safe_gpu_cap_in_d3 = true;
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
        let id = cached_identity().clone();
        let product = id.product_name.trim().to_owned();
        let has_identity = !product.is_empty();
        let (runtime, events) = Self::open_production_lazy_with_product(
            store,
            product,
            non_empty_opt(id.board_product),
            non_empty_opt(id.bios_version),
            non_empty_opt(id.ec_version),
        );
        Self::Production {
            runtime: crate::services::hardware_owner::RuntimeSlot::new(runtime),
            events,
            identity_loaded: has_identity,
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
        let id = cached_identity().clone();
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
                let prev_demand = runtime.coordinator().state().telemetry_demand;
                let prev_guard = runtime.coordinator().backend().display_return_guard();
                let (mut fresh_rt, fresh_rx) = Self::open_production_lazy_with_product(
                    Arc::clone(store),
                    product,
                    board.clone(),
                    bios.clone(),
                    ec.clone(),
                );
                optimus_guard::install_display_return_guard(&mut fresh_rt, &prev_guard);
                *runtime = fresh_rt;
                *events = fresh_rx;
                if !prev_demand.is_empty() {
                    let expected = runtime.coordinator().state().generation;
                    let _ = runtime.handle_command(CommandEnvelope {
                        request_id: RequestId(0),
                        expected_generation: Some(expected),
                        supersede_key: Some("telemetry_demand".to_owned()),
                        command: HardwareCommand::UpdateTelemetryDemand(prev_demand),
                    });
                }
            } else {
                runtime
                    .coordinator_mut()
                    .backend_mut()
                    .refresh_identity(board.clone(), bios.clone(), ec.clone());
            }
            let effective_product = runtime
                .coordinator()
                .backend()
                .config()
                .product_name
                .clone();
            if let Some(dc) = store.read(|cfg| cfg.calibration.discovery_cache.clone())
                && dc.matches_identity(
                    &effective_product,
                    board.as_deref(),
                    bios.as_deref(),
                    ec.as_deref(),
                )
            {
                runtime.seed_discovery_cache(dc.eram_base, dc.mchbar_base, dc.fan_variant_bit);
            }
        }
    }
}

/// Core runtime state shared by headless tests and the live Win32 message loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveModalKind {
    Generic,
    RefreshRateConfirm,
    ClearLogsConfirm,
    BatteryCalibrationConfirm { start: bool },
    GpuModeRebootConfirm(GpuModeTile),
    IgpuOnlyConfirm,
    AdapterPowerLimitConfirm { watts: u32 },
}

const REFRESH_CONFIRM_TIMEOUT: Duration = Duration::from_secs(15);
const DISPLAY_SETTLE: Duration = Duration::from_millis(300);

/// Other window messages may arrive before the hardware owner's completion wake.
fn take_ready<T>(slot: &mut Option<Receiver<T>>) -> Option<T> {
    let result = slot.as_ref()?.try_recv();
    if matches!(result, Err(mpsc::TryRecvError::Empty)) {
        return None;
    }
    *slot = None;
    result.ok()
}

/// GPU tile action clicked while a passive readout job was running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingGpuRequest {
    /// Tile click that still needs its confirmation flow.
    Select(GpuModeTile),
    /// Confirmed non-BIOS switch.
    Apply(GpuModeTile),
    /// Confirmed BIOS MUX switch from the reboot dialog.
    ApplyConfirmedBios(GpuModeTile),
}

const TELEMETRY_POLL_INTERVAL: Duration = Duration::from_secs(1);
const SIMULATOR_GPU_CAP_RANGE_WATTS: (i32, i32) =
    (preysense_defs::USER_POWER_LIMIT_MIN_WATTS as i32, 175);
const SIMULATOR_ADAPTER_PRESET_WATTS: [u32; 3] = [180, 230, 330];
const BATTERY_DETAILS_POLL_INTERVAL: Duration = Duration::from_secs(2);
const LIGHTING_ANIM_INTERVAL: Duration = Duration::from_nanos(33_333_333);
const LIGHTING_EDITOR_PLAYBACK_INTERVAL: Duration = Duration::from_nanos(16_666_667);

#[derive(Debug, Clone, Default, PartialEq)]
struct CachedBatteryEc {
    temperature_c: Option<f64>,
    voltage_mv: Option<u32>,
    current_ma: Option<i32>,
    cell_voltages_mv: Vec<u16>,
}

/// Demand-driven off-UI worker reading `IOCTL_BATTERY_QUERY_*` and WMI/CIMV2 fallbacks.
/// Created only while `Battery.Window` is open and dropped immediately when closed.
struct BatteryDetailsWorker {
    trigger_tx: mpsc::SyncSender<()>,
    result_rx: Receiver<LiveBatteryDetails>,
}

impl BatteryDetailsWorker {
    fn spawn(wake_hwnd_raw: isize) -> Option<Self> {
        let (trigger_tx, trigger_rx) = mpsc::sync_channel::<()>(1);
        let (result_tx, result_rx) = mpsc::sync_channel::<LiveBatteryDetails>(2);
        std::thread::Builder::new()
            .name("preysense-battery-details".into())
            .spawn(move || {
                let mut reader = BatteryDetailsReader::new();
                while trigger_rx.recv().is_ok() {
                    let details = reader.read();
                    if result_tx.send(details).is_err() {
                        break;
                    }
                    crate::tray_host::post_tray_wake(wake_hwnd_raw);
                }
            })
            .ok()?;
        Some(Self {
            trigger_tx,
            result_rx,
        })
    }

    fn request_refresh(&self) {
        let _ = self.trigger_tx.try_send(());
    }

    fn drain_latest(&self) -> Option<LiveBatteryDetails> {
        let mut latest = None;
        while let Ok(details) = self.result_rx.try_recv() {
            latest = Some(details);
        }
        latest
    }
}

#[derive(Debug, Clone, Copy)]
enum BatteryWriteKind {
    ChargeLimit {
        enabled: bool,
        revision: u64,
    },
    UsbCutoff {
        snapped: u32,
        revision: u64,
    },
    Calibration(bool),
    LcdOverdrive {
        enabled: bool,
        revision: u64,
    },
    BootAnimation {
        revision: u64,
    },
    CoolBoost {
        enabled: bool,
        revision: u64,
    },
    AdapterPowerLimit {
        watts: u32,
        confirm_on_success: bool,
        revision: u64,
    },
    CpuThermalLimit {
        mode: PowerMode,
        enabled: bool,
        target_celsius: Option<i32>,
        reset: bool,
        persist: bool,
        revision: u64,
    },
    ResetFanProfile,
}

#[derive(Debug, Clone)]
enum ControlWriteOutcome {
    Done,
    Unsupported,
    BootAnim {
        enabled: Option<bool>,
        cap: RuntimeCapabilityState,
    },
}

#[derive(Debug)]
struct CachedLightingDoc {
    stamp: (u64, Option<std::time::SystemTime>),
    favorites: Vec<String>,
    swatches: Vec<u32>,
    animations: Vec<crate::views_hw::keyboard::AnimationDocumentEntry>,
}

const FACTORY_LIMITS_RETRY_COOLDOWN: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrayAppearanceTracker {
    locale: Locale,
    theme: ApplicationTheme,
    is_light: bool,
}

impl TrayAppearanceTracker {
    fn new(locale: Locale, theme: ApplicationTheme, is_light: bool) -> Self {
        Self {
            locale,
            theme,
            is_light,
        }
    }

    fn sync(&mut self, core: &mut AppRuntimeCore, mut apply: impl FnMut(Locale, bool)) -> bool {
        if !core.take_tray_appearance_dirty()
            && core.locale == self.locale
            && core.state.theme == self.theme
        {
            return false;
        }
        let next_locale = core.locale;
        let next_is_light = core.resolve_theme().is_light;
        let changed = next_locale != self.locale || next_is_light != self.is_light;
        self.locale = next_locale;
        self.theme = core.state.theme;
        self.is_light = next_is_light;
        if changed {
            apply(next_locale, next_is_light);
        }
        changed
    }
}

struct DiscoveryBatch {
    profiles: Vec<CoreGameProfile>,
    failed_stores: Vec<CoreGameStorePlatform>,
}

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
    pub built_in_keyboard_watcher: Arc<BuiltInKeyboardWatcher>,
    built_in_wake_pending: Arc<AtomicBool>,
    built_in_dimmed_flag: Arc<AtomicBool>,
    built_in_watcher_dirty: bool,
    tray_hwnd_raw: isize,
    software_idle_dimmed: bool,
    pub hid_hub: Arc<HidArrivalHub>,
    pub hid_arrival: HidDeviceArrivalWatcher,
    pub game_session: Arc<GameSessionCoordinator>,
    session_edit: Option<GameEdit>,
    session_applied: Overrides,
    game_cpu_limits: Option<preysense_core::hardware_runtime::game_limits::GameCpuLimits>,
    session_policy: Option<ProcessorPolicySnapshot>,
    session_policy_gen: u64,
    policy_write_lock: Arc<Mutex<()>>,
    policy_write_gen: Arc<AtomicU64>,
    mode_policy: Option<(PowerMode, Overrides, bool, bool)>,
    mode_policy_rx: Option<Receiver<processor_snapshot::PolicyReport>>,
    mode_gpu_cap_applied: bool,
    pending_gpu_cap: Option<gpu_cap::PendingCap>,
    gpu_cap_gen: u64,
    gpu_cap_rx: Option<Receiver<(u64, CommandOutcome, bool)>>,
    pending_game_pl1_verify: Option<game_session_tuning::PendingGamePl1Verify>,
    game_pl1_verify_gen: Arc<AtomicU64>,
    game_pl1_verify_rx: Option<Receiver<(u64, Option<CommandOutcome>)>>,
    game_matcher: Arc<GameProfileMatcher>,
    game_hook: Option<ForegroundWinEventHook>,
    game_tracking: game_tracking::Tracking,
    game_fans_pending: bool,
    game_windows_pending: bool,
    lighting_host: Option<LightingHost>,

    last_lighting_devices_rev: u64,
    last_lighting_anim_tick: Option<Instant>,
    pending_kb_lighting_flush: bool,
    visibility: crate::visibility::FlyoutGroupCoordinator,
    auto_hide_scope: crate::visibility::AutoHideScope,
    focus_loss_hide_deadline: Option<Instant>,
    /// Operating mode whose palette color the host last resolved for follow-mode lighting.
    mode_lighting_seen: Option<PowerMode>,
    /// Firmware repaints mode LEDs during a transition, so host colors are restored after it settles.
    mode_lighting_restore_at: Option<Instant>,
    last_dashboard_vis_rev: u64,
    battery_worker: Option<BatteryDetailsWorker>,
    last_battery_details: Option<LiveBatteryDetails>,
    last_battery_ec: Option<CachedBatteryEc>,
    last_battery_cal_status: Option<(u8, RuntimeCapabilityState)>,
    battery_calibration_active: bool,
    next_battery_details_poll: Option<Instant>,
    agent_sample_until: Option<Instant>,
    last_telemetry_poll: Option<Instant>,
    suspended: bool,
    display_off: bool,
    trace_actions: bool,
    selected_display_id: String,
    accepted_refresh_rate_hz: Option<u32>,
    previous_refresh_rate_hz: Option<u32>,
    preview_monitor: Option<String>,
    refresh_confirm_deadline: Option<Instant>,
    auto_refresh_retry_pending: bool,
    auto_refresh_retry_at: Option<Instant>,
    active_modal: ActiveModalKind,
    mode_toast_layered: Option<crate::views::mode_toast::ModeToastLayeredHost>,
    run_on_startup: bool,
    run_on_startup_rollback: Option<bool>,
    startup_query_is_write: bool,
    startup_query_gen: u64,
    pending_charge_limit: Option<bool>,
    charge_limit_gen: u64,
    pending_usb_cutoff: Option<u8>,
    usb_cutoff_gen: u64,
    pending_lcd_overdrive: Option<bool>,
    lcd_overdrive_gen: u64,
    pending_boot_animation: Option<bool>,
    boot_animation_gen: u64,
    pending_cool_boost: Option<bool>,
    cool_boost_gen: u64,
    pending_battery_calibration: Option<bool>,
    adapter_power_limit_gen: u64,
    cpu_thermal_limit_gen: u64,
    dashboard_sync_pending: bool,
    settings_hw_sync_pending: bool,
    startup_query: OsQuery<Result<bool, String>>,
    boot_query: OsQuery<BootLogoProbeResult>,
    boot_animation_rx: Option<Receiver<Result<bool, HardwareBackendError>>>,
    dashboard_mode_rx: Option<Receiver<Option<PowerMode>>>,
    battery_ec_rx: Option<Receiver<Option<CachedBatteryEc>>>,
    battery_write_rx: Vec<Receiver<(BatteryWriteKind, Result<ControlWriteOutcome, String>)>>,
    deferred_control_writes: Vec<(BatteryWriteKind, Result<ControlWriteOutcome, String>)>,
    deferred_g1_actions: Vec<ViewAction>,
    deferred_g2_actions: Vec<HwViewAction>,
    epo_query: OsQuery<EpoProbe>,
    epo_action_query: OsQuery<(bool, preysense_driver::epo::IntelEpoOverrideOperationResult)>,
    epo_probe: Option<EpoProbe>,
    tuning_probe: TuningProbe,
    tuning_probe_rx: Option<Receiver<TuningProbeReply>>,
    reduced_motion: bool,
    hotkeys_dirty: bool,
    tray_appearance_dirty: bool,
    recording_hotkey: Option<(HotkeyAction, bool)>,
    pending_capture_cmd: Option<Option<bool>>,
    hotkey_sync: HotkeyHostSync,
    pending_hotkey: Option<(HotkeyAction, KeyboardShortcut)>,
    update_flow: update_flow::UpdateFlow,
    lighting_restore: lighting_restore::LightingRestoreState,
    cached_lighting_doc: Option<CachedLightingDoc>,
    has_saved_session: bool,
    discovery_cancel: Option<Arc<AtomicBool>>,
    discovery_gen: u64,
    discovery_rx: Option<(u64, Receiver<DiscoveryBatch>)>,
    artwork_in_flight: std::collections::HashSet<String>,
    artwork_generations: std::collections::HashMap<String, u64>,
    artwork_tx: mpsc::Sender<(String, u64, Option<String>)>,
    artwork_rx: Receiver<(String, u64, Option<String>)>,
    game_launch_tx: mpsc::Sender<(String, preysense_core::games::launcher::GameLaunchResult)>,
    game_launch_rx: Receiver<(String, preysense_core::games::launcher::GameLaunchResult)>,
    last_diagnostics_report: Option<HardwareDiagnosticsReport>,
    cached_factory_limits: Option<crate::services::factory_limits::FactoryLimits>,
    cached_dtt_apat_key: Option<crate::services::dtt_apat::DttApatCacheKey>,
    factory_limits_probed: bool,
    factory_limits_retry_after: Option<Instant>,
    last_gpu_capabilities: Option<preysense_gpu::dds::GpuModeCapabilities>,
    /// In-flight background GPU job (readout, dialog preparation, or mode switch).
    gpu_job: Option<GpuJobHandle>,
    /// GPU tile action deferred until the in-flight passive readout finishes.
    pending_gpu_request: Option<PendingGpuRequest>,
    gpu_cancel: Arc<AtomicBool>,
    gpu_readout: Option<preysense_core::gpu_switch::GpuDisplayReadout>,
    /// Last DDS selection reported by NVIDIA; kept while the dGPU sleeps.
    last_dds_status: Option<preysense_gpu::dds::DdsStatus>,
    /// Ensures the one-time startup DDS/routing capability probe wakes the dGPU.
    gpu_startup_routing_wake_done: bool,
    /// Ensures the one-time startup NVPCF/NVML capability probe wakes the dGPU.
    gpu_startup_cap_probe_done: bool,
    /// Defers the startup waking tuning probe if a passive probe is already in flight.
    tuning_probe_wake_pending: bool,
    /// Set after a GPU topology change so the next naturally awake NVML read revalidates
    /// the persisted `Calibration.GpuBasePowerWatts`.
    gpu_baseline_revalidation_pending: bool,
    /// Mode selected purely for viewing/editing inside the Tuning window.
    tuning_selected_mode: Option<PowerMode>,
    display_writer: Option<DisplayWriter>,
    display_summary: Option<ActiveDisplaySummary>,
    /// Background summary read tagged with the epoch it started in.
    display_summary_rx: Option<(u64, Receiver<ActiveDisplaySummary>)>,
    display_refresh_at: Option<Instant>,
    display_return_guard: Arc<DisplayReturnGuard>,
    frequency_limits: Option<frequency::Probe>,
    frequency_limits_rx: Option<Receiver<frequency::Probe>>,
    game_restore_at: Option<Instant>,
    game_restore_failures: usize,
    /// Bumped by every authoritative summary (GPU switch, refresh-rate write) so an
    /// older background read cannot overwrite it.
    display_summary_epoch: u64,
    last_intel_epo_error: Option<String>,
    last_telemetry_demand: TelemetryDemand,
    last_power_source_for_mode: PowerSourceKind,
    ac_inlet: AcInletState,
    usb_c_pd_active: bool,
    usb_c_pd_watts: Option<u32>,
    power_inlet_probe_rx: Option<Receiver<PowerInletProbeReply>>,
    mode_transition_gen: Arc<std::sync::atomic::AtomicU64>,
    pending_mode_source: PowerSourceKind,
    mode_key_previous_mode: Option<PowerMode>,
    supported_modes: Vec<PowerMode>,
    last_mode_key: Option<(Instant, PowerSourceKind)>,
    deferred_mode_key: Option<PowerSourceKind>,
    pending_tuning: Option<Overrides>,
    staged_mode: Option<manual_mode::ModeWork>,
    manual_mode_rx: Option<Receiver<manual_mode::ModeReport>>,
    simulate_mode: bool,
    next_request_id: u64,
    cool_boost_supported: Option<bool>,
    cool_boost_probe_rx: Option<Receiver<Option<bool>>>,
    lcd_overdrive_probe_rx: Option<Receiver<Option<session_restore::OverdriveRestore>>>,
    session_restore_pending_source: bool,
    session_restore_rx: Option<Receiver<session_restore::RestoreReport>>,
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
        let has_saved_session = options.config_path.is_file();
        let store =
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
        let cfg = store.shared_snapshot();
        log.set_debug_enabled(cfg.general.debug_logging);

        let mut state = AppState::new();
        apply_config_to_app_state(&cfg, &mut state);
        let locale = parse_locale(&cfg.general.language);
        let overlay = OverlayServiceBridge::new(Arc::clone(&store));
        let simulate_mode = options.simulate.is_some();
        if !simulate_mode {
            // Warm the SMBIOS RAM speed cache off the UI thread so startup never blocks on RSMB.
            let _ = std::thread::Builder::new()
                .name("preysense-smbios".to_owned())
                .spawn(|| {
                    let _ = crate::services::acer_model::cached_ram_speed_mhz();
                });
        }
        let (backend, initial_power_source) = match options.simulate {
            Some(scenario) => {
                let sim = HardwareSimulator::new(scenario);
                let ps = sim.power_source;
                state.power_source = ps;
                (HardwareBackendSlot::Simulator(sim), ps)
            }
            None => {
                let ps = preysense_platform::power::read_system_power_source();
                state.power_source = ps;
                (
                    HardwareBackendSlot::open_production_lazy(Arc::clone(&store)),
                    ps,
                )
            }
        };
        let demand_tracker = Arc::new(Mutex::new(TelemetryDemandTracker::new()));
        let demand_sink: Arc<dyn crate::services::fan_window_telemetry::TelemetryDemandSink> =
            demand_tracker.clone();
        let fan_window_telemetry = FanWindowTelemetry::new(demand_sink);
        let keyboard_activity = Arc::new(KeyboardActivityMonitor::new(
            crate::services::keyboard_activity::Win32InputClock,
        ));
        let built_in_keyboard_watcher =
            Arc::new(BuiltInKeyboardWatcher::new(Arc::clone(&keyboard_activity)));
        crate::services::window_surface_diagnostics::install_logger(log.logger_arc());
        crate::services::system_events::install_logger(log.logger_arc());
        crate::services::hardware_owner::install_logger(log.logger_arc());
        let hid_hub = Arc::new(HidArrivalHub::new());
        let hid_arrival = HidDeviceArrivalWatcher::new_passive(Arc::clone(&hid_hub));
        let (artwork_tx, artwork_rx) = mpsc::channel();
        let (game_launch_tx, game_launch_rx) = mpsc::channel();
        let game_matcher = build_game_matcher(&cfg.games.profiles);
        // Migrate legacy global PROCHOT override into per-mode settings once while retaining baseline.
        let legacy_prochot_target = cfg
            .profiles
            .cpu_thermal_limit
            .as_ref()
            .filter(|s| s.enabled)
            .and_then(|s| s.target_celsius.filter(|&c| (50..=125).contains(&c)));
        if let Some(target_c) = legacy_prochot_target {
            let target_u32 = target_c as u32;
            let _ = store.mark_dirty_update(Instant::now(), |c| {
                let any_per_mode = preysense_config::schema::CANONICAL_MODE_ORDER
                    .iter()
                    .any(|m| {
                        let t = &c.profiles.mode(m).tuning;
                        t.apply_cpu_thermal_limit || !t.cpu_thermal_limit_celsius.is_inherit()
                    });
                if !any_per_mode {
                    for m in preysense_config::schema::CANONICAL_MODE_ORDER {
                        let t = &mut c.profiles.mode_mut(m).tuning;
                        t.apply_cpu_thermal_limit = true;
                        t.cpu_thermal_limit_celsius =
                            preysense_config::schema::SparseOverride::Value(target_u32);
                    }
                }
                if let Some(legacy) = c.profiles.cpu_thermal_limit.as_mut() {
                    legacy.enabled = false;
                    legacy.target_celsius = None;
                    legacy.restore_pending = false;
                }
            });
        }
        // Always follow the Windows client-area animation setting (`SPI_GETCLIENTAREAANIMATION`).
        let reduced_motion = false;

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
            built_in_keyboard_watcher,
            built_in_wake_pending: Arc::new(AtomicBool::new(false)),
            built_in_dimmed_flag: Arc::new(AtomicBool::new(false)),
            built_in_watcher_dirty: false,
            tray_hwnd_raw: 0,
            software_idle_dimmed: false,
            hid_hub,
            hid_arrival,
            game_session: Arc::new(GameSessionCoordinator::new()),
            session_edit: None,
            session_applied: Overrides::default(),
            game_cpu_limits: None,
            session_policy: None,
            session_policy_gen: 0,
            policy_write_lock: Arc::new(Mutex::new(())),
            policy_write_gen: Arc::new(AtomicU64::new(0)),
            mode_policy: None,
            mode_policy_rx: None,
            mode_gpu_cap_applied: false,
            pending_gpu_cap: None,
            gpu_cap_gen: 0,
            gpu_cap_rx: None,
            pending_game_pl1_verify: None,
            game_pl1_verify_gen: Arc::new(AtomicU64::new(0)),
            game_pl1_verify_rx: None,
            game_matcher: Arc::new(game_matcher),
            game_hook: None,
            game_tracking: Default::default(),
            game_fans_pending: false,
            game_windows_pending: false,
            lighting_host: None,

            last_lighting_devices_rev: 0,
            last_lighting_anim_tick: None,
            pending_kb_lighting_flush: false,
            visibility: crate::visibility::FlyoutGroupCoordinator::new(),
            auto_hide_scope: crate::visibility::AutoHideScope::new(),
            focus_loss_hide_deadline: None,
            mode_lighting_seen: None,
            mode_lighting_restore_at: None,
            last_dashboard_vis_rev: 0,
            battery_worker: None,
            last_battery_details: None,
            last_battery_ec: None,
            last_battery_cal_status: None,
            battery_calibration_active: false,
            next_battery_details_poll: None,
            agent_sample_until: None,
            last_telemetry_poll: None,
            suspended: false,
            display_off: false,
            trace_actions: false,
            selected_display_id: "internal".to_owned(),
            accepted_refresh_rate_hz: None,
            previous_refresh_rate_hz: None,
            preview_monitor: None,
            refresh_confirm_deadline: None,
            auto_refresh_retry_pending: false,
            auto_refresh_retry_at: None,
            active_modal: ActiveModalKind::Generic,
            mode_toast_layered: None,
            run_on_startup: false,
            run_on_startup_rollback: None,
            startup_query_is_write: false,
            startup_query_gen: 0,
            pending_charge_limit: None,
            charge_limit_gen: 0,
            pending_usb_cutoff: None,
            usb_cutoff_gen: 0,
            pending_lcd_overdrive: None,
            lcd_overdrive_gen: 0,
            pending_boot_animation: None,
            boot_animation_gen: 0,
            pending_cool_boost: None,
            cool_boost_gen: 0,
            pending_battery_calibration: None,
            adapter_power_limit_gen: 0,
            cpu_thermal_limit_gen: 0,
            dashboard_sync_pending: false,
            settings_hw_sync_pending: false,
            startup_query: OsQuery::default(),
            boot_query: OsQuery::default(),
            boot_animation_rx: None,
            dashboard_mode_rx: None,
            battery_ec_rx: None,
            battery_write_rx: Vec::new(),
            deferred_control_writes: Vec::new(),
            deferred_g1_actions: Vec::new(),
            deferred_g2_actions: Vec::new(),
            epo_query: OsQuery::default(),
            epo_action_query: OsQuery::default(),
            epo_probe: None,
            tuning_probe: TuningProbe::default(),
            tuning_probe_rx: None,
            reduced_motion,
            hotkeys_dirty: false,
            tray_appearance_dirty: false,
            recording_hotkey: None,
            pending_capture_cmd: None,
            hotkey_sync: HotkeyHostSync::default(),
            pending_hotkey: None,
            update_flow: Default::default(),
            lighting_restore: Default::default(),
            cached_lighting_doc: None,
            has_saved_session,
            discovery_cancel: None,
            discovery_gen: 0,
            discovery_rx: None,
            artwork_in_flight: std::collections::HashSet::new(),
            artwork_generations: std::collections::HashMap::new(),
            artwork_tx,
            artwork_rx,
            game_launch_tx,
            game_launch_rx,
            last_diagnostics_report: None,
            cached_factory_limits: None,
            cached_dtt_apat_key: None,
            factory_limits_probed: false,
            factory_limits_retry_after: None,
            last_gpu_capabilities: None,
            gpu_job: None,
            pending_gpu_request: None,
            gpu_cancel: Arc::new(AtomicBool::new(false)),
            gpu_readout: None,
            last_dds_status: None,
            gpu_startup_routing_wake_done: false,
            gpu_startup_cap_probe_done: false,
            tuning_probe_wake_pending: false,
            gpu_baseline_revalidation_pending: false,
            tuning_selected_mode: None,
            display_writer: None,
            display_summary: simulate_mode.then(simulated_display_summary),
            display_summary_rx: None,
            display_refresh_at: None,
            display_return_guard: Arc::new(DisplayReturnGuard::new(Arc::new(SystemClock::new()))),
            frequency_limits: None,
            frequency_limits_rx: None,
            game_restore_at: None,
            game_restore_failures: 0,
            display_summary_epoch: 0,
            last_intel_epo_error: None,
            last_telemetry_demand: TelemetryDemand::NONE,
            last_power_source_for_mode: initial_power_source,
            ac_inlet: AcInletState::Unknown,
            usb_c_pd_active: false,
            usb_c_pd_watts: None,
            power_inlet_probe_rx: None,
            mode_transition_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            pending_tuning: None,
            staged_mode: None,
            manual_mode_rx: None,
            pending_mode_source: PowerSourceKind::Unknown,
            mode_key_previous_mode: None,
            supported_modes: PowerMode::ALL.to_vec(),
            last_mode_key: None,
            deferred_mode_key: None,
            simulate_mode,
            next_request_id: 1,
            cool_boost_supported: None,
            cool_boost_probe_rx: None,
            lcd_overdrive_probe_rx: None,
            session_restore_pending_source: false,
            session_restore_rx: None,
            shut_down: false,
        })
    }

    fn has_active_software_fan_curve(&self) -> bool {
        let key = mode_config_key(self.state.active_mode);
        self.store.read(|cfg| {
            let fan = &cfg.profiles.mode(key).fan;
            self.session_fan_override().unwrap_or(fan.control_mode)
                == preysense_contracts::FanControlMode::Custom
                && cfg.profiles.custom_method == preysense_contracts::FanControlMethod::Software
                && fan
                    .software_curve
                    .as_ref()
                    .is_some_and(|table| !table.rows.is_empty())
        })
    }

    fn ensure_backend_identity(&mut self) {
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
    }

    fn compute_telemetry_demand(&self) -> TelemetryDemand {
        let actively_visible = |hwnd: Option<HWND>, visible: bool| {
            visible && hwnd.is_none_or(preysense_ui::window::is_window_visible_and_not_minimized)
        };
        let mut demand = TelemetryDemand::NONE;
        if self.agent_sample_until.is_some() {
            demand = demand.union(TelemetryDemand::MAIN_WINDOW).union(TelemetryDemand::OVERLAY);
        }
        if self
            .windows
            .dashboard
            .as_ref()
            .is_some_and(|w| actively_visible(w.hwnd(), w.is_visible()))
        {
            demand = demand.union(TelemetryDemand::MAIN_WINDOW);
        }
        if self
            .windows
            .battery
            .as_ref()
            .is_some_and(|w| actively_visible(w.hwnd(), w.is_visible()))
        {
            demand = demand.union(TelemetryDemand::BATTERY_WINDOW);
        }
        if self
            .windows
            .native_ec_stage_editor
            .as_ref()
            .is_some_and(|w| actively_visible(w.hwnd(), w.is_visible()))
        {
            demand = demand.union(TelemetryDemand::FAN_WINDOW);
        }
        if self.has_active_software_fan_curve() {
            demand = demand.union(TelemetryDemand::FAN_CONTROLLER);
        }
        demand = demand.union(self.overlay.telemetry_demand());
        demand
    }

    fn requested_overlay_metrics(&self) -> preysense_core::telemetry::TelemetryMetrics {
        use preysense_core::telemetry::TelemetryMetrics as Metrics;
        let selected = Metrics(self.overlay.demand_state().selected_metrics.0);
        if self.agent_sample_until.is_none() {
            return selected;
        }
        selected
            .union(Metrics::METRICS_WINDOW_METRICS)
            .union(Metrics::CPU_USAGE)
            .union(Metrics::CPU_VOLTAGE)
            .union(Metrics::CPU_CLOCK)
            .union(Metrics::CPU_EFFECTIVE_CLOCK)
            .union(Metrics::GPU_USAGE)
            .union(Metrics::GPU_VOLTAGE)
            .union(Metrics::GPU_ACTIVE_CLOCK)
            .union(Metrics::GPU_MEMORY)
            .union(Metrics::GPU_MEMORY_CLOCK)
    }

    fn sync_telemetry_demand(&mut self) -> TelemetryDemand {
        let demand = self.compute_telemetry_demand();
        if !demand.is_empty() {
            self.ensure_backend_identity();
        }
        let metrics = self.requested_overlay_metrics();
        if demand.contains(TelemetryDemand::OVERLAY)
            && let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend
        {
            runtime.set_overlay_metrics(metrics);
        }
        if demand == self.last_telemetry_demand {
            return demand;
        }
        if demand.is_empty() {
            self.last_telemetry_poll = None;
        }
        if !demand.contains(TelemetryDemand::BATTERY_WINDOW) {
            self.battery_worker = None;
            self.next_battery_details_poll = None;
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
            tracker.set_consumer(
                TelemetryDemand::FAN_CONTROLLER,
                demand.contains(TelemetryDemand::FAN_CONTROLLER),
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

    /// Starts demand-driven telemetry at launch, including minimized starts.
    fn sync_startup_telemetry_demand(&mut self) {
        let any_saved_curve = self.store.read(|cfg| {
            cfg.profiles.custom_method == preysense_contracts::FanControlMethod::Software
                && PowerMode::ALL.iter().any(|&mode| {
                    let fan = &cfg.profiles.mode(mode_config_key(mode)).fan;
                    fan.control_mode == preysense_contracts::FanControlMode::Custom
                        && fan
                            .software_curve
                            .as_ref()
                            .is_some_and(|table| !table.rows.is_empty())
                })
        });
        if any_saved_curve
            && let HardwareBackendSlot::Production {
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
            if let Ok(mode) = runtime.coordinator_mut().backend_mut().read_power_mode() {
                self.state.active_mode = mode;
                self.state.dashboard_model.active_mode = mode;
            }
        }
        let _ = self.sync_telemetry_demand();
    }

    fn sync_fan_window_demand(&mut self) {
        let visible = self
            .windows
            .is_visible(WindowSurfaceId::NativeEcStageEditor);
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
        self.game_matcher = Arc::new(matcher);
        if self.simulate_mode {
            return;
        }
        if has_profiles && self.game_hook.is_none() {
            match ForegroundWinEventHook::install() {
                Ok(hook) => {
                    hook.set_wake_handle(self.tray_hwnd_raw);
                    self.game_hook = Some(hook);
                }
                Err(err) => self
                    .log
                    .logger()
                    .warn(&format!("Game foreground watcher unavailable: {err}")),
            }
        } else if !has_profiles && !self.game_session.is_active() {
            self.game_hook = None;
        }
    }

    /// Processes one foreground window activation against enabled game profiles.
    /// Alt-tabbing away keeps the session active while the game PID remains alive;
    /// once the active game process exits, the pre-game baseline is restored.
    fn handle_foreground_activation(&mut self, activation: &ForegroundActivation) {
        if self.game_restore_failures != 0 || self.suspended {
            return;
        }
        let path_str = activation.executable_path.to_string_lossy();
        let matched = self
            .game_matcher
            .match_executable(Some(path_str.as_ref()))
            .cloned();
        if let Some(profile) = matched {
            let started = Some(activation.start_time_unix_ms);
            let same_profile = self
                .game_session
                .active_profile()
                .is_some_and(|p| p.id == profile.id);
            if same_profile
                && self
                    .game_session
                    .matches_active_process(activation.process_id, started)
            {
                return;
            }
            if !same_profile {
                self.record_game_played(&profile.id, activation.start_time_unix_ms);
            }
            if !profile.enabled
                || !preysense_core::games::is_supported_power_mode(profile.power_mode)
            {
                return;
            }
            let previous_mode = self.state.active_mode;
            if self.game_session.is_active() {
                let prev_pid = self.game_session.process_id();
                if !same_profile && !self.apply_game_profile_settings(&profile) {
                    self.revert_current_game();
                    return;
                }
                if !self.game_session.try_handoff(
                    prev_pid,
                    activation.process_id,
                    started,
                    Some(path_str.as_ref()),
                ) {
                    self.revert_current_game();
                    return;
                }
                let resume = self.game_tracking.resume_pending;
                self.game_tracking = Default::default();
                if same_profile {
                    if resume && !self.reapply_game_after_resume() {
                        self.handle_game_process_exit(activation.process_id);
                    }
                    return;
                }
                self.session_edit = None;
                self.game_session.update_active_profile(&profile);
            } else {
                self.ensure_backend_identity();
                let captured = {
                    let mode_key = mode_config_key(self.state.active_mode);
                    let cfg = self.store.shared_snapshot();
                    let mode_profile = cfg.profiles.mode(mode_key);
                    let boost_mode = mode_profile
                        .tuning
                        .cpu_boost_mode
                        .as_option()
                        .copied()
                        .map_or(1, i32::from);
                    match &mut self.backend {
                        HardwareBackendSlot::Production { runtime, .. } => {
                            let game = GameTuning::read(&core_profile_to_config(&profile));
                            let tuning = game.overrides.resolve(Overrides::from_mode(
                                cfg.profiles.mode(mode_config_key(game.mode)),
                            ));
                            let needs_limits = game.enabled
                                && tuning.limits
                                && (tuning.pl1.is_some()
                                    || tuning.pl2.is_some()
                                    || tuning.tau.is_some());
                            runtime.capture_game_tuning_snapshot(
                                self.state.active_mode,
                                boost_mode,
                                needs_limits,
                            )
                        }
                        HardwareBackendSlot::Simulator(sim) => GlobalTuningSnapshot {
                            power_mode: self.state.active_mode.to_wmi_byte(),
                            cpu_pl1_watts: sim.cpu_pl1_watts as i32,
                            cpu_pl2_watts: sim.cpu_pl2_watts as i32,
                            cpu_tau_seconds: mode_profile
                                .tuning
                                .tau_seconds
                                .as_option()
                                .copied()
                                .map_or(0, |v| v as i32),
                            cpu_boost_mode: boost_mode,
                            gpu_power_limit_watts: sim.gpu_power_cap_watts.map(|v| v as i32),
                            fan_mode: mode_profile.fan.control_mode,
                        },
                    }
                };
                if let Some(live) = power_mode_from_u8(captured.power_mode) {
                    self.state.active_mode = live;
                    self.state.dashboard_model.active_mode = live;
                }
                if self.game_session.try_begin(
                    &profile,
                    activation.process_id,
                    started,
                    Some(path_str.as_ref()),
                    Some(captured),
                ) {
                    self.state.mode_scheduler.cancel();
                    self.display_return_guard.release();
                    self.sync_display_return_context();
                    self.game_cpu_limits = None;
                    if self.apply_game_profile_settings(&profile) {
                        self.game_session.complete_activation();
                    } else {
                        // A rejected first command acquired no hardware ownership.
                        if !self.game_fans_pending
                            && !self.game_windows_pending
                            && self.session_applied == Overrides::default()
                            && self
                                .game_session
                                .captured_global_config()
                                .is_some_and(|base| {
                                    base.power_mode == self.state.active_mode.to_wmi_byte()
                                })
                        {
                            self.game_session.end();
                            self.game_cpu_limits = None;
                            self.sync_display_return_context();
                            self.close_quick_gaming_tuning_window();
                        } else {
                            self.handle_game_process_exit(activation.process_id);
                        }
                        return;
                    }
                }
            }
            self.show_game_mode_change(previous_mode);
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

    fn handle_game_process_exit(&mut self, pid: u32) {
        if !self.game_session.is_active() || self.game_session.process_id() != pid {
            return;
        }
        self.game_tracking = Default::default();
        let previous_mode = self.state.active_mode;
        let was_active =
            self.game_session.phase() == preysense_core::games::GameSessionPhase::Active;
        if self.restore_active_game_session() {
            if was_active {
                self.show_game_mode_change(previous_mode);
            }
            self.game_restore_failures = 0;
            self.game_restore_at = None;
            if self.store.read(|cfg| cfg.games.profiles.is_empty()) {
                self.game_hook = None;
            }
        } else {
            // A dead process handle is permanently signalled. Never arm it again.
            self.game_restore_at = [1, 3, 10]
                .get(self.game_restore_failures)
                .map(|&s| Instant::now() + Duration::from_secs(s));
            self.game_restore_failures += 1;
            if self.game_restore_at.is_none() {
                self.log
                    .logger()
                    .warn("Game settings recovery deferred until resume or a power source change.");
            }
        }
        if self.windows.is_visible(WindowSurfaceId::Dashboard) {
            self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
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
            let host = LightingHost::new(controller);
            host.set_ui_wake_handle(self.tray_hwnd_raw);
            host.set_display_off(self.display_off || self.suspended);
            let timeout_s = self
                .store
                .read(|cfg| cfg.lighting.keyboard.backlight_timeout_seconds)
                .min(u16::MAX as u32) as u16;
            host.configure_backlight_timeout(timeout_s);
            let _ = host.submit(LightingHostCommand::SetIdleTimeoutSeconds(u32::from(
                timeout_s,
            )));
            self.lighting_host = Some(host);
        }
        self.lighting_host.as_ref()
    }

    pub fn set_trace_actions(&mut self, enabled: bool) {
        self.trace_actions = enabled;
    }

    pub fn resolve_theme_for_tools(&self) -> ThemeTokens {
        self.resolve_theme()
    }

    /// Synchronously preloads live battery details & EC telemetry for CLI `--dump-ui-tree=Battery`.
    pub fn preload_battery_details_sync(&mut self) {
        if self.simulate_mode {
            return;
        }
        self.last_battery_details = Some(BatteryDetailsReader::new().read());
        self.refresh_battery_ec_cache();
        self.refresh_battery_calibration_cache();
        self.sync_open_window_snapshots(WindowSurfaceId::Battery);
    }

    pub fn hwnd_for_surface(&self, id: WindowSurfaceId) -> Option<HWND> {
        match id {
            WindowSurfaceId::Dashboard => self.windows.dashboard.as_ref().and_then(|w| w.hwnd()),
            WindowSurfaceId::Settings => self.windows.settings.as_ref().and_then(|w| w.hwnd()),
            WindowSurfaceId::Personalization => {
                self.windows.personalization.as_ref().and_then(|w| w.hwnd())
            }
            WindowSurfaceId::Hotkeys => self.windows.hotkeys.as_ref().and_then(|w| w.hwnd()),
            WindowSurfaceId::CustomModalDialog => {
                self.windows.custom_modal.as_ref().and_then(|w| w.hwnd())
            }
            WindowSurfaceId::ModeToast => self
                .mode_toast_layered
                .as_ref()
                .and_then(|t| t.hwnd())
                .or_else(|| self.windows.mode_toast.as_ref().and_then(|w| w.hwnd())),
            WindowSurfaceId::Update => self.windows.update.as_ref().and_then(|w| w.hwnd()),
            WindowSurfaceId::Battery => self.windows.battery.as_ref().and_then(|w| w.hwnd()),
            WindowSurfaceId::Diagnostics => {
                self.windows.diagnostics.as_ref().and_then(|w| w.hwnd())
            }
            WindowSurfaceId::ModeSettings | WindowSurfaceId::FanCurve => {
                self.windows.mode_settings.as_ref().and_then(|w| w.hwnd())
            }
            WindowSurfaceId::TuningSettings => self
                .windows
                .tuning_settings
                .as_ref()
                .and_then(|w| w.hwnd()),
            WindowSurfaceId::NativeEcStageEditor => self
                .windows
                .native_ec_stage_editor
                .as_ref()
                .and_then(|w| w.hwnd()),
            WindowSurfaceId::Keyboard => self.windows.keyboard.as_ref().and_then(|w| w.hwnd()),
            WindowSurfaceId::LightingSettings => self
                .windows
                .lighting_settings
                .as_ref()
                .and_then(|w| w.hwnd()),
            WindowSurfaceId::Games => self.windows.games.as_ref().and_then(|w| w.hwnd()),
            WindowSurfaceId::GameConfig => self.windows.game_config.as_ref().and_then(|w| w.hwnd()),
            WindowSurfaceId::GameDiscovery => {
                self.windows.game_discovery.as_ref().and_then(|w| w.hwnd())
            }
            WindowSurfaceId::QuickGaming => {
                self.windows.quick_gaming.as_ref().and_then(|w| w.hwnd())
            }
            WindowSurfaceId::Metrics => self.windows.metrics.as_ref().and_then(|w| w.hwnd()),
        }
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
        ThemeTokens::resolve(
            self.state.theme,
            custom.as_ref(),
            glass_accent,
            is_glass_backdrop_supported(),
        )
    }

    fn refresh_open_contexts(&self) {
        let theme = self.resolve_theme();
        popup_glass_backdrop::refresh_theme(&theme);
        let locale = self.locale;
        let temp_unit = self.state.temperature_unit;
        let reduced_motion = self.reduced_motion;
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
                ..HwViewContext::default()
            },
        );
        self.windows.set_reduced_motion_group2(reduced_motion);
    }

    pub fn set_reduced_motion_for_tools(&mut self, enabled: bool) {
        self.reduced_motion = enabled;
    }

    pub fn take_hotkeys_dirty(&mut self) -> bool {
        std::mem::take(&mut self.hotkeys_dirty)
    }

    pub fn take_tray_appearance_dirty(&mut self) -> bool {
        std::mem::take(&mut self.tray_appearance_dirty)
    }

    pub fn take_capture_cmd(&mut self) -> Option<Option<bool>> {
        self.pending_capture_cmd.take()
    }

    fn assign_shortcut(prefs: &mut HotkeyPreferences, action: HotkeyAction, key: KeyboardShortcut) {
        let field = match action {
            HotkeyAction::Dashboard => &mut prefs.dashboard,
            HotkeyAction::Games => &mut prefs.games,
            HotkeyAction::Overlay => &mut prefs.overlay,
            HotkeyAction::Eco => &mut prefs.eco,
            HotkeyAction::Quiet => &mut prefs.quiet,
            HotkeyAction::Balanced => &mut prefs.balanced,
            HotkeyAction::Performance => &mut prefs.performance,
            HotkeyAction::Turbo => &mut prefs.turbo,
            HotkeyAction::ModeKey => &mut prefs.mode_key,
            HotkeyAction::LightingBrightness { .. } => return,
        };
        *field = SparseField::Value(key.format_display());
    }

    fn sync_global_hotkeys(&mut self, backend: &mut dyn HotkeyBackend) {
        let mut prefs = self.store.shared_snapshot().hotkeys.clone();
        let pending = self.pending_hotkey.take();
        if let Some((action, key)) = pending {
            Self::assign_shortcut(&mut prefs, action, key);
        }
        let report = self.hotkey_sync.sync_from_preferences(&prefs, backend);
        for err in report.errors {
            self.log
                .logger()
                .warn(&format!("Global hotkey registration issue: {err}"));
        }
        // A rejected replacement can leave the same action registered under its old key.
        let mut rejected = false;
        if let Some((action, key)) = pending {
            rejected = self.hotkey_sync.shortcut_for(action) != Some(key);
            if !rejected
                && let Err(err) = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    Self::assign_shortcut(&mut cfg.hotkeys, action, key);
                })
            {
                self.log
                    .logger()
                    .warn(&format!("Could not save global hotkey: {err}"));
                self.hotkey_sync
                    .sync_from_preferences(&self.store.shared_snapshot().hotkeys, backend);
                rejected = true;
            }
        }
        self.sync_open_window_snapshots(WindowSurfaceId::Hotkeys);
        if rejected && let Some(win) = self.windows.hotkeys.as_ref() {
            win.with_view_mut(|view| view.show_shortcut_unavailable());
            win.sync_height_to_content();
            win.invalidate();
        }
    }

    fn lighting_target_to_device(target: LightingBrightnessTarget) -> Option<LightingTargetDevice> {
        match target {
            LightingBrightnessTarget::Linked => None,
            LightingBrightnessTarget::Keyboard => Some(LightingTargetDevice::Keyboard),
            LightingBrightnessTarget::DynamicBar => Some(LightingTargetDevice::LightBar),
            LightingBrightnessTarget::CoverLogo => Some(LightingTargetDevice::CoverLogo),
            LightingBrightnessTarget::TurboKey => Some(LightingTargetDevice::TurboKey),
        }
    }

    fn available_lighting_brightness_targets(&self) -> Vec<LightingBrightnessTarget> {
        let mut targets = vec![LightingBrightnessTarget::Keyboard];
        let mut push_unique = |t: LightingBrightnessTarget| {
            if !targets.contains(&t) {
                targets.push(t);
            }
        };
        if let Some(devices) = self
            .lighting_host
            .as_ref()
            .and_then(LightingHost::discovered_devices)
        {
            if devices.iter().any(|d| d.is_light_bar()) {
                push_unique(LightingBrightnessTarget::DynamicBar);
            }
            if devices
                .iter()
                .any(|d| d.is_cover_logo() || d.is_base_logo())
            {
                push_unique(LightingBrightnessTarget::CoverLogo);
            }
            if devices.iter().any(|d| d.is_mode_key()) {
                push_unique(LightingBrightnessTarget::TurboKey);
            }
        } else if let Some(fp) = self.current_firmware_fingerprint() {
            let cfg = self.store.shared_snapshot();
            if cfg.discovery_hints.matches_fingerprint(&fp) {
                for name in &cfg.discovery_hints.lighting_device_tabs {
                    match Self::hint_name_to_tab(name) {
                        Some(LightingDeviceTab::LightBar) => {
                            push_unique(LightingBrightnessTarget::DynamicBar);
                        }
                        Some(LightingDeviceTab::CoverLogo) => {
                            push_unique(LightingBrightnessTarget::CoverLogo);
                        }
                        Some(LightingDeviceTab::TurboKey) => {
                            push_unique(LightingBrightnessTarget::TurboKey);
                        }
                        _ => {}
                    }
                }
            }
        }
        // Keep any device with saved shortcuts visible so users can always inspect/clear them.
        let cfg = self.store.shared_snapshot();
        for t in LightingBrightnessTarget::DEVICE_TARGETS {
            if cfg
                .hotkeys
                .lighting
                .pair_for_device(t.config_key())
                .is_some_and(|p| !p.is_default())
            {
                push_unique(t);
            }
        }
        targets
    }

    fn apply_lighting_brightness_step(
        &mut self,
        target: LightingBrightnessTarget,
        delta: i8,
        use_fn_ladder: bool,
    ) {
        self.step_saved_lighting_brightness(target, delta, use_fn_ladder);
    }

    fn keyboard_zone_count(&self) -> usize {
        if let Some(devices) = self
            .lighting_host
            .as_ref()
            .and_then(LightingHost::discovered_devices)
            && let Some(kb) = devices
                .iter()
                .find(|d| d.kind.eq_ignore_ascii_case("Keyboard"))
        {
            return match kb.leds.len() {
                3 => 3,
                4 => 4,
                _ => 0,
            };
        }
        self.windows
            .keyboard
            .as_ref()
            .map(|w| w.with_view(|v| v.keyboard_canvas.zone_count as usize))
            .unwrap_or(0)
    }

    fn submit_lighting_device_from_config(&mut self, device: LightingTargetDevice) {
        self.note_user_lighting_edit();
        self.apply_saved_lighting_device(device);
    }

    fn edit_lighting_device(
        &mut self,
        device: LightingTargetDevice,
        edit: impl FnOnce(
            &mut DeviceLightingConfig,
            &mut KeyboardLightingConfig,
            &mut CoverLightingConfig,
        ),
    ) {
        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
            let lighting = &mut cfg.lighting;
            let entry = lighting
                .devices
                .entry(device_lighting_key(device).to_owned())
                .or_default();
            edit(entry, &mut lighting.keyboard, &mut lighting.cover);
        });
        self.submit_lighting_device_from_config(device);
    }

    fn submit_typing_overlay_style(&mut self) {
        let (color_hex, secondary_color_hex, third_color_hex, fourth_color_hex, auto_color) =
            self.store.read(|cfg| {
                let kb = &cfg.lighting.keyboard;
                (
                    kb.overlay_color_hex.clone(),
                    kb.overlay_secondary_color_hex.clone(),
                    kb.overlay_third_color_hex.clone(),
                    kb.overlay_fourth_color_hex.clone(),
                    kb.overlay_auto_color,
                )
            });
        if let Some(host) = self.ensure_lighting_host() {
            let _ = host.submit(LightingHostCommand::SetTypingOverlayStyle {
                color_hex,
                secondary_color_hex,
                third_color_hex,
                fourth_color_hex,
                auto_color,
            });
        }
    }

    fn build_active_fan_profile_spec(
        &self,
        mode: PowerMode,
    ) -> (
        preysense_contracts::FanControlMode,
        preysense_contracts::FanControlMethod,
        CoreSoftwareFanResponseMode,
        FanCurveProfile,
        Option<u8>,
        Option<u8>,
    ) {
        let key = mode_config_key(mode);
        self.store.read(|cfg| {
            let fan = &cfg.profiles.mode(key).fan;
            let method = cfg.profiles.custom_method;
            let resp = match cfg.profiles.software_response_mode {
                SoftwareFanResponseMode::Fast => CoreSoftwareFanResponseMode::Fast,
                SoftwareFanResponseMode::Smooth => CoreSoftwareFanResponseMode::Smooth,
                SoftwareFanResponseMode::Balanced => CoreSoftwareFanResponseMode::Balanced,
            };
            let software_cooling_points = fan
                .software_curve
                .as_ref()
                .and_then(|table| unpack_software_curve(table).ok())
                .map(|pts| {
                    pts.into_iter()
                        .map(|p| SoftwareCoolingPoint {
                            cpu_temp_c: i32::from(p.cpu_temp_c),
                            gpu_temp_c: i32::from(p.gpu_temp_c),
                            cooling_percent: i32::from(p.cooling_percent),
                            gpu_cooling_percent: p.gpu_cooling_percent.map(i32::from),
                            cpu_target_rpm: p.cpu_target_rpm.map(i32::from),
                            gpu_target_rpm: p.gpu_target_rpm.map(i32::from),
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let (native_stages, cpu_ceil, gpu_ceil) = fan
                .native_stages
                .as_ref()
                .and_then(|table| unpack_native_stages(table).ok())
                .map(|unpacked| {
                    let stages = unpacked
                        .stages
                        .into_iter()
                        .map(|s| NativeEcStageConfig {
                            cpu_rise_c: s.cpu_rise_c,
                            cpu_fall_c: s.cpu_fall_c,
                            gpu_rise_c: s.gpu_rise_c,
                            gpu_fall_c: s.gpu_fall_c,
                            cpu_target_rpm: s.cpu_target_rpm,
                            gpu_target_rpm: s.gpu_target_rpm,
                            transition_counter: s.transition_counter.clamp(0, 255),
                            filter_enabled: s.filter_enabled,
                        })
                        .collect::<Vec<_>>();
                    (
                        Some(stages),
                        unpacked.cpu_ceiling_rpm.map(|v| v as i32),
                        unpacked.gpu_ceiling_rpm.map(|v| v as i32),
                    )
                })
                .unwrap_or((None, None, None));
            let rom_curve = match &self.backend {
                HardwareBackendSlot::Production { runtime, .. } => runtime.rom_fan_curve(mode),
                HardwareBackendSlot::Simulator(_) => None,
            };
            let profile = FanCurveProfile {
                hysteresis_celsius: cfg.profiles.hysteresis_celsius.min(126) as i32,
                software_cooling_points,
                native_stages,
                native_custom_cpu_ceiling_rpm: cpu_ceil,
                native_custom_gpu_ceiling_rpm: gpu_ceil,
                rom_curve,
                ..FanCurveProfile::generic_default()
            };
            let cpu_boost = match fan.wmi_cpu_boost_percent {
                SparseOverride::Value(v) => Some(v.min(100) as u8),
                _ => None,
            };
            let gpu_boost = match fan.wmi_gpu_boost_percent {
                SparseOverride::Value(v) => Some(v.min(100) as u8),
                _ => None,
            };
            (
                fan.control_mode,
                method,
                resp,
                profile,
                cpu_boost,
                gpu_boost,
            )
        })
    }

    fn disarm_software_fan_loop(&mut self) {
        if let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend {
            runtime.configure_software_fan_curve(None, CoreSoftwareFanResponseMode::Balanced);
        }
    }

    fn sync_software_fan_curve_config(&mut self) {
        let mode = self.state.active_mode;
        let (fan_mode, method, resp, mut profile, _, _) = self.build_active_fan_profile_spec(mode);
        if fan_mode == preysense_contracts::FanControlMode::Custom
            && method == preysense_contracts::FanControlMethod::Software
            && !profile.software_cooling_points.is_empty()
        {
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
                if profile.rom_curve.is_none() && runtime.factory_fan_table(mode).is_none() {
                    profile.rom_curve = runtime.rom_fan_curve_or_qualify(mode);
                }
                runtime.configure_software_fan_curve(Some(profile), resp);
            }
        } else {
            self.disarm_software_fan_loop();
        }
        let _ = self.sync_telemetry_demand();
    }

    fn apply_active_fan_profile(&mut self) {
        let mode = self.state.active_mode;
        let target = self
            .store
            .read(|cfg| cfg.profiles.mode(mode_config_key(mode)).fan.control_mode);
        if target == preysense_contracts::FanControlMode::Custom {
            let applied = self.apply_custom_fans(mode);
            if applied != game_session_tuning::FanApply::Applied {
                self.log.logger().warn(&format!(
                    "Custom fan profile for {} finished with incomplete apply.",
                    mode_config_key(mode)
                ));
            }
        } else {
            self.disarm_software_fan_loop();
            self.send_command(
                HardwareCommand::Fan(FanCommand::SetMode(target)),
                Some("fan_mode"),
            );
        }
        let _ = self.sync_telemetry_demand();
    }

    fn apply_auto_refresh_rate_for_source(&mut self, source: PowerSourceKind) {
        if source == PowerSourceKind::Unknown {
            return;
        }
        let enabled = self.store.read(|cfg| cfg.display.auto_refresh_rate);
        if !enabled {
            return;
        }
        if self.simulate_mode {
            return;
        }
        if !self.submit_display_write(DisplayWrite::Auto(source)) {
            self.log
                .logger()
                .warn("Could not queue automatic panel refresh.");
        }
    }

    fn can_probe_factory_limits(&self, now: Instant) -> bool {
        !self.factory_limits_probed
            && !self.factory_limits_retry_after.is_some_and(|at| now < at)
            && self.cached_factory_limits.as_ref().is_none_or(|limits| {
                crate::services::factory_limits::is_erm4_source(
                    limits.factory_mode_limit_source.as_deref(),
                )
            })
    }

    fn factory_needs_gpu_baseline(&self) -> bool {
        self.cached_factory_limits.as_ref().is_some_and(|limits| {
            crate::services::factory_limits::is_erm4_source(
                limits.factory_mode_limit_source.as_deref(),
            ) && limits
                .factory_mode_limits
                .iter()
                .any(|row| row.gpu_watts.is_none())
        })
    }

    fn record_factory_limits_probe_result(
        &mut self,
        limits: &Option<crate::services::factory_limits::FactoryLimits>,
        now: Instant,
    ) {
        if let Some(found) = limits {
            self.cached_factory_limits = Some(found.clone());
            self.factory_limits_probed = true;
            self.factory_limits_retry_after = None;
        } else {
            self.factory_limits_probed = false;
            self.factory_limits_retry_after = Some(now + FACTORY_LIMITS_RETRY_COOLDOWN);
        }
    }

    fn calibration_provenance_matches(
        &self,
        cfg: &preysense_config::schema::PreySenseConfigV5,
    ) -> bool {
        match &self.backend {
            HardwareBackendSlot::Production { runtime, .. } => {
                crate::services::factory_limits::provenance_matches(
                    &cfg.calibration,
                    runtime.coordinator().backend().config(),
                )
            }
            HardwareBackendSlot::Simulator(_) => false,
        }
    }

    fn persist_gpu_baseline_if_needed(
        &mut self,
        observed_baseline: Option<i32>,
        erm4_supported: Option<bool>,
    ) {
        let HardwareBackendSlot::Production {
            runtime,
            identity_loaded,
            ..
        } = &self.backend
        else {
            return;
        };
        if !*identity_loaded {
            return;
        }
        let runtime_cfg = runtime.coordinator().backend().config();
        let revalidation_pending = self.gpu_baseline_revalidation_pending;
        let plan = self.store.read(|cfg| {
            crate::services::factory_limits::plan_gpu_baseline_persistence(
                cfg,
                runtime_cfg,
                observed_baseline,
                erm4_supported,
                revalidation_pending,
            )
        });
        if let Some(plan) = plan {
            let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                crate::services::factory_limits::apply_gpu_baseline_persistence(cfg, &plan);
                if let Some(limits) = &self.cached_factory_limits {
                    limits.fill_gpu_defaults(cfg);
                }
            });
        }
        if observed_baseline.is_some()
            && preysense_gpu::power_gate::GpuPowerBaseline::verified_saved_watts(observed_baseline)
                .is_some()
            && erm4_supported == Some(true)
        {
            self.gpu_baseline_revalidation_pending = false;
        }
    }

    fn effective_gpu_baseline_for_erm4(
        &self,
        cfg: &preysense_config::schema::PreySenseConfigV5,
    ) -> Option<i32> {
        let HardwareBackendSlot::Production { runtime, .. } = &self.backend else {
            return None;
        };
        let live = runtime.cached_gpu_default_power_limit_watts();
        if self.gpu_baseline_revalidation_pending {
            return live;
        }
        live.or_else(|| {
            crate::services::factory_limits::saved_gpu_baseline_watts(
                cfg,
                runtime.coordinator().backend().config(),
            )
        })
    }

    fn tuning_gpu_target(&self, mode: PowerMode, saved: Option<u32>) -> Option<u32> {
        saved.or_else(|| {
            let limits = self.cached_factory_limits.as_ref()?;
            if self.gpu_baseline_revalidation_pending
                || !crate::services::factory_limits::is_erm4_source(
                    limits.factory_mode_limit_source.as_deref(),
                )
            {
                return None;
            }
            limits
                .factory_mode_limits
                .iter()
                .find(|row| row.mode.eq_ignore_ascii_case(mode_config_key(mode)))?
                .gpu_watts
                .and_then(|w| u32::try_from(w).ok())
                .filter(|&w| w > 0)
        })
    }

    fn resolve_factory_limits(
        &mut self,
        cfg: &preysense_config::schema::PreySenseConfigV5,
        allow_driver_start: bool,
    ) -> Option<crate::services::factory_limits::FactoryLimits> {
        use crate::services::factory_limits::{from_config, read_erm4_effective};
        if allow_driver_start {
            self.update_factory_cache_key(crate::services::dtt_apat::current_cache_key());
        }
        // Tuning renders cached or saved defaults while the owner resolves live policy.
        if self.cached_factory_limits.is_none()
            && let HardwareBackendSlot::Production { runtime, .. } = &self.backend
        {
            self.cached_factory_limits = from_config(cfg, runtime.coordinator().backend().config());
        }
        if !allow_driver_start {
            return self.cached_factory_limits.clone();
        }
        let now = Instant::now();
        let baseline = self.effective_gpu_baseline_for_erm4(cfg);
        if (self.can_probe_factory_limits(now)
            || (baseline.is_some() && self.factory_needs_gpu_baseline()))
            && let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend
            && let Some((driver, acpi)) = runtime.ensure_driver_and_acpi()
        {
            let board = runtime
                .coordinator()
                .backend()
                .config()
                .board_product
                .as_deref();
            let limits = read_erm4_effective(driver.as_ref(), acpi.as_ref(), baseline, board);
            self.record_factory_limits_probe_result(&limits, now);
        }
        self.cached_factory_limits.clone()
    }

    fn update_factory_cache_key(&mut self, key: crate::services::dtt_apat::DttApatCacheKey) {
        if self.cached_dtt_apat_key != Some(key) {
            self.cached_dtt_apat_key = Some(key);
            self.cached_factory_limits = None;
            self.factory_limits_probed = false;
            self.factory_limits_retry_after = None;
        }
    }

    fn resolve_factory_pl_by_mode(
        &mut self,
        cfg: &preysense_config::schema::PreySenseConfigV5,
        allow_driver_start: bool,
    ) -> [(Option<i32>, Option<i32>); 5] {
        let mut out = [(None, None); 5];
        if let Some(limits) = self.resolve_factory_limits(cfg, allow_driver_start) {
            for mode in limits.factory_mode_limits {
                if let Some(idx) = PowerMode::ALL
                    .iter()
                    .position(|&m| mode_config_key(m).eq_ignore_ascii_case(&mode.mode))
                {
                    out[idx] = (mode.pl1_watts, mode.pl2_watts);
                }
            }
        }
        if self.calibration_provenance_matches(cfg) {
            for (idx, &mode) in PowerMode::ALL.iter().enumerate() {
                if let Some(row) = cfg.calibration.factory_defaults.get(mode_config_key(mode)) {
                    if out[idx].0.is_none() {
                        out[idx].0 = row.cpu_pl1_watts.map(|w| w as i32);
                    }
                    if out[idx].1.is_none() {
                        out[idx].1 = row.cpu_pl2_watts.map(|w| w as i32);
                    }
                }
            }
        }
        out
    }

    fn resolve_factory_tau_by_mode(
        &mut self,
        cfg: &preysense_config::schema::PreySenseConfigV5,
        allow_driver_start: bool,
    ) -> [Option<u32>; 5] {
        let mut out = [None; 5];
        if let Some(limits) = self.resolve_factory_limits(cfg, allow_driver_start) {
            for (name, tau) in limits.factory_mode_tau_seconds {
                if let Some(secs) = tau.and_then(|t| u32::try_from(t).ok())
                    && let Some(idx) = PowerMode::ALL
                        .iter()
                        .position(|&m| mode_config_key(m).eq_ignore_ascii_case(&name))
                {
                    out[idx] = Some(secs);
                }
            }
        }
        if self.calibration_provenance_matches(cfg) {
            for (idx, &mode) in PowerMode::ALL.iter().enumerate() {
                if out[idx].is_none() {
                    out[idx] = cfg
                        .calibration
                        .factory_defaults
                        .get(mode_config_key(mode))
                        .and_then(|r| r.tau_seconds);
                }
            }
        }
        out
    }

    fn build_diagnostics_report(&mut self) -> HardwareDiagnosticsReport {
        let cfg = self.store.shared_snapshot();
        let factory_limits = self.resolve_factory_limits(&cfg, true);
        let mode_brightness = cfg.lighting.mode_brightness as i32;
        let backlight_timeout = cfg.lighting.keyboard.backlight_timeout_seconds as i32;
        let mode_key = mode_config_key(self.state.active_mode);
        let active_profile = cfg.profiles.mode(mode_key);
        let timeout_owner = self
            .lighting_host
            .as_ref()
            .map(|h| h.backlight_timeout_owner(backlight_timeout.max(0) as u16))
            .unwrap_or(if backlight_timeout <= 0 {
                "Always On"
            } else {
                "Firmware"
            })
            .to_owned();
        let cached_backlight = self
            .lighting_host
            .as_ref()
            .and_then(LightingHost::cached_backlight_status);
        let ec_timeout_seconds = cached_backlight.map(|s| i32::from(s.timeout_seconds));
        let ec_reported_brightness = cached_backlight.map(|s| i32::from(s.brightness));
        let ec_backlight_enabled = cached_backlight.map(|s| s.enabled);
        let discovered_lighting = self
            .lighting_host
            .as_ref()
            .and_then(LightingHost::discovered_devices);
        let lighting_device_summaries: Vec<String> = discovered_lighting
            .as_ref()
            .map(|devs| {
                devs.iter()
                    .map(|d| {
                        let details = d.details.trim();
                        if details.is_empty() {
                            format!("{} ({})", d.name, d.kind)
                        } else {
                            format!("{} ({}) - {}", d.name, d.kind, details)
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let lighting_transports_summary = discovered_lighting.as_ref().and_then(|devs| {
            let mut transports: Vec<&str> = Vec::new();
            for d in devs {
                if let Some(prefix) = d.id.split(':').next().filter(|s| !s.is_empty())
                    && !transports.contains(&prefix)
                {
                    transports.push(prefix);
                }
            }
            (!transports.is_empty()).then(|| transports.join(", "))
        });
        let kbd_has_named_keys = discovered_lighting.as_ref().is_some_and(|devs| {
            devs.iter()
                .find(|d| d.kind.eq_ignore_ascii_case("Keyboard"))
                .is_some_and(|d| d.leds.iter().any(|l| !l.name.trim().is_empty()))
        });
        let uses_ec_backlight_brightness = discovered_lighting
            .as_ref()
            .filter(|devs| devs.iter().any(|d| d.kind.eq_ignore_ascii_case("Keyboard")))
            .map(|_| !kbd_has_named_keys);
        let brightness_source_label = uses_ec_backlight_brightness.map(|uses_ec| {
            if uses_ec {
                if cached_backlight.is_some() {
                    "EC HID Backlight".to_owned()
                } else {
                    "Configured Keyboard Brightness".to_owned()
                }
            } else {
                "Separate RGB Transport".to_owned()
            }
        });
        let active_mode_key = mode_config_key(self.state.active_mode);
        let factory_gpu_power_limit_watts = self
            .calibration_provenance_matches(&cfg)
            .then(|| {
                cfg.calibration
                    .factory_defaults
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(active_mode_key))
                    .and_then(|(_, r)| r.gpu_nominal_power_watts.or(r.gpu_power_cap_watts))
                    .and_then(|w| i32::try_from(w).ok())
            })
            .flatten();
        let cpu_boost_policy_ac_dc = if self.simulate_mode {
            None
        } else {
            use preysense_core::cpu::windows_policy::{
                BOOST_MODE_GUID, PowerSchemeStore, PowrProfSchemeStore,
            };
            let store = PowrProfSchemeStore::new();
            store
                .active_scheme()
                .and_then(|scheme| store.read_ac_dc(scheme, BOOST_MODE_GUID))
                .map(|(ac, dc)| (Some(ac), Some(dc)))
        };
        let is_rgb_available = discovered_lighting.as_ref().map(|devs| !devs.is_empty());
        let keyboard_lighting_capability_state = discovered_lighting.as_ref().map(|devs| {
            if devs.iter().any(|d| d.kind.eq_ignore_ascii_case("Keyboard")) {
                preysense_core::diagnostics::CapabilitySupportState::Supported
            } else {
                preysense_core::diagnostics::CapabilitySupportState::Unsupported
            }
        });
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
        let display_summary = self.display_summary.clone();
        let bat_d = self.last_battery_details.as_ref();
        let bat_ec = self.last_battery_ec.as_ref();
        let telemetry = self.state.latest_telemetry.as_ref();
        let configured_pl1_watts = active_profile
            .tuning
            .cpu_pl1_watts
            .as_option()
            .and_then(|&w| i32::try_from(w).ok());
        let configured_pl2_watts = active_profile
            .tuning
            .cpu_pl2_watts
            .as_option()
            .and_then(|&w| i32::try_from(w).ok());
        let configured_tau_seconds = active_profile
            .tuning
            .tau_seconds
            .as_option()
            .and_then(|&s| i32::try_from(s).ok());
        let configured_adapter_limit_watts = cfg
            .profiles
            .adapter_power_limit_watts
            .as_option()
            .and_then(|&w| i32::try_from(w).ok());
        let configured_gpu_power_limit_watts = active_profile
            .tuning
            .gpu_power_cap_watts
            .as_option()
            .and_then(|&w| i32::try_from(w).ok());
        let configured_cool_boost_enabled = cfg.profiles.cool_boost_enabled.as_option().copied();
        let battery_charge_limit_percent = if cfg.battery.charge_limit_enabled {
            80
        } else {
            100
        };
        let active_mode_name = format!("{:?}", self.state.active_mode);
        let commit_revision = option_env!("PREYSENSE_GIT_SHA")
            .unwrap_or("rewrite/rust")
            .to_owned();
        let generated_at_utc = format_utc_timestamp(now_ns() / 1_000_000_000);

        let (
            factory_mode_limits,
            factory_mode_tau_seconds,
            factory_mode_limit_source,
            mut dtt_apat_diagnostics,
        ) = factory_limits
            .map(|l| {
                (
                    l.factory_mode_limits,
                    l.factory_mode_tau_seconds,
                    l.factory_mode_limit_source,
                    l.apat_diagnostics,
                )
            })
            .unwrap_or_default();
        if dtt_apat_diagnostics.is_none()
            && let HardwareBackendSlot::Production { runtime, .. } = &self.backend
        {
            let board = runtime.coordinator().backend().config().board_product.clone();
            dtt_apat_diagnostics = Some(
                crate::services::dtt_apat::read_active_apat_diagnostics(board.as_deref()),
            );
        }

        let mut pending_gpu_baseline_persist: Option<(i32, bool)> = None;
        let report = match &mut self.backend {
            HardwareBackendSlot::Production { runtime, .. } => {
                let input = RuntimeDiagnosticsInput {
                    active_performance_mode: Some(active_mode_name),
                    windows_version: None,
                    cpu_model: Some(cpu_model),
                    gpu_models,
                    preysense_version: Some(preysense_defs::APP_VERSION.to_owned()),
                    commit_revision: Some(commit_revision),
                    generated_at_utc: Some(generated_at_utc),
                    configured_pl1_watts,
                    configured_pl2_watts,
                    configured_tau_seconds,
                    software_pl1_range: Some("5-250 W".to_owned()),
                    software_pl2_range: Some("5-250 W".to_owned()),
                    software_tau_range: Some("0-449 s".to_owned()),
                    factory_mode_limits,
                    factory_mode_tau_seconds,
                    factory_mode_limit_source,
                    dtt_apat_diagnostics,
                    configured_adapter_limit_watts,
                    factory_gpu_power_limit_watts,
                    configured_gpu_power_limit_watts,
                    configured_fan_backend: Some(format!("{:?}", cfg.profiles.custom_method)),
                    configured_cool_boost_enabled,
                    is_rgb_available,
                    keyboard_lighting_capability_state,
                    lighting_device_summaries,
                    lighting_transports_summary,
                    configured_rgb_brightness: Some(mode_brightness),
                    brightness_source_label,
                    uses_ec_backlight_brightness,
                    backlight_timeout_seconds: Some(backlight_timeout),
                    backlight_timeout_owner: Some(timeout_owner),
                    ec_reported_brightness,
                    ec_backlight_enabled,
                    ec_timeout_seconds,
                    configured_battery_limit_percent: Some(battery_charge_limit_percent),
                    battery_design_mwh: bat_d
                        .and_then(|d| d.design_mwh.and_then(|v| i32::try_from(v).ok())),
                    battery_full_charge_mwh: bat_d
                        .and_then(|d| d.full_charge_mwh.and_then(|v| i32::try_from(v).ok())),
                    battery_cycle_count: bat_d
                        .and_then(|d| d.cycle_count.and_then(|v| i32::try_from(v).ok())),
                    battery_power_watts: bat_d.and_then(|d| d.signed_power_watts),
                    built_in_panel_id: display_summary
                        .as_ref()
                        .and_then(|d| d.verified_internal_target())
                        .and_then(|t| t.binding.as_ref())
                        .map(|b| b.monitor_path.clone()),
                    built_in_panel_current_refresh_hz: display_summary
                        .as_ref()
                        .and_then(|d| d.current_refresh_hz),
                    built_in_panel_supported_rates_hz: display_summary
                        .as_ref()
                        .map(|d| d.refresh_rates_hz.clone())
                        .unwrap_or_default(),
                    recent_errors: Vec::new(),
                    cpu_boost_policy_ac_dc,
                    allow_lazy_probe: true,
                    is_mock_hardware: false,
                };
                let mut report = runtime.collect_diagnostics_report(&input);
                let observed_baseline = report
                    .gpu_display
                    .vbios_default_power_limit_watts
                    .or_else(|| runtime.cached_gpu_default_power_limit_watts());
                let is_erm4 = crate::services::factory_limits::is_erm4_source(
                    report.cpu_power.factory_mode_limit_source.as_deref(),
                );
                if is_erm4
                    && report
                        .cpu_power
                        .factory_mode_limits
                        .iter()
                        .all(|m| m.gpu_watts.is_none())
                    && let Some(baseline) = observed_baseline
                {
                    let board = runtime.coordinator().backend().config().board_product.clone();
                    if let Some((driver, acpi)) = runtime.ensure_driver_and_acpi()
                        && let Some(enriched) =
                            crate::services::factory_limits::read_erm4_effective(
                                driver.as_ref(),
                                acpi.as_ref(),
                                Some(baseline),
                                board.as_deref(),
                            )
                    {
                        report.cpu_power.factory_mode_limits = enriched.factory_mode_limits.clone();
                        report.cpu_power.factory_mode_tau_seconds =
                            enriched.factory_mode_tau_seconds.clone();
                        report.cpu_power.factory_mode_limit_source =
                            enriched.factory_mode_limit_source.clone();
                        report.cpu_power.dtt_apat_diagnostics =
                            enriched.apat_diagnostics.clone();
                        self.cached_factory_limits = Some(enriched);
                    }
                }
                if let Some(baseline) = observed_baseline
                    && let Some(erm4_supported) = report
                        .cpu_power
                        .factory_mode_limit_source
                        .as_deref()
                        .map(|s| crate::services::factory_limits::is_erm4_source(Some(s)))
                {
                    pending_gpu_baseline_persist = Some((baseline, erm4_supported));
                }
                if report.fans_thermal.current_cpu_rpm.is_none() {
                    report.fans_thermal.current_cpu_rpm =
                        telemetry.and_then(|t| t.fans.cpu_rpm.value.map(|v| v as i32));
                }
                if report.fans_thermal.current_gpu_rpm.is_none() {
                    report.fans_thermal.current_gpu_rpm =
                        telemetry.and_then(|t| t.fans.gpu_rpm.value.map(|v| v as i32));
                }
                if report.battery_ac.battery_temperature_c.is_none() {
                    report.battery_ac.battery_temperature_c = bat_ec
                        .and_then(|e| e.temperature_c)
                        .or_else(|| bat_d.and_then(|d| d.temperature_c));
                }
                if report.battery_ac.battery_voltage_mv.is_none() {
                    report.battery_ac.battery_voltage_mv = bat_d
                        .and_then(|d| d.voltage_mv.and_then(|v| i32::try_from(v).ok()))
                        .or_else(|| {
                            bat_ec.and_then(|e| e.voltage_mv.and_then(|v| i32::try_from(v).ok()))
                        });
                }
                if report.battery_ac.battery_current_ma.is_none() {
                    report.battery_ac.battery_current_ma = bat_ec
                        .and_then(|e| e.current_ma)
                        .or_else(|| bat_d.and_then(|d| d.current_ma));
                }
                if report.battery_ac.cell_voltages_mv.is_empty()
                    && let Some(ec) = bat_ec
                {
                    report.battery_ac.cell_voltages_mv =
                        ec.cell_voltages_mv.iter().copied().map(i32::from).collect();
                }
                report
            }
            HardwareBackendSlot::Simulator(sim) => {
                let model = format!("Simulator ({})", sim.model);
                let bios = "SIM-1.0".to_owned();
                let board = "SimulatorBoard".to_owned();
                let ec = sim.ec_version.to_owned();
                let driver_status = if sim.driver_loaded {
                    "Simulated (hardware-free)".to_owned()
                } else {
                    "Missing (simulated)".to_owned()
                };
                let capabilities = vec![DiagnosticCapabilityItem {
                    key: "simulator".to_owned(),
                    status: DiagnosticCapabilityStatus::Supported,
                    details: Some(sim.model.to_owned()),
                }];
                let lighting_ec = LightingEcDiagnosticsSection {
                    configured_rgb_brightness: Some(mode_brightness),
                    ec_reported_brightness,
                    ec_backlight_enabled,
                    backlight_timeout_seconds: Some(backlight_timeout),
                    ec_timeout_seconds,
                    backlight_timeout_owner: Some(timeout_owner),
                    lighting_devices: lighting_device_summaries,
                    ..Default::default()
                };
                let cpu_power = CpuPowerDiagnosticsSection {
                    configured_pl1_watts,
                    configured_pl2_watts,
                    configured_tau_seconds,
                    software_pl1_range: Some("5-250 W".to_owned()),
                    software_pl2_range: Some("5-250 W".to_owned()),
                    software_tau_range: Some("0-449 s".to_owned()),
                    available_interfaces: "Simulator".to_owned(),
                    ..CpuPowerDiagnosticsSection::default()
                };
                let gpu_display = GpuDisplayDiagnosticsSection {
                    current_gpu_mode: self.state.active_mux_mode.map(|m| format!("{m:?}")),
                    configured_gpu_power_limit_watts,
                    dds_capability: "Simulated".to_owned(),
                    bios_mux_capability: match self.state.active_mux_mode {
                        Some(_) => "Simulated".to_owned(),
                        None => "Unknown".to_owned(),
                    },
                    display_panel: display_summary
                        .as_ref()
                        .and_then(|d| d.adapter_name.clone()),
                    current_refresh_rate: display_summary
                        .as_ref()
                        .and_then(|d| d.current_refresh_hz.map(|hz| format!("{hz} Hz"))),
                    supported_refresh_rates: display_summary.as_ref().and_then(|d| {
                        (!d.refresh_rates_hz.is_empty()).then(|| {
                            d.refresh_rates_hz
                                .iter()
                                .map(|hz| hz.to_string())
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                    }),
                    ..GpuDisplayDiagnosticsSection::default()
                };
                let fans_thermal = FansThermalDiagnosticsSection {
                    configured_fan_backend: Some(format!("{:?}", cfg.profiles.custom_method)),
                    current_cpu_rpm: telemetry.and_then(|t| t.fans.cpu_rpm.value.map(|v| v as i32)),
                    current_gpu_rpm: telemetry.and_then(|t| t.fans.gpu_rpm.value.map(|v| v as i32)),
                    cool_boost_status: configured_cool_boost_enabled
                        .map(|on| if on { "On" } else { "Off" }.to_owned()),
                    telemetry_backend: Some("HardwareSimulator".to_owned()),
                    ..FansThermalDiagnosticsSection::default()
                };
                let battery_ac = BatteryAcDiagnosticsSection {
                    configured_adapter_limit_watts,
                    battery_charge_limit_percent: Some(battery_charge_limit_percent),
                    design_capacity_mwh: bat_d
                        .and_then(|d| d.design_mwh.and_then(|v| i32::try_from(v).ok())),
                    full_charge_capacity_mwh: bat_d
                        .and_then(|d| d.full_charge_mwh.and_then(|v| i32::try_from(v).ok())),
                    battery_health_percent: bat_d.and_then(|d| {
                        match (d.design_mwh, d.full_charge_mwh) {
                            (Some(des), Some(full)) if des > 0 && full > 0 => {
                                Some((full as f64) * 100.0 / (des as f64))
                            }
                            _ => None,
                        }
                    }),
                    battery_power_watts: bat_d.and_then(|d| d.signed_power_watts),
                    battery_temperature_c: bat_ec
                        .and_then(|e| e.temperature_c)
                        .or_else(|| bat_d.and_then(|d| d.temperature_c)),
                    battery_voltage_mv: bat_d
                        .and_then(|d| d.voltage_mv.and_then(|v| i32::try_from(v).ok()))
                        .or_else(|| {
                            bat_ec.and_then(|e| e.voltage_mv.and_then(|v| i32::try_from(v).ok()))
                        }),
                    battery_current_ma: bat_ec
                        .and_then(|e| e.current_ma)
                        .or_else(|| bat_d.and_then(|d| d.current_ma)),
                    cell_voltages_mv: bat_ec
                        .map(|e| e.cell_voltages_mv.iter().copied().map(i32::from).collect())
                        .unwrap_or_default(),
                    cycle_count: bat_d
                        .and_then(|d| d.cycle_count.and_then(|v| i32::try_from(v).ok())),
                    ..BatteryAcDiagnosticsSection::default()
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
                    active_performance_mode: active_mode_name,
                    power_source: match self.state.power_source {
                        PowerSourceKind::Ac => "AC".to_owned(),
                        PowerSourceKind::Battery => "Battery".to_owned(),
                        PowerSourceKind::Unknown => "Unknown".to_owned(),
                    },
                    capabilities,
                    runtime_warnings: Vec::new(),
                    failures: Vec::new(),
                    cpu_power,
                    gpu_display,
                    fans_thermal,
                    battery_ac,
                    lighting_ec,
                    commit_revision,
                    supported_performance_modes: PowerMode::ALL
                        .iter()
                        .map(|m| format!("{m:?}"))
                        .collect(),
                    generated_at_utc,
                    telemetry_backend: Some("HardwareSimulator".to_owned()),
                    ec_compatibility_profile: None,
                }
            }
        };
        if let Some((baseline, erm4_supported)) = pending_gpu_baseline_persist {
            self.persist_gpu_baseline_if_needed(Some(baseline), Some(erm4_supported));
        }
        report
    }

    fn sanitized_diagnostics_markdown(&mut self) -> String {
        if self.last_diagnostics_report.is_none() {
            self.last_diagnostics_report = Some(self.build_diagnostics_report());
        }
        let report = self.last_diagnostics_report.as_ref().expect("report built");
        let raw = format_diagnostics_markdown(report);
        sanitize_local_text(&raw)
    }

    fn active_adapter_factory_default_watts(&self) -> Option<u32> {
        match &self.backend {
            HardwareBackendSlot::Production { runtime, .. } => {
                let product = if runtime.is_locally_owned() {
                    runtime.coordinator().backend().config().product_name.clone()
                } else {
                    cached_identity().product_name.trim().to_owned()
                };
                preysense_core::diagnostics::actp_profiles::try_get_profile(&product)
                    .map(|p| p.factory_default_watts.max(0) as u32)
            }
            HardwareBackendSlot::Simulator(_) => Some(230),
        }
    }

    fn handle_adapter_power_limit_preset(&mut self, preset_idx: usize) {
        let Some(watts) = self.active_adapter_preset_watts().get(preset_idx).copied() else {
            return;
        };
        if !self.store.read(|cfg| session_restore::adapter_authorized(cfg, watts)) {
            self.log.logger().warn(&format!(
                "Refusing unconfirmed {watts} W adapter power limit preset; explicit rated-adapter confirmation required."
            ));
            self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
            if self.windows.is_visible(WindowSurfaceId::Battery)
                || self.windows.is_visible(WindowSurfaceId::TuningSettings)
                || self.windows.is_visible(WindowSurfaceId::ModeSettings)
            {
                if self.windows.is_visible(WindowSurfaceId::Battery) {
                    self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                }
                let title = preysense_i18n::get(
                    self.locale,
                    preysense_i18n::StringKey::AC_Adapter_Power_Limit,
                )
                .to_owned();
                let watts_label = format!("{watts}");
                let msg = preysense_i18n::format_key(
                    self.locale,
                    preysense_i18n::StringKey::AdapterPreset_ConfirmRatedAdapter,
                    &[&watts_label],
                );
                let confirm =
                    preysense_i18n::get(self.locale, preysense_i18n::StringKey::OK).to_owned();
                let cancel =
                    preysense_i18n::get(self.locale, preysense_i18n::StringKey::Cancel).to_owned();
                let spec = CustomModalSpec {
                    kind: ModalKind::Confirm,
                    subtitle: title,
                    message: msg,
                    confirm_label: Some(confirm),
                    cancel_label: Some(cancel),
                    show_cancel: true,
                    is_destructive: false,
                    ..CustomModalSpec::default()
                };
                self.show_custom_modal(
                    ActiveModalKind::AdapterPowerLimitConfirm { watts },
                    spec,
                );
            }
            return;
        }
        self.submit_adapter_power_limit_preset(watts, false);
    }

    fn submit_adapter_power_limit_preset(&mut self, watts: u32, confirm_on_success: bool) {
        let factory_default = self.active_adapter_factory_default_watts();
        let cfg_confirmed = self
            .store
            .read(|cfg| cfg.profiles.adapter_power_limit_confirmed_watts == Some(watts));
        let rated_ok =
            confirm_on_success || cfg_confirmed || factory_default.is_some_and(|d| watts <= d);
        self.adapter_power_limit_gen = self.adapter_power_limit_gen.wrapping_add(1);
        let revision = self.adapter_power_limit_gen;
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
            let id = RequestId(self.next_request_id);
            self.next_request_id = self.next_request_id.wrapping_add(1);
            self.battery_write_rx.push(runtime.transaction(move |rt| {
                let prev_confirmed = rt.set_rated_adapter_confirmed(rated_ok);
                let resp = rt.handle_command(CommandEnvelope {
                    request_id: id,
                    expected_generation: Some(rt.coordinator().state().generation),
                    supersede_key: Some("adapter_power_limit".into()),
                    command: HardwareCommand::SetAdapterPowerLimitWatts(Some(watts)),
                });
                rt.set_rated_adapter_confirmed(prev_confirmed);
                let res = if matches!(
                    resp.outcome,
                    CommandOutcome::Applied | CommandOutcome::NoOp
                ) {
                    Ok(ControlWriteOutcome::Done)
                } else {
                    Err(format!("{:?}", resp.outcome))
                };
                (
                    BatteryWriteKind::AdapterPowerLimit {
                        watts,
                        confirm_on_success,
                        revision,
                    },
                    res,
                )
            }));
        } else {
            let outcome = self.send_command(
                HardwareCommand::SetAdapterPowerLimitWatts(Some(watts)),
                Some("adapter_power_limit"),
            );
            if matches!(
                outcome,
                Some(CommandOutcome::Applied | CommandOutcome::NoOp)
            ) {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.adapter_power_limit_watts = SparseField::Value(watts);
                    if confirm_on_success {
                        cfg.profiles.adapter_power_limit_confirmed_watts = Some(watts);
                    }
                });
            } else {
                self.log.logger().warn(&format!(
                    "Adapter power limit preset {watts} W did not apply (outcome={outcome:?}); keeping previous config."
                ));
            }
            self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
            self.sync_open_window_snapshots(WindowSurfaceId::Battery);
            if self.windows.is_visible(WindowSurfaceId::TuningSettings) {
                self.sync_open_window_snapshots(WindowSurfaceId::TuningSettings);
            }
        }
    }

    fn active_adapter_preset_watts(&self) -> Vec<u32> {
        match &self.backend {
            HardwareBackendSlot::Production { runtime, .. } => {
                let product = if runtime.is_locally_owned() {
                    runtime.coordinator().backend().config().product_name.clone()
                } else {
                    cached_identity().product_name.trim().to_owned()
                };
                preysense_core::diagnostics::actp_profiles::try_get_profile(&product)
                    .map(|p| p.presets.iter().map(|pr| pr.watts.max(0) as u32).collect())
                    .unwrap_or_default()
            }
            HardwareBackendSlot::Simulator(_) => SIMULATOR_ADAPTER_PRESET_WATTS.to_vec(),
        }
    }

    fn effective_gpu_cap_range(&self) -> Option<(i32, i32)> {
        match &self.backend {
            HardwareBackendSlot::Production { .. } => self.tuning_probe.gpu_range,
            HardwareBackendSlot::Simulator(_) => Some(SIMULATOR_GPU_CAP_RANGE_WATTS),
        }
    }

    fn resolve_artwork_cache_dir(&self) -> PathBuf {
        if let Some(local) = std::env::var_os("LOCALAPPDATA")
            && !local.is_empty()
        {
            return PathBuf::from(local).join("PreySense").join("ArtworkCache");
        }
        self.store
            .path()
            .parent()
            .map(|p| p.join("ArtworkCache"))
            .unwrap_or_else(|| PathBuf::from("ArtworkCache"))
    }

    fn enqueue_artwork_fetch(&mut self, game_id: String, refresh: bool) {
        if self.simulate_mode || game_id.trim().is_empty() {
            return;
        }
        let cfg = self.store.shared_snapshot();
        let refresh_gen = if refresh {
            let entry = self.artwork_generations.entry(game_id.clone()).or_insert(0);
            *entry = entry.wrapping_add(1);
            *entry
        } else {
            *self.artwork_generations.get(&game_id).unwrap_or(&0)
        };
        if !cfg.games.artwork_cache_enabled || (!refresh && self.artwork_in_flight.contains(&game_id)) {
            return;
        }
        let Some(profile) = cfg.games.profiles.iter().find(|g| g.id == game_id) else {
            return;
        };
        let mut core_profile = config_profile_to_core(profile);
        // Use the live Display Name draft from Game Configuration when open so Refresh Artwork
        // immediately searches the edited title even before saving.
        if let Some(win) = self.windows.game_config.as_ref() {
            let live_name = win.with_view(|v| {
                (v.game_id == game_id).then(|| v.display_name_box.text().trim().to_owned())
            });
            if let Some(name) = live_name.filter(|s| !s.is_empty()) {
                core_profile.display_name = name;
            }
        }
        let steam_grid_db_api_key = cfg
            .games
            .steam_grid_db_api_key_runtime
            .as_ref()
            .map(|s| s.as_str().to_owned())
            .or_else(|| self.store.read_steam_grid_db_api_key().ok().flatten())
            .filter(|k| !k.trim().is_empty());
        let has_sgdb_key = steam_grid_db_api_key.is_some();
        let cache_dir = self.resolve_artwork_cache_dir();
        let tx = self.artwork_tx.clone();
        let wake_hwnd_raw = self.tray_hwnd_raw;
        let thread_game_id = game_id.clone();
        let logger = self.log.logger_arc();
        self.artwork_in_flight.insert(game_id.clone());
        let spawn = std::thread::Builder::new()
            .name("game-artwork".to_owned())
            .spawn(move || {
                let service = preysense_core::games::artwork::GameArtworkService::new(
                    cache_dir,
                    crate::services::artwork_http::WinHttpArtworkProvider::with_logger(
                        Arc::clone(&logger),
                    ),
                );
                let art_cfg = preysense_core::games::artwork::ArtworkConfig {
                    artwork_cache_enabled: true,
                    steam_grid_db_api_key,
                };
                let resolution = service.resolve_artwork(&core_profile, &art_cfg, refresh, None);
                if resolution.path.is_none() {
                    logger.warn(&format!(
                        "Game artwork fetch found no cover or icon (refresh={refresh}, sgdb_key_configured={has_sgdb_key}, source={:?}).",
                        resolution.source
                    ));
                }
                let _ = tx.send((thread_game_id, refresh_gen, resolution.path));
                crate::tray_host::post_tray_wake(wake_hwnd_raw);
            });
        if spawn.is_err() {
            self.artwork_in_flight.remove(&game_id);
        }
    }

    fn invalidate_artwork_path_in_views(&self, path: &str) {
        if let Some(win) = self.windows.games.as_ref() {
            win.with_view_mut(|v| v.invalidate_artwork_path(path));
        }
        if let Some(win) = self.windows.quick_gaming.as_ref() {
            win.with_view_mut(|v| v.invalidate_artwork_path(path));
        }
        if let Some(win) = self.windows.game_config.as_ref() {
            win.with_view_mut(|v| v.invalidate_artwork_path(path));
        }
    }

    fn clear_artwork_cache_in_views(&self) {
        if let Some(win) = self.windows.games.as_ref() {
            win.with_view_mut(|v| v.clear_decoded_artwork());
        }
        if let Some(win) = self.windows.quick_gaming.as_ref() {
            win.with_view_mut(|v| v.clear_decoded_artwork());
        }
        if let Some(win) = self.windows.game_config.as_ref() {
            win.with_view_mut(|v| v.clear_decoded_artwork());
        }
    }

    fn cancel_active_discovery(&mut self) {
        self.discovery_gen = self.discovery_gen.wrapping_add(1);
        if let Some(prev) = self.discovery_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        self.discovery_rx = None;
    }

    fn start_background_directory_scan(&mut self, directories: Vec<String>) {
        self.cancel_active_discovery();
        let scan_gen = self.discovery_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        self.discovery_cancel = Some(Arc::clone(&cancel));
        let roots: Vec<PathBuf> = directories
            .into_iter()
            .filter(|d| !d.trim().is_empty())
            .map(PathBuf::from)
            .collect();
        let existing: Vec<CoreGameProfile> = self
            .store
            .shared_snapshot()
            .games
            .profiles
            .iter()
            .map(config_profile_to_core)
            .collect();
        let (tx, rx) = mpsc::channel();
        self.discovery_rx = Some((scan_gen, rx));
        let wake_hwnd_raw = self.tray_hwnd_raw;
        let _ = std::thread::Builder::new()
            .name("preysense-game-scan".to_owned())
            .spawn(move || {
                let meta_reader = crate::services::game_metadata_win32::Win32ExecutableMetadataReader;
                let candidates = GameDirectoryScanner.scan_with_metadata(
                    &roots,
                    &existing,
                    4,
                    Some(cancel.as_ref()),
                    Some(&meta_reader),
                );
                // Match C# v3.4.8.5: do not register every discovered helper EXE as a runtime EXE.
                let discovered: Vec<CoreGameProfile> = candidates
                    .into_iter()
                    .map(|c| CoreGameProfile {
                        display_name: c.display_name,
                        executable_path: c.primary_executable_path,
                        install_directory: Some(c.install_directory),
                        working_directory: c.working_directory,
                        runtime_executables: Vec::new(),
                        store: Some(CoreGameStorePlatform::Standalone),
                        ..Default::default()
                    })
                    .collect();
                let _ = tx.send(DiscoveryBatch {
                    profiles: discovered,
                    failed_stores: Vec::new(),
                });
                crate::tray_host::post_tray_wake(wake_hwnd_raw);
            });
    }

    fn start_background_store_discovery(&mut self, store: Option<CoreGameStorePlatform>) {
        self.cancel_active_discovery();
        if self.simulate_mode {
            let existing: Vec<CoreGameProfile> = self
                .store
                .shared_snapshot()
                .games
                .profiles
                .iter()
                .map(config_profile_to_core)
                .collect();
            if let Some(win) = self.windows.game_discovery.as_ref() {
                win.with_view_mut(|v| v.set_results_with_failures(Vec::new(), &existing, Vec::new()));
                win.invalidate();
            }
            return;
        }
        let scan_gen = self.discovery_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        self.discovery_cancel = Some(Arc::clone(&cancel));
        let existing: Vec<CoreGameProfile> = self
            .store
            .shared_snapshot()
            .games
            .profiles
            .iter()
            .map(config_profile_to_core)
            .collect();
        let extra_gog_roots = self.store.shared_snapshot().games.scan_directories.clone();
        let (tx, rx) = mpsc::channel();
        self.discovery_rx = Some((scan_gen, rx));
        let wake_hwnd_raw = self.tray_hwnd_raw;
        let _ = std::thread::Builder::new()
            .name("preysense-game-import".to_owned())
            .spawn(move || {
                let discovery = crate::services::game_platform::build_production_store_discovery(
                    existing,
                    extra_gog_roots,
                );
                let result = discovery.discover(store, Some(cancel.as_ref()));
                let _ = tx.send(DiscoveryBatch {
                    profiles: result.profiles,
                    failed_stores: result.failed_stores,
                });
                crate::tray_host::post_tray_wake(wake_hwnd_raw);
            });
    }

    fn trigger_battery_details_refresh(&mut self, now: Instant) {
        if self.simulate_mode {
            if self.last_battery_details.is_none()
                && let HardwareBackendSlot::Simulator(sim) = &self.backend
                && sim.scenario != SimulatorScenario::UnsupportedLaptop
            {
                let on_battery = sim.power_source == PowerSourceKind::Battery;
                self.last_battery_details = Some(LiveBatteryDetails {
                    has_battery: true,
                    is_relative_capacity: false,
                    charge_percent: Some(if on_battery { 68 } else { 80 }),
                    power_source: Some(sim.power_source),
                    is_charging: Some(false),
                    is_discharging: Some(on_battery),
                    design_mwh: Some(76_000),
                    full_charge_mwh: Some(72_960),
                    remaining_mwh: Some(if on_battery { 49_613 } else { 58_368 }),
                    cycle_count: Some(24),
                    voltage_mv: Some(15_480),
                    current_ma: Some(if on_battery { -1_150 } else { 0 }),
                    signed_power_watts: Some(if on_battery { -17.8 } else { 0.0 }),
                    temperature_c: Some(31.4),
                    runtime_seconds: on_battery.then_some(9_900),
                    manufacturer: Some("SIM".to_owned()),
                    model: Some(sim.model.to_owned()),
                    chemistry: Some("Li-ion".to_owned()),
                });
                self.last_battery_ec = Some(CachedBatteryEc {
                    temperature_c: Some(31.4),
                    voltage_mv: Some(15_480),
                    current_ma: Some(if on_battery { -1_150 } else { 0 }),
                    cell_voltages_mv: vec![3_870, 3_871, 3_869, 3_870],
                });
            }
            return;
        }
        if self.battery_worker.is_none() {
            self.battery_worker = BatteryDetailsWorker::spawn(self.tray_hwnd_raw);
        }
        if let Some(worker) = self.battery_worker.as_ref() {
            worker.request_refresh();
        }
        self.next_battery_details_poll = Some(now + BATTERY_DETAILS_POLL_INTERVAL);
    }

    fn refresh_battery_ec_cache(&mut self) {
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
            self.battery_ec_rx = Some(runtime.query(|runtime| {
                runtime
                    .coordinator_mut()
                    .backend_mut()
                    .sample_battery_ec_lazy()
                    .map(|s| CachedBatteryEc {
                        temperature_c: s.battery_temperature_c,
                        voltage_mv: s.battery_voltage_mv.map(u32::from).filter(|&v| v > 0),
                        current_ma: s.battery_current_ma.map(i32::from),
                        cell_voltages_mv: s.battery_cell_voltages_mv,
                    })
            }));
        }
    }

    fn refresh_battery_calibration_cache(&mut self) {
        self.last_battery_cal_status = match &self.backend {
            HardwareBackendSlot::Production { runtime, .. } => Some(
                runtime
                    .battery_calibration_status()
                    .unwrap_or((0, RuntimeCapabilityState::Unavailable)),
            ),
            HardwareBackendSlot::Simulator(sim) => {
                if sim.scenario != SimulatorScenario::UnsupportedLaptop {
                    Some((0x02, RuntimeCapabilityState::Available))
                } else {
                    Some((0, RuntimeCapabilityState::Unavailable))
                }
            }
        };
    }

    fn current_firmware_fingerprint(&self) -> Option<String> {
        let HardwareBackendSlot::Production {
            runtime,
            identity_loaded,
            ..
        } = &self.backend
        else {
            return None;
        };
        if !*identity_loaded {
            return None;
        }
        let rt_cfg = runtime.coordinator().backend().config();
        let model = rt_cfg.product_name.trim();
        let bios = rt_cfg.bios_version.as_deref().unwrap_or("").trim();
        let ec = rt_cfg.ec_version.as_deref().unwrap_or("").trim();
        if model.is_empty() && bios.is_empty() && ec.is_empty() {
            return None;
        }
        Some(format!("{model}|{bios}|{ec}"))
    }

    fn tab_to_hint_name(tab: LightingDeviceTab) -> &'static str {
        match tab {
            LightingDeviceTab::Keyboard => "Keyboard",
            LightingDeviceTab::TurboKey => "TurboKey",
            LightingDeviceTab::CoverLogo => "CoverLogo",
            LightingDeviceTab::LightBar => "LightBar",
        }
    }

    fn hint_name_to_tab(name: &str) -> Option<LightingDeviceTab> {
        match name {
            "Keyboard" => Some(LightingDeviceTab::Keyboard),
            "TurboKey" => Some(LightingDeviceTab::TurboKey),
            "CoverLogo" => Some(LightingDeviceTab::CoverLogo),
            "LightBar" => Some(LightingDeviceTab::LightBar),
            _ => None,
        }
    }

    fn load_cached_lighting_doc(
        &mut self,
    ) -> (
        Vec<String>,
        Vec<u32>,
        Vec<crate::views_hw::keyboard::AnimationDocumentEntry>,
    ) {
        let store =
            preysense_config::lighting_doc::LightingDocumentStore::beside_config(self.store.path());
        let stamp = std::fs::metadata(store.path())
            .ok()
            .filter(|m| m.is_file())
            .map(|m| (m.len(), m.modified().ok()));
        if let Some(current_stamp) = stamp
            && let Some(cached) = self.cached_lighting_doc.as_ref()
            && cached.stamp == current_stamp
        {
            return (
                cached.favorites.clone(),
                cached.swatches.clone(),
                cached.animations.clone(),
            );
        }
        let doc = store.load().ok().flatten().unwrap_or_default();
        let swatches: Vec<u32> = doc
            .swatches
            .iter()
            .filter_map(|hex| u32::from_str_radix(hex.trim().trim_start_matches('#'), 16).ok())
            .collect();
        let mut saved_anims: Vec<crate::views_hw::keyboard::AnimationDocumentEntry> = doc
            .animations
            .iter()
            .filter_map(|a| {
                let frames: Vec<crate::lighting_editor_state::AnimationFrameState> = a
                    .frames
                    .iter()
                    .map(|f| {
                        let parsed = preysense_lighting::animation_frame_from_doc(f);
                        let cells = parsed.to_cells().iter().map(|c| [c.r, c.g, c.b]).collect();
                        crate::lighting_editor_state::AnimationFrameState {
                            hold_ms: (parsed.hold * 1000.0).round().clamp(0.0, 60_000.0) as u32,
                            fade_ms: (parsed.fade * 1000.0).round().clamp(0.0, 30_000.0) as u32,
                            cells,
                        }
                    })
                    .collect();
                (!frames.is_empty()).then(|| crate::views_hw::keyboard::AnimationDocumentEntry {
                    name: a.name.clone(),
                    frames,
                    music_sync_index: 0,
                    typing_overlay_index: 0,
                })
            })
            .collect();
        lighting_restore::restore_animation_entries(&doc, &mut saved_anims);
        let favorites = doc.favorites;
        self.cached_lighting_doc = stamp.map(|current_stamp| CachedLightingDoc {
            stamp: current_stamp,
            favorites: favorites.clone(),
            swatches: swatches.clone(),
            animations: saved_anims.clone(),
        });
        (favorites, swatches, saved_anims)
    }

    fn sync_lighting_devices_to_view(&mut self) {
        let Some(discovered) = self
            .lighting_host
            .as_ref()
            .and_then(LightingHost::discovered_devices)
        else {
            // Seed initial UI tabs from firmware-fingerprinted hints only (never write auth).
            let (hint_tabs, hint_zone_count) = match self.current_firmware_fingerprint() {
                Some(fp) => {
                    let cfg = self.store.shared_snapshot();
                    if cfg.discovery_hints.matches_fingerprint(&fp) {
                        let mut tabs = vec![LightingDeviceTab::Keyboard];
                        for name in &cfg.discovery_hints.lighting_device_tabs {
                            if let Some(tab) = Self::hint_name_to_tab(name)
                                && !tabs.contains(&tab)
                            {
                                tabs.push(tab);
                            }
                        }
                        (
                            Some(tabs),
                            cfg.discovery_hints.keyboard_zone_count.map(usize::from),
                        )
                    } else {
                        (None, None)
                    }
                }
                None => (None, None),
            };
            let (favorites, swatches, saved_anims) = self.load_cached_lighting_doc();
            if let Some(win) = self.windows.keyboard.as_ref() {
                let cfg = self.store.shared_snapshot();
                win.with_view_mut(|v| {
                    if let Some(zc) = hint_zone_count {
                        v.set_keyboard_zone_count(zc);
                    }
                    v.set_available_devices(
                        hint_tabs.unwrap_or_else(|| vec![LightingDeviceTab::Keyboard]),
                    );
                    v.sync_from_lighting_config(&cfg.lighting);
                    v.set_gallery_favorites(favorites);
                    if !swatches.is_empty() {
                        v.set_custom_swatches(swatches);
                    }
                    if !saved_anims.is_empty() {
                        v.set_animation_documents(saved_anims);
                    }
                });
                self.hydrate_saved_lighting_view();
                if let Some(win) = self.windows.keyboard.as_ref() {
                    win.sync_height_to_content();
                    win.invalidate();
                }
                return;
            }
            self.hydrate_saved_lighting_view();
            return;
        };

        let mut tabs = vec![LightingDeviceTab::Keyboard];
        let kb_dev = discovered
            .iter()
            .find(|d| d.kind.eq_ignore_ascii_case("Keyboard"));
        let kb_zone_count = match kb_dev.map(|d| d.leds.len()) {
            Some(3) => 3,
            Some(4) => 4,
            _ => 0,
        };
        let turbo_dev = discovered.iter().find(|d| d.is_mode_key());
        let logo_dev = discovered
            .iter()
            .find(|d| d.is_cover_logo() || d.is_base_logo());
        let bar_dev = discovered.iter().find(|d| d.is_light_bar());
        if turbo_dev.is_some() {
            tabs.push(LightingDeviceTab::TurboKey);
        }
        if logo_dev.is_some() {
            tabs.push(LightingDeviceTab::CoverLogo);
        }
        if bar_dev.is_some() {
            tabs.push(LightingDeviceTab::LightBar);
        }

        if !self.simulate_mode
            && let Some(fp) = self.current_firmware_fingerprint()
        {
            let tab_names: Vec<String> = tabs
                .iter()
                .map(|&t| Self::tab_to_hint_name(t).to_owned())
                .collect();
            let zone_hint = (kb_dev.is_some()).then_some(kb_zone_count as u8);
            let needs_update = {
                let cfg = self.store.shared_snapshot();
                cfg.discovery_hints.firmware_fingerprint != fp
                    || cfg.discovery_hints.lighting_device_tabs != tab_names
                    || (zone_hint.is_some() && cfg.discovery_hints.keyboard_zone_count != zone_hint)
            };
            if needs_update {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    if cfg.discovery_hints.firmware_fingerprint != fp {
                        cfg.discovery_hints.supported_power_modes.clear();
                        cfg.discovery_hints.keyboard_zone_count = None;
                    }
                    cfg.discovery_hints.firmware_fingerprint = fp;
                    cfg.discovery_hints.lighting_device_tabs = tab_names;
                    if let Some(z) = zone_hint {
                        cfg.discovery_hints.keyboard_zone_count = Some(z);
                    }
                });
            }
        }

        let cfg = self.store.shared_snapshot();
        let (favorites, swatches, saved_anims) = self.load_cached_lighting_doc();
        let hw_effects: Vec<(String, String, bool)> = kb_dev
            .map(|d| {
                d.modes
                    .iter()
                    .filter(|m| m.value != 0 && m.value != -2)
                    .map(|m| (format!("hw:{}", m.value), m.name.clone(), m.supports_color))
                    .collect()
            })
            .unwrap_or_default();
        let hw_speed_caps: Vec<(String, bool)> = kb_dev
            .map(|d| {
                d.modes
                    .iter()
                    .filter(|m| m.value != 0 && m.value != -2)
                    .map(|m| (format!("hw:{}", m.value), m.supports_speed))
                    .collect()
            })
            .unwrap_or_default();
        let hw_direction_flags: Vec<(String, u32)> = kb_dev
            .map(|d| {
                d.modes
                    .iter()
                    .filter(|m| m.value != 0 && m.value != -2)
                    .map(|m| (format!("hw:{}", m.value), m.direction_flags))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(win) = self.windows.keyboard.as_ref() {
            win.with_view_mut(|v| {
                v.set_available_devices(tabs);
                v.set_keyboard_zone_count(kb_zone_count);
                v.set_hardware_effects(hw_effects);
                v.set_hardware_effect_speed_caps(hw_speed_caps);
                v.set_hardware_effect_direction_flags(hw_direction_flags);
                for (tab, info) in [
                    (LightingDeviceTab::TurboKey, turbo_dev),
                    (LightingDeviceTab::CoverLogo, logo_dev),
                    (LightingDeviceTab::LightBar, bar_dev),
                ] {
                    if let Some(info) = info {
                        v.set_secondary_device(tab, info);
                    }
                }
                v.sync_from_lighting_config(&cfg.lighting);
                v.set_gallery_favorites(favorites);
                if !swatches.is_empty() {
                    v.set_custom_swatches(swatches);
                }
                if !saved_anims.is_empty() {
                    v.set_animation_documents(saved_anims);
                }
            });
            self.hydrate_saved_lighting_view();
            if let Some(win) = self.windows.keyboard.as_ref() {
                win.sync_height_to_content();
                win.invalidate();
            }
        }
    }

    /// Attaches the live tray `HWND` used for opt-in Raw Input built-in keyboard wake isolation.
    pub fn set_tray_hwnd(&mut self, hwnd_raw: isize) {
        self.tray_hwnd_raw = hwnd_raw;
        self.built_in_watcher_dirty = true;
        if let Some(hook) = self.game_hook.as_ref() {
            hook.set_wake_handle(hwnd_raw);
        }
        if let Some(host) = self.lighting_host.as_ref() {
            host.set_ui_wake_handle(hwnd_raw);
        }
    }

    pub fn take_built_in_watcher_dirty(&mut self) -> bool {
        std::mem::take(&mut self.built_in_watcher_dirty)
    }

    /// Reconciles `BuiltInKeyboardWatcher` registration:
    /// runs whenever `!simulate_mode && tray_hwnd_raw != 0` so built-in keyboard
    /// `WM_INPUT` events forward Predator chords when Dashboard is foreground
    /// (Windows may skip `WH_KEYBOARD_LL`). Backlight idle dimming wakes only
    /// when `backlight_timeout_seconds > 0`.
    pub fn sync_built_in_keyboard_watcher(
        &mut self,
        hook: Option<&crate::tray_host::KeyboardHookThread>,
    ) -> Option<crate::tray_host::RawInputMessageHandler> {
        let timeout_s = self
            .store
            .read(|cfg| cfg.lighting.keyboard.backlight_timeout_seconds);
        let idle_enabled = !self.simulate_mode && self.tray_hwnd_raw != 0 && timeout_s > 0;
        let should_run =
            !self.simulate_mode && self.tray_hwnd_raw != 0 && (idle_enabled || hook.is_some());
        if let Some(hook) = hook {
            hook.track_backlight_idle(idle_enabled);
        }
        if !idle_enabled {
            self.built_in_wake_pending.store(false, Ordering::Release);
            self.software_idle_dimmed = false;
            self.built_in_dimmed_flag.store(false, Ordering::Release);
            if let Some(host) = self.lighting_host.as_ref() {
                let _ = host.submit(LightingHostCommand::SetSoftwareIdleDimmed(false));
            }
        }
        if !should_run {
            self.built_in_keyboard_watcher.dispose();
            return None;
        }
        if self.built_in_keyboard_watcher.is_disposed() {
            self.built_in_keyboard_watcher = Arc::new(BuiltInKeyboardWatcher::new(Arc::clone(
                &self.keyboard_activity,
            )));
        }
        if !self.built_in_keyboard_watcher.is_registered() {
            let wake_pending = Arc::clone(&self.built_in_wake_pending);
            let dimmed_flag = Arc::clone(&self.built_in_dimmed_flag);
            let wake_hwnd = self.tray_hwnd_raw;
            let forward_hotkey = hook.map(crate::tray_host::KeyboardHookThread::built_in_transition_handler);
            self.built_in_keyboard_watcher
                .set_on_built_in_transition(move |ev| {
                    if let Some(forward) = &forward_hotkey {
                        forward(
                            ev.device_handle,
                            u32::from(ev.vkey),
                            u32::from(ev.make_code),
                            ev.extended,
                            ev.is_key_down,
                        );
                    }
                    // Only wake the UI loop when currently dimmed so normal typing stays silent.
                    if ev.is_key_down
                        && dimmed_flag.load(Ordering::Acquire)
                        && !wake_pending.swap(true, Ordering::AcqRel)
                    {
                        crate::tray_host::post_tray_wake(wake_hwnd);
                    }
                });
            if let Err(err) = self
                .built_in_keyboard_watcher
                .initialize(self.tray_hwnd_raw)
            {
                self.log.logger().warn(&format!(
                    "Built-in keyboard wake watcher unavailable: {err}"
                ));
                return None;
            }
        }
        let watcher = Arc::clone(&self.built_in_keyboard_watcher);
        Some(Arc::new(move |msg, lparam| {
            watcher.handle_window_message(msg, lparam)
        }))
    }

    /// Returns the next deadline to check software backlight idle dimming, or `None`
    /// whenever suspended, timeout is Off, already dimmed, or no continuous effect runs.
    pub fn software_idle_deadline(&self, now: Instant) -> Option<Instant> {
        if self.suspended
            || self.software_idle_dimmed
            || (!self.keyboard_activity.has_active_scan_hook()
                && self.keyboard_activity.uses_global_keyboard_fallback())
        {
            return None;
        }
        let timeout_s = self
            .store
            .read(|cfg| cfg.lighting.keyboard.backlight_timeout_seconds);
        if timeout_s == 0
            || !self
                .lighting_host
                .as_ref()
                .is_some_and(LightingHost::is_continuous_effect_active)
        {
            return None;
        }
        let threshold_ms = u64::from(timeout_s).saturating_mul(1000);
        let idle_ms = self.keyboard_activity.key_idle_duration_ms();
        let rem_ms = threshold_ms.saturating_sub(idle_ms).clamp(100, 60_000);
        Some(now + Duration::from_millis(rem_ms))
    }

    /// Applies software backlight idle dim/wake transitions driven by `BuiltInKeyboardWatcher`.
    pub fn poll_software_backlight_idle(&mut self) {
        if self.built_in_wake_pending.swap(false, Ordering::AcqRel) {
            if self.software_idle_dimmed {
                self.software_idle_dimmed = false;
                self.built_in_dimmed_flag.store(false, Ordering::Release);
                if let Some(host) = self.lighting_host.as_ref() {
                    let _ = host.submit(LightingHostCommand::SetSoftwareIdleDimmed(false));
                }
            }
            return;
        }
        let Some(host) = self.lighting_host.as_ref() else {
            return;
        };
        if !host.is_continuous_effect_active()
            || (!self.keyboard_activity.has_active_scan_hook()
                && self.keyboard_activity.uses_global_keyboard_fallback())
        {
            if self.software_idle_dimmed {
                self.software_idle_dimmed = false;
                self.built_in_dimmed_flag.store(false, Ordering::Release);
                let _ = host.submit(LightingHostCommand::SetSoftwareIdleDimmed(false));
            }
            return;
        }
        let timeout_s = self
            .store
            .read(|cfg| cfg.lighting.keyboard.backlight_timeout_seconds);
        if timeout_s == 0 || self.suspended || self.software_idle_dimmed {
            return;
        }
        if self
            .keyboard_activity
            .is_key_idle_timed_out(Duration::from_secs(u64::from(timeout_s)))
        {
            self.software_idle_dimmed = true;
            self.built_in_dimmed_flag.store(true, Ordering::Release);
            let _ = host.submit(LightingHostCommand::SetSoftwareIdleDimmed(true));
        }
    }

    /// Returns the next demand-driven lighting preview animation deadline, or `None`
    /// when hidden/idle/static so the message loop sleeps with 0% CPU.
    pub fn lighting_animation_deadline(&self, now: Instant) -> Option<Instant> {
        if self.suspended {
            return None;
        }
        let animating = self.windows.keyboard.as_ref().is_some_and(|w| {
            w.is_visible()
                && w.hwnd()
                    .is_none_or(preysense_ui::window::is_window_visible_and_not_minimized)
                && w.with_view(|v| {
                    v.needs_animation_tick()
                        || (v.shows_live_keyboard()
                            && self
                                .lighting_host
                                .as_ref()
                                .is_some_and(LightingHost::is_continuous_effect_active))
                })
        });
        if !animating {
            return None;
        }
        let interval = self
            .windows
            .keyboard
            .as_ref()
            .filter(|w| w.is_visible() && w.with_view(|v| v.editor.playing))
            .map_or(LIGHTING_ANIM_INTERVAL, |_| LIGHTING_EDITOR_PLAYBACK_INTERVAL);
        if self
            .windows
            .keyboard
            .as_ref()
            .is_some_and(|w| w.with_view(|v| v.needs_animation_tick() && v.has_uninitialized_animation()))
        {
            return Some(now);
        }
        Some(
            self.last_lighting_anim_tick
                .map_or(now, |last| last + interval),
        )
    }

    /// Refreshes the visible keyboard from delivered frames or advances the active preview.
    pub fn poll_lighting_animation_tick(&mut self, now: Instant) {
        if let Some(err) = self
            .lighting_host
            .as_ref()
            .and_then(LightingHost::take_error)
        {
            self.observe_lighting_host_error(&err);
            self.log_lighting_host_error(&err);
        }
        let Some(deadline) = self.lighting_animation_deadline(now) else {
            self.last_lighting_anim_tick = None;
            return;
        };
        if now < deadline {
            return;
        }
        let interval = self
            .windows
            .keyboard
            .as_ref()
            .filter(|w| w.is_visible() && w.with_view(|v| v.editor.playing))
            .map_or(LIGHTING_ANIM_INTERVAL, |_| LIGHTING_EDITOR_PLAYBACK_INTERVAL);
        self.last_lighting_anim_tick = Some(if now.duration_since(deadline) >= interval {
            now
        } else {
            deadline
        });
        let now_ms = now_ns() / 1_000_000;
        if let Some(win) = self.windows.keyboard.as_ref() {
            let changed = win.with_view_mut(|v| {
                if v.shows_live_keyboard()
                    && let Some(cells) = self
                        .lighting_host
                        .as_ref()
                        .and_then(LightingHost::live_keyboard_frame)
                {
                    v.display_keyboard_frame(&cells)
                } else {
                    v.tick_animation(now_ms)
                }
            });
            if changed {
                win.invalidate();
            }
        }
    }

    fn background_sampling(&self) -> bool {
        matches!(&self.backend, HardwareBackendSlot::Production { runtime, .. } if runtime.running())
    }

    // The hardware owner signals after sampling. Consume the newest snapshot
    // before processing the next command, so a late sample cannot undo it.
    fn receive_telemetry(&mut self, now: Instant) {
        let HardwareBackendSlot::Production { events, .. } = &self.backend else {
            return;
        };
        let now_ms = now_ns() / 1_000_000;
        let mut received = false;
        let was_awake = self
            .state
            .latest_telemetry
            .as_ref()
            .is_some_and(|t| t.gpu.supply == GpuSensorSupply::Available);
        while let Ok(event) = events.try_recv() {
            received |= matches!(event, HardwareEvent::TelemetryUpdated(_));
            self.state.apply_hardware_event(event, now_ms);
        }
        if received && !self.suspended {
            if !was_awake
                && self
                    .state
                    .latest_telemetry
                    .as_ref()
                    .is_some_and(|t| t.gpu.supply == GpuSensorSupply::Available)
            {
                if let Some(target) = &mut self.pending_gpu_cap {
                    target.retry_on_wake(now);
                }
                if self.tuning_probe.gpu_range.is_none()
                    && self.tuning_probe_rx.is_none()
                    && self.any_tuning_window_visible()
                {
                    self.request_tuning_probe();
                }
            }
            self.present_telemetry(now);
        }
    }

    fn persist_discovery_cache_if_changed(&self) {
        let HardwareBackendSlot::Production {
            runtime,
            identity_loaded,
            ..
        } = &self.backend
        else {
            return;
        };
        if !*identity_loaded {
            return;
        }
        let cfg_id = runtime.coordinator().backend().config();
        let product = cfg_id.product_name.trim();
        if product.is_empty() {
            return;
        }
        let (eram_base, mchbar_base, fan_variant_bit) = runtime.discovery_cache_snapshot();
        if eram_base.is_none() && mchbar_base.is_none() && fan_variant_bit.is_none() {
            return;
        }
        let board = cfg_id.board_product.as_deref();
        let bios = cfg_id.bios_version.as_deref();
        let ec = cfg_id.ec_version.as_deref();
        let needs_write = self.store.read(|cfg| {
            match cfg.calibration.discovery_cache.as_ref() {
                Some(dc) if dc.matches_identity(product, board, bios, ec) => {
                    let next_eram = eram_base.or(dc.eram_base);
                    let next_mchbar = mchbar_base.or(dc.mchbar_base);
                    let next_var = fan_variant_bit.or(dc.fan_variant_bit);
                    next_eram != dc.eram_base
                        || next_mchbar != dc.mchbar_base
                        || next_var != dc.fan_variant_bit
                }
                _ => true,
            }
        });
        if !needs_write {
            return;
        }
        let product = product.to_owned();
        let board = board.map(str::to_owned);
        let bios = bios.map(str::to_owned);
        let ec = ec.map(str::to_owned);
        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
            let prev = cfg.calibration.discovery_cache.as_ref().filter(|dc| {
                dc.matches_identity(&product, board.as_deref(), bios.as_deref(), ec.as_deref())
            });
            cfg.calibration.discovery_cache =
                Some(preysense_config::schema::EcDiscoveryCache {
                    product_name: Some(product.clone()),
                    board_product: board.clone(),
                    bios_version: bios.clone(),
                    ec_version: ec.clone(),
                    eram_base: eram_base.or_else(|| prev.and_then(|d| d.eram_base)),
                    mchbar_base: mchbar_base.or_else(|| prev.and_then(|d| d.mchbar_base)),
                    fan_variant_bit: fan_variant_bit
                        .or_else(|| prev.and_then(|d| d.fan_variant_bit)),
                });
        });
    }

    fn push_cached_telemetry_to_overlay(&self) {
        if !self.overlay.demand_state().is_active() {
            return;
        }
        if !self.overlay.telemetry_demand().is_empty()
            && let Some(t) = self.state.latest_telemetry.as_ref()
        {
            self.overlay.on_telemetry_snapshot(t);
        } else {
            let empty = preysense_contracts::TelemetrySnapshot::default();
            self.overlay.on_telemetry_snapshot(&empty);
        }
    }

    /// Returns the next demand-driven telemetry deadline, or `None` when tray-only idle
    /// or suspended so `MsgWaitForMultipleObjectsEx` sleeps with `INFINITE` (0% CPU).
    pub fn telemetry_poll_deadline(&self, now: Instant) -> Option<Instant> {
        if self.suspended
            || (self.background_sampling() && !self.last_telemetry_demand.is_empty())
            || (self.last_telemetry_demand.is_empty() && !self.overlay.demand_state().is_active())
        {
            return None;
        }
        Some(
            self.last_telemetry_poll
                .map_or(now, |last| last + TELEMETRY_POLL_INTERVAL),
        )
    }

    /// Polls telemetry and refreshes visible telemetry windows when demanded and due.
    pub fn poll_demanded_telemetry_tick(&mut self, now: Instant) {
        let Some(deadline) = self.telemetry_poll_deadline(now) else {
            return;
        };
        if now < deadline {
            return;
        }
        self.present_telemetry(now);
    }

    fn present_telemetry(&mut self, now: Instant) {
        self.last_telemetry_poll = Some(now);
        let demand = self.sync_telemetry_demand();
        let overlay_active = self.overlay.demand_state().is_active();
        if demand.is_empty() && !overlay_active {
            return;
        }
        if !demand.is_empty() {
            if demand.contains(TelemetryDemand::FAN_CONTROLLER)
                && matches!(
                    &self.backend,
                    HardwareBackendSlot::Production { runtime, .. }
                        if !runtime.is_software_fan_curve_active()
                )
            {
                self.sync_effective_software_fan_curve();
            }
            self.refresh_telemetry_for_demand(demand);
            self.persist_discovery_cache_if_changed();
        }
        if overlay_active {
            self.overlay.tick();
            if let Some(code) = self.overlay.take_last_etw_error() {
                self.log.logger().warn(&format!(
                    "ETW FPS monitor failed to start (Win32 error 0x{code:X}); verify elevated privileges."
                ));
            }
            if !self.overlay.telemetry_demand().is_empty()
                && let Some(t) = self.state.latest_telemetry.as_ref()
            {
                self.overlay.on_telemetry_snapshot(t);
            } else {
                let empty = preysense_contracts::TelemetrySnapshot::default();
                self.overlay.on_telemetry_snapshot(&empty);
            }
        }
        if self.windows.is_visible(WindowSurfaceId::Dashboard) {
            self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
        }
        let battery_active = self.windows.battery.as_ref().is_some_and(|w| {
            w.is_visible()
                && w.hwnd()
                    .is_none_or(preysense_ui::window::is_window_visible_and_not_minimized)
        });
        if battery_active {
            self.refresh_battery_ec_cache();
            if self
                .next_battery_details_poll
                .is_none_or(|next| now >= next)
            {
                self.trigger_battery_details_refresh(now);
            }
            self.sync_open_window_snapshots(WindowSurfaceId::Battery);
        }
    }

    /// Polls any non-blocking background update check, game discovery, battery details,
    /// or lighting device discovery results.
    pub fn poll_background_tasks(&mut self) {
        self.poll_gpu_job();
        self.poll_display_tasks();
        self.poll_display_change(Instant::now());
        let mut launch_results = Vec::new();
        while let Ok(item) = self.game_launch_rx.try_recv() {
            launch_results.push(item);
        }
        for (game_id, res) in launch_results {
            if res.success {
                self.game_launched(&game_id, res.process_id);
            } else if !res.was_cancelled {
                let reason = res
                    .error_message
                    .as_deref()
                    .map(sanitize_local_text)
                    .filter(|s| !s.trim().is_empty());
                match reason {
                    Some(msg) => self
                        .log
                        .logger()
                        .warn(&format!("Game launch failed: {msg}")),
                    None => self
                        .log
                        .logger()
                        .warn("Game launch failed without error details."),
                }
            }
        }
        if let Some((scan_gen, rx)) = self.discovery_rx.as_ref() {
            let scan_gen = *scan_gen;
            match rx.try_recv() {
                Ok(batch) => {
                    self.discovery_rx = None;
                    self.discovery_cancel = None;
                    if scan_gen == self.discovery_gen {
                        let existing: Vec<CoreGameProfile> = self
                            .store
                            .shared_snapshot()
                            .games
                            .profiles
                            .iter()
                            .map(config_profile_to_core)
                            .collect();
                        if let Some(win) = self.windows.game_discovery.as_ref() {
                            win.with_view_mut(|v| {
                                v.set_results_with_failures(
                                    batch.profiles,
                                    &existing,
                                    batch.failed_stores,
                                );
                            });
                            win.sync_height_to_content();
                            win.invalidate();
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.discovery_rx = None;
                    self.discovery_cancel = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let mut artwork_updates = Vec::new();
        while let Ok(item) = self.artwork_rx.try_recv() {
            artwork_updates.push(item);
        }
        if !artwork_updates.is_empty() {
            let mut updated_paths = Vec::new();
            let mut pending_saves: Vec<(String, String)> = Vec::new();
            for (game_id, fetch_gen, resolved_path) in artwork_updates {
                let current_gen = *self.artwork_generations.get(&game_id).unwrap_or(&0);
                if fetch_gen != current_gen {
                    continue;
                }
                self.artwork_in_flight.remove(&game_id);
                if let Some(path) = resolved_path {
                    updated_paths.push(path.clone());
                    pending_saves.push((game_id, path));
                }
            }
            if !pending_saves.is_empty() {
                if let Err(err) = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    for (game_id, path) in &pending_saves {
                        if let Some(g) = cfg.games.profiles.iter_mut().find(|g| g.id == *game_id) {
                            g.cached_artwork_path = Some(path.clone());
                        }
                    }
                }) {
                    self.log
                        .logger()
                        .warn(&format!("Failed to persist resolved game artwork path: {err}"));
                }
                for p in &updated_paths {
                    self.invalidate_artwork_path_in_views(p);
                }
                self.sync_open_window_snapshots(WindowSurfaceId::Games);
                self.sync_open_window_snapshots(WindowSurfaceId::GameConfig);
                self.sync_open_window_snapshots(WindowSurfaceId::QuickGaming);
                if let Some(win) = self.windows.games.as_ref() {
                    win.invalidate();
                }
                if let Some(win) = self.windows.game_config.as_ref() {
                    win.invalidate();
                }
                if let Some(win) = self.windows.quick_gaming.as_ref() {
                    win.invalidate();
                }
            }
        }
        let battery_active = self.windows.battery.as_ref().is_some_and(|w| {
            w.is_visible()
                && w.hwnd()
                    .is_none_or(preysense_ui::window::is_window_visible_and_not_minimized)
        });
        if battery_active {
            if let Some(latest) = self
                .battery_worker
                .as_ref()
                .and_then(BatteryDetailsWorker::drain_latest)
                && self.last_battery_details.as_ref() != Some(&latest)
            {
                let was_empty = self.last_battery_details.is_none();
                self.last_battery_details = Some(latest);
                self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                if self.windows.is_visible(WindowSurfaceId::Dashboard) {
                    self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                }
                if was_empty && let Some(win) = self.windows.battery.as_ref() {
                    win.sync_height_to_content_centered();
                }
            }
        } else if self.battery_worker.is_some() {
            self.battery_worker = None;
            self.next_battery_details_poll = None;
        }
        let now_toast = Instant::now();
        if let Some(host) = self.mode_toast_layered.as_mut() {
            host.tick(now_toast);
            if !host.is_visible() {
                self.mode_toast_layered = None;
            }
        }
        let toast_actions = self
            .windows
            .mode_toast
            .as_ref()
            .filter(|w| w.is_visible())
            .map(|w| w.with_view_mut(|v| v.poll_pending(now_toast)))
            .unwrap_or_default();
        for action in toast_actions {
            let _ = self.handle_view_action(action);
        }
        if let Some(host) = self.lighting_host.as_ref() {
            let rev = host.discovered_revision();
            if rev != self.last_lighting_devices_rev {
                self.last_lighting_devices_rev = rev;
                self.sync_lighting_devices_to_view();
                if self.windows.is_visible(WindowSurfaceId::Diagnostics) {
                    self.sync_open_window_snapshots(WindowSurfaceId::Diagnostics);
                }
            }
        }
        if !self.windows.is_visible(WindowSurfaceId::Keyboard)
            && let Some(win) = self.windows.keyboard.as_ref()
            && !win.is_exiting()
        {
            win.with_view_mut(|v| v.set_preview_active(false));
            self.last_lighting_anim_tick = None;
        }
    }

    fn persist_state(&self) {
        let baseline = self.game_session.captured_global_config();
        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
            sync_app_state_to_config(&self.state, cfg);
            if let Some(base) = baseline {
                cfg.session.active_power_mode = base.power_mode;
            }
        });
    }

    fn any_tuning_window_visible(&self) -> bool {
        self.windows.is_visible(WindowSurfaceId::ModeSettings)
            || self.windows.is_visible(WindowSurfaceId::GameConfig)
            || self.windows.is_visible(WindowSurfaceId::QuickGaming)
    }

    fn apply_tuning_probe(&mut self, gpu_probed: bool, probe: TuningProbe) {
        self.tuning_probe.thermal = probe.thermal;
        if let Some(tj) = probe.thermal.map(|t| t.tj_max_celsius)
            && let Some(fl) = self.cached_factory_limits.as_mut()
        {
            fl.hydrate_prochot_thresholds(tj);
        }
        if gpu_probed {
            self.tuning_probe.gpu_range = probe.gpu_range;
        }
    }

    fn request_tuning_probe(&mut self) {
        self.request_tuning_probe_with_wake(false);
    }

    fn request_tuning_probe_with_wake(&mut self, allow_wake: bool) {
        if allow_wake && self.tuning_probe_rx.is_some() {
            self.tuning_probe_wake_pending = true;
            return;
        }
        let gpu_allowed = !self.should_defer_background_nvidia_access()
            && !self.gpu_switch_in_progress()
            && self.state.active_gpu_tile != Some(GpuModeTile::IgpuOnly);
        let previous_key = self.cached_dtt_apat_key;
        let needs_factory_gpu_baseline = self.factory_needs_gpu_baseline();
        let revalidation_pending = self.gpu_baseline_revalidation_pending;
        let should_probe_factory = self.can_probe_factory_limits(Instant::now());
        let saved_gpu_baseline = if revalidation_pending {
            None
        } else {
            let cfg = self.store.shared_snapshot();
            match &self.backend {
                HardwareBackendSlot::Production { runtime, .. } => {
                    crate::services::factory_limits::saved_gpu_baseline_watts(
                        &cfg,
                        runtime.coordinator().backend().config(),
                    )
                }
                HardwareBackendSlot::Simulator(_) => None,
            }
        };
        let HardwareBackendSlot::Production {
            runtime,
            events,
            identity_loaded,
        } = &mut self.backend
        else {
            return;
        };
        HardwareBackendSlot::ensure_production_identity(
            &self.store,
            runtime,
            events,
            identity_loaded,
        );
        if allow_wake {
            self.tuning_probe_wake_pending = false;
        }
        self.tuning_probe_rx = Some(runtime.query(move |rt| {
            let thermal = rt.read_cpu_thermal_limit_status();
            let gpu_range = if gpu_allowed {
                rt.probe_gpu_power_cap_range_watts_with_wake(allow_wake)
            } else {
                None
            };
            let gpu_baseline = rt.cached_gpu_default_power_limit_watts();
            let effective_baseline = if revalidation_pending {
                gpu_baseline
            } else {
                gpu_baseline.or(saved_gpu_baseline)
            };
            let policy_key = Some(crate::services::dtt_apat::current_cache_key());
            let factory_limits = (should_probe_factory
                || policy_key != previous_key
                || ((needs_factory_gpu_baseline || revalidation_pending)
                    && effective_baseline.is_some()))
            .then(|| {
                let board = rt.coordinator().backend().config().board_product.clone();
                let (driver, acpi) = rt.ensure_driver_and_acpi()?;
                crate::services::factory_limits::read_erm4_effective(
                    driver.as_ref(),
                    acpi.as_ref(),
                    effective_baseline,
                    board.as_deref(),
                )
            });
            (
                gpu_allowed,
                TuningProbe {
                    policy_key,
                    thermal,
                    gpu_range,
                    gpu_baseline,
                },
                factory_limits,
            )
        }));
        if self.raw_power_source() == PowerSourceKind::Ac {
            self.request_power_inlet_probe();
        }
    }

    fn request_epo_probe(&mut self) {
        let HardwareBackendSlot::Production { runtime, .. } = &self.backend else {
            return;
        };
        let path = runtime
            .coordinator()
            .backend()
            .config()
            .epo_config_path
            .clone();
        let service = self.build_intel_epo_override_service();
        self.epo_query
            .request(self.tray_hwnd_raw, move || EpoProbe::read(service, path));
    }

    fn epo_ui(&self) -> EpoUiState {
        self.epo_probe
            .map(|p| {
                compute_epo_ui_state(
                    self.locale,
                    p.status,
                    p.installed,
                    p.running,
                    p.header_ok,
                    p.header_invalid,
                    self.last_intel_epo_error.as_deref(),
                )
            })
            .unwrap_or_default()
    }

    fn poll_os_queries(&mut self) {
        self.finish_mode_policy();
        self.finish_game_pl1_verify();
        if let Some((generation, result, pending)) = take_ready(&mut self.gpu_cap_rx) {
            self.finish_gpu_cap(generation, result, pending);
        }
        if let Some(limits) = take_ready(&mut self.frequency_limits_rx) {
            self.frequency_limits = Some(limits);
            self.sync_frequency_limits();
        }
        if let Some(summary) = take_ready(&mut self.power_inlet_probe_rx) {
            self.apply_power_inlet_summary(summary);
        }
        if let Some(Some(supported)) = take_ready(&mut self.cool_boost_probe_rx) {
            self.apply_cool_boost_support(supported);
        }
        if let Some(Some(state)) = take_ready(&mut self.lcd_overdrive_probe_rx) {
            self.apply_lcd_overdrive_restore(state);
        }
        if let Some((gpu_probed, probe, factory_limits_opt)) = take_ready(&mut self.tuning_probe_rx)
        {
            if let Some(key) = probe.policy_key {
                self.update_factory_cache_key(key);
            }
            let observed_gpu_baseline = probe.gpu_baseline;
            self.apply_tuning_probe(gpu_probed, probe);
            if let Some(factory_limits) = factory_limits_opt {
                self.record_factory_limits_probe_result(&factory_limits, Instant::now());
            }
            let erm4_supported = self
                .cached_factory_limits
                .as_ref()
                .and_then(|fl| fl.factory_mode_limit_source.as_deref())
                .map(|s| crate::services::factory_limits::is_erm4_source(Some(s)));
            self.persist_gpu_baseline_if_needed(observed_gpu_baseline, erm4_supported);
            if self.tuning_probe_wake_pending {
                self.request_tuning_probe_with_wake(true);
            }
            let mode_settings_visible = self.windows.is_visible(WindowSurfaceId::ModeSettings)
                && self.windows.mode_settings.is_some();
            let quick_gaming_visible = self.windows.is_visible(WindowSurfaceId::QuickGaming)
                && self.windows.quick_gaming.is_some();
            let shared_cfg =
                (mode_settings_visible || quick_gaming_visible).then(|| self.store.shared_snapshot());
            if mode_settings_visible && let Some(cfg) = shared_cfg.as_deref() {
                let gpu_range = self.effective_gpu_cap_range();
                let on_battery = self.live_mode_power_source() == PowerSourceKind::Battery;
                let active_mode = self.tuning_selected_mode.unwrap_or(self.state.active_mode);
                let tuning = &cfg.profiles.mode(mode_config_key(active_mode)).tuning;
                let gpu_cap = tuning.gpu_power_cap_watts.as_option().copied();
                let factory_tau = self.resolve_factory_tau_by_mode(cfg, false);
                let gpu_cap = self.tuning_gpu_target(active_mode, gpu_cap);
                let (factory_pl1, factory_pl2) = self
                    .cached_factory_limits
                    .as_ref()
                    .and_then(|fl| {
                        fl.factory_mode_limits
                            .iter()
                            .find(|m| m.mode.eq_ignore_ascii_case(mode_config_key(active_mode)))
                            .map(|m| (m.pl1_watts, m.pl2_watts))
                    })
                    .unwrap_or((None, None));
                if let Some(win) = self.windows.mode_settings.as_ref() {
                    win.with_view_mut(|v| {
                        v.tuning.on_battery = on_battery;
                        v.tuning.factory_pl1_readout_watts = factory_pl1;
                        v.tuning.factory_pl2_readout_watts = factory_pl2;
                        v.tuning.set_factory_tau(factory_tau);
                        if !v.tuning.unsaved_draft && !v.tuning.tau_slider.debounce.is_drag_active()
                        {
                            v.tuning
                                .set_tau_seconds(tuning.tau_seconds.as_option().copied());
                        }
                        let effective_gpu_cap = if v.tuning.unsaved_draft {
                            Some(v.tuning.gpu_power_cap.draft_value.round().max(1.0) as u32)
                        } else {
                            gpu_cap
                        };
                        v.tuning.set_gpu_power_cap_range(
                            gpu_range.map(|(lo, _)| lo.max(1) as u32),
                            gpu_range.map(|(_, hi)| hi.max(1) as u32),
                            effective_gpu_cap,
                        );
                    });
                    win.invalidate();
                }
            }
            self.sync_open_thermal_limit_snapshots();
            if quick_gaming_visible && let Some(cfg) = shared_cfg.as_deref() {
                let factory_tau = self.resolve_factory_tau_by_mode(cfg, false);
                let factory_pl = self.resolve_factory_pl_by_mode(cfg, false);
                let gpu_range = self
                    .tuning_probe
                    .gpu_range
                    .map(|(lo, hi)| (lo.max(1) as u32, hi.max(1) as u32));
                let prochot_mode = self
                    .game_session
                    .active_profile()
                    .and_then(|g| PowerMode::from_wmi_byte(g.power_mode))
                    .unwrap_or(self.state.active_mode);
                let prochot_ctx = self
                    .current_prochot_status_for_mode(cfg, prochot_mode)
                    .map(|(s, p)| (s, p.effective_celsius));
                if let Some(win) = self.windows.quick_gaming.as_ref() {
                    win.with_view_mut(|v| {
                        v.set_factory_pl(factory_pl);
                        v.set_tuning_context(factory_tau, gpu_range, prochot_ctx);
                    });
                    win.invalidate();
                }
            }
            if self.windows.is_visible(WindowSurfaceId::GameConfig)
                && let Some(win) = self.windows.game_config.as_ref()
            {
                let gpu_range = self.tuning_probe.gpu_range;
                win.with_view_mut(|v| {
                    v.set_gpu_power_cap_range(
                        gpu_range.map(|(lo, _)| lo.max(1) as u32),
                        gpu_range.map(|(_, hi)| hi.max(1) as u32),
                    );
                });
                win.invalidate();
            }
        }
        if let Some(Some(mode)) = take_ready(&mut self.dashboard_mode_rx)
            && !self.suspended
            && self.manual_mode_rx.is_none()
            && self.staged_mode.is_none()
            && self.session_restore_rx.is_none()
            && self.windows.is_visible(WindowSurfaceId::Dashboard)
        {
            self.state.active_mode = mode;
            self.state.dashboard_model.active_mode = mode;
            self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
        }
        if let Some(next) = take_ready(&mut self.battery_ec_rx)
            && self.windows.is_visible(WindowSurfaceId::Battery)
            && self.last_battery_ec != next
        {
            self.last_battery_ec = next;
            self.sync_open_window_snapshots(WindowSurfaceId::Battery);
        }
        self.drain_control_writes(true);
        self.poll_startup_boot_and_epo_queries(true);
    }

    /// Polls non-hardware OS queries and pure-config async control completions so
    /// switches like Run on Startup and Battery Charge Limit respond immediately
    /// even while the hardware worker thread is busy.
    fn poll_non_hardware_os_queries(&mut self) {
        self.drain_control_writes(false);
        self.poll_startup_boot_and_epo_queries(false);
    }

    fn drain_control_writes(&mut self, allow_hw_sync: bool) {
        let mut ready = std::mem::take(&mut self.deferred_control_writes);
        self.battery_write_rx.retain_mut(|rx| match rx.try_recv() {
            Ok(item) => {
                ready.push(item);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
        });
        for (kind, result) in ready {
            match (kind, result) {
                (BatteryWriteKind::ChargeLimit { enabled, revision }, Ok(ControlWriteOutcome::Done)) => {
                    if revision == self.charge_limit_gen {
                        self.pending_charge_limit = None;
                        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                            cfg.battery.charge_limit_enabled = enabled;
                        });
                        self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                        self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                        if self.windows.is_visible(WindowSurfaceId::Dashboard) {
                            self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                        }
                    }
                }
                (BatteryWriteKind::ChargeLimit { revision, .. }, Err(err)) => {
                    if revision == self.charge_limit_gen {
                        self.pending_charge_limit = None;
                        self.log.logger().warn(&format!(
                            "Battery charge limit hardware write failed: {err}"
                        ));
                        self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                        self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                        if self.windows.is_visible(WindowSurfaceId::Dashboard) {
                            self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                        }
                    }
                }
                (BatteryWriteKind::UsbCutoff { snapped, revision }, Ok(ControlWriteOutcome::Done)) => {
                    if revision == self.usb_cutoff_gen {
                        self.pending_usb_cutoff = None;
                        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                            cfg.battery.usb_power_off_charging_cutoff_percent = snapped;
                        });
                        self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                        self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                        if self.windows.is_visible(WindowSurfaceId::Dashboard) {
                            self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                        }
                    }
                }
                (BatteryWriteKind::UsbCutoff { revision, .. }, Err(err)) => {
                    if revision == self.usb_cutoff_gen {
                        self.pending_usb_cutoff = None;
                        self.log.logger().warn(&format!(
                            "USB Power-Off Charging hardware write failed: {err}"
                        ));
                        self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                        self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                        if self.windows.is_visible(WindowSurfaceId::Dashboard) {
                            self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                        }
                    }
                }
                (BatteryWriteKind::LcdOverdrive { enabled, revision }, Ok(ControlWriteOutcome::Done)) => {
                    if revision == self.lcd_overdrive_gen {
                        self.pending_lcd_overdrive = None;
                        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                            cfg.display.lcd_overdrive_enabled = enabled;
                            cfg.display.lcd_overdrive_supported = SparseField::Value(true);
                        });
                        self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                    }
                }
                (
                    BatteryWriteKind::LcdOverdrive { revision, .. },
                    Ok(ControlWriteOutcome::Unsupported),
                ) => {
                    if revision == self.lcd_overdrive_gen {
                        self.pending_lcd_overdrive = None;
                        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                            cfg.display.lcd_overdrive_supported = SparseField::Value(false);
                        });
                        self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                    }
                }
                (BatteryWriteKind::LcdOverdrive { revision, .. }, Err(err)) => {
                    if revision == self.lcd_overdrive_gen {
                        self.pending_lcd_overdrive = None;
                        self.log
                            .logger()
                            .warn(&format!("LCD Overdrive update failed: {err}"));
                        self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                    }
                }
                (
                    BatteryWriteKind::BootAnimation { revision, .. },
                    Ok(ControlWriteOutcome::BootAnim { enabled, cap }),
                ) => {
                    if revision == self.boot_animation_gen {
                        self.pending_boot_animation = None;
                        if let Some(win) = self.windows.personalization.as_ref() {
                            win.with_view_mut(|v| {
                                v.set_boot_animation_state(enabled, cap);
                            });
                            win.invalidate();
                        }
                    }
                }
                (kind @ (BatteryWriteKind::CoolBoost { .. }
                | BatteryWriteKind::AdapterPowerLimit { .. }
                | BatteryWriteKind::Calibration(_)
                | BatteryWriteKind::CpuThermalLimit { .. }
                | BatteryWriteKind::ResetFanProfile), result)
                    if !allow_hw_sync =>
                {
                    self.deferred_control_writes.push((kind, result));
                }
                (BatteryWriteKind::CoolBoost { enabled, revision }, Ok(ControlWriteOutcome::Done)) => {
                    if revision == self.cool_boost_gen {
                        self.pending_cool_boost = None;
                        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                            cfg.profiles.cool_boost_enabled = SparseField::Value(enabled);
                        });
                        self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
                        self.sync_open_window_snapshots(WindowSurfaceId::FanCurve);
                        if self.windows.is_visible(WindowSurfaceId::TuningSettings) {
                            self.sync_open_window_snapshots(WindowSurfaceId::TuningSettings);
                        }
                    }
                }
                (BatteryWriteKind::CoolBoost { revision, .. }, Err(err)) => {
                    if revision == self.cool_boost_gen {
                        self.pending_cool_boost = None;
                        self.log
                            .logger()
                            .warn(&format!("CoolBoost update failed: {err}"));
                        self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
                        self.sync_open_window_snapshots(WindowSurfaceId::FanCurve);
                        if self.windows.is_visible(WindowSurfaceId::TuningSettings) {
                            self.sync_open_window_snapshots(WindowSurfaceId::TuningSettings);
                        }
                    }
                }
                (
                    BatteryWriteKind::AdapterPowerLimit {
                        watts,
                        confirm_on_success,
                        revision,
                    },
                    Ok(ControlWriteOutcome::Done),
                ) => {
                    if revision == self.adapter_power_limit_gen {
                        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                            cfg.profiles.adapter_power_limit_watts = SparseField::Value(watts);
                            if confirm_on_success {
                                cfg.profiles.adapter_power_limit_confirmed_watts = Some(watts);
                            }
                        });
                        self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
                        self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                        if self.windows.is_visible(WindowSurfaceId::TuningSettings) {
                            self.sync_open_window_snapshots(WindowSurfaceId::TuningSettings);
                        }
                    }
                }
                (BatteryWriteKind::AdapterPowerLimit { watts, revision, .. }, Err(err)) => {
                    if revision == self.adapter_power_limit_gen {
                        self.log.logger().warn(&format!(
                            "Adapter power limit preset {watts} W did not apply ({err}); keeping previous config."
                        ));
                        self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
                        self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                        if self.windows.is_visible(WindowSurfaceId::TuningSettings) {
                            self.sync_open_window_snapshots(WindowSurfaceId::TuningSettings);
                        }
                    }
                }
                (BatteryWriteKind::Calibration(enable), Ok(_)) => {
                    self.pending_battery_calibration = None;
                    self.battery_calibration_active = enable;
                    self.refresh_battery_calibration_cache();
                    self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                }
                (BatteryWriteKind::Calibration(_), Err(err)) => {
                    self.pending_battery_calibration = None;
                    self.log.logger().warn(&format!(
                        "Battery calibration hardware write failed: {err}"
                    ));
                    self.refresh_battery_calibration_cache();
                    self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                }
                (
                    BatteryWriteKind::CpuThermalLimit {
                        mode,
                        enabled,
                        target_celsius,
                        persist,
                        revision,
                        ..
                    },
                    Ok(ControlWriteOutcome::Done),
                ) if revision == self.cpu_thermal_limit_gen || !persist => {
                    let mode_key = mode_config_key(mode);
                    if persist {
                        let target_override = if enabled {
                            target_celsius
                                .and_then(|c| u32::try_from(c).ok())
                                .map(preysense_config::schema::SparseOverride::Value)
                                .unwrap_or(preysense_config::schema::SparseOverride::Inherit)
                        } else {
                            preysense_config::schema::SparseOverride::Inherit
                        };
                        let already_saved = self.store.read(|cfg| {
                            let t = &cfg.profiles.mode(mode_key).tuning;
                            t.apply_cpu_thermal_limit == enabled
                                && t.cpu_thermal_limit_celsius == target_override
                        });
                        if !already_saved {
                            let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                                let t = &mut cfg.profiles.mode_mut(mode_key).tuning;
                                t.apply_cpu_thermal_limit = enabled;
                                t.cpu_thermal_limit_celsius = target_override;
                            });
                        }
                    }
                    if mode == self.state.active_mode
                        && let Some(probe) = self.tuning_probe.thermal.as_mut()
                    {
                        let factory_c = self
                            .cached_factory_limits
                            .as_ref()
                            .and_then(|fl| {
                                fl.factory_prochot_celsius(mode_key, probe.tj_max_celsius)
                            })
                            .unwrap_or(probe.factory_celsius);
                        probe.effective_celsius = if enabled {
                            target_celsius.unwrap_or(probe.effective_celsius)
                        } else {
                            factory_c
                        };
                    }
                    if persist {
                        self.request_tuning_probe();
                        self.sync_open_thermal_limit_snapshots();
                    }
                }
                (
                    BatteryWriteKind::CpuThermalLimit {
                        enabled,
                        reset,
                        revision,
                        ..
                    },
                    Err(err),
                ) if revision == self.cpu_thermal_limit_gen => {
                    self.log.logger().warn(&format!(
                        "CPU thermal limit commit did not succeed (enabled={enabled}, reset={reset}, err={err})."
                    ));
                    self.request_tuning_probe();
                    self.sync_open_thermal_limit_snapshots();
                }
                (BatteryWriteKind::ResetFanProfile, _) => {
                    let _ = self.sync_telemetry_demand();
                    self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
                }
                _ => {}
            }
        }
    }

    fn poll_startup_boot_and_epo_queries(&mut self, allow_hw_sync: bool) {
        if let Some(result) = take_ready(&mut self.boot_animation_rx)
            && self.pending_boot_animation.is_none()
            && self.windows.is_visible(WindowSurfaceId::Personalization)
            && let Some(win) = self.windows.personalization.as_ref()
        {
            let (enabled, cap) = match result {
                Ok(value) => (Some(value), RuntimeCapabilityState::Available),
                Err(HardwareBackendError::TemporarilyUnavailable(_)) => {
                    (None, RuntimeCapabilityState::TemporarilyInaccessible)
                }
                Err(_) => (None, RuntimeCapabilityState::Unavailable),
            };
            win.with_view_mut(|v| {
                v.set_boot_animation_state(enabled, cap);
            });
            win.invalidate();
        }
        if let Some(result) = self.startup_query.take() {
            let was_write = std::mem::take(&mut self.startup_query_is_write);
            let rollback = self.run_on_startup_rollback.take();
            match result {
                Ok(enabled) => self.run_on_startup = enabled,
                Err(err) => {
                    if was_write && let Some(prev) = rollback {
                        self.run_on_startup = prev;
                    }
                    let reason = sanitize_local_text(err.trim())
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let short = if reason.len() > 200 {
                        format!("{}...", &reason[..reason.floor_char_boundary(197)])
                    } else {
                        reason
                    };
                    if short.is_empty() {
                        self.log
                            .logger()
                            .warn("Startup task query or update failed.");
                    } else {
                        self.log
                            .logger()
                            .warn(&format!("Startup task query or update failed: {short}"));
                    }
                }
            }
            if self.windows.is_visible(WindowSurfaceId::Settings) {
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
        }
        if allow_hw_sync && let Some((is_apply, res)) = self.epo_action_query.take() {
            self.finish_intel_epo_action(is_apply, res);
        }
        if allow_hw_sync && let Some(probe) = self.epo_query.take() {
            self.epo_probe = Some(probe);
            if !self.epo_action_query.pending() {
                if self.windows.is_visible(WindowSurfaceId::ModeSettings)
                    && let Some(win) = self.windows.mode_settings.as_ref()
                {
                    let ui = self.epo_ui();
                    win.with_view_mut(|v| {
                        let t = &mut v.tuning;
                        t.intel_epo_supported = ui.supported;
                        t.intel_epo_blocking = ui.blocking;
                        t.intel_epo_ownership_enabled = ui.ownership_enabled;
                        t.intel_epo_override_stale = ui.override_stale;
                        t.intel_epo_conflict_warning = ui.warning;
                        t.intel_epo_status_text = ui.status_text;
                    });
                    win.sync_height_to_content();
                    win.invalidate();
                }
                if self.windows.is_visible(WindowSurfaceId::TuningSettings)
                    && let Some(win) = self.windows.tuning_settings.as_ref()
                {
                    let ui = self.epo_ui();
                    win.with_view_mut(|v| {
                        v.intel_epo_supported = ui.supported;
                        v.intel_epo_blocking = ui.blocking;
                        v.set_intel_epo_ownership(ui.ownership_enabled);
                        v.intel_epo_override_stale = ui.override_stale;
                        v.intel_epo_status_text = ui.status_text;
                    });
                    win.sync_height_to_content();
                    win.invalidate();
                }
            }
        }
        if let Some(probe) = self.boot_query.take()
            && self.windows.is_visible(WindowSurfaceId::Personalization)
            && let Some(win) = self.windows.personalization.as_ref()
        {
            win.with_view_mut(|v| {
                let s = &mut v.snapshot;
                s.boot_logo_capability = probe.capability;
                s.boot_logo_format = probe.active_format.map(|f| f.label().to_owned());
                s.boot_logo_path = probe
                    .esp_oem_dir
                    .zip(probe.active_format)
                    .map(|(dir, fmt)| dir.join(fmt.target_file_name()));
                s.boot_logo_max_dimensions = (probe.max_width > 0 && probe.max_height > 0)
                    .then_some((probe.max_width, probe.max_height));
                s.boot_logo_status = if probe.capability != RuntimeCapabilityState::Available {
                    probe.reason
                } else {
                    None
                };
            });
            win.sync_height_to_content();
            win.invalidate();
        }
    }

    fn build_intel_epo_override_service(&self) -> preysense_driver::epo::IntelEpoOverrideService {
        use preysense_driver::epo::{
            DEFAULT_DRIVER_DATA_PATH, DEFAULT_DRIVER_STORE_ROOT, IntelEpoOverrideService,
            WindowsIntelDttServiceController,
        };
        let driver_data_path = match &self.backend {
            HardwareBackendSlot::Production { runtime, .. } => runtime
                .coordinator()
                .backend()
                .config()
                .epo_config_path
                .clone()
                .unwrap_or_else(|| PathBuf::from(DEFAULT_DRIVER_DATA_PATH)),
            HardwareBackendSlot::Simulator(_) => PathBuf::from(DEFAULT_DRIVER_DATA_PATH),
        };
        IntelEpoOverrideService::new(
            driver_data_path,
            PathBuf::from(DEFAULT_DRIVER_STORE_ROOT),
            Box::new(ConfigBackedEpoStateStore {
                store: Arc::clone(&self.store),
            }),
            Box::new(WindowsIntelDttServiceController),
        )
    }

    fn apply_intel_epo_override(&mut self) {
        if self.simulate_mode {
            let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                cfg.session.intel_epo_override =
                    Some(preysense_config::schema::IntelEpoOverrideState {
                        source_driver_store_path: String::new(),
                        source_oem_sha256: "simulated".to_owned(),
                        generated_override_sha256: "simulated".to_owned(),
                        had_pre_existing_external_override: false,
                        pre_existing_external_override_base64: None,
                        pending_apply: false,
                    });
            });
            self.last_intel_epo_error = None;
            self.log
                .logger()
                .info("Intel EPO override simulated (no system files modified).");
            self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
            return;
        }
        if self.epo_action_query.pending() {
            return;
        }
        self.epo_query.invalidate();
        let svc = self.build_intel_epo_override_service();
        self.epo_action_query
            .request(self.tray_hwnd_raw, move || (true, svc.apply(None)));
    }

    fn finish_intel_epo_action(
        &mut self,
        is_apply: bool,
        mut res: preysense_driver::epo::IntelEpoOverrideOperationResult,
    ) {
        if !is_apply
            && res.success
            && let Err(summary) = self.restore_owned_processor_frequency()
        {
            res.success = false;
            res.message = format!("{} {summary}", res.message);
        }
        if let Some(probe) = self.epo_probe.as_mut() {
            probe.status = res.status;
            if res.status == preysense_driver::epo::IntelEpoOverrideStatus::ActiveUpToDate {
                probe.header_ok = true;
                probe.header_invalid = false;
            } else if res.status == preysense_driver::epo::IntelEpoOverrideStatus::Inactive {
                probe.header_ok = false;
            }
        }
        self.request_epo_probe();
        self.request_frequency_limits();
        let verb = if is_apply { "apply" } else { "restore" };
        let past = if is_apply { "applied" } else { "restored" };
        if res.success {
            self.last_intel_epo_error = None;
            self.log
                .logger()
                .info(&format!("Intel EPO override {past}: {}", res.message));
        } else {
            self.last_intel_epo_error = Some(res.message.clone());
            self.log.logger().warn(&format!(
                "Intel EPO override {verb} failed: {}",
                res.message
            ));
        }
        self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
        if self.windows.is_visible(WindowSurfaceId::TuningSettings) {
            self.sync_open_window_snapshots(WindowSurfaceId::TuningSettings);
        }
        if !res.success {
            self.set_intel_epo_error_on_open_views(&res.message);
        }
    }

    fn set_intel_epo_error_on_open_views(&mut self, err: &str) {
        if let Some(win) = self.windows.mode_settings.as_ref() {
            win.with_view_mut(|v| {
                v.tuning.intel_epo_conflict_warning = Some(err.to_owned());
                v.tuning.intel_epo_status_text = err.to_owned();
            });
            win.sync_height_to_content();
            win.invalidate();
        }
        if let Some(win) = self.windows.tuning_settings.as_ref() {
            win.with_view_mut(|v| {
                v.intel_epo_status_text = err.to_owned();
            });
            win.sync_height_to_content();
            win.invalidate();
        }
    }

    #[cfg(test)]
    fn apply_intel_epo_override_with(
        &mut self,
        svc: &preysense_driver::epo::IntelEpoOverrideService,
    ) {
        let res = svc.apply(None);
        self.finish_intel_epo_action(true, res);
    }

    fn restore_intel_epo_override(&mut self) {
        if self.simulate_mode {
            let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                cfg.session.intel_epo_override = None;
            });
            self.last_intel_epo_error = None;
            self.log
                .logger()
                .info("Intel EPO override simulation cleared.");
            self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
            return;
        }
        if self.epo_action_query.pending() {
            return;
        }
        self.epo_query.invalidate();
        let svc = self.build_intel_epo_override_service();
        self.epo_action_query
            .request(self.tray_hwnd_raw, move || (false, svc.restore()));
    }

    #[cfg(test)]
    fn restore_intel_epo_override_with(
        &mut self,
        svc: &preysense_driver::epo::IntelEpoOverrideService,
    ) {
        let res = svc.restore();
        self.finish_intel_epo_action(false, res);
    }

    fn refresh_telemetry_for_demand(&mut self, demand: TelemetryDemand) {
        let metrics = self.requested_overlay_metrics();
        let now_ms = now_ns() / 1_000_000;
        match &mut self.backend {
            HardwareBackendSlot::Simulator(sim) => {
                let snap = sim.snapshot(now_ns());
                self.state.apply_telemetry(snap);
            }
            HardwareBackendSlot::Production {
                runtime,
                events,
                identity_loaded,
            } => {
                if demand.is_empty() {
                    return;
                }
                HardwareBackendSlot::ensure_production_identity(
                    &self.store,
                    runtime,
                    events,
                    identity_loaded,
                );
                if demand.contains(TelemetryDemand::OVERLAY) {
                    runtime.set_overlay_metrics(metrics);
                }
                if runtime.coordinator().state().telemetry_demand != demand {
                    let expected = runtime.coordinator().state().generation;
                    let _ = runtime.handle_command(CommandEnvelope {
                        request_id: RequestId(self.next_request_id),
                        expected_generation: Some(expected),
                        supersede_key: Some("telemetry_demand".to_owned()),
                        command: HardwareCommand::UpdateTelemetryDemand(demand),
                    });
                    self.next_request_id = self.next_request_id.wrapping_add(1);
                }
                if !runtime.running() {
                    // Headless callers have no tray wake target.
                    runtime.poll_telemetry_if_demanded();
                }
                while let Ok(ev) = events.try_recv() {
                    self.state.apply_hardware_event(ev, now_ms);
                }
            }
        }
        // Telemetry polling can observe AC <-> Battery before WM_POWERBROADCAST fires;
        // reconcile against the last source that drove power-mode selection so we never
        // drop an unplug -> Eco transition or bounce while an inlet probe is in flight.
        let raw_source = self.raw_power_source();
        if raw_source == PowerSourceKind::Battery {
            self.ac_inlet = AcInletState::Unknown;
            self.usb_c_pd_active = false;
            self.usb_c_pd_watts = None;
        } else if raw_source == PowerSourceKind::Ac && self.ac_inlet == AcInletState::Unknown {
            self.request_power_inlet_probe();
        }
        let observed_mode_source = self.mode_power_source_for(raw_source);
        if observed_mode_source != PowerSourceKind::Unknown
            && observed_mode_source != self.last_power_source_for_mode
        {
            self.reconcile_power_source_mode(observed_mode_source);
        }
    }

    fn reconcile_power_source_mode(&mut self, live_source: PowerSourceKind) {
        if live_source == PowerSourceKind::Unknown {
            return;
        }
        let prev_source = self.last_power_source_for_mode;
        if live_source == prev_source {
            return;
        }
        if prev_source == PowerSourceKind::Unknown
            && self.session_restore_pending_source
            && matches!(self.backend, HardwareBackendSlot::Production { .. })
        {
            if self.session_restore_rx.is_none() {
                self.last_power_source_for_mode = live_source;
                if live_source == PowerSourceKind::Battery {
                    self.mode_key_previous_mode = None;
                }
                if let HardwareBackendSlot::Production {
                    runtime, events, ..
                } = &mut self.backend
                {
                    let _ = runtime.notify_power_source(live_source);
                    let now_ms = now_ns() / 1_000_000;
                    while let Ok(ev) = events.try_recv() {
                        self.state.apply_hardware_event(ev, now_ms);
                    }
                }
                self.begin_session_restore(false);
            }
            self.session_restore_pending_source = false;
            return;
        }
        if prev_source == PowerSourceKind::Ac
            && live_source == PowerSourceKind::Battery
            && !self.game_session.is_active()
            && self.supported_modes.contains(&self.state.active_mode)
        {
            self.save_mode_preference(PowerSourceKind::Ac, self.state.active_mode, false);
        }
        self.last_power_source_for_mode = live_source;
        if live_source == PowerSourceKind::Battery {
            self.mode_key_previous_mode = None;
        }
        if self.game_restore_failures != 0 {
            self.game_restore_at = Some(Instant::now());
        }
        if let HardwareBackendSlot::Production {
            runtime, events, ..
        } = &mut self.backend
        {
            let notify_source = match self.state.power_source {
                PowerSourceKind::Unknown => live_source,
                physical => physical,
            };
            let _ = runtime.notify_power_source(notify_source);
            let now_ms = now_ns() / 1_000_000;
            while let Ok(ev) = events.try_recv() {
                self.state.apply_hardware_event(ev, now_ms);
            }
        }
        if self.pending_mode_source != live_source {
            self.state.mode_scheduler.cancel();
        }
        let target = self.store.read(|cfg| match live_source {
            PowerSourceKind::Battery => battery_mode_from_u8(cfg.session.battery_power_mode),
            PowerSourceKind::Ac => {
                power_mode_from_u8(cfg.session.ac_power_mode).unwrap_or(PowerMode::Balanced)
            }
            PowerSourceKind::Unknown => self.state.active_mode,
        });
        let target = preysense_core::cpu::profile_manager::resolve_fallback_mode(
            target,
            &self.supported_modes,
            live_source,
        );
        let force_fallback = prev_source == PowerSourceKind::Unknown
            && live_source == PowerSourceKind::Battery
            && self.state.active_mode.requires_ac();
        let mut applied_mode = false;
        if (prev_source != PowerSourceKind::Unknown || force_fallback)
            && target != self.state.active_mode
            && self.supported_modes.contains(&target)
            && (!target.requires_ac() || live_source == PowerSourceKind::Ac)
        {
            let outcome =
                self.send_command(HardwareCommand::SetPowerMode(target), Some("power_mode"));
            if matches!(
                outcome,
                Some(CommandOutcome::Applied | CommandOutcome::NoOp)
            ) {
                self.state.active_mode = target;
                self.state.dashboard_model.active_mode = target;
                self.apply_saved_mode_tuning_after_switch(target);
                applied_mode = true;
                self.apply_effective_fan_profile();
                self.refresh_stale_tuning_workspace();
                self.show_mode_toast(target);
            }
            self.persist_state();
        }
        if !applied_mode {
            self.refresh_available_modes(live_source);
        }
        if prev_source != PowerSourceKind::Unknown {
            self.auto_refresh_retry_pending = false;
            self.auto_refresh_retry_at = None;
            // Power source can change without a mode change. Re-apply the active
            // mode's saved CPU/Windows/GPU tuning (without touching game-session ownership).
            if self.game_session.is_active() {
                if let Some(watts) = self.session_applied.gpu_watts {
                    self.request_gpu_cap(Some(watts));
                }
            } else if !applied_mode {
                let saved = self.store.read(|cfg| {
                    Overrides::from_mode(cfg.profiles.mode(mode_config_key(self.state.active_mode)))
                });
                self.apply_tuning_values(self.state.active_mode, saved);
            }
            self.apply_auto_refresh_rate_for_source(live_source);
        }
    }

    fn dispatch_envelope(
        &mut self,
        mut env: CommandEnvelope,
        now_ms: u64,
    ) -> Option<CommandOutcome> {
        let mut last_outcome = None;
        match &mut self.backend {
            HardwareBackendSlot::Simulator(sim) => {
                env.expected_generation = Some(sim.generation);
                let cmd_dbg = !matches!(env.command, HardwareCommand::ShutdownAndRestore);
                let events = sim.handle_command(env.clone());
                for ev in events {
                    if let HardwareEvent::CommandFinished(ref res) = ev {
                        last_outcome = Some(res.outcome);
                        if !matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
                            let detail = res.detail.as_deref().unwrap_or("");
                            let cmd_text = if cmd_dbg {
                                format!("{:?}", env.command)
                            } else {
                                "ShutdownAndRestore".to_owned()
                            };
                            self.log.logger().warn(&format!(
                                "Command {cmd_text} finished with {:?}: {detail}",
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
                optimus_guard::install_display_return_guard(runtime, &self.display_return_guard);
                env.expected_generation = Some(runtime.coordinator().state().generation);
                let res = runtime.handle_command(env.clone());
                last_outcome = Some(res.outcome);
                if !matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
                    let detail = res.detail.as_deref().unwrap_or("");
                    self.log.logger().warn(&format!(
                        "Command {:?} finished with {:?}: {detail}",
                        env.command, res.outcome
                    ));
                }
                while let Ok(ev) = events.try_recv() {
                    // Queued completions can belong to unrelated commands.
                    // Preserve the synchronous result for this caller.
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

    fn raw_power_source(&self) -> PowerSourceKind {
        match &self.backend {
            HardwareBackendSlot::Simulator(sim) => sim.power_source,
            HardwareBackendSlot::Production { runtime, .. } => {
                runtime.coordinator().backend().power_source()
            }
        }
    }

    fn mode_power_source_for(&self, raw: PowerSourceKind) -> PowerSourceKind {
        if raw == PowerSourceKind::Ac
            && !self.simulate_mode
            && self.ac_inlet == AcInletState::Unknown
            && self.power_inlet_probe_rx.is_some()
        {
            // While transitioning from Battery to AC, hold at Battery until the async inlet
            // probe confirms Barrel vs USB-C PD to avoid a Battery -> AC -> USB-C PD bounce.
            // On startup (before any source is established), wait instead of forcing Eco mode.
            return if self.last_power_source_for_mode == PowerSourceKind::Battery {
                PowerSourceKind::Battery
            } else {
                PowerSourceKind::Unknown
            };
        }
        effective_mode_power_source(raw, self.usb_c_pd_active)
    }

    fn live_mode_power_source(&self) -> PowerSourceKind {
        self.mode_power_source_for(self.raw_power_source())
    }

    fn request_power_inlet_probe(&mut self) {
        if self.raw_power_source() != PowerSourceKind::Ac {
            self.power_inlet_probe_rx = None;
            return;
        }
        // Drop any stale in-flight probe so a pre-swap result can never overwrite the latest read.
        self.power_inlet_probe_rx = None;
        let HardwareBackendSlot::Production {
            runtime,
            events,
            identity_loaded,
        } = &mut self.backend
        else {
            return;
        };
        HardwareBackendSlot::ensure_production_identity(
            &self.store,
            runtime,
            events,
            identity_loaded,
        );
        self.power_inlet_probe_rx = Some(runtime.query(|rt| rt.read_power_inlet_summary()));
    }

    fn apply_power_inlet_summary(&mut self, summary: Option<(bool, Option<u32>)>) {
        let raw_ac = self.raw_power_source() == PowerSourceKind::Ac;
        let (next_inlet, active, watts) = match (raw_ac, summary) {
            (false, _) => (AcInletState::Unknown, false, None),
            (true, Some((true, w))) => (AcInletState::UsbCPd { watts: w }, true, w),
            (true, Some((false, _))) | (true, None) => (AcInletState::Barrel, false, None),
        };
        let changed = self.ac_inlet != next_inlet
            || self.usb_c_pd_active != active
            || self.usb_c_pd_watts != watts;
        self.ac_inlet = next_inlet;
        self.usb_c_pd_active = active;
        self.usb_c_pd_watts = watts;
        let mode_source = self.live_mode_power_source();
        if mode_source != self.last_power_source_for_mode {
            self.reconcile_power_source_mode(mode_source);
        }
        if changed {
            self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            if self.windows.is_visible(WindowSurfaceId::Battery) {
                self.sync_open_window_snapshots(WindowSurfaceId::Battery);
            }
            if self.windows.is_visible(WindowSurfaceId::ModeSettings) {
                self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
            }
        }
    }

    fn save_mode_preference(&self, source: PowerSourceKind, mode: PowerMode, active: bool) {
        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
            if active {
                cfg.session.active_power_mode = mode.to_wmi_byte();
            }
            match source {
                PowerSourceKind::Ac => cfg.session.ac_power_mode = mode.to_wmi_byte(),
                PowerSourceKind::Battery => cfg.session.battery_power_mode = mode.to_wmi_byte(),
                PowerSourceKind::Unknown => {}
            }
        });
        if let Some(win) = self.windows.battery.as_ref() {
            let resolved = preysense_core::cpu::profile_manager::resolve_fallback_mode(
                battery_mode_from_u8(self.store.read(|cfg| cfg.session.battery_power_mode)),
                &self.supported_modes,
                PowerSourceKind::Battery,
            );
            win.with_view_mut(|view| {
                let mut snap = view.snapshot.clone();
                snap.available_battery_modes = self.supported_modes.clone();
                snap.battery_default_mode = resolved;
                view.set_snapshot(snap);
            });
            win.invalidate();
        }
    }

    fn set_default_mode(&mut self, source: PowerSourceKind, mode: PowerMode) {
        if !self.supported_modes.contains(&mode)
            || (source == PowerSourceKind::Battery && mode.requires_ac())
        {
            return;
        }
        if source == self.live_mode_power_source() && !self.game_session.is_active() {
            self.request_manual_mode(mode, source);
        } else {
            self.save_mode_preference(source, mode, false);
        }
    }

    fn request_manual_mode(&mut self, mode: PowerMode, source: PowerSourceKind) {
        if !self.supported_modes.contains(&mode)
            || (source == PowerSourceKind::Battery && mode.requires_ac())
        {
            return;
        }
        self.deferred_mode_key = None;
        self.pending_tuning = None;
        self.pending_mode_source = source;
        let now_ms = now_ns() / 1_000_000;
        if let Some(env) = self.state.request_power_mode(mode, now_ms) {
            self.stage_manual_mode(env, mode, source, now_ms, None);
        }
    }

    fn persist_active_game_mode(&mut self, mode: PowerMode) {
        let Some(active) = self.game_session.active_profile() else {
            return;
        };
        let mode_byte = mode.to_wmi_byte();
        let mut updated_profile = active.clone();
        updated_profile.power_mode = mode_byte;
        self.game_session.update_active_profile(&updated_profile);
        let game_id = active.id;
        if let Some(edit) = self.session_edit.as_mut()
            && edit.game_id == game_id
        {
            edit.tuning.mode = mode;
        }
        if let Some(win) = &self.windows.quick_gaming {
            win.with_view_mut(|v| {
                if let Some(t) = &mut v.tuning {
                    t.sync_game_mode(mode);
                }
            });
            win.invalidate();
        }
        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
            if let Some(p) = cfg.games.profiles.iter_mut().find(|p| p.id == game_id) {
                p.power_mode = mode_byte;
            }
        });
        if self.windows.is_visible(WindowSurfaceId::Games) {
            self.sync_open_window_snapshots(WindowSurfaceId::Games);
        }
    }

    fn handle_mode_key(&mut self) {
        self.handle_mode_key_at(Instant::now());
    }

    fn handle_mode_key_at(&mut self, now: Instant) {
        if self.suspended || self.shut_down {
            return;
        }
        let source = self.live_mode_power_source();
        // HID and the global hotkey can report the same physical press.
        if self.last_mode_key.is_some_and(|(last, power)| {
            power == source && now.duration_since(last) < Duration::from_millis(80)
        }) {
            return;
        }
        self.last_mode_key = Some((now, source));
        // Resolve against confirmed firmware state after startup or an outstanding
        // mode write. Coalesce repeated input while the hardware owner is busy.
        self.deferred_mode_key = Some(source);
        self.apply_deferred_mode_key();
    }

    fn apply_deferred_mode_key(&mut self) {
        if self.session_restore_rx.is_some() || self.manual_mode_rx.is_some() {
            return;
        }
        let Some(source) = self.deferred_mode_key.take() else {
            return;
        };
        if self.suspended
            || self.shut_down
            || source != self.live_mode_power_source()
        {
            return;
        }
        let current = self
            .state
            .mode_scheduler
            .pending_mode()
            .or(self.state.mode_scheduler.in_flight_mode())
            .filter(|_| self.pending_mode_source == source)
            .unwrap_or(self.state.active_mode);
        let behavior = self.store.read(|cfg| cfg.general.mode_key_behavior);
        let mut previous = self.mode_key_previous_mode;
        let mode = next_mode_for_behavior(
            current,
            source,
            &self.supported_modes,
            behavior,
            &mut previous,
        );
        if mode == current {
            return;
        }
        self.pending_tuning = None;
        // The physical key applies immediately and supersedes an older queued click.
        if self.state.mode_scheduler.pending_mode().is_some() {
            self.state.mode_scheduler.cancel();
        }
        let env = CommandEnvelope {
            request_id: RequestId(self.next_request_id),
            expected_generation: None,
            supersede_key: Some("power_mode".into()),
            command: HardwareCommand::SetPowerMode(mode),
        };
        self.stage_manual_mode(env, mode, source, now_ns() / 1_000_000, previous);
    }

    fn finish_manual_mode_inner(
        &mut self,
        mode: PowerMode,
        source: PowerSourceKind,
        outcome: Option<CommandOutcome>,
        now_ms: u64,
        draft: Option<Overrides>,
        previous: Option<PowerMode>,
    ) {
        self.state
            .mode_scheduler
            .complete_for_poll(mode, false, false, now_ms);
        self.state.mode_request_id = None;
        // The coordinator reads back after a write error. As in C#, a matching
        // readback from this request still confirms the user's selection.
        let confirmed = match (outcome, &self.backend) {
            (Some(CommandOutcome::Applied | CommandOutcome::NoOp), _) => true,
            (Some(CommandOutcome::Failed), HardwareBackendSlot::Production { runtime, .. }) => {
                let state = runtime.coordinator().state();
                state.power_mode.generation == state.generation
                    && state.power_mode.requested == Some(mode)
                    && state.power_mode.confirmed == Some(mode)
            }
            _ => false,
        };
        if confirmed {
            // NoOp and recovery readback emit no PowerModeChanged event.
            self.mode_key_previous_mode = previous;
            self.state.active_mode = mode;
            self.state.dashboard_model.active_mode = mode;
            self.tuning_selected_mode = None;
            if self.game_session.is_active() {
                self.persist_active_game_mode(mode);
                if let Some(tuning) = self.current_game_tuning()
                    && tuning.enabled
                {
                    let _ = self.apply_session_tuning_after_mode_switch(tuning);
                }
                self.show_mode_toast(mode);
                self.refresh_stale_tuning_workspace();
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                return;
            } else if source == self.live_mode_power_source() {
                self.save_mode_preference(source, mode, true);
            }
            if let Some(draft) = draft {
                self.apply_tuning_values_after_switch(mode, draft);
            } else {
                self.apply_saved_mode_tuning_after_switch(mode);
            }
            self.apply_effective_fan_profile();
            self.show_mode_toast(mode);
        }
        self.refresh_stale_tuning_workspace();
        self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
    }

    // Update only the selector so a power change cannot discard unsaved tuning edits.
    fn refresh_available_modes(&self, source: PowerSourceKind) {
        if let Some(win) = self.windows.mode_settings.as_ref().filter(|w| w.is_visible()) {
            let modes = preysense_core::cpu::profile_manager::get_available_modes(
                &self.supported_modes,
                source,
            );
            win.with_view_mut(|v| {
                v.set_available_modes(modes);
                v.tuning.on_battery = source == PowerSourceKind::Battery;
            });
            win.invalidate();
        }
    }

    /// Reloads an open tuning workspace that still shows a previous performance mode.
    fn refresh_stale_tuning_workspace(&mut self) -> bool {
        let target_mode = self.tuning_selected_mode.unwrap_or(self.state.active_mode);
        let stale = self.windows.mode_settings.as_ref().is_some_and(|w| {
            w.is_visible() && w.with_view(|v| v.selected_mode() != target_mode)
        });
        if stale {
            self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
        }
        stale
    }

    pub fn poll_pending_power_mode(&mut self, now_ms: u64) {
        if let crate::manual_mode_scheduler::ModeSchedulerAction::ApplyNow { mode, .. } =
            self.state.mode_scheduler.poll(now_ms)
        {
            let source = self.pending_mode_source;
            if source != self.live_mode_power_source() {
                self.state.mode_scheduler.cancel();
                return;
            }
            let env = CommandEnvelope {
                request_id: RequestId(self.next_request_id),
                expected_generation: Some(self.state.state_generation),
                supersede_key: Some("power_mode".to_owned()),
                command: HardwareCommand::SetPowerMode(mode),
            };
            self.stage_manual_mode(env, mode, source, now_ms, None);
        }
    }

    /// Opens any of the 23 lazy native windows through `WindowCoordinator`.
    pub fn open_window(&mut self, surface: WindowSurfaceId) {
        let surface = if surface == WindowSurfaceId::FanCurve {
            WindowSurfaceId::ModeSettings
        } else {
            surface
        };
        let theme = self.resolve_theme();
        let locale = self.locale;
        let temp_unit = self.state.temperature_unit;
        let reduced_motion = self.reduced_motion;
        let was_visible = self.windows.is_visible(surface);
        if was_visible
            && !matches!(
                surface,
                WindowSurfaceId::Dashboard
                    | WindowSurfaceId::CustomModalDialog
                    | WindowSurfaceId::ModeToast
                    | WindowSurfaceId::GameConfig
            )
            && self.windows.focus_surface(surface)
        {
            return;
        }

        if !was_visible && !self.simulate_mode {
            if matches!(
                surface,
                WindowSurfaceId::ModeSettings | WindowSurfaceId::GameConfig
            ) || (surface == WindowSurfaceId::QuickGaming && self.game_session.is_active())
            {
                self.request_frequency_limits();
            }
            match surface {
                WindowSurfaceId::Settings => {
                    if !self.startup_query.pending() {
                        self.startup_query
                            .request_cancellable(self.tray_hwnd_raw, |cancel| {
                                startup_task_cancellable(None, cancel)
                            });
                    }
                    if self
                        .store
                        .read(|cfg| cfg.display.lcd_overdrive_supported.is_absent())
                    {
                        self.request_lcd_overdrive_probe();
                    }
                }
                WindowSurfaceId::Personalization => {
                    self.boot_query
                        .request(self.tray_hwnd_raw, probe_boot_logo_capability);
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
                        self.boot_animation_rx =
                            Some(runtime.query(|rt| rt.read_boot_animation_and_sound()));
                    }
                }
                WindowSurfaceId::ModeSettings => {
                    self.factory_limits_retry_after = None;
                    self.tuning_probe = TuningProbe::default();
                    self.request_tuning_probe();
                    self.request_epo_probe();
                    self.request_cool_boost_probe();
                }
                WindowSurfaceId::TuningSettings => {
                    self.request_tuning_probe();
                    self.request_epo_probe();
                    self.request_cool_boost_probe();
                }
                WindowSurfaceId::Diagnostics => {
                    self.factory_limits_retry_after = None;
                }
                WindowSurfaceId::GameConfig => {
                    self.request_tuning_probe();
                }
                WindowSurfaceId::QuickGaming if self.game_session.is_active() => {
                    self.request_tuning_probe();
                }
                _ => {}
            }
        }
        if surface == WindowSurfaceId::Battery {
            self.refresh_telemetry_for_demand(TelemetryDemand::BATTERY_WINDOW);
            self.refresh_battery_calibration_cache();
            self.refresh_battery_ec_cache();
            self.trigger_battery_details_refresh(Instant::now());
            let snap = self.build_battery_snapshot();
            if let Some(win) = self.windows.battery.as_ref() {
                win.with_view_mut(|v| {
                    v.set_locale(locale);
                    v.apply_preloaded_snapshot(snap);
                });
            } else {
                let mut ctx = ViewContext::new(surface, theme.clone(), locale);
                ctx.reduced_motion = reduced_motion;
                self.windows.battery = Some(crate::views::common::NativeViewWindow::new(
                    crate::views::BatteryWindowView::new(snap),
                    ctx,
                ));
            }
        }

        let view_ctx = |s| {
            let mut ctx = ViewContext::new(s, theme.clone(), locale);
            ctx.reduced_motion = reduced_motion;
            ctx
        };
        let hw_ctx = |_s| HwViewContext {
            locale,
            theme: theme.clone(),
            temperature_unit: temp_unit,
            ..HwViewContext::default()
        };
        let was_kb_visible = self.windows.is_visible(WindowSurfaceId::Keyboard);
        if surface == WindowSurfaceId::ModeSettings && !was_visible {
            self.tuning_selected_mode = None;
            if self.windows.mode_settings.is_none() {
                self.windows.mode_settings = Some(crate::views_hw::HwViewWindow::new(
                    crate::views_hw::TuningWorkspace::new(),
                    hw_ctx(surface),
                ));
            }
            self.sync_open_window_snapshots(surface);
        }
        if surface == WindowSurfaceId::NativeEcStageEditor && !was_visible {
            let target_mode = self.tuning_selected_mode.unwrap_or(self.state.active_mode);
            let editor = self
                .windows
                .mode_settings
                .as_ref()
                .and_then(|win| win.with_view(|v| v.fans.stage_editor()))
                .filter(|v| v.source_mode == Some(target_mode));
            let Some(editor) = editor else {
                return;
            };
            self.windows.native_ec_stage_editor =
                Some(crate::views_hw::HwViewWindow::new(editor, hw_ctx(surface)));
        }
        if surface == WindowSurfaceId::QuickGaming && !was_visible {
            let mut view = crate::views_hw::QuickGamingView::new();
            let cfg = self.store.shared_snapshot();
            let factory_tau_by_mode = self.resolve_factory_tau_by_mode(&cfg, false);
            let factory_pl_by_mode = self.resolve_factory_pl_by_mode(&cfg, false);
            let gpu_range = self
                .effective_gpu_cap_range()
                .map(|(lo, hi)| (lo.max(1) as u32, hi.max(1) as u32));
            let prochot_open_mode = self
                .game_session
                .active_profile()
                .and_then(|g| PowerMode::from_wmi_byte(g.power_mode))
                .unwrap_or(self.state.active_mode);
            let prochot_ctx = self
                .current_prochot_status_for_mode(&cfg, prochot_open_mode)
                .map(|(s, p)| (s, p.effective_celsius));
            view.set_factory_pl(factory_pl_by_mode);
            view.set_tuning_context(factory_tau_by_mode, gpu_range, prochot_ctx);
            view.hydrate_launcher_from_config_profiles(&cfg.games.profiles);
            let now = Instant::now();
            if let Some(active) = self.game_session.active_profile() {
                let (saved, modes) = self.store.read(|cfg| {
                    let saved = cfg
                        .games
                        .profiles
                        .iter()
                        .find(|g| g.id == active.id)
                        .map(GameTuning::read)
                        .unwrap_or_else(|| GameTuning::read(&core_profile_to_config(&active)));
                    (
                        saved,
                        PowerMode::ALL
                            .map(|m| Overrides::from_mode(cfg.profiles.mode(mode_config_key(m)))),
                    )
                });
                let generation = self.game_session.generation();
                let edit = self
                    .session_edit
                    .clone()
                    .filter(|e| e.generation == generation && e.game_id == active.id)
                    .unwrap_or_else(|| GameEdit {
                        game_id: active.id.clone(),
                        generation,
                        tuning: saved,
                    });
                view.enter_tuning_mode(edit, saved, modes, active.display_name.clone(), now);
            }
            view.set_active(true, now);
            self.windows.quick_gaming =
                Some(crate::views_hw::HwViewWindow::new(view, hw_ctx(surface)));
            let missing_ids: Vec<String> = cfg
                .games
                .profiles
                .iter()
                .filter(|g| resolve_existing_artwork_path(g).is_none())
                .map(|g| g.id.clone())
                .collect();
            for id in missing_ids {
                self.enqueue_artwork_fetch(id, false);
            }
        }
        if surface == WindowSurfaceId::Keyboard && !was_kb_visible {
            let initial_zones = self
                .current_firmware_fingerprint()
                .and_then(|fp| {
                    let cfg = self.store.shared_snapshot();
                    cfg.discovery_hints
                        .matches_fingerprint(&fp)
                        .then_some(cfg.discovery_hints.keyboard_zone_count)
                        .flatten()
                })
                .unwrap_or(4);
            self.windows
                .ensure_keyboard_slot(hw_ctx(surface), initial_zones);
            self.sync_lighting_devices_to_view();
            self.sync_open_window_snapshots(WindowSurfaceId::Keyboard);
        }
        if surface == WindowSurfaceId::Settings && !was_visible {
            self.settings_hw_sync_pending = false;
            let snap = self.build_settings_snapshot(&self.store.shared_snapshot());
            self.windows.ensure_settings_slot(snap, view_ctx(surface));
        }
        if surface == WindowSurfaceId::Diagnostics && !was_visible {
            self.windows.ensure_diagnostics_slot(view_ctx(surface));
            self.sync_open_window_snapshots(WindowSurfaceId::Diagnostics);
        }
        if surface == WindowSurfaceId::Dashboard {
            self.windows.raise_dashboard_and_open_companions(
                &mut self.state.window_coordinator,
                view_ctx,
                hw_ctx,
            );
        } else {
            self.windows.open_surface(
                surface,
                &mut self.state.window_coordinator,
                view_ctx,
                hw_ctx,
            );
        }
        if matches!(
            surface,
            WindowSurfaceId::ModeSettings
                | WindowSurfaceId::QuickGaming
                | WindowSurfaceId::GameConfig
        ) {
            self.sync_frequency_limits();
        }
        self.windows.set_reduced_motion_group2(reduced_motion);
        let demand = self.sync_telemetry_demand();
        if surface == WindowSurfaceId::Dashboard {
            self.sync_live_dashboard_modes_read_only();
        }
        if matches!(
            surface,
            WindowSurfaceId::Dashboard | WindowSurfaceId::Diagnostics
        ) && self.display_refresh_at.is_none()
        {
            self.request_display_summary();
        }
        if matches!(
            surface,
            WindowSurfaceId::Dashboard
                | WindowSurfaceId::NativeEcStageEditor
                | WindowSurfaceId::Metrics
        ) {
            self.refresh_telemetry_for_demand(demand);
            self.last_telemetry_poll = Some(Instant::now());
        } else if surface == WindowSurfaceId::Battery {
            self.last_telemetry_poll = Some(Instant::now());
        }
        if self.windows.is_visible(WindowSurfaceId::Keyboard) {
            let mut reactivated = false;
            if let Some(win) = self.windows.keyboard.as_ref() {
                win.with_view_mut(|v| {
                    if !v.preview_active {
                        v.set_preview_active(true);
                        reactivated = true;
                    }
                });
            }
            if surface == WindowSurfaceId::Keyboard || !was_kb_visible || reactivated {
                if surface != WindowSurfaceId::Keyboard || was_kb_visible {
                    self.sync_lighting_devices_to_view();
                }
                if let Some(win) = self.windows.keyboard.as_ref() {
                    let now_ms = now_ns() / 1_000_000;
                    win.with_view_mut(|v| {
                        let _ = v.tick_animation(now_ms);
                    });
                    win.invalidate();
                }
                if !self.simulate_mode
                    && let Some(host) = self.ensure_lighting_host()
                {
                    let _ = host.request_discovery();
                }
            }
        }
        if ((!matches!(
            surface,
            WindowSurfaceId::QuickGaming
                | WindowSurfaceId::ModeSettings
                | WindowSurfaceId::Diagnostics
                | WindowSurfaceId::Settings
        )) || (matches!(
            surface,
            WindowSurfaceId::Diagnostics | WindowSurfaceId::Settings
        ) && was_visible))
            && (surface != WindowSurfaceId::Keyboard || was_kb_visible)
        {
            self.sync_open_window_snapshots(surface);
        }
        if surface == WindowSurfaceId::Battery
            && !was_visible
            && let Some(win) = self.windows.battery.as_ref()
        {
            win.sync_height_to_content_centered();
        }
        if matches!(
            surface,
            WindowSurfaceId::ModeSettings
                | WindowSurfaceId::FanCurve
                | WindowSurfaceId::NativeEcStageEditor
                | WindowSurfaceId::QuickGaming
        ) {
            self.sync_fan_window_demand();
        }
    }

    fn build_battery_snapshot(&self) -> BatterySnapshot {
        let cfg = self.store.shared_snapshot();
        let (func_flags, cal_cap) = self
            .last_battery_cal_status
            .unwrap_or((0, RuntimeCapabilityState::Unavailable));
        let t = self.state.latest_telemetry.as_ref();
        let d = self.last_battery_details.as_ref();
        let ec = self.last_battery_ec.as_ref();
        let voltage_mv = d
            .and_then(|x| x.voltage_mv)
            .or_else(|| ec.and_then(|x| x.voltage_mv));
        let current_ma = ec
            .and_then(|x| x.current_ma)
            .or_else(|| d.and_then(|x| x.current_ma));
        let temperature_c = ec
            .and_then(|x| x.temperature_c)
            .or_else(|| d.and_then(|x| x.temperature_c));
        let signed_power_watts = d
            .and_then(|x| x.signed_power_watts)
            .or_else(|| t.and_then(|s| s.battery.power_watts.value).map(f64::from));
        let charge_percent = d.and_then(|x| x.charge_percent).or_else(|| {
            t.and_then(|s| s.battery.percent.value)
                .filter(|v| v.is_finite())
                .map(|v| v.clamp(0.0, 100.0).round() as u8)
        });
        let has_battery = d.is_some_and(|x| x.has_battery)
            || charge_percent.is_some()
            || voltage_mv.is_some()
            || d.and_then(|x| x.full_charge_mwh).is_some();
        let adapter_presets = self.active_adapter_preset_watts();
        let adapter_active_watts = cfg
            .profiles
            .adapter_power_limit_watts
            .as_option()
            .copied()
            .or_else(|| self.active_adapter_factory_default_watts());
        let resolved_battery_mode = preysense_core::cpu::profile_manager::resolve_fallback_mode(
            battery_mode_from_u8(cfg.session.battery_power_mode),
            &self.supported_modes,
            PowerSourceKind::Battery,
        );
        BatterySnapshot {
            has_battery,
            charge_percent,
            signed_power_watts,
            power_source: d
                .and_then(|x| x.power_source)
                .unwrap_or(self.state.power_source),
            usb_c_pd_active: self.usb_c_pd_active,
            usb_c_pd_watts: self.usb_c_pd_watts,
            is_charging: d.and_then(|x| x.is_charging),
            is_discharging: d.and_then(|x| x.is_discharging),
            design_mwh: d.and_then(|x| x.design_mwh),
            full_charge_mwh: d.and_then(|x| x.full_charge_mwh),
            remaining_mwh: d.and_then(|x| x.remaining_mwh),
            cycle_count: d.and_then(|x| x.cycle_count),
            voltage_mv,
            current_ma,
            temperature_c,
            temperature_unit: self.state.temperature_unit,
            runtime_seconds: d.and_then(|x| x.runtime_seconds),
            manufacturer: d.and_then(|x| x.manufacturer.clone()),
            model: d.and_then(|x| x.model.clone()),
            chemistry: d.and_then(|x| x.chemistry.clone()),
            cell_voltages_mv: ec.map(|x| x.cell_voltages_mv.clone()).unwrap_or_default(),
            charge_limit_enabled: self
                .pending_charge_limit
                .unwrap_or(cfg.battery.charge_limit_enabled),
            usb_charging_cutoff_percent: self.pending_usb_cutoff.unwrap_or_else(|| {
                cfg.battery
                    .usb_power_off_charging_cutoff_percent
                    .min(100) as u8
            }),
            can_change_usb_charging: true,
            can_change_adapter_limit: !adapter_presets.is_empty(),
            adapter_limit_presets_watts: adapter_presets,
            adapter_limit_active_watts: adapter_active_watts,
            available_battery_modes: self.supported_modes.clone(),
            battery_default_mode: resolved_battery_mode,
            function_list_flags: u32::from(func_flags),
            calibration_capability: cal_cap,
            calibration_active: self.battery_calibration_active,
            last_calibrated_text: match &cfg.battery.last_calibrated_utc {
                preysense_config::schema::SparseField::Value(s) => Some(s.clone()),
                _ => None,
            },
            ..BatterySnapshot::default()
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
                self.dashboard_mode_rx = Some(
                    runtime.query(|rt| rt.coordinator_mut().backend_mut().read_power_mode().ok()),
                );
                self.refresh_gpu_routing(Instant::now());
            }
        }
        self.refresh_gpu_capabilities();
    }

    fn gpu_switch_in_progress(&self) -> bool {
        self.gpu_job.as_ref().is_some_and(|j| j.job.is_switch())
    }

    /// Firmware Auto describes the hybrid MUX, not the NVIDIA selection. Until
    /// the first DDS response, show the saved Optimus choice on that route.
    /// Keep the hardware state and display-return guard independent of this hint.
    fn dashboard_gpu_tile(&self, preference: u8) -> Option<GpuModeTile> {
        let active = self.state.active_gpu_tile;
        if matches!(active, None | Some(GpuModeTile::Auto))
            && self.last_dds_status.is_none()
            && preference == preysense_gpu::dds::DdsDisplayMode::Optimus as u8
            && self.gpu_readout.is_some_and(|r| {
                r.dds_installed
                    && r.nvidia_adapter_present
                    && r.nvidia_disabled == Some(false)
                    && !r.bios_discrete_active()
            })
        {
            return Some(GpuModeTile::Optimus);
        }
        active
    }

    fn refresh_gpu_capabilities(&mut self) {
        use preysense_gpu::dds::{
            DdsActiveMux, DdsStatus, GpuModeCapabilityEvaluator, GpuModeEvalInput,
        };
        let active_tile = self.state.active_gpu_tile;
        let switching = self.gpu_switch_in_progress();
        let caps = match &self.backend {
            HardwareBackendSlot::Simulator(sim) => {
                let supported = sim.scenario != SimulatorScenario::UnsupportedLaptop;
                let bios_discrete = sim.gpu_mux == GpuMuxMode::Discrete
                    || active_tile == Some(GpuModeTile::DgpuOnly);
                let igpu_only = active_tile == Some(GpuModeTile::IgpuOnly);
                let dds_status =
                    match active_tile {
                        Some(
                            tile @ (GpuModeTile::Auto | GpuModeTile::Optimus | GpuModeTile::Dgpu),
                        ) if supported => Some(DdsStatus {
                            is_supported: true,
                            is_automatic: tile == GpuModeTile::Auto,
                            active_mux: if tile == GpuModeTile::Dgpu {
                                DdsActiveMux::Dgpu
                            } else {
                                DdsActiveMux::Optimus
                            },
                            kmd_response: 0,
                            sr_type: 0,
                        }),
                        _ => None,
                    };
                GpuModeCapabilityEvaluator::evaluate(GpuModeEvalInput {
                    is_switch_in_progress: switching,
                    is_bios_discrete_active: bios_discrete,
                    is_bios_mux_supported: Some(supported),
                    is_dds_available: Some(supported),
                    dds_status,
                    was_dds_supported: Some(supported),
                    nvidia_display_disabled: Some(igpu_only),
                    nvidia_adapter_present: supported,
                    ..Default::default()
                })
            }
            HardwareBackendSlot::Production { .. } => match self.gpu_readout {
                Some(readout) => readout.capabilities(self.last_dds_status, switching),
                None => GpuModeCapabilityEvaluator::evaluate(GpuModeEvalInput {
                    is_pending: true,
                    nvidia_display_disabled: Some(false),
                    ..Default::default()
                }),
            },
        };
        self.last_gpu_capabilities = Some(caps);
        self.sync_display_return_context();
    }

    fn gpu_job_context(&self) -> GpuJobContext {
        let auto_refresh = self.store.read(|cfg| cfg.display.auto_refresh_rate);
        GpuJobContext {
            firmware_mux: self.state.active_mux_mode,
            auto_refresh_source: auto_refresh.then(|| self.live_mode_power_source()),
        }
    }

    /// Starts a background GPU job in production; returns `false` when one is already running.
    fn start_gpu_job(&mut self, job: GpuJob) -> bool {
        if self.gpu_job.is_some() || self.shut_down {
            return false;
        }
        self.ensure_backend_identity();
        let HardwareBackendSlot::Production { runtime, .. } = &self.backend else {
            return false;
        };
        let handles = runtime.coordinator().backend().gpu_switch_handles();
        let display_writes = self.display_writer.as_ref().map(DisplayWriter::idle_handle);
        self.gpu_job = spawn_gpu_job(
            handles,
            job,
            self.gpu_job_context(),
            Arc::clone(&self.gpu_cancel),
            self.tray_hwnd_raw,
            display_writes,
        );
        if self.gpu_job.is_none() {
            self.log
                .logger()
                .warn("Could not start the background GPU worker thread.");
            return false;
        }
        if job.is_switch() {
            self.refresh_gpu_capabilities();
            self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
        }
        true
    }

    fn poll_gpu_job(&mut self) {
        let Some(handle) = self.gpu_job.as_ref() else {
            return;
        };
        let job = handle.job;
        match handle.poll() {
            GpuJobPoll::Pending => {}
            GpuJobPoll::Lost => {
                self.gpu_job = None;
                self.log.logger().error(&format!(
                    "Background GPU job {job:?} ended without a result."
                ));
                self.refresh_gpu_capabilities();
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                if let GpuJob::Switch(tile) | GpuJob::SwitchConfirmedBios(tile) = job {
                    self.gpu_switch_failed(tile);
                }
            }
            GpuJobPoll::Done(report) => {
                self.gpu_job = None;
                self.apply_gpu_job_report(*report);
            }
        }
        if self.gpu_job.is_none() {
            match self.pending_gpu_request.take() {
                Some(PendingGpuRequest::Select(tile)) => self.request_gpu_mode_tile(tile),
                Some(PendingGpuRequest::Apply(tile)) => {
                    let _ = self.apply_gpu_mode_tile(tile);
                }
                Some(PendingGpuRequest::ApplyConfirmedBios(tile)) => {
                    let _ = self.apply_confirmed_bios_mode_tile(tile);
                }
                None => {}
            }
        }
    }

    fn apply_gpu_job_report(&mut self, report: GpuJobReport) {
        use preysense_core::gpu_switch::GpuSwitchOutcome;
        let GpuJobReport {
            job,
            readout,
            switch,
            active_apps,
            display,
        } = report;
        if self.shut_down
            || switch
                .as_ref()
                .is_some_and(|s| s.outcome == GpuSwitchOutcome::Cancelled)
        {
            return;
        }
        if let Some(summary) = display {
            self.set_authoritative_display_summary(summary);
        }
        let mut confirm_tile = None;
        let mut reboot_tile = None;
        let mut failed = None;
        if let Some(sw) = switch.as_ref() {
            if let Some(status) = sw.dds_status {
                self.last_dds_status = Some(status);
            }
            if sw.topology_changed {
                if let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend {
                    runtime
                        .coordinator_mut()
                        .backend_mut()
                        .note_gpu_topology_changed();
                }
                self.gpu_baseline_revalidation_pending = true;
                if self
                    .cached_factory_limits
                    .as_ref()
                    .is_some_and(|fl| {
                        crate::services::factory_limits::is_erm4_source(
                            fl.factory_mode_limit_source.as_deref(),
                        )
                    })
                {
                    self.cached_factory_limits = None;
                    self.factory_limits_probed = false;
                    self.factory_limits_retry_after = None;
                }
                self.accepted_refresh_rate_hz = sw.applied_refresh_hz;
                self.last_telemetry_poll = None;
            }
            match &sw.outcome {
                GpuSwitchOutcome::Applied | GpuSwitchOutcome::AlreadyActive => {
                    if let Some(pref) = preysense_core::gpu_switch::gpu_mode_preference(sw.tile) {
                        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                            cfg.session.gpu_mode_preference = pref;
                        });
                    }
                }
                GpuSwitchOutcome::ConfirmationRequired => confirm_tile = Some(sw.tile),
                GpuSwitchOutcome::RebootRequired => reboot_tile = Some(sw.tile),
                GpuSwitchOutcome::Failed(message) => {
                    failed = Some(sw.tile);
                    self.log.logger().warn(&format!(
                        "GPU mode {:?} was not applied: {message}",
                        sw.tile
                    ));
                }
                GpuSwitchOutcome::Cancelled => {}
            }
        }
        self.apply_gpu_readout(readout);
        if matches!(job, GpuJob::Refresh { allow_wake: true, .. }) {
            self.request_startup_gpu_cap_probe();
        }
        if switch.as_ref().is_some_and(|sw| sw.topology_changed) {
            self.tuning_probe.gpu_range = None;
            if self.any_tuning_window_visible() {
                self.request_tuning_probe();
                if self.windows.is_visible(WindowSurfaceId::ModeSettings) {
                    self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
                }
            }
        }
        if matches!(job, GpuJob::SwitchConfirmedBios(_))
            && let Some(tile) = reboot_tile
        {
            self.state.active_mux_mode = Some(if tile == GpuModeTile::DgpuOnly {
                GpuMuxMode::Discrete
            } else {
                GpuMuxMode::Automatic
            });
            self.state.active_gpu_tile = Some(tile);
        }
        if switch.is_some() && failed.is_none() && confirm_tile.is_none() {
            self.persist_state();
        }
        self.refresh_gpu_capabilities();
        self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
        if let Some(tile) = failed {
            self.gpu_switch_failed(tile);
            return;
        }
        match job {
            GpuJob::PrepareIgpuOnly if switch.is_none() => {
                if let Some(apps) = active_apps.filter(|a| !a.is_empty()) {
                    if self.active_modal == ActiveModalKind::IgpuOnlyConfirm
                        && self.windows.is_visible(WindowSurfaceId::CustomModalDialog)
                    {
                        let title = preysense_i18n::get(
                            self.locale,
                            preysense_i18n::StringKey::GpuMode_ActiveAppsWarningTitle,
                        )
                        .to_owned();
                        let msg = preysense_i18n::get(
                            self.locale,
                            preysense_i18n::StringKey::GpuMode_ActiveAppsWarningNotice,
                        )
                        .to_owned();
                        if let Some(win) = self.windows.custom_modal.as_ref() {
                            win.with_view_mut(|v| v.set_warning(title, msg, apps));
                            win.sync_height_to_content_centered();
                            win.invalidate();
                        }
                    } else {
                        self.open_igpu_only_confirm_dialog(Some(apps));
                    }
                } else {
                    self.active_modal = ActiveModalKind::Generic;
                    self.windows.close_surface(
                        WindowSurfaceId::CustomModalDialog,
                        &mut self.state.window_coordinator,
                    );
                    let _ = self.apply_gpu_mode_tile(GpuModeTile::IgpuOnly);
                }
            }
            GpuJob::PrepareIgpuOnly if switch.is_some() => {
                self.pending_gpu_request = None;
                if self.active_modal == ActiveModalKind::IgpuOnlyConfirm {
                    self.active_modal = ActiveModalKind::Generic;
                    self.windows.close_surface(
                        WindowSurfaceId::CustomModalDialog,
                        &mut self.state.window_coordinator,
                    );
                }
            }
            GpuJob::PrepareBios(tile) => {
                self.open_gpu_mode_reboot_confirm_dialog(tile, active_apps);
            }
            GpuJob::Switch(_) if confirm_tile.is_some() => {
                if let Some(tile) = confirm_tile
                    && !self.start_gpu_job(GpuJob::PrepareBios(tile))
                {
                    self.open_gpu_mode_reboot_confirm_dialog(tile, None);
                }
            }
            GpuJob::SwitchConfirmedBios(_) if reboot_tile.is_some() => {
                self.restart_to_apply_gpu_mode();
            }
            _ => {}
        }
    }

    fn apply_gpu_readout(&mut self, mut readout: preysense_core::gpu_switch::GpuDisplayReadout) {
        match readout.firmware_mux {
            Some(mux) => self.state.active_mux_mode = Some(mux),
            None => readout.firmware_mux = self.state.active_mux_mode,
        }
        if readout.bios_discrete_active() {
            self.last_dds_status = None;
        } else if let Some(status) = readout.dds_status {
            self.last_dds_status = Some(status);
        }
        if let Some(tile) = readout.active_tile(self.last_dds_status) {
            self.state.active_gpu_tile = Some(tile);
        }
        self.gpu_readout = Some(readout);
        self.sync_display_return_context();
    }

    // WM_DISPLAYCHANGE arrives in bursts. Drop any older summary and re-read once
    // the topology settles, even when a burst started inside a GPU transaction.
    fn display_changed(&mut self, now: Instant) {
        if let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend {
            runtime
                .coordinator_mut()
                .backend_mut()
                .invalidate_gpu_cap_qualification();
        }
        self.display_summary_epoch = self.display_summary_epoch.wrapping_add(1);
        self.display_refresh_at = Some(now + DISPLAY_SETTLE);
    }

    fn display_deadline(&self, now: Instant) -> Option<Instant> {
        if self.suspended || self.gpu_job.is_some() || self.display_summary_rx.is_some() {
            return None;
        }
        self.display_refresh_at
            .into_iter()
            .chain(self.display_return_deadline(now))
            .min()
    }

    fn poll_display_change(&mut self, now: Instant) {
        if !self.display_deadline(now).is_some_and(|at| now >= at) {
            return;
        }
        if self.display_refresh_at.is_some_and(|at| now >= at)
            && self.display_refresh_at.take().is_some()
            && (self.windows.is_visible(WindowSurfaceId::Dashboard)
                || self.windows.is_visible(WindowSurfaceId::Diagnostics))
        {
            self.request_display_summary();
        }
        let guard_released =
            self.display_return_guard.is_engaged() && !self.should_defer_background_nvidia_access();
        if self.windows.is_visible(WindowSurfaceId::Dashboard) {
            self.refresh_gpu_routing(now);
        } else if guard_released && self.any_tuning_window_visible() {
            self.request_tuning_probe();
        }
    }

    fn begin_startup_gpu_capability_probe(&mut self) {
        if self.simulate_mode
            || self.shut_down
            || self.suspended
            || self.gpu_startup_routing_wake_done
        {
            return;
        }
        self.refresh_gpu_routing(Instant::now());
    }

    fn request_startup_gpu_cap_probe(&mut self) {
        if self.simulate_mode
            || self.shut_down
            || self.suspended
            || self.gpu_startup_cap_probe_done
            || self.should_defer_background_nvidia_access()
        {
            return;
        }
        let has_eligible_nvidia = self.gpu_readout.is_some_and(|r| {
            r.nvidia_disabled != Some(true)
                && (r.nvidia_adapter_present || r.bios_discrete_active())
        });
        self.gpu_startup_cap_probe_done = true;
        if has_eligible_nvidia {
            self.request_tuning_probe_with_wake(true);
        }
    }

    fn refresh_gpu_routing(&mut self, _now: Instant) {
        let was_deferred = self.display_return_guard.is_engaged();
        if self.should_defer_background_nvidia_access() {
            return;
        }
        if was_deferred && self.any_tuning_window_visible() {
            self.request_tuning_probe();
        }
        let allow_wake = !self.gpu_startup_routing_wake_done;
        let first = allow_wake
            || self
                .gpu_readout
                .is_none_or(|r| r.firmware_mux_supported.is_none());
        if self.start_gpu_job(GpuJob::Refresh {
            allow_wake,
            read_firmware_mux: first,
        }) && allow_wake
        {
            self.gpu_startup_routing_wake_done = true;
        }
    }

    fn request_display_summary(&mut self) {
        // A switch re-enumerates displays and reports its own settled summary.
        if self.simulate_mode
            || self.shut_down
            || self.display_summary_rx.is_some()
            || self.gpu_switch_in_progress()
        {
            return;
        }
        self.display_summary_rx =
            spawn_display_summary(self.tray_hwnd_raw).map(|rx| (self.display_summary_epoch, rx));
    }

    /// Stores a summary read after a display change and invalidates older background reads.
    fn set_authoritative_display_summary(&mut self, summary: ActiveDisplaySummary) {
        self.display_summary_epoch = self.display_summary_epoch.wrapping_add(1);
        self.display_summary = Some(summary);
    }

    fn finish_auto_refresh(
        &mut self,
        source: PowerSourceKind,
        outcome: &preysense_core::display::DisplayRefreshOutcome,
        now: Instant,
    ) {
        use preysense_core::display::DisplayRefreshOutcome as O;
        let recheck = match outcome {
            O::Applied { .. } => false,
            // At logon Windows can initially enumerate only the active high rate.
            // Let the existing one-shot battery retry discover late panel modes.
            O::NoOp { refresh_hz, .. } => *refresh_hz > 60,
            _ => {
                let detail = format_display_refresh_outcome(outcome);
                self.log.logger().warn(&format!(
                    "Auto AC/Battery refresh rate ({source:?}) could not be confirmed: {detail}"
                ));
                true
            }
        };
        self.auto_refresh_retry_at = None;
        if std::mem::take(&mut self.auto_refresh_retry_pending)
            && recheck
            && source == PowerSourceKind::Battery
            && self.live_mode_power_source() == PowerSourceKind::Battery
            && self.store.read(|cfg| cfg.display.auto_refresh_rate)
            && !self.suspended
            && !self.shut_down
        {
            self.auto_refresh_retry_at = Some(now + Duration::from_secs(5));
        }
    }

    fn poll_display_tasks(&mut self) {
        if let Some((epoch, rx)) = self.display_summary_rx.as_ref() {
            let epoch = *epoch;
            match rx.try_recv() {
                Ok(summary) => {
                    self.display_summary_rx = None;
                    if epoch == self.display_summary_epoch
                        && self.display_summary.as_ref() != Some(&summary)
                    {
                        if self.refresh_confirm_deadline.is_none() {
                            self.accepted_refresh_rate_hz = None;
                        }
                        self.display_summary = Some(summary);
                        self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => self.display_summary_rx = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let mut reports = Vec::new();
        if let Some(writer) = self.display_writer.as_ref() {
            while let Some(report) = writer.try_recv() {
                reports.push(report);
            }
        }
        let Some(last) = reports.last() else {
            return;
        };
        self.set_authoritative_display_summary(last.summary.clone());
        if self.refresh_confirm_deadline.is_none() {
            self.accepted_refresh_rate_hz = None;
        }
        for report in &reports {
            use preysense_core::display::DisplayRefreshOutcome as O;
            match (&report.write, &report.outcome) {
                (DisplayWrite::Auto(source), outcome) => {
                    self.finish_auto_refresh(*source, outcome, Instant::now());
                }
                (
                    DisplayWrite::Manual {
                        display_id,
                        refresh_hz,
                        ..
                    },
                    O::Applied { .. },
                ) => {
                    if self.preview_monitor.as_ref() == Some(display_id)
                        && self.state.pending_refresh_rate_hz == Some(*refresh_hz)
                        && self.refresh_confirm_deadline.is_none()
                    {
                        self.refresh_confirm_deadline =
                            Some(Instant::now() + REFRESH_CONFIRM_TIMEOUT);
                        self.open_refresh_rate_confirm_dialog();
                    }
                }
                (
                    DisplayWrite::Manual {
                        display_id,
                        refresh_hz,
                        ..
                    },
                    O::NoOp { .. },
                ) => {
                    if self.preview_monitor.as_ref() == Some(display_id)
                        && self.state.pending_refresh_rate_hz == Some(*refresh_hz)
                        && self.refresh_confirm_deadline.is_none()
                    {
                        self.clear_or_revert_pending_refresh_rate(false);
                    }
                }
                (
                    DisplayWrite::Manual {
                        display_id,
                        refresh_hz,
                        ..
                    },
                    outcome,
                ) => {
                    let detail = format_display_refresh_outcome(outcome);
                    self.log.logger().warn(&format!(
                        "Refresh rate {refresh_hz} Hz was not confirmed ({detail})."
                    ));
                    if self.preview_monitor.as_ref() == Some(display_id)
                        && self.state.pending_refresh_rate_hz == Some(*refresh_hz)
                    {
                        self.clear_or_revert_pending_refresh_rate(matches!(
                            outcome,
                            O::Partial { .. }
                        ));
                    }
                }
            }
        }
        self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
    }

    /// Queues a refresh-rate write on the background display writer (production only).
    fn submit_display_write(&mut self, write: DisplayWrite) -> bool {
        if self.shut_down {
            return false;
        }
        self.ensure_backend_identity();
        let HardwareBackendSlot::Production { runtime, .. } = &self.backend else {
            return false;
        };
        let writer = self.display_writer.get_or_insert_with(|| {
            DisplayWriter::new(
                runtime.coordinator().backend().gpu_switch_handles(),
                self.tray_hwnd_raw,
            )
        });
        writer.submit(write)
    }

    fn write_display_refresh(
        &mut self,
        display_id: String,
        refresh_hz: u32,
        expected_hz: u32,
    ) -> bool {
        if self.simulate_mode {
            return matches!(
                self.send_command(
                    HardwareCommand::SetDisplayRefreshHz {
                        display_id,
                        refresh_hz
                    },
                    Some("display_refresh"),
                ),
                Some(CommandOutcome::Applied | CommandOutcome::NoOp)
            );
        }
        self.submit_display_write(DisplayWrite::Manual {
            display_id,
            refresh_hz,
            expected_hz,
        })
    }

    fn mode_factory_prochot_celsius(
        &self,
        cfg: &preysense_config::schema::PreySenseConfigV5,
        mode: PowerMode,
        prochot_snapshot: &preysense_core::hardware_runtime::CpuProchotStatusSnapshot,
    ) -> i32 {
        if let Some(factory) = self
            .cached_factory_limits
            .as_ref()
            .and_then(|fl| {
                fl.factory_prochot_celsius(mode_config_key(mode), prochot_snapshot.tj_max_celsius)
            })
        {
            return factory;
        }
        let saved_factory = cfg
            .profiles
            .cpu_thermal_limit
            .as_ref()
            .and_then(|s| s.baseline.as_ref())
            .filter(|b| {
                !b.hardware_key.is_empty() && b.tj_max_celsius == prochot_snapshot.tj_max_celsius
            })
            .map(|b| b.tj_max_celsius - b.offset_celsius);
        saved_factory.unwrap_or(prochot_snapshot.factory_celsius)
    }

    fn current_prochot_status_for_mode(
        &mut self,
        cfg: &preysense_config::schema::PreySenseConfigV5,
        mode: PowerMode,
    ) -> Option<(
        crate::tuning_view_state::CpuThermalLimitStatus,
        preysense_core::hardware_runtime::CpuProchotStatusSnapshot,
    )> {
        let mode_tuning = &cfg.profiles.mode(mode_config_key(mode)).tuning;
        let saved_override = mode_tuning
            .apply_cpu_thermal_limit
            .then(|| mode_tuning.cpu_thermal_limit_celsius.as_option().copied())
            .flatten()
            .map(|c| c as i32);
        let prochot_snapshot = match &mut self.backend {
            HardwareBackendSlot::Production { .. } => self.tuning_probe.thermal,
            HardwareBackendSlot::Simulator(_) => {
                let factory = 100;
                let effective = saved_override.unwrap_or(factory);
                Some(preysense_core::hardware_runtime::CpuProchotStatusSnapshot {
                    tj_max_celsius: 105,
                    effective_celsius: effective,
                    factory_celsius: factory,
                    can_write: true,
                    locked: false,
                    minimum_celsius: 70,
                })
            }
        }?;
        let factory_c = self.mode_factory_prochot_celsius(cfg, mode, &prochot_snapshot);
        let target_c = saved_override.unwrap_or(if mode == self.state.active_mode {
            prochot_snapshot.effective_celsius
        } else {
            factory_c
        });
        let enabled = saved_override.is_some();
        let status = crate::tuning_view_state::CpuThermalLimitStatus {
            can_write: prochot_snapshot.can_write,
            enabled,
            tj_max_celsius: Some(prochot_snapshot.tj_max_celsius),
            factory_celsius: Some(factory_c),
            target_celsius: Some(target_c),
            minimum_celsius: prochot_snapshot.minimum_celsius,
            requires_reset: target_c != factory_c,
        };
        Some((status, prochot_snapshot))
    }

    fn sync_open_thermal_limit_snapshots(&mut self) {
        let cfg = self.store.shared_snapshot();
        let selected_mode = self.tuning_selected_mode.unwrap_or(self.state.active_mode);
        let Some((status, p)) = self.current_prochot_status_for_mode(&cfg, selected_mode) else {
            return;
        };
        if self.windows.is_visible(WindowSurfaceId::ModeSettings)
            && let Some(win) = self.windows.mode_settings.as_ref()
        {
            win.with_view_mut(|v| {
                if !v.tuning.unsaved_draft {
                    v.tuning
                        .set_thermal_limit_status(status, Some(p.effective_celsius));
                }
            });
            win.invalidate();
        }
    }

    fn sync_open_window_snapshots(&mut self, surface: WindowSurfaceId) {
        let cfg = self.store.shared_snapshot();
        match surface {
            WindowSurfaceId::Dashboard => {
                if self.windows.mode_settings.as_ref().is_some_and(|w| {
                    w.is_visible() && w.with_view(|v| v.selected_mode() != self.state.active_mode)
                }) {
                    self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
                }
                if let Some(dash) = self.windows.dashboard.as_ref() {
                    let mut snap = build_dashboard_snapshot(
                        &self.state,
                        &self.supported_modes,
                        self.last_gpu_capabilities.as_ref(),
                        self.dashboard_gpu_tile(cfg.session.gpu_mode_preference),
                        self.accepted_refresh_rate_hz,
                        self.display_summary.as_ref(),
                        DashboardSnapshotFlags {
                            auto_refresh_enabled: cfg.display.auto_refresh_rate,
                            usb_c_pd_active: self.usb_c_pd_active,
                            battery_is_charging: self
                                .last_battery_details
                                .as_ref()
                                .and_then(|d| d.is_charging),
                            battery_is_discharging: self
                                .last_battery_details
                                .as_ref()
                                .and_then(|d| d.is_discharging),
                        },
                    );
                    if let Some(summary) = self.display_summary.as_ref() {
                        let preview = self.state.pending_refresh_rate_hz;
                        if let Some(id) =
                            snap.apply_display_summary(summary, &self.selected_display_id, preview)
                        {
                            self.selected_display_id = id;
                        }
                    }
                    dash.with_view_mut(|v| {
                        v.set_locale(self.locale);
                        v.set_snapshot(snap);
                    });
                    dash.invalidate();
                }
            }
            WindowSurfaceId::Settings => {
                if let Some(win) = self.windows.settings.as_ref() {
                    let snap = self.build_settings_snapshot(&cfg);
                    win.with_view_mut(|v| v.set_snapshot(snap));
                    win.sync_height_to_content();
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
                                HotkeyAction::LightingBrightness { .. } => &cfg.hotkeys.mode_key,
                            };
                            let shortcut = field
                                .as_option()
                                .and_then(|raw| KeyboardShortcut::parse(raw));
                            HotkeyRowData {
                                action,
                                global_shortcut: shortcut,
                                registered: self.simulate_mode
                                    || shortcut.is_none()
                                    || self.hotkey_sync.shortcut_for(action) == shortcut,
                                can_edit: true,
                            }
                        })
                        .collect();
                    let snap = HotkeysSnapshot {
                        rows,
                        predator_bindings: predator_bindings_from_config(&cfg),
                        mode_key_behavior: mode_key_behavior_from_config(
                            cfg.general.mode_key_behavior,
                        ),
                        ..HotkeysSnapshot::default()
                    };
                    win.with_view_mut(|v| v.snapshot = snap);
                    win.sync_height_to_content();
                    win.invalidate();
                }
            }
            WindowSurfaceId::Personalization => {
                if let Some(win) = self.windows.personalization.as_ref() {
                    let glass_accent_hex = if cfg.general.accent_mode == AccentColorMode::Custom {
                        cfg.general.custom_accent_color.clone()
                    } else {
                        "#00AEC7".to_owned()
                    };
                    win.with_view_mut(|v| {
                        let snap = &mut v.snapshot;
                        snap.theme = self.state.theme;
                        snap.custom_palette.clone_from(&cfg.general.custom_theme);
                        snap.temperature_unit = self.state.temperature_unit;
                        snap.glass_accent_hex = glass_accent_hex;
                        snap.glass_supported = is_glass_backdrop_supported();
                        snap.reduced_motion = self.reduced_motion;
                        if let Some(pending) = self.pending_boot_animation {
                            snap.boot_animation_enabled = Some(pending);
                        }
                        v.sync_glass_accent_from_snapshot();
                    });
                    win.sync_height_to_content();
                    win.invalidate();
                }
            }
            WindowSurfaceId::Battery => {
                if self.windows.battery.is_some() {
                    let snap = self.build_battery_snapshot();
                    if let Some(win) = self.windows.battery.as_ref() {
                        win.with_view_mut(|v| {
                            v.set_locale(self.locale);
                            v.set_snapshot(snap);
                        });
                        win.sync_height_to_content();
                        win.invalidate();
                    }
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
                if !self.simulate_mode
                    && let Some(host) = self.ensure_lighting_host()
                    && host.discovered_devices().is_none()
                {
                    let _ = host.request_discovery();
                }
                if self.windows.diagnostics.is_some() {
                    let report = self.build_diagnostics_report();
                    let collected = format_local_human_timestamp();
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
                    if let Some(win) = self.windows.diagnostics.as_ref() {
                        win.with_view_mut(|v| v.apply_report_snapshot(snap));
                        win.sync_height_to_content();
                        win.invalidate();
                    }
                }
            }
            WindowSurfaceId::Update => {
                if let Some(win) = self.windows.update.as_ref() {
                    let snap = self.update_snapshot();
                    win.with_view_mut(|v| v.set_snapshot(snap));
                    win.sync_height_to_content();
                    win.invalidate();
                }
            }
            WindowSurfaceId::ModeSettings => {
                if self.windows.mode_settings.is_none() {
                    return;
                }
                let active_mode = self.tuning_selected_mode.unwrap_or(self.state.active_mode);
                let tuning = &cfg.profiles.mode(mode_config_key(active_mode)).tuning;
                let apply_windows_power_mode = tuning.apply_windows_power_mode
                    && !matches!(
                        tuning.windows_power_mode.as_option().copied(),
                        Some(preysense_config::schema::WindowsPowerMode::Unchanged)
                    );
                let windows_power_mode = match tuning
                    .windows_power_mode
                    .as_option()
                    .copied()
                    .filter(|m| *m != preysense_config::schema::WindowsPowerMode::Unchanged)
                    .unwrap_or_else(|| windows_power::default_for(active_mode))
                {
                    preysense_config::schema::WindowsPowerMode::Efficiency => {
                        crate::tuning_view_state::WindowsPowerModeChoice::BestPowerEfficiency
                    }
                    preysense_config::schema::WindowsPowerMode::Performance => {
                        crate::tuning_view_state::WindowsPowerModeChoice::BestPerformance
                    }
                    _ => crate::tuning_view_state::WindowsPowerModeChoice::Balanced,
                };
                let apply_cpu_limits = tuning.apply_cpu_limits;
                let pl1 = tuning.cpu_pl1_watts.as_option().copied();
                let pl2 = tuning.cpu_pl2_watts.as_option().copied();
                let tau = tuning.tau_seconds.as_option().copied();
                let apply_cpu_policy = tuning.apply_cpu_processor_policy;
                let p_core = tuning.cpu_p_core_max_frequency_mhz.as_option().copied();
                let e_core = tuning.cpu_e_core_max_frequency_mhz.as_option().copied();
                let apply_cpu_boost = tuning.apply_cpu_boost;
                let cpu_boost_mode = tuning.cpu_boost_mode.as_option().copied();
                let apply_gpu_limits = tuning.apply_gpu_limits;
                let gpu_cap = tuning.gpu_power_cap_watts.as_option().copied();
                let adapter_watts_cfg = cfg
                    .profiles
                    .adapter_power_limit_watts
                    .as_option()
                    .copied();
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
                let epo_ui = match &self.backend {
                    HardwareBackendSlot::Production { .. } => self.epo_ui(),
                    HardwareBackendSlot::Simulator(sim) => {
                        let sim_active = cfg
                            .session
                            .intel_epo_override
                            .as_ref()
                            .is_some_and(|s| !s.generated_override_sha256.is_empty());
                        EpoUiState {
                            supported: sim.scenario == SimulatorScenario::Phn16s71,
                            blocking: false,
                            ownership_enabled: sim_active,
                            override_stale: false,
                            warning: self.last_intel_epo_error.clone(),
                            status_text: self.last_intel_epo_error.clone().unwrap_or_default(),
                        }
                    }
                };
                let adapter_watts_effective = match &self.backend {
                    HardwareBackendSlot::Production { runtime, .. } => {
                        let rt_cfg = runtime.coordinator().backend().config();
                        adapter_watts_cfg.or_else(|| {
                            preysense_core::diagnostics::actp_profiles::try_get_profile(
                                &rt_cfg.product_name,
                            )
                            .map(|p| p.factory_default_watts.max(0) as u32)
                        })
                    }
                    HardwareBackendSlot::Simulator(_) => adapter_watts_cfg.or(Some(230)),
                };
                let prochot_status_for_view =
                    self.current_prochot_status_for_mode(&cfg, active_mode);
                let factory_tau_by_mode = self.resolve_factory_tau_by_mode(&cfg, false);
                let gpu_cap = self.tuning_gpu_target(active_mode, gpu_cap);
                let active_mode_key = mode_config_key(active_mode);
                let (factory_pl1_readout, factory_pl2_readout) = self
                    .cached_factory_limits
                    .as_ref()
                    .and_then(|fl| {
                        fl.factory_mode_limits
                            .iter()
                            .find(|m| m.mode.eq_ignore_ascii_case(active_mode_key))
                            .map(|m| (m.pl1_watts, m.pl2_watts))
                    })
                    .unwrap_or((None, None));
                let gpu_range = self.effective_gpu_cap_range();
                let ctx = HwViewContext {
                    locale: self.locale,
                    theme: self.resolve_theme(),
                    temperature_unit: self.state.temperature_unit,
                    ..HwViewContext::default()
                };
                let adapter_presets = self.active_adapter_preset_watts();
                let source = self.live_mode_power_source();
                let on_battery = source == PowerSourceKind::Battery;
                if let Some(win) = self.windows.mode_settings.as_ref() {
                    let reduced = self.reduced_motion;
                    win.with_view_mut(|v| {
                        v.set_available_modes(
                            preysense_core::cpu::profile_manager::get_available_modes(
                                &self.supported_modes,
                                source,
                            ),
                        );
                        let mode_changed = v.selected_mode() != active_mode;
                        v.sync_shared_mode(active_mode);
                        v.sync_locale(&ctx);
                        let v = &mut v.tuning;
                        let keep_unsaved_tuning = v.unsaved_draft && !mode_changed;
                        v.set_reduced_motion(reduced);
                        v.factory_pl1_readout_watts = factory_pl1_readout;
                        v.factory_pl2_readout_watts = factory_pl2_readout;
                        v.set_factory_tau(factory_tau_by_mode);
                        v.on_battery = on_battery;
                        if !keep_unsaved_tuning {
                            if let Some((status, p)) = prochot_status_for_view {
                                v.set_thermal_limit_status(status, Some(p.effective_celsius));
                            }
                            v.sync_windows_power_mode_selection(
                                apply_windows_power_mode,
                                windows_power_mode,
                            );
                            v.apply_cpu_limits = apply_cpu_limits;
                            v.set_pl1_manual(pl1);
                            v.set_pl2_manual(pl2);
                            v.set_tau_seconds(tau);
                            v.apply_cpu_boost = apply_cpu_boost;
                            v.cpu_boost_mode = cpu_boost_mode;
                            v.apply_cpu_policy = apply_cpu_policy;
                            v.set_cpu_frequency_caps(p_core, e_core);
                            v.apply_gpu_limits = apply_gpu_limits;
                        }
                        let effective_gpu_cap = if keep_unsaved_tuning {
                            Some(v.gpu_power_cap.draft_value.round().max(1.0) as u32)
                        } else {
                            gpu_cap
                        };
                        v.set_gpu_power_cap_range(
                            gpu_range.map(|(lo, _)| lo.max(1) as u32),
                            gpu_range.map(|(_, hi)| hi.max(1) as u32),
                            effective_gpu_cap,
                        );
                        v.set_adapter_presets(adapter_presets, adapter_watts_effective);
                        v.intel_epo_supported = epo_ui.supported;
                        v.intel_epo_blocking = epo_ui.blocking;
                        if !self.epo_action_query.pending() {
                            v.intel_epo_ownership_enabled = epo_ui.ownership_enabled;
                        }
                        v.intel_epo_override_stale = epo_ui.override_stale;
                        v.intel_epo_conflict_warning = epo_ui.warning;
                        v.intel_epo_status_text = epo_ui.status_text;
                        v.sync_locale(&ctx);
                    });
                }
                self.sync_open_window_snapshots(WindowSurfaceId::FanCurve);
                if self.windows.is_visible(WindowSurfaceId::TuningSettings) {
                    self.sync_open_window_snapshots(WindowSurfaceId::TuningSettings);
                }
            }
            WindowSurfaceId::TuningSettings => {
                if self.windows.tuning_settings.is_none() {
                    return;
                }
                let _ = cfg
                    .profiles
                    .adapter_power_limit_watts
                    .as_option()
                    .copied();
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
                let epo_ui = match &self.backend {
                    HardwareBackendSlot::Production { .. } => self.epo_ui(),
                    HardwareBackendSlot::Simulator(sim) => {
                        let sim_active = cfg
                            .session
                            .intel_epo_override
                            .as_ref()
                            .is_some_and(|s| !s.generated_override_sha256.is_empty());
                        EpoUiState {
                            supported: sim.scenario == SimulatorScenario::Phn16s71,
                            blocking: false,
                            ownership_enabled: sim_active,
                            override_stale: false,
                            warning: self.last_intel_epo_error.clone(),
                            status_text: self.last_intel_epo_error.clone().unwrap_or_default(),
                        }
                    }
                };
                let coolboost = self
                    .pending_cool_boost
                    .or_else(|| cfg.profiles.cool_boost_enabled.as_option().copied());
                let fan_method = cfg.profiles.custom_method;
                let hyst = cfg.profiles.hysteresis_celsius;
                let response = cfg.profiles.software_response_mode as u8;
                let supports_coolboost = match &self.backend {
                    HardwareBackendSlot::Production { runtime, .. } => {
                        self.cool_boost_supported.unwrap_or_else(|| {
                            runtime
                                .coordinator()
                                .backend()
                                .config()
                                .cool_boost_supported
                        })
                    }
                    HardwareBackendSlot::Simulator(_) => true,
                };
                let (supports_software, supports_native_ec) = match &mut self.backend {
                    HardwareBackendSlot::Production { runtime, .. } => {
                        let pair = runtime.factory_fan_table(self.state.active_mode);
                        let caps = pair.as_ref().map(|(_, c)| c);
                        let has_rom = caps.is_none()
                            && runtime
                                .rom_fan_curve_or_qualify(self.state.active_mode)
                                .is_some();
                        (
                            caps.is_some_and(|c| {
                                c.absolute_rpm_supported
                                    && (c.hybrid_absolute_software_supported
                                        || c.native_table_software_supported
                                        || c.firmware_table_supported)
                            }) || has_rom,
                            caps.is_some_and(|c| c.firmware_table_supported),
                        )
                    }
                    HardwareBackendSlot::Simulator(sim) => {
                        (sim.stage_11_qualified, sim.stage_11_qualified)
                    }
                };
                let ctx = HwViewContext {
                    locale: self.locale,
                    theme: self.resolve_theme(),
                    temperature_unit: self.state.temperature_unit,
                    ..HwViewContext::default()
                };
                let reduced = self.reduced_motion;
                if let Some(win) = self.windows.tuning_settings.as_ref() {
                    win.with_view_mut(|v| {
                        v.set_reduced_motion(reduced);
                        v.intel_epo_supported = epo_ui.supported;
                        v.intel_epo_blocking = epo_ui.blocking;
                        if !self.epo_action_query.pending() {
                            v.set_intel_epo_ownership(epo_ui.ownership_enabled);
                        }
                        v.intel_epo_override_stale = epo_ui.override_stale;
                        v.intel_epo_status_text = epo_ui.status_text;
                        v.supports_coolboost = supports_coolboost;
                        if let Some(cb) = coolboost {
                            v.set_coolboost_enabled(cb);
                        }
                        v.supports_software_curve = supports_software;
                        v.supports_native_ec = supports_native_ec;
                        v.set_fan_method(fan_method);
                        v.hysteresis_slider.set_value_from_code(f64::from(hyst));
                        v.response_slider.set_value_from_code(f64::from(response));
                        v.sync_locale(&ctx);
                    });
                    win.sync_height_to_content();
                    win.invalidate();
                }
            }
            WindowSurfaceId::FanCurve => {
                let active_mode = self.tuning_selected_mode.unwrap_or(self.state.active_mode);
                let fan = &cfg.profiles.mode(mode_config_key(active_mode)).fan;
                let fan_mode = fan.control_mode;
                let fan_method = cfg.profiles.custom_method;
                let coolboost = self
                    .pending_cool_boost
                    .or_else(|| cfg.profiles.cool_boost_enabled.as_option().copied());
                let hyst = cfg.profiles.hysteresis_celsius;
                let response = cfg.profiles.software_response_mode as u8;
                let cpu_boost = fan.wmi_cpu_boost_percent.as_option().copied();
                let gpu_boost = fan.wmi_gpu_boost_percent.as_option().copied();
                let supports_coolboost = match &self.backend {
                    HardwareBackendSlot::Production { runtime, .. } => {
                        self.cool_boost_supported.unwrap_or_else(|| {
                            runtime
                                .coordinator()
                                .backend()
                                .config()
                                .cool_boost_supported
                        })
                    }
                    HardwareBackendSlot::Simulator(_) => true,
                };
                let (factory_tables, factory_caps, rom_curves) = match &mut self.backend {
                    HardwareBackendSlot::Production { runtime, .. } => {
                        let mut caps = None;
                        let _ = runtime.refresh_live_fan_variant();
                        let tables = core::array::from_fn(|i| {
                            let mode = PowerMode::ALL[i];
                            let pair = runtime.factory_fan_table(mode);
                            if let Some((_, c)) = &pair {
                                caps.get_or_insert_with(|| c.clone());
                            }
                            pair.map(|(t, _)| t)
                        });
                        let roms = if caps.is_none() {
                            core::array::from_fn(|i| {
                                runtime.rom_fan_curve_or_qualify(PowerMode::ALL[i])
                            })
                        } else {
                            [None, None, None, None, None]
                        };
                        (tables, caps, roms)
                    }
                    // The reference table below is specific to the qualified
                    // PHN16S-71 fixture, even when rendering a simulated window.
                    HardwareBackendSlot::Simulator(sim) if !sim.stage_11_qualified => {
                        (Default::default(), None, Default::default())
                    }
                    HardwareBackendSlot::Simulator(_) => {
                        let tables = core::array::from_fn(|i| {
                            let mode = PowerMode::ALL[i];
                            preysense_core::fans::references::FactoryFanReference::get_table(
                                mode.to_wmi_byte(),
                                0,
                            )
                        });
                        (
                            tables,
                            Some(preysense_core::fans::types::FanHardwareCapabilities::phn16s71_ec108()),
                            [None, None, None, None, None],
                        )
                    }
                };
                let ctx = HwViewContext {
                    locale: self.locale,
                    theme: self.resolve_theme(),
                    temperature_unit: self.state.temperature_unit,
                    ..HwViewContext::default()
                };
                if let Some(win) = self.windows.mode_settings.as_ref() {
                    let reduced = self.reduced_motion;
                    win.with_view_mut(|v| {
                        let v = &mut v.fans;
                        v.set_reduced_motion(reduced);
                        let keep_unsaved_custom =
                            v.unsaved_custom_draft && v.selected_mode == active_mode;
                        if v.selected_mode != active_mode {
                            v.unsaved_custom_draft = false;
                        }
                        v.selected_mode = active_mode;
                        if !keep_unsaved_custom {
                            v.fan_mode = fan_mode;
                        }
                        v.fan_method = fan_method;
                        v.apply_hardware_capabilities(factory_caps.as_ref(), supports_coolboost);
                        v.set_factory_tables_by_mode(factory_tables, factory_caps.as_ref());
                        v.set_rom_curves_by_mode(rom_curves);
                        if !keep_unsaved_custom {
                            v.load_profile_points(fan);
                        }
                        if let Some(cb) = coolboost {
                            v.set_coolboost_enabled(cb);
                        }
                        v.hysteresis_slider.set_value_from_code(f64::from(hyst));
                        v.response_slider.set_value_from_code(f64::from(response));
                        v.cpu_boost_slider
                            .set_value_from_code(f64::from(cpu_boost.unwrap_or(0)));
                        v.gpu_boost_slider
                            .set_value_from_code(f64::from(gpu_boost.unwrap_or(0)));
                        v.sync_locale(&ctx);
                    });
                    win.sync_height_to_content();
                    win.invalidate();
                }
            }
            WindowSurfaceId::Keyboard => {
                let kbd = &cfg.lighting.keyboard;
                let bri = kbd.brightness.min(100) as u8;
                let mode_bri = cfg.lighting.mode_brightness.min(100) as u8;
                let off = !kbd.enabled;
                let sync_zones = kbd.sync_zones;
                let auto_color = kbd.auto_color;
                let mode_wmi = self.state.active_mode.to_wmi_byte();
                let mode_key = format!("{mode_wmi:02X}");
                let mode_hex = cfg
                    .lighting
                    .power_mode_colors
                    .iter()
                    .find(|(k, v)| k.eq_ignore_ascii_case(&mode_key) && !v.trim().is_empty())
                    .map(|(_, v)| v.as_str())
                    .or_else(|| preysense_config::themes::default_power_mode_color(mode_wmi))
                    .unwrap_or("#00AEC7");
                let mode_preview_rgb = preysense_ui::theme::Rgba::from_hex(mode_hex)
                    .map(|c| preysense_contracts::LightingRgb::new(c.r, c.g, c.b));
                if let Some(win) = self.windows.keyboard.as_ref() {
                    win.with_view_mut(|v| {
                        v.keyboard_off = off;
                        v.sync_all_zones = sync_zones;
                        v.auto_color = auto_color;
                        v.mode_preview_color = mode_preview_rgb;
                        v.sync_from_lighting_config(&cfg.lighting);
                        v.apply_hardware_brightness_readback(bri);
                        v.mode_brightness_internal = mode_bri;
                        v.mode_brightness_slider
                            .set_value_from_code(f64::from(mode_bri));
                    });
                    self.sync_lighting_brightness_view();
                }
            }
            WindowSurfaceId::Games => {
                if let Some(win) = self.windows.games.as_ref() {
                    let sort = self.state.game_sort;
                    win.with_view_mut(|v| {
                        v.set_sort_order(sort);
                        v.hydrate_from_config_profiles(&cfg.games.profiles);
                        v.set_visible(true);
                    });
                    win.invalidate();
                }
                let missing_ids: Vec<String> = cfg
                    .games
                    .profiles
                    .iter()
                    .filter(|g| resolve_existing_artwork_path(g).is_none())
                    .map(|g| g.id.clone())
                    .collect();
                for id in missing_ids {
                    self.enqueue_artwork_fetch(id, false);
                }
            }
            WindowSurfaceId::QuickGaming => {
                let factory_tau_by_mode = self.resolve_factory_tau_by_mode(&cfg, false);
                let factory_pl_by_mode = self.resolve_factory_pl_by_mode(&cfg, false);
                let gpu_range = self
                    .effective_gpu_cap_range()
                    .map(|(lo, hi)| (lo.max(1) as u32, hi.max(1) as u32));
                let prochot_open_mode = self
                    .game_session
                    .active_profile()
                    .and_then(|g| PowerMode::from_wmi_byte(g.power_mode))
                    .unwrap_or(self.state.active_mode);
                let prochot_ctx = self
                    .current_prochot_status_for_mode(&cfg, prochot_open_mode)
                    .map(|(s, p)| (s, p.effective_celsius));
                if let Some(win) = self.windows.quick_gaming.as_ref() {
                    win.with_view_mut(|v| {
                        v.set_factory_pl(factory_pl_by_mode);
                        v.set_tuning_context(factory_tau_by_mode, gpu_range, prochot_ctx);
                        v.set_available_modes(self.supported_modes.clone());
                        v.hydrate_launcher_from_config_profiles(&cfg.games.profiles);
                    });
                }
                let missing_ids: Vec<String> = cfg
                    .games
                    .profiles
                    .iter()
                    .filter(|g| resolve_existing_artwork_path(g).is_none())
                    .map(|g| g.id.clone())
                    .collect();
                for id in missing_ids {
                    self.enqueue_artwork_fetch(id, false);
                }
            }
            WindowSurfaceId::GameConfig => {
                let reduced = self.reduced_motion;
                let gpu_range = self.effective_gpu_cap_range();
                let current_id = self
                    .windows
                    .game_config
                    .as_ref()
                    .map(|w| w.with_view(|v| v.game_id.clone()));
                let missing_id = if let Some(ref id) = current_id
                    && !id.trim().is_empty()
                {
                    let prof = cfg.games.profiles.iter().find(|g| g.id == *id);
                    let art = prof.and_then(resolve_existing_artwork_path);
                    let needs_fetch = prof.is_some() && art.is_none();
                    let prochot_mode = prof
                        .and_then(|g| PowerMode::from_wmi_byte(g.power_mode))
                        .unwrap_or(self.state.active_mode);
                    let prochot_ctx = self
                        .current_prochot_status_for_mode(&cfg, prochot_mode)
                        .map(|(s, p)| (s, p.effective_celsius));
                    let factory_tau_by_mode = self.resolve_factory_tau_by_mode(&cfg, false);
                    let factory_pl_by_mode = self.resolve_factory_pl_by_mode(&cfg, false);
                    if let Some(win) = self.windows.game_config.as_ref() {
                        win.with_view_mut(|v| {
                            v.set_reduced_motion(reduced);
                            v.set_artwork_cache_active(true);
                            v.set_artwork_path(art);
                            v.set_available_modes(self.supported_modes.clone());
                            v.set_factory_tau(factory_tau_by_mode);
                            v.set_factory_pl(factory_pl_by_mode);
                            v.set_gpu_power_cap_range(
                                gpu_range.map(|(lo, _)| lo.max(1) as u32),
                                gpu_range.map(|(_, hi)| hi.max(1) as u32),
                            );
                            if let Some((status, eff_c)) = prochot_ctx {
                                v.set_thermal_limit_status(status, Some(eff_c));
                            }
                        });
                        win.invalidate();
                    }
                    needs_fetch.then(|| id.clone())
                } else {
                    if let Some(win) = self.windows.game_config.as_ref() {
                        win.with_view_mut(|v| {
                            v.set_reduced_motion(reduced);
                            v.set_artwork_cache_active(true);
                            v.set_available_modes(self.supported_modes.clone());
                            v.set_gpu_power_cap_range(
                                gpu_range.map(|(lo, _)| lo.max(1) as u32),
                                gpu_range.map(|(_, hi)| hi.max(1) as u32),
                            );
                        });
                    }
                    None
                };
                if let Some(id) = missing_id {
                    self.enqueue_artwork_fetch(id, false);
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
                let timeout_s = cfg.lighting.keyboard.backlight_timeout_seconds;
                let custom_colors = cfg.lighting.power_mode_colors.clone();
                let fn_link_devices: Vec<(LightingTargetDevice, bool)> = self
                    .available_lighting_brightness_targets()
                    .into_iter()
                    .filter(|&t| t != LightingBrightnessTarget::Keyboard)
                    .filter_map(|t| {
                        let dev = Self::lighting_target_to_device(t)?;
                        let follows = cfg.hotkeys.lighting.zone_follows_fn(t.config_key());
                        Some((dev, follows))
                    })
                    .collect();
                let ctx = HwViewContext {
                    locale: self.locale,
                    theme: self.resolve_theme(),
                    temperature_unit: self.state.temperature_unit,
                    ..HwViewContext::default()
                };
                if let Some(win) = self.windows.lighting_settings.as_ref() {
                    win.with_view_mut(|v| {
                        let modes = [(0usize, 0x06u8), (1, 0x00), (2, 0x01), (3, 0x04), (4, 0x05)];
                        for (idx, wmi_mode) in modes {
                            let key = format!("{wmi_mode:02X}");
                            let hex = custom_colors
                                .get(&key)
                                .map(String::as_str)
                                .or_else(|| {
                                    preysense_config::themes::default_power_mode_color(wmi_mode)
                                })
                                .unwrap_or("#00AEC7");
                            if let (Some(sw), Some(rgba)) = (
                                v.mode_colors.swatches.get_mut(idx),
                                preysense_ui::theme::Rgba::from_hex(hex),
                            ) {
                                sw.color = rgba;
                            }
                        }
                        let sel = v.mode_colors.selected_index;
                        v.select_mode_swatch(sel);
                        v.timeout_slider.set_value_from_code(f64::from(timeout_s));
                        v.set_fn_link_devices(fn_link_devices);
                        v.sync_locale(&ctx);
                    });
                    win.sync_height_to_content();
                }
            }
            WindowSurfaceId::Metrics => {
                let enabled = self.overlay.is_active();
                let ctx = HwViewContext {
                    locale: self.locale,
                    theme: self.resolve_theme(),
                    temperature_unit: self.state.temperature_unit,
                    ..HwViewContext::default()
                };
                let slots: Vec<crate::views_hw::common::OverlayMetricSlot> = cfg
                    .overlay
                    .slots
                    .iter()
                    .enumerate()
                    .map(|(i, s)| crate::views_hw::common::OverlayMetricSlot {
                        slot_id: (i + 1) as u32,
                        metric_key: overlay_couple_id_for_cpu_metric(&s.cpu_metric),
                        show_graph: s.show_graph,
                        enabled: true,
                    })
                    .collect();
                if let Some(win) = self.windows.metrics.as_ref() {
                    win.with_view_mut(|v| {
                        // Read-only sync: write fields directly so opening never emits write actions.
                        v.overlay_enabled = enabled;
                        if !slots.is_empty() {
                            v.slots = slots;
                        }
                        sync_overlay_settings_view(&mut v.settings, &cfg.overlay, &ctx);
                    });
                    win.sync_height_to_content();
                    win.invalidate();
                }
            }
            _ => {}
        }
    }

    /// Displays the non-activating `ModeToast` confirming a mode change.
    pub fn show_mode_toast(&mut self, mode: PowerMode) {
        let (label, icon) = mode_toast_label_and_icon(mode, self.locale);
        let now = Instant::now();
        let theme = self.resolve_theme();
        let locale = self.locale;
        let reduced_motion = self.reduced_motion;
        if cfg!(not(test)) {
            let host = self
                .mode_toast_layered
                .get_or_insert_with(crate::views::mode_toast::ModeToastLayeredHost::new);
            host.show(mode, label, &theme, locale, reduced_motion, now);
            return;
        }
        if let Some(win) = self.windows.mode_toast.as_ref() {
            win.with_view_mut(|v| v.show_mode(label, icon, now));
        } else {
            let mut view = crate::views::ModeToastView::new();
            view.show_mode(label, icon, now);
            let mut ctx = ViewContext::new(WindowSurfaceId::ModeToast, theme, locale);
            ctx.reduced_motion = reduced_motion;
            self.windows.mode_toast = Some(crate::views::common::NativeViewWindow::new(view, ctx));
        }
        self.open_window(WindowSurfaceId::ModeToast);
        if let Some(win) = self.windows.mode_toast.as_ref() {
            win.sync_height_to_content();
            win.invalidate();
        }
    }

    pub fn mode_toast_deadline(&self) -> Option<Instant> {
        if let Some(host) = self.mode_toast_layered.as_ref() {
            return host.next_deadline(Instant::now());
        }
        self.windows
            .mode_toast
            .as_ref()
            .filter(|w| w.is_visible())
            .and_then(|w| w.with_view(|v| v.next_deadline()))
    }

    /// Lazily constructs, displays, and immediately paints the Dashboard window
    /// without starting hardware/tray/watcher IPC (used for instant first-frame launch).
    fn show_dashboard_surface_only(&mut self) {
        self.focus_loss_hide_deadline = None;
        let rev = self.visibility.dashboard.begin_show();
        self.last_dashboard_vis_rev = rev;
        let theme = self.resolve_theme();
        let locale = self.locale;
        let temp_unit = self.state.temperature_unit;
        let reduced_motion = self.reduced_motion;
        let view_ctx = |s| {
            let mut ctx = ViewContext::new(s, theme.clone(), locale);
            ctx.reduced_motion = reduced_motion;
            ctx
        };
        let hw_ctx = |_s| HwViewContext {
            locale,
            theme: theme.clone(),
            temperature_unit: temp_unit,
            ..HwViewContext::default()
        };
        self.windows.raise_dashboard_and_open_companions(
            &mut self.state.window_coordinator,
            view_ctx,
            hw_ctx,
        );
        self.windows.set_reduced_motion_group2(reduced_motion);
        self.visibility.dashboard.complete_show(rev);
    }

    /// Completes backend demand, live mode, display summary, and telemetry sync
    /// after Dashboard has already been created and painted on screen.
    fn sync_dashboard_after_show(&mut self) {
        let demand = self.sync_telemetry_demand();
        self.sync_live_dashboard_modes_read_only();
        if self.display_refresh_at.is_none() {
            self.request_display_summary();
        }
        self.refresh_telemetry_for_demand(demand);
        self.last_telemetry_poll = Some(Instant::now());
        self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
    }

    fn build_settings_snapshot(
        &self,
        cfg: &preysense_config::schema::PreySenseConfigV5,
    ) -> SettingsSnapshot {
        SettingsSnapshot {
            run_on_startup: self.run_on_startup,
            can_change_run_on_startup: !cfg!(feature = "experimental"),
            start_minimized: cfg.general.start_minimized.unwrap_or(true),
            minimize_to_tray_on_close: cfg.general.minimize_to_tray_on_close.unwrap_or(true),
            update_frequency: cfg.general.update_check_frequency,
            update_available: self.state.update_available,
            lcd_overdrive_available: matches!(
                cfg.display.lcd_overdrive_supported,
                SparseField::Value(true)
            ),
            can_change_lcd_overdrive: matches!(
                cfg.display.lcd_overdrive_supported,
                SparseField::Value(true)
            ),
            lcd_overdrive_enabled: self
                .pending_lcd_overdrive
                .unwrap_or(cfg.display.lcd_overdrive_enabled),
            debug_logging_enabled: cfg.general.debug_logging,
        }
    }

    /// Opens `Settings.Window` immediately without touching the hardware owner thread
    /// so clicks never wait behind an active hardware sample or command.
    fn open_settings_surface_only(&mut self) {
        if self.windows.is_visible(WindowSurfaceId::Settings)
            && self.windows.focus_surface(WindowSurfaceId::Settings)
        {
            return;
        }
        if !self.simulate_mode && !self.startup_query.pending() {
            self.startup_query
                .request_cancellable(self.tray_hwnd_raw, |cancel| {
                    startup_task_cancellable(None, cancel)
                });
        }
        let cfg = self.store.shared_snapshot();
        let snap = self.build_settings_snapshot(&cfg);
        let theme = self.resolve_theme();
        let locale = self.locale;
        let temp_unit = self.state.temperature_unit;
        let reduced_motion = self.reduced_motion;
        let view_ctx = |s| {
            let mut ctx = ViewContext::new(s, theme.clone(), locale);
            ctx.reduced_motion = reduced_motion;
            ctx
        };
        let hw_ctx = |_s| HwViewContext {
            locale,
            theme: theme.clone(),
            temperature_unit: temp_unit,
            ..HwViewContext::default()
        };
        self.windows
            .ensure_settings_slot(snap, view_ctx(WindowSurfaceId::Settings));
        self.windows.open_surface(
            WindowSurfaceId::Settings,
            &mut self.state.window_coordinator,
            view_ctx,
            hw_ctx,
        );
        self.windows.set_reduced_motion_group2(reduced_motion);
        self.settings_hw_sync_pending = true;
    }

    /// Completes hardware-owned probes and telemetry demand updates after Settings
    /// has already opened while the hardware worker was busy.
    fn finish_settings_open_hw_sync(&mut self) {
        if !self.simulate_mode
            && self
                .store
                .read(|cfg| cfg.display.lcd_overdrive_supported.is_absent())
        {
            self.request_lcd_overdrive_probe();
        }
        let _ = self.sync_telemetry_demand();
    }

    /// Lazily constructs and displays the native Direct2D Dashboard window.
    pub fn show_dashboard(&mut self) {
        self.focus_loss_hide_deadline = None;
        let rev = self.visibility.dashboard.begin_show();
        self.last_dashboard_vis_rev = rev;
        self.open_window(WindowSurfaceId::Dashboard);
        self.visibility.dashboard.complete_show(rev);
    }

    /// Toggles Dashboard visibility from a global hotkey (e.g., Predator key):
    /// hides only when visible, non-minimized, not exiting, and PreySense owns
    /// foreground focus; otherwise shows/restores and raises Dashboard to the front.
    pub fn toggle_dashboard(&mut self) {
        let hide_now = self.windows.dashboard.as_ref().is_some_and(|w| {
            w.is_visible()
                && !w.is_exiting()
                && w.hwnd()
                    .is_some_and(|h| !preysense_ui::window::is_window_minimized(h))
                && preysense_ui::window::is_current_process_foreground()
        });
        if hide_now {
            self.hide_dashboard();
        } else {
            self.show_dashboard();
        }
    }

    /// Hides the Dashboard and its active primary subwindow + owned children,
    /// immediately releasing their GPU/Direct2D surfaces.
    pub fn hide_dashboard(&mut self) {
        self.focus_loss_hide_deadline = None;
        let _ = self.visibility.dashboard.begin_hide();
        if self.recording_hotkey.take().is_some() {
            self.pending_capture_cmd = Some(None);
        }
        self.windows
            .hide_dashboard(&mut self.state.window_coordinator);
        self.visibility
            .dashboard
            .complete_hide(self.visibility.dashboard.revision());
        self.sync_fan_window_demand();
    }

    /// Schedules the follow-mode lighting restore after a confirmed mode change and runs it once due.
    pub fn poll_mode_lighting_restore(&mut self, now: Instant) {
        if self.suspended || self.shut_down {
            return;
        }
        let mode = self.state.active_mode;
        match self.mode_lighting_seen.replace(mode) {
            Some(prev) if prev != mode => {
                self.mode_lighting_restore_at =
                    Some(now + ModeKeyLighting::EC_MODE_TRANSITION_DELAY);
            }
            _ => {}
        }
        if self.mode_lighting_restore_at.is_some_and(|dl| now >= dl) {
            self.mode_lighting_restore_at = None;
            self.reapply_saved_mode_lighting(true);
        }
    }

    pub fn poll_focus_loss_hide(&mut self, now: Instant) {
        let Some(dl) = self.focus_loss_hide_deadline else {
            return;
        };
        if now < dl {
            return;
        }
        self.focus_loss_hide_deadline = None;
        if self.simulate_mode
            || self.auto_hide_scope.is_suppressed()
            || self.recording_hotkey.is_some()
            || self.windows.is_visible(WindowSurfaceId::CustomModalDialog)
            || self.windows.is_visible(WindowSurfaceId::GameDiscovery)
            || !self.windows.is_visible(WindowSurfaceId::Dashboard)
            || preysense_ui::window::is_current_process_foreground()
        {
            return;
        }
        if self.visibility.dashboard.should_auto_hide(
            self.last_dashboard_vis_rev,
            Some(false),
            true,
        ) {
            self.hide_dashboard();
        }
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
            TrayEvent::ModeKeyPressed => self.handle_mode_key(),
            TrayEvent::GlobalHotkey(action) | TrayEvent::PredatorChord(action) => {
                if self.recording_hotkey.is_some() {
                    return false;
                }
                match action {
                    HotkeyAction::Dashboard => self.toggle_dashboard(),
                    HotkeyAction::Games => {
                        let surface = WindowSurfaceId::QuickGaming;
                        if self.windows.is_visible(surface) {
                            self.handle_hw_view_action(HwViewAction::CloseWindow(surface));
                        } else {
                            self.open_window(surface);
                        }
                    }
                    HotkeyAction::Overlay => {
                        let _ = self.overlay.toggle();
                        let _ = self.sync_telemetry_demand();
                        self.push_cached_telemetry_to_overlay();
                        self.sync_open_window_snapshots(WindowSurfaceId::Metrics);
                    }
                    HotkeyAction::ModeKey => self.handle_mode_key(),
                    HotkeyAction::LightingBrightness { target, delta } => {
                        if self.store.read(|cfg| cfg.hotkeys.lighting.custom_enabled) {
                            self.apply_lighting_brightness_step(target, delta, false);
                        }
                    }
                    other => {
                        if let Some(raw) = other.power_mode()
                            && let Some(mode) = power_mode_from_u8(raw)
                        {
                            self.request_manual_mode(mode, self.live_mode_power_source());
                        }
                    }
                }
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
            TrayEvent::DisplayChanged => self.display_changed(Instant::now()),
            TrayEvent::PowerStatusChanged if self.suspended => return false,
            TrayEvent::PowerStatusChanged => {
                let raw_source = self.raw_power_source();
                if raw_source == PowerSourceKind::Battery {
                    self.ac_inlet = AcInletState::Unknown;
                    self.usb_c_pd_active = false;
                    self.usb_c_pd_watts = None;
                } else if raw_source == PowerSourceKind::Ac {
                    // Only reset to Unknown when leaving Battery/Unknown; keep confirmed Barrel/PD
                    // while re-probing on AC->AC notifications to avoid a spurious Unknown bounce.
                    if self.last_power_source_for_mode != PowerSourceKind::Ac
                        && !self.usb_c_pd_active
                    {
                        self.ac_inlet = AcInletState::Unknown;
                    }
                    self.request_power_inlet_probe();
                }
                let live_source = self.mode_power_source_for(raw_source);
                if live_source == self.last_power_source_for_mode
                    && raw_source == self.state.power_source
                {
                    return false;
                }
                if self.simulate_mode {
                    self.state.power_source = raw_source;
                }
                self.reconcile_power_source_mode(live_source);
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
                    .mode_settings
                    .as_ref()
                    .is_some_and(|w| w.is_visible())
                {
                    self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
                }
                if self
                    .windows
                    .battery
                    .as_ref()
                    .is_some_and(|w| w.is_visible())
                {
                    self.refresh_battery_calibration_cache();
                    self.refresh_battery_ec_cache();
                    self.trigger_battery_details_refresh(Instant::now());
                    self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                }
            }
            TrayEvent::HidDeviceChanged { arrived } => {
                preysense_gpu::power_gate::invalidate_native_nvidia_power_cache();
                let kind = if arrived {
                    DeviceChangeKind::Arrived
                } else {
                    DeviceChangeKind::Removed
                };
                self.hid_arrival.notify_kind(kind);
                if arrived {
                    self.notify_lighting_device_arrived(Instant::now());
                    if let HardwareBackendSlot::Production { runtime, .. } = &self.backend {
                        runtime
                            .transport_health()
                            .clear_unavailable(TransportDomain::Hid);
                    }
                    if self.windows.is_visible(WindowSurfaceId::Keyboard)
                        && !self.simulate_mode
                        && let Some(host) = self.ensure_lighting_host()
                    {
                        let _ = host.request_discovery();
                    }
                }
            }
            TrayEvent::BrightnessDelta(delta) => {
                if delta != 0 {
                    let dir = delta.signum() as i8;
                    self.step_fn_keyboard_brightness(dir);
                    self.apply_lighting_brightness_step(
                        LightingBrightnessTarget::Linked,
                        dir,
                        true,
                    );
                }
            }
            TrayEvent::ShortcutCaptured(shortcut) => {
                self.pending_capture_cmd = Some(None);
                if let Some((action, predator_chord)) = self.recording_hotkey.take()
                    && let Some(win) = self.windows.hotkeys.as_ref()
                {
                    let follow_up = win.with_view_mut(|v| {
                        if v.is_recording_for(action, predator_chord) {
                            v.apply_captured_key(action, predator_chord, shortcut)
                        } else {
                            None
                        }
                    });
                    win.invalidate();
                    if let Some(next_action) = follow_up {
                        return self.handle_view_action(next_action);
                    }
                }
            }
            TrayEvent::DisplaySessionStatus(value @ (0 | 1)) => {
                let was_off = self.display_off;
                self.display_off = value == 0;
                if let Some(host) = &self.lighting_host {
                    host.set_display_off(self.display_off || self.suspended);
                }
                if was_off && !self.display_off && !self.suspended {
                    self.clear_software_idle_dim_and_reset_activity();
                }
            }
            TrayEvent::SessionUnlocked => {
                if !self.suspended && !self.shut_down {
                    self.clear_software_idle_dim_and_reset_activity();
                    self.begin_unlock_lighting_restore(Instant::now());
                }
            }
            TrayEvent::TaskbarCreated | TrayEvent::DisplaySessionStatus(_) => {}
        }
        false
    }

    /// Routes a `ViewAction` from any open Group-1 window through `AppState` and backend.
    pub fn handle_view_action(&mut self, action: ViewAction) -> bool {
        if self.trace_actions {
            self.log
                .logger()
                .info(&format!("[TRACE] ViewAction: {action:?}"));
        }
        if matches!(
            action,
            ViewAction::AssignHotkey { .. }
                | ViewAction::AssignPredatorKey { .. }
                | ViewAction::ClearHotkey(_)
                | ViewAction::ResetHotkeysToDefault
        ) && self.recording_hotkey.take().is_some()
        {
            self.pending_capture_cmd = Some(None);
        }
        match action {
            ViewAction::CloseWindow(WindowSurfaceId::Dashboard) => {
                self.hide_dashboard();
            }
            ViewAction::CloseWindow(id) => {
                if id == WindowSurfaceId::Hotkeys && self.recording_hotkey.take().is_some() {
                    self.pending_capture_cmd = Some(None);
                }
                self.windows
                    .close_surface(id, &mut self.state.window_coordinator);
                if matches!(
                    id,
                    WindowSurfaceId::ModeSettings
                        | WindowSurfaceId::FanCurve
                        | WindowSurfaceId::NativeEcStageEditor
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
                self.request_manual_mode(mode, self.live_mode_power_source());
            }
            ViewAction::SetGpuMuxMode(tile) => {
                self.request_gpu_mode_tile(tile);
            }
            ViewAction::SelectDisplay(id) => {
                if self.refresh_confirm_deadline.is_some() {
                    self.revert_pending_refresh_rate();
                }
                if !self.simulate_mode
                    && !self
                        .display_summary
                        .as_ref()
                        .is_some_and(|s| s.target(&id).is_some())
                {
                    return false;
                }
                self.selected_display_id = id;
                self.accepted_refresh_rate_hz = None;
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
            ViewAction::SelectRefreshRateHz(_) if self.gpu_switch_in_progress() => {}
            ViewAction::SelectRefreshRateHz(hz) => {
                if self.refresh_confirm_deadline.is_some() {
                    return false;
                }
                let (monitor, prev) = if self.simulate_mode {
                    (
                        self.selected_display_id.clone(),
                        self.accepted_refresh_rate_hz.unwrap_or(240),
                    )
                } else {
                    let Some(target) = self
                        .display_summary
                        .as_ref()
                        .and_then(|s| s.target(&self.selected_display_id))
                    else {
                        return false;
                    };
                    if crate::services::display_platform::manual_write_block(target)
                        != preysense_core::display::DisplayWriteBlock::None
                        || !target.compatible_rates.contains(&hz)
                        || target.current_rate == hz
                    {
                        return false;
                    }
                    let Some(binding) = target.binding.as_ref() else {
                        return false;
                    };
                    (binding.monitor_path.clone(), target.current_rate)
                };
                if !self.write_display_refresh(monitor.clone(), hz, prev) {
                    return false;
                }
                if self.selected_display_id == crate::services::display_platform::INTERNAL_DISPLAY_ID
                {
                    self.auto_refresh_retry_pending = false;
                    self.auto_refresh_retry_at = None;
                }
                self.preview_monitor = Some(monitor);
                self.previous_refresh_rate_hz = Some(prev);
                self.state.pending_refresh_rate_hz = Some(hz);
                if self.simulate_mode {
                    self.refresh_confirm_deadline =
                        Some(Instant::now() + REFRESH_CONFIRM_TIMEOUT);
                    self.open_refresh_rate_confirm_dialog();
                }
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
            ViewAction::SetRunOnStartup(enabled) => {
                if self.simulate_mode {
                    self.run_on_startup = enabled;
                    self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                } else {
                    if !self.startup_query_is_write {
                        self.run_on_startup_rollback = Some(self.run_on_startup);
                    }
                    self.startup_query_is_write = true;
                    self.startup_query_gen = self.startup_query_gen.wrapping_add(1);
                    self.run_on_startup = enabled;
                    self.startup_query
                        .request_cancellable(self.tray_hwnd_raw, move |cancel| {
                            startup_task_cancellable(Some(enabled), cancel)
                        });
                    self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                }
            }
            ViewAction::SetAcDefaultMode(mode) => {
                self.set_default_mode(PowerSourceKind::Ac, mode);
            }
            ViewAction::SetBatteryDefaultMode(mode) => {
                self.set_default_mode(PowerSourceKind::Battery, mode);
            }
            ViewAction::SetAdapterPowerLimitPreset(preset_idx) => {
                self.handle_adapter_power_limit_preset(preset_idx);
            }
            ViewAction::SetLcdOverdrive(enabled) => {
                self.lcd_overdrive_gen = self.lcd_overdrive_gen.wrapping_add(1);
                let revision = self.lcd_overdrive_gen;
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
                    self.pending_lcd_overdrive = Some(enabled);
                    let id = RequestId(self.next_request_id);
                    self.next_request_id = self.next_request_id.wrapping_add(1);
                    self.battery_write_rx.push(runtime.transaction(move |rt| {
                        let resp = rt.handle_command(CommandEnvelope {
                            request_id: id,
                            expected_generation: Some(rt.coordinator().state().generation),
                            supersede_key: Some("lcd_od".into()),
                            command: HardwareCommand::SetLcdOverdrive(enabled),
                        });
                        let res = match resp.outcome {
                            CommandOutcome::Applied | CommandOutcome::NoOp => {
                                Ok(ControlWriteOutcome::Done)
                            }
                            CommandOutcome::Unsupported => Ok(ControlWriteOutcome::Unsupported),
                            other => Err(format!("{other:?}")),
                        };
                        (BatteryWriteKind::LcdOverdrive { enabled, revision }, res)
                    }));
                } else {
                    match self
                        .send_command(HardwareCommand::SetLcdOverdrive(enabled), Some("lcd_od"))
                    {
                        Some(CommandOutcome::Applied | CommandOutcome::NoOp) => {
                            let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                                cfg.display.lcd_overdrive_enabled = enabled;
                                cfg.display.lcd_overdrive_supported = SparseField::Value(true);
                            });
                        }
                        Some(CommandOutcome::Unsupported) => {
                            let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                                cfg.display.lcd_overdrive_supported = SparseField::Value(false);
                            });
                        }
                        _ => {}
                    }
                    self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                }
            }
            ViewAction::StartBatteryCalibration | ViewAction::StopBatteryCalibration => {
                let start = matches!(action, ViewAction::StartBatteryCalibration);
                use preysense_i18n::StringKey;
                let tr = |key| preysense_i18n::get(self.locale, key).to_owned();
                let spec = CustomModalSpec {
                    kind: ModalKind::Confirm,
                    subtitle: tr(if start {
                        StringKey::Battery_Calibration_Start
                    } else {
                        StringKey::Battery_Calibration_Stop
                    }),
                    message: tr(if start {
                        StringKey::Battery_Calibration_Confirm
                    } else {
                        StringKey::Battery_Calibration_ConfirmStop
                    }),
                    confirm_label: Some(tr(if start {
                        StringKey::Battery_Calibration_Start
                    } else {
                        StringKey::Battery_Calibration_Stop
                    })),
                    secondary_label: None,
                    show_cancel: true,
                    is_destructive: !start,
                    ..CustomModalSpec::default()
                };
                self.show_custom_modal(
                    ActiveModalKind::BatteryCalibrationConfirm { start },
                    spec,
                );
            }
            ViewAction::SetTemperatureUnit(unit) => {
                self.state.temperature_unit = unit;
                self.persist_state();
                self.refresh_open_contexts();
                self.overlay.refresh_appearance();
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                if self.windows.is_visible(WindowSurfaceId::Battery) {
                    self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                }
            }
            ViewAction::SetApplicationTheme(theme) => {
                self.state.theme = theme;
                self.tray_appearance_dirty = true;
                self.persist_state();
                self.refresh_open_contexts();
                self.overlay.refresh_appearance();
                self.sync_open_window_snapshots(WindowSurfaceId::Personalization);
            }
            ViewAction::SetGlassAccentHex(hex) => {
                if preysense_config::themes::is_rgb_hex(&hex) {
                    let upper = hex.to_ascii_uppercase();
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        if upper == "#00AEC7" {
                            cfg.general.accent_mode = AccentColorMode::ThemeDefault;
                            cfg.general.custom_accent_color = upper;
                        } else {
                            cfg.general.accent_mode = AccentColorMode::Custom;
                            cfg.general.custom_accent_color = upper;
                        }
                    });
                    self.refresh_open_contexts();
                    self.sync_open_window_snapshots(WindowSurfaceId::Personalization);
                }
            }
            ViewAction::SetLanguage(locale) => {
                self.locale = locale;
                self.tray_appearance_dirty = true;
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
                self.charge_limit_gen = self.charge_limit_gen.wrapping_add(1);
                let revision = self.charge_limit_gen;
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
                    self.pending_charge_limit = Some(enabled);
                    self.battery_write_rx.push(runtime.transaction(move |rt| {
                        let res = rt
                            .set_battery_charge_limit(enabled)
                            .map_err(|e| e.to_string())
                            .and_then(|applied| {
                                if applied == enabled {
                                    Ok(ControlWriteOutcome::Done)
                                } else {
                                    Err("Battery charge limit readback mismatch.".to_owned())
                                }
                            });
                        (BatteryWriteKind::ChargeLimit { enabled, revision }, res)
                    }));
                } else {
                    self.pending_charge_limit = None;
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        cfg.battery.charge_limit_enabled = enabled;
                    });
                    self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                    self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                }
            }
            ViewAction::SetUsbChargingCutoff(percent) => {
                let snapped = snap_usb_cutoff(percent);
                self.usb_cutoff_gen = self.usb_cutoff_gen.wrapping_add(1);
                let revision = self.usb_cutoff_gen;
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
                    self.pending_usb_cutoff = Some(snapped as u8);
                    self.battery_write_rx.push(runtime.transaction(move |rt| {
                        let res = rt
                            .set_usb_power_off_charging_cutoff(snapped as u8)
                            .map_err(|e| e.to_string())
                            .and_then(|after| {
                                if after == snapped as u8 {
                                    Ok(ControlWriteOutcome::Done)
                                } else {
                                    Err(format!(
                                        "USB Power-Off Charging readback mismatch: expected {snapped}%, got {after}%."
                                    ))
                                }
                            });
                        (BatteryWriteKind::UsbCutoff { snapped, revision }, res)
                    }));
                } else {
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        cfg.battery.usb_power_off_charging_cutoff_percent = snapped;
                    });
                    self.sync_open_window_snapshots(WindowSurfaceId::Settings);
                    self.sync_open_window_snapshots(WindowSurfaceId::Battery);
                }
            }
            action @ (ViewAction::SetUpdateCheckFrequency(_)
            | ViewAction::CheckForUpdates
            | ViewAction::UpdateCheckNow
            | ViewAction::UpdateRetry
            | ViewAction::UpdateDownload
            | ViewAction::UpdateInstallAndRestart
            | ViewAction::UpdateCancel
            | ViewAction::UpdateLater
            | ViewAction::UpdateSkipVersion(_)) => {
                self.handle_update_action(&action);
            }
            ViewAction::SetAutoRefreshRate(enabled) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.display.auto_refresh_rate = enabled;
                });
                if enabled {
                    let source = self.live_mode_power_source();
                    if source == PowerSourceKind::Battery {
                        self.apply_auto_refresh_rate_for_source(source);
                    }
                } else {
                    self.auto_refresh_retry_pending = false;
                    self.auto_refresh_retry_at = None;
                }
                self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
            }
            ViewAction::ApplyCustomTheme(palette) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.custom_theme = Some(palette);
                    cfg.general.theme = ApplicationTheme::Custom;
                });
                self.state.theme = ApplicationTheme::Custom;
                self.tray_appearance_dirty = true;
                self.refresh_open_contexts();
                self.overlay.refresh_appearance();
                self.sync_open_window_snapshots(WindowSurfaceId::Personalization);
            }
            ViewAction::ResetCustomTheme => {
                let default_theme = preysense_config::themes::DEFAULT_APPLICATION_THEME;
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.custom_theme = None;
                    if cfg.general.theme == ApplicationTheme::Custom {
                        cfg.general.theme = default_theme;
                    }
                });
                if self.state.theme == ApplicationTheme::Custom {
                    self.state.theme = default_theme;
                    self.tray_appearance_dirty = true;
                }
                self.refresh_open_contexts();
                self.overlay.refresh_appearance();
                self.sync_open_window_snapshots(WindowSurfaceId::Personalization);
            }
            ViewAction::ResetConfigToDefaults => {
                if self.game_session.is_active() {
                    let _ = self.restore_active_game_session();
                }
                if let Err(err) = self.store.set_steam_grid_db_api_key(None) {
                    self.log
                        .logger()
                        .warn(&format!("Failed to clear stored API key on reset: {err}"));
                }
                if let Err(err) = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let calibration = std::mem::take(&mut cfg.calibration);
                    let proc_snapshot = cfg.session.processor_policy_snapshot.take();
                    *cfg = preysense_config::schema::PreySenseConfigV5::default();
                    cfg.calibration = calibration;
                    cfg.session.processor_policy_snapshot = proc_snapshot;
                }) {
                    self.log
                        .logger()
                        .warn(&format!("Failed to reset configuration to defaults: {err}"));
                }
                self.pending_charge_limit = None;
                self.pending_usb_cutoff = None;
                self.pending_lcd_overdrive = None;
                self.pending_boot_animation = None;
                self.pending_cool_boost = None;
                self.pending_battery_calibration = None;
                if !self.simulate_mode {
                    if !self.startup_query_is_write {
                        self.run_on_startup_rollback = Some(self.run_on_startup);
                    }
                    self.run_on_startup = false;
                    self.startup_query_is_write = true;
                    self.startup_query
                        .request_cancellable(self.tray_hwnd_raw, |cancel| {
                            startup_task_cancellable(Some(false), cancel)
                        });
                } else {
                    self.run_on_startup = false;
                }
                let cfg = self.store.shared_snapshot();
                apply_config_to_app_state(&cfg, &mut self.state);
                self.log.set_debug_enabled(cfg.general.debug_logging);
                self.reduced_motion = false;
                self.pending_gpu_cap = None;
                self.gpu_cap_rx = None;
                self.gpu_cap_gen = self.gpu_cap_gen.wrapping_add(1);
                self.cancel_game_pl1_verify();
                self.mode_policy = None;
                self.mode_policy_rx = None;
                self.session_policy_gen = self.session_policy_gen.wrapping_add(1);
                self.policy_write_gen
                    .store(self.session_policy_gen, Ordering::Release);
                self.locale = parse_locale(&cfg.general.language);
                self.pending_hotkey = None;
                self.hotkeys_dirty = true;
                self.built_in_watcher_dirty = true;
                self.sync_game_watcher_lifecycle();
                self.clear_artwork_cache_in_views();
                self.overlay.refresh_full_config();
                self.overlay.sync_running_state();
                let _ = self.sync_telemetry_demand();
                self.refresh_open_contexts();
                if let Some(host) = self.lighting_host.as_ref() {
                    host.configure_backlight_timeout(0);
                }
                self.request_lcd_overdrive_probe();
                for surface in [
                    WindowSurfaceId::Dashboard,
                    WindowSurfaceId::Settings,
                    WindowSurfaceId::Personalization,
                    WindowSurfaceId::Hotkeys,
                    WindowSurfaceId::Battery,
                    WindowSurfaceId::ModeSettings,
                    WindowSurfaceId::TuningSettings,
                    WindowSurfaceId::FanCurve,
                    WindowSurfaceId::Metrics,
                    WindowSurfaceId::Keyboard,
                    WindowSurfaceId::LightingSettings,
                    WindowSurfaceId::Games,
                    WindowSurfaceId::QuickGaming,
                    WindowSurfaceId::Diagnostics,
                    WindowSurfaceId::Update,
                ] {
                    if self.windows.is_visible(surface) {
                        self.sync_open_window_snapshots(surface);
                    }
                }
            }
            ViewAction::BeginHotkeyCapture {
                action,
                predator_chord,
            } => {
                self.recording_hotkey = Some((action, predator_chord));
                self.pending_capture_cmd = Some(Some(predator_chord));
            }
            ViewAction::CancelHotkeyCapture => {
                self.recording_hotkey = None;
                self.pending_capture_cmd = Some(None);
            }
            ViewAction::ClearHotkey(action) => {
                if self.pending_hotkey.is_some_and(|(target, _)| target == action) {
                    self.pending_hotkey = None;
                }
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
                        HotkeyAction::LightingBrightness { target, delta } => {
                            let increase = delta > 0;
                            if target == LightingBrightnessTarget::Linked {
                                if increase {
                                    cfg.hotkeys.lighting.linked.increase = SparseField::Absent;
                                } else {
                                    cfg.hotkeys.lighting.linked.decrease = SparseField::Absent;
                                }
                            } else {
                                cfg.hotkeys.lighting.set_device_shortcut(
                                    target.config_key(),
                                    increase,
                                    SparseField::Absent,
                                );
                            }
                        }
                    });
                self.hotkeys_dirty = true;
                self.sync_open_window_snapshots(WindowSurfaceId::Hotkeys);
            }
            ViewAction::AssignHotkey { action, shortcut } => {
                if self.simulate_mode {
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        Self::assign_shortcut(&mut cfg.hotkeys, action, shortcut);
                    });
                    self.sync_open_window_snapshots(WindowSurfaceId::Hotkeys);
                } else {
                    self.pending_hotkey = Some((action, shortcut));
                }
                self.hotkeys_dirty = true;
            }
            ViewAction::AssignPredatorKey {
                action,
                virtual_key,
            } => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let prev = predator_bindings_from_config(cfg);
                    if let Some(updated) =
                        crate::hotkey_capture::reassign_predator_key(prev, action, virtual_key)
                    {
                        let pk = &mut cfg.hotkeys.predator_keys;
                        pk.games = updated.games;
                        pk.overlay = updated.overlay;
                        pk.eco = updated.eco;
                        pk.quiet = updated.quiet;
                        pk.balanced = updated.balanced;
                        pk.performance = updated.performance;
                        pk.turbo = updated.turbo;
                    }
                    cfg.hotkeys.normalize();
                });
                self.hotkeys_dirty = true;
                self.sync_open_window_snapshots(WindowSurfaceId::Hotkeys);
            }
            ViewAction::SetModeKeyBehavior(behavior) => {
                self.mode_key_previous_mode = None;
                let mapped = mode_key_behavior_to_config(behavior);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.general.mode_key_behavior = mapped;
                });
                self.sync_open_window_snapshots(WindowSurfaceId::Hotkeys);
            }
            ViewAction::ResetHotkeysToDefault => {
                self.pending_hotkey = None;
                self.mode_key_previous_mode = None;
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.hotkeys = Default::default();
                    cfg.general.mode_key_behavior = ModeKeyBehaviorConfig::Cycle;
                });
                self.hotkeys_dirty = true;
                self.sync_open_window_snapshots(WindowSurfaceId::Hotkeys);
            }
            ViewAction::ModalConfirm => {
                if self.active_modal == ActiveModalKind::RefreshRateConfirm {
                    self.keep_pending_refresh_rate();
                } else if self.active_modal == ActiveModalKind::ClearLogsConfirm {
                    self.active_modal = ActiveModalKind::Generic;
                    self.log.logger().clear();
                    self.windows.close_surface(
                        WindowSurfaceId::CustomModalDialog,
                        &mut self.state.window_coordinator,
                    );
                    self.sync_open_window_snapshots(WindowSurfaceId::Diagnostics);
                } else if let ActiveModalKind::BatteryCalibrationConfirm { start } =
                    self.active_modal
                {
                    self.active_modal = ActiveModalKind::Generic;
                    self.windows.close_surface(
                        WindowSurfaceId::CustomModalDialog,
                        &mut self.state.window_coordinator,
                    );
                    self.execute_battery_calibration(start);
                } else if let ActiveModalKind::GpuModeRebootConfirm(tile) = self.active_modal {
                    self.active_modal = ActiveModalKind::Generic;
                    self.windows.close_surface(
                        WindowSurfaceId::CustomModalDialog,
                        &mut self.state.window_coordinator,
                    );
                    // Production restarts from the worker report once the BIOS MUX is staged.
                    let outcome = self.apply_confirmed_bios_mode_tile(tile);
                    if matches!(outcome, Some(CommandOutcome::Applied)) {
                        self.restart_to_apply_gpu_mode();
                    }
                } else if self.active_modal == ActiveModalKind::IgpuOnlyConfirm {
                    self.active_modal = ActiveModalKind::Generic;
                    self.windows.close_surface(
                        WindowSurfaceId::CustomModalDialog,
                        &mut self.state.window_coordinator,
                    );
                    let _ = self.apply_gpu_mode_tile(GpuModeTile::IgpuOnly);
                } else if let ActiveModalKind::AdapterPowerLimitConfirm { watts } =
                    self.active_modal
                {
                    self.active_modal = ActiveModalKind::Generic;
                    self.windows.close_surface(
                        WindowSurfaceId::CustomModalDialog,
                        &mut self.state.window_coordinator,
                    );
                    self.submit_adapter_power_limit_preset(watts, true);
                } else {
                    self.windows.close_surface(
                        WindowSurfaceId::CustomModalDialog,
                        &mut self.state.window_coordinator,
                    );
                }
            }
            ViewAction::ModalSecondary => {
                if self.active_modal == ActiveModalKind::RefreshRateConfirm {
                    self.revert_pending_refresh_rate();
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
                    self.active_modal = ActiveModalKind::Generic;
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
            ViewAction::SetBootAnimationAndSound(enabled) => {
                // Firmware readback is authoritative: never duplicate in preysense.json.
                self.boot_animation_rx = None;
                self.boot_animation_gen = self.boot_animation_gen.wrapping_add(1);
                let revision = self.boot_animation_gen;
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
                    self.pending_boot_animation = Some(enabled);
                    self.battery_write_rx.push(runtime.transaction(move |rt| {
                        let (actual, cap) = match rt.set_boot_animation_and_sound(enabled) {
                            Ok(actual) => (Some(actual), RuntimeCapabilityState::Available),
                            Err(HardwareBackendError::TemporarilyUnavailable(_)) => {
                                (None, RuntimeCapabilityState::TemporarilyInaccessible)
                            }
                            Err(_) => (None, RuntimeCapabilityState::Unavailable),
                        };
                        (
                            BatteryWriteKind::BootAnimation { revision },
                            Ok(ControlWriteOutcome::BootAnim {
                                enabled: actual,
                                cap,
                            }),
                        )
                    }));
                    if let Some(win) = self.windows.personalization.as_ref() {
                        win.with_view_mut(|v| {
                            v.set_boot_animation_state(
                                Some(enabled),
                                v.snapshot.boot_animation_capability,
                            );
                        });
                        win.invalidate();
                    }
                } else if let Some(win) = self.windows.personalization.as_ref() {
                    win.with_view_mut(|v| {
                        v.set_boot_animation_state(None, RuntimeCapabilityState::Unavailable);
                    });
                }
            }
            ViewAction::ChooseCustomBootLogo => {
                let boot_on = self
                    .windows
                    .personalization
                    .as_ref()
                    .and_then(|w| w.with_view(|v| v.snapshot.boot_animation_enabled));
                if let Some(path) = {
                    let _guard = self.auto_hide_scope.enter();
                    self.backend
                        .with_picker(self.suspended, pick_boot_logo_file)
                } {
                    match apply_custom_boot_logo_file(&path, boot_on) {
                        Ok(info) => {
                            self.boot_query.invalidate();
                            let applied_path = probe_boot_logo_capability()
                                .esp_oem_dir
                                .map(|dir| dir.join(info.format.target_file_name()))
                                .or(Some(path));
                            if let Some(win) = self.windows.personalization.as_ref() {
                                win.with_view_mut(|v| {
                                    v.snapshot.boot_logo_format =
                                        Some(info.format.label().to_owned());
                                    v.snapshot.boot_logo_path = applied_path;
                                    v.snapshot.boot_logo_status =
                                        Some("Restart to apply".to_owned());
                                });
                                win.invalidate();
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
                    self.boot_query.invalidate();
                    // Re-send raw firmware `0x06` byte off the UI thread to match
                    // PredatorSense 5.2.109's `bootSound.setData(l)` reset sync.
                    self.boot_animation_rx = None;
                    self.boot_animation_gen = self.boot_animation_gen.wrapping_add(1);
                    let revision = self.boot_animation_gen;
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
                        self.battery_write_rx.push(runtime.transaction(move |rt| {
                            let (actual, cap) = match rt.resync_boot_animation_and_sound() {
                                Ok(actual) => (Some(actual), RuntimeCapabilityState::Available),
                                Err(HardwareBackendError::TemporarilyUnavailable(_)) => {
                                    (None, RuntimeCapabilityState::TemporarilyInaccessible)
                                }
                                Err(_) => (None, RuntimeCapabilityState::Unavailable),
                            };
                            (
                                BatteryWriteKind::BootAnimation { revision },
                                Ok(ControlWriteOutcome::BootAnim {
                                    enabled: actual,
                                    cap,
                                }),
                            )
                        }));
                    }
                    if let Some(win) = self.windows.personalization.as_ref() {
                        win.with_view_mut(|v| {
                            v.snapshot.boot_logo_format = None;
                            v.snapshot.boot_logo_path = None;
                            v.snapshot.boot_logo_status = Some("Restart to apply".to_owned());
                        });
                        win.invalidate();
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
            ViewAction::GenerateDiagnosticsReport => {
                self.sync_open_window_snapshots(WindowSurfaceId::Diagnostics);
                let md = self.sanitized_diagnostics_markdown();
                let out_path = if self.simulate_mode {
                    Some(
                        self.log
                            .active_log_path()
                            .with_file_name("preysense-diagnostics.md"),
                    )
                } else {
                    let _guard = self.auto_hide_scope.enter();
                    self.backend.with_picker(self.suspended, || {
                        pick_win32_file(
                            "Save Diagnostics Report\0",
                            "Markdown Report (*.md)\0*.md\0Text Report (*.txt)\0*.txt\0\0",
                            "md\0",
                            "preysense-diagnostics.md",
                            true,
                        )
                    })
                };
                if let Some(out_path) = out_path {
                    if let Err(err) = std::fs::write(&out_path, md) {
                        self.log
                            .logger()
                            .warn(&format!("Failed to export diagnostics report: {err}"));
                    } else {
                        self.log
                            .logger()
                            .info("Exported sanitized diagnostics report");
                    }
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
                use preysense_i18n::StringKey;
                let tr = |key| preysense_i18n::get(self.locale, key).to_owned();
                let spec = CustomModalSpec {
                    kind: ModalKind::Confirm,
                    subtitle: tr(StringKey::Clear_Logs),
                    message: tr(StringKey::Clear_all_log_files_question),
                    confirm_label: Some(tr(StringKey::Clear)),
                    secondary_label: None,
                    show_cancel: true,
                    is_destructive: true,
                    ..CustomModalSpec::default()
                };
                self.show_custom_modal(ActiveModalKind::ClearLogsConfirm, spec);
            }
            ViewAction::ToggleDiagnosticsSection(sec) => {
                let next = !self.state.diagnostics_expansion.is_expanded(sec);
                self.state.diagnostics_expansion.set_expanded(sec, next);
                if let Some(win) = self.windows.diagnostics.as_ref() {
                    win.sync_height_to_content();
                }
            }
        }
        false
    }

    fn sync_overlay_windows(&mut self) {
        self.sync_open_window_snapshots(WindowSurfaceId::Metrics);
        self.sync_open_window_snapshots(WindowSurfaceId::Metrics);
    }

    fn refresh_overlay_metrics(&mut self) {
        self.overlay.refresh_full_config();
        let _ = self.sync_telemetry_demand();
        self.sync_overlay_windows();
    }

    fn edit_overlay_appearance(&mut self, edit: impl FnOnce(&mut ConfigOverlayPreferences)) {
        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
            edit(&mut cfg.overlay);
            record_active_overlay_override(&mut cfg.overlay);
        });
        self.overlay.refresh_full_config();
        self.sync_overlay_windows();
    }

    fn reject_tuning_save(&self, mode: PowerMode, reason: &str) {
        self.log.logger().error(reason);
        if let Some(win) = self.windows.mode_settings.as_ref() {
            win.with_view_mut(|view| view.reject_save(mode));
            win.invalidate();
        }
    }

    fn flush_due_settings(&self, now: Instant) {
        let result = self.store.flush_if_due(now);
        if let Err(err) = &result {
            self.log
                .logger()
                .error(&format!("Failed to persist preysense.json: {err}"));
        }
        if let Some(win) = self.windows.mode_settings.as_ref()
            && win.with_view_mut(|view| {
                view.update_save_feedback(|| self.store.persisted_revision(), result.is_err(), now)
            })
        {
            win.invalidate();
        }
    }

    /// Routes an `HwViewAction` from any open Group-2 window through `AppState` and backend.
    pub fn handle_hw_view_action(&mut self, action: HwViewAction) {
        if self.trace_actions {
            if matches!(
                action,
                HwViewAction::SaveGameConfig { .. }
                    | HwViewAction::SaveQuickTuningProfile(_)
                    | HwViewAction::ApplyQuickTuningSession(_)
            ) {
                self.log.logger().info("[TRACE] Game profile action");
            } else if matches!(action, HwViewAction::UpdateSteamGridDbApiKey(_)) {
                self.log
                    .logger()
                    .info("[TRACE] HwViewAction: UpdateSteamGridDbApiKey(<redacted>)");
            } else {
                self.log
                    .logger()
                    .info(&format!("[TRACE] HwViewAction: {action:?}"));
            }
        }
        match action {
            HwViewAction::CloseWindow(id) => {
                self.windows
                    .close_surface(id, &mut self.state.window_coordinator);
                if matches!(
                    id,
                    WindowSurfaceId::ModeSettings
                        | WindowSurfaceId::FanCurve
                        | WindowSurfaceId::NativeEcStageEditor
                ) {
                    self.sync_fan_window_demand();
                } else {
                    let _ = self.sync_telemetry_demand();
                }
            }
            HwViewAction::OpenWindow(id) => {
                self.open_window(id);
            }
            HwViewAction::WindowActivated(active) => {
                if active {
                    self.focus_loss_hide_deadline = None;
                    self.visibility.dashboard.record_foreground(Some(true));
                } else if !self.simulate_mode
                    && !self.auto_hide_scope.is_suppressed()
                    && self.windows.is_visible(WindowSurfaceId::Dashboard)
                {
                    self.focus_loss_hide_deadline =
                        Some(Instant::now() + Duration::from_millis(120));
                }
            }
            HwViewAction::OpenGameConfig(id) => {
                let profile = self
                    .store
                    .shared_snapshot()
                    .games
                    .profiles
                    .iter()
                    .find(|g| g.id == id)
                    .cloned();
                self.open_window(WindowSurfaceId::GameConfig);
                let mut missing_art_id = None;
                if let Some(g) = profile {
                    let resolved_art = resolve_existing_artwork_path(&g);
                    if resolved_art.is_none() {
                        missing_art_id = Some(g.id.clone());
                    }
                    let game_id = g.id.clone();
                    let draft = game_draft(g);
                    let cfg = self.store.shared_snapshot();
                    let reduced = self.reduced_motion;
                    let gpu_range = self.effective_gpu_cap_range();
                    let prochot_ctx = self
                        .current_prochot_status_for_mode(&cfg, draft.power_mode)
                        .map(|(s, p)| (s, p.effective_celsius));
                    let factory_tau_by_mode = self.resolve_factory_tau_by_mode(&cfg, false);
                    let factory_pl_by_mode = self.resolve_factory_pl_by_mode(&cfg, false);
                    if let Some(win) = self.windows.game_config.as_ref() {
                        win.with_view_mut(|v| {
                            v.set_reduced_motion(reduced);
                            v.hydrate_game(game_id, draft);
                            v.set_factory_tau(factory_tau_by_mode);
                            v.set_factory_pl(factory_pl_by_mode);
                            v.set_gpu_power_cap_range(
                                gpu_range.map(|(lo, _)| lo.max(1) as u32),
                                gpu_range.map(|(_, hi)| hi.max(1) as u32),
                            );
                            if let Some((status, eff_c)) = prochot_ctx {
                                v.set_thermal_limit_status(status, Some(eff_c));
                            }
                            v.set_artwork_cache_active(true);
                            v.set_artwork_path(resolved_art);
                        });
                        win.sync_height_to_content();
                        win.invalidate();
                    }
                }
                if let Some(missing_id) = missing_art_id {
                    self.enqueue_artwork_fetch(missing_id, false);
                }
            }
            HwViewAction::OpenGameDiscovery(store) => {
                let saved_dirs = self.store.shared_snapshot().games.scan_directories.clone();
                self.open_window(WindowSurfaceId::GameDiscovery);
                if let Some(win) = self.windows.game_discovery.as_ref() {
                    win.with_view_mut(|v| v.open_for_store_with_directories(store, &saved_dirs));
                    win.sync_height_to_content();
                    win.invalidate();
                }
                if store == Some(CoreGameStorePlatform::Standalone) {
                    if !saved_dirs.is_empty() {
                        self.start_background_directory_scan(saved_dirs);
                    }
                } else {
                    self.start_background_store_discovery(store);
                }
            }
            HwViewAction::OpenNativeEcStageEditor => {
                self.open_window(WindowSurfaceId::NativeEcStageEditor);
            }
            HwViewAction::SelectPerformanceMode(mode) => {
                self.tuning_selected_mode = (mode != self.state.active_mode).then_some(mode);
                self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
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
                tau_seconds,
                apply_cpu_thermal_limit,
                cpu_thermal_limit_celsius,
                apply_cpu_processor_policy,
                p_core_max_mhz,
                e_core_max_mhz,
                apply_gpu_limits,
                gpu_power_cap_watts,
            } => {
                let key = mode_config_key(mode);
                let pl1_clamped = pl1_watts.and_then(|v| u32::try_from(v).ok()).map(|w| {
                    w.clamp(
                        preysense_defs::USER_POWER_LIMIT_MIN_WATTS,
                        preysense_defs::USER_POWER_LIMIT_MAX_WATTS,
                    )
                });
                let pl2_clamped = pl2_watts.and_then(|v| u32::try_from(v).ok()).map(|w| {
                    w.clamp(
                        preysense_defs::USER_POWER_LIMIT_MIN_WATTS,
                        preysense_defs::USER_POWER_LIMIT_MAX_WATTS,
                    )
                });
                let tau_s = tau_seconds;
                let thermal_c = apply_cpu_thermal_limit
                    .then_some(cpu_thermal_limit_celsius)
                    .flatten()
                    .and_then(|c| u32::try_from(c.clamp(50, 125)).ok());
                if let Err(err) = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let t = &mut cfg.profiles.mode_mut(key).tuning;
                    t.apply_windows_power_mode = apply_windows_power_mode;
                    if apply_windows_power_mode {
                        t.windows_power_mode =
                            SparseOverride::Value(windows_power_mode_from_u8(windows_power_mode));
                    }
                    t.apply_cpu_boost = apply_cpu_boost;
                    t.cpu_boost_mode =
                        cpu_boost_mode.map_or(SparseOverride::Inherit, SparseOverride::Value);
                    t.apply_cpu_limits = apply_cpu_limits;
                    t.cpu_pl1_watts =
                        pl1_clamped.map_or(SparseOverride::Inherit, SparseOverride::Value);
                    t.cpu_pl2_watts =
                        pl2_clamped.map_or(SparseOverride::Inherit, SparseOverride::Value);
                    t.tau_seconds = tau_s.map_or(SparseOverride::Inherit, SparseOverride::Value);
                    t.apply_cpu_thermal_limit = apply_cpu_thermal_limit;
                    t.cpu_thermal_limit_celsius =
                        thermal_c.map_or(SparseOverride::Inherit, SparseOverride::Value);
                    t.apply_cpu_processor_policy = apply_cpu_processor_policy;
                    t.cpu_p_core_max_frequency_mhz =
                        p_core_max_mhz.map_or(SparseOverride::Inherit, SparseOverride::Value);
                    t.cpu_e_core_max_frequency_mhz =
                        e_core_max_mhz.map_or(SparseOverride::Inherit, SparseOverride::Value);
                    t.apply_gpu_limits = apply_gpu_limits;
                    t.gpu_power_cap_watts = gpu_power_cap_watts
                        .map(|w| w.max(5))
                        .map_or(SparseOverride::Inherit, SparseOverride::Value);
                }) {
                    self.reject_tuning_save(mode, &format!("Failed to save tuning profile: {err}"));
                    return;
                }
                if mode == self.state.active_mode {
                    if self.game_session.is_active() {
                        if let Some(tuning) = self.current_game_tuning() {
                            let _ = self.apply_session_tuning(tuning, false);
                        }
                    } else {
                        self.apply_saved_mode_tuning(mode);
                    }
                }
            }
            HwViewAction::ResetTuningProfile(mode) => {
                let key = mode_config_key(mode);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.mode_mut(key).tuning = ModeTuningProfile::default();
                });
                self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
                if mode == self.state.active_mode {
                    if self.game_session.is_active() {
                        if let Some(tuning) = self.current_game_tuning() {
                            let _ = self.apply_session_tuning(tuning, false);
                        }
                    } else {
                        self.apply_saved_mode_tuning(mode);
                    }
                }
            }
            HwViewAction::SetIntelEpoOwnership(enabled) => {
                if enabled {
                    self.apply_intel_epo_override();
                } else {
                    self.restore_intel_epo_override();
                }
            }
            HwViewAction::SetBatteryDefaultMode(mode) => {
                self.set_default_mode(PowerSourceKind::Battery, mode);
            }
            HwViewAction::SetAdapterPowerLimitPreset(preset_idx) => {
                self.handle_adapter_power_limit_preset(preset_idx);
            }
            HwViewAction::SetGpuPowerCapWatts(watts) => {
                self.request_gpu_cap(watts);
            }
            HwViewAction::SetGpuModeTile(tile) => {
                self.request_gpu_mode_tile(tile);
            }
            HwViewAction::CommitCpuThermalLimit {
                enabled,
                target_celsius,
                reset,
            } => {
                let target_mode = self.tuning_selected_mode.unwrap_or(self.state.active_mode);
                let mode_key = mode_config_key(target_mode);
                let eff_enabled = enabled && !reset;
                let eff_target = if reset { None } else { target_celsius };
                let target_override = if eff_enabled {
                    eff_target
                        .and_then(|c| u32::try_from(c).ok())
                        .map(preysense_config::schema::SparseOverride::Value)
                        .unwrap_or(preysense_config::schema::SparseOverride::Inherit)
                } else {
                    preysense_config::schema::SparseOverride::Inherit
                };
                // Save per-mode override immediately so switching modes picks it up cleanly.
                let (previously_enabled, mut baseline) = self.store.read(|cfg| {
                    let s = cfg.profiles.cpu_thermal_limit.as_ref();
                    (
                        cfg.profiles.mode(mode_key).tuning.apply_cpu_thermal_limit,
                        s.and_then(|s| s.baseline.clone()),
                    )
                });
                let mut baseline_to_persist = None;
                if eff_enabled {
                    let captured_baseline = (!previously_enabled)
                        .then_some(self.tuning_probe.thermal)
                        .flatten()
                        .and_then(|p| {
                            let hw_key = match &self.backend {
                                HardwareBackendSlot::Production { runtime, .. } => runtime
                                    .coordinator()
                                    .backend()
                                    .cpu_thermal_limit_hardware_key()
                                    .unwrap_or_default(),
                                HardwareBackendSlot::Simulator(_) => "sim".to_owned(),
                            };
                            if hw_key.is_empty() {
                                return None;
                            }
                            let mode_factory_c = self
                                .cached_factory_limits
                                .as_ref()
                                .and_then(|fl| {
                                    fl.factory_prochot_celsius(mode_key, p.tj_max_celsius)
                                })
                                .unwrap_or(p.factory_celsius);
                            Some(preysense_config::schema::CpuThermalLimitBaseline {
                                hardware_key: hw_key,
                                tj_max_celsius: p.tj_max_celsius,
                                offset_celsius: (p.tj_max_celsius - mode_factory_c).max(0),
                            })
                        });
                    let matches_captured = |saved: &preysense_config::schema::CpuThermalLimitBaseline,
                                            captured: &preysense_config::schema::CpuThermalLimitBaseline| {
                        !saved.hardware_key.is_empty()
                            && saved.hardware_key == captured.hardware_key
                            && saved.tj_max_celsius == captured.tj_max_celsius
                    };
                    let effective_baseline = match (baseline.as_ref(), captured_baseline.as_ref()) {
                        (Some(saved), Some(captured)) if matches_captured(saved, captured) => {
                            Some(saved.clone())
                        }
                        (_, Some(captured)) => Some(captured.clone()),
                        (Some(saved), None) => Some(saved.clone()),
                        (None, None) => None,
                    };
                    if effective_baseline != baseline {
                        baseline_to_persist.clone_from(&effective_baseline);
                    }
                    baseline = effective_baseline;
                }
                // Editing a non-active mode persists the per-mode override without mutating live MSR 0x1A2.
                if target_mode != self.state.active_mode {
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        if let Some(base) = baseline_to_persist.clone() {
                            let entry = cfg.profiles.cpu_thermal_limit.get_or_insert(
                                preysense_config::schema::CpuThermalLimitSettings {
                                    enabled: false,
                                    target_celsius: None,
                                    baseline: None,
                                    restore_pending: false,
                                },
                            );
                            entry.baseline = Some(base);
                            entry.restore_pending = false;
                        }
                        let t = &mut cfg.profiles.mode_mut(mode_key).tuning;
                        t.apply_cpu_thermal_limit = eff_enabled;
                        t.cpu_thermal_limit_celsius = target_override;
                    });
                    self.sync_open_thermal_limit_snapshots();
                    return;
                }
                self.cpu_thermal_limit_gen = self.cpu_thermal_limit_gen.wrapping_add(1);
                let revision = self.cpu_thermal_limit_gen;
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
                    let store_for_worker = Arc::clone(&self.store);
                    let persisted = baseline.as_ref().map(|b| {
                        preysense_core::hardware_runtime::PersistedProchotBaseline {
                            hardware_key: b.hardware_key.clone(),
                            tj_max_celsius: b.tj_max_celsius,
                            offset_celsius: b.offset_celsius,
                        }
                    });
                    let mode_factory_override = self
                        .cached_factory_limits
                        .as_ref()
                        .zip(self.tuning_probe.thermal)
                        .and_then(|(fl, p)| {
                            fl.factory_prochot_celsius(mode_key, p.tj_max_celsius)
                                .and_then(|fc| u8::try_from(fc).ok())
                        });
                    let id = RequestId(self.next_request_id);
                    self.next_request_id = self.next_request_id.wrapping_add(1);
                    let target_u8 = if eff_enabled {
                        eff_target.and_then(|v| u8::try_from(v).ok())
                    } else {
                        mode_factory_override
                    };
                    self.battery_write_rx.push(runtime.transaction(move |rt| {
                        if let Some(base) = baseline_to_persist {
                            let persist_res = store_for_worker
                                .mark_dirty_update(Instant::now(), |cfg| {
                                    let entry = cfg.profiles.cpu_thermal_limit.get_or_insert(
                                        preysense_config::schema::CpuThermalLimitSettings {
                                            enabled: false,
                                            target_celsius: None,
                                            baseline: None,
                                            restore_pending: false,
                                        },
                                    );
                                    entry.baseline = Some(base.clone());
                                    entry.restore_pending = false;
                                })
                                .and_then(|()| store_for_worker.flush().map(|_| ()));
                            if let Err(err) = persist_res {
                                return (
                                    BatteryWriteKind::CpuThermalLimit {
                                        mode: target_mode,
                                        enabled: eff_enabled,
                                        target_celsius: eff_target,
                                        reset,
                                        persist: true,
                                        revision,
                                    },
                                    Err(format!("Failed to persist PROCHOT baseline: {err}")),
                                );
                            }
                        }
                        rt.set_persisted_cpu_thermal_limit_baseline(persisted.clone());
                        let outcome = if eff_enabled && previously_enabled {
                            if let Some(target_c) = target_u8 {
                                rt.reapply_cpu_thermal_limit_with_baseline(
                                    id,
                                    rt.coordinator().state().generation,
                                    target_c,
                                    persisted.as_ref(),
                                )
                                .outcome
                            } else {
                                CommandOutcome::Rejected
                            }
                        } else if !eff_enabled && let Some(factory_c) = target_u8 {
                            rt.reapply_cpu_thermal_limit_with_baseline(
                                id,
                                rt.coordinator().state().generation,
                                factory_c,
                                persisted.as_ref(),
                            )
                            .outcome
                        } else {
                            rt.handle_command(CommandEnvelope {
                                request_id: id,
                                expected_generation: Some(rt.coordinator().state().generation),
                                supersede_key: Some("cpu_thermal_limit".into()),
                                command: HardwareCommand::SetCpuThermalLimit {
                                    enabled: eff_enabled,
                                    target_celsius: target_u8,
                                },
                            })
                            .outcome
                        };
                        let res = if matches!(
                            outcome,
                            CommandOutcome::Applied | CommandOutcome::NoOp
                        ) {
                            Ok(ControlWriteOutcome::Done)
                        } else {
                            Err(format!("{outcome:?}"))
                        };
                        (
                            BatteryWriteKind::CpuThermalLimit {
                                mode: target_mode,
                                enabled: eff_enabled,
                                target_celsius: eff_target,
                                reset,
                                persist: true,
                                revision,
                            },
                            res,
                        )
                    }));
                } else {
                    if let Some(base) = baseline_to_persist {
                        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                            let entry = cfg.profiles.cpu_thermal_limit.get_or_insert(
                                preysense_config::schema::CpuThermalLimitSettings {
                                    enabled: false,
                                    target_celsius: None,
                                    baseline: None,
                                    restore_pending: false,
                                },
                            );
                            entry.baseline = Some(base.clone());
                            entry.restore_pending = false;
                        });
                    }
                    let outcome = self.send_command(
                        HardwareCommand::SetCpuThermalLimit {
                            enabled: eff_enabled,
                            target_celsius: eff_target.and_then(|v| u8::try_from(v).ok()),
                        },
                        Some("cpu_thermal_limit"),
                    );
                    if matches!(
                        outcome,
                        Some(CommandOutcome::Applied | CommandOutcome::NoOp)
                    ) {
                        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                            let t = &mut cfg.profiles.mode_mut(mode_key).tuning;
                            t.apply_cpu_thermal_limit = eff_enabled;
                            t.cpu_thermal_limit_celsius = target_override;
                        });
                    } else {
                        self.log.logger().warn(&format!(
                            "CPU thermal limit commit did not succeed (mode={mode_key}, enabled={eff_enabled}, reset={reset}, outcome={outcome:?})."
                        ));
                    }
                    self.request_tuning_probe();
                    self.sync_open_thermal_limit_snapshots();
                }
            }
            HwViewAction::SelectFanMode(mode) => {
                if self.refresh_stale_tuning_workspace() {
                    self.log
                        .logger()
                        .warn("Ignored fan mode selection from a stale tuning workspace.");
                    return;
                }
                let target_mode = self.tuning_selected_mode.unwrap_or(self.state.active_mode);
                if mode == preysense_contracts::FanControlMode::Custom {
                    let (_, method, _, profile, _, _) =
                        self.build_active_fan_profile_spec(target_mode);
                    let has_curve_authority = match &self.backend {
                        HardwareBackendSlot::Production { runtime, .. } => {
                            runtime.has_complete_custom_fan_authority()
                        }
                        HardwareBackendSlot::Simulator(_) => false,
                    };
                    let has_saved_curve = match method {
                        preysense_contracts::FanControlMethod::Software => {
                            !profile.software_cooling_points.is_empty()
                        }
                        preysense_contracts::FanControlMethod::NativeEc => profile
                            .native_stages
                            .as_ref()
                            .is_some_and(|s| !s.is_empty()),
                    };
                    if has_curve_authority && !has_saved_curve {
                        // Do not persist or attempt to apply an empty Custom curve when the user
                        // just switched to the Custom tab; SaveFanProfile commits once saved.
                        return;
                    }
                }
                let key = mode_config_key(target_mode);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.mode_mut(key).fan.control_mode = mode;
                });
                if target_mode == self.state.active_mode {
                    self.apply_active_fan_profile();
                }
            }
            HwViewAction::SelectFanMethod(method) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.custom_method = method;
                });
                let active_is_custom = self.store.read(|cfg| {
                    cfg.profiles
                        .mode(mode_config_key(self.state.active_mode))
                        .fan
                        .control_mode
                        == preysense_contracts::FanControlMode::Custom
                });
                if active_is_custom && self.session_fan_override().is_none() {
                    let (_, _, _, profile, _, _) =
                        self.build_active_fan_profile_spec(self.state.active_mode);
                    let has_curve_authority = match &self.backend {
                        HardwareBackendSlot::Production { runtime, .. } => {
                            runtime.has_complete_custom_fan_authority()
                        }
                        HardwareBackendSlot::Simulator(_) => false,
                    };
                    let has_saved_curve = match method {
                        preysense_contracts::FanControlMethod::Software => {
                            !profile.software_cooling_points.is_empty()
                        }
                        preysense_contracts::FanControlMethod::NativeEc => profile
                            .native_stages
                            .as_ref()
                            .is_some_and(|s| !s.is_empty()),
                    };
                    if has_curve_authority && !has_saved_curve {
                        // Do not disarm into a guaranteed "no curve points configured" error when
                        // switching methods before a curve is saved for the new method; hand fans
                        // safely back to OEM Auto until the user saves a curve.
                        self.disarm_software_fan_loop();
                        self.send_command(
                            HardwareCommand::Fan(FanCommand::SetMode(
                                preysense_contracts::FanControlMode::Auto,
                            )),
                            Some("fan_mode"),
                        );
                        let _ = self.sync_telemetry_demand();
                    } else {
                        self.apply_active_fan_profile();
                    }
                } else {
                    self.sync_effective_software_fan_curve();
                }
                self.sync_open_window_snapshots(WindowSurfaceId::FanCurve);
                if self.windows.is_visible(WindowSurfaceId::TuningSettings) {
                    self.sync_open_window_snapshots(WindowSurfaceId::TuningSettings);
                }
            }
            HwViewAction::SetCoolBoost(enabled) => {
                self.cool_boost_gen = self.cool_boost_gen.wrapping_add(1);
                let revision = self.cool_boost_gen;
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
                    self.pending_cool_boost = Some(enabled);
                    let id = RequestId(self.next_request_id);
                    self.next_request_id = self.next_request_id.wrapping_add(1);
                    self.battery_write_rx.push(runtime.transaction(move |rt| {
                        let resp = rt.handle_command(CommandEnvelope {
                            request_id: id,
                            expected_generation: Some(rt.coordinator().state().generation),
                            supersede_key: Some("cool_boost".into()),
                            command: HardwareCommand::Fan(FanCommand::SetCoolBoost(enabled)),
                        });
                        let res = if matches!(
                            resp.outcome,
                            CommandOutcome::Applied | CommandOutcome::NoOp
                        ) {
                            Ok(ControlWriteOutcome::Done)
                        } else {
                            Err(format!("{:?}", resp.outcome))
                        };
                        (BatteryWriteKind::CoolBoost { enabled, revision }, res)
                    }));
                } else {
                    self.pending_cool_boost = None;
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        cfg.profiles.cool_boost_enabled = SparseField::Value(enabled);
                    });
                    self.send_command(
                        HardwareCommand::Fan(FanCommand::SetCoolBoost(enabled)),
                        Some("cool_boost"),
                    );
                }
            }
            HwViewAction::SetFanHysteresis(c) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.hysteresis_celsius = u32::from(c.min(126));
                });
                self.sync_effective_software_fan_curve();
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
                self.sync_effective_software_fan_curve();
            }
            HwViewAction::SaveFanProfile {
                mode,
                fan_mode,
                method,
                cpu_boost_pct,
                gpu_boost_pct,
                mut cpu_curve,
                mut gpu_curve,
                native_stages,
                hysteresis_c,
                response_level,
            } => {
                let key = mode_config_key(mode);
                let resp = match response_level {
                    0 => SoftwareFanResponseMode::Fast,
                    2 => SoftwareFanResponseMode::Smooth,
                    _ => SoftwareFanResponseMode::Balanced,
                };
                let mut native_stages = native_stages;
                if fan_mode == preysense_contracts::FanControlMode::Custom
                    && method == preysense_contracts::FanControlMethod::NativeEc
                    && native_stages.is_none()
                    && self
                        .store
                        .read(|cfg| cfg.profiles.mode(key).fan.native_stages.is_none())
                {
                    let (fallback_stages, needs_stages) = match &self.backend {
                        HardwareBackendSlot::Production { runtime, .. } => {
                            let packed = runtime.factory_fan_table(mode).and_then(|(table, _)| {
                                if !table.layout.is_live_write_supported() {
                                    return None;
                                }
                                let rows: Vec<V4NativeEcStage> = table.stages
                                    [..table.layout.writable_record_count.min(table.stages.len())]
                                    .iter()
                                    .map(|s| V4NativeEcStage {
                                        cpu_rise_c: s.cpu_rise_c,
                                        cpu_fall_c: s.cpu_fall_c,
                                        gpu_rise_c: s.gpu_rise_c,
                                        gpu_fall_c: s.gpu_fall_c,
                                        cpu_target_rpm: s.cpu_target_rpm,
                                        gpu_target_rpm: s.gpu_target_rpm,
                                        transition_counter: s.transition_counter_raw,
                                        filter_enabled: s.filter_flag_raw == 1,
                                    })
                                    .collect();
                                (!rows.is_empty()).then(|| Box::new(pack_native_stages(&rows, None, None)))
                            });
                            (packed, runtime.has_complete_custom_fan_authority())
                        }
                        HardwareBackendSlot::Simulator(_) => (None, false),
                    };
                    if let Some(table) = fallback_stages {
                        native_stages = Some(table);
                    } else if needs_stages {
                        self.reject_tuning_save(
                            mode,
                            "No firmware fan table available for Custom mode",
                        );
                        return;
                    }
                }
                let saved_firmware = native_stages.is_some();
                let (rom_boost_curve, factory_boost_table) = match &self.backend {
                    HardwareBackendSlot::Production { runtime, .. } => {
                        let factory = runtime.factory_fan_table(mode).and_then(|(t, c)| {
                            (t.layout.uses_factory_boost() && !c.absolute_rpm_supported)
                                .then_some(t)
                        });
                        let rom = runtime.rom_fan_curve(mode);
                        (rom, factory)
                    }
                    HardwareBackendSlot::Simulator(_) => (None, None),
                };
                let mut anchors = None;
                if method == preysense_contracts::FanControlMethod::Software
                    && cpu_curve.len() != gpu_curve.len()
                {
                    if cpu_curve.is_empty() || gpu_curve.is_empty() {
                        self.reject_tuning_save(mode, "Cannot save a fan curve with a missing fan");
                        return;
                    }
                    let count = cpu_curve.len().max(gpu_curve.len());
                    let gpu = gpu_curve.len() < cpu_curve.len();
                    let shorter = if gpu { &mut gpu_curve } else { &mut cpu_curve };
                    let temps: Vec<_> = shorter.iter().map(|p| p.0).collect();
                    anchors = Some(serde_json::json!([gpu, temps]));
                    crate::views_hw::fan_curve::pair_software_stages(shorter, count);
                }
                let packed = (fan_mode == preysense_contracts::FanControlMode::Custom
                    && method == preysense_contracts::FanControlMethod::Software
                    && !cpu_curve.is_empty())
                .then(|| {
                    use preysense_core::fans::types::FanBoostReference as _;
                    let pts: Vec<V4SoftwareCoolingPoint> = cpu_curve
                        .iter()
                        .zip(&gpu_curve)
                        .map(|(&(cpu_t, cpu_rpm), &(gpu_t, gpu_rpm))| {
                            if let Some(ref rom) = rom_boost_curve {
                                let cpu_boost =
                                    rom.estimate_boost_percent_at_temp(cpu_t, cpu_rpm, false);
                                let gpu_boost =
                                    rom.estimate_boost_percent_at_temp(gpu_t, gpu_rpm, true);
                                V4SoftwareCoolingPoint {
                                    cpu_temp_c: cpu_t.clamp(0, 125) as u16,
                                    gpu_temp_c: gpu_t.clamp(0, 125) as u16,
                                    cooling_percent: cpu_boost.clamp(0, 100) as u16,
                                    gpu_cooling_percent: Some(gpu_boost.clamp(0, 100) as u16),
                                    cpu_target_rpm: None,
                                    gpu_target_rpm: None,
                                }
                            } else if let Some(ref factory) = factory_boost_table {
                                let cpu_boost =
                                    factory.estimate_boost_percent_at_temp(cpu_t, cpu_rpm, false);
                                let gpu_boost =
                                    factory.estimate_boost_percent_at_temp(gpu_t, gpu_rpm, true);
                                V4SoftwareCoolingPoint {
                                    cpu_temp_c: cpu_t.clamp(0, 125) as u16,
                                    gpu_temp_c: gpu_t.clamp(0, 125) as u16,
                                    cooling_percent: cpu_boost.clamp(0, 100) as u16,
                                    gpu_cooling_percent: Some(gpu_boost.clamp(0, 100) as u16),
                                    cpu_target_rpm: None,
                                    gpu_target_rpm: None,
                                }
                            } else {
                                V4SoftwareCoolingPoint {
                                    cpu_temp_c: cpu_t.clamp(0, 125) as u16,
                                    gpu_temp_c: gpu_t.clamp(0, 125) as u16,
                                    cooling_percent: 0,
                                    gpu_cooling_percent: None,
                                    cpu_target_rpm: Some(cpu_rpm.max(0) as u16),
                                    gpu_target_rpm: Some(gpu_rpm.max(0) as u16),
                                }
                            }
                        })
                        .collect();
                    pack_software_curve(&pts)
                })
                .transpose();
                let Ok(packed) = packed else {
                    self.reject_tuning_save(mode, "Failed to pack software fan curve");
                    return;
                };
                if let Err(err) = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    if mode == self.state.active_mode {
                        cfg.profiles.custom_method = method;
                        cfg.profiles.hysteresis_celsius = u32::from(hysteresis_c.min(126));
                        cfg.profiles.software_response_mode = resp;
                    }
                    let fan = &mut cfg.profiles.mode_mut(key).fan;
                    fan.control_mode = fan_mode;
                    if fan_mode == preysense_contracts::FanControlMode::Custom
                        && cpu_curve.is_empty()
                        && gpu_curve.is_empty()
                    {
                        fan.wmi_cpu_boost_percent =
                            SparseOverride::Value(u32::from(cpu_boost_pct.min(100)));
                        fan.wmi_gpu_boost_percent =
                            SparseOverride::Value(u32::from(gpu_boost_pct.min(100)));
                    }
                    if method == preysense_contracts::FanControlMethod::NativeEc
                        && fan_mode == preysense_contracts::FanControlMode::Custom
                        && let Some(table) = native_stages
                    {
                        fan.native_stages = Some(*table);
                    }
                    if let Some(table) = packed {
                        fan.software_curve = Some(table);
                        fan.software_curve_anchors = anchors;
                    }
                }) {
                    self.reject_tuning_save(mode, &format!("Failed to save fan profile: {err}"));
                    return;
                }
                if saved_firmware && let Some(win) = self.windows.mode_settings.as_ref() {
                    self.store.read(|cfg| {
                        win.with_view_mut(|v| {
                            if v.selected_mode() == mode && v.fans.fan_method == method {
                                v.fans.reload_firmware(&cfg.profiles.mode(key).fan);
                            }
                        })
                    });
                }
                if mode == self.state.active_mode {
                    self.apply_active_fan_profile();
                }
            }
            HwViewAction::ResetFanProfile(mode) => {
                let key = mode_config_key(mode);
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.mode_mut(key).fan = Default::default();
                });
                if mode != self.state.active_mode {
                    if let Some(win) = self.windows.mode_settings.as_ref() {
                        win.with_view_mut(|v| {
                            if v.selected_mode() == mode {
                                v.fans.reset_to_factory_defaults();
                            }
                        });
                    }
                    self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
                    return;
                }
                self.disarm_software_fan_loop();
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
                    let id = RequestId(self.next_request_id);
                    self.next_request_id = self.next_request_id.wrapping_add(1);
                    self.battery_write_rx.push(runtime.transaction(move |rt| {
                        let resp = rt.handle_command(CommandEnvelope {
                            request_id: id,
                            expected_generation: Some(rt.coordinator().state().generation),
                            supersede_key: Some("fan_mode".into()),
                            command: HardwareCommand::Fan(FanCommand::RestoreFactory),
                        });
                        let res = if matches!(
                            resp.outcome,
                            CommandOutcome::Applied | CommandOutcome::NoOp
                        ) {
                            Ok(ControlWriteOutcome::Done)
                        } else {
                            Err(format!("{:?}", resp.outcome))
                        };
                        (BatteryWriteKind::ResetFanProfile, res)
                    }));
                    if let Some(win) = self.windows.mode_settings.as_ref() {
                        win.with_view_mut(|v| v.fans.reset_to_factory_defaults());
                    }
                    self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
                } else {
                    self.send_command(
                        HardwareCommand::Fan(FanCommand::RestoreFactory),
                        Some("fan_mode"),
                    );
                    let _ = self.sync_telemetry_demand();
                    if let Some(win) = self.windows.mode_settings.as_ref() {
                        win.with_view_mut(|v| v.fans.reset_to_factory_defaults());
                    }
                    self.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
                }
            }
            HwViewAction::SaveNativeEcStages {
                stages,
                custom_cpu_ceiling_rpm,
                custom_gpu_ceiling_rpm,
            } => {
                let target_mode = self.tuning_selected_mode.unwrap_or(self.state.active_mode);
                let qualified = self
                    .windows
                    .native_ec_stage_editor
                    .as_ref()
                    .is_some_and(|w| {
                        w.with_view(|v| {
                            v.has_qualified_table() && v.source_mode == Some(target_mode)
                                && v.layout.is_some_and(|l| stages.len() == l.writable_record_count)
                        })
                    });
                if !qualified {
                    self.log.logger().warn(
                        "Ignored native EC stage save without a matching firmware table.",
                    );
                    return;
                }
                let key = mode_config_key(target_mode);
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
                let Some(win) = self.windows.mode_settings.as_ref() else {
                    return;
                };
                if !win.with_view(|v| {
                    v.selected_mode() == target_mode && v.fans.accepts_firmware_table(&packed)
                }) {
                    self.log
                        .logger()
                        .warn("Rejected invalid or stale fan stage edits.");
                    return;
                }
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.profiles.mode_mut(key).fan.native_stages = Some(packed);
                });
                self.store.read(|cfg| {
                    win.with_view_mut(|v| v.fans.reload_firmware(&cfg.profiles.mode(key).fan));
                });
                win.invalidate();
                let should_apply = self.store.read(|cfg| {
                    cfg.profiles.mode(key).fan.control_mode
                        == preysense_contracts::FanControlMode::Custom
                        && cfg.profiles.custom_method
                            == preysense_contracts::FanControlMethod::NativeEc
                });
                if target_mode == self.state.active_mode && should_apply {
                    self.apply_active_fan_profile();
                }
            }
            HwViewAction::SetOverlayEnabled(enabled) => {
                if enabled {
                    let _ = self.overlay.start();
                    if let Some(code) = self.overlay.take_last_etw_error() {
                        self.log.logger().warn(&format!(
                            "ETW FPS monitor failed to start (Win32 error 0x{code:X}); verify elevated privileges."
                        ));
                    }
                } else {
                    self.overlay.stop();
                }
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.enabled = enabled;
                });
                let _ = self.sync_telemetry_demand();
                if enabled {
                    self.push_cached_telemetry_to_overlay();
                }
                self.sync_open_window_snapshots(WindowSurfaceId::Metrics);
            }
            HwViewAction::SetOverlayTheme(theme) => {
                self.state.overlay_appearance.theme = theme;
                self.edit_overlay_appearance(|overlay| {
                    overlay.theme = theme;
                });
            }
            HwViewAction::SetOverlayScale(scale) => {
                self.edit_overlay_appearance(|overlay| {
                    overlay.scale_percent = u32::from(scale.clamp(50, 200));
                });
            }
            HwViewAction::SetOverlayOpacity(opacity) => {
                self.edit_overlay_appearance(|overlay| {
                    overlay.background_opacity_percent = u32::from(opacity.min(100));
                    overlay.studio_opacity_percent = None;
                });
            }
            HwViewAction::SetOverlayTextOpacity(opacity) => {
                self.edit_overlay_appearance(|overlay| {
                    overlay.text_opacity_percent = u32::from(opacity.min(100));
                });
            }
            HwViewAction::SetOverlayPositionOffset { x, y } => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.position_offset_x = x;
                    cfg.overlay.position_offset_y = y;
                });
                self.overlay.set_position_offset(x, y);
                self.sync_overlay_windows();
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
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    record_active_overlay_override(&mut cfg.overlay);
                });
                self.sync_overlay_windows();
            }
            HwViewAction::SetOverlayOrientation(orient) => {
                let mapped = match orient {
                    OverlayOrientation::Horizontal => ConfigOverlayOrientation::Horizontal,
                    OverlayOrientation::Vertical => ConfigOverlayOrientation::Vertical,
                };
                self.edit_overlay_appearance(|overlay| {
                    overlay.orientation = mapped;
                });
            }
            HwViewAction::SetOverlayShowFps(show) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.show_fps = show;
                    record_active_overlay_override(&mut cfg.overlay);
                });
                self.refresh_overlay_metrics();
            }
            HwViewAction::SetOverlaySlots(slots) => {
                let mapped: Vec<ConfigOverlaySlot> = slots
                    .into_iter()
                    .filter(|s| s.enabled)
                    .enumerate()
                    .map(|(idx, s)| {
                        let key = s.metric_key.as_str();
                        let (cpu_metric, gpu_metric) = preysense_overlay::ALL_METRIC_COUPLES
                            .iter()
                            .find(|c| c.id == key || c.cpu_metric == key || c.gpu_metric == key)
                            .map_or_else(
                                || (s.metric_key.clone(), s.metric_key),
                                |c| (c.cpu_metric.to_owned(), c.gpu_metric.to_owned()),
                            );
                        ConfigOverlaySlot {
                            row: Some(0),
                            column: Some(idx as i32),
                            cpu_metric,
                            gpu_metric,
                            show_graph: s.show_graph,
                        }
                    })
                    .collect();
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.overlay.slots = mapped;
                    cfg.overlay.normalize_slots();
                    record_active_overlay_override(&mut cfg.overlay);
                });
                self.refresh_overlay_metrics();
            }
            HwViewAction::MoveOverlaySlot { index, delta } => {
                let mut changed = false;
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let len = cfg.overlay.slots.len();
                    if index < len
                        && let Some(target) = index.checked_add_signed(delta)
                        && target < len
                        && target != index
                    {
                        cfg.overlay.slots.swap(index, target);
                        cfg.overlay.normalize_slots();
                        record_active_overlay_override(&mut cfg.overlay);
                        changed = true;
                    }
                });
                if changed {
                    self.refresh_overlay_metrics();
                }
            }
            HwViewAction::ToggleOverlaySlotGraph { index, show } => {
                let mut changed = false;
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    if let Some(slot) = cfg.overlay.slots.get_mut(index) {
                        slot.show_graph = show;
                        record_active_overlay_override(&mut cfg.overlay);
                        changed = true;
                    }
                });
                if changed {
                    self.refresh_overlay_metrics();
                }
            }
            HwViewAction::ApplyOverlayDesignPreset(preset) => {
                let mut next_theme = self.state.overlay_appearance.theme;
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    record_active_overlay_override(&mut cfg.overlay);
                    let id = preset.spec().id.to_owned();
                    let saved_opacity = cfg.overlay.background_opacity_percent;
                    let saved_ov = cfg.overlay.preset_overrides.get(&id).cloned();
                    cfg.overlay.active_preset = Some(id);
                    preset.apply_with_override(&mut cfg.overlay, saved_ov.as_ref(), saved_opacity);
                    cfg.overlay.normalize_slots();
                    next_theme = cfg.overlay.theme;
                });
                self.state.overlay_appearance.theme = next_theme;
                self.refresh_overlay_metrics();
            }
            HwViewAction::ApplyCustomOverlayPreset(custom_id) => {
                let studio = if let Some(id) = custom_id.strip_prefix(preysense_overlay::STUDIO_PRESET_PREFIX) {
                    preysense_overlay::builtin_studio_preset(id)
                } else {
                    self.store.read(|cfg| {
                        let custom = cfg.overlay.custom_presets.iter().find(|p| p.id == custom_id)?;
                        preysense_overlay::builtin_studio_preset(
                            preysense_overlay::strip_studio_prefix(&custom.base_preset),
                        )
                    })
                };
                if let Some(preset) = studio {
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        cfg.overlay.active_preset = Some(custom_id);
                        cfg.overlay.studio_theme_id = Some(preset.theme_id.as_str().to_owned());
                        cfg.overlay.corner_radius_pixels =
                            preset.corner_radius_dip.round().clamp(0.0, 16.0) as u32;
                        preset.anchor.apply_on_selection(&mut cfg.overlay);
                    });
                    self.refresh_overlay_metrics();
                    return;
                }
                if let Some(theme_raw) =
                    custom_id.strip_prefix(preysense_overlay::STUDIO_THEME_ACTION_PREFIX)
                    && let Some(theme_id) = preysense_overlay::StudioThemeId::from_id(theme_raw)
                {
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        cfg.overlay.studio_theme_id = Some(theme_id.as_str().to_owned());
                    });
                    self.overlay.refresh_appearance();
                    self.sync_overlay_windows();
                    return;
                }
                if custom_id.eq_ignore_ascii_case(preysense_overlay::CLASSIC_PRESET_ID) {
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        cfg.overlay.active_preset =
                            Some(preysense_overlay::CLASSIC_PRESET_ID.to_owned());
                    });
                    self.refresh_overlay_metrics();
                    return;
                }
                let mut next_theme = self.state.overlay_appearance.theme;
                let mut applied = false;
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    record_active_overlay_override(&mut cfg.overlay);
                    if let Some(custom) = cfg
                        .overlay
                        .custom_presets
                        .iter()
                        .find(|p| p.id == custom_id)
                        .cloned()
                        && let Some(base) =
                            preysense_overlay::OverlayDesignPreset::from_id(&custom.base_preset)
                    {
                        let saved_opacity = cfg.overlay.background_opacity_percent;
                        cfg.overlay.active_preset = Some(custom.id);
                        base.apply_with_override(
                            &mut cfg.overlay,
                            Some(&custom.overrides),
                            saved_opacity,
                        );
                        cfg.overlay.normalize_slots();
                        next_theme = cfg.overlay.theme;
                        applied = true;
                    }
                });
                if applied {
                    self.state.overlay_appearance.theme = next_theme;
                    self.refresh_overlay_metrics();
                }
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
            HwViewAction::LaunchGame(game_id) => {
                if !self.simulate_mode
                    && let Some(profile) = self
                        .store
                        .shared_snapshot()
                        .games
                        .profiles
                        .iter()
                        .find(|g| g.id == game_id)
                        .map(config_profile_to_core)
                {
                    let tx = self.game_launch_tx.clone();
                    let wake = self.tray_hwnd_raw;
                    let logger = self.log.logger_arc();
                    let matcher = Arc::clone(&self.game_matcher);
                    let spawned = std::thread::Builder::new()
                        .name("preysense-game-launch".to_owned())
                        .spawn(move || {
                            let mut launcher =
                                GameLauncher::new(Win32GameProcessLauncher::with_logger(logger));
                            let mut res = launcher.launch(&profile, None);
                            // Explorer shell COM launches cannot return a PID directly; resolve
                            // the spawned executable once off the UI thread so game sessions
                            // attach immediately instead of waiting on a foreground event.
                            if res.success && res.process_id.is_none() {
                                res.process_id = crate::services::game_launch_watcher::find_replacement(
                                    0,
                                    &matcher,
                                    &profile.id,
                                )
                                .map(|ev| ev.process_id);
                            }
                            let _ = tx.send((profile.id, res));
                            crate::tray_host::post_tray_wake(wake);
                        });
                    if let Err(err) = spawned {
                        self.log.logger().warn(&format!(
                            "Failed to start game launch worker thread: {err}"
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
                let exe_path = {
                    let _guard = self.auto_hide_scope.enter();
                    self.backend
                        .with_picker(self.suspended, pick_game_executable_file)
                };
                let Some(exe_path) = exe_path else {
                    return;
                };
                let exe_str =
                    preysense_core::games::normalize_executable_path(&exe_path.to_string_lossy());
                if exe_str.is_empty() {
                    return;
                }
                let meta_reader =
                    crate::services::game_metadata_win32::Win32ExecutableMetadataReader;
                let meta =
                    preysense_core::games::extract_metadata(&exe_str, None, Some(&meta_reader));
                let display_name = if meta.display_name.trim().is_empty() {
                    "Game".to_owned()
                } else {
                    meta.display_name
                };
                let parent_dir = meta.working_directory;
                let now_unix_secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let now_iso = format_iso_utc_timestamp(now_unix_secs);
                let mut added_id = None;
                let mut selected_id = None;
                let save_res = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let existing_core: Vec<CoreGameProfile> =
                        cfg.games.profiles.iter().map(config_profile_to_core).collect();
                    let identity = preysense_core::games::GameImportIdentity::new(&existing_core);
                    let candidate = CoreGameProfile {
                        id: format!("game_{}", now_ns()),
                        display_name: display_name.clone(),
                        executable_path: exe_str.clone(),
                        install_directory: parent_dir.clone(),
                        working_directory: parent_dir.clone(),
                        ..Default::default()
                    };
                    if identity.contains(&candidate) {
                        selected_id = cfg
                            .games
                            .profiles
                            .iter()
                            .find(|p| {
                                preysense_core::games::normalize_executable_path(&p.executable_path)
                                    .eq_ignore_ascii_case(&exe_str)
                            })
                            .map(|p| p.id.clone());
                    } else {
                        let new_id = candidate.id.clone();
                        let mut next = core_profile_to_config(&candidate);
                        next.date_added_utc = Some(now_iso.clone());
                        cfg.games.profiles.push(next);
                        added_id = Some(new_id.clone());
                        selected_id = Some(new_id);
                    }
                });
                if let Err(err) = save_res {
                    let detail = sanitize_local_text(&err.to_string());
                    self.log
                        .logger()
                        .warn(&format!("Failed to add game profile: {detail}"));
                } else {
                    self.sync_game_watcher_lifecycle();
                    self.sync_open_window_snapshots(WindowSurfaceId::Games);
                    if let Some(sel) = selected_id
                        && let Some(win) = self.windows.games.as_ref()
                    {
                        win.with_view_mut(|v| v.select_game(Some(sel)));
                        win.invalidate();
                    }
                    if let Some(id) = added_id {
                        self.enqueue_artwork_fetch(id, false);
                    }
                }
            }
            HwViewAction::SaveGameConfig { game_id, draft } => {
                let save_res = self.store.mark_dirty_update(Instant::now(), |cfg| {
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
                if let Err(err) = save_res {
                    self.log.logger().warn(&format!(
                        "Failed to save game configuration: {err}"
                    ));
                } else {
                    if self
                        .game_session
                        .active_profile()
                        .is_some_and(|g| g.id == game_id)
                        && let Some(profile) = self.store.read(|cfg| {
                            cfg.games
                                .profiles
                                .iter()
                                .find(|g| g.id == game_id)
                                .cloned()
                        })
                    {
                        let previous = self.current_game_tuning();
                        let next = GameTuning::read(&profile);
                        let previous_mode = self.state.active_mode;
                        if self.apply_session_tuning(next, false) {
                            self.game_session
                                .update_active_profile(&config_profile_to_core(&profile));
                            self.session_edit = None;
                            if let Some(win) = &self.windows.quick_gaming {
                                win.with_view_mut(|v| {
                                    if let Some(t) = &mut v.tuning {
                                        t.game_saved(next);
                                    }
                                });
                                win.invalidate();
                            }
                            self.show_game_mode_change(previous_mode);
                            self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
                        } else if let Some(prev) = previous {
                            self.revert_game_edit(prev);
                        }
                    }
                    self.sync_game_watcher_lifecycle();
                    self.sync_open_window_snapshots(WindowSurfaceId::Games);
                    self.handle_hw_view_action(HwViewAction::CloseWindow(WindowSurfaceId::GameConfig));
                }
            }
            HwViewAction::ApplyQuickTuningSession(edit) => self.edit_game_tuning(edit, false),
            HwViewAction::SaveQuickTuningProfile(edit) => self.edit_game_tuning(edit, true),
            HwViewAction::RemoveGame(game_id) => {
                let fetch_gen = self.artwork_generations.entry(game_id.clone()).or_insert(0);
                *fetch_gen = fetch_gen.wrapping_add(1);
                self.artwork_in_flight.remove(&game_id);
                if let Err(err) = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.games.profiles.retain(|g| g.id != game_id);
                }) {
                    self.log.logger().warn(&format!(
                        "Failed to remove game profile: {err}"
                    ));
                }
                self.sync_game_watcher_lifecycle();
                self.sync_open_window_snapshots(WindowSurfaceId::Games);
                self.handle_hw_view_action(HwViewAction::CloseWindow(WindowSurfaceId::GameConfig));
            }
            HwViewAction::BrowseArtwork(game_id) => {
                let picked = if !self.simulate_mode {
                    let _guard = self.auto_hide_scope.enter();
                    self.backend
                        .with_picker(self.suspended, pick_boot_logo_file)
                } else {
                    None
                };
                if let Some(path) = picked {
                    let fetch_gen = self.artwork_generations.entry(game_id.clone()).or_insert(0);
                    *fetch_gen = fetch_gen.wrapping_add(1);
                    self.artwork_in_flight.remove(&game_id);
                    let chosen = path.to_string_lossy().into_owned();
                    let mut prev_path = None;
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        if let Some(g) = cfg.games.profiles.iter_mut().find(|g| g.id == game_id) {
                            prev_path = g.custom_artwork_path.replace(chosen.clone());
                        }
                    });
                    if let Some(old) = prev_path {
                        self.invalidate_artwork_path_in_views(&old);
                    }
                    self.invalidate_artwork_path_in_views(&chosen);
                    self.sync_open_window_snapshots(WindowSurfaceId::Games);
                    self.sync_open_window_snapshots(WindowSurfaceId::GameConfig);
                    self.sync_open_window_snapshots(WindowSurfaceId::QuickGaming);
                }
            }
            HwViewAction::RefreshArtwork(game_id) => {
                let mut prev_path = None;
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    if let Some(g) = cfg.games.profiles.iter_mut().find(|g| g.id == game_id) {
                        prev_path = g.cached_artwork_path.take();
                    }
                });
                if let Some(old) = prev_path {
                    self.invalidate_artwork_path_in_views(&old);
                }
                self.sync_open_window_snapshots(WindowSurfaceId::Games);
                self.sync_open_window_snapshots(WindowSurfaceId::GameConfig);
                self.sync_open_window_snapshots(WindowSurfaceId::QuickGaming);
                self.enqueue_artwork_fetch(game_id, true);
            }
            HwViewAction::ResetArtwork(game_id) => {
                let mut prev_paths = Vec::new();
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    if let Some(g) = cfg.games.profiles.iter_mut().find(|g| g.id == game_id) {
                        if let Some(p) = g.custom_artwork_path.take() {
                            prev_paths.push(p);
                        }
                        if let Some(p) = g.cached_artwork_path.take() {
                            prev_paths.push(p);
                        }
                        g.cached_landscape_artwork_path = None;
                    }
                });
                for old in prev_paths {
                    self.invalidate_artwork_path_in_views(&old);
                }
                self.sync_open_window_snapshots(WindowSurfaceId::Games);
                self.sync_open_window_snapshots(WindowSurfaceId::GameConfig);
                self.sync_open_window_snapshots(WindowSurfaceId::QuickGaming);
                self.enqueue_artwork_fetch(game_id, true);
            }
            HwViewAction::OpenGameFolder(game_id) => {
                if !self.simulate_mode
                    && let Some(folder) = self
                        .store
                        .shared_snapshot()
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
            HwViewAction::BrowseGameInstallDirectory(game_id) => {
                let chosen = {
                    let _guard = self.auto_hide_scope.enter();
                    self.backend.with_picker(self.suspended, || {
                        pick_win32_folder("Select game install directory")
                    })
                };
                if let Some(dir) = chosen {
                    let dir_str = dir.to_string_lossy().into_owned();
                    if let Some(win) = self.windows.game_config.as_ref() {
                        win.with_view_mut(|v| {
                            if v.game_id == game_id {
                                v.install_dir_box.set_text(dir_str.clone());
                                v.editor.draft.install_directory = dir_str;
                            }
                        });
                        win.invalidate();
                    }
                }
            }
            HwViewAction::BrowseGameExecutable(game_id) => {
                let chosen = {
                    let _guard = self.auto_hide_scope.enter();
                    self.backend
                        .with_picker(self.suspended, pick_game_executable_file)
                };
                if let Some(exe) = chosen {
                    let exe_str = exe.to_string_lossy().into_owned();
                    if let Some(win) = self.windows.game_config.as_ref() {
                        win.with_view_mut(|v| {
                            if v.game_id == game_id {
                                v.exe_path_box.set_text(exe_str.clone());
                                v.editor.draft.game_executable = exe_str;
                                v.artwork_preview.item.has_app_icon = true;
                            }
                        });
                        win.invalidate();
                    }
                    self.enqueue_artwork_fetch(game_id, false);
                }
            }
            HwViewAction::BrowseGameWorkingDirectory(game_id) => {
                let chosen = {
                    let _guard = self.auto_hide_scope.enter();
                    self.backend.with_picker(self.suspended, || {
                        pick_win32_folder("Select working directory")
                    })
                };
                if let Some(dir) = chosen {
                    let dir_str = dir.to_string_lossy().into_owned();
                    if let Some(win) = self.windows.game_config.as_ref() {
                        win.with_view_mut(|v| {
                            if v.game_id == game_id {
                                v.working_dir_box.set_text(dir_str.clone());
                                v.editor.draft.explicit_working_directory = Some(dir_str);
                            }
                        });
                        win.invalidate();
                    }
                }
            }
            HwViewAction::BrowseGameLaunchTarget(game_id) => {
                let chosen = {
                    let _guard = self.auto_hide_scope.enter();
                    self.backend
                        .with_picker(self.suspended, pick_game_executable_file)
                };
                if let Some(target) = chosen {
                    let target_str = target.to_string_lossy().into_owned();
                    if let Some(win) = self.windows.game_config.as_ref() {
                        win.with_view_mut(|v| {
                            if v.game_id == game_id {
                                v.launch_target_box.set_text(target_str.clone());
                                v.editor.draft.explicit_launch_target = Some(target_str);
                            }
                        });
                        win.invalidate();
                    }
                }
            }
            HwViewAction::BrowseGameAdditionalExecutable(game_id) => {
                let chosen = {
                    let _guard = self.auto_hide_scope.enter();
                    self.backend
                        .with_picker(self.suspended, pick_game_executable_file)
                };
                if let Some(exe) = chosen {
                    let exe_str = exe.to_string_lossy().into_owned();
                    if let Some(win) = self.windows.game_config.as_ref() {
                        win.with_view_mut(|v| {
                            if v.game_id == game_id && v.add_additional_executable(&exe_str) {
                                let joined = v.editor.draft.additional_executables.join("; ");
                                v.additional_exes_box.set_text(joined);
                            }
                        });
                        win.invalidate();
                    }
                }
            }
            HwViewAction::ClearArtworkCache => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    for g in &mut cfg.games.profiles {
                        g.cached_artwork_path = None;
                        g.cached_landscape_artwork_path = None;
                    }
                });
                self.clear_artwork_cache_in_views();
                self.sync_open_window_snapshots(WindowSurfaceId::Games);
                self.sync_open_window_snapshots(WindowSurfaceId::GameConfig);
                self.sync_open_window_snapshots(WindowSurfaceId::QuickGaming);
            }
            HwViewAction::StartDirectoryScan(dirs) => {
                self.start_background_directory_scan(dirs);
            }
            HwViewAction::StartStoreDiscovery(store) => {
                self.start_background_store_discovery(store);
            }
            HwViewAction::UpdateScanDirectories(dirs) => {
                let mut seen = std::collections::HashSet::new();
                let cleaned: Vec<String> = dirs
                    .into_iter()
                    .map(|d| d.trim().to_owned())
                    .filter(|d| !d.is_empty() && seen.insert(d.to_ascii_lowercase()))
                    .collect();
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.games.scan_directories = cleaned;
                });
            }
            HwViewAction::CancelDiscoveryScan => {
                self.cancel_active_discovery();
            }
            HwViewAction::ImportDiscoveredGames(discovered) => {
                let now_unix_secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let now_iso = format_iso_utc_timestamp(now_unix_secs);
                let mut added_ids = Vec::new();
                let save_res = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let existing_core: Vec<CoreGameProfile> =
                        cfg.games.profiles.iter().map(config_profile_to_core).collect();
                    let mut identity =
                        preysense_core::games::GameImportIdentity::new(&existing_core);
                    for item in discovered {
                        if item.executable_path.trim().is_empty()
                            && item
                                .launch_target
                                .as_deref()
                                .is_none_or(|t| t.trim().is_empty())
                        {
                            continue;
                        }
                        if identity.contains(&item) {
                            continue;
                        }
                        let mut cfg_profile = core_profile_to_config(&item);
                        if !preysense_core::games::is_supported_power_mode(cfg_profile.power_mode) {
                            cfg_profile.power_mode = 5;
                        }
                        if cfg_profile.date_added_utc.is_none() {
                            cfg_profile.date_added_utc = Some(now_iso.clone());
                        }
                        let core_added = config_profile_to_core(&cfg_profile);
                        identity.add(&core_added);
                        if !cfg_profile.id.is_empty() {
                            added_ids.push(cfg_profile.id.clone());
                        }
                        cfg.games.profiles.push(cfg_profile);
                    }
                });
                if let Err(err) = save_res {
                    let detail = sanitize_local_text(&err.to_string());
                    self.log
                        .logger()
                        .warn(&format!("Failed to import discovered games: {detail}"));
                } else {
                    self.sync_game_watcher_lifecycle();
                    self.sync_open_window_snapshots(WindowSurfaceId::Games);
                    self.sync_open_window_snapshots(WindowSurfaceId::QuickGaming);
                    if let Some(last_id) = added_ids.last().cloned()
                        && let Some(win) = self.windows.games.as_ref()
                    {
                        win.with_view_mut(|v| v.select_game(Some(last_id)));
                        win.invalidate();
                    }
                    if let Some(win) = self.windows.game_discovery.as_mut() {
                        win.hide();
                    }
                    for id in added_ids {
                        self.enqueue_artwork_fetch(id, false);
                    }
                }
            }
            HwViewAction::SetLightingOff { device, off } => {
                self.edit_lighting_device(device, |entry, keyboard, cover| {
                    entry.enabled = !off;
                    if device == LightingTargetDevice::Keyboard {
                        keyboard.enabled = !off;
                    } else if device == LightingTargetDevice::CoverLogo {
                        cover.enabled = !off;
                    }
                });
            }
            HwViewAction::SetLightingBrightness { device, percent } => {
                self.set_saved_lighting_brightness(device, percent);
            }
            HwViewAction::SelectLightingEffect { device, effect_id } => {
                let is_mode = effect_id.eq_ignore_ascii_case("mode")
                    || effect_id.eq_ignore_ascii_case("HW:Mode");
                let is_static = effect_id.eq_ignore_ascii_case("static")
                    || effect_id.eq_ignore_ascii_case("custom")
                    || (device == LightingTargetDevice::Keyboard
                        && effect_id.eq_ignore_ascii_case("hw:-1"));
                let legacy_custom = is_static && !effect_id.eq_ignore_ascii_case("static");
                let normalized_effect_id = if is_mode {
                    "MODE".to_owned()
                } else if is_static {
                    "static".to_owned()
                } else {
                    effect_id
                };
                let is_typing_overlay = normalized_effect_id.starts_with("typing_overlay:");
                if is_typing_overlay {
                    let raw_ov = normalized_effect_id
                        .trim_start_matches("typing_overlay:")
                        .trim();
                    self.set_saved_typing_overlay(raw_ov);
                    return;
                }
                if device == LightingTargetDevice::Keyboard {
                    self.select_gallery_animation(&normalized_effect_id);
                }
                self.edit_lighting_device(device, |entry, keyboard, _| {
                    if is_mode {
                        entry.software_effect_id = None;
                        entry.mode = crate::lighting_device_state::SECONDARY_MODE_FOLLOW_VALUE;
                        if device == LightingTargetDevice::Keyboard {
                            keyboard.preset_theme = "Mode".to_owned();
                        }
                    } else if is_static {
                        // Clear `software_effect_id` so `OemLightingController::apply` writes
                        // the static hardware color instead of returning `Ok(false)`.
                        // Use `mode = -1` for keyboards so per-key/per-zone controllers apply
                        // `led_colors` instead of rejecting mode 0.
                        entry.software_effect_id = None;
                        entry.mode = if device == LightingTargetDevice::Keyboard {
                            -1
                        } else {
                            0
                        };
                    } else if normalized_effect_id
                        .get(..3)
                        .is_some_and(|s| s.eq_ignore_ascii_case("hw:"))
                        && let Ok(mode_val) = normalized_effect_id[3..].parse::<i32>()
                    {
                        entry.software_effect_id = None;
                        entry.mode = mode_val;
                        entry.random_colors = false;
                        entry.direction = None;
                    } else {
                        entry.mode = if device == LightingTargetDevice::Keyboard {
                            -1
                        } else {
                            0
                        };
                        entry.software_effect_id = Some(normalized_effect_id.clone());
                    }
                    if device == LightingTargetDevice::Keyboard {
                        if is_static
                            && (!keyboard.effect_tag.eq_ignore_ascii_case("static")
                                || legacy_custom)
                        {
                            keyboard.preset_theme = "Custom".into();
                        }
                        keyboard.effect_tag = normalized_effect_id;
                    }
                });
            }
            HwViewAction::SetSecondaryLightingMode {
                device,
                mode,
                sync_with_keyboard,
                software_effect_id,
            } => {
                self.edit_lighting_device(device, |entry, _, cover| {
                    entry.enabled = true;
                    if device == LightingTargetDevice::CoverLogo {
                        cover.enabled = true;
                        if !sync_with_keyboard {
                            cover.sync_with_keyboard = false;
                        }
                    }
                    entry.sync_with_keyboard = sync_with_keyboard;
                    entry.mode =
                        if software_effect_id.is_some() && ModeKeyLighting::is_follow_mode(mode) {
                            0
                        } else {
                            mode
                        };
                    entry.software_effect_id = software_effect_id;
                });
            }
            HwViewAction::SelectLightingDirection { device, direction } => {
                let dir = i32::from(direction);
                self.edit_lighting_device(device, |entry, keyboard, _| {
                    entry.direction = Some(dir);
                    if device == LightingTargetDevice::Keyboard {
                        keyboard.direction = Some(dir);
                    }
                });
            }
            HwViewAction::SetLightingSpeed { device, speed } => {
                let clamped = u32::from(speed.min(100));
                self.edit_lighting_device(device, |entry, keyboard, cover| {
                    entry.speed = clamped;
                    entry.animation_speed_level = None;
                    if device == LightingTargetDevice::Keyboard {
                        keyboard.speed = clamped;
                    } else if device == LightingTargetDevice::CoverLogo {
                        cover.speed = clamped;
                    }
                });
            }
            HwViewAction::SetLightingColorSlot {
                device,
                slot,
                color,
            } => {
                let hex = color.to_rgb_hex();
                self.edit_lighting_device(device, |entry, keyboard, cover| {
                    match slot {
                        0 => entry.color_hex = hex.clone(),
                        1 => entry.secondary_color_hex = hex.clone(),
                        2 => entry.third_color_hex = hex.clone(),
                        _ => entry.fourth_color_hex = hex.clone(),
                    }
                    if entry
                        .software_effect_id
                        .as_deref()
                        .is_some_and(|id| id.eq_ignore_ascii_case("static"))
                    {
                        entry.software_effect_id = None;
                    }
                    if slot == 0 && device != LightingTargetDevice::Keyboard {
                        entry.individual_colors = false;
                        entry.random_colors = false;
                    }
                    if device == LightingTargetDevice::Keyboard
                        && slot == 0
                        && (keyboard.effect_tag.eq_ignore_ascii_case("static")
                            || keyboard.effect_tag.eq_ignore_ascii_case("custom")
                            || (entry.software_effect_id.is_none() && matches!(entry.mode, -1 | 0)))
                    {
                        entry.individual_colors = false;
                        entry.mode = -1;
                        entry.software_effect_id = None;
                        keyboard.effect_tag = "static".into();
                        keyboard.preset_theme = "Custom".into();
                    }
                    if device == LightingTargetDevice::Keyboard {
                        match slot {
                            0 => keyboard.selected_color_hex = hex,
                            1 => keyboard.secondary_color_hex = hex,
                            2 => keyboard.third_color_hex = hex,
                            _ => keyboard.fourth_color_hex = hex,
                        }
                    } else if device == LightingTargetDevice::CoverLogo && slot == 0 {
                        cover.color_hex = hex;
                    }
                });
            }
            HwViewAction::SetLightingAutoColor { device, enabled } => {
                self.edit_lighting_device(device, |entry, keyboard, _| {
                    entry.auto_color = enabled;
                    if device == LightingTargetDevice::Keyboard {
                        keyboard.auto_color = enabled;
                    }
                });
            }
            HwViewAction::SetTypingOverlayAutoColor(enabled) => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.keyboard.overlay_auto_color = enabled;
                });
                self.submit_typing_overlay_style();
            }
            HwViewAction::SetTypingOverlayColor(color) => {
                let hex = color.to_rgb_hex();
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.keyboard.overlay_color_hex = hex;
                });
                self.submit_typing_overlay_style();
            }
            HwViewAction::SetSyncAllBarLeds(sync) => {
                self.edit_lighting_device(LightingTargetDevice::LightBar, |entry, _, _| {
                    crate::lighting_device_state::apply_sync_all_bar_leds(entry, sync);
                });
            }
            HwViewAction::SetRandomColors { device, enabled } => {
                self.edit_lighting_device(device, |entry, _, _| {
                    entry.random_colors = enabled;
                });
            }
            HwViewAction::FillAllKeys(color) => {
                let hex = color.to_rgb_hex();
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.keyboard.effect_tag = "static".into();
                    cfg.lighting.keyboard.preset_theme = "Custom".into();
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
                    entry.individual_colors = false;
                    entry.led_colors.clear();
                    entry.software_effect_id = None;
                    entry.mode = -1;
                });
                self.submit_lighting_device_from_config(LightingTargetDevice::Keyboard);
            }
            HwViewAction::ClearAllKeys => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.keyboard.effect_tag = "static".into();
                    cfg.lighting.keyboard.preset_theme = "Custom".into();
                    if let Some(painted) = cfg.lighting.keyboard.painted_keys.as_mut() {
                        painted.clear();
                    }
                    if let Some(dev) = cfg.lighting.devices.get_mut("keyboard") {
                        dev.led_colors.clear();
                        dev.individual_colors = false;
                        dev.software_effect_id = None;
                    }
                });
                self.submit_lighting_device_from_config(LightingTargetDevice::Keyboard);
            }
            HwViewAction::PaintCell { cell, color } => {
                let zone_count = self.keyboard_zone_count();
                let hex = color.map(Rgba::to_rgb_hex);
                let mut changed = false;
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let entry = cfg
                        .lighting
                        .devices
                        .entry("keyboard".to_owned())
                        .or_default();
                    cfg.lighting.keyboard.effect_tag = "static".into();
                    cfg.lighting.keyboard.preset_theme = "Custom".into();
                    // Painting static colors replaces any active software effect or animation.
                    if entry.software_effect_id.take().is_some() {
                        changed = true;
                    }
                    entry.individual_colors = true;
                    entry.mode = -1;
                    if zone_count == 3 || zone_count == 4 {
                        let Some(zone) =
                            preysense_lighting::layouts::ZoneLayout::zone_of(cell, zone_count)
                        else {
                            return;
                        };
                        // Prune stray per-key cell indices so 3/4-zone hardware only receives 0..zone_count.
                        entry
                            .led_colors
                            .retain(|&k, _| k >= 0 && (k as usize) < zone_count);
                        let zone_hexes = [
                            &cfg.lighting.keyboard.zone1_color_hex,
                            &cfg.lighting.keyboard.zone2_color_hex,
                            &cfg.lighting.keyboard.zone3_color_hex,
                            &cfg.lighting.keyboard.zone4_color_hex,
                        ];
                        for (z, fallback_hex) in zone_hexes.into_iter().enumerate().take(zone_count)
                        {
                            entry
                                .led_colors
                                .entry(z as i32)
                                .or_insert_with(|| fallback_hex.clone());
                        }
                        let new_hex = hex.unwrap_or_else(|| "#000000".to_owned());
                        let z_key = zone as i32;
                        if entry.led_colors.get(&z_key) != Some(&new_hex) {
                            entry.led_colors.insert(z_key, new_hex.clone());
                            match zone {
                                0 => cfg.lighting.keyboard.zone1_color_hex = new_hex,
                                1 => cfg.lighting.keyboard.zone2_color_hex = new_hex,
                                2 => cfg.lighting.keyboard.zone3_color_hex = new_hex,
                                _ => cfg.lighting.keyboard.zone4_color_hex = new_hex,
                            }
                            changed = true;
                        }
                    } else {
                        let painted = cfg
                            .lighting
                            .keyboard
                            .painted_keys
                            .get_or_insert_with(Default::default);
                        let cell_key = cell.to_string();
                        let cell_idx = cell as i32;
                        if let Some(h) = hex {
                            if entry.led_colors.get(&cell_idx) != Some(&h) {
                                painted.insert(cell_key, h.clone());
                                entry.led_colors.insert(cell_idx, h);
                                changed = true;
                            }
                        } else if entry.led_colors.remove(&cell_idx).is_some() {
                            painted.remove(&cell_key);
                            changed = true;
                        }
                    }
                });
                if changed {
                    self.pending_kb_lighting_flush = true;
                }
            }
            edit @ (HwViewAction::FillLightBarGradient | HwViewAction::SetLightBarLed { .. }) => {
                let Some(devices) = self
                    .lighting_host
                    .as_ref()
                    .and_then(LightingHost::discovered_devices)
                else {
                    return;
                };
                let Some(bar) = devices.iter().find(|d| d.is_light_bar()) else {
                    return;
                };
                let count = bar.leds.len();
                if !(2..=1024).contains(&count) || !bar.modes.iter().any(|m| m.value == -1) {
                    return;
                }
                let mut changed = false;
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let Some(entry) = cfg.lighting.devices.get_mut("light_bar") else {
                        return;
                    };
                    if entry.sync_with_keyboard
                        || entry.mode != -1
                        || entry.software_effect_id.is_some()
                    {
                        return;
                    }
                    if let HwViewAction::SetLightBarLed { index, color } = edit {
                        if index >= count || entry.sync_leds {
                            return;
                        }
                        if !entry.individual_colors {
                            entry.led_colors.clear();
                        }
                        entry.individual_colors = true;
                        entry.led_colors.insert(index as i32, color.to_rgb_hex());
                        changed = true;
                    } else {
                        changed =
                            crate::lighting_device_state::apply_light_bar_gradient(entry, count);
                    }
                });
                if !changed {
                    return;
                }
                self.submit_lighting_device_from_config(LightingTargetDevice::LightBar);
                if let Some(win) = &self.windows.keyboard {
                    let cfg = self.store.shared_snapshot();
                    win.with_view_mut(|view| view.sync_from_lighting_config(&cfg.lighting));
                    win.invalidate();
                }
            }
            HwViewAction::SelectStaticPreset(preset) => {
                let colors = crate::views_hw::keyboard::static_preset_colors(&preset)
                    .map(|colors| colors.map(Rgba::to_rgb_hex));
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.keyboard.effect_tag = "static".into();
                    cfg.lighting.keyboard.preset_theme = preset;
                    if let Some([z1, z2, z3, z4]) = colors {
                        cfg.lighting.keyboard.selected_color_hex = z1.clone();
                        cfg.lighting.keyboard.zone1_color_hex = z1.clone();
                        cfg.lighting.keyboard.zone2_color_hex = z2.clone();
                        cfg.lighting.keyboard.zone3_color_hex = z3.clone();
                        cfg.lighting.keyboard.zone4_color_hex = z4.clone();
                        let entry = cfg
                            .lighting
                            .devices
                            .entry("keyboard".to_owned())
                            .or_default();
                        entry.color_hex = z1.clone();
                        entry.secondary_color_hex = z2.clone();
                        entry.third_color_hex = z3.clone();
                        entry.fourth_color_hex = z4.clone();
                        entry.software_effect_id = None;
                        entry.mode = -1;
                        entry.individual_colors = true;
                        for (i, hex) in [z1, z2, z3, z4].into_iter().enumerate() {
                            entry.led_colors.insert(i as i32, hex);
                        }
                    }
                });
                self.submit_lighting_device_from_config(LightingTargetDevice::Keyboard);
            }
            HwViewAction::SaveLightingModeColor { mode, color } => {
                let key = format!("{:02X}", mode.to_wmi_byte());
                let hex = color.to_rgb_hex();
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.power_mode_colors.insert(key, hex);
                });
                // Editing another mode's slot must not repaint the current mode.
                if mode == self.state.active_mode {
                    self.reapply_saved_mode_lighting(false);
                }
            }
            HwViewAction::ResetLightingModeColors => {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.power_mode_colors.clear();
                });
                self.reapply_saved_mode_lighting(false);
            }
            HwViewAction::SetBacklightTimeoutSeconds(secs) => {
                let brightness = self.effective_keyboard_brightness();
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.keyboard.backlight_timeout_seconds = u32::from(secs);
                });
                if let Some(host) = self.ensure_lighting_host() {
                    host.configure_backlight_timeout(secs);
                    let _ =
                        host.submit(LightingHostCommand::SetIdleTimeoutSeconds(u32::from(secs)));
                    if secs == 0 {
                        let _ = host.submit(LightingHostCommand::SetSoftwareIdleDimmed(false));
                    }
                    if !host.is_continuous_effect_active() {
                        let _ = host.submit(LightingHostCommand::SetBacklightTimeout {
                            brightness,
                            timeout_seconds: secs,
                        });
                    }
                }
                self.built_in_watcher_dirty = true;
            }
            HwViewAction::SetLightingZoneFollowsFn { device, follows } => {
                let target = match device {
                    LightingTargetDevice::Keyboard => LightingBrightnessTarget::Keyboard,
                    LightingTargetDevice::TurboKey => LightingBrightnessTarget::TurboKey,
                    LightingTargetDevice::CoverLogo => LightingBrightnessTarget::CoverLogo,
                    LightingTargetDevice::LightBar => LightingBrightnessTarget::DynamicBar,
                };
                if target != LightingBrightnessTarget::Keyboard {
                    let secondary: Vec<&'static str> = self
                        .available_lighting_brightness_targets()
                        .into_iter()
                        .filter(|&t| t != LightingBrightnessTarget::Keyboard)
                        .map(LightingBrightnessTarget::config_key)
                        .collect();
                    let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                        cfg.hotkeys.lighting.set_zone_follows_fn(
                            target.config_key(),
                            follows,
                            &secondary,
                        );
                        cfg.hotkeys.normalize();
                    });
                    self.sync_open_window_snapshots(WindowSurfaceId::LightingSettings);
                }
            }
            HwViewAction::SetDemoBeat(enabled) => {
                if let Some(host) = self.ensure_lighting_host() {
                    let _ = host.submit(LightingHostCommand::SetDemoAudio(enabled));
                }
            }
            HwViewAction::CommitAnimation { name, frames, play } => {
                self.commit_saved_animation(name, frames, play);
            }
            HwViewAction::SaveCustomSwatches(swatches) => {
                let doc_store =
                    preysense_config::lighting_doc::LightingDocumentStore::beside_config(
                        self.store.path(),
                    );
                let mut doc = doc_store.load().ok().flatten().unwrap_or_default();
                doc.swatches = swatches
                    .into_iter()
                    .map(|argb| format!("#{:06X}", argb & 0x00FF_FFFF))
                    .collect();
                if let Err(err) = doc_store.save(&doc) {
                    self.log
                        .logger()
                        .warn(&format!("Failed to save custom lighting swatches: {err}"));
                }
            }
            HwViewAction::ImportAnimation => {
                let picked = if !self.simulate_mode {
                    let _guard = self.auto_hide_scope.enter();
                    self.backend
                        .with_picker(self.suspended, || pick_animation_file(false, ""))
                } else {
                    None
                };
                if let Some(path) = picked {
                    let doc_store =
                        preysense_config::lighting_doc::LightingDocumentStore::beside_config(
                            self.store.path(),
                        );
                    let fallback = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Animation");
                    let max_bytes = preysense_config::lighting_doc::MAX_IMPORT_BYTES as usize;
                    match read_bounded_utf8_file(&path, max_bytes).and_then(|json| {
                        doc_store
                            .import_animation_json(&json, fallback)
                            .map_err(|e| e.to_string())
                    }) {
                        Ok(anim) => {
                            self.log
                                .logger()
                                .info(&format!("Imported lighting animation '{}'.", anim.name));
                            if let Some(win) = self.windows.keyboard.as_ref()
                                && let Ok(Some(doc)) = doc_store.load()
                            {
                                let mut saved_anims: Vec<
                                    crate::views_hw::keyboard::AnimationDocumentEntry,
                                > = doc
                                    .animations
                                    .iter()
                                    .filter_map(|a| {
                                        let frames = a
                                            .frames
                                            .iter()
                                            .map(|f| {
                                                let parsed =
                                                    preysense_lighting::animation_frame_from_doc(f);
                                                let cells = parsed
                                                    .to_cells()
                                                    .iter()
                                                    .map(|c| [c.r, c.g, c.b])
                                                    .collect();
                                                crate::lighting_editor_state::AnimationFrameState {
                                                    hold_ms: (parsed.hold * 1000.0)
                                                        .round()
                                                        .clamp(0.0, 60_000.0)
                                                        as u32,
                                                    fade_ms: (parsed.fade * 1000.0)
                                                        .round()
                                                        .clamp(0.0, 30_000.0)
                                                        as u32,
                                                    cells,
                                                }
                                            })
                                            .collect::<Vec<_>>();
                                        (!frames.is_empty()).then(|| {
                                            crate::views_hw::keyboard::AnimationDocumentEntry {
                                                name: a.name.clone(),
                                                frames,
                                                music_sync_index: 0,
                                                typing_overlay_index: 0,
                                            }
                                        })
                                    })
                                    .collect();
                                lighting_restore::restore_animation_entries(&doc, &mut saved_anims);
                                win.with_view_mut(|v| {
                                    v.set_animation_documents(saved_anims);
                                    if let Some(idx) = v
                                        .animation_documents
                                        .iter()
                                        .position(|a| a.name.eq_ignore_ascii_case(&anim.name))
                                    {
                                        v.select_animation_document(idx);
                                    }
                                });
                                win.invalidate();
                            }
                        }
                        Err(err) => {
                            self.log
                                .logger()
                                .warn(&format!("Failed to import lighting animation: {err}"));
                        }
                    }
                }
            }
            HwViewAction::DeleteAnimation(name) => {
                let doc_store =
                    preysense_config::lighting_doc::LightingDocumentStore::beside_config(
                        self.store.path(),
                    );
                if let Err(err) = doc_store.delete_animation(&name) {
                    self.log.logger().warn(&format!(
                        "Failed to delete lighting animation '{name}': {err}"
                    ));
                }
            }
            HwViewAction::RenameAnimation { old_name, new_name } => {
                let doc_store =
                    preysense_config::lighting_doc::LightingDocumentStore::beside_config(
                        self.store.path(),
                    );
                match doc_store.rename_animation(&old_name, &new_name) {
                    Ok(Some(updated)) => {
                        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                            if cfg
                                .lighting
                                .keyboard
                                .animation_name
                                .as_deref()
                                .is_some_and(|n| n.eq_ignore_ascii_case(&old_name))
                            {
                                cfg.lighting.keyboard.animation_name = Some(updated.name.clone());
                            }
                        });
                    }
                    Ok(None) => {}
                    Err(err) => {
                        self.log.logger().warn(&format!(
                            "Failed to rename lighting animation '{old_name}': {err}"
                        ));
                    }
                }
            }
            HwViewAction::ExportAnimation(name) => {
                if !self.simulate_mode {
                    let doc_store =
                        preysense_config::lighting_doc::LightingDocumentStore::beside_config(
                            self.store.path(),
                        );
                    let anim = doc_store.load().ok().flatten().and_then(|doc| {
                        doc.animations
                            .into_iter()
                            .find(|a| a.name.eq_ignore_ascii_case(&name))
                    });
                    if let Some(anim) = anim {
                        let default_name = preysense_config::lighting_doc::safe_json_path(
                            &anim.name,
                            Path::new("."),
                        )
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("animation.json")
                        .to_owned();
                        let picked = {
                            let _guard = self.auto_hide_scope.enter();
                            self.backend.with_picker(self.suspended, || {
                                pick_animation_file(true, &default_name)
                            })
                        };
                        if let Some(path) = picked
                            && let Ok(json) = serde_json::to_string_pretty(&anim)
                            && let Err(err) = std::fs::write(&path, format!("{json}\n"))
                        {
                            self.log
                                .logger()
                                .warn(&format!("Failed to export lighting animation: {err}"));
                        }
                    } else {
                        self.log.logger().warn(&format!(
                            "Could not export lighting animation '{name}': animation not found on disk."
                        ));
                    }
                }
            }
            HwViewAction::BrowseDiscoveryFolder => {
                let picked = if !self.simulate_mode {
                    let _guard = self.auto_hide_scope.enter();
                    self.backend.with_picker(self.suspended, || {
                        pick_win32_folder("Select a games folder")
                    })
                } else {
                    None
                };
                if let Some(folder) = picked {
                    let norm = preysense_core::games::normalize_executable_path(
                        &folder.to_string_lossy(),
                    );
                    if !norm.is_empty() {
                        let mut updated_dirs = Vec::new();
                        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                            if !cfg
                                .games
                                .scan_directories
                                .iter()
                                .any(|d| d.eq_ignore_ascii_case(&norm))
                            {
                                cfg.games.scan_directories.push(norm.clone());
                            }
                            updated_dirs = cfg.games.scan_directories.clone();
                        });
                        if let Some(win) = self.windows.game_discovery.as_ref() {
                            win.with_view_mut(|v| {
                                v.set_scan_directories(updated_dirs.clone());
                                v.begin_folder_scan(updated_dirs.len());
                            });
                            win.invalidate();
                        }
                        self.start_background_directory_scan(updated_dirs);
                    }
                }
            }
            HwViewAction::TriggerOverlayHotkey => {
                let _ = self.overlay.toggle();
                let _ = self.sync_telemetry_demand();
                self.push_cached_telemetry_to_overlay();
                self.sync_open_window_snapshots(WindowSurfaceId::Metrics);
            }
        }
    }

    /// Drains actions from all open windows while `preysense-hw-owner` is busy.
    /// Executes pure OS/config/UI actions immediately so controls never wait behind
    /// unrelated hardware transactions, and defers hardware actions until resume.
    fn drain_non_hardware_window_actions(&mut self) -> bool {
        let (g1, g2) = self.windows.drain_actions();
        self.deferred_g2_actions.extend(g2);
        for action in g1 {
            if matches!(action, ViewAction::OpenWindow(WindowSurfaceId::Settings)) {
                self.open_settings_surface_only();
                continue;
            }
            let safe_without_hw = matches!(
                action,
                ViewAction::SetRunOnStartup(_)
                    | ViewAction::SetDebugLogging(_)
                    | ViewAction::SetUpdateCheckFrequency(_)
                    | ViewAction::UpdateCancel
                    | ViewAction::UpdateLater
                    | ViewAction::UpdateSkipVersion(_)
                    | ViewAction::QuitApplication
            );
            if safe_without_hw {
                if self.handle_view_action(action) {
                    return true;
                }
            } else {
                self.deferred_g1_actions.push(action);
            }
        }
        false
    }

    /// Drains actions from all open Group-1 and Group-2 windows.
    /// Returns `true` when the application should exit cleanly.
    pub fn drain_window_actions(&mut self) -> bool {
        let (mut g1, mut g2) = self.windows.drain_actions();
        if !self.deferred_g1_actions.is_empty() {
            let mut combined = std::mem::take(&mut self.deferred_g1_actions);
            combined.append(&mut g1);
            g1 = combined;
        }
        if !self.deferred_g2_actions.is_empty() {
            let mut combined = std::mem::take(&mut self.deferred_g2_actions);
            combined.append(&mut g2);
            g2 = combined;
        }
        for action in g1 {
            if self.handle_view_action(action) {
                return true;
            }
        }
        for action in g2 {
            // The workspace queues tuning first, then fans. Wait for the revision
            // containing both edits and keep CLI writes out of the button state.
            let save_mode = match &action {
                HwViewAction::SaveFanProfile { mode, .. } => Some(*mode),
                _ => None,
            };
            self.handle_hw_view_action(action);
            if let Some(mode) = save_mode
                && let Some(win) = self.windows.mode_settings.as_ref()
            {
                win.with_view_mut(|view| view.accept_save(mode, self.store.revision()));
            }
        }
        if self.pending_kb_lighting_flush {
            self.pending_kb_lighting_flush = false;
            self.submit_lighting_device_from_config(LightingTargetDevice::Keyboard);
        }
        false
    }

    pub fn handle_power_event(&mut self, evt: SessionPowerEvent) {
        let now_ms = now_ns() / 1_000_000;
        match evt {
            SessionPowerEvent::Suspend => {
                self.cancel_lighting_restore();
                self.cancel_calibration_for_suspend();
                self.session_restore_rx = None;
                self.auto_refresh_retry_pending = false;
                self.auto_refresh_retry_at = None;
                self.deferred_mode_key = None;
                self.boot_animation_rx = None;
                self.manual_mode_rx = None;
                self.pending_gpu_cap = None;
                self.gpu_cap_rx = None;
                self.gpu_cap_gen = self.gpu_cap_gen.wrapping_add(1);
                self.cancel_game_pl1_verify();
                self.mode_policy = None;
                self.mode_policy_rx = None;
                self.session_policy_gen = self.session_policy_gen.wrapping_add(1);
                self.policy_write_gen
                    .store(self.session_policy_gen, Ordering::Release);
                self.frequency_limits_rx = None;
                self.cool_boost_probe_rx = None;
                self.lcd_overdrive_probe_rx = None;
                self.staged_mode = None;
                self.pending_tuning = None;
                self.tuning_probe_rx = None;
                self.tuning_probe_wake_pending = false;
                self.dashboard_mode_rx = None;
                self.battery_ec_rx = None;
                self.display_summary_rx = None;
                self.power_inlet_probe_rx = None;
                self.ac_inlet = AcInletState::Unknown;
                self.usb_c_pd_active = false;
                self.usb_c_pd_watts = None;
                self.mode_transition_gen
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                self.state.mode_scheduler.cancel();
                self.suspended = true;
            }
            SessionPowerEvent::ResumeCritical
            | SessionPowerEvent::ResumeInteractive
            | SessionPowerEvent::ResumeAutomatic => {
                self.suspended = false;
                self.last_telemetry_poll = None;
                if self.raw_power_source() == PowerSourceKind::Ac {
                    self.request_power_inlet_probe();
                }
                if self.game_restore_failures != 0 {
                    self.game_restore_at = Some(Instant::now());
                }
            }
        }
        if let Some(host) = &self.lighting_host {
            host.set_display_off(self.suspended || self.display_off);
        }
        let mut resumed = false;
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
                        resumed = true;
                    }
                }
                while let Ok(ev) = events.try_recv() {
                    self.state.apply_hardware_event(ev, now_ms);
                }
            }
        }
        if resumed {
            self.factory_limits_retry_after = None;
            self.display_changed(Instant::now());
            self.begin_session_restore(true);
            if self.windows.is_visible(WindowSurfaceId::GameConfig)
                || self.windows.is_visible(WindowSurfaceId::QuickGaming)
            {
                self.request_tuning_probe();
            }
            self.keyboard_activity.reset_on_wake();
            self.software_idle_dimmed = false;
            self.built_in_dimmed_flag.store(false, Ordering::Release);
            if !self.simulate_mode
                && self.tray_hwnd_raw != 0
            {
                if !self.built_in_keyboard_watcher.is_registered() {
                    // A previous registration failure also removed the tray callback.
                    self.built_in_watcher_dirty = true;
                } else if let Err(err) = self.built_in_keyboard_watcher.recover_after_wake(self.tray_hwnd_raw) {
                    self.log.logger().warn(&format!("Built-in keyboard wake recovery failed: {err}"));
                    self.built_in_watcher_dirty = true;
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

    /// Firmware dGPU Only is active (booted discrete display or BIOS MUX reporting Discrete).
    fn is_bios_discrete_active(&self) -> bool {
        self.last_gpu_capabilities
            .as_ref()
            .is_some_and(|c| c.is_bios_discrete_active)
            || self.gpu_readout.is_some_and(|r| r.bios_discrete_active())
            || self.state.active_mux_mode == Some(GpuMuxMode::Discrete)
            || self.state.active_gpu_tile == Some(GpuModeTile::DgpuOnly)
    }

    fn request_gpu_mode_tile(&mut self, tile: GpuModeTile) {
        if tile == GpuModeTile::IgpuOnly
            && matches!(
                self.state.active_gpu_tile,
                Some(GpuModeTile::IgpuOnly | GpuModeTile::Dgpu | GpuModeTile::DgpuOnly)
            )
        {
            return;
        }
        // One GPU job at a time. A click during a passive readout runs once it lands;
        // clicks during a switch or dialog preparation are ignored.
        if let Some(job) = self.gpu_job.as_ref() {
            if matches!(job.job, GpuJob::Refresh { .. }) {
                self.pending_gpu_request = Some(PendingGpuRequest::Select(tile));
            }
            return;
        }
        // Disabled tiles (for example iGPU Only while DDS routes through the dGPU, or
        // dGPU Only while the NVIDIA adapter is disabled) ignore clicks.
        if self
            .last_gpu_capabilities
            .as_ref()
            .is_some_and(|caps| !enabled_gpu_tiles_from_caps(caps).contains(&tile))
        {
            return;
        }
        // dGPU Only needs the NVIDIA adapter, so iGPU Only must be left first.
        if tile == GpuModeTile::DgpuOnly
            && self.state.active_gpu_tile == Some(GpuModeTile::IgpuOnly)
        {
            return;
        }
        // A GPU switch re-enumerates displays, so an unconfirmed refresh-rate preview is reverted first.
        if self.refresh_confirm_deadline.is_some() {
            self.revert_pending_refresh_rate();
        }
        let bios_discrete = self.is_bios_discrete_active();
        let needs_reboot_confirm = (tile == GpuModeTile::DgpuOnly && !bios_discrete)
            || (bios_discrete && tile == GpuModeTile::Auto);
        if needs_reboot_confirm {
            if self.simulate_mode {
                self.open_gpu_mode_reboot_confirm_dialog(tile, None);
            } else if !self.start_gpu_job(GpuJob::PrepareBios(tile)) {
                self.gpu_switch_failed(tile);
            }
            return;
        }
        if tile == GpuModeTile::IgpuOnly
            && !bios_discrete
            && self.state.active_gpu_tile != Some(GpuModeTile::IgpuOnly)
            && !self.simulate_mode
        {
            if !self.start_gpu_job(GpuJob::PrepareIgpuOnly) {
                self.gpu_switch_failed(tile);
            }
            return;
        }
        self.apply_gpu_mode_tile(tile);
    }

    /// Confirmed BIOS MUX switch submitted from the reboot confirmation dialog.
    fn apply_confirmed_bios_mode_tile(&mut self, tile: GpuModeTile) -> Option<CommandOutcome> {
        if self.start_gpu_job(GpuJob::SwitchConfirmedBios(tile)) {
            return None;
        }
        if matches!(self.backend, HardwareBackendSlot::Production { .. }) {
            if self
                .gpu_job
                .as_ref()
                .is_some_and(|job| matches!(job.job, GpuJob::Refresh { .. }))
            {
                self.pending_gpu_request = Some(PendingGpuRequest::ApplyConfirmedBios(tile));
            }
            return None;
        }
        self.apply_gpu_mode_tile_immediate(tile)
    }

    /// Production switches run on the GPU worker; the simulator applies synchronously.
    fn apply_gpu_mode_tile(&mut self, tile: GpuModeTile) -> Option<CommandOutcome> {
        if self.start_gpu_job(GpuJob::Switch(tile)) {
            return None;
        }
        if matches!(self.backend, HardwareBackendSlot::Production { .. }) {
            if self.gpu_job.as_ref().is_some_and(|job| {
                matches!(job.job, GpuJob::Refresh { .. } | GpuJob::PrepareIgpuOnly)
            }) {
                self.pending_gpu_request = Some(PendingGpuRequest::Apply(tile));
            }
            return None;
        }
        self.apply_gpu_mode_tile_immediate(tile)
    }

    /// Fills the NVIDIA active-application warning (`BuildGpuChangeConfirmationRequest`).
    fn with_active_gpu_apps(
        &self,
        mut spec: CustomModalSpec,
        apps: Option<Vec<String>>,
    ) -> CustomModalSpec {
        use preysense_i18n::StringKey;
        if let Some(apps) = apps.filter(|a| !a.is_empty()) {
            spec.warning_title =
                preysense_i18n::get(self.locale, StringKey::GpuMode_ActiveAppsWarningTitle)
                    .to_owned();
            spec.warning_message =
                preysense_i18n::get(self.locale, StringKey::GpuMode_ActiveAppsWarningNotice)
                    .to_owned();
            spec.warning_items = apps;
        }
        spec
    }

    fn show_custom_modal(&mut self, kind: ActiveModalKind, spec: CustomModalSpec) {
        if kind != ActiveModalKind::RefreshRateConfirm
            && self.active_modal == ActiveModalKind::RefreshRateConfirm
            && self.refresh_confirm_deadline.is_some()
        {
            self.revert_pending_refresh_rate();
        }
        self.active_modal = kind;
        self.windows.close_surface(
            WindowSurfaceId::CustomModalDialog,
            &mut self.state.window_coordinator,
        );
        let mut ctx = ViewContext::new(
            WindowSurfaceId::CustomModalDialog,
            self.resolve_theme(),
            self.locale,
        );
        ctx.reduced_motion = self.reduced_motion;
        self.windows.custom_modal = Some(NativeViewWindow::new(CustomModalView::new(spec), ctx));
        self.open_window(WindowSurfaceId::CustomModalDialog);
    }

    fn gpu_switch_failed(&mut self, tile: GpuModeTile) {
        if self.windows.is_visible(WindowSurfaceId::CustomModalDialog) {
            return;
        }
        use preysense_i18n::StringKey;
        let tr = |key| preysense_i18n::get(self.locale, key).to_owned();
        let spec = CustomModalSpec {
            kind: ModalKind::Warning,
            subtitle: tr(crate::views::common::gpu_tile_label_key(tile)),
            message: tr(StringKey::GpuMode_SwitchFailed),
            confirm_label: Some(tr(StringKey::OK)),
            show_cancel: false,
            ..CustomModalSpec::default()
        };
        self.show_custom_modal(ActiveModalKind::Generic, spec);
    }

    fn open_igpu_only_confirm_dialog(&mut self, active_apps: Option<Vec<String>>) {
        use preysense_i18n::StringKey;
        let tr = |key| preysense_i18n::get(self.locale, key).to_owned();
        let spec = CustomModalSpec {
            kind: ModalKind::Confirm,
            subtitle: tr(StringKey::GpuMode_IgpuOnly_ConfirmTitle),
            message: tr(StringKey::GpuMode_IgpuOnly_ConfirmMessage),
            confirm_label: Some(tr(StringKey::Switch)),
            show_cancel: true,
            is_destructive: false,
            ..CustomModalSpec::default()
        };
        let spec = self.with_active_gpu_apps(spec, active_apps);
        self.show_custom_modal(ActiveModalKind::IgpuOnlyConfirm, spec);
    }

    fn apply_gpu_mode_tile_immediate(&mut self, tile: GpuModeTile) -> Option<CommandOutcome> {
        let was_bios_discrete = self.is_bios_discrete_active();
        let outcome = self.send_command(HardwareCommand::SetGpuModeTile(tile), Some("gpu_mux"));
        if matches!(
            outcome,
            Some(CommandOutcome::Applied | CommandOutcome::NoOp)
        ) {
            self.state.active_gpu_tile = Some(tile);
            if matches!(outcome, Some(CommandOutcome::Applied)) {
                if tile == GpuModeTile::DgpuOnly {
                    self.state.active_mux_mode = Some(GpuMuxMode::Discrete);
                } else if tile == GpuModeTile::Auto && was_bios_discrete {
                    self.state.active_mux_mode = Some(GpuMuxMode::Automatic);
                }
            }
            self.persist_state();
        }
        self.refresh_gpu_capabilities();
        self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
        outcome
    }

    fn open_gpu_mode_reboot_confirm_dialog(
        &mut self,
        tile: GpuModeTile,
        active_apps: Option<Vec<String>>,
    ) {
        use preysense_i18n::StringKey;
        let tr = |key| preysense_i18n::get(self.locale, key).to_owned();
        let message = match tile {
            GpuModeTile::Auto => tr(StringKey::GpuMode_RestartAuto),
            GpuModeTile::DgpuOnly => tr(StringKey::GpuMode_RestartDgpuOnly),
            _ => return,
        };
        let subtitle = tr(crate::views::common::gpu_tile_label_key(tile));
        let spec = CustomModalSpec {
            kind: ModalKind::Confirm,
            subtitle,
            message,
            confirm_label: Some(tr(StringKey::GpuMode_ApplyAndRestart)),
            show_cancel: true,
            is_destructive: false,
            ..CustomModalSpec::default()
        };
        let spec = self.with_active_gpu_apps(spec, active_apps);
        self.show_custom_modal(ActiveModalKind::GpuModeRebootConfirm(tile), spec);
    }

    fn restart_to_apply_gpu_mode(&mut self) {
        if self.simulate_mode || cfg!(test) {
            self.log
                .logger()
                .info("BIOS GPU mode change staged; restart skipped in simulate/test mode.");
            return;
        }
        // /t 0 and no comment to avoid a second Windows dialog; no /f so apps can save work.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        use std::os::windows::process::CommandExt;
        if let Err(err) = std::process::Command::new("shutdown.exe")
            .args(["/r", "/t", "0"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
        {
            self.log.logger().error(&format!(
                "Failed to trigger restart for GPU mode change: {err}"
            ));
        }
    }

    fn open_refresh_rate_confirm_dialog(&mut self) {
        let spec = CustomModalSpec {
            kind: ModalKind::Confirm,
            subtitle: "Keep these display settings?".to_owned(),
            message: Self::format_refresh_confirm_message(REFRESH_CONFIRM_TIMEOUT.as_secs()),
            confirm_label: Some("Keep changes".to_owned()),
            secondary_label: Some("Revert".to_owned()),
            show_cancel: false,
            is_destructive: false,
            ..CustomModalSpec::default()
        };
        self.show_custom_modal(ActiveModalKind::RefreshRateConfirm, spec);
    }

    fn execute_battery_calibration(&mut self, enable: bool) {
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
            self.pending_battery_calibration = Some(enable);
            let id = RequestId(self.next_request_id);
            self.next_request_id = self.next_request_id.wrapping_add(1);
            self.battery_write_rx.push(runtime.transaction(move |rt| {
                let resp = rt.handle_command(CommandEnvelope {
                    request_id: id,
                    expected_generation: Some(rt.coordinator().state().generation),
                    supersede_key: Some("battery_cal".into()),
                    command: HardwareCommand::SetBatteryCalibration(enable),
                });
                let res = if matches!(resp.outcome, CommandOutcome::Applied | CommandOutcome::NoOp)
                {
                    Ok(ControlWriteOutcome::Done)
                } else {
                    Err(format!("{:?}", resp.outcome))
                };
                (BatteryWriteKind::Calibration(enable), res)
            }));
        } else {
            let outcome = self.send_command(
                HardwareCommand::SetBatteryCalibration(enable),
                Some("battery_cal"),
            );
            if matches!(outcome, Some(CommandOutcome::Applied | CommandOutcome::NoOp)) {
                self.battery_calibration_active = enable;
            }
            self.refresh_battery_calibration_cache();
            self.sync_open_window_snapshots(WindowSurfaceId::Battery);
        }
    }

    fn keep_pending_refresh_rate(&mut self) {
        if let Some(hz) = self.state.pending_refresh_rate_hz.take() {
            self.accepted_refresh_rate_hz = Some(hz);
        }
        self.previous_refresh_rate_hz = None;
        self.preview_monitor = None;
        self.refresh_confirm_deadline = None;
        self.active_modal = ActiveModalKind::Generic;
        self.windows.close_surface(
            WindowSurfaceId::CustomModalDialog,
            &mut self.state.window_coordinator,
        );
        self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
    }

    fn revert_pending_refresh_rate(&mut self) {
        self.clear_or_revert_pending_refresh_rate(true);
    }

    fn clear_or_revert_pending_refresh_rate(&mut self, revert_hardware: bool) {
        let target = self.previous_refresh_rate_hz.take();
        let selected = self.state.pending_refresh_rate_hz.take();
        let monitor = self.preview_monitor.take();
        self.refresh_confirm_deadline = None;
        self.active_modal = ActiveModalKind::Generic;
        if let Some(prev_hz) = target {
            self.accepted_refresh_rate_hz = Some(prev_hz);
            if revert_hardware
                && let (Some(hz), Some(monitor)) = (selected, monitor)
            {
                self.write_display_refresh(monitor, prev_hz, hz);
            }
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
        if self.refresh_confirm_deadline.is_some() {
            self.revert_pending_refresh_rate();
        }
        let can_restore_game = match &self.backend {
            HardwareBackendSlot::Production { runtime, .. } => runtime.is_locally_owned(),
            HardwareBackendSlot::Simulator(_) => true,
        };
        if self.game_session.is_active() {
            if can_restore_game {
                let _ = self.restore_active_game_session();
            } else {
                self.restore_os_game_overrides_on_shutdown();
            }
        }
        self.shut_down = true;
        // Close all visible windows before joining background workers or stopping
        // hardware services so Quit dismisses the UI immediately instead of freezing.
        if let Some(mut host) = self.mode_toast_layered.take() {
            host.shutdown();
        }
        self.windows.close_all();
        self.mode_policy = None;
        self.mode_policy_rx = None;
        self.manual_mode_rx = None;
        self.pending_gpu_cap = None;
        self.gpu_cap_rx = None;
        self.gpu_cap_gen = self.gpu_cap_gen.wrapping_add(1);
        self.cancel_game_pl1_verify();
        self.session_policy_gen = self.session_policy_gen.wrapping_add(1);
        self.policy_write_gen
            .store(self.session_policy_gen, Ordering::Release);
        self.startup_query.finish_no_drain();
        self.epo_query.finish_no_drain();
        self.epo_action_query.finish_no_drain();
        self.boot_query.finish_no_drain();
        if let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend {
            runtime.stop();
        }
        self.game_hook = None;
        self.built_in_keyboard_watcher.dispose();
        self.cancel_active_discovery();
        self.shutdown_update_flow();
        self.gpu_cancel.store(true, Ordering::Release);
        self.gpu_job = None;
        self.pending_gpu_request = None;
        self.display_summary_rx = None;
        if let Some(writer) = self.display_writer.as_ref() {
            writer.stop();
        }
        self.battery_worker = None;
        self.next_battery_details_poll = None;
        self.cancel_lighting_restore();
        if let Some(host) = self.lighting_host.take() {
            let _ = host.shutdown();
        }
        let recovered_by_owner = matches!(&self.backend, HardwareBackendSlot::Production { runtime, .. } if runtime.failed());
        self.fan_window_telemetry.dispose();
        self.overlay.shutdown();
        self.overlay.wait_for_pending_etw_ops();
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
                if !recovered_by_owner && !runtime.was_restored() {
                    let _ = runtime.shutdown_and_restore();
                }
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
    run_native_app_with_options(options, None, false)
}

/// Runs the native Win32 application lifecycle with optional `--open=<surface>` and `--trace-actions`.
pub fn run_native_app_with_options(
    options: AppHostOptions,
    open_surface: Option<WindowSurfaceId>,
    trace_actions: bool,
) -> i32 {
    let _ = enable_per_monitor_v2_dpi_awareness();

    let instance_guard = match SingleInstanceGuard::acquire() {
        Ok(guard) if guard.is_primary() => guard,
        _ => {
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
    core.set_trace_actions(trace_actions);
    core.log.install_panic_hook();

    let wake_handle = instance_guard.wake_event_handle();
    let motion = preysense_ui::window::MotionPump::install();

    // Create, show, and synchronously paint Dashboard before tray/hook/watcher IPC
    // so the user sees the window immediately instead of waiting on Explorer or hooks.
    let showed_dashboard_early = open_surface.is_none() && !options.start_minimized;
    if showed_dashboard_early {
        core.show_dashboard_surface_only();
    }

    core.sync_game_watcher_lifecycle();

    let is_light_theme = core.resolve_theme().is_light;
    let mut tray_appearance =
        TrayAppearanceTracker::new(core.locale, core.state.theme, is_light_theme);
    let tray_cfg = TrayHostConfig {
        tooltip: format!("PreySense • v{}", preysense_defs::APP_VERSION),
        locale: core.locale,
        is_light_theme,
        icon_path: None,
        install_keyboard_hook: options.simulate.is_none(),
        retain_d3d11_module: false,
        predator_bindings: predator_bindings_from_config(&core.store.shared_snapshot()),
    };
    let Some(mut tray) = TrayHost::create(tray_cfg) else {
        core.log.logger().critical("Failed to create TrayHost.");
        core.shutdown();
        return 1;
    };
    let wake = tray.wake_handle_raw();
    let agent = crate::agent_transport::serve(move || crate::tray_host::post_tray_wake(wake))
        .map_err(|err| core.log.logger().warn(&format!("Agent interface unavailable: {err}")))
        .ok();
    let mut hid_loop: Option<HidModeKeyLoop> = None;
    let mut turbo_watcher_ref: Option<Arc<TurboKeyWatcher>> = None;
    if options.simulate.is_none() {
        core.set_tray_hwnd(tray.wake_handle_raw());
        if let HardwareBackendSlot::Production { runtime, .. } = &mut core.backend
            && let Err(err) = runtime.start(TELEMETRY_POLL_INTERVAL, tray.wake_handle_raw())
        {
            core.log
                .logger()
                .critical(&format!("Could not start hardware owner: {err}"));
            core.shutdown();
            return 1;
        }
        if let Some(hook) = tray.keyboard_hook() {
            hook.bind_backlight(
                Arc::clone(&core.keyboard_activity),
                Arc::clone(&core.built_in_dimmed_flag),
                Arc::clone(&core.built_in_wake_pending),
            );
        }
        let handler = core.sync_built_in_keyboard_watcher(tray.keyboard_hook());
        tray.set_raw_input_handler(handler);
        let _ = core.take_built_in_watcher_dirty();
        core.sync_global_hotkeys(tray.hotkeys_mut());
        let coordinator = Arc::clone(crate::tray_host::shared_hotkey_coordinator());
        let turbo_watcher = Arc::new(TurboKeyWatcher::new(Arc::clone(&coordinator)));
        let wake_hwnd = tray.wake_handle_raw();
        let mode_tx = tray.event_sender();
        turbo_watcher.set_on_turbo_key(move |_| {
            let _ = mode_tx.try_send(TrayEvent::ModeKeyPressed);
            crate::tray_host::post_tray_wake(wake_hwnd);
        });
        let power_tx = tray.event_sender();
        turbo_watcher.set_on_power_source(move |_| {
            let _ = power_tx.try_send(TrayEvent::PowerStatusChanged);
            crate::tray_host::post_tray_wake(wake_hwnd);
        });
        if let Err(err) = turbo_watcher.start() {
            core.log
                .logger()
                .warn(&format!("ACPI/WMI mode key watcher unavailable: {err}"));
        }
        turbo_watcher_ref = Some(Arc::clone(&turbo_watcher));
        let dash_tx = tray.event_sender();
        let bri_tx = tray.event_sender();
        match HidModeKeyLoop::start(
            turbo_watcher,
            coordinator,
            move || {
                let _ = dash_tx.try_send(TrayEvent::PredatorChord(HotkeyAction::Dashboard));
                crate::tray_host::post_tray_wake(wake_hwnd);
            },
            move |delta| {
                let _ = bri_tx.try_send(TrayEvent::BrightnessDelta(delta));
                crate::tray_host::post_tray_wake(wake_hwnd);
            },
        ) {
            Ok(loop_handle) => hid_loop = Some(loop_handle),
            Err(err) => core
                .log
                .logger()
                .warn(&format!("HID mode key watcher unavailable: {err}")),
        }
        if tray.keyboard_hook().is_none() {
            core.log
                .logger()
                .warn("Global WH_KEYBOARD_LL hook failed to install; Predator key relies on HID.");
        }
    }
    if let Some(surface) = open_surface {
        core.open_window(surface);
    } else if showed_dashboard_early {
        core.sync_dashboard_after_show();
    } else if !options.start_minimized {
        core.show_dashboard();
    }
    core.start_update_scheduler();
    if options.simulate.is_none() {
        if !cfg!(feature = "experimental") {
            core.startup_query
                .request_cancellable(core.tray_hwnd_raw, |cancel| {
                    startup_task_cancellable(None, cancel)
                });
        }
        core.begin_session_restore(false);
        // Always wake the dGPU once at startup to probe fresh DDS/NVPCF/NVML capabilities
        // (even when starting minimized to tray or when cached defaults exist).
        core.begin_startup_gpu_capability_probe();
        // Start lighting discovery immediately instead of waiting on WMI session restore;
        // finish_session_restore keeps mode-linked repaint active if the mode changes.
        core.begin_startup_lighting_restore(Instant::now());
    } else {
        core.sync_startup_telemetry_demand();
    }

    let mut msg = MSG::default();
    let mut quit = false;
    let mut show_requested = false;
    let mut waiting_for_sample = false;
    let mut deferred_tray_events: Vec<TrayEvent> = Vec::new();
    let mut tray_retry_attempts: u32 = 0;
    let mut tray_retry_at = (!tray.is_icon_added()).then(|| {
        core.log
            .logger()
            .warn("Tray icon registration failed at startup; retrying.");
        Instant::now() + Duration::from_secs(1)
    });
    while !quit || core.gpu_switch_in_progress() || waiting_for_sample {
        if quit {
            // Dismiss all windows immediately even if shutdown waits for an in-flight
            // GPU switch or hardware owner transaction to settle.
            if let Some(mut host) = core.mode_toast_layered.take() {
                host.shutdown();
            }
            core.windows.close_all();
            core.gpu_cancel.store(true, Ordering::Release);
            if let Some(job) = core.gpu_job.as_ref()
                && !matches!(job.poll(), GpuJobPoll::Pending)
            {
                core.gpu_job = None;
            }
            if !core.gpu_switch_in_progress() && !waiting_for_sample {
                break;
            }
        }
        if let HardwareBackendSlot::Production { runtime, .. } = &mut core.backend {
            runtime.park(core.suspended);
        }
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
        let telemetry_tick = core.telemetry_poll_deadline(now);
        let lighting_anim_tick = (!quit)
            .then(|| core.lighting_animation_deadline(now))
            .flatten();
        let idle_dim_tick = core.software_idle_deadline(now);
        let toast_tick = core.mode_toast_deadline();
        let focus_tick = core.focus_loss_hide_deadline;
        let next_deadline = [
            core.store.next_flush_deadline(),
            core.agent_sample_until,
            refresh_tick,
            mode_tick,
            telemetry_tick,
            idle_dim_tick,
            focus_tick,
            core.mode_lighting_restore_at,
            core.auto_refresh_retry_at.filter(|_| !core.suspended),
            core.display_deadline(now),
            core.gpu_cap_deadline(),
            core.game_pl1_verify_deadline(),
            core.update_check_deadline(),
            core.lighting_restore_deadline(now),
            tray_retry_at,
            core.game_restore_at
                .filter(|_| !core.suspended && core.session_restore_rx.is_none()),
            core.game_tracking
                .retry_at
                .filter(|_| !core.suspended && core.session_restore_rx.is_none()),
        ]
        .into_iter()
        .flatten()
        .min();
        // Window motion, toast fades, and preview rendering share the loop's
        // single capped 60 Hz wait timeout (zero wakeups when idle, no high-res timer).
        let frame_at = motion
            .deadline()
            .into_iter()
            .chain(lighting_anim_tick)
            .chain(toast_tick.filter(|_| !quit))
            .min();
        let work_at = next_deadline.filter(|_| !waiting_for_sample && !quit);
        let timeout_ms = work_at
            .into_iter()
            .chain(frame_at)
            .min()
            .map_or(INFINITE, |dl| {
                dl.saturating_duration_since(Instant::now())
                    .as_nanos()
                    .div_ceil(1_000_000)
                    .min(u128::from(INFINITE - 1)) as u32
            });
        {
            let handles = [wake_handle.unwrap_or_default()];
            let count = usize::from(wake_handle.is_some());
            // SAFETY: `wake_handle` outlives the wait. Idle windows sleep with `INFINITE`.
            let wait = unsafe {
                MsgWaitForMultipleObjectsEx(
                    (count > 0).then_some(&handles[..count]),
                    timeout_ms,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                )
            };
            motion.dispatch_due(Instant::now());
            if wake_handle.is_some() && wait == WAIT_OBJECT_0 {
                show_requested = true;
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
        }
        if let HardwareBackendSlot::Production { runtime, .. } = &mut core.backend {
            if !runtime.running() {
                core.log
                    .logger()
                    .critical("Hardware owner stopped. Exiting after firmware recovery.");
                runtime.stop();
                break;
            }
            waiting_for_sample = !runtime.try_resume();
            if waiting_for_sample {
                let now_wait = Instant::now();
                if let Some(host) = core.mode_toast_layered.as_mut() {
                    host.tick(now_wait);
                    if !host.is_visible() {
                        core.mode_toast_layered = None;
                    }
                }
                if !quit && lighting_anim_tick.is_some() {
                    core.poll_lighting_animation_tick(now_wait);
                }
                if std::mem::take(&mut show_requested) {
                    core.show_dashboard_surface_only();
                    core.dashboard_sync_pending = true;
                }
                core.poll_non_hardware_os_queries();
                if core.drain_non_hardware_window_actions() {
                    quit = true;
                }
                core.flush_due_settings(now_wait);
                for evt in tray.drain_events() {
                    match evt {
                        TrayEvent::QuitRequested => {
                            quit = true;
                        }
                        TrayEvent::ShowDashboard | TrayEvent::WakeEventSignaled => {
                            core.show_dashboard_surface_only();
                            core.dashboard_sync_pending = true;
                        }
                        TrayEvent::TaskbarCreated if !tray.is_icon_added() => {
                            tray_retry_attempts = 0;
                            tray_retry_at = Some(now_wait + Duration::from_secs(1));
                        }
                        other => deferred_tray_events.push(other),
                    }
                }
                continue;
            }
            if quit {
                continue;
            }
            core.poll_os_queries();
            if std::mem::take(&mut core.dashboard_sync_pending) {
                core.sync_dashboard_after_show();
            }
            if std::mem::take(&mut core.settings_hw_sync_pending) {
                core.finish_settings_open_hw_sync();
            }
            core.receive_telemetry(Instant::now());
            core.finish_owner_mode();
            core.finish_session_restore();
            core.apply_deferred_mode_key();
        }
        if std::mem::take(&mut show_requested) {
            core.show_dashboard();
        }
        let now = Instant::now();
        core.flush_due_settings(now);
        core.check_refresh_confirm_timeout(now);
        if core.auto_refresh_retry_at.is_some_and(|at| now >= at) {
            core.auto_refresh_retry_at = None;
            if !core.suspended
                && !core.shut_down
                && core.live_mode_power_source() == PowerSourceKind::Battery
                && core.store.read(|cfg| cfg.display.auto_refresh_rate)
            {
                core.apply_auto_refresh_rate_for_source(PowerSourceKind::Battery);
            }
        }
        core.poll_pending_power_mode(now_ns() / 1_000_000);
        if !quit {
            core.process_agent_requests(agent.as_ref(), now);
        }
        core.poll_demanded_telemetry_tick(now);
        core.poll_lighting_animation_tick(now);
        core.poll_software_backlight_idle();
        if tray_retry_at.is_some_and(|dl| now >= dl) {
            if tray.is_icon_added() || tray.retry_add_icon() {
                core.log.logger().info("Tray icon registered.");
                tray_retry_at = None;
                tray_retry_attempts = 0;
            } else {
                tray_retry_attempts = tray_retry_attempts.saturating_add(1);
                if tray_retry_attempts < 8 {
                    let delay_s = (1u64 << tray_retry_attempts.min(4)).min(15);
                    tray_retry_at = Some(now + Duration::from_secs(delay_s));
                } else {
                    core.log
                        .logger()
                        .warn("Tray icon registration exhausted retries; waiting for TaskbarCreated.");
                    tray_retry_at = None;
                }
            }
        }
        if options.simulate.is_none() && core.take_built_in_watcher_dirty() {
            let handler = core.sync_built_in_keyboard_watcher(tray.keyboard_hook());
            tray.set_raw_input_handler(handler);
        }

        for evt in std::mem::take(&mut deferred_tray_events)
            .into_iter()
            .chain(tray.drain_events())
        {
            if matches!(evt, TrayEvent::HidDeviceChanged { arrived: true })
                && let Some(loop_handle) = hid_loop.as_ref()
            {
                loop_handle.notify_device_arrived();
            }
            if matches!(evt, TrayEvent::TaskbarCreated) && !tray.is_icon_added() {
                tray_retry_attempts = 0;
                tray_retry_at = Some(now + Duration::from_secs(1));
            }
            if core.handle_tray_event(evt) {
                quit = true;
            }
        }
        if core.drain_window_actions() {
            quit = true;
        }
        tray_appearance.sync(&mut core, |locale, is_light| {
            tray.update_theme_and_locale(locale, is_light);
        });
        if let Some(capture_cmd) = core.take_capture_cmd()
            && let Some(hook) = tray.keyboard_hook()
        {
            match capture_cmd {
                Some(predator_chord) => {
                    let _ = hook.begin_capture(predator_chord);
                }
                None => hook.end_capture(),
            }
        }
        if options.simulate.is_none() && core.take_hotkeys_dirty() {
            let cfg_snap = core.store.shared_snapshot();
            if let Some(hook) = tray.keyboard_hook() {
                hook.update_bindings(predator_bindings_from_config(&cfg_snap));
            }
            core.sync_global_hotkeys(tray.hotkeys_mut());
        }
        if quit {
            continue;
        }
        core.poll_game_events();
        core.poll_focus_loss_hide(Instant::now());
        core.poll_background_tasks();
        if core.poll_update_flow() {
            quit = true;
            continue;
        }
        core.poll_lighting_restore(Instant::now());
        core.poll_mode_lighting_restore(Instant::now());
        core.dispatch_mode_policy();
        core.poll_gpu_cap(Instant::now());
        core.poll_game_pl1_verify(Instant::now());
        core.dispatch_staged_mode();
    }

    // Hide every surface immediately so Quit feels instant while hardware
    // restoration, watcher teardown, and config flushing complete.
    core.windows.close_all();
    core.overlay.shutdown();
    core.hotkey_sync.unregister_all(tray.hotkeys_mut());
    if let Some(watcher) = turbo_watcher_ref.take() {
        watcher.stop();
    }
    if let Some(mut loop_handle) = hid_loop.take() {
        let _ = loop_handle.stop();
    }
    drop(agent);
    drop(tray);
    core.shutdown();
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn owner_result_survives_an_unrelated_wake() {
        let (tx, rx) = mpsc::channel();
        let mut pending = Some(rx);
        assert_eq!(take_ready(&mut pending), None);
        tx.send(42).unwrap();
        assert_eq!(take_ready(&mut pending), Some(42));
        assert!(pending.is_none());
        let (tx, rx) = mpsc::channel::<u8>();
        drop(tx);
        pending = Some(rx);
        assert_eq!(take_ready(&mut pending), None);
        assert!(pending.is_none());
    }

    #[test]
    fn battery_boot_rechecks_high_rate_once_and_yields_to_manual_selection() {
        use preysense_core::display::DisplayRefreshOutcome as O;
        let (mut core, dir) = simulated_test_core("battery_boot_refresh");
        let HardwareBackendSlot::Simulator(sim) = &mut core.backend else {
            unreachable!()
        };
        sim.power_source = PowerSourceKind::Battery;
        core.store
            .update(|cfg| cfg.display.auto_refresh_rate = true)
            .unwrap();
        let now = Instant::now();
        let battery = PowerSourceKind::Battery;
        let noop = |refresh_hz| O::NoOp {
            display_id: "internal".into(),
            refresh_hz,
        };
        for result in [noop(240), O::Failed("transient display change".into())] {
            core.auto_refresh_retry_pending = true;
            core.finish_auto_refresh(battery, &result, now);
            assert_eq!(
                core.auto_refresh_retry_at.take(),
                Some(now + Duration::from_secs(5))
            );
            core.finish_auto_refresh(battery, &result, now);
            assert!(core.auto_refresh_retry_at.is_none());
        }
        core.auto_refresh_retry_pending = true;
        core.finish_auto_refresh(battery, &noop(60), now);
        assert!(core.auto_refresh_retry_at.is_none());
        core.auto_refresh_retry_pending = true;
        core.finish_auto_refresh(battery, &noop(240), now);
        core.handle_view_action(ViewAction::SelectRefreshRateHz(120));
        assert!(core.auto_refresh_retry_at.is_none());
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn display_events_debounce_and_reject_stale_summaries() {
        let (mut core, dir) = simulated_test_core("display_events");
        core.display_summary = None;
        let now = Instant::now();
        let (tx, rx) = mpsc::channel();
        core.display_summary_rx = Some((core.display_summary_epoch, rx));
        core.display_changed(now);
        core.display_changed(now + DISPLAY_SETTLE);
        assert!(core.display_deadline(now).is_none());
        tx.send(ActiveDisplaySummary {
            current_refresh_hz: Some(60),
            ..Default::default()
        })
        .unwrap();
        core.poll_display_tasks();
        assert!(core.display_summary.is_none());
        assert_eq!(core.display_deadline(now), Some(now + DISPLAY_SETTLE * 2));
        core.display_return_guard.begin().complete();
        core.poll_display_change(now + DISPLAY_SETTLE * 2);
        assert!(core.display_refresh_at.is_none());
        assert!(core.display_return_guard.is_engaged());
        core.suspended = true;
        assert!(core.display_deadline(now).is_none());
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_simulate_cli_flag_cleanly() {
        let args = vec![
            "--minimized".to_owned(),
            "--simulate=sleeping-dgpu".to_owned(),
        ];
        let (rest, sim) = extract_simulate_flag_checked(&args).expect("valid simulate flag");
        assert_eq!(rest, vec!["--minimized"]);
        assert_eq!(sim, Some(SimulatorScenario::SleepingDgpu));

        let bare = vec!["--simulate".to_owned(), "--render-bmp=Hotkeys".to_owned()];
        assert!(extract_simulate_flag_checked(&bare).is_err());

        let invalid = vec!["--simulate=not-a-model".to_owned()];
        assert!(extract_simulate_flag_checked(&invalid).is_err());
    }

    #[test]
    fn failed_mode_return_keeps_previous_mode_until_retry() {
        let (mut core, dir) = simulated_test_core("mode_retry");
        core.state.active_mode = PowerMode::Turbo;
        core.mode_key_previous_mode = Some(PowerMode::Quiet);
        let mut previous = core.mode_key_previous_mode;
        let target = next_mode_for_behavior(
            core.state.active_mode,
            PowerSourceKind::Ac,
            &PowerMode::ALL,
            ModeKeyBehaviorConfig::ToggleTurbo,
            &mut previous,
        );
        assert_eq!(target, PowerMode::Quiet);
        for outcome in [CommandOutcome::Rejected, CommandOutcome::Applied] {
            core.finish_manual_mode_inner(
                target,
                PowerSourceKind::Ac,
                Some(outcome),
                0,
                None,
                previous,
            );
            if outcome == CommandOutcome::Rejected {
                assert_eq!(core.mode_key_previous_mode, Some(PowerMode::Quiet));
            }
        }
        assert_eq!(core.mode_key_previous_mode, None);
        assert_eq!(core.state.active_mode, PowerMode::Quiet);
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn mode_key_behavior_respects_toggle_and_battery_gating() {
        let mut prev = None;
        // Without prior mode memory, toggling back falls back to Balanced.
        assert_eq!(
            next_mode_for_behavior(
                PowerMode::Balanced,
                PowerSourceKind::Ac,
                &PowerMode::ALL,
                ModeKeyBehaviorConfig::ToggleTurbo,
                &mut prev,
            ),
            PowerMode::Turbo
        );
        assert_eq!(
            next_mode_for_behavior(
                PowerMode::Turbo,
                PowerSourceKind::Ac,
                &PowerMode::ALL,
                ModeKeyBehaviorConfig::ToggleTurbo,
                &mut prev,
            ),
            PowerMode::Balanced
        );
        // Issue #197: Quiet -> Performance -> Quiet and Quiet -> Turbo -> Quiet preserve previous mode.
        assert_eq!(
            next_mode_for_behavior(
                PowerMode::Quiet,
                PowerSourceKind::Ac,
                &PowerMode::ALL,
                ModeKeyBehaviorConfig::TogglePerformance,
                &mut prev,
            ),
            PowerMode::Performance
        );
        assert_eq!(prev, Some(PowerMode::Quiet));
        assert_eq!(
            next_mode_for_behavior(
                PowerMode::Performance,
                PowerSourceKind::Ac,
                &PowerMode::ALL,
                ModeKeyBehaviorConfig::TogglePerformance,
                &mut prev,
            ),
            PowerMode::Quiet
        );
        assert_eq!(prev, None);
        assert_eq!(
            next_mode_for_behavior(
                PowerMode::Quiet,
                PowerSourceKind::Ac,
                &PowerMode::ALL,
                ModeKeyBehaviorConfig::ToggleTurbo,
                &mut prev,
            ),
            PowerMode::Turbo
        );
        assert_eq!(
            next_mode_for_behavior(
                PowerMode::Turbo,
                PowerSourceKind::Ac,
                &PowerMode::ALL,
                ModeKeyBehaviorConfig::ToggleTurbo,
                &mut prev,
            ),
            PowerMode::Quiet
        );
        // On battery, never toggle into AC-only Turbo/Performance modes and clear memory.
        prev = Some(PowerMode::Quiet);
        let batt_next = next_mode_for_behavior(
            PowerMode::Eco,
            PowerSourceKind::Battery,
            &PowerMode::ALL,
            ModeKeyBehaviorConfig::ToggleTurbo,
            &mut prev,
        );
        assert_eq!(prev, None);
        assert_eq!(batt_next, PowerMode::Eco);
    }

    #[test]
    fn unavailable_mode_cannot_be_saved_or_dispatched_by_shortcut() {
        let (mut core, dir) = simulated_test_core("mode_mask");
        core.supported_modes = vec![PowerMode::Quiet, PowerMode::Balanced];
        core.open_window(WindowSurfaceId::Battery);
        core.windows.battery.as_ref().unwrap().with_view(|view| {
            assert_eq!(view.snapshot.available_battery_modes, core.supported_modes);
            assert_eq!(view.snapshot.battery_default_mode, PowerMode::Quiet);
        });
        let before = core.store.read(|cfg| cfg.session.battery_power_mode);
        core.set_default_mode(PowerSourceKind::Battery, PowerMode::Eco);
        assert_eq!(core.store.read(|cfg| cfg.session.battery_power_mode), before);
        core.handle_tray_event(TrayEvent::GlobalHotkey(HotkeyAction::Turbo));
        assert_ne!(core.state.active_mode, PowerMode::Turbo);
        assert!(!core.state.mode_scheduler.is_pending());
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn mode_key_waits_for_confirmed_startup_mode() {
        let (mut core, dir) = simulated_test_core("mode_key_startup");
        let (_tx, rx) = mpsc::channel();
        core.session_restore_rx = Some(rx);
        core.state.active_mode = PowerMode::Balanced;
        core.handle_mode_key();
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        core.state.active_mode = PowerMode::Quiet;
        core.session_restore_rx = None;
        core.apply_deferred_mode_key();
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        assert!(core.deferred_mode_key.is_none());
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn mode_key_uses_supported_modes_and_ignores_duplicate_reports() {
        let (mut core, dir) = simulated_test_core("mode_key_filter");
        core.supported_modes = vec![PowerMode::Quiet, PowerMode::Balanced];
        core.state.active_mode = PowerMode::Balanced;
        let now = Instant::now();
        core.handle_mode_key_at(now);
        assert_eq!(core.state.active_mode, PowerMode::Quiet);
        core.handle_mode_key_at(now + Duration::from_millis(79));
        assert_eq!(core.state.active_mode, PowerMode::Quiet);
        core.handle_mode_key_at(now + Duration::from_millis(80));
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn manual_modes_follow_live_power_and_refresh_open_settings_only_after_confirmation() {
        let dir = std::env::temp_dir().join(format!("preysense_manual_modes_{}", now_ns()));
        fs::create_dir_all(&dir).expect("temp dir");
        let opts = AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::Phn16s71),
            config_path: dir.join("preysense.json"),
            log_dir: Some(dir.clone()),
        };
        let mut core = AppRuntimeCore::open(&opts).expect("open core");
        core.open_window(WindowSurfaceId::Battery);
        let assert_modes = |core: &AppRuntimeCore, ac: PowerMode, battery: PowerMode| {
            core.store.read(|cfg| {
                assert_eq!(cfg.session.ac_power_mode, ac.to_wmi_byte());
                assert_eq!(cfg.session.battery_power_mode, battery.to_wmi_byte());
            });
            core.windows.battery.as_ref().unwrap().with_view(|v| {
                assert_eq!(v.snapshot.battery_default_mode, battery);
            });
        };

        core.handle_view_action(ViewAction::SetPowerMode(PowerMode::Quiet));
        assert_modes(&core, PowerMode::Quiet, PowerMode::Eco);
        // SelectPerformanceMode in Tuning only updates UI selection, never switches hardware.
        core.handle_hw_view_action(HwViewAction::SelectPerformanceMode(PowerMode::Performance));
        assert_modes(&core, PowerMode::Quiet, PowerMode::Eco);
        assert_eq!(core.tuning_selected_mode, Some(PowerMode::Performance));
        core.handle_view_action(ViewAction::SetPowerMode(PowerMode::Performance));
        core.poll_pending_power_mode(core.state.mode_scheduler.cooldown_deadline_ms().unwrap());
        assert_modes(&core, PowerMode::Performance, PowerMode::Eco);
        core.handle_tray_event(TrayEvent::ModeKeyPressed);
        assert_modes(&core, PowerMode::Turbo, PowerMode::Eco);

        // The OS source can change before telemetry or a power broadcast catches up.
        core.backend.simulator_mut().unwrap().power_source = PowerSourceKind::Battery;
        core.handle_tray_event(TrayEvent::GlobalHotkey(HotkeyAction::ModeKey));
        // Turbo isn't available on battery, so C# falls back to Balanced.
        assert_modes(&core, PowerMode::Turbo, PowerMode::Balanced);
        core.handle_tray_event(TrayEvent::PowerStatusChanged);
        core.handle_view_action(ViewAction::SetAcDefaultMode(PowerMode::Performance));
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        core.handle_view_action(ViewAction::SetBatteryDefaultMode(PowerMode::Quiet));
        assert_eq!(core.state.active_mode, PowerMode::Quiet);
        core.handle_view_action(ViewAction::SetBatteryDefaultMode(PowerMode::Balanced));
        core.poll_pending_power_mode(core.state.mode_scheduler.cooldown_deadline_ms().unwrap());
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        assert_modes(&core, PowerMode::Performance, PowerMode::Balanced);
        core.handle_view_action(ViewAction::SetBatteryDefaultMode(PowerMode::Turbo));
        assert_modes(&core, PowerMode::Performance, PowerMode::Balanced);

        core.handle_tray_event(TrayEvent::GlobalHotkey(HotkeyAction::Eco));
        let deadline = core.state.mode_scheduler.cooldown_deadline_ms().unwrap();
        core.backend.simulator_mut().unwrap().power_source = PowerSourceKind::Ac;
        core.poll_pending_power_mode(deadline);
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        core.handle_tray_event(TrayEvent::PowerStatusChanged);
        assert_eq!(core.state.active_mode, PowerMode::Performance);
        assert_modes(&core, PowerMode::Performance, PowerMode::Balanced);
        core.shutdown();
        let saved = ConfigurationStore::open(&opts.config_path).expect("reload settings");
        saved.read(|cfg| {
            assert_eq!(
                cfg.session.ac_power_mode,
                PowerMode::Performance.to_wmi_byte()
            );
            assert_eq!(
                cfg.session.battery_power_mode,
                PowerMode::Balanced.to_wmi_byte()
            );
        });
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_switches_and_automatic_fallbacks_preserve_preferences_but_noop_is_a_selection() {
        let dir = std::env::temp_dir().join(format!("preysense_mode_fallback_{}", now_ns()));
        fs::create_dir_all(&dir).expect("temp dir");
        let opts = AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::UnsupportedLaptop),
            config_path: dir.join("preysense.json"),
            log_dir: Some(dir.clone()),
        };
        let mut core = AppRuntimeCore::open(&opts).expect("open core");
        core.store
            .update(|cfg| {
                cfg.session.ac_power_mode = PowerMode::Quiet.to_wmi_byte();
                cfg.session.battery_power_mode = PowerMode::Turbo.to_wmi_byte();
            })
            .unwrap();
        core.handle_view_action(ViewAction::SetAcDefaultMode(PowerMode::Performance));
        core.persist_state();
        assert_eq!(
            core.store.snapshot().session.ac_power_mode,
            PowerMode::Quiet.to_wmi_byte()
        );

        core.backend.simulator_mut().unwrap().scenario = SimulatorScenario::Phn16s71;
        core.handle_view_action(ViewAction::SetPowerMode(PowerMode::Balanced));
        assert_eq!(
            core.store.snapshot().session.ac_power_mode,
            PowerMode::Balanced.to_wmi_byte()
        );
        core.backend.simulator_mut().unwrap().power_source = PowerSourceKind::Battery;
        core.handle_tray_event(TrayEvent::PowerStatusChanged);
        assert_eq!(core.state.active_mode, PowerMode::Eco);
        assert_eq!(
            core.store.snapshot().session.battery_power_mode,
            PowerMode::Turbo.to_wmi_byte()
        );
        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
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

        // Independent PL1/PL2 tuning action saves cleanly without clamping PL2 >= PL1,
        // and switching to Balanced (after ManualModeScheduler cooldown) applies the saved profile.
        core.handle_hw_view_action(HwViewAction::SaveTuningProfile {
            mode: PowerMode::Balanced,
            apply_windows_power_mode: false,
            windows_power_mode: 1,
            apply_cpu_boost: false,
            cpu_boost_mode: None,
            apply_cpu_limits: true,
            pl1_watts: Some(120),
            pl2_watts: Some(60),
            tau_seconds: Some(4),
            apply_cpu_thermal_limit: false,
            cpu_thermal_limit_celsius: None,
            apply_cpu_processor_policy: false,
            p_core_max_mhz: None,
            e_core_max_mhz: None,
            apply_gpu_limits: true,
            gpu_power_cap_watts: Some(115),
        });
        assert!(!core.handle_view_action(ViewAction::SetPowerMode(PowerMode::Balanced)));
        if let Some(at) = core.state.mode_scheduler.cooldown_deadline_ms() {
            core.poll_pending_power_mode(at);
        }
        let sim = core.backend.simulator().expect("simulator active");
        assert_eq!(sim.cpu_pl1_watts, 120);
        assert_eq!(sim.cpu_pl2_watts, 60);
        assert_eq!(sim.gpu_power_cap_watts, Some(115));

        // Mode key triggers only the transient non-activating ModeToast (Dashboard stays dormant).
        assert!(core.windows.is_visible(WindowSurfaceId::ModeToast));
        assert!(!core.windows.is_visible(WindowSurfaceId::Dashboard));
        let _ = core.handle_view_action(ViewAction::ToastDismissed);

        // Closing unknown/dormant surfaces is safe and leaves open_count at 0.
        core.handle_hw_view_action(HwViewAction::CloseWindow(WindowSurfaceId::FanCurve));
        assert_eq!(core.windows.open_count(), 0);

        // Exercise secondary window persistence and DPAPI sealing.
        let _ = core.handle_view_action(ViewAction::SetUsbChargingCutoff(30));
        core.handle_hw_view_action(HwViewAction::UpdateSteamGridDbApiKey(
            "  test-secret  ".into(),
        ));
        core.handle_hw_view_action(HwViewAction::SetOverlayScale(125));
        core.handle_hw_view_action(HwViewAction::SetLightingBrightness {
            device: crate::views_hw::common::LightingTargetDevice::Keyboard,
            percent: 75,
        });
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
        assert_eq!(core.telemetry_poll_deadline(Instant::now()), None);
        core.refresh_telemetry_for_demand(TelemetryDemand::NONE);
        assert!(core.state.latest_telemetry.is_none());
        if let HardwareBackendSlot::Production { runtime, .. } = &mut core.backend {
            runtime.start(TELEMETRY_POLL_INTERVAL, 0).unwrap();
            let (release, wait) = mpsc::channel();
            let (entered, started) = mpsc::channel();
            let query = runtime.query(move |rt| {
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(3)).unwrap();
                rt.coordinator().state().telemetry_demand
            });
            runtime.park(false);
            started.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(!runtime.try_resume());
            release.send(()).unwrap();
            assert_eq!(
                query.recv_timeout(Duration::from_secs(3)).unwrap(),
                TelemetryDemand::NONE
            );
            let deadline = Instant::now() + Duration::from_secs(3);
            while !runtime.try_resume() {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            assert!(!runtime.coordinator().backend().is_driver_initialized());
        }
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
                let mode = &mut cfg.profiles.mode_mut("Performance").tuning;
                mode.apply_cpu_limits = true;
                mode.cpu_pl1_watts = SparseOverride::Value(66);
                cfg.games.profiles.push(alpha);
                cfg.games.profiles.push(beta);
            })
            .expect("seed profiles");
        core.sync_game_watcher_lifecycle();

        // Game A launch applies Turbo and independent PL1/PL2.
        core.handle_foreground_activation(&ForegroundActivation {
            process_id: 1001,
            start_time_unix_ms: 1001,
            executable_path: PathBuf::from(r"C:\Games\Alpha\Alpha.exe"),
        });
        assert!(core.game_session.is_active());
        assert_eq!(core.state.active_mode, PowerMode::Turbo);
        // Physical Mode key switches mode during active game and updates the game profile;
        // explicit dashboard click remains ignored while the game session is active.
        core.handle_tray_event(TrayEvent::ModeKeyPressed);
        let hotkey_mode = core.state.active_mode;
        assert_eq!(
            core.store.read(|cfg| cfg.games.profiles[0].power_mode),
            hotkey_mode.to_wmi_byte()
        );
        // Restore Turbo via Predator chord so subsequent PL1/PL2 assertions match Turbo baseline.
        core.handle_tray_event(TrayEvent::PredatorChord(HotkeyAction::Turbo));
        if let Some(at) = core.state.mode_scheduler.cooldown_deadline_ms() {
            core.poll_pending_power_mode(at);
        }
        core.handle_view_action(ViewAction::SetPowerMode(PowerMode::Quiet));
        core.persist_state();
        assert_eq!(core.state.active_mode, PowerMode::Turbo);
        core.store.read(|cfg| {
            assert_eq!(
                cfg.session.active_power_mode,
                PowerMode::Balanced.to_wmi_byte()
            );
            assert_eq!(cfg.session.ac_power_mode, PowerMode::Balanced.to_wmi_byte());
        });
        assert_eq!(core.backend.simulator().expect("sim").cpu_pl1_watts, 110);
        assert_eq!(core.backend.simulator().expect("sim").cpu_pl2_watts, 70);

        let mut edit = GameEdit {
            game_id: "game-a".into(),
            generation: core.game_session.generation(),
            tuning: core
                .store
                .read(|cfg| GameTuning::read(&cfg.games.profiles[0])),
        };
        edit.tuning.overrides.pl1 = Some(80);
        core.handle_hw_view_action(HwViewAction::ApplyQuickTuningSession(edit.clone()));
        assert_eq!(core.backend.simulator().unwrap().cpu_pl1_watts, 80);
        assert_eq!(
            core.store.read(|cfg| cfg.games.profiles[0].cpu_pl1_watts),
            Some(110)
        );
        assert!(core.game_session.has_temporary_overrides());
        core.handle_hw_view_action(HwViewAction::SaveQuickTuningProfile(edit.clone()));
        assert_eq!(
            core.store.read(|cfg| cfg.games.profiles[0].cpu_pl1_watts),
            Some(80)
        );
        assert!(!core.game_session.has_temporary_overrides());
        assert_eq!(
            core.store
                .read(|cfg| cfg.games.profiles[0].display_name.clone()),
            "Alpha"
        );
        // Alt-tab while Game A PID is still alive preserves the session.
        core.handle_foreground_activation(&ForegroundActivation {
            process_id: 2002,
            start_time_unix_ms: 2002,
            executable_path: PathBuf::from(r"C:\Windows\explorer.exe"),
        });
        assert!(core.game_session.is_active());
        assert_eq!(core.state.active_mode, PowerMode::Turbo);

        // Switch directly to Game B: keeps original pre-game baseline (Balanced).
        core.handle_foreground_activation(&ForegroundActivation {
            process_id: 3003,
            start_time_unix_ms: 3003,
            executable_path: PathBuf::from(r"C:\Games\Beta\Beta.exe"),
        });
        assert_eq!(core.backend.simulator().unwrap().cpu_pl1_watts, 66);
        edit.tuning.overrides.pl1 = Some(175);
        core.handle_hw_view_action(HwViewAction::SaveQuickTuningProfile(edit));
        assert_eq!(core.backend.simulator().unwrap().cpu_pl1_watts, 66);
        assert_eq!(
            core.store.read(|cfg| cfg.games.profiles[0].cpu_pl1_watts),
            Some(80)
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

        // Only a confirmed exit ends the active session.
        core.handle_game_process_exit(3003);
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
        assert_eq!(core.accepted_refresh_rate_hz, Some(60));
        assert!(core.windows.custom_modal.is_none());
        let _ = core.handle_view_action(ViewAction::SelectRefreshRateHz(165));
        assert_eq!(core.active_modal, ActiveModalKind::RefreshRateConfirm);
        let _ = core.handle_view_action(ViewAction::ModalSecondary);
        assert_eq!(core.state.pending_refresh_rate_hz, None);
        assert_eq!(core.accepted_refresh_rate_hz, Some(60));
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

        // Diagnostics generate report refreshes and exports sanitized markdown beside log dir.
        let _ = core.handle_view_action(ViewAction::GenerateDiagnosticsReport);
        assert!(dir.join("preysense-diagnostics.md").exists());

        // Opt-in lighting brightness shortcuts: rapid presses step sequentially from pending config,
        // and native Fn linking skips Keyboard to avoid firmware double-stepping.
        let _ = core.store.update(|cfg| {
            cfg.hotkeys.lighting.custom_enabled = true;
            cfg.hotkeys.lighting.link_factory_fn_keys = true;
            cfg.hotkeys.lighting.set_device_shortcut(
                "light_bar",
                false,
                SparseField::Value("Ctrl+Alt+End".to_owned()),
            );
            cfg.lighting
                .devices
                .entry("keyboard".to_owned())
                .or_default()
                .brightness = 60;
            cfg.lighting.keyboard.brightness = 60;

            for id in ["keyboard", "light_bar"] {
                cfg.lighting.devices.entry(id.to_owned()).or_default().mode = -1;
            }
            cfg.lighting
                .devices
                .entry("light_bar".to_owned())
                .or_default()
                .brightness = 60;
        });
        core.apply_lighting_brightness_step(LightingBrightnessTarget::Keyboard, -1, false);
        core.apply_lighting_brightness_step(LightingBrightnessTarget::Keyboard, -1, false);
        assert_eq!(
            core.store.read(|c| c.lighting.keyboard.brightness),
            40,
            "consecutive software presses must step from pending value (60 -> 50 -> 40)"
        );
        core.apply_lighting_brightness_step(LightingBrightnessTarget::Linked, -1, true);
        assert_eq!(
            core.store.read(|c| c.lighting.keyboard.brightness),
            40,
            "native Fn link must never double-step Keyboard"
        );
        assert_eq!(
            core.store
                .read(|c| c.lighting.devices["light_bar"].brightness),
            50,
            "native Fn link steps secondary devices along firmware ladder (60 -> 50)"
        );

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
            tau_seconds: Some(12),
            apply_cpu_thermal_limit: false,
            cpu_thermal_limit_celsius: None,
            apply_cpu_processor_policy: true,
            p_core_max_mhz: Some(4800),
            e_core_max_mhz: Some(3600),
            apply_gpu_limits: true,
            gpu_power_cap_watts: Some(115),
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
            native_stages: None,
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
    fn import_discovered_games_dedupes_preserves_existing_sets_timestamp_and_drops_stale_scans() {
        let (mut core, dir) = simulated_test_core("game_import_parity");
        core.store
            .update(|cfg| {
                cfg.games.profiles.push(
                    serde_json::from_value(serde_json::json!({
                        "Id": "existing-steam",
                        "DisplayName": "Custom Portal 2",
                        "ExecutablePath": r"D:\Steam\steamapps\common\Portal 2\portal2.exe",
                        "RuntimeExecutables": [r"D:\Steam\steamapps\common\Portal 2\portal2_win64.exe"],
                        "LaunchTarget": "steam://rungameid/620",
                        "Store": "Steam",
                        "StoreId": "620",
                        "SteamAppId": 620,
                        "IsFavorite": true,
                        "ApplyCpuLimits": true,
                        "CpuPl1Watts": 80,
                        "DateAddedUtc": "2026-01-02T03:04:05Z",
                        "LastPlayedUtc": "2026-02-03T04:05:06Z"
                    }))
                    .unwrap(),
                );
            })
            .unwrap();

        // Confirm config_profile_to_core <-> core_profile_to_config preserve UTC timestamps.
        let rt_core = config_profile_to_core(&core.store.snapshot().games.profiles[0]);
        assert!(rt_core.date_added_unix_ms.is_some());
        assert!(rt_core.last_played_unix_ms.is_some());
        let rt_cfg = core_profile_to_config(&rt_core);
        assert_eq!(rt_cfg.date_added_utc.as_deref(), Some("2026-01-02T03:04:05Z"));
        assert_eq!(rt_cfg.last_played_utc.as_deref(), Some("2026-02-03T04:05:06Z"));

        let new_game = CoreGameProfile {
            id: "new-epic-1".into(),
            display_name: "Alan Wake 2".into(),
            store: Some(CoreGameStorePlatform::Epic),
            store_id: Some("aw2-store".into()),
            launch_target: Some("com.epicgames.launcher://apps/aw2?action=launch&silent=true".into()),
            executable_path: r"D:\Epic\AW2\AlanWake2.exe".into(),
            power_mode: 99, // invalid -> must normalize to Balanced (5)
            ..Default::default()
        };
        let dup_by_store_id = CoreGameProfile {
            id: "other-id".into(),
            display_name: "Portal 2 Duplicate".into(),
            store: Some(CoreGameStorePlatform::Steam),
            store_id: Some("620".into()),
            ..Default::default()
        };
        let dup_by_runtime_exe = CoreGameProfile {
            id: "other-id-2".into(),
            display_name: "Portal 2 Runtime Dup".into(),
            executable_path: r"d:/steam/steamapps/common/portal 2/portal2_win64.exe".into(),
            ..Default::default()
        };
        let dup_in_batch = CoreGameProfile {
            id: "new-epic-2".into(),
            display_name: "Alan Wake 2 Batch Dup".into(),
            store: Some(CoreGameStorePlatform::Epic),
            store_id: Some("aw2-store".into()),
            executable_path: r"D:\Epic\AW2\AlanWake2.exe".into(),
            ..Default::default()
        };

        core.handle_hw_view_action(HwViewAction::ImportDiscoveredGames(vec![
            dup_by_store_id,
            dup_by_runtime_exe,
            new_game.clone(),
            dup_in_batch,
        ]));

        let profiles = core.store.snapshot().games.profiles.clone();
        assert_eq!(profiles.len(), 2);
        // Existing profile customizations are completely preserved.
        assert_eq!(profiles[0].display_name, "Custom Portal 2");
        assert!(profiles[0].is_favorite);
        assert_eq!(profiles[0].cpu_pl1_watts, Some(80));
        // Newly added profile got valid default mode and DateAddedUtc.
        assert_eq!(profiles[1].id, "new-epic-1");
        assert_eq!(profiles[1].power_mode, 5);
        assert!(profiles[1].date_added_utc.is_some());

        // Re-importing the exact same batch is idempotent.
        core.handle_hw_view_action(HwViewAction::ImportDiscoveredGames(vec![new_game]));
        assert_eq!(core.store.snapshot().games.profiles.len(), 2);

        // ScanDirectories persistence deduplicates case-insensitively.
        core.handle_hw_view_action(HwViewAction::UpdateScanDirectories(vec![
            r"D:\Games".into(),
            r"d:\games".into(),
            "  ".into(),
            r"E:\MoreGames".into(),
        ]));
        assert_eq!(
            core.store.snapshot().games.scan_directories,
            vec![r"D:\Games", r"E:\MoreGames"]
        );

        // Stale discovery result with an outdated generation is dropped cleanly.
        let (tx, rx) = mpsc::channel();
        let stale_gen = core.discovery_gen;
        core.discovery_gen = core.discovery_gen.wrapping_add(1);
        core.discovery_rx = Some((stale_gen, rx));
        tx.send(DiscoveryBatch {
            profiles: vec![CoreGameProfile {
                id: "stale-game".into(),
                display_name: "Stale".into(),
                executable_path: r"D:\Stale\stale.exe".into(),
                ..Default::default()
            }],
            failed_stores: Vec::new(),
        })
        .unwrap();
        core.poll_background_tasks();
        assert!(core.discovery_rx.is_none());

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn populated_multi_store_e2e_discovers_imports_restarts_dedupes_and_resolves_launches() {
        use preysense_core::games::importers::{
            XboxPackageLookup, import_epic_games, import_gog_from_directories, import_steam_games,
            import_xbox_games,
        };
        use preysense_core::games::launcher::build_launch_request;
        use preysense_core::games::matcher::GameProfileMatcher;
        use preysense_core::games::store_discovery::{GameStoreDiscovery, StoreSourceEntry};

        struct FakeXboxLookup(std::collections::HashMap<String, String>);
        impl XboxPackageLookup for FakeXboxLookup {
            fn package_family_names_by_dir(&self) -> std::collections::HashMap<String, String> {
                self.0.clone()
            }
        }

        let (mut core, dir) = simulated_test_core("populated_store_e2e");
        let root = dir.join("stores");

        // 1. Steam multi-library fixture (with ignored 228980 redistributable).
        let steam_root = root.join("Steam");
        let steam_lib2 = root.join("SteamLib2");
        let steam_game_dir = steam_lib2.join("steamapps").join("common").join("Portal2");
        fs::create_dir_all(steam_root.join("steamapps")).unwrap();
        fs::create_dir_all(&steam_game_dir).unwrap();
        fs::write(steam_game_dir.join("portal2.exe"), b"MZ").unwrap();
        fs::write(
            steam_root.join("steamapps").join("libraryfolders.vdf"),
            format!(
                "\"libraryfolders\" {{ \"0\" {{ \"path\" \"{}\" }} \"1\" {{ \"path\" \"{}\" }} }}",
                steam_root.to_string_lossy().replace('\\', "\\\\"),
                steam_lib2.to_string_lossy().replace('\\', "\\\\")
            ),
        )
        .unwrap();
        fs::write(
            steam_root.join("steamapps").join("appmanifest_228980.acf"),
            "\"AppState\" { \"appid\" \"228980\" \"name\" \"Steamworks Common Redistributables\" \"installdir\" \"Steamworks Shared\" }",
        )
        .unwrap();
        fs::write(
            steam_lib2.join("steamapps").join("appmanifest_620.acf"),
            "\"AppState\" { \"appid\" \"620\" \"name\" \"Portal 2\" \"installdir\" \"Portal2\" }",
        )
        .unwrap();

        // 2. Epic fixture (with incomplete install skipped).
        let epic_dir = root.join("EpicManifests");
        let epic_game_dir = root.join("EpicGame");
        fs::create_dir_all(&epic_dir).unwrap();
        fs::create_dir_all(&epic_game_dir).unwrap();
        fs::write(epic_game_dir.join("aw2.exe"), b"MZ").unwrap();
        fs::write(
            epic_dir.join("incomplete.item"),
            r#"{"bIsIncompleteInstall":true,"AppName":"SkipMe","DisplayName":"Skip","InstallLocation":"C:\\Skip"}"#,
        )
        .unwrap();
        fs::write(
            epic_dir.join("aw2.item"),
            format!(
                r#"{{"bIsIncompleteInstall":false,"AppName":"Aw2App","DisplayName":"Alan Wake 2","InstallLocation":"{}","LaunchExecutable":"aw2.exe","CatalogNamespace":"ns","CatalogItemId":"item"}}"#,
                epic_game_dir.to_string_lossy().replace('\\', "\\\\")
            ),
        )
        .unwrap();

        // 3. GOG directory fixture (legacy install without registry key).
        let gog_dir = root.join("GogGames").join("Witcher3");
        fs::create_dir_all(&gog_dir).unwrap();
        fs::write(gog_dir.join("witcher3.exe"), b"MZ").unwrap();
        fs::write(
            gog_dir.join("goggame-1207658924.info"),
            r#"{"gameId":"1207658924","name":"The Witcher 3","playTasks":[{"type":"FileTask","isPrimary":true,"path":"witcher3.exe"}]}"#,
        )
        .unwrap();

        // 4. Xbox fixture (.GamingRoot-style root + MicrosoftGame.Config + AUMID lookup).
        let xbox_root = root.join("XboxGames");
        let xbox_game = xbox_root.join("HaloInfinite").join("Content");
        fs::create_dir_all(&xbox_game).unwrap();
        fs::write(xbox_game.join("HaloInfinite.exe"), b"MZ").unwrap();
        fs::write(
            xbox_game.join("MicrosoftGame.Config"),
            r#"<Game><Identity Name="Microsoft.HaloInfinite" /><ShellVisuals DefaultDisplayName="Halo Infinite" /><ExecutableList><Executable Name="HaloInfinite.exe" Id="Game" /></ExecutableList></Game>"#,
        )
        .unwrap();
        let mut xbox_map = std::collections::HashMap::new();
        xbox_map.insert(
            xbox_game.to_string_lossy().into_owned(),
            "Microsoft.HaloInfinite_8wekyb3d8bbwe".to_owned(),
        );

        let steam_r = steam_root.clone();
        let epic_r = epic_dir.clone();
        let gog_r = gog_dir.clone();
        let xbox_r = xbox_root.clone();
        let sources: Vec<StoreSourceEntry> = vec![
            (
                CoreGameStorePlatform::Steam,
                Box::new(move |c| {
                    Ok(import_steam_games(&steam_r, &[], c)
                        .into_iter()
                        .map(|e| e.to_game_profile())
                        .collect())
                }),
            ),
            (
                CoreGameStorePlatform::Epic,
                Box::new(move |c| {
                    Ok(import_epic_games(&epic_r, &[], c)
                        .into_iter()
                        .map(|e| e.to_game_profile())
                        .collect())
                }),
            ),
            (
                CoreGameStorePlatform::Gog,
                Box::new(move |c| {
                    Ok(import_gog_from_directories(std::slice::from_ref(&gog_r), &[], c)
                        .into_iter()
                        .map(|e| e.to_game_profile())
                        .collect())
                }),
            ),
            (
                CoreGameStorePlatform::Xbox,
                Box::new(move |c| {
                    let lookup = FakeXboxLookup(xbox_map.clone());
                    Ok(
                        import_xbox_games(std::slice::from_ref(&xbox_r), Some(&lookup), &[], c)
                            .into_iter()
                            .map(|e| e.to_game_profile())
                            .collect(),
                    )
                }),
            ),
        ];

        let discovery = GameStoreDiscovery::new(sources);
        let result = discovery.discover(None, None);
        assert!(result.failed_stores.is_empty());
        assert_eq!(result.profiles.len(), 4);

        // Drive through GameDiscoveryView -> ImportDiscoveredGames -> preysense.json.
        let mut view = crate::views_hw::GameDiscoveryView::new(false);
        view.open_for_store_with_directories(None, &[]);
        view.set_results_with_failures(result.profiles.clone(), &[], vec![CoreGameStorePlatform::Epic]);
        assert_eq!(view.candidates.len(), 4);
        assert_eq!(view.selected_count(), 4);
        view.click_import_selected();
        let actions = crate::views_hw::common::HwViewSurface::drain_actions(&mut view);
        for action in actions {
            core.handle_hw_view_action(action);
        }
        let _ = core.store.flush();
        assert_eq!(core.store.snapshot().games.profiles.len(), 4);

        // Simulated restart: reload persisted preysense.json.
        let config_path = core.store.path().to_path_buf();
        let reloaded = preysense_config::schema::ConfigurationStore::open(&config_path)
            .expect("reload persisted config");
        let saved = reloaded.snapshot().games.profiles.clone();
        assert_eq!(saved.len(), 4);

        // Re-running discovery marks all 4 as already added; re-importing is idempotent.
        let saved_core: Vec<CoreGameProfile> = saved.iter().map(config_profile_to_core).collect();
        view.set_results(result.profiles.clone(), &saved_core);
        assert!(view.candidates.iter().all(|c| c.already_exists && !c.selected));
        core.handle_hw_view_action(HwViewAction::ImportDiscoveredGames(result.profiles));
        assert_eq!(core.store.snapshot().games.profiles.len(), 4);

        // Verify launch target resolution & runtime matcher for every store.
        let matcher = GameProfileMatcher::new(&saved_core, false);
        for p in &saved_core {
            assert!(p.date_added_unix_ms.is_some());
            assert_eq!(p.power_mode, 5);
            let req = build_launch_request(p, None);
            assert!(!req.target.is_empty());
            match p.effective_store() {
                CoreGameStorePlatform::Steam => {
                    assert_eq!(req.target, "steam://rungameid/620");
                    assert_eq!(
                        matcher
                            .match_executable(Some(&steam_game_dir.join("portal2.exe").to_string_lossy()))
                            .map(|m| m.display_name.as_str()),
                        Some("Portal 2")
                    );
                }
                CoreGameStorePlatform::Epic => {
                    assert!(req.target.starts_with("com.epicgames.launcher://apps/"));
                }
                CoreGameStorePlatform::Gog => {
                    assert!(req.target.to_ascii_lowercase().ends_with("witcher3.exe"));
                }
                CoreGameStorePlatform::Xbox => {
                    assert_eq!(
                        req.target,
                        "shell:AppsFolder\\Microsoft.HaloInfinite_8wekyb3d8bbwe!Game"
                    );
                }
                _ => panic!("unexpected store"),
            }
        }

        // Verify cooperative cancellation halts discovery immediately without results.
        let cancel = AtomicBool::new(true);
        let cancelled = discovery.discover(None, Some(&cancel));
        assert!(cancelled.profiles.is_empty());
        assert!(cancelled.failed_stores.is_empty());

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adapter_presets_match_phn16s71_without_auto_or_135w() {
        let dir = std::env::temp_dir().join(format!(
            "preysense_app_host_adapter_presets_{}_{}",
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
        assert_eq!(core.active_adapter_preset_watts(), vec![180, 230, 330]);

        core.handle_hw_view_action(HwViewAction::SetAdapterPowerLimitPreset(1));
        let snap = core.store.snapshot();
        assert_eq!(
            snap.profiles.adapter_power_limit_watts,
            SparseField::Value(230)
        );
        // Must not fabricate user rated-adapter confirmation on a standard preset write.
        assert_eq!(snap.profiles.adapter_power_limit_confirmed_watts, None);

        // Unconfirmed 330 W preset must be refused without overwriting saved config.
        core.handle_hw_view_action(HwViewAction::SetAdapterPowerLimitPreset(2));
        let snap_330 = core.store.snapshot();
        assert_eq!(
            snap_330.profiles.adapter_power_limit_watts,
            SparseField::Value(230)
        );
        assert_eq!(snap_330.profiles.adapter_power_limit_confirmed_watts, None);

        // Out-of-range preset index must be ignored without clearing config.
        core.handle_hw_view_action(HwViewAction::SetAdapterPowerLimitPreset(99));
        let snap_after = core.store.snapshot();
        assert_eq!(
            snap_after.profiles.adapter_power_limit_watts,
            SparseField::Value(230)
        );
        assert_eq!(
            snap_after.profiles.adapter_power_limit_confirmed_watts,
            None
        );

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn predator_chord_overlay_syncs_config_metrics_switch_and_coupled_slot_ids() {
        let dir = std::env::temp_dir().join(format!(
            "preysense_app_host_overlay_chord_{}_{}",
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
        core.open_window(WindowSurfaceId::Metrics);
        assert!(core.windows.metrics.is_some());
        assert!(!core.store.snapshot().overlay.enabled);
        assert!(
            !core
                .windows
                .metrics
                .as_ref()
                .expect("metrics open")
                .with_view(|v| v.overlay_enabled)
        );

        // Toggle ON via Predator Key + R chord.
        assert!(!core.handle_tray_event(TrayEvent::PredatorChord(HotkeyAction::Overlay)));
        assert!(core.store.snapshot().overlay.enabled);
        assert_eq!(
            core.windows
                .metrics
                .as_ref()
                .expect("metrics open")
                .with_view(|v| v.overlay_enabled),
            core.overlay.is_active()
        );

        // Toggle OFF via Predator Key + R chord.
        assert!(!core.handle_tray_event(TrayEvent::PredatorChord(HotkeyAction::Overlay)));
        assert!(!core.store.snapshot().overlay.enabled);
        assert!(
            !core
                .windows
                .metrics
                .as_ref()
                .expect("metrics open")
                .with_view(|v| v.overlay_enabled)
        );

        // Coupled slot IDs ("Clock" and "PerfCap") persist as canonical CPU/GPU pairs
        // and normalize back to their couple IDs in MetricsView.
        core.handle_hw_view_action(HwViewAction::SetOverlaySlots(vec![
            crate::views_hw::common::OverlayMetricSlot {
                slot_id: 1,
                metric_key: "Clock".to_owned(),
                show_graph: true,
                enabled: true,
            },
            crate::views_hw::common::OverlayMetricSlot {
                slot_id: 2,
                metric_key: "PerfCap".to_owned(),
                show_graph: false,
                enabled: true,
            },
        ]));
        let saved_slots = core.store.snapshot().overlay.slots;
        assert_eq!(saved_slots.len(), 2);
        assert_eq!(saved_slots[0].cpu_metric, "Effective Clock");
        assert_eq!(saved_slots[0].gpu_metric, "Clock");
        assert_eq!(saved_slots[1].cpu_metric, "Throttle Reason");
        assert_eq!(saved_slots[1].gpu_metric, "PerfCap Reason");
        let view_keys: Vec<String> = core
            .windows
            .metrics
            .as_ref()
            .expect("metrics open")
            .with_view(|v| v.slots.iter().map(|s| s.metric_key.clone()).collect());
        assert_eq!(view_keys, vec!["Clock".to_owned(), "PerfCap".to_owned()]);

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
            GetClientRect, SWP_NOMOVE, SWP_NOZORDER, SendMessageW, SetWindowPos, WM_PRINTCLIENT,
        };

        let _ = enable_per_monitor_v2_dpi_awareness();
        let out_dir =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.artifacts/dev/visual-audit");
        fs::create_dir_all(&out_dir).expect("visual-audit dir");
        let cfg_dir = out_dir.join(format!("cfg-{}", now_ns()));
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
        if let Some(win) = core.windows.mode_settings.as_ref() {
            use preysense_contracts::FanControlMode;
            for (mode, name) in [
                (FanControlMode::Max, "Fans-Max"),
                (FanControlMode::Custom, "Fans-Custom"),
            ] {
                win.with_view_mut(|v| v.fans.fan_mode = mode);
                win.sync_height_to_content();
                if let Some(h) = win.hwnd() {
                    dump_hwnd(h, name);
                }
            }
            // Also capture minimum supported width (`min_width_dip = 720`).
            if let Some(h) = win.hwnd() {
                let mut cr = RECT::default();
                // SAFETY: Valid HWND and stack RECT; resizes proportionally from 996 -> 720 DIP.
                unsafe {
                    let _ = GetClientRect(h, &mut cr);
                    let def_w_px = (cr.right - cr.left).max(1);
                    let min_w_px = ((def_w_px as f32) * (720.0 / 996.0)).round() as i32;
                    let cur_h = (cr.bottom - cr.top).max(1);
                    let _ = SetWindowPos(h, None, 0, 0, min_w_px, cur_h, SWP_NOMOVE | SWP_NOZORDER);
                }
                dump_hwnd(h, "Fans-Custom-Min");
                // SAFETY: Valid HWND and stack RECT; restores original default width.
                unsafe {
                    let def_w_px = (cr.right - cr.left).max(1);
                    let cur_h = (cr.bottom - cr.top).max(1);
                    let _ = SetWindowPos(h, None, 0, 0, def_w_px, cur_h, SWP_NOMOVE | SWP_NOZORDER);
                }
            }
            win.with_view_mut(|v| {
                v.tuning.tuning_settings_expanded = true;
            });
            win.sync_height_to_content();
            if let Some(h) = win.hwnd() {
                dump_hwnd(h, "Tuning-Settings");
            }
            win.with_view_mut(|v| {
                v.tuning.tuning_settings_expanded = false;
                v.fans.settings_expanded = true;
            });
            win.sync_height_to_content();
            if let Some(h) = win.hwnd() {
                dump_hwnd(h, "Fan-Settings");
            }
            win.with_view_mut(|v| {
                v.fans.settings_expanded = false;
                v.fans
                    .select_fan_method(preysense_contracts::FanControlMethod::NativeEc);
            });
        }
        core.handle_hw_view_action(HwViewAction::OpenNativeEcStageEditor);
        if let Some(h) = core
            .windows
            .native_ec_stage_editor
            .as_ref()
            .and_then(|w| w.hwnd())
        {
            dump_hwnd(h, "Advanced-Stages");
        }
        core.handle_hw_view_action(HwViewAction::CloseWindow(
            WindowSurfaceId::NativeEcStageEditor,
        ));
        core.open_window(WindowSurfaceId::TuningSettings);
        if let Some(h) = core.windows.tuning_settings.as_ref().and_then(|w| w.hwnd()) {
            dump_hwnd(h, "TuningSettings-Window");
        }
        core.handle_hw_view_action(HwViewAction::CloseWindow(
            WindowSurfaceId::TuningSettings,
        ));
        if let Some(win) = core.windows.mode_settings.as_ref() {
            use preysense_contracts::FanControlMode;
            win.with_view_mut(|v| {
                v.tuning.tuning_settings_expanded = false;
                v.fans.settings_expanded = false;
                v.fans.apply_hardware_capabilities(None, false);
            });
            win.sync_height_to_content();
            if let Some(h) = win.hwnd() {
                dump_hwnd(h, "Fans-Sliders");
            }
            win.with_view_mut(|v| v.fans.fan_mode = FanControlMode::Auto);
            win.sync_height_to_content();
            if let Some(h) = win.hwnd() {
                dump_hwnd(h, "Fans-Sliders-Auto");
            }
        }
        core.open_window(WindowSurfaceId::Keyboard);
        if let Some(h) = core.windows.keyboard.as_ref().and_then(|w| w.hwnd()) {
            dump_hwnd(h, "Lighting");
            let mut cfg = core.store.snapshot().lighting.clone();
            cfg.keyboard.effect_tag = "nitro-sweep".into();
            cfg.keyboard.auto_color = true;
            let win = core.windows.keyboard.as_ref().unwrap();
            win.with_view_mut(|v| v.sync_from_lighting_config(&cfg));
            win.sync_height_to_content();
            dump_hwnd(h, "Lighting-Auto");
            cfg.keyboard.effect_tag = "nitro-beat".into();
            win.with_view_mut(|v| v.sync_from_lighting_config(&cfg));
            win.sync_height_to_content();
            dump_hwnd(h, "Lighting-Beat");
            win.with_view_mut(|v| {
                let tab = LightingDeviceTab::CoverLogo;
                v.set_available_devices(vec![LightingDeviceTab::Keyboard, tab]);
                v.set_secondary_device(
                    tab,
                    &preysense_lighting::transports::LightingDeviceInfo {
                        id: String::new(),
                        name: String::new(),
                        kind: "Logo".into(),
                        leds: vec![],
                        details: String::new(),
                        modes: preysense_lighting::build_ec_logo_modes(),
                    },
                );
                cfg.devices.entry("cover".into()).or_default().mode = 3;
                v.sync_from_lighting_config(&cfg);
                v.select_device_tab(tab);
            });
            win.sync_height_to_content();
            dump_hwnd(h, "Lighting-Cover");
        }
        core.open_window(WindowSurfaceId::Metrics);
        if let Some(h) = core.windows.metrics.as_ref().and_then(|w| w.hwnd()) {
            dump_hwnd(h, "Metrics");
        }
        core.open_window(WindowSurfaceId::Games);
        if let Some(h) = core.windows.games.as_ref().and_then(|w| w.hwnd()) {
            dump_hwnd(h, "Games");
        }
        // Optional local portraits exercise the same cache as a real library.
        let mut profiles: Vec<preysense_config::schema::GameProfile> = [
            ("730", "Counter-Strike 2"),
            ("440", "Team Fortress 2"),
            ("752590", "A Plague Tale: Innocence"),
        ]
        .into_iter()
        .map(|(id, title)| {
            let cover = out_dir.join("covers").join(format!("{id}.jpg"));
            serde_json::from_value(serde_json::json!({
                "Id": id, "DisplayName": title, "IsFavorite": id == "730",
                "CachedArtworkPath": cover.is_file().then_some(cover),
            }))
            .expect("audit game profile")
        })
        .collect();
        let demo = &mut profiles[0];
        demo.enabled = true;
        demo.power_mode = PowerMode::Performance.to_wmi_byte();
        demo.apply_cpu_limits = true;
        demo.cpu_pl1_watts = Some(55);
        demo.cpu_pl2_watts = Some(115);
        demo.tau_seconds = Some(28);
        demo.apply_gpu_limits = true;
        demo.gpu_power_cap_watts = Some(105);
        demo.apply_fan_override = true;
        let active = config_profile_to_core(demo);
        core.store
            .update(|cfg| cfg.games.profiles = profiles)
            .expect("seed audit games");
        for name in ["Game-Launcher", "Game-Tuning"] {
            if name == "Game-Tuning" {
                assert!(core.game_session.try_begin(&active, 1, None, None, None));
                core.game_session.complete_activation();
            }
            core.handle_tray_event(TrayEvent::PredatorChord(HotkeyAction::Games));
            let win = core
                .windows
                .quick_gaming
                .as_ref()
                .expect("quick gaming window");
            dump_hwnd(win.hwnd().expect("quick gaming handle"), name);
            core.handle_tray_event(TrayEvent::PredatorChord(HotkeyAction::Games));
            assert!(!core.windows.is_visible(WindowSurfaceId::QuickGaming));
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

    #[test]
    fn epo_base64_and_config_state_roundtrip() {
        for sample in [
            b"".as_slice(),
            b"a",
            b"ab",
            b"abc",
            b"\x00\xff\x7f\x80\x55\xaa\x01",
        ] {
            let encoded = encode_base64(sample);
            assert_eq!(decode_base64(&encoded).as_deref(), Some(sample));
        }
        assert_eq!(decode_base64("YWJj\r\n"), Some(b"abc".to_vec()));
        assert_eq!(decode_base64("bad"), None);
        assert_eq!(decode_base64("ab?="), None);

        let driver_state = preysense_driver::epo::IntelEpoOverrideState {
            source_driver_store_path: "dtt_sw.inf_amd64_test".to_owned(),
            source_oem_sha256: "aaaa".to_owned(),
            generated_override_sha256: "bbbb".to_owned(),
            pre_existing_external_override: Some(vec![1, 2, 3, 4, 5]),
            pending_apply: false,
        };
        let cfg_state = driver_epo_state_to_config(&driver_state);
        assert!(cfg_state.had_pre_existing_external_override);
        assert_eq!(config_epo_state_to_driver(&cfg_state), Some(driver_state));

        let empty_cfg = preysense_config::schema::IntelEpoOverrideState::default();
        assert_eq!(config_epo_state_to_driver(&empty_cfg), None);
    }

    #[test]
    fn epo_ui_state_unlocks_only_when_active_and_preserves_errors() {
        use preysense_driver::epo::IntelEpoOverrideStatus;

        let active = compute_epo_ui_state(
            Locale::EnUs,
            IntelEpoOverrideStatus::ActiveUpToDate,
            true,
            true,
            true,
            false,
            None,
        );
        assert!(active.supported);
        assert!(active.ownership_enabled);
        assert!(!active.override_stale);
        assert!(active.warning.is_none());
        assert!(active.status_text.is_empty());

        let stale = compute_epo_ui_state(
            Locale::EnUs,
            IntelEpoOverrideStatus::StaleDriverUpdated,
            true,
            true,
            true,
            false,
            None,
        );
        assert!(stale.ownership_enabled);
        assert!(stale.override_stale);
        assert!(stale.warning.is_some());

        let modified = compute_epo_ui_state(
            Locale::EnUs,
            IntelEpoOverrideStatus::ModifiedExternally,
            true,
            true,
            true,
            false,
            None,
        );
        assert!(!modified.ownership_enabled);
        assert!(modified.override_stale);
        assert!(modified.warning.is_some());

        let invalid = compute_epo_ui_state(
            Locale::EnUs,
            IntelEpoOverrideStatus::Inactive,
            true,
            false,
            false,
            true,
            None,
        );
        assert!(invalid.supported);
        assert!(!invalid.ownership_enabled);
        assert_eq!(
            invalid.warning.as_deref(),
            Some("Config header invalid or unrecognized.")
        );

        let err_state = compute_epo_ui_state(
            Locale::EnUs,
            IntelEpoOverrideStatus::NotAvailable,
            true,
            false,
            false,
            true,
            Some("Config header invalid or unrecognized."),
        );
        assert!(!err_state.supported);
        assert!(!err_state.blocking);
        assert!(!err_state.ownership_enabled);
        assert_eq!(
            err_state.warning.as_deref(),
            Some("Config header invalid or unrecognized.")
        );

        let running_inactive = compute_epo_ui_state(
            Locale::EnUs,
            IntelEpoOverrideStatus::Inactive,
            true,
            true,
            true,
            false,
            None,
        );
        assert!(running_inactive.blocking);
        assert!(running_inactive.warning.is_some());
        assert!(running_inactive.status_text.is_empty());

        let running_unavailable = compute_epo_ui_state(
            Locale::EnUs,
            IntelEpoOverrideStatus::NotAvailable,
            true,
            true,
            false,
            false,
            None,
        );
        assert!(!running_unavailable.supported);
        assert!(!running_unavailable.blocking);
        assert!(running_unavailable.warning.is_none());
        assert!(running_unavailable.status_text.is_empty());
    }

    #[test]
    fn merged_firmware_graph_and_stage_editor_share_the_mode_and_reject_stale_saves() {
        use crate::views_hw::HwViewSurface;
        use preysense_contracts::{FanControlMethod, FanControlMode};
        let dir = std::env::temp_dir().join(format!(
            "preysense_fan_draft_{}_{}",
            std::process::id(),
            now_ns()
        ));
        fs::create_dir_all(&dir).unwrap();
        let mut core = AppRuntimeCore::open(&AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::Phn16s71),
            config_path: dir.join("preysense.json"),
            log_dir: Some(dir.clone()),
        })
        .unwrap();
        core.open_window(WindowSurfaceId::ModeSettings);
        let mode = core.state.active_mode;
        let actions = core
            .windows
            .mode_settings
            .as_ref()
            .unwrap()
            .with_view_mut(|v| {
                v.fans.fan_mode = FanControlMode::Custom;
                v.fans.select_fan_method(FanControlMethod::NativeEc);
                v.fans.cpu_canvas.points[0].value = 250;
                v.fans.click_save();
                v.drain_actions()
            });
        for action in actions {
            core.handle_hw_view_action(action);
        }
        let saved_rpm = |core: &AppRuntimeCore| {
            core.store.read(|cfg| {
                cfg.profiles
                    .mode(mode_config_key(mode))
                    .fan
                    .native_stages
                    .as_ref()
                    .unwrap()
                    .rows[0][4]
            })
        };
        assert_eq!(saved_rpm(&core), 250);
        core.handle_hw_view_action(HwViewAction::OpenNativeEcStageEditor);
        let change = |core: &AppRuntimeCore, rpm| {
            core.windows
                .native_ec_stage_editor
                .as_ref()
                .unwrap()
                .with_view_mut(|editor| {
                    assert!(editor.has_qualified_table());
                    assert_eq!(editor.source_mode, Some(mode));
                    editor.stages[0].cpu_target_rpm = rpm;
                    editor.click_save();
                    editor.drain_actions().pop().unwrap()
                })
        };
        core.handle_hw_view_action(change(&core, 350));
        assert_eq!(saved_rpm(&core), 350);
        assert_eq!(
            core.windows
                .mode_settings
                .as_ref()
                .unwrap()
                .with_view(|v| v.fans.cpu_canvas.points[0].value),
            350
        );
        let stale = change(&core, 450);
        core.state.active_mode = if mode == PowerMode::Turbo {
            PowerMode::Balanced
        } else {
            PowerMode::Turbo
        };
        core.handle_hw_view_action(stale);
        assert_eq!(saved_rpm(&core), 350);
        assert!(core.store.read(|cfg| {
            cfg.profiles
                .mode(mode_config_key(core.state.active_mode))
                .fan
                .native_stages
                .is_none()
        }));
        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_cpu_thermal_limit_syncs_mode_settings_on_save_and_reset() {
        let dir = std::env::temp_dir().join(format!(
            "preysense_prochot_sync_{}_{}",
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
        core.open_window(WindowSurfaceId::ModeSettings);

        // Save 88 C -> persists per-mode override and immediately syncs ModeSettingsView.
        let active_key = mode_config_key(core.state.active_mode);
        core.handle_hw_view_action(HwViewAction::CommitCpuThermalLimit {
            enabled: true,
            target_celsius: Some(88),
            reset: false,
        });
        let saved = core
            .store
            .read(|cfg| cfg.profiles.mode(active_key).tuning.clone());
        assert!(saved.apply_cpu_thermal_limit);
        assert_eq!(
            saved.cpu_thermal_limit_celsius,
            preysense_config::schema::SparseOverride::Value(88)
        );
        core.windows
            .mode_settings
            .as_ref()
            .expect("mode settings window")
            .with_view_mut(|v| {
                let v = &mut v.tuning;
                let ui = v.thermal_limit_editor.ui_state();
                assert!(ui.toggle_checked);
                assert_eq!(ui.draft_target_c, 88);
                assert!(!ui.save_enabled);
                assert!(ui.reset_enabled);
                assert!(ui.details_expanded);
                assert_eq!(v.thermal_limit_prochot_celsius, Some(88));
            });

        // Reset -> clears per-mode override and immediately restores ModeSettingsView to factory 100 C.
        core.handle_hw_view_action(HwViewAction::CommitCpuThermalLimit {
            enabled: false,
            target_celsius: None,
            reset: true,
        });
        let reset_cfg = core
            .store
            .read(|cfg| cfg.profiles.mode(active_key).tuning.clone());
        assert!(!reset_cfg.apply_cpu_thermal_limit);
        assert!(reset_cfg.cpu_thermal_limit_celsius.is_inherit());
        core.windows
            .mode_settings
            .as_ref()
            .expect("mode settings window")
            .with_view_mut(|v| {
                let v = &mut v.tuning;
                let ui = v.thermal_limit_editor.ui_state();
                assert!(!ui.toggle_checked);
                assert_eq!(ui.draft_target_c, 100);
                assert!(!ui.save_enabled);
                assert!(!ui.reset_enabled);
                assert!(!ui.details_expanded);
                assert_eq!(v.thermal_limit_prochot_celsius, Some(100));
            });

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_global_prochot_migrates_to_per_mode_overrides_preserving_baseline() {
        let dir = std::env::temp_dir().join(format!(
            "preysense_prochot_migrate_{}_{}",
            std::process::id(),
            now_ns()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let cfg_path = dir.join("preysense.json");
        let mut initial = preysense_config::schema::PreySenseConfigV5::default();
        initial.profiles.cpu_thermal_limit =
            Some(preysense_config::schema::CpuThermalLimitSettings {
                enabled: true,
                target_celsius: Some(91),
                baseline: Some(preysense_config::schema::CpuThermalLimitBaseline {
                    hardware_key: "cpu-test".to_owned(),
                    tj_max_celsius: 105,
                    offset_celsius: 8,
                }),
                restore_pending: false,
            });
        fs::write(&cfg_path, initial.to_pretty_json().unwrap()).unwrap();

        let opts = AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::Phn16s71),
            config_path: cfg_path,
            log_dir: Some(dir.clone()),
        };
        let mut core = AppRuntimeCore::open(&opts).expect("open core");
        core.store.read(|cfg| {
            let legacy = cfg.profiles.cpu_thermal_limit.as_ref().unwrap();
            assert!(!legacy.enabled);
            assert_eq!(legacy.target_celsius, None);
            assert!(legacy.baseline.is_some());
            for mode in preysense_config::schema::CANONICAL_MODE_ORDER {
                let t = &cfg.profiles.mode(mode).tuning;
                assert!(t.apply_cpu_thermal_limit);
                assert_eq!(
                    t.cpu_thermal_limit_celsius,
                    preysense_config::schema::SparseOverride::Value(91)
                );
            }
        });
        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn intel_epo_override_with_syncs_success_and_failure() {
        use preysense_driver::epo::{
            IntelDttConfigCodec, IntelDttServiceController, IntelEpoOverrideService,
        };

        #[derive(Debug)]
        struct FakeDttCtrl;
        impl IntelDttServiceController for FakeDttCtrl {
            fn is_any_service_installed(&self) -> bool {
                true
            }
            fn is_any_service_running(&self) -> bool {
                true
            }
            fn is_epo_policy_loaded(&self) -> Option<bool> {
                Some(true)
            }
            fn restart_running_services(&self) -> Result<(), String> {
                Ok(())
            }
        }

        let dir = std::env::temp_dir().join(format!(
            "preysense_epo_host_{}_{}",
            std::process::id(),
            now_ns()
        ));
        let _ = fs::remove_dir_all(&dir);
        let driver_store = dir.join("DriverStore");
        let oem_dir = driver_store
            .join("dtt_sw.inf_amd64_test")
            .join("configuration");
        fs::create_dir_all(&oem_dir).expect("oem dir");
        let data_path = dir
            .join("DriverData")
            .join("Intel")
            .join("DTT")
            .join("configuration")
            .join("epo.config");
        let oem_path = oem_dir.join("epo.config");

        let opts = AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::Phn16s71),
            config_path: dir.join("preysense.json"),
            log_dir: Some(dir.clone()),
        };
        let mut core = AppRuntimeCore::open(&opts).expect("open core");
        core.open_window(WindowSurfaceId::ModeSettings);

        let svc = IntelEpoOverrideService::new(
            data_path.clone(),
            driver_store.clone(),
            Box::new(ConfigBackedEpoStateStore {
                store: Arc::clone(&core.store),
            }),
            Box::new(FakeDttCtrl),
        );

        // Failure case: invalid/corrupt OEM epo.config header must NOT fake success.
        fs::write(&oem_path, b"not-a-valid-dtt-header").expect("write invalid oem");
        core.apply_intel_epo_override_with(&svc);
        assert!(
            core.store
                .read(|cfg| cfg.session.intel_epo_override.clone())
                .is_none()
        );
        assert!(core.last_intel_epo_error.is_some());
        core.windows
            .mode_settings
            .as_ref()
            .expect("mode settings window")
            .with_view_mut(|v| {
                let v = &mut v.tuning;
                assert!(!v.intel_epo_ownership_enabled);
                assert!(v.intel_epo_conflict_warning.is_some());
            });

        // Success case: valid OEM epo.config persists state, clears warning, unlocks policy.
        let seg0 = r#"{
          "CommonConfiguration": {
            "WindowsOsSettings": {
              "Settings": [
                { "Name": "FrequencyCapAtom", "Guid": "75b0ae3f-bce0-45a7-8c89-c9611c25e100" },
                { "Name": "FrequencyCapCore", "Guid": "75b0ae3f-bce0-45a7-8c89-c9611c25e101" },
                { "Name": "EnergyPerfPreferenceAtom", "Guid": "36687f9e-e3a5-4dbf-b1dc-15eb381c6863" }
              ]
            }
          }
        }"#
        .to_owned();
        let seg1 = r#"{
          "ApplicableEnvironment": { "PlatformCpuIds": ["0xC066"] },
          "Configuration": {
            "PPMSettings": {
              "AC": [{
                "P1": {
                  "FrequencyCapAtom": 4000,
                  "FrequencyCapCore": 5000,
                  "EnergyPerfPreferenceAtom": 128
                }
              }]
            }
          }
        }"#
        .to_owned();
        fs::write(
            &oem_path,
            IntelDttConfigCodec::encode_segments(&[seg0, seg1]),
        )
        .expect("write valid oem");

        core.apply_intel_epo_override_with(&svc);
        assert!(core.last_intel_epo_error.is_none());
        assert!(
            core.store
                .read(|cfg| cfg.session.intel_epo_override.clone())
                .is_some_and(|s| !s.generated_override_sha256.is_empty() && !s.pending_apply)
        );
        core.windows
            .mode_settings
            .as_ref()
            .expect("mode settings window")
            .with_view_mut(|v| {
                let v = &mut v.tuning;
                assert!(v.intel_epo_ownership_enabled);
                assert!(v.intel_epo_conflict_warning.is_none());
            });

        // Restore removes persisted state and clears ownership toggle.
        core.restore_intel_epo_override_with(&svc);
        assert!(core.last_intel_epo_error.is_none());
        assert!(
            core.store
                .read(|cfg| cfg.session.intel_epo_override.clone())
                .is_none()
        );
        core.windows
            .mode_settings
            .as_ref()
            .expect("mode settings window")
            .with_view_mut(|v| {
                let v = &mut v.tuning;
                assert!(!v.intel_epo_ownership_enabled);
            });

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn confirmed_mode_change_restores_follow_mode_lighting_after_ec_transition() {
        let dir = std::env::temp_dir().join(format!(
            "preysense_mode_lighting_{}_{}",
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
        let t0 = Instant::now();
        core.poll_mode_lighting_restore(t0);
        assert_eq!(core.mode_lighting_restore_at, None);

        core.state.active_mode = PowerMode::Turbo;
        core.poll_mode_lighting_restore(t0);
        let delay = Duration::from_millis(1550);
        assert_eq!(core.mode_lighting_restore_at, Some(t0 + delay));
        // A newer confirmed mode restarts the wait.
        let t1 = t0 + Duration::from_millis(500);
        core.state.active_mode = PowerMode::Performance;
        core.poll_mode_lighting_restore(t1);
        assert_eq!(core.mode_lighting_restore_at, Some(t1 + delay));
        core.poll_mode_lighting_restore(t1 + delay - Duration::from_millis(1));
        assert!(core.mode_lighting_restore_at.is_some());
        core.poll_mode_lighting_restore(t1 + delay);
        assert_eq!(core.mode_lighting_restore_at, None);
        core.poll_mode_lighting_restore(t1 + delay * 2);
        assert_eq!(core.mode_lighting_restore_at, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn follow_mode_restore_targets_saved_followers_and_custom_palette_keyboard() {
        use preysense_config::schema::{DeviceLightingConfig, LightingSection};
        let mut lighting = LightingSection::default();
        assert!(follow_mode_lighting_targets(&lighting).is_empty());
        lighting
            .power_mode_colors
            .insert("05".into(), "#C700FF".into());
        assert!(follow_mode_lighting_targets(&lighting).is_empty());
        lighting
            .power_mode_colors
            .insert("05".into(), "#123456".into());
        assert_eq!(
            follow_mode_lighting_targets(&lighting),
            vec![LightingTargetDevice::Keyboard]
        );

        lighting.devices.insert(
            "keyboard".into(),
            DeviceLightingConfig {
                mode: 1,
                ..DeviceLightingConfig::default()
            },
        );
        lighting
            .devices
            .insert("cover".into(), DeviceLightingConfig::default());
        lighting.devices.insert(
            "light_bar".into(),
            DeviceLightingConfig {
                enabled: false,
                ..DeviceLightingConfig::default()
            },
        );
        assert_eq!(
            follow_mode_lighting_targets(&lighting),
            vec![LightingTargetDevice::CoverLogo]
        );
        let cover = lighting.devices.get_mut("cover").unwrap();
        cover.software_effect_id = Some("spectrum".into());
        assert!(follow_mode_lighting_targets(&lighting).is_empty());
    }

    #[test]
    fn gpu_mode_reboot_prompt_gates_bios_discrete_auto_and_dgpu_only() {
        let dir = std::env::temp_dir().join(format!(
            "preysense_gpu_reboot_{}_{}",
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
        core.state.active_mux_mode = Some(GpuMuxMode::Discrete);
        core.state.active_gpu_tile = Some(GpuModeTile::DgpuOnly);
        if let HardwareBackendSlot::Simulator(ref mut sim) = core.backend {
            sim.gpu_mux = GpuMuxMode::Discrete;
        }
        core.refresh_gpu_capabilities();

        // Clicking Auto while in BIOS Discrete mode prompts before mutating firmware.
        core.request_gpu_mode_tile(GpuModeTile::Auto);
        assert_eq!(
            core.active_modal,
            ActiveModalKind::GpuModeRebootConfirm(GpuModeTile::Auto)
        );
        assert_eq!(core.state.active_gpu_tile, Some(GpuModeTile::DgpuOnly));
        if let HardwareBackendSlot::Simulator(ref sim) = core.backend {
            assert_eq!(sim.gpu_mux, GpuMuxMode::Discrete);
        }

        // Canceling leaves firmware and active mode untouched.
        core.handle_view_action(ViewAction::ModalCancel);
        assert_eq!(core.active_modal, ActiveModalKind::Generic);
        assert_eq!(core.state.active_gpu_tile, Some(GpuModeTile::DgpuOnly));

        // Re-requesting Auto and confirming applies Automatic (without rebooting in test/simulate).
        core.request_gpu_mode_tile(GpuModeTile::Auto);
        core.handle_view_action(ViewAction::ModalConfirm);
        assert_eq!(core.active_modal, ActiveModalKind::Generic);
        assert_eq!(core.state.active_gpu_tile, Some(GpuModeTile::Auto));
        assert_eq!(core.state.active_mux_mode, Some(GpuMuxMode::Automatic));
        if let HardwareBackendSlot::Simulator(ref sim) = core.backend {
            assert_eq!(sim.gpu_mux, GpuMuxMode::Automatic);
        }

        // Entering dGPU Only from Auto also prompts before writing firmware.
        core.request_gpu_mode_tile(GpuModeTile::DgpuOnly);
        assert_eq!(
            core.active_modal,
            ActiveModalKind::GpuModeRebootConfirm(GpuModeTile::DgpuOnly)
        );
        assert_eq!(core.state.active_gpu_tile, Some(GpuModeTile::Auto));
        core.handle_view_action(ViewAction::ModalCancel);

        core.state.active_gpu_tile = Some(GpuModeTile::Dgpu);
        core.refresh_gpu_capabilities();
        assert!(
            !core
                .last_gpu_capabilities
                .as_ref()
                .unwrap()
                .igpu_only
                .is_enabled()
        );
        core.request_gpu_mode_tile(GpuModeTile::IgpuOnly);
        assert_eq!(core.active_modal, ActiveModalKind::Generic);
        assert_eq!(core.state.active_gpu_tile, Some(GpuModeTile::Dgpu));
        core.state.active_gpu_tile = Some(GpuModeTile::Auto);
        core.refresh_gpu_capabilities();

        // In simulate mode (no active NVIDIA apps), iGPU Only switches directly just like
        // production does when `detect_active_nvidia_apps` returns empty.
        core.request_gpu_mode_tile(GpuModeTile::IgpuOnly);
        assert_eq!(core.active_modal, ActiveModalKind::Generic);
        assert_eq!(core.state.active_gpu_tile, Some(GpuModeTile::IgpuOnly));
        // When active NVIDIA apps are present, the confirm dialog still opens and cancel keeps Auto.
        core.state.active_gpu_tile = Some(GpuModeTile::Auto);
        core.refresh_gpu_capabilities();
        core.open_igpu_only_confirm_dialog(Some(vec!["game.exe".to_owned()]));
        assert_eq!(core.active_modal, ActiveModalKind::IgpuOnlyConfirm);
        core.handle_view_action(ViewAction::ModalCancel);
        assert_eq!(core.active_modal, ActiveModalKind::Generic);
        assert_eq!(core.state.active_gpu_tile, Some(GpuModeTile::Auto));
        core.request_gpu_mode_tile(GpuModeTile::IgpuOnly);
        assert_eq!(core.active_modal, ActiveModalKind::Generic);
        assert_eq!(core.state.active_gpu_tile, Some(GpuModeTile::IgpuOnly));
        core.request_gpu_mode_tile(GpuModeTile::IgpuOnly);
        assert_eq!(core.active_modal, ActiveModalKind::Generic);
        // dGPU Only is ignored until the NVIDIA GPU is back.
        core.request_gpu_mode_tile(GpuModeTile::DgpuOnly);
        assert_eq!(core.active_modal, ActiveModalKind::Generic);
        assert_eq!(core.state.active_gpu_tile, Some(GpuModeTile::IgpuOnly));

        // An unconfirmed refresh-rate preview is reverted before any GPU switch.
        core.refresh_confirm_deadline = Some(Instant::now() + Duration::from_secs(10));
        core.active_modal = ActiveModalKind::RefreshRateConfirm;
        core.request_gpu_mode_tile(GpuModeTile::DgpuOnly);
        assert!(core.refresh_confirm_deadline.is_some());
        core.request_gpu_mode_tile(GpuModeTile::Auto);
        assert_eq!(core.refresh_confirm_deadline, None);
        assert_ne!(core.active_modal, ActiveModalKind::RefreshRateConfirm);

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn usb_c_pd_switches_to_battery_mode_preserves_ac_mode_and_restores_on_barrel_ac() {
        let (mut core, dir) = simulated_test_core("usb_c_pd_mode_gating");
        core.state.power_source = PowerSourceKind::Ac;
        core.last_power_source_for_mode = PowerSourceKind::Ac;
        core.store
            .update(|cfg| cfg.session.battery_power_mode = PowerMode::Eco.to_wmi_byte())
            .expect("battery mode");
        core.handle_view_action(ViewAction::SetPowerMode(PowerMode::Turbo));
        assert_eq!(core.state.active_mode, PowerMode::Turbo);

        core.apply_power_inlet_summary(Some((true, Some(100))));
        assert!(core.usb_c_pd_active);
        assert_eq!(core.usb_c_pd_watts, Some(100));
        assert_eq!(core.live_mode_power_source(), PowerSourceKind::Battery);
        assert_eq!(core.state.active_mode, PowerMode::Eco);
        // Selecting a battery-allowed mode while physically on USB-C PD applies cleanly.
        core.handle_view_action(ViewAction::SetBatteryDefaultMode(PowerMode::Quiet));
        assert_eq!(core.state.active_mode, PowerMode::Quiet);
        assert_eq!(
            core.store.read(|cfg| cfg.session.ac_power_mode),
            PowerMode::Turbo.to_wmi_byte()
        );
        let dash_snap = build_dashboard_snapshot(
            &core.state,
            &core.supported_modes,
            core.last_gpu_capabilities.as_ref(),
            None,
            None,
            None,
            DashboardSnapshotFlags {
                auto_refresh_enabled: false,
                usb_c_pd_active: core.usb_c_pd_active,
                battery_is_charging: None,
                battery_is_discharging: None,
            },
        );
        assert!(!dash_snap.available_modes.contains(&PowerMode::Performance));
        assert!(!dash_snap.available_modes.contains(&PowerMode::Turbo));
        assert_eq!(dash_snap.power_source, PowerSourceKind::Ac);
        assert!(dash_snap.usb_c_pd_active);

        // Returning to barrel AC restores the saved AC mode and clears USB-C PD state.
        core.apply_power_inlet_summary(Some((false, None)));
        assert!(!core.usb_c_pd_active);
        assert_eq!(core.usb_c_pd_watts, None);
        assert_eq!(core.live_mode_power_source(), PowerSourceKind::Ac);
        assert_eq!(core.state.active_mode, PowerMode::Turbo);

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_inlet_probe_waits_on_startup_and_holds_battery_without_ac_bounce() {
        let (mut core, dir) = simulated_test_core("pending_inlet_probe_hold");
        core.simulate_mode = false;
        core.ac_inlet = AcInletState::Unknown;
        let (_tx, rx) = std::sync::mpsc::channel();
        core.power_inlet_probe_rx = Some(rx);
        // On startup (no prior source established), wait for the inlet probe instead of
        // switching to Eco mode and its lighting on barrel AC.
        core.last_power_source_for_mode = PowerSourceKind::Unknown;
        assert_eq!(
            core.mode_power_source_for(PowerSourceKind::Ac),
            PowerSourceKind::Unknown
        );
        // After transitioning from Battery, hold at Battery until the inlet probe confirms
        // Barrel vs USB-C PD instead of bouncing Battery -> AC -> USB-C PD.
        core.last_power_source_for_mode = PowerSourceKind::Battery;
        assert_eq!(
            core.mode_power_source_for(PowerSourceKind::Ac),
            PowerSourceKind::Battery
        );
        // Once the probe confirms barrel AC, mode selection transitions to AC.
        core.power_inlet_probe_rx = None;
        core.ac_inlet = AcInletState::Barrel;
        assert_eq!(
            core.mode_power_source_for(PowerSourceKind::Ac),
            PowerSourceKind::Ac
        );
        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dashboard_keeps_saved_optimus_until_dds_reports_a_selection() {
        use preysense_core::gpu_switch::{GpuDisplayReadout, GpuSwitchOutcome, GpuSwitchReport};
        use preysense_gpu::dds::{DdsActiveMux, DdsStatus};

        let (mut core, dir) = simulated_test_core("optimus_restart");
        let hybrid = GpuDisplayReadout {
            firmware_mux: Some(GpuMuxMode::Automatic),
            firmware_mux_supported: Some(true),
            nvidia_disabled: Some(false),
            nvidia_adapter_present: true,
            dds_installed: true,
            ..Default::default()
        };
        let optimus = DdsStatus {
            is_supported: true,
            is_automatic: false,
            active_mux: DdsActiveMux::Optimus,
            kmd_response: 0,
            sr_type: 0,
        };
        core.apply_gpu_job_report(GpuJobReport {
            job: GpuJob::Switch(GpuModeTile::Optimus),
            readout: hybrid,
            switch: Some(GpuSwitchReport {
                tile: GpuModeTile::Optimus,
                outcome: GpuSwitchOutcome::Applied,
                dds_status: Some(optimus),
                topology_changed: false,
                applied_refresh_hz: None,
            }),
            active_apps: None,
            display: None,
        });
        core.shutdown();
        drop(core);

        let mut core = open_simulated_core(&dir);
        let preference = core.store.snapshot().session.gpu_mode_preference;
        assert_eq!(preference, 0);
        core.apply_gpu_readout(hybrid);
        assert_eq!(
            core.dashboard_gpu_tile(preference),
            Some(GpuModeTile::Optimus)
        );
        assert_eq!(core.dashboard_gpu_tile(1), Some(GpuModeTile::Auto));
        assert_eq!(core.last_dds_status, None);
        assert!(core.display_return_routing().dds_automatic);

        for (readout, expected) in [
            (
                GpuDisplayReadout {
                    dds_installed: false,
                    ..hybrid
                },
                GpuModeTile::Auto,
            ),
            (
                GpuDisplayReadout {
                    nvidia_disabled: Some(true),
                    ..hybrid
                },
                GpuModeTile::IgpuOnly,
            ),
            (
                GpuDisplayReadout {
                    bios_discrete: true,
                    ..hybrid
                },
                GpuModeTile::DgpuOnly,
            ),
            (
                GpuDisplayReadout {
                    dds_status: Some(DdsStatus {
                        is_supported: false,
                        ..optimus
                    }),
                    ..hybrid
                },
                GpuModeTile::Auto,
            ),
            (
                GpuDisplayReadout {
                    dds_status: Some(DdsStatus {
                        is_automatic: true,
                        ..optimus
                    }),
                    ..hybrid
                },
                GpuModeTile::Auto,
            ),
            (hybrid, GpuModeTile::Auto),
            (
                GpuDisplayReadout {
                    dds_status: Some(DdsStatus {
                        active_mux: DdsActiveMux::Dgpu,
                        ..optimus
                    }),
                    ..hybrid
                },
                GpuModeTile::Dgpu,
            ),
        ] {
            core.apply_gpu_readout(readout);
            assert_eq!(core.dashboard_gpu_tile(preference), Some(expected));
        }
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn startup_gpu_cap_probe_skips_igpu_only_and_marks_once() {
        let (mut core, dir) = simulated_test_core("startup_gpu_cap_probe");
        assert!(!core.gpu_startup_routing_wake_done);
        assert!(!core.gpu_startup_cap_probe_done);

        // Simulate mode keeps hardware untouched and never starts a waking probe.
        core.request_startup_gpu_cap_probe();
        assert!(!core.gpu_startup_cap_probe_done);
        assert!(core.tuning_probe_rx.is_none());

        // On production, iGPU-only readout marks the startup probe complete without waking.
        core.simulate_mode = false;
        core.gpu_readout = Some(preysense_core::gpu_switch::GpuDisplayReadout {
            nvidia_disabled: Some(true),
            nvidia_adapter_present: true,
            ..Default::default()
        });
        core.request_startup_gpu_cap_probe();
        assert!(core.gpu_startup_cap_probe_done);
        assert!(core.tuning_probe_rx.is_none());
        assert!(!core.tuning_probe_wake_pending);

        // Re-evaluating eligibility for a hybrid readout recognizes it as eligible,
        // and passive follow-up probes remain non-waking once the startup flag is set.
        core.gpu_readout = Some(preysense_core::gpu_switch::GpuDisplayReadout {
            nvidia_disabled: Some(false),
            nvidia_adapter_present: true,
            ..Default::default()
        });
        core.request_startup_gpu_cap_probe();
        assert!(core.tuning_probe_rx.is_none());

        core.simulate_mode = true;
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unconfirmed_auto_switch_in_bios_discrete_prompts_instead_of_rebooting() {
        let (mut core, dir) = simulated_test_core("bios_auto_confirm");
        core.last_dds_status = Some(preysense_gpu::dds::DdsStatus {
            is_supported: true,
            is_automatic: false,
            active_mux: preysense_gpu::dds::DdsActiveMux::Optimus,
            kmd_response: 0,
            sr_type: 0,
        });
        let discrete_readout = preysense_core::gpu_switch::GpuDisplayReadout {
            bios_discrete: false,
            firmware_mux: Some(GpuMuxMode::Discrete),
            firmware_mux_supported: Some(true),
            nvidia_disabled: Some(false),
            nvidia_adapter_present: true,
            desktop_allows_disable: false,
            dds_installed: false,
            dds_status: None,
        };
        core.apply_gpu_job_report(GpuJobReport {
            job: GpuJob::Switch(GpuModeTile::Auto),
            readout: discrete_readout,
            switch: Some(preysense_core::gpu_switch::GpuSwitchReport {
                tile: GpuModeTile::Auto,
                outcome: preysense_core::gpu_switch::GpuSwitchOutcome::ConfirmationRequired,
                dds_status: None,
                topology_changed: false,
                applied_refresh_hz: None,
            }),
            active_apps: None,
            display: None,
        });
        assert_eq!(core.state.active_mux_mode, Some(GpuMuxMode::Discrete));
        assert_eq!(core.state.active_gpu_tile, Some(GpuModeTile::DgpuOnly));
        assert_eq!(core.last_dds_status, None);
        assert_eq!(
            core.active_modal,
            ActiveModalKind::GpuModeRebootConfirm(GpuModeTile::Auto)
        );
        let caps = core.last_gpu_capabilities.as_ref().expect("gpu caps");
        assert!(caps.auto.is_enabled());
        assert!(caps.dgpu_only.is_enabled());
        assert!(!caps.optimus.is_enabled());
        assert!(!caps.igpu_only.is_enabled());
        assert!(!caps.advanced_optimus.is_enabled());

        // Even an unexpected RebootRequired on an unconfirmed Switch never updates staged state.
        core.active_modal = ActiveModalKind::Generic;
        core.apply_gpu_job_report(GpuJobReport {
            job: GpuJob::Switch(GpuModeTile::Auto),
            readout: discrete_readout,
            switch: Some(preysense_core::gpu_switch::GpuSwitchReport {
                tile: GpuModeTile::Auto,
                outcome: preysense_core::gpu_switch::GpuSwitchOutcome::RebootRequired,
                dds_status: None,
                topology_changed: false,
                applied_refresh_hz: None,
            }),
            active_apps: None,
            display: None,
        });
        assert_eq!(core.state.active_mux_mode, Some(GpuMuxMode::Discrete));
        assert_eq!(core.state.active_gpu_tile, Some(GpuModeTile::DgpuOnly));

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn studio_selection_only_moves_centered_layouts_and_keeps_manual_positions() {
        let (mut core, dir) = simulated_test_core("studio_position");
        core.handle_hw_view_action(HwViewAction::SetOverlayPositionOffset { x: -26, y: 38 });
        for design in ["pill"] {
            core.store.mark_dirty_update(Instant::now(), |cfg| {
                cfg.overlay.position_horizontal.clear();
                cfg.overlay.position_vertical.clear();
                cfg.overlay.anchor = 2;
                cfg.overlay.offset_x = 73;
                cfg.overlay.offset_y = 47;
            }).unwrap();
            core.handle_hw_view_action(HwViewAction::ApplyCustomOverlayPreset("studio:06-dual-grid".into()));
            core.store.read(|cfg| {
                let ov = &cfg.overlay;
                assert!(ov.position_horizontal.is_empty() && ov.position_vertical.is_empty());
                assert_eq!((ov.anchor, ov.offset_x, ov.offset_y), (2, 73, 47));
            });
            core.handle_hw_view_action(HwViewAction::ApplyCustomOverlayPreset(format!("studio:{design}")));
            core.store.read(|cfg| {
                let ov = &cfg.overlay;
                assert_eq!(ov.position_horizontal, "Center");
                assert_eq!(ov.position_vertical, "Top");
                assert_eq!(ov.anchor, -1);
                assert_eq!((ov.position_offset_x, ov.position_offset_y), (-26, 38));
                assert_eq!(preysense_overlay::resolve_studio_config(ov).unwrap().preset.id, design);
            });
            core.handle_hw_view_action(HwViewAction::SetOverlayPosition {
                horizontal: OverlayHorizontalAnchor::Right,
                vertical: OverlayVerticalAnchor::Bottom,
            });
            for id in ["studio-theme:paper", "studio:01-fps-lite", "studio:11-edge-rail"] {
                core.handle_hw_view_action(HwViewAction::ApplyCustomOverlayPreset(id.into()));
                core.store.read(|cfg| {
                    assert_eq!(cfg.overlay.position_horizontal, "Right");
                    assert_eq!(cfg.overlay.position_vertical, "Bottom");
                });
            }
        }
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn device_edits_keep_keyboard_and_cover_settings_separate() {
        let (mut core, dir) = simulated_test_core("device_edits");
        core.handle_hw_view_action(HwViewAction::SelectStaticPreset("nOrD".into()));
        core.handle_hw_view_action(HwViewAction::SetLightingSpeed {
            device: LightingTargetDevice::Keyboard,
            speed: 35,
        });
        core.handle_hw_view_action(HwViewAction::SetLightingSpeed {
            device: LightingTargetDevice::CoverLogo,
            speed: 120,
        });
        core.store.read(|cfg| {
            let lighting = &cfg.lighting;
            let keyboard = &lighting.devices["keyboard"];
            assert_eq!(keyboard.speed, 35);
            assert_eq!(lighting.keyboard.speed, 35);
            assert_eq!(lighting.devices["cover"].speed, 100);
            assert_eq!(lighting.cover.speed, 100);
            assert_eq!(keyboard.led_colors[&0], "#88C0D0");
            assert_eq!(keyboard.led_colors[&3], "#BF616A");
            assert_eq!(lighting.keyboard.zone4_color_hex, keyboard.led_colors[&3]);
        });
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    pub(super) fn simulated_test_core(tag: &str) -> (AppRuntimeCore, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "preysense_{tag}_{}_{}",
            std::process::id(),
            now_ns()
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        (open_simulated_core(&dir), dir)
    }

    fn open_simulated_core(dir: &std::path::Path) -> AppRuntimeCore {
        AppRuntimeCore::open(&AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::Phn16s71),
            config_path: dir.join("preysense.json"),
            log_dir: Some(dir.to_owned()),
        })
        .expect("open core")
    }

    fn seed_software_curve(core: &AppRuntimeCore, mode: PowerMode) {
        let point = |temp| V4SoftwareCoolingPoint {
            cpu_temp_c: temp,
            gpu_temp_c: temp,
            cooling_percent: 0,
            gpu_cooling_percent: None,
            cpu_target_rpm: Some(2000),
            gpu_target_rpm: Some(2000),
        };
        let table = pack_software_curve(&[point(40), point(80)]).expect("curve");
        core.store
            .update(|cfg| {
                cfg.profiles.custom_method = preysense_contracts::FanControlMethod::Software;
                let fan = &mut cfg.profiles.mode_mut(mode_config_key(mode)).fan;
                fan.control_mode = preysense_contracts::FanControlMode::Custom;
                fan.software_curve = Some(table);
            })
            .expect("seed curve");
    }

    #[test]
    fn minimized_startup_demands_telemetry_for_saved_software_curve() {
        let (mut core, dir) = simulated_test_core("startup_curve");
        seed_software_curve(&core, core.state.active_mode);
        assert!(core.telemetry_poll_deadline(Instant::now()).is_none());
        core.sync_startup_telemetry_demand();
        assert!(
            core.last_telemetry_demand
                .contains(TelemetryDemand::FAN_CONTROLLER)
        );
        assert!(core.telemetry_poll_deadline(Instant::now()).is_some());
        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn game_fan_overrides_control_software_curve_and_exit_restores() {
        use preysense_contracts::FanControlMode;
        let (mut core, dir) = simulated_test_core("game_fans");
        core.state.active_mode = PowerMode::Balanced;
        seed_software_curve(&core, PowerMode::Balanced);
        seed_software_curve(&core, PowerMode::Turbo);
        core.store
            .update(|cfg| {
                let game: ConfigGameProfile = serde_json::from_value(serde_json::json!({
                    "Id": "game-a",
                    "ExecutablePath": r"C:\Games\Alpha\Alpha.exe",
                    "DisplayName": "Alpha",
                    "PowerMode": PowerMode::Turbo.to_wmi_byte(),
                    "Enabled": true
                }))
                .expect("profile");
                cfg.games.profiles.push(game);
            })
            .expect("seed game");
        core.sync_game_watcher_lifecycle();
        core.handle_foreground_activation(&ForegroundActivation {
            process_id: 1001,
            start_time_unix_ms: 1001,
            executable_path: PathBuf::from(r"C:\Games\Alpha\Alpha.exe"),
        });
        assert_eq!(core.state.active_mode, PowerMode::Turbo);
        assert_eq!(core.session_fan_override(), Some(FanControlMode::Custom));
        assert!(
            core.last_telemetry_demand
                .contains(TelemetryDemand::FAN_CONTROLLER)
        );
        assert_eq!(
            core.backend.simulator().expect("sim").fan_mode,
            FanControlMode::Custom
        );

        let mut edit = GameEdit {
            game_id: "game-a".into(),
            generation: core.game_session.generation(),
            tuning: core
                .store
                .read(|cfg| GameTuning::read(&cfg.games.profiles[0])),
        };
        edit.tuning.overrides.fans = Some(FanControlMode::Max);
        core.handle_hw_view_action(HwViewAction::ApplyQuickTuningSession(edit.clone()));
        assert!(!core.has_active_software_fan_curve());
        assert!(
            !core
                .last_telemetry_demand
                .contains(TelemetryDemand::FAN_CONTROLLER)
        );
        core.apply_effective_fan_profile();
        assert_eq!(
            core.backend.simulator().expect("sim").fan_mode,
            FanControlMode::Max
        );

        core.handle_game_process_exit(999);
        assert!(core.game_session.is_active());
        core.handle_game_process_exit(1001);
        assert!(!core.game_session.is_active());
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        assert!(core.has_active_software_fan_curve());
        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn glass_follows_the_selected_theme_across_restart() {
        let (mut core, dir) = simulated_test_core("acrylic_backdrop");
        core.handle_view_action(ViewAction::SetApplicationTheme(ApplicationTheme::Glass));
        core.handle_view_action(ViewAction::SetApplicationTheme(ApplicationTheme::Graphite));
        core.shutdown();
        drop(core);

        let mut core = open_simulated_core(&dir);
        assert_eq!(core.state.theme, ApplicationTheme::Graphite);
        assert!(!core.resolve_theme().is_glass_active);
        core.handle_view_action(ViewAction::SetApplicationTheme(ApplicationTheme::Glass));
        assert_eq!(
            core.resolve_theme().is_glass_active,
            is_glass_backdrop_supported()
        );
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn software_curve_keeps_unequal_editor_counts_through_save_and_reload() {
        let (mut core, dir) = simulated_test_core("software_counts");
        for (cpu, gpu) in [(2, 4), (4, 2), (3, 3)] {
            let points = [(40, 0), (55, 1600), (70, 2800), (85, 4200)];
            core.handle_hw_view_action(HwViewAction::SaveFanProfile {
                mode: PowerMode::Balanced,
                fan_mode: preysense_contracts::FanControlMode::Custom,
                method: preysense_contracts::FanControlMethod::Software,
                cpu_boost_pct: 0,
                gpu_boost_pct: 0,
                cpu_curve: points[..cpu].to_vec(),
                gpu_curve: points[..gpu].to_vec(),
                native_stages: None,
                hysteresis_c: 3,
                response_level: 1,
            });
            let fan = core.store.snapshot().profiles.balanced.fan.clone();
            assert_eq!(fan.software_curve.as_ref().unwrap().rows.len(), cpu.max(gpu));
            let json = serde_json::to_string(&fan).unwrap();
            let mut view = crate::views_hw::FanCurveView::new();
            view.fan_method = preysense_contracts::FanControlMethod::Software;
            view.load_profile_points(&serde_json::from_str(&json).unwrap());
            assert_eq!(view.cpu_canvas.points.len(), cpu);
            assert_eq!(view.gpu_canvas.points.len(), gpu);
        }
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn tuning_save_tracks_the_file_write_and_recovers_from_a_sharing_violation() {
        use std::os::windows::fs::OpenOptionsExt;
        let (mut core, dir) = simulated_test_core("workspace_write");
        core.open_window(WindowSurfaceId::ModeSettings);
        let label = |core: &AppRuntimeCore| {
            core.windows.mode_settings.as_ref().unwrap().with_view(|v| {
                v.footer_surface(&HwViewContext::default()).buttons[1]
                    .label
                    .clone()
            })
        };
        core.store
            .update(|cfg| cfg.profiles.hysteresis_celsius = 7)
            .unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(core.store.path())
            .unwrap();
        core.windows
            .mode_settings
            .as_ref()
            .unwrap()
            .with_view_mut(|v| {
                v.fans.hysteresis_slider.draft_value = 3.0;
                v.save_workspace();
            });
        core.drain_window_actions();
        assert_eq!(label(&core), "Saving…");
        let now = Instant::now() + Duration::from_secs(3);
        core.flush_due_settings(now);
        assert!(label(&core).contains("Retry"));
        drop(lock);
        core.flush_due_settings(now + Duration::from_secs(6));
        assert_eq!(label(&core), "Saved");
        let disk = ConfigurationStore::open(core.store.path()).unwrap();
        assert_eq!(disk.read(|cfg| cfg.profiles.hysteresis_celsius), 3);
        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tuning_workspace_follows_power_source_and_rejects_stale_fan_selection() {
        use preysense_contracts::FanControlMode;
        let (mut core, dir) = simulated_test_core("workspace_sync");
        core.open_window(WindowSurfaceId::ModeSettings);
        let selected = |core: &AppRuntimeCore| {
            core.windows
                .mode_settings
                .as_ref()
                .expect("workspace")
                .with_view(|v| v.selected_mode())
        };
        core.last_power_source_for_mode = PowerSourceKind::Ac;
        core.store
            .update(|cfg| cfg.session.battery_power_mode = PowerMode::Eco.to_wmi_byte())
            .expect("battery mode");
        core.mode_key_previous_mode = Some(PowerMode::Quiet);
        core.reconcile_power_source_mode(PowerSourceKind::Battery);
        assert_eq!(core.mode_key_previous_mode, None);
        assert_eq!(core.state.active_mode, PowerMode::Eco);
        assert_eq!(selected(&core), PowerMode::Eco);

        core.state.active_mode = PowerMode::Balanced;
        core.handle_hw_view_action(HwViewAction::SelectFanMode(FanControlMode::Max));
        assert_eq!(selected(&core), PowerMode::Balanced);
        assert_ne!(
            core.store
                .read(|cfg| cfg.profiles.mode("Balanced").fan.control_mode),
            FanControlMode::Max
        );
        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tuning_populates_each_mode_after_probe_without_overwriting_saved_values() {
        use crate::services::factory_limits::FactoryLimits;
        let (mut core, dir) = simulated_test_core("tuning_defaults");
        core.store
            .update(|cfg| {
                let tuning = &mut cfg.profiles.mode_mut("Turbo").tuning;
                tuning.gpu_power_cap_watts = SparseOverride::Value(150);
                tuning.cpu_pl1_watts = SparseOverride::Value(96);
                tuning.tau_seconds = SparseOverride::Value(28);
            })
            .unwrap();
        let before = core.store.shared_snapshot();
        core.open_window(WindowSurfaceId::ModeSettings);
        core.handle_hw_view_action(HwViewAction::SelectPerformanceMode(PowerMode::Balanced));
        let mut raw = FactoryLimits {
            factory_mode_limit_source: Some("ERM4".into()),
            ..Default::default()
        };
        raw.push("Balanced", 65, 140, 28, None);
        core.cached_factory_limits = Some(raw);
        core.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
        assert!(core.can_probe_factory_limits(Instant::now()));
        assert!(core.factory_needs_gpu_baseline());
        let mut limits = FactoryLimits {
            factory_mode_limit_source: Some("ERM4 + DTT APAT".into()),
            ..Default::default()
        };
        for (i, mode) in PowerMode::ALL.into_iter().enumerate() {
            limits.push(
                mode.config_key(),
                45 + i as i32 * 10,
                140,
                56,
                Some(70 + i as i32 * 10),
            );
        }
        let (tx, rx) = mpsc::channel();
        tx.send((false, TuningProbe::default(), Some(Some(limits))))
            .unwrap();
        core.tuning_probe_rx = Some(rx);
        core.poll_os_queries();
        assert!(!core.factory_needs_gpu_baseline());
        core.windows.mode_settings.as_ref().unwrap().with_view(|v| {
            assert_eq!(v.tuning.tau_seconds(), 56);
        });
        for (i, mode) in PowerMode::ALL.into_iter().enumerate() {
            core.handle_hw_view_action(HwViewAction::SelectPerformanceMode(mode));
            core.windows.mode_settings.as_ref().unwrap().with_view(|v| {
                let t = &v.tuning;
                assert_eq!(t.selected_mode, mode);
                assert_eq!(t.factory_pl1_readout_watts, Some(45 + i as i32 * 10));
                assert_eq!(t.factory_pl2_readout_watts, Some(140));
                assert_eq!(t.pl1_row.watts, (mode == PowerMode::Turbo).then_some(96));
                assert_eq!(
                    t.tau_seconds(),
                    if mode == PowerMode::Turbo { 28 } else { 56 }
                );
                assert_eq!(
                    t.gpu_power_cap.draft_value,
                    if mode == PowerMode::Turbo {
                        150.0
                    } else {
                        70.0 + i as f64 * 10.0
                    }
                );
            });
        }
        assert_eq!(core.store.shared_snapshot().profiles, before.profiles);
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn tuning_dropdown_is_ui_only_and_save_applies_only_for_active_mode() {
        use preysense_contracts::{FanControlMethod, FanControlMode};
        let (mut core, dir) = simulated_test_core("tuning_dropdown_ui_only");
        core.handle_view_action(ViewAction::SetPowerMode(PowerMode::Balanced));
        let active_pl1 = core.backend.simulator().unwrap().cpu_pl1_watts;
        let active_pl2 = core.backend.simulator().unwrap().cpu_pl2_watts;
        let active_fan = core.backend.simulator().unwrap().fan_mode;
        assert_eq!(core.state.active_mode, PowerMode::Balanced);

        // Opening ModeSettings starts on the active mode.
        core.open_window(WindowSurfaceId::ModeSettings);
        assert_eq!(core.tuning_selected_mode, None);
        let pane_modes = |core: &AppRuntimeCore| {
            core.windows
                .mode_settings
                .as_ref()
                .expect("workspace")
                .with_view(|v| (v.selected_mode(), v.tuning.selected_mode, v.fans.selected_mode))
        };
        assert_eq!(
            pane_modes(&core),
            (PowerMode::Balanced, PowerMode::Balanced, PowerMode::Balanced)
        );

        // Selecting an inactive mode updates BOTH panes in UI without changing hardware mode.
        core.handle_hw_view_action(HwViewAction::SelectPerformanceMode(PowerMode::Performance));
        assert_eq!(core.tuning_selected_mode, Some(PowerMode::Performance));
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        assert_eq!(core.backend.simulator().unwrap().power_mode, PowerMode::Balanced);
        assert_eq!(
            pane_modes(&core),
            (
                PowerMode::Performance,
                PowerMode::Performance,
                PowerMode::Performance
            )
        );

        // Saving tuning for the inactive mode persists without switching or applying.
        core.handle_hw_view_action(HwViewAction::SaveTuningProfile {
            mode: PowerMode::Performance,
            apply_windows_power_mode: false,
            windows_power_mode: 1,
            apply_cpu_boost: false,
            cpu_boost_mode: None,
            apply_cpu_limits: true,
            pl1_watts: Some(110),
            pl2_watts: Some(135),
            tau_seconds: Some(8),
            apply_cpu_thermal_limit: false,
            cpu_thermal_limit_celsius: None,
            apply_cpu_processor_policy: false,
            p_core_max_mhz: None,
            e_core_max_mhz: None,
            apply_gpu_limits: true,
            gpu_power_cap_watts: Some(120),
        });
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        {
            let sim = core.backend.simulator().unwrap();
            assert_eq!(sim.power_mode, PowerMode::Balanced);
            assert_eq!((sim.cpu_pl1_watts, sim.cpu_pl2_watts), (active_pl1, active_pl2));
            assert_eq!(sim.gpu_power_cap_watts, None);
        }
        let perf_tuning = core.store.snapshot().profiles.performance.tuning.clone();
        assert_eq!(perf_tuning.cpu_pl1_watts, SparseOverride::Value(110));
        assert_eq!(perf_tuning.gpu_power_cap_watts, SparseOverride::Value(120));

        // Selecting fan mode, saving fan, and resetting fan for the inactive mode only persist.
        core.handle_hw_view_action(HwViewAction::SelectFanMode(FanControlMode::Max));
        assert_eq!(
            core.store.snapshot().profiles.performance.fan.control_mode,
            FanControlMode::Max
        );
        assert_eq!(core.backend.simulator().unwrap().fan_mode, active_fan);
        assert_eq!(
            pane_modes(&core),
            (
                PowerMode::Performance,
                PowerMode::Performance,
                PowerMode::Performance
            )
        );
        let _ = core.store.update(|cfg| cfg.profiles.hysteresis_celsius = 6);
        core.handle_hw_view_action(HwViewAction::SaveFanProfile {
            mode: PowerMode::Performance,
            fan_mode: FanControlMode::Max,
            method: FanControlMethod::Software,
            cpu_boost_pct: 80,
            gpu_boost_pct: 80,
            cpu_curve: vec![],
            gpu_curve: vec![],
            native_stages: None,
            hysteresis_c: 3,
            response_level: 1,
        });
        assert_eq!(core.store.snapshot().profiles.hysteresis_celsius, 6);
        assert_eq!(core.backend.simulator().unwrap().fan_mode, active_fan);
        core.handle_hw_view_action(HwViewAction::ResetFanProfile(PowerMode::Performance));
        assert_eq!(
            core.store.snapshot().profiles.performance.fan.control_mode,
            FanControlMode::Auto
        );
        assert_eq!(core.backend.simulator().unwrap().fan_mode, active_fan);

        // Unsaved Custom fan tab survives a same-mode snapshot refresh.
        core.windows.mode_settings.as_ref().unwrap().with_view_mut(|v| {
            v.fans.select_fan_mode(FanControlMode::Custom);
        });
        core.sync_open_window_snapshots(WindowSurfaceId::FanCurve);
        assert_eq!(
            core.windows.mode_settings.as_ref().unwrap().with_view(|v| v.fans.fan_mode),
            FanControlMode::Custom
        );

        // Selecting the active mode clears tuning_selected_mode; saving applies and persists.
        core.handle_hw_view_action(HwViewAction::SelectPerformanceMode(PowerMode::Balanced));
        assert_eq!(core.tuning_selected_mode, None);
        core.handle_hw_view_action(HwViewAction::SaveTuningProfile {
            mode: PowerMode::Balanced,
            apply_windows_power_mode: false,
            windows_power_mode: 1,
            apply_cpu_boost: false,
            cpu_boost_mode: None,
            apply_cpu_limits: true,
            pl1_watts: Some(75),
            pl2_watts: Some(95),
            tau_seconds: Some(6),
            apply_cpu_thermal_limit: false,
            cpu_thermal_limit_celsius: None,
            apply_cpu_processor_policy: false,
            p_core_max_mhz: None,
            e_core_max_mhz: None,
            apply_gpu_limits: true,
            gpu_power_cap_watts: Some(90),
        });
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        {
            let sim = core.backend.simulator().unwrap();
            assert_eq!(sim.power_mode, PowerMode::Balanced);
            assert_eq!((sim.cpu_pl1_watts, sim.cpu_pl2_watts), (75, 95));
            assert_eq!(sim.gpu_power_cap_watts, Some(90));
        }

        // Reopening ModeSettings after selecting an inactive mode resets back to active_mode.
        core.handle_hw_view_action(HwViewAction::SelectPerformanceMode(PowerMode::Eco));
        core.handle_hw_view_action(HwViewAction::CloseWindow(WindowSurfaceId::ModeSettings));
        core.open_window(WindowSurfaceId::ModeSettings);
        assert_eq!(core.tuning_selected_mode, None);
        assert_eq!(
            pane_modes(&core),
            (PowerMode::Balanced, PowerMode::Balanced, PowerMode::Balanced)
        );

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gpu_cap_retry_keeps_latest_target_and_disallows_stale_profile() {
        let (mut core, dir) = simulated_test_core("deferred_cap");
        core.state.active_mode = PowerMode::Balanced;
        core.backend.simulator_mut().unwrap().dgpu_asleep_d3 = true;
        assert!(core.request_gpu_cap(Some(95)));
        assert!(core.request_gpu_cap(Some(80)));
        assert!(!core.mode_gpu_cap_applied);
        assert_eq!(core.backend.simulator().unwrap().gpu_power_cap_watts, None);
        let wake = core.gpu_cap_deadline().unwrap();
        core.backend.simulator_mut().unwrap().dgpu_asleep_d3 = false;
        core.poll_gpu_cap(wake);
        assert_eq!(
            core.backend.simulator().unwrap().gpu_power_cap_watts,
            Some(80)
        );
        assert!(core.mode_gpu_cap_applied);
        assert!(core.gpu_cap_deadline().is_none());
        core.display_return_guard.begin().complete();
        assert!(core.request_gpu_cap(Some(90)));
        assert!(core.gpu_cap_deadline().is_none());
        core.display_return_guard.release();
        core.state.active_mode = PowerMode::Quiet;
        core.poll_gpu_cap(Instant::now());
        assert_eq!(
            core.backend.simulator().unwrap().gpu_power_cap_watts,
            Some(80)
        );
        assert!(core.pending_gpu_cap.is_none());
        core.backend.simulator_mut().unwrap().dgpu_asleep_d3 = true;
        assert!(core.request_gpu_cap(None));
        assert!(core.mode_gpu_cap_applied);
        core.backend.simulator_mut().unwrap().dgpu_asleep_d3 = false;
        core.poll_gpu_cap(core.gpu_cap_deadline().unwrap());
        assert!(!core.mode_gpu_cap_applied);
        assert_eq!(core.backend.simulator().unwrap().gpu_power_cap_watts, None);
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn stale_gpu_cap_completion_does_not_overwrite_newer_pending_request() {
        let (mut core, dir) = simulated_test_core("stale_gpu_cap_gen");
        core.state.active_mode = PowerMode::Balanced;
        core.backend.simulator_mut().unwrap().dgpu_asleep_d3 = true;
        assert!(core.request_gpu_cap(Some(95)));
        let stale_gen = core.gpu_cap_gen;
        assert!(core.request_gpu_cap(Some(75)));
        assert_ne!(stale_gen, core.gpu_cap_gen);
        // Completing the stale generation must leave the newer target pending and ownership intact.
        core.finish_gpu_cap(stale_gen, CommandOutcome::Applied, false);
        assert!(core.pending_gpu_cap.is_some());
        assert!(!core.mode_gpu_cap_applied);
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn apply_draft_to_config_profile_preserves_tau_only_override() {
        let mut target = core_profile_to_config(&CoreGameProfile {
            id: "tau-only".to_owned(),
            executable_path: "C:\\Games\\tau.exe".to_owned(),
            display_name: "Tau Only".to_owned(),
            ..CoreGameProfile::default()
        });
        let mut draft = crate::views_hw::game_config::GameConfigView::default_draft(
            "Tau Only",
            "C:\\Games\\tau.exe",
        );
        draft.cpu_pl1_watts = None;
        draft.cpu_pl2_watts = None;
        draft.cpu_tau_seconds = Some(28);
        apply_draft_to_config_profile(&mut target, &draft);
        assert!(target.apply_cpu_limits);
        assert_eq!(target.tau_seconds, Some(28));
    }

    #[test]
    fn game_draft_roundtrip_preserves_unlimited_and_inheritance() {
        let mut profile: ConfigGameProfile = serde_json::from_value(serde_json::json!({
            "Id":"cpu", "DisplayName":"Game", "ExecutablePath":"game.exe",
            "ApplyCpuProcessorPolicy":true, "CpuPCoreMaxFrequencyMhz":0
        }))
        .unwrap();
        let draft = game_draft(profile.clone());
        assert_eq!(draft.p_core_max_mhz, Some(0));
        assert_eq!(draft.e_core_max_mhz, None);
        profile.cpu_p_core_max_frequency_mhz = Some(4400);
        apply_draft_to_config_profile(&mut profile, &draft);
        assert_eq!(profile.cpu_p_core_max_frequency_mhz, Some(0));
        assert_eq!(profile.cpu_e_core_max_frequency_mhz, None);
    }

    #[test]
    fn game_cap_survives_unplug_and_failed_exit_retries_without_rearming_pid() {
        let (mut core, dir) = simulated_test_core("game_power_recovery");
        core.state.active_mode = PowerMode::Balanced;
        core.last_power_source_for_mode = PowerSourceKind::Ac;
        core.store
            .update(|cfg| {
                cfg.session.battery_power_mode = PowerMode::Balanced.to_wmi_byte();
                cfg.session.ac_power_mode = PowerMode::Balanced.to_wmi_byte();
                let tuning = &mut cfg.profiles.mode_mut("Balanced").tuning;
                tuning.apply_gpu_limits = true;
                tuning.gpu_power_cap_watts = SparseOverride::Value(95);
                cfg.games.profiles.push(
                    serde_json::from_value(serde_json::json!({
                        "Id": "game-ac",
                        "ExecutablePath": r"C:\Games\Alpha\Alpha.exe",
                        "DisplayName": "Alpha",
                        "PowerMode": PowerMode::Balanced.to_wmi_byte(),
                        "Enabled": true,
                        "ApplyGpuLimits": true,
                        "GpuPowerCapWatts": 80
                    }))
                    .unwrap(),
                );
            })
            .unwrap();
        core.apply_saved_mode_tuning(PowerMode::Balanced);
        core.sync_game_watcher_lifecycle();
        core.handle_foreground_activation(&ForegroundActivation {
            process_id: 4321,
            start_time_unix_ms: 4321,
            executable_path: PathBuf::from(r"C:\Games\Alpha\Alpha.exe"),
        });
        assert_eq!(
            core.backend.simulator().unwrap().gpu_power_cap_watts,
            Some(80)
        );
        for (source, expected) in [
            (PowerSourceKind::Battery, Some(80)),
            (PowerSourceKind::Ac, Some(80)),
            (PowerSourceKind::Battery, Some(80)),
        ] {
            core.backend.simulator_mut().unwrap().power_source = source;
            core.handle_tray_event(TrayEvent::PowerStatusChanged);
            assert_eq!(
                core.backend.simulator().unwrap().gpu_power_cap_watts,
                expected
            );
        }
        // A deferred GPU write can outlive a session, but failed fan recovery
        // must keep its original snapshot and never re-arm the dead PID.
        core.session_applied.fans = Some(preysense_contracts::FanControlMode::Max);
        core.backend.simulator_mut().unwrap().fail_next_ec_write = true;
        core.backend.simulator_mut().unwrap().dgpu_asleep_d3 = true;
        core.handle_game_process_exit(4321);
        assert!(core.game_restore_at.is_some());
        assert_eq!(core.game_restore_failures, 1);
        core.poll_game_events();
        assert_eq!(core.game_restore_failures, 1);
        core.backend.simulator_mut().unwrap().dgpu_asleep_d3 = false;
        core.game_restore_at = Some(Instant::now());
        core.poll_game_events();
        assert!(!core.game_session.is_active());
        assert_eq!(core.game_restore_failures, 0);
        assert_eq!(
            core.backend.simulator().unwrap().gpu_power_cap_watts,
            Some(95)
        );
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn gpu_power_cap_applies_and_restores_on_battery_across_mode_and_game_lifecycle() {
        let (mut core, dir) = simulated_test_core("gpu_cap_battery_lifecycle");
        core.state.active_mode = PowerMode::Balanced;
        core.last_power_source_for_mode = PowerSourceKind::Battery;
        core.backend.simulator_mut().unwrap().power_source = PowerSourceKind::Battery;
        core.store
            .update(|cfg| {
                cfg.session.battery_power_mode = PowerMode::Balanced.to_wmi_byte();
                cfg.session.ac_power_mode = PowerMode::Balanced.to_wmi_byte();
                let tuning = &mut cfg.profiles.mode_mut("Balanced").tuning;
                tuning.apply_gpu_limits = true;
                tuning.gpu_power_cap_watts = SparseOverride::Value(95);
                cfg.games.profiles.push(
                    serde_json::from_value(serde_json::json!({
                        "Id": "game-batt",
                        "ExecutablePath": r"C:\Games\Beta\Beta.exe",
                        "DisplayName": "Beta",
                        "PowerMode": PowerMode::Balanced.to_wmi_byte(),
                        "Enabled": true,
                        "ApplyGpuLimits": true,
                        "GpuPowerCapWatts": 75
                    }))
                    .unwrap(),
                );
            })
            .unwrap();
        core.apply_saved_mode_tuning(PowerMode::Balanced);
        assert_eq!(
            core.backend.simulator().unwrap().gpu_power_cap_watts,
            Some(95)
        );
        core.sync_game_watcher_lifecycle();
        core.handle_foreground_activation(&ForegroundActivation {
            process_id: 7777,
            start_time_unix_ms: 7777,
            executable_path: PathBuf::from(r"C:\Games\Beta\Beta.exe"),
        });
        assert_eq!(
            core.backend.simulator().unwrap().gpu_power_cap_watts,
            Some(75)
        );
        // Reconnecting AC and unplugging again both preserve the active game's cap.
        for source in [PowerSourceKind::Ac, PowerSourceKind::Battery] {
            core.backend.simulator_mut().unwrap().power_source = source;
            core.handle_tray_event(TrayEvent::PowerStatusChanged);
            assert_eq!(
                core.backend.simulator().unwrap().gpu_power_cap_watts,
                Some(75)
            );
        }
        // Exiting on battery restores the saved mode baseline cap (95 W).
        core.handle_game_process_exit(7777);
        assert_eq!(
            core.backend.simulator().unwrap().gpu_power_cap_watts,
            Some(95)
        );
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn battery_roundtrip_releases_and_restores_cap_in_the_same_mode() {
        let (mut core, dir) = simulated_test_core("same_mode_ac_dc");
        core.state.active_mode = PowerMode::Balanced;
        core.last_power_source_for_mode = PowerSourceKind::Ac;
        core.store
            .update(|cfg| {
                cfg.session.battery_power_mode = PowerMode::Balanced.to_wmi_byte();
                cfg.session.ac_power_mode = PowerMode::Balanced.to_wmi_byte();
                let tuning = &mut cfg.profiles.mode_mut("Balanced").tuning;
                tuning.apply_gpu_limits = true;
                tuning.gpu_power_cap_watts = SparseOverride::Value(95);
            })
            .unwrap();
        core.apply_saved_mode_tuning(PowerMode::Balanced);
        assert_eq!(
            core.backend.simulator().unwrap().gpu_power_cap_watts,
            Some(95)
        );
        for (source, cap) in [
            (PowerSourceKind::Battery, Some(95)),
            (PowerSourceKind::Ac, Some(95)),
        ] {
            core.backend.simulator_mut().unwrap().power_source = source;
            core.handle_tray_event(TrayEvent::PowerStatusChanged);
            assert_eq!(core.state.active_mode, PowerMode::Balanced);
            assert_eq!(core.backend.simulator().unwrap().gpu_power_cap_watts, cap);
        }
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn mode_switch_applies_saved_tuning_and_releases_mode_gpu_cap() {
        let (mut core, dir) = simulated_test_core("mode_tuning");
        core.store
            .update(|cfg| {
                let t = &mut cfg.profiles.mode_mut("Performance").tuning;
                t.apply_cpu_limits = true;
                t.cpu_pl1_watts = SparseOverride::Value(90);
                t.cpu_pl2_watts = SparseOverride::Value(140);
                t.apply_gpu_limits = true;
                t.gpu_power_cap_watts = SparseOverride::Value(100);
            })
            .expect("seed tuning");

        core.handle_view_action(ViewAction::SetPowerMode(PowerMode::Performance));
        assert_eq!(core.state.active_mode, PowerMode::Performance);
        let sim = core.backend.simulator().expect("sim");
        assert_eq!((sim.cpu_pl1_watts, sim.cpu_pl2_watts), (90, 140));
        assert_eq!(sim.gpu_power_cap_watts, Some(100));

        // Tuning dropdown selection is UI-only; hardware mode changes come from SetPowerMode.
        core.handle_hw_view_action(HwViewAction::SelectPerformanceMode(PowerMode::Balanced));
        assert_eq!(core.state.active_mode, PowerMode::Performance);
        assert_eq!(core.tuning_selected_mode, Some(PowerMode::Balanced));

        core.handle_view_action(ViewAction::SetPowerMode(PowerMode::Balanced));
        core.poll_pending_power_mode(core.state.mode_scheduler.cooldown_deadline_ms().unwrap());
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        assert_eq!(
            core.backend.simulator().expect("sim").gpu_power_cap_watts,
            None
        );
        assert!(!core.mode_gpu_cap_applied);

        core.handle_view_action(ViewAction::SetPowerMode(PowerMode::Performance));
        core.poll_pending_power_mode(core.state.mode_scheduler.cooldown_deadline_ms().unwrap());
        assert_eq!(
            core.backend.simulator().expect("sim").gpu_power_cap_watts,
            Some(100)
        );
        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn factory_limits_failed_probe_retries_after_cooldown_and_latches_on_success() {
        let (mut core, dir) = simulated_test_core("factory_limits_retry");
        let t0 = Instant::now();
        assert!(core.can_probe_factory_limits(t0));
        let key = crate::services::dtt_apat::DttApatCacheKey {
            ipfsvc_running: true,
            dptftcs_running: true,
            file_bytes: Some(100),
            mtime_unix_secs: Some(123),
        };
        core.update_factory_cache_key(key);

        core.record_factory_limits_probe_result(&None, t0);
        assert!(!core.factory_limits_probed);
        assert!(core.cached_factory_limits.is_none());
        assert!(!core.can_probe_factory_limits(t0 + Duration::from_secs(1)));
        assert!(core.can_probe_factory_limits(t0 + FACTORY_LIMITS_RETRY_COOLDOWN));

        // Explicit reopen / resume clears cooldown immediately.
        core.factory_limits_retry_after = None;
        assert!(core.can_probe_factory_limits(t0 + Duration::from_secs(1)));

        let found = crate::services::factory_limits::FactoryLimits {
            factory_mode_limit_source: Some("ERM4".to_owned()),
            ..Default::default()
        };
        core.record_factory_limits_probe_result(&Some(found), t0 + Duration::from_secs(2));
        assert!(core.factory_limits_probed);
        assert!(core.cached_factory_limits.is_some());
        assert!(core.factory_limits_retry_after.is_none());
        assert!(!core.can_probe_factory_limits(t0 + FACTORY_LIMITS_RETRY_COOLDOWN * 10));
        core.update_factory_cache_key(key);
        assert!(core.cached_factory_limits.is_some());
        core.update_factory_cache_key(crate::services::dtt_apat::DttApatCacheKey {
            ipfsvc_running: false,
            ..key
        });
        assert!(core.cached_factory_limits.is_none());
        assert!(core.can_probe_factory_limits(t0));

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tray_appearance_tracker_updates_only_on_locale_or_lightness_changes() {
        let (mut core, dir) = simulated_test_core("tray_appearance");
        core.state.theme = ApplicationTheme::Graphite;
        core.locale = Locale::EnUs;
        let initial_light = core.resolve_theme().is_light;
        assert!(!initial_light);
        let mut tracker = TrayAppearanceTracker::new(core.locale, core.state.theme, initial_light);
        let mut updates = Vec::new();
        let sync =
            |c: &mut AppRuntimeCore, t: &mut TrayAppearanceTracker, log: &mut Vec<(Locale, bool)>| {
                t.sync(c, |locale, is_light| log.push((locale, is_light)))
            };

        assert!(!sync(&mut core, &mut tracker, &mut updates));
        core.handle_view_action(ViewAction::SetApplicationTheme(ApplicationTheme::Midnight));
        assert!(!sync(&mut core, &mut tracker, &mut updates));

        core.handle_view_action(ViewAction::SetApplicationTheme(ApplicationTheme::Light));
        assert!(sync(&mut core, &mut tracker, &mut updates));
        assert_eq!(updates.last(), Some(&(Locale::EnUs, true)));

        core.handle_view_action(ViewAction::SetLanguage(Locale::EsEs));
        assert!(sync(&mut core, &mut tracker, &mut updates));
        assert_eq!(updates.last(), Some(&(Locale::EsEs, true)));

        let dark_palette = preysense_config::themes::ApplicationPalette::from_static(
            "#101214", "#181C20", "#22272E", "#F0F4F8", "#9CA3AF", "#30363D", "#00AEC7",
        );
        core.handle_view_action(ViewAction::ApplyCustomTheme(dark_palette));
        assert!(sync(&mut core, &mut tracker, &mut updates));
        assert_eq!(updates.last(), Some(&(Locale::EsEs, false)));

        let light_palette = preysense_config::themes::ApplicationPalette::from_static(
            "#F5F6F8", "#FFFFFF", "#ECEEF2", "#111418", "#4D5562", "#D5DAE2", "#007A8C",
        );
        core.handle_view_action(ViewAction::ApplyCustomTheme(light_palette));
        assert!(sync(&mut core, &mut tracker, &mut updates));
        assert_eq!(updates.last(), Some(&(Locale::EsEs, true)));

        core.handle_view_action(ViewAction::ResetCustomTheme);
        assert!(sync(&mut core, &mut tracker, &mut updates));
        assert_eq!(updates.last(), Some(&(Locale::EsEs, false)));
        assert_eq!(updates.len(), 5);

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tuning_probe_preserves_cached_gpu_range_while_gated() {
        let (mut core, dir) = simulated_test_core("tuning_probe_gated");
        core.tuning_probe.gpu_range = Some((50, 140));
        let thermal = preysense_core::hardware_runtime::CpuProchotStatusSnapshot {
            tj_max_celsius: 105,
            effective_celsius: 92,
            factory_celsius: 100,
            can_write: true,
            locked: false,
            minimum_celsius: 70,
        };

        let (tx, rx) = mpsc::channel();
        tx.send((
            false,
            TuningProbe {
                policy_key: None,
                thermal: Some(thermal),
                gpu_range: None,
                gpu_baseline: None,
            },
            None,
        ))
        .unwrap();
        core.tuning_probe_rx = Some(rx);
        core.poll_os_queries();
        assert_eq!(core.tuning_probe.gpu_range, Some((50, 140)));
        assert_eq!(
            core.tuning_probe.thermal.map(|t| t.effective_celsius),
            Some(92)
        );

        let (tx, rx) = mpsc::channel();
        tx.send((
            true,
            TuningProbe {
                policy_key: None,
                thermal: None,
                gpu_range: Some((60, 115)),
                gpu_baseline: Some(70),
            },
            None,
        ))
        .unwrap();
        core.tuning_probe_rx = Some(rx);
        core.poll_os_queries();
        assert_eq!(core.tuning_probe.gpu_range, Some((60, 115)));
        assert_eq!(core.tuning_probe.thermal, None);

        core.tuning_probe.gpu_range = None;
        core.apply_tuning_probe(
            false,
            TuningProbe {
                policy_key: None,
                thermal: Some(thermal),
                gpu_range: Some((50, 140)),
                gpu_baseline: None,
            },
        );
        assert_eq!(core.tuning_probe.gpu_range, None);

        core.tuning_probe.gpu_range = Some((60, 115));
        core.apply_tuning_probe(true, TuningProbe::default());
        assert_eq!(core.tuning_probe.gpu_range, None);

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn epo_probe_result_is_cached_when_mode_settings_closes_in_flight() {
        let (mut core, dir) = simulated_test_core("epo_probe_closed");
        assert!(!core.windows.is_visible(WindowSurfaceId::ModeSettings));
        let expected = EpoProbe {
            status: preysense_driver::epo::IntelEpoOverrideStatus::ActiveUpToDate,
            installed: true,
            running: true,
            header_ok: true,
            header_invalid: false,
        };
        core.epo_query.request(0, move || expected);
        let deadline = Instant::now() + Duration::from_secs(3);
        while core.epo_probe.is_none() {
            assert!(Instant::now() < deadline, "epo probe did not complete");
            core.poll_os_queries();
            std::thread::sleep(Duration::from_millis(5));
        }
        let cached = core.epo_probe.expect("epo probe cached");
        assert_eq!(cached.status, expected.status);
        assert_eq!(cached.installed, expected.installed);
        assert_eq!(cached.running, expected.running);
        assert_eq!(cached.header_ok, expected.header_ok);
        assert_eq!(cached.header_invalid, expected.header_invalid);

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lcd_overdrive_unsupported_write_downgrades_flag_and_resets_without_stale_true() {
        let dir = std::env::temp_dir().join(format!("preysense_lcd_od_unsup_{}", now_ns()));
        fs::create_dir_all(&dir).expect("temp dir");
        let opts = AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::UnsupportedLaptop),
            config_path: dir.join("preysense.json"),
            log_dir: Some(dir.clone()),
        };
        let mut core = AppRuntimeCore::open(&opts).expect("open unsupported simulator");
        core.store
            .update(|cfg| {
                cfg.display.lcd_overdrive_supported = SparseField::Value(true);
                cfg.display.lcd_overdrive_enabled = true;
            })
            .expect("seed overdrive");
        core.open_window(WindowSurfaceId::Settings);
        core.handle_view_action(ViewAction::SetLcdOverdrive(false));
        core.store.read(|cfg| {
            assert_eq!(cfg.display.lcd_overdrive_supported, SparseField::Value(false));
            assert!(cfg.display.lcd_overdrive_enabled);
        });
        core.windows.settings.as_ref().unwrap().with_view(|v| {
            assert!(!v.snapshot.lcd_overdrive_available);
            assert!(!v.snapshot.can_change_lcd_overdrive);
        });
        core.handle_view_action(ViewAction::ResetConfigToDefaults);
        core.store.read(|cfg| {
            assert!(cfg.display.lcd_overdrive_supported.is_absent());
        });
        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_source_restore_triggers_once_on_unknown_to_ac_transition() {
        let dir = std::env::temp_dir().join(format!("preysense_pending_src_{}", now_ns()));
        fs::create_dir_all(&dir).expect("temp dir");
        let opts = AppHostOptions {
            start_minimized: true,
            simulate: None,
            config_path: dir.join("preysense.json"),
            log_dir: Some(dir.clone()),
        };
        let mut core = AppRuntimeCore::open(&opts).expect("open production core");
        let config = HardwareRuntimeConfig::new("PH16-71", Arc::new(SystemClock::new()));
        let mut subsystems = RuntimeSubsystems::production_lazy(&config);
        subsystems.wmi_session = Some(Box::new(preysense_platform::wmi::MockWmiSession::new(
            "root\\wmi",
        )));
        subsystems.power_source_reader = Arc::new(|| PowerSourceKind::Unknown);
        let (rt, events) = HardwareRuntimeFactory::open_with_subsystems(config, subsystems);
        core.backend = HardwareBackendSlot::Production {
            runtime: crate::services::hardware_owner::RuntimeSlot::new(Box::new(rt)),
            events,
            identity_loaded: true,
        };
        core.last_power_source_for_mode = PowerSourceKind::Unknown;
        core.session_restore_pending_source = true;

        core.reconcile_power_source_mode(PowerSourceKind::Ac);
        assert!(!core.session_restore_pending_source);
        assert_eq!(core.last_power_source_for_mode, PowerSourceKind::Ac);
        assert!(core.session_restore_rx.is_some());

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_on_startup_updates_optimistically_and_rolls_back_on_error() {
        let (mut core, dir) = simulated_test_core("startup_optimistic");
        core.open_window(WindowSurfaceId::Settings);
        core.run_on_startup = false;
        core.startup_query_is_write = true;
        core.run_on_startup_rollback = Some(false);
        core.run_on_startup = true;
        core.sync_open_window_snapshots(WindowSurfaceId::Settings);
        core.windows.settings.as_ref().unwrap().with_view(|v| {
            assert!(v.snapshot.run_on_startup);
            assert!(v.snapshot.can_change_run_on_startup);
        });

        // Simulate failed Task Scheduler update -> rolls back cleanly.
        core.startup_query
            .request(0, || Err("access denied".to_owned()));
        let deadline = Instant::now() + Duration::from_secs(3);
        while core.startup_query.pending() {
            assert!(Instant::now() < deadline, "startup_query did not finish");
            core.poll_non_hardware_os_queries();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!core.run_on_startup);
        core.windows.settings.as_ref().unwrap().with_view(|v| {
            assert!(!v.snapshot.run_on_startup);
        });
        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn battery_charge_limit_pending_survives_refresh_and_ignores_stale_completion() {
        let (mut core, dir) = simulated_test_core("charge_limit_pending");
        core.store
            .update(|cfg| cfg.battery.charge_limit_enabled = false)
            .expect("seed false");
        core.open_window(WindowSurfaceId::Battery);

        // User flips ON (gen 1), then rapidly flips OFF (gen 2).
        core.charge_limit_gen = 2;
        core.pending_charge_limit = Some(false);
        core.sync_open_window_snapshots(WindowSurfaceId::Battery);
        core.windows.battery.as_ref().unwrap().with_view(|v| {
            assert!(!v.snapshot.charge_limit_enabled);
        });

        // Stale gen 1 completion claiming ON must be ignored.
        let (tx1, rx1) = mpsc::channel();
        tx1.send((
            BatteryWriteKind::ChargeLimit {
                enabled: true,
                revision: 1,
            },
            Ok(ControlWriteOutcome::Done),
        ))
        .unwrap();
        core.battery_write_rx.push(rx1);
        core.poll_non_hardware_os_queries();
        assert_eq!(core.pending_charge_limit, Some(false));
        core.store.read(|cfg| assert!(!cfg.battery.charge_limit_enabled));

        // Fresh gen 2 completion clears pending and persists OFF.
        let (tx2, rx2) = mpsc::channel();
        tx2.send((
            BatteryWriteKind::ChargeLimit {
                enabled: false,
                revision: 2,
            },
            Ok(ControlWriteOutcome::Done),
        ))
        .unwrap();
        core.battery_write_rx.push(rx2);
        core.poll_non_hardware_os_queries();
        assert_eq!(core.pending_charge_limit, None);
        core.store.read(|cfg| assert!(!cfg.battery.charge_limit_enabled));

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_point_on_saved_custom_fan_curve_survives_same_mode_snapshot_refresh() {
        let (mut core, dir) = simulated_test_core("fan_delete_custom_draft");
        core.store
            .update(|cfg| {
                let fan = &mut cfg.profiles.mode_mut("Balanced").fan;
                fan.control_mode = preysense_contracts::FanControlMode::Custom;
                fan.software_curve = Some(
                    pack_software_curve(&[
                        V4SoftwareCoolingPoint {
                            cpu_temp_c: 50,
                            gpu_temp_c: 50,
                            cooling_percent: 0,
                            gpu_cooling_percent: None,
                            cpu_target_rpm: Some(1500),
                            gpu_target_rpm: Some(1500),
                        },
                        V4SoftwareCoolingPoint {
                            cpu_temp_c: 70,
                            gpu_temp_c: 70,
                            cooling_percent: 0,
                            gpu_cooling_percent: None,
                            cpu_target_rpm: Some(3000),
                            gpu_target_rpm: Some(3000),
                        },
                        V4SoftwareCoolingPoint {
                            cpu_temp_c: 90,
                            gpu_temp_c: 90,
                            cooling_percent: 0,
                            gpu_cooling_percent: None,
                            cpu_target_rpm: Some(4500),
                            gpu_target_rpm: Some(4500),
                        },
                    ])
                    .unwrap(),
                );
            })
            .expect("seed saved custom curve");

        core.open_window(WindowSurfaceId::ModeSettings);
        let initial_len = core
            .windows
            .mode_settings
            .as_ref()
            .unwrap()
            .with_view(|v| v.fans.cpu_canvas.points.len());
        assert_eq!(initial_len, 3);

        // Delete stage 1 on an already-Custom profile.
        let removed = core
            .windows
            .mode_settings
            .as_ref()
            .unwrap()
            .with_view_mut(|v| v.fans.remove_point(1));
        assert!(removed);

        // A same-mode snapshot sync must not wipe the unsaved deletion.
        core.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
        let after_sync = core
            .windows
            .mode_settings
            .as_ref()
            .unwrap()
            .with_view(|v| {
                (
                    v.fans.unsaved_custom_draft,
                    v.fans.cpu_canvas.points.len(),
                    v.fans.cpu_canvas.points[1].temperature_c,
                )
            });
        assert_eq!(after_sync, (true, 2, 90));

        // Saving clears the draft flag and persists the deletion.
        core.windows
            .mode_settings
            .as_ref()
            .unwrap()
            .with_view_mut(|v| v.fans.click_save());
        core.drain_window_actions();
        let still_dirty = core
            .windows
            .mode_settings
            .as_ref()
            .unwrap()
            .with_view(|v| v.fans.unsaved_custom_draft);
        assert!(!still_dirty);

        core.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
        let after_save_sync = core
            .windows
            .mode_settings
            .as_ref()
            .unwrap()
            .with_view(|v| {
                (
                    v.fans.cpu_canvas.points.len(),
                    v.fans.cpu_canvas.points[1].temperature_c,
                )
            });
        assert_eq!(after_save_sync, (2, 90));

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hotkey_alt_p_is_saved_only_after_windows_accepts_it() {
        use crate::views::{HotkeysView, NativeViewWindow, ViewContext};
        use preysense_ui::theme::ThemeTokens;

        struct Backend(bool);
        impl HotkeyBackend for Backend {
            fn try_set(
                &mut self,
                _: HotkeyAction,
                _: KeyboardShortcut,
                _: Option<HotkeyAction>,
            ) -> bool {
                self.0
            }
            fn unregister_action(&mut self, _: HotkeyAction) {}
        }

        let (mut core, dir) = simulated_test_core("alt_p");
        let ctx = ViewContext::new(
            WindowSurfaceId::Hotkeys,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        core.windows.hotkeys = Some(NativeViewWindow::new(HotkeysView::default(), ctx));
        let action = HotkeyAction::Dashboard;
        let ctrl = KeyboardShortcut::parse("Ctrl+P").unwrap();
        let alt = KeyboardShortcut::parse("Alt+P").unwrap();
        core.pending_hotkey = Some((action, ctrl));
        core.sync_global_hotkeys(&mut Backend(true));
        core.pending_hotkey = Some((action, alt));
        core.sync_global_hotkeys(&mut Backend(false));
        assert_eq!(core.hotkey_sync.shortcut_for(action), Some(ctrl));
        assert_eq!(
            core.store.snapshot().hotkeys.dashboard,
            SparseField::Value("Ctrl+P".into())
        );
        core.windows.hotkeys.as_ref().unwrap().with_view(|view| {
            assert_eq!(view.snapshot.rows[0].global_shortcut, Some(ctrl));
            assert!(view.snapshot.status_banner.is_some());
        });
        core.pending_hotkey = Some((action, alt));
        core.sync_global_hotkeys(&mut Backend(true));
        assert_eq!(core.hotkey_sync.shortcut_for(action), Some(alt));
        core.windows.hotkeys.as_ref().unwrap().with_view(|view| {
            assert_eq!(view.snapshot.rows[0].global_shortcut, Some(alt));
            assert!(view.snapshot.status_banner.is_none());
        });
        core.store.flush().unwrap();
        core.shutdown();
        drop(core);
        let mut core = open_simulated_core(&dir);
        core.sync_global_hotkeys(&mut Backend(true));
        assert_eq!(core.hotkey_sync.shortcut_for(action), Some(alt));
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn hotkey_predator_capture_from_reset_survives_reload_and_dispatches() {
        use crate::views::{HotkeysView, NativeView, NativeViewWindow, ViewContext};
        use preysense_ui::{dpi::DipPoint, theme::ThemeTokens, window::MouseButton};

        let (mut core, dir) = simulated_test_core("predator_capture");
        let ctx = ViewContext::new(
            WindowSurfaceId::Hotkeys,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        core.windows.hotkeys = Some(NativeViewWindow::new(HotkeysView::default(), ctx.clone()));
        core.handle_view_action(ViewAction::ResetHotkeysToDefault);
        core.take_hotkeys_dirty();
        let begin = |core: &mut AppRuntimeCore, id: &str, predator: bool| {
            let actions = core.windows.hotkeys.as_ref().unwrap().with_view_mut(|v| {
                let frame = v.build_frame(&ctx, 900.0);
                let rect = frame.find_control(id).unwrap().rect;
                let pt = DipPoint::new(rect.center_x(), rect.center_y());
                v.handle_pointer_down(pt, MouseButton::Left, &ctx);
                v.handle_pointer_up(pt, MouseButton::Left, &ctx)
            });
            for action in actions {
                core.handle_view_action(action);
            }
            assert_eq!(core.take_capture_cmd(), Some(Some(predator)));
        };
        begin(&mut core, "Hotkeys.Global.Dashboard", false);
        let global = KeyboardShortcut::captured(b'D' as u32, false, false, |vk| vk == 0x11);
        core.handle_tray_event(TrayEvent::ShortcutCaptured(global));
        assert_eq!(core.take_capture_cmd(), Some(None));
        assert!(core.take_hotkeys_dirty());

        begin(&mut core, "Hotkeys.Predator.Games", true);
        core.handle_tray_event(TrayEvent::ShortcutCaptured(KeyboardShortcut {
            modifiers: 0,
            virtual_key: 0x1b,
        }));
        assert_eq!(core.take_capture_cmd(), Some(None));
        assert!(!core.take_hotkeys_dirty());
        begin(&mut core, "Hotkeys.Predator.Games", true);
        core.handle_tray_event(TrayEvent::ShortcutCaptured(KeyboardShortcut {
            modifiers: 0,
            virtual_key: b'R' as u32,
        }));
        assert_eq!(core.take_capture_cmd(), Some(None));
        assert!(core.take_hotkeys_dirty());
        assert_eq!(
            core.store.snapshot().hotkeys.predator_keys.overlay,
            b'G' as u32
        );

        // Foreground input can reach the window without going through WH_KEYBOARD_LL.
        begin(&mut core, "Hotkeys.Predator.Games", true);
        let actions = core.windows.hotkeys.as_ref().unwrap().with_view_mut(|v| {
            assert!(v.handle_key_down(0xff, &ctx).is_empty());
            assert!(v.handle_key_down(0x11, &ctx).is_empty());
            v.handle_key_down(b'K' as u16, &ctx)
        });
        for action in actions {
            core.handle_view_action(action);
        }
        assert_eq!(core.take_capture_cmd(), Some(None));
        assert!(core.recording_hotkey.is_none());
        assert!(core.take_hotkeys_dirty());

        // A late hook callback must not replace a binding after focus loss.
        begin(&mut core, "Hotkeys.Predator.Games", true);
        let cancel = core
            .windows
            .hotkeys
            .as_ref()
            .unwrap()
            .with_view_mut(|v| v.on_focus_lost());
        core.handle_tray_event(TrayEvent::ShortcutCaptured(KeyboardShortcut {
            modifiers: 0,
            virtual_key: b'X' as u32,
        }));
        core.handle_view_action(cancel.unwrap());
        assert!(!core.take_hotkeys_dirty());
        core.store.flush().unwrap();
        core.shutdown();
        drop(core);
        let mut core = open_simulated_core(&dir);
        let cfg = core.store.snapshot();
        assert_eq!(
            cfg.hotkeys.dashboard,
            SparseField::Value("Ctrl+D".to_owned())
        );
        let bindings = predator_bindings_from_config(&cfg);
        assert_eq!(
            bindings.find_action(b'G' as u32),
            Some(HotkeyAction::Overlay)
        );
        assert_eq!(bindings.find_action(b'R' as u32), None);
        let state = crate::hotkey_codes::PredatorShortcutState::new(None);
        state.transition(0, 0xff, 0x75, true, true, 1, Some(&bindings));
        let chord = state.transition(0, b'K' as u32, 0x25, false, true, 2, Some(&bindings));
        assert_eq!(chord.action, Some(HotkeyAction::Games));
        core.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn settings_window_opens_with_preloaded_snapshot_and_without_waiting_for_hw() {
        let (mut core, dir) = simulated_test_core("settings_fast_open");
        core.store
            .update(|cfg| {
                cfg.display.lcd_overdrive_supported = SparseField::Value(true);
                cfg.display.lcd_overdrive_enabled = true;
                cfg.general.update_check_frequency =
                    preysense_contracts::UpdateCheckFrequency::Weekly;
            })
            .expect("seed settings");

        // Preload works on non-hardware open path (used while waiting_for_sample is true).
        core.open_settings_surface_only();
        assert!(core.windows.is_visible(WindowSurfaceId::Settings));
        assert!(core.settings_hw_sync_pending);
        core.windows.settings.as_ref().unwrap().with_view(|v| {
            assert!(v.snapshot.lcd_overdrive_available);
            assert!(v.snapshot.lcd_overdrive_enabled);
            assert_eq!(
                v.snapshot.update_frequency,
                preysense_contracts::UpdateCheckFrequency::Weekly
            );
        });

        // Normal open_window path also preloads before show (no default-state flash/resize).
        core.handle_view_action(ViewAction::CloseWindow(WindowSurfaceId::Settings));
        core.open_window(WindowSurfaceId::Settings);
        assert!(core.windows.is_visible(WindowSurfaceId::Settings));
        assert!(!core.settings_hw_sync_pending);
        core.windows.settings.as_ref().unwrap().with_view(|v| {
            assert!(v.snapshot.lcd_overdrive_available);
            assert!(v.snapshot.lcd_overdrive_enabled);
            assert_eq!(
                v.snapshot.update_frequency,
                preysense_contracts::UpdateCheckFrequency::Weekly
            );
        });

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_power_mode_selection_survives_sync_and_only_applies_on_save() {
        use crate::tuning_view_state::WindowsPowerModeChoice;
        let (mut core, dir) = simulated_test_core("win_mode_draft_save");
        core.store
            .update(|cfg| {
                let t = &mut cfg.profiles.mode_mut("Balanced").tuning;
                t.apply_windows_power_mode = true;
                t.windows_power_mode = SparseOverride::Value(WindowsPowerMode::Performance);
            })
            .expect("seed balanced windows power mode");

        core.open_window(WindowSurfaceId::ModeSettings);
        core.windows
            .mode_settings
            .as_ref()
            .unwrap()
            .with_view(|v| {
                assert!(v.tuning.apply_windows_power_mode);
                assert_eq!(
                    v.tuning.windows_power_mode,
                    WindowsPowerModeChoice::BestPerformance
                );
                assert!(!v.tuning.unsaved_draft);
            });

        // Switch draft to Balanced via the real UI click path inside TuningWorkspace.
        let ctx = HwViewContext::default();
        core.windows
            .mode_settings
            .as_ref()
            .unwrap()
            .with_view_mut(|v| {
                use crate::views_hw::common::HwViewSurface as _;
                let bounds = preysense_ui::dpi::DipRect::new(0.0, 0.0, 1056.0, 820.0);
                let mut store = preysense_ui::uia::UiaTreeStore::new(Default::default(), 1);
                v.register_uia(
                    &mut store,
                    &ctx,
                    preysense_ui::dpi::PxRect::new(0, 0, 1056, 820),
                );
                let r = store.get(1025).expect("Balanced segment").bounds_screen_px;
                let pt = preysense_ui::dpi::DipPoint::new(
                    (r.left + r.right) as f32 * 0.5,
                    (r.top + r.bottom) as f32 * 0.5,
                );
                assert!(v.handle_pointer_down(
                    pt,
                    preysense_ui::window::MouseButton::Left,
                    bounds,
                    &ctx,
                ));
                assert!(v.handle_pointer_up(
                    pt,
                    preysense_ui::window::MouseButton::Left,
                    bounds,
                    &ctx,
                ));
                assert_eq!(
                    v.tuning.windows_power_mode,
                    WindowsPowerModeChoice::Balanced
                );
                assert!(v.tuning.unsaved_draft);
                assert!(v.drain_actions().is_empty());
            });

        // Same-mode refresh must not revert the unsaved Balanced choice back to Performance.
        core.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
        core.windows
            .mode_settings
            .as_ref()
            .unwrap()
            .with_view(|v| {
                assert_eq!(
                    v.tuning.windows_power_mode,
                    WindowsPowerModeChoice::Balanced
                );
                assert!(v.tuning.unsaved_draft);
            });
        core.store.read(|cfg| {
            assert_eq!(
                cfg.profiles.mode("Balanced").tuning.windows_power_mode,
                SparseOverride::Value(WindowsPowerMode::Performance)
            );
        });

        // Saving commits Balanced and clears unsaved_draft.
        core.windows
            .mode_settings
            .as_ref()
            .unwrap()
            .with_view_mut(|v| v.tuning.click_save());
        core.drain_window_actions();
        core.store.read(|cfg| {
            assert_eq!(
                cfg.profiles.mode("Balanced").tuning.windows_power_mode,
                SparseOverride::Value(WindowsPowerMode::Balanced)
            );
        });
        core.sync_open_window_snapshots(WindowSurfaceId::ModeSettings);
        core.windows
            .mode_settings
            .as_ref()
            .unwrap()
            .with_view(|v| {
                assert_eq!(
                    v.tuning.windows_power_mode,
                    WindowsPowerModeChoice::Balanced
                );
                assert!(!v.tuning.unsaved_draft);
            });

        core.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}
