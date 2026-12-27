//! Phase 1b production runtime integration wiring `preysense-driver`, `preysense-gpu`,
//! `preysense-lighting`, `preysense-platform`, and `preysense-core` subsystems behind
//! `HardwareCoordinator` and `ProductionHardwareBackend`.
//!
//! Safety & lifecycle guarantees:
//! - Strictly lazy startup via [`open_production_runtime_lazy`]: zero hardware probes,
//!   driver opens, WMI queries, HID handles, lighting allocations, or dGPU wakes during
//!   tray-only initialization.
//! - Passive `CM_POWER_DATA` D0 gating before every NVML, NVAPI thermal, and NVPCF/RawRM
//!   call so sleeping dGPUs are never woken.
//! - Never fabricates zero for missing/unavailable sensors or out-of-range Panther Lake
//!   ERAM bytes (`0x3002`/`0x8002`/`0x7807`).
//! - Zero WMI fan-percentage fallback; every fan accepts 0 RPM / 0% duty requests;
//!   coupled CPU/GPU stages and Stage 11 terminal qualification remain enforced.
//! - Battery calibration uses exact `(1, 2, 1/0, [0; 5])`, gated by `uFunctionList & 0x02`
//!   and AC power, serialized via `BatteryService`, never mutating `charge_limit_enabled`.
//! - Auto refresh rate and DDS restoration target only the verified built-in panel.
//! - Explicit `ShutdownAndRestore` restores owned state in order and never stops an
//!   `ExternalAttached` driver service.

use std::borrow::Cow;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use preysense_contracts::{
    BatteryCalibrationCapability as ContractBatteryCalibrationCapability, BatteryCalibrationState,
    BatteryTelemetry, Clock, CommandEnvelope, CommandOutcome, CommandResult, CpuTelemetry,
    FanCommand, FanControlMode, FanTelemetry, GpuModeTile, GpuMuxMode, GpuSensorSupply,
    GpuTelemetry, HardwareBackend, HardwareBackendError, HardwareCommand, HardwareEvent,
    HardwareTransactionPlan, HardwareTransactionReport, PowerMode, PowerSourceKind, RequestId,
    ResolvedHardwarePolicy, RuntimeCapabilityDescriptor, StateGeneration, StepRecoveryKind,
    SubsystemLifecycleState, TelemetryDemand, TelemetryFreshness, TelemetrySample,
    TelemetrySnapshot, TransportAcquireError, TransportDomain, TransportHealthTracker,
    TransportPermit,
};
use preysense_defs::{registers, wmi as wmi_defs};
use preysense_driver::driver_abi::{
    CpuDriverBackend, DEFAULT_SERVICE_NAME, DriverBackend, DriverError,
    PhysicalMemoryByteAccess as DriverPhysMemAccess, Win32DriverDeviceOps,
};
use preysense_driver::epo::{DEFAULT_DRIVER_DATA_PATH, DTT_HEADER_SIZE, DTT_MAGIC, fnv1a32_seed0};
use preysense_driver::eram::{
    AcerEramRegion, AcerErm4Table, AcpiTableProvider, EcDiagnosticsReader, EcDiagnosticsSnapshot,
    NoopAcpiTableProvider, Win32AcpiTableProvider, read_it5570_xram_bytes, try_read_eram_u16_be,
};
use preysense_driver::mchbar;
use preysense_driver::msr::{
    CpuPowerLimitController, CpuProchotReadback, CpuTelemetryReader, IntelTccTempMasks,
    MSR_PLATFORM_INFO, MSR_TEMPERATURE_TARGET, PLATFORM_INFO_PROGRAMMABLE_TCC_OFFSET_BIT,
    TEMPERATURE_TARGET_LOCK_BIT,
};
use preysense_driver::scm::{EmbeddedDriverExtractor, PreySenseDriverService};
use preysense_gpu::dds::{
    DdsDisplayMode, GpuModeCapabilities, GpuModeCapabilityEvaluator, GpuModeEvalInput,
    NvCplBackend, NvCplSession, NvidiaDdsService, Win32NvCplBackend,
};
use preysense_gpu::nvapi_thermal::{
    NvapiThermalApi, NvapiThermalReader, NvapiThermalReading, WindowsNvapiThermalApi,
};
use preysense_gpu::nvml::{NvmlApi, NvmlManager, WindowsNvmlApi};
use preysense_gpu::nvpcf::{GpuPowerCap, GpuPowerCapState};
use preysense_gpu::power_gate::{
    GpuPowerStateProvider, POWER_DEVICE_D0, PowerGate, WindowsAdapterInfo,
    WindowsPowerStateProvider,
};
use preysense_gpu::raw_rm::{RuntimeRecovery, RuntimeTransport};
use preysense_lighting::devices::OemLightingController;
use preysense_lighting::transports::{AcerEcLightingCapabilities, transport_gate};
use preysense_lighting::win32_adapters::WMI_SMBIOS_QUERY;
use preysense_lighting::{EngineTickOutcome, UnifiedLightingEngine};
use preysense_platform::com::ComGuard;
use preysense_platform::hid::{CHICONY_SPECIAL_KEY_USAGE_PAGE, CHICONY_VENDOR_ID, HidFilter};
use preysense_platform::power::{HardwareOperationGate, read_system_power_source};
use preysense_platform::wmi::{
    LcdOverdriveControl, NativeWmiClient, WMI_TIMEOUT, WmiError, WmiObject, WmiSession, WmiValue,
    instance_path,
};

use crate::battery::{
    BatteryChargeLimitMode, BatteryConfigStore, BatteryDeviceHandle, BatteryHealthControlState,
    BatteryPowerReader, BatteryService, BatterySleepGuard, BatteryTelemetrySource,
    BatteryWmiTransport, SetBatteryHealthControlArgs, SystemPowerInfo,
};
use crate::cpu::adapter_power_limit::{
    AdapterPowerLimitService, EcPowerInletTelemetry as CoreInletTelemetry,
    PhysicalMemoryByteAccess as CorePhysMemAccess, PowerInletKind as CoreInletKind,
};
use crate::cpu::profile_manager::{parse_supported_profiles_mask, resolve_fallback_mode};
use crate::display::{
    DisplayManager, DisplayMode, DisplayOsAdapter, DisplayRouteBinding, DisplayWriteBlock,
    DisplayWritePurpose, PanelRoute,
};
use crate::fans::controllers::{
    DirectEcBoostWmiAdapter, DirectEcFanBoostController, NativeEcFanTableController,
};
use crate::fans::coordinator::{FanControlCoordinator, FanHardwareAdapter};
use crate::fans::registry::{FanHardwareProfile, FanHardwareProfileRegistry};
use crate::fans::types::{EcFanPolicy, FanCurveProfile, FanReferenceIdentity};
use crate::orchestrator::{
    DEFAULT_EVENT_QUEUE_CAPACITY, HardwareCoordinator, TransactionStepHandler, execute_transaction,
    map_backend_err as backend_err_to_result, transaction_step,
};
use crate::policy::{PolicyResolutionInput, PolicyResolutionOutput, ProfileResolver};
use crate::production_adapters::{
    DriverPhysicalMemoryAccess, GamingWmiInvoker, ProductionFanAdapterDeps,
    both_fans_auto_reader_from_wmi, build_production_direct_ec_wmi_adapter,
    build_production_fan_adapter, build_production_gpu_power_cap_factory,
    power_mode_reader_from_wmi,
};
use crate::scheduler::DemandScheduler;
use crate::telemetry::{
    CpuUsageMonitor, TelemetryDemandTracker, TelemetryMetrics, read_system_cpu_times,
};

// Verified Acer WMI constants matching `AcerWmi.cs` and `WmiController.cs`.
const WMI_MISC_SUPPORTED_MODES: u64 = 0x000A;
const WMI_MISC_POWER_MODE: u64 = 0x000B;
const WMI_MISC_BOOT_ANIMATION_AND_SOUND: u64 = 0x0006;
const WMI_MISC_GPU_MUX: u64 = 0x0002;
const WMI_FAN_BEHAVIOR_AUTO: u64 = 0x41_0009;
const WMI_FAN_BEHAVIOR_MAX: u64 = 0x82_0009;
const WMI_FAN_BEHAVIOR_CUSTOM: u64 = 0xC3_0009;
const WMI_APGE_COOL_BOOST_KIND_QUERY: u64 = 0x0007;
const WMI_APGE_COOL_BOOST_STATE_QUERY: u64 = 0x0207;
const WMI_APGE_COOL_BOOST_ENABLE: u64 = 0x10007;
const WMI_APGE_COOL_BOOST_DISABLE: u64 = 0x0007;
const WMI_APGE_KIND_COOL_BOOST: u8 = 1;
const DRIVER_RETRY_DELAY_MS: u64 = 5_000;
const WMI_APGE_USB_CHARGING_QUERY: u64 = 0x04;
const WMI_APGE_USB_STATE_ON: u64 = 0x0F;
const WMI_APGE_USB_STATE_OFF: u64 = 0x1F;
const DEFAULT_GPU_SWITCH_LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_FAN_DUTY_PERCENT: u8 = 100;

// ---------------------------------------------------------------------------
// Object-safe newtype adapters for concrete non-generic RuntimeSubsystems
// ---------------------------------------------------------------------------

/// Marker trait combining `WmiSession` with `Send` for coordinator-thread ownership.
pub trait SendWmiSession: WmiSession + Send {}
impl<T: WmiSession + Send> SendWmiSession for T {}

pub const DEFAULT_WMI_WORKER_QUEUE_CAPACITY: usize = 16;
const WMI_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(250);

// Battery and lighting can own separate MTA sessions. Serialize native Acer
// requests across them, including connection, and fail closed after a timeout.
static ACER_WMI_GATE: Mutex<()> = Mutex::new(());
static ACER_WMI_STALLED: OnceLock<()> = OnceLock::new();

type WmiWorkerFactory = Box<dyn FnOnce() -> Result<Box<dyn WmiSession>, WmiError> + Send>;

enum WmiWorkerFactorySource {
    Native,
    Custom(WmiWorkerFactory),
}

enum WmiWorkerRequest {
    GetObject {
        object_path: String,
        reply: SyncSender<Result<WmiObject, WmiError>>,
    },
    ExecQuery {
        wql: String,
        reply: SyncSender<Result<Vec<WmiObject>, WmiError>>,
    },
    ExecMethod {
        object_path: String,
        method_name: String,
        inputs: Vec<(String, WmiValue)>,
        reply: SyncSender<Result<WmiObject, WmiError>>,
    },
}

struct WmiWorkerHandle {
    tx: SyncSender<WmiWorkerRequest>,
    stopped: Receiver<()>,
}

/// Lazy single-threaded MTA COM WMI session proxy implementing [`SendWmiSession`].
///
/// Defers all thread, channel, and COM allocations until the first query, executes every
/// operation serially there, and bounds shutdown even if COM never returns.
pub struct ThreadedMtaWmiSession {
    namespace: Cow<'static, str>,
    factory: Option<WmiWorkerFactorySource>,
    worker: Option<WmiWorkerHandle>,
    queue_capacity: usize,
    init_failed_permanently: bool,
    stalled: bool,
    timeout: Duration,
    gaming_path: Option<String>,
    apge_path: Option<String>,
}

impl fmt::Debug for ThreadedMtaWmiSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThreadedMtaWmiSession")
            .field("namespace", &self.namespace)
            .field("worker_running", &self.worker.is_some())
            .field("queue_capacity", &self.queue_capacity)
            .finish()
    }
}

impl ThreadedMtaWmiSession {
    /// Creates a lazy native WMI proxy for `namespace` with zero allocations for `&'static str`.
    pub fn new(namespace: impl Into<Cow<'static, str>>) -> Self {
        let mut proxy = Self::acer_wmi();
        proxy.namespace = namespace.into();
        proxy
    }

    /// Creates a lazy native WMI proxy targeting Acer's `root\wmi` namespace with zero allocations.
    pub const fn acer_wmi() -> Self {
        Self {
            namespace: Cow::Borrowed(wmi_defs::NAMESPACE),
            factory: Some(WmiWorkerFactorySource::Native),
            worker: None,
            queue_capacity: DEFAULT_WMI_WORKER_QUEUE_CAPACITY,
            init_failed_permanently: false,
            stalled: false,
            timeout: WMI_TIMEOUT,
            gaming_path: None,
            apge_path: None,
        }
    }

    /// Creates a lazy proxy backed by a caller-supplied `!Send` `WmiSession` factory executed
    /// strictly inside the dedicated MTA worker thread.
    pub fn with_factory<F, S>(namespace: impl Into<Cow<'static, str>>, factory: F) -> Self
    where
        F: FnOnce() -> Result<S, WmiError> + Send + 'static,
        S: WmiSession + 'static,
    {
        let mut proxy = Self::new(namespace);
        proxy.factory = Some(WmiWorkerFactorySource::Custom(Box::new(move || {
            factory().map(|s| Box::new(s) as Box<dyn WmiSession>)
        })));
        proxy
    }

    pub fn is_worker_running(&self) -> bool {
        self.worker.is_some()
    }

    fn ensure_worker(&mut self) -> Result<(), WmiError> {
        if self.worker.is_some() {
            return Ok(());
        }
        if self.init_failed_permanently {
            return Err(WmiError::Connect {
                namespace: self.namespace.to_string(),
                message: "WMI worker factory already failed.".to_string(),
            });
        }
        let Some(source) = self.factory.take() else {
            return Err(WmiError::Connect {
                namespace: self.namespace.to_string(),
                message: "WMI worker factory was already consumed.".to_string(),
            });
        };
        let is_custom = matches!(source, WmiWorkerFactorySource::Custom(_));
        if !is_custom {
            self.factory = Some(WmiWorkerFactorySource::Native);
        }

        let (tx, rx) = mpsc::sync_channel::<WmiWorkerRequest>(self.queue_capacity.max(1));
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), WmiError>>(1);
        let ns = self.namespace.to_string();
        let (stopped_tx, stopped) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("preysense-wmi-mta".into())
            .spawn(move || {
                run_wmi_mta_worker(ns, source, rx, init_tx);
                let _ = stopped_tx.try_send(());
            })
            .map_err(|e| {
                if is_custom {
                    self.init_failed_permanently = true;
                }
                WmiError::ComInit(format!("Failed to spawn WMI MTA worker thread: {e}"))
            })?;

        match init_rx.recv_timeout(self.timeout) {
            Ok(Ok(())) => {
                self.worker = Some(WmiWorkerHandle { tx, stopped });
                Ok(())
            }
            Ok(Err(err)) => {
                if is_custom {
                    self.init_failed_permanently = true;
                }
                Err(err)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(WmiError::Stalled {
                operation: "Connect",
            }),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if is_custom {
                    self.init_failed_permanently = true;
                }
                Err(WmiError::ComInit(
                    "WMI MTA worker exited unexpectedly during initialization.".to_string(),
                ))
            }
        }
    }

    fn call_worker<T>(
        &mut self,
        operation: &'static str,
        build_req: impl FnOnce(SyncSender<Result<T, WmiError>>) -> WmiWorkerRequest,
    ) -> Result<T, WmiError> {
        if self.stalled {
            return Err(WmiError::Stalled { operation });
        }
        let native_acer = matches!(self.factory, Some(WmiWorkerFactorySource::Native))
            && self.namespace.eq_ignore_ascii_case(wmi_defs::NAMESPACE);
        let _gate = if native_acer {
            let guard =
                preysense_platform::try_lock_unpoisoned(&ACER_WMI_GATE).ok_or_else(|| {
                    WmiError::Operation {
                        operation,
                        message: "Acer WMI is busy.".into(),
                    }
                })?;
            if ACER_WMI_STALLED.get().is_some() {
                return Err(WmiError::Stalled { operation });
            }
            Some(guard)
        } else {
            None
        };
        let result = self.dispatch(operation, build_req);
        if matches!(result, Err(WmiError::Stalled { .. })) {
            self.stalled = true;
            if native_acer {
                let _ = ACER_WMI_STALLED.set(());
            }
            // Disconnect immediately. The worker owns its COM objects until it unwinds.
            self.worker = None;
        }
        result
    }

    fn dispatch<T>(
        &mut self,
        operation: &'static str,
        build_req: impl FnOnce(SyncSender<Result<T, WmiError>>) -> WmiWorkerRequest,
    ) -> Result<T, WmiError> {
        self.ensure_worker()?;
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let req = build_req(reply_tx);
        let send_failed = match self.worker.as_ref() {
            Some(worker) => worker.tx.try_send(req).is_err(),
            None => true,
        };
        if send_failed {
            self.shutdown_worker();
            return Err(WmiError::Operation {
                operation,
                message: "WMI worker channel closed unexpectedly.".to_string(),
            });
        }
        match reply_rx.recv_timeout(self.timeout) {
            Ok(res) => res,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(WmiError::Stalled { operation }),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.shutdown_worker();
                Err(WmiError::Operation {
                    operation,
                    message: "WMI worker exited before replying.".to_string(),
                })
            }
        }
    }

    fn shutdown_worker(&mut self) {
        if let Some(worker) = self.worker.take() {
            drop(worker.tx);
            let _ = worker.stopped.recv_timeout(WMI_SHUTDOWN_TIMEOUT);
        }
    }

    fn resolve_method_path(&mut self, path: &str) -> Result<String, WmiError> {
        let cached = match path {
            wmi_defs::CLASS_GAMING_FUNCTION => &self.gaming_path,
            wmi_defs::CLASS_APGE_ACTION => &self.apge_path,
            _ => return Ok(path.to_owned()), // Already bound by the caller.
        };
        if let Some(bound) = cached {
            return Ok(bound.clone());
        }
        let rows = self.exec_query(&format!("SELECT InstanceName FROM {path}"))?;
        let [row] = rows.as_slice() else {
            return Err(WmiError::Operation {
                operation: "DiscoverInstance",
                message: format!("Expected one {path} instance, found {}.", rows.len()),
            });
        };
        let name = row
            .properties
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("InstanceName"))
            .and_then(|(_, value)| value.as_str())
            .ok_or_else(|| WmiError::NotFound(format!("{path}.InstanceName")))?;
        let bound = instance_path(path, name)?;
        if path == wmi_defs::CLASS_GAMING_FUNCTION {
            self.gaming_path = Some(bound.clone());
        } else {
            self.apge_path = Some(bound.clone());
        }
        Ok(bound)
    }
}

impl WmiSession for ThreadedMtaWmiSession {
    fn namespace(&self) -> &str {
        self.namespace.as_ref()
    }

    fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError> {
        let path = object_path.to_string();
        self.call_worker("GetObject", |reply| WmiWorkerRequest::GetObject {
            object_path: path,
            reply,
        })
    }

    fn exec_query(&mut self, wql: &str) -> Result<Vec<WmiObject>, WmiError> {
        let query = wql.to_string();
        self.call_worker("ExecQuery", |reply| WmiWorkerRequest::ExecQuery {
            wql: query,
            reply,
        })
    }

    fn exec_method(
        &mut self,
        object_path: &str,
        method_name: &str,
        inputs: &[(&str, WmiValue)],
    ) -> Result<WmiObject, WmiError> {
        let path = self.resolve_method_path(object_path)?;
        let method = method_name.to_string();
        let owned_inputs: Vec<(String, WmiValue)> = inputs
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect();
        self.call_worker("ExecMethod", |reply| WmiWorkerRequest::ExecMethod {
            object_path: path,
            method_name: method,
            inputs: owned_inputs,
            reply,
        })
    }
}

impl Drop for ThreadedMtaWmiSession {
    fn drop(&mut self) {
        self.shutdown_worker();
    }
}

fn run_wmi_mta_worker(
    namespace: String,
    source: WmiWorkerFactorySource,
    rx: Receiver<WmiWorkerRequest>,
    init_tx: SyncSender<Result<(), WmiError>>,
) {
    let _com = match ComGuard::init_mta() {
        Ok(guard) => guard,
        Err(e) => {
            let _ = init_tx.send(Err(WmiError::ComInit(e.to_string())));
            return;
        }
    };
    let mut session: Box<dyn WmiSession> = match source {
        WmiWorkerFactorySource::Native => match NativeWmiClient::connect(&namespace) {
            Ok(client) => Box::new(client),
            Err(e) => {
                let _ = init_tx.send(Err(e));
                return;
            }
        },
        WmiWorkerFactorySource::Custom(factory) => match factory() {
            Ok(custom) => custom,
            Err(e) => {
                let _ = init_tx.send(Err(e));
                return;
            }
        },
    };
    if init_tx.send(Ok(())).is_err() {
        return;
    }
    // Idle until the next request or sender disconnect. Only the caller waits on a deadline.
    for req in rx {
        match req {
            WmiWorkerRequest::GetObject { object_path, reply } => {
                let _ = reply.send(session.get_object(&object_path));
            }
            WmiWorkerRequest::ExecQuery { wql, reply } => {
                let _ = reply.send(session.exec_query(&wql));
            }
            WmiWorkerRequest::ExecMethod {
                object_path,
                method_name,
                inputs,
                reply,
            } => {
                let borrowed: Vec<(&str, WmiValue)> = inputs
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.clone()))
                    .collect();
                let _ = reply.send(session.exec_method(&object_path, &method_name, &borrowed));
            }
        }
    }
    // Drop the WMI session before `_com` runs `CoUninitialize`.
    drop(session);
}

/// Shared thread-safe wrapper around a pluggable [`GpuPowerStateProvider`].
#[derive(Clone)]
pub struct SharedPowerStateProvider(pub Arc<dyn GpuPowerStateProvider>);

impl fmt::Debug for SharedPowerStateProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SharedPowerStateProvider")
            .field(&self.0)
            .finish()
    }
}

impl GpuPowerStateProvider for SharedPowerStateProvider {
    fn query_display_power_state(&self, hardware_id_substring: &str) -> Option<i32> {
        self.0.query_display_power_state(hardware_id_substring)
    }

    fn read_nvidia_display_disabled(&self) -> Option<bool> {
        self.0.read_nvidia_display_disabled()
    }

    fn has_single_nvidia_display_adapter(&self) -> bool {
        self.0.has_single_nvidia_display_adapter()
    }

    fn is_discrete_gpu_only_display(&self) -> bool {
        self.0.is_discrete_gpu_only_display()
    }

    fn read_windows_nvidia_adapters(&self) -> Result<Vec<WindowsAdapterInfo>, String> {
        self.0.read_windows_nvidia_adapters()
    }

    fn set_nvidia_display_enabled(&self, enabled: bool) -> Result<(), String> {
        self.0.set_nvidia_display_enabled(enabled)
    }
}

/// Shared wrapper around a pluggable [`NvmlApi`].
#[derive(Clone)]
pub struct SharedNvmlApi(pub Arc<Mutex<dyn NvmlApi>>);

impl fmt::Debug for SharedNvmlApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedNvmlApi").finish_non_exhaustive()
    }
}

impl NvmlApi for SharedNvmlApi {
    fn init(&mut self) -> Result<(), i32> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).init()
    }
    fn shutdown(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).shutdown();
    }
    fn get_device_handle_by_index(&mut self, index: u32) -> Option<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_device_handle_by_index(index)
    }
    fn get_power_usage_mw(&mut self, device: usize) -> Option<u32> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_power_usage_mw(device)
    }
    fn get_default_power_limit_mw(&mut self, device: usize) -> Option<u32> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_default_power_limit_mw(device)
    }
    fn get_power_limit_constraints_mw(&mut self, device: usize) -> Option<(u32, u32)> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_power_limit_constraints_mw(device)
    }
    fn get_enforced_power_limit_mw(&mut self, device: usize) -> Option<u32> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_enforced_power_limit_mw(device)
    }
    fn get_memory_info_bytes(&mut self, device: usize) -> Option<(u64, u64)> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_memory_info_bytes(device)
    }
    fn get_clock_mhz(&mut self, device: usize, clock_type: i32) -> Option<u32> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_clock_mhz(device, clock_type)
    }
    fn get_throttle_reasons(&mut self, device: usize) -> Option<u64> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_throttle_reasons(device)
    }
    fn get_gpu_utilization(&mut self, device: usize) -> Option<u32> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_gpu_utilization(device)
    }
    fn get_temperature_c(&mut self, device: usize) -> Option<u32> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_temperature_c(device)
    }
    fn get_vbios_version(&mut self, device: usize) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_vbios_version(device)
    }
}

/// Shared wrapper around a pluggable [`NvapiThermalApi`].
#[derive(Clone)]
pub struct SharedNvapiThermalApi(pub Arc<Mutex<dyn NvapiThermalApi>>);

impl fmt::Debug for SharedNvapiThermalApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedNvapiThermalApi")
            .finish_non_exhaustive()
    }
}

impl NvapiThermalApi for SharedNvapiThermalApi {
    fn initialize(&mut self) -> Result<Option<usize>, String> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .initialize()
    }
    fn read_sensors(&mut self, gpu: usize, buf: &mut [u8]) -> i32 {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .read_sensors(gpu, buf)
    }
    fn read_channels(&mut self, gpu: usize, buf: &mut [u8]) -> i32 {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .read_channels(gpu, buf)
    }
    fn reset(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).reset();
    }
}

/// Wrapper around a pluggable [`NvCplBackend`].
#[derive(Clone)]
pub struct SharedNvCplBackend(pub Arc<dyn NvCplBackend>);

impl fmt::Debug for SharedNvCplBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SharedNvCplBackend").field(&self.0).finish()
    }
}

impl NvCplBackend for SharedNvCplBackend {
    fn open_session(&self) -> Result<Box<dyn NvCplSession>, String> {
        self.0.open_session()
    }
}

/// Boxed wrapper for [`DisplayOsAdapter`].
pub struct BoxDisplayOsAdapter(pub Box<dyn DisplayOsAdapter>);

impl fmt::Debug for BoxDisplayOsAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoxDisplayOsAdapter")
            .finish_non_exhaustive()
    }
}

impl DisplayOsAdapter for BoxDisplayOsAdapter {
    fn read_panel_routes(&self, include_inactive: bool) -> Vec<PanelRoute> {
        self.0.read_panel_routes(include_inactive)
    }
    fn enum_display_devices(&self) -> Vec<crate::display::DisplayDeviceInfo> {
        self.0.enum_display_devices()
    }
    fn enum_monitor_interfaces(&self, adapter: &str) -> Vec<crate::display::DisplayDeviceInfo> {
        self.0.enum_monitor_interfaces(adapter)
    }
    fn current_display_mode(&self, device_name: &str) -> Option<DisplayMode> {
        self.0.current_display_mode(device_name)
    }
    fn enumerate_display_modes(&self, device_name: &str) -> Vec<DisplayMode> {
        self.0.enumerate_display_modes(device_name)
    }
    fn change_display_frequency(
        &mut self,
        device_name: &str,
        mode: &DisplayMode,
        hz: u32,
    ) -> Result<(), i32> {
        self.0.change_display_frequency(device_name, mode, hz)
    }
    fn read_monitor_edid(&self, device_path: &str) -> Option<Vec<u8>> {
        self.0.read_monitor_edid(device_path)
    }
    fn read_active_internal_monitor_instances(&self) -> Vec<String> {
        self.0.read_active_internal_monitor_instances()
    }
}

/// Boxed wrapper for [`BatteryWmiTransport`].
pub struct BoxBatteryWmiTransport(pub Box<dyn BatteryWmiTransport>);

impl fmt::Debug for BoxBatteryWmiTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoxBatteryWmiTransport")
            .finish_non_exhaustive()
    }
}

impl BatteryWmiTransport for BoxBatteryWmiTransport {
    fn read_health_control_status(&mut self) -> crate::battery::BatteryHealthControlReading {
        self.0.read_health_control_status()
    }
    fn set_battery_health_control(&mut self, args: SetBatteryHealthControlArgs) -> bool {
        self.0.set_battery_health_control(args)
    }
}

/// Boxed wrapper for [`BatteryConfigStore`].
pub struct BoxBatteryConfigStore(pub Box<dyn BatteryConfigStore>);

impl fmt::Debug for BoxBatteryConfigStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoxBatteryConfigStore")
            .finish_non_exhaustive()
    }
}

impl BatteryConfigStore for BoxBatteryConfigStore {
    fn read_charge_limit_enabled(&self) -> Option<bool> {
        self.0.read_charge_limit_enabled()
    }
    fn write_charge_limit_enabled(&mut self, enabled: bool) -> Result<(), String> {
        self.0.write_charge_limit_enabled(enabled)
    }
    fn read_calibration_in_progress(&self) -> Option<bool> {
        self.0.read_calibration_in_progress()
    }
    fn write_calibration_in_progress(&mut self, active: bool) -> Result<(), String> {
        self.0.write_calibration_in_progress(active)
    }
    fn write_last_calibrated_unix_ms(&mut self, unix_ms: i64) -> Result<(), String> {
        self.0.write_last_calibrated_unix_ms(unix_ms)
    }
}

/// Boxed wrapper for [`BatterySleepGuard`].
pub struct BoxBatterySleepGuard(pub Box<dyn BatterySleepGuard>);

impl fmt::Debug for BoxBatterySleepGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoxBatterySleepGuard")
            .finish_non_exhaustive()
    }
}

impl BatterySleepGuard for BoxBatterySleepGuard {
    fn is_active(&self) -> bool {
        self.0.is_active()
    }
    fn acquire(&mut self) -> bool {
        self.0.acquire()
    }
    fn release(&mut self) {
        self.0.release();
    }
    fn refresh(&mut self) -> bool {
        self.0.refresh()
    }
}

/// Boxed wrapper for [`BatteryTelemetrySource`].
pub struct BoxBatteryTelemetrySource(pub Box<dyn BatteryTelemetrySource>);

impl fmt::Debug for BoxBatteryTelemetrySource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoxBatteryTelemetrySource")
            .finish_non_exhaustive()
    }
}

impl BatteryTelemetrySource for BoxBatteryTelemetrySource {
    fn system_power_info(&mut self) -> SystemPowerInfo {
        self.0.system_power_info()
    }
    fn enumerate_device_paths(&mut self) -> Vec<String> {
        self.0.enumerate_device_paths()
    }
    fn open_device(&mut self, device_path: &str) -> Option<Box<dyn BatteryDeviceHandle>> {
        self.0.open_device(device_path)
    }
}

/// Convenience alias for the concrete non-generic [`BatteryService`] held by [`RuntimeSubsystems`].
pub type RuntimeBatteryService =
    BatteryService<BoxBatteryWmiTransport, BoxBatteryConfigStore, BoxBatterySleepGuard>;

/// Lazy factory creating a [`DriverBackend`] only when first needed.
pub type DriverFactory = Box<dyn FnMut() -> Result<Arc<DriverBackend>, DriverError> + Send>;

/// Lazy factory creating a coordinator-owned [`SendWmiSession`] only when first needed.
pub type WmiSessionFactory = Box<dyn FnMut() -> Result<Box<dyn SendWmiSession>, String> + Send>;

/// Lazy factory creating a [`GpuPowerCap`] only when the dGPU is passively confirmed awake.
pub type GpuPowerCapFactory = Box<dyn FnOnce() -> Result<GpuPowerCap, String> + Send>;

/// Power-source query hook (production uses `preysense_platform::power::read_system_power_source`).
pub type PowerSourceReader = Arc<dyn Fn() -> PowerSourceKind + Send + Sync>;

/// Factory constructing a [`DirectEcBoostWmiAdapter`] bridging WMI fan behavior handoff.
pub trait SendDirectEcBoostWmiAdapter: DirectEcBoostWmiAdapter + Send {}
impl<T: DirectEcBoostWmiAdapter + Send> SendDirectEcBoostWmiAdapter for T {}

/// Thin bridge exposing [`DriverBackend`] physical memory and verified IT5570 XRAM
/// reads through `crate::cpu::adapter_power_limit::PhysicalMemoryByteAccess`.
struct DriverPhysMemBridge<'a> {
    driver: &'a DriverBackend,
}

impl CorePhysMemAccess for DriverPhysMemBridge<'_> {
    fn read_physical_byte(&self, address: u64) -> Option<u8> {
        DriverPhysMemAccess::read_physical_byte(self.driver, address)
    }

    fn write_physical_byte(&mut self, address: u64, value: u8) -> bool {
        DriverPhysMemAccess::write_physical_byte(self.driver, address, value)
    }

    fn read_ite_chip_id(&self) -> Option<u16> {
        self.driver.try_read_ite_ec_chip_id().map(|c| c.chip_id)
    }

    fn read_ite_xram_byte(&self, xram_addr: u16) -> Option<u8> {
        let mut buf = [0u8; 1];
        if read_it5570_xram_bytes(self.driver, xram_addr, &mut buf).is_ok() {
            Some(buf[0])
        } else {
            None
        }
    }
}

/// Bridges `DriverBackend` to `DirectEcFanBoostController` while recording writes.
struct DriverPhysMemSlot<'a> {
    driver: &'a DriverBackend,
    writes: usize,
}

impl CorePhysMemAccess for DriverPhysMemSlot<'_> {
    fn read_physical_byte(&self, address: u64) -> Option<u8> {
        DriverPhysMemAccess::read_physical_byte(self.driver, address)
    }

    fn write_physical_byte(&mut self, address: u64, value: u8) -> bool {
        let ok = DriverPhysMemAccess::write_physical_byte(self.driver, address, value);
        if ok {
            self.writes += 1;
        }
        ok
    }

    fn read_ite_chip_id(&self) -> Option<u16> {
        self.driver.try_read_ite_ec_chip_id().map(|c| c.chip_id)
    }

    fn read_ite_xram_byte(&self, xram_addr: u16) -> Option<u8> {
        self.driver.try_read_ite_ec_xram_byte_fast(xram_addr)
    }
}

/// Returns the descriptive HID filter for Chicony special-key mode/Predator buttons
/// without opening any device handle.
pub fn special_key_hid_filter() -> HidFilter {
    HidFilter {
        vendor_id: Some(CHICONY_VENDOR_ID),
        product_id: None,
        usage_page: Some(CHICONY_SPECIAL_KEY_USAGE_PAGE),
        usage: None,
        exclude_windows_exclusive: true,
    }
}

/// Configuration governing lazy initialization, hardware qualification gates, and policies.
pub struct HardwareRuntimeConfig {
    pub product_name: String,
    pub board_product: Option<String>,
    pub bios_version: Option<String>,
    pub ec_version: Option<String>,
    pub driver_service_name: String,
    pub wmi_gaming_object_path: String,
    pub wmi_apge_object_path: Option<String>,
    pub intel_cpu_family_model: Option<(i32, i32)>,
    pub has_known_tcc_offset_width: bool,
    pub allow_driver_service_start: bool,
    pub battery_calibration_write_qualified: bool,
    pub rated_adapter_confirmed: bool,
    pub preserve_external_gpu_cap: bool,
    pub block_gpu_power_cap_on_battery: bool,
    pub block_gpu_power_cap_in_eco: bool,
    pub cool_boost_supported: bool,
    pub dds_confirmation_attempts: usize,
    pub dds_confirmation_delay: Duration,
    pub fan_variant_bit: i32,
    pub cpu_static_pl1_floor_watts: Option<i32>,
    pub cpu_static_pl2_floor_watts: Option<i32>,
    pub max_cpu_rpm_fallback: Option<u32>,
    pub max_gpu_rpm_fallback: Option<u32>,
    pub eram_model_hint: Option<String>,
    pub epo_config_path: Option<PathBuf>,
    pub policy_input: Option<PolicyResolutionInput>,
    pub clock: Arc<dyn Clock>,
    /// Strictly false by default so sleeping dGPU D3 gating guarantees zero NVPCF calls.
    pub allow_sleep_safe_gpu_cap_in_d3: bool,
}

impl fmt::Debug for HardwareRuntimeConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HardwareRuntimeConfig")
            .field("product_name", &self.product_name)
            .field("board_product", &self.board_product)
            .field("bios_version", &self.bios_version)
            .field("ec_version", &self.ec_version)
            .field("driver_service_name", &self.driver_service_name)
            .field(
                "allow_driver_service_start",
                &self.allow_driver_service_start,
            )
            .field(
                "battery_calibration_write_qualified",
                &self.battery_calibration_write_qualified,
            )
            .field("cool_boost_supported", &self.cool_boost_supported)
            .field("fan_variant_bit", &self.fan_variant_bit)
            .finish_non_exhaustive()
    }
}

impl HardwareRuntimeConfig {
    pub fn new(product_name: impl Into<String>, clock: Arc<dyn Clock>) -> Self {
        Self {
            product_name: product_name.into(),
            board_product: None,
            bios_version: None,
            ec_version: None,
            driver_service_name: DEFAULT_SERVICE_NAME.to_string(),
            wmi_gaming_object_path: wmi_defs::CLASS_GAMING_FUNCTION.to_string(),
            wmi_apge_object_path: Some(wmi_defs::CLASS_APGE_ACTION.to_string()),
            intel_cpu_family_model: None,
            has_known_tcc_offset_width: false,
            allow_driver_service_start: false,
            battery_calibration_write_qualified: false,
            rated_adapter_confirmed: false,
            preserve_external_gpu_cap: true,
            block_gpu_power_cap_on_battery: true,
            block_gpu_power_cap_in_eco: true,
            cool_boost_supported: false,
            dds_confirmation_attempts: 3,
            dds_confirmation_delay: Duration::ZERO,
            fan_variant_bit: 0,
            cpu_static_pl1_floor_watts: None,
            cpu_static_pl2_floor_watts: None,
            max_cpu_rpm_fallback: None,
            max_gpu_rpm_fallback: None,
            eram_model_hint: None,
            epo_config_path: Some(PathBuf::from(DEFAULT_DRIVER_DATA_PATH)),
            policy_input: None,
            clock,
            allow_sleep_safe_gpu_cap_in_d3: false,
        }
    }

    pub fn fan_identity(&self) -> FanReferenceIdentity {
        FanReferenceIdentity {
            model: Some(self.product_name.clone()),
            bios_version: self.bios_version.clone(),
            ec_version: self.ec_version.clone(),
            board_product: self.board_product.clone(),
        }
    }

    fn resolved_eram_model(&self) -> &str {
        self.eram_model_hint
            .as_deref()
            .unwrap_or(&self.product_name)
    }

    fn resolved_tcc_masks(&self) -> IntelTccTempMasks {
        self.intel_cpu_family_model
            .map(|(f, m)| IntelTccTempMasks::resolve(f, m))
            .unwrap_or_else(IntelTccTempMasks::resolve_for_current_cpu)
    }

    fn resolved_writable_tcc_masks(&self) -> Option<IntelTccTempMasks> {
        let (f, m) = self
            .intel_cpu_family_model
            .or_else(IntelTccTempMasks::try_get_intel_family_model)?;
        IntelTccTempMasks::resolve_writable(f, m)
    }
}

/// Pluggable subsystem bundle spanning driver, GPU, lighting, platform, and core services.
///
/// Every slot supports lazy construction or deterministic fake injection without touching
/// real hardware during tray-only startup.
pub struct RuntimeSubsystems {
    // preysense-driver
    production_driver_start: bool,
    pub driver: Option<Arc<DriverBackend>>,
    pub driver_factory: Option<DriverFactory>,
    pub acpi_provider: Arc<dyn AcpiTableProvider>,
    pub direct_ec_fan_boost: Option<DirectEcFanBoostController>,
    pub direct_ec_wmi_adapter: Option<Box<dyn SendDirectEcBoostWmiAdapter>>,

    // preysense-gpu
    pub power_gate: Arc<PowerGate<SharedPowerStateProvider>>,
    pub nvml: Option<Arc<NvmlManager<SharedNvmlApi>>>,
    pub nvapi_thermal: Option<Arc<NvapiThermalReader<SharedNvapiThermalApi>>>,
    pub gpu_power_cap: Option<GpuPowerCap>,
    pub gpu_power_cap_factory: Option<GpuPowerCapFactory>,
    pub dds: Option<NvidiaDdsService<SharedNvCplBackend>>,

    // preysense-lighting
    pub lighting: UnifiedLightingEngine,
    pub oem_lighting: Option<Arc<OemLightingController>>,

    // preysense-platform
    pub wmi_session: Option<Box<dyn SendWmiSession>>,
    pub wmi_session_factory: Option<WmiSessionFactory>,
    pub power_source_reader: PowerSourceReader,
    pub hardware_gate: Arc<HardwareOperationGate>,
    pub hid_filter: HidFilter,

    // preysense-core
    pub battery_service: Option<RuntimeBatteryService>,
    pub battery_power_reader: Option<BatteryPowerReader<BoxBatteryTelemetrySource>>,
    pub display_manager: Option<DisplayManager<BoxDisplayOsAdapter>>,
    pub fan_coordinator: FanControlCoordinator,
    pub fan_adapter: Option<Box<dyn FanHardwareAdapter>>,
    pub scheduler: DemandScheduler,
}

impl fmt::Debug for RuntimeSubsystems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeSubsystems")
            .field("has_driver", &self.driver.is_some())
            .field("has_driver_factory", &self.driver_factory.is_some())
            .field("power_gate", &self.power_gate)
            .field("has_nvml", &self.nvml.is_some())
            .field("has_nvapi_thermal", &self.nvapi_thermal.is_some())
            .field("has_gpu_power_cap", &self.gpu_power_cap.is_some())
            .field("has_dds", &self.dds.is_some())
            .field("lighting_state", &self.lighting.lifecycle_state())
            .field("has_oem_lighting", &self.oem_lighting.is_some())
            .field("has_wmi", &self.wmi_session.is_some())
            .field("has_battery_service", &self.battery_service.is_some())
            .field("has_display_manager", &self.display_manager.is_some())
            .field("has_fan_adapter", &self.fan_adapter.is_some())
            .finish_non_exhaustive()
    }
}

impl RuntimeSubsystems {
    /// Builds default production subsystem handles lazily. Zero hardware probes,
    /// driver extractions, SCM queries, COM calls, DLL loads, or dGPU wakes happen here.
    pub fn production_lazy(config: &HardwareRuntimeConfig) -> Self {
        let service_name = config.driver_service_name.clone();
        let driver_factory: DriverFactory = Box::new(move || {
            let ops = Arc::new(Mutex::new(Win32DriverDeviceOps::new()));
            // Never fall back to raw SCM startup without the verified extractor.
            let extractor =
                EmbeddedDriverExtractor::default_location().map_err(DriverError::ServiceError)?;
            let service =
                PreySenseDriverService::new(&service_name, ops.clone(), Arc::new(extractor))
                    .map_err(DriverError::ServiceError)?;
            DriverBackend::new(&service_name, ops, Some(Arc::new(service))).map(Arc::new)
        });

        let power_gate = Arc::new(PowerGate::new(SharedPowerStateProvider(Arc::new(
            WindowsPowerStateProvider::new(),
        ))));
        let nvml = Some(Arc::new(NvmlManager::new(SharedNvmlApi(Arc::new(
            Mutex::new(WindowsNvmlApi::new()),
        )))));
        let nvapi_thermal = Some(Arc::new(NvapiThermalReader::new(SharedNvapiThermalApi(
            Arc::new(Mutex::new(WindowsNvapiThermalApi::new())),
        ))));
        let dds = Some(NvidiaDdsService::new(SharedNvCplBackend(Arc::new(
            Win32NvCplBackend,
        ))));
        let gpu_power_cap_factory = Some(build_production_gpu_power_cap_factory(
            Arc::clone(&power_gate),
            Arc::clone(&config.clock),
        ));

        Self {
            driver: None,
            production_driver_start: true,
            driver_factory: Some(driver_factory),
            acpi_provider: Arc::new(Win32AcpiTableProvider),
            direct_ec_fan_boost: None,
            direct_ec_wmi_adapter: None,
            power_gate,
            nvml,
            nvapi_thermal,
            gpu_power_cap: None,
            gpu_power_cap_factory,
            dds,
            lighting: UnifiedLightingEngine::new(),
            oem_lighting: None,
            wmi_session: None,
            wmi_session_factory: Some(Box::new(|| Ok(Box::new(ThreadedMtaWmiSession::acer_wmi())))),
            power_source_reader: Arc::new(read_system_power_source),
            hardware_gate: Arc::new(HardwareOperationGate::new()),
            hid_filter: special_key_hid_filter(),
            battery_service: None,
            battery_power_reader: None,
            display_manager: None,
            fan_coordinator: FanControlCoordinator::new(),
            fan_adapter: None,
            scheduler: DemandScheduler::new(Arc::clone(&config.clock)),
        }
    }

    /// Minimal empty subsystem skeleton for deterministic fake/test assembly.
    /// Never references Win32 hardware providers.
    pub fn with_providers(
        clock: Arc<dyn Clock>,
        power_state_provider: Arc<dyn GpuPowerStateProvider>,
        power_source_reader: PowerSourceReader,
    ) -> Self {
        Self {
            driver: None,
            production_driver_start: false,
            driver_factory: None,
            acpi_provider: Arc::new(NoopAcpiTableProvider),
            direct_ec_fan_boost: None,
            direct_ec_wmi_adapter: None,
            power_gate: Arc::new(PowerGate::new(SharedPowerStateProvider(
                power_state_provider,
            ))),
            nvml: None,
            nvapi_thermal: None,
            gpu_power_cap: None,
            gpu_power_cap_factory: None,
            dds: None,
            lighting: UnifiedLightingEngine::new(),
            oem_lighting: None,
            wmi_session: None,
            wmi_session_factory: None,
            power_source_reader,
            hardware_gate: Arc::new(HardwareOperationGate::new()),
            hid_filter: special_key_hid_filter(),
            battery_service: None,
            battery_power_reader: None,
            display_manager: None,
            fan_coordinator: FanControlCoordinator::new(),
            fan_adapter: None,
            scheduler: DemandScheduler::new(clock),
        }
    }
}

/// Optional captured baselines persisted in memory strictly to restore owned mutations on shutdown.
#[derive(Debug, Clone, Default)]
struct SessionBaselines {
    driver_retry_after_ms: u64,
    independent_boot_sound: Option<bool>,
    cpu_msr_610: Option<u64>,
    cpu_mmio_regs: Option<(u64, u32, u32)>,
    cpu_prochot_msr_1a2: Option<u64>,
    owned_gpu_cap: Option<GpuPowerCapState>,
    direct_ec_boost_applied: bool,
    last_fan_mode: Option<FanControlMode>,
    last_power_mode: Option<PowerMode>,
    cached_supported_modes: Option<Vec<PowerMode>>,
    cached_mchbar: Option<u64>,
    verified_eram_base: Option<u64>,
    last_lighting_tick_ms: Option<u64>,
    lighting_was_active_before_suspend: bool,
    suspended: bool,
    last_nvapi_thermal: NvapiThermalReading,
    last_transaction: Option<HardwareTransactionReport>,
    next_internal_req_id: u64,
    shutdown_done: bool,
    last_power_source: PowerSourceKind,
    last_valid_cpu: Option<CpuTelemetry>,
    last_valid_fans: Option<FanTelemetry>,
    last_valid_gpu: Option<GpuTelemetry>,
}

impl SessionBaselines {
    fn next_req_id(&mut self) -> RequestId {
        self.next_internal_req_id = self.next_internal_req_id.saturating_add(1);
        RequestId(self.next_internal_req_id)
    }
}

struct SharedWmiSlot {
    session: Option<Box<dyn SendWmiSession>>,
    factory: Option<WmiSessionFactory>,
}

impl SharedWmiSlot {
    fn ensure_initialized(&mut self) -> Result<&mut Box<dyn SendWmiSession>, String> {
        if self.session.is_none() {
            let Some(factory) = self.factory.as_mut() else {
                return Err("WMI session backend is not configured.".to_string());
            };
            let session = factory()?;
            self.session = Some(session);
        }
        self.session
            .as_mut()
            .ok_or_else(|| "WMI session unavailable.".to_string())
    }
}

struct SharedWmiHandle {
    namespace: Cow<'static, str>,
    slot: Arc<Mutex<SharedWmiSlot>>,
}

impl WmiSession for SharedWmiHandle {
    fn namespace(&self) -> &str {
        self.namespace.as_ref()
    }

    fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError> {
        let mut guard = preysense_platform::try_lock_unpoisoned(&self.slot).ok_or_else(|| {
            WmiError::Operation {
                operation: "GetObject",
                message: "Shared WMI session lock is busy.".to_string(),
            }
        })?;
        let session = guard
            .ensure_initialized()
            .map_err(|message| WmiError::Connect {
                namespace: self.namespace.to_string(),
                message,
            })?;
        session.get_object(object_path)
    }

    fn exec_query(&mut self, wql: &str) -> Result<Vec<WmiObject>, WmiError> {
        let mut guard = preysense_platform::try_lock_unpoisoned(&self.slot).ok_or_else(|| {
            WmiError::Operation {
                operation: "ExecQuery",
                message: "Shared WMI session lock is busy.".to_string(),
            }
        })?;
        let session = guard
            .ensure_initialized()
            .map_err(|message| WmiError::Connect {
                namespace: self.namespace.to_string(),
                message,
            })?;
        session.exec_query(wql)
    }

    fn exec_method(
        &mut self,
        object_path: &str,
        method_name: &str,
        inputs: &[(&str, WmiValue)],
    ) -> Result<WmiObject, WmiError> {
        let mut guard = preysense_platform::try_lock_unpoisoned(&self.slot).ok_or_else(|| {
            WmiError::Operation {
                operation: "ExecMethod",
                message: "Shared WMI session lock is busy.".to_string(),
            }
        })?;
        let session = guard
            .ensure_initialized()
            .map_err(|message| WmiError::Connect {
                namespace: self.namespace.to_string(),
                message,
            })?;
        session.exec_method(object_path, method_name, inputs)
    }
}

/// A timeout only ends the caller's wait. Keep the original permit until teardown
/// so even a later availability reset cannot admit a competing native call.
struct WmiLane {
    tracker: TransportHealthTracker,
    stalled: OnceLock<TransportPermit>,
}

impl WmiLane {
    fn acquire(&self, clock: &dyn Clock) -> Result<WmiPermit<'_>, HardwareBackendError> {
        if self.stalled.get().is_some() || ACER_WMI_STALLED.get().is_some() {
            self.tracker.mark_unavailable(TransportDomain::Wmi);
            return Err(HardwareBackendError::TemporarilyUnavailable(
                "WMI is stalled.".into(),
            ));
        }
        Ok(WmiPermit {
            lane: self,
            permit: acquire_transport_in(&self.tracker, clock, TransportDomain::Wmi)?,
        })
    }
}

struct WmiPermit<'a> {
    lane: &'a WmiLane,
    permit: TransportPermit,
}

impl WmiPermit<'_> {
    fn stall(self) {
        self.lane.tracker.mark_unavailable(TransportDomain::Wmi);
        let _ = self.lane.stalled.set(self.permit);
    }

    fn complete_ok(self, now_ms: u64) {
        // Battery adapters can translate a native error into a capability result.
        if ACER_WMI_STALLED.get().is_some() {
            self.stall();
        } else {
            self.permit.complete_ok(now_ms);
        }
    }

    fn complete_err(self, now_ms: u64) {
        if ACER_WMI_STALLED.get().is_some() {
            self.stall();
        } else {
            self.permit.complete_err(now_ms);
        }
    }

    fn failed(self, error: WmiError, now_ms: u64) -> HardwareBackendError {
        if matches!(error, WmiError::Stalled { .. }) {
            self.stall();
            HardwareBackendError::TemporarilyUnavailable(error.to_string())
        } else {
            self.complete_err(now_ms);
            HardwareBackendError::Failed(error.to_string())
        }
    }
}

fn make_gaming_wmi_invoker(
    shared_wmi: Arc<Mutex<SharedWmiSlot>>,
    wmi_lane: Arc<WmiLane>,
    clock: Arc<dyn Clock>,
    gaming_object_path: String,
) -> GamingWmiInvoker {
    Arc::new(move |method: &str, gm_input: u64| -> Option<u64> {
        let permit = wmi_lane.acquire(clock.as_ref()).ok()?;
        let Some(mut guard) = preysense_platform::try_lock_unpoisoned(&shared_wmi) else {
            permit.complete_err(clock.monotonic_nanos() / 1_000_000);
            return None;
        };
        let Ok(session) = guard.ensure_initialized() else {
            permit.complete_err(clock.monotonic_nanos() / 1_000_000);
            return None;
        };
        let out = match session.exec_method(
            &gaming_object_path,
            method,
            &[("gmInput", WmiValue::U64(gm_input))],
        ) {
            Ok(out) => out,
            Err(e) => {
                permit.failed(e, clock.monotonic_nanos() / 1_000_000);
                return None;
            }
        };
        let Some(val) = out.get_u64("gmOutput") else {
            permit.complete_err(clock.monotonic_nanos() / 1_000_000);
            return None;
        };
        if (val & 0xFF) != 0 {
            permit.complete_err(clock.monotonic_nanos() / 1_000_000);
            return None;
        }
        permit.complete_ok(clock.monotonic_nanos() / 1_000_000);
        Some(val)
    })
}

/// Authoritative Phase 1b hardware backend integrating every real subsystem crate.
pub struct ProductionHardwareBackend {
    config: HardwareRuntimeConfig,
    subsystems: RuntimeSubsystems,
    cpu_telemetry: CpuTelemetryReader,
    cpu_usage_monitor: CpuUsageMonitor,
    eram_region: AcerEramRegion,
    erm4_table: AcerErm4Table,
    adapter_power_limit: AdapterPowerLimitService,
    demand_tracker: TelemetryDemandTracker,
    transport_health: TransportHealthTracker,
    wmi_lane: Arc<WmiLane>,
    fan_profile: Option<FanHardwareProfile>,
    baselines: SessionBaselines,
    shared_driver: Arc<Mutex<Option<Arc<DriverBackend>>>>,
    shared_wmi: Arc<Mutex<SharedWmiSlot>>,
    injected_fan_adapter: bool,
    injected_direct_ec_wmi_adapter: bool,
}

impl fmt::Debug for ProductionHardwareBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProductionHardwareBackend")
            .field("config", &self.config)
            .field("subsystems", &self.subsystems)
            .field("demand_tracker", &self.demand_tracker)
            .field(
                "fan_profile",
                &self.fan_profile.as_ref().map(|p| p.profile_id),
            )
            .field("baselines", &self.baselines)
            .finish_non_exhaustive()
    }
}

impl ProductionHardwareBackend {
    /// Creates a strictly lazy backend. Performs zero hardware/WMI/driver/GPU/HID/lighting probes.
    pub fn new(mut config: HardwareRuntimeConfig, mut subsystems: RuntimeSubsystems) -> Self {
        if subsystems.production_driver_start
            && subsystems.driver_factory.is_some()
            && subsystems.driver.is_none()
        {
            config.allow_driver_service_start = true;
        }
        let masks = config.resolved_tcc_masks();
        let cpu_telemetry = CpuTelemetryReader::new(
            Arc::clone(&config.clock),
            masks,
            config.has_known_tcc_offset_width,
        );
        let fan_identity = config.fan_identity();
        let adapter_power_limit =
            AdapterPowerLimitService::for_identity(&config.product_name, Some(&fan_identity));
        let fan_profile = FanHardwareProfileRegistry::try_resolve(Some(&fan_identity));

        let injected_fan_adapter = subsystems.fan_adapter.is_some();
        let injected_direct_ec_wmi_adapter = subsystems.direct_ec_wmi_adapter.is_some();
        let shared_driver = Arc::new(Mutex::new(subsystems.driver.clone()));

        let shared_wmi = if let Some(session) = subsystems.wmi_session.take() {
            let namespace = Cow::Owned(session.namespace().to_string());
            let slot = Arc::new(Mutex::new(SharedWmiSlot {
                session: Some(session),
                factory: subsystems.wmi_session_factory.take(),
            }));
            subsystems.wmi_session = Some(Box::new(SharedWmiHandle {
                namespace,
                slot: Arc::clone(&slot),
            }));
            slot
        } else if let Some(factory) = subsystems.wmi_session_factory.take() {
            let slot = Arc::new(Mutex::new(SharedWmiSlot {
                session: None,
                factory: Some(factory),
            }));
            let slot_for_factory = Arc::clone(&slot);
            subsystems.wmi_session_factory = Some(Box::new(move || {
                let mut guard = preysense_platform::try_lock_unpoisoned(&slot_for_factory)
                    .ok_or_else(|| "Shared WMI session lock is busy.".to_string())?;
                guard.ensure_initialized()?;
                Ok(Box::new(SharedWmiHandle {
                    namespace: Cow::Borrowed(wmi_defs::NAMESPACE),
                    slot: Arc::clone(&slot_for_factory),
                }) as Box<dyn SendWmiSession>)
            }));
            slot
        } else {
            Arc::new(Mutex::new(SharedWmiSlot {
                session: None,
                factory: None,
            }))
        };

        let transport_health = TransportHealthTracker::default();
        let mut backend = Self {
            config,
            subsystems,
            cpu_telemetry,
            cpu_usage_monitor: CpuUsageMonitor::new(Vec::new()),
            eram_region: AcerEramRegion::new(),
            erm4_table: AcerErm4Table::new(),
            adapter_power_limit,
            demand_tracker: TelemetryDemandTracker::new(),
            wmi_lane: Arc::new(WmiLane {
                tracker: transport_health.clone(),
                stalled: OnceLock::new(),
            }),
            transport_health,
            fan_profile,
            baselines: SessionBaselines::default(),
            shared_driver,
            shared_wmi,
            injected_fan_adapter,
            injected_direct_ec_wmi_adapter,
        };
        backend.attach_production_fan_adapters_if_uninjected();
        backend
    }

    fn sync_shared_driver(&self) {
        if let Some(mut guard) = preysense_platform::try_lock_unpoisoned(&self.shared_driver) {
            *guard = self.subsystems.driver.clone();
        }
    }

    fn attach_production_fan_adapters_if_uninjected(&mut self) {
        let identity = self.config.fan_identity();
        let invoker = make_gaming_wmi_invoker(
            Arc::clone(&self.shared_wmi),
            Arc::clone(&self.wmi_lane),
            Arc::clone(&self.config.clock),
            self.config.wmi_gaming_object_path.clone(),
        );
        if !self.injected_fan_adapter {
            self.subsystems.fan_adapter = self.fan_profile.as_ref().and_then(|profile| {
                let driver_slot = Arc::clone(&self.shared_driver);
                build_production_fan_adapter(
                    profile,
                    identity.clone(),
                    ProductionFanAdapterDeps {
                        get_driver: Arc::new(move || {
                            preysense_platform::try_lock_unpoisoned(&driver_slot)
                                .and_then(|g| g.clone())
                        }),
                        try_get_power_mode: power_mode_reader_from_wmi(Arc::clone(&invoker)),
                        read_both_fans_auto: both_fans_auto_reader_from_wmi(Arc::clone(&invoker)),
                        power_source_reader: Arc::clone(&self.subsystems.power_source_reader),
                    },
                )
            });
        }
        if !self.injected_direct_ec_wmi_adapter {
            self.subsystems.direct_ec_wmi_adapter = self.fan_profile.as_ref().and_then(|profile| {
                build_production_direct_ec_wmi_adapter(profile, identity, Arc::clone(&invoker))
            });
        }
    }

    /// Returns a strictly lazy [`DriverPhysicalMemoryAccess`] sharing this backend's
    /// [`DriverBackend`] so EC lighting can access physical memory without opening a second handle.
    pub fn lighting_physical_memory(&self) -> Arc<DriverPhysicalMemoryAccess> {
        Arc::new(DriverPhysicalMemoryAccess::from_shared_slot(Arc::clone(
            &self.shared_driver,
        )))
    }

    pub fn transport_health(&self) -> &TransportHealthTracker {
        &self.transport_health
    }

    fn monotonic_ms(&self) -> u64 {
        self.config.clock.monotonic_nanos() / 1_000_000
    }

    fn acquire_transport(
        &self,
        domain: TransportDomain,
    ) -> Result<TransportPermit, HardwareBackendError> {
        acquire_transport_in(&self.transport_health, self.config.clock.as_ref(), domain)
    }

    pub fn config(&self) -> &HardwareRuntimeConfig {
        &self.config
    }

    /// Updates firmware identity fields and re-resolves model-gated profiles only when no
    /// native EC fan table or Direct EC boost ownership is currently active.
    pub fn refresh_identity(
        &mut self,
        board_product: Option<String>,
        bios_version: Option<String>,
        ec_version: Option<String>,
    ) {
        if self.subsystems.fan_coordinator.is_native_ec_table_applied()
            || self
                .subsystems
                .fan_adapter
                .as_ref()
                .is_some_and(|a| a.has_owned_table())
            || self.baselines.direct_ec_boost_applied
        {
            return;
        }
        self.config.board_product = board_product;
        self.config.bios_version = bios_version;
        self.config.ec_version = ec_version;
        self.baselines.verified_eram_base = None;
        self.eram_region.reset();
        let fan_identity = self.config.fan_identity();
        self.adapter_power_limit =
            AdapterPowerLimitService::for_identity(&self.config.product_name, Some(&fan_identity));
        self.fan_profile = FanHardwareProfileRegistry::try_resolve(Some(&fan_identity));
        self.attach_production_fan_adapters_if_uninjected();
    }

    pub fn subsystems(&self) -> &RuntimeSubsystems {
        &self.subsystems
    }

    pub fn subsystems_mut(&mut self) -> &mut RuntimeSubsystems {
        &mut self.subsystems
    }

    pub fn last_transaction(&self) -> Option<&HardwareTransactionReport> {
        self.baselines.last_transaction.as_ref()
    }

    pub fn last_nvapi_thermal(&self) -> NvapiThermalReading {
        self.baselines.last_nvapi_thermal
    }

    pub fn fan_profile(&self) -> Option<&FanHardwareProfile> {
        self.fan_profile.as_ref()
    }

    pub fn lighting(&self) -> &UnifiedLightingEngine {
        &self.subsystems.lighting
    }

    pub fn lighting_mut(&mut self) -> &mut UnifiedLightingEngine {
        &mut self.subsystems.lighting
    }

    /// Global transport gate keeping `A2 -> A3` HID/ENEK target selection atomic.
    pub fn lighting_transport_gate(&self) -> &'static Mutex<()> {
        transport_gate()
    }

    /// Resolves effective policy via the single authoritative [`ProfileResolver`].
    pub fn resolve_policy(&self, input: &PolicyResolutionInput) -> PolicyResolutionOutput {
        ProfileResolver::resolve_with_diagnostics(input)
    }

    /// Collects a read-only EC/ERAM/EUBC diagnostics snapshot lazily (never returns out-of-range
    /// Panther Lake ERAM power bytes as valid wattage).
    pub fn sample_ec_diagnostics(&mut self) -> Option<EcDiagnosticsSnapshot> {
        let driver = self.active_driver()?;
        let permit = self.acquire_transport(TransportDomain::Ec).ok()?;
        let model_hint = self.config.resolved_eram_model();
        let snap = EcDiagnosticsReader::read_snapshot(
            driver.as_ref(),
            self.subsystems.acpi_provider.as_ref(),
            &mut self.eram_region,
            Some(model_hint),
        );
        permit.complete_ok(self.monotonic_ms());
        Some(snap)
    }

    /// Probes and caches firmware-supported power modes lazily via WMI `0x000A`.
    pub fn probe_supported_power_modes(&mut self) -> Vec<PowerMode> {
        self.query_supported_modes()
    }

    /// Verifies Intel DTT/EPO `.config` header integrity lazily (zero I/O on startup).
    pub fn verify_epo_config_header(&self) -> Result<bool, String> {
        let Some(path) = &self.config.epo_config_path else {
            return Err("No EPO config path configured.".to_string());
        };
        if !Path::new(path).is_file() {
            return Ok(false);
        }
        let bytes = fs::read(path)
            .map_err(|e| format!("Failed to read EPO config '{}': {e}", path.display()))?;
        if bytes.len() < DTT_HEADER_SIZE {
            return Ok(false);
        }
        let magic = u16::from_le_bytes([bytes[0], bytes[1]]);
        if magic != DTT_MAGIC {
            return Ok(false);
        }
        let payload_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        let stored_hash = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        let Some(payload) = bytes.get(DTT_HEADER_SIZE..DTT_HEADER_SIZE.saturating_add(payload_len))
        else {
            return Ok(false);
        };
        Ok(fnv1a32_seed0(payload) == stored_hash)
    }

    /// Checks whether the driver is currently initialized without triggering lazy creation.
    pub fn is_driver_initialized(&self) -> bool {
        self.subsystems
            .driver
            .as_ref()
            .is_some_and(|d| d.is_initialized())
    }

    /// Lazily resolves and initializes `DriverBackend` on first demand.
    fn ensure_driver(&mut self) -> Result<Arc<DriverBackend>, HardwareBackendError> {
        if let Some(driver) = self.active_driver() {
            return Ok(driver);
        }
        if self.baselines.shutdown_done
            || self.monotonic_ms() < self.baselines.driver_retry_after_ms
        {
            return Err(HardwareBackendError::TemporarilyUnavailable(
                "Driver startup is deferred.".into(),
            ));
        }
        if self.subsystems.driver.is_none() {
            let factory = self.subsystems.driver_factory.as_mut().ok_or_else(|| {
                HardwareBackendError::TemporarilyUnavailable(
                    "Driver backend is unavailable.".into(),
                )
            })?;
            let driver = factory().map_err(|e| {
                self.baselines.driver_retry_after_ms =
                    self.monotonic_ms().saturating_add(DRIVER_RETRY_DELAY_MS);
                HardwareBackendError::TemporarilyUnavailable(format!("Driver unavailable: {e}"))
            })?;
            // Retain ownership even if opening the device fails after service startup.
            self.subsystems.driver = Some(driver);
        }
        let driver = Arc::clone(self.subsystems.driver.as_ref().expect("driver populated"));
        driver
            .initialize(self.config.allow_driver_service_start)
            .map_err(|e| {
                self.baselines.driver_retry_after_ms =
                    self.monotonic_ms().saturating_add(DRIVER_RETRY_DELAY_MS);
                HardwareBackendError::TemporarilyUnavailable(e)
            })?;
        self.sync_shared_driver();
        Ok(driver)
    }

    /// Returns an already-open driver without attempting to start services.
    fn active_driver(&self) -> Option<Arc<DriverBackend>> {
        self.subsystems
            .driver
            .as_ref()
            .filter(|d| d.is_initialized())
            .cloned()
    }

    fn exec_gaming_wmi(
        &mut self,
        method: &str,
        gm_input: u64,
    ) -> Result<u64, HardwareBackendError> {
        exec_wmi_checked(
            &mut self.subsystems,
            &self.wmi_lane,
            self.config.clock.as_ref(),
            &self.config.wmi_gaming_object_path,
            method,
            "gmInput",
            gm_input,
            "gmOutput",
            "WMI",
        )
    }

    fn exec_apge_wmi(&mut self, method: &str, ui_input: u64) -> Result<u64, HardwareBackendError> {
        let path = self
            .config
            .wmi_apge_object_path
            .as_deref()
            .ok_or_else(|| HardwareBackendError::Unsupported("APGE WMI path absent.".into()))?;
        exec_wmi_checked(
            &mut self.subsystems,
            &self.wmi_lane,
            self.config.clock.as_ref(),
            path,
            method,
            "uiInput",
            ui_input,
            "uiOutput",
            "APGE",
        )
    }

    fn try_query_supported_modes_slice(&mut self) -> Result<&[PowerMode], HardwareBackendError> {
        if self.baselines.cached_supported_modes.is_none() {
            let parsed = match self
                .exec_gaming_wmi(wmi_defs::METHOD_GET_MISC_SETTING, WMI_MISC_SUPPORTED_MODES)
            {
                Ok(out) => {
                    let mask = ((out >> 8) & 0xFF) as u8;
                    let modes = parse_supported_profiles_mask(mask);
                    if !modes.is_empty() {
                        modes
                    } else {
                        match self
                            .exec_gaming_wmi(wmi_defs::METHOD_GET_MISC_SETTING, WMI_MISC_POWER_MODE)
                        {
                            Ok(_) => PowerMode::ALL.to_vec(),
                            Err(e @ HardwareBackendError::TemporarilyUnavailable(_)) => {
                                return Err(e);
                            }
                            Err(_) => Vec::new(),
                        }
                    }
                }
                Err(e @ HardwareBackendError::TemporarilyUnavailable(_)) => return Err(e),
                Err(_) => {
                    match self
                        .exec_gaming_wmi(wmi_defs::METHOD_GET_MISC_SETTING, WMI_MISC_POWER_MODE)
                    {
                        Ok(_) => PowerMode::ALL.to_vec(),
                        Err(e @ HardwareBackendError::TemporarilyUnavailable(_)) => return Err(e),
                        Err(_) => Vec::new(),
                    }
                }
            };
            if !parsed.is_empty() {
                self.baselines.cached_supported_modes = Some(parsed);
            }
        }
        Ok(self
            .baselines
            .cached_supported_modes
            .as_deref()
            .unwrap_or(&[]))
    }

    fn query_supported_modes(&mut self) -> Vec<PowerMode> {
        self.try_query_supported_modes_slice()
            .map(<[PowerMode]>::to_vec)
            .unwrap_or_default()
    }

    /// Reads the raw `0x06` Boot Animation & Startup Sound state byte (`0x00..=0x03`).
    ///
    /// Verified against `PredatorSense 5.2.109` (`AcerAgentService.exe` `1.2.2111.3`
    /// table `0x14007f540 = [3, 0, 1, 2]` indexed by `animation_on * 2 + sound_muted`):
    /// - `0x00`: Animation OFF + Sound Muted
    /// - `0x01`: Animation ON  + Sound ON
    /// - `0x02`: Animation ON  + Sound Muted (SMBIOS Type 172 >= 2.96)
    /// - `0x03`: Animation OFF + Sound ON    (SMBIOS Type 172 >= 2.96)
    fn read_boot_animation_raw_state(&mut self) -> Result<u8, HardwareBackendError> {
        let out = self.exec_gaming_wmi(
            wmi_defs::METHOD_GET_MISC_SETTING,
            WMI_MISC_BOOT_ANIMATION_AND_SOUND,
        )?;
        match ((out >> 8) & 0xFF) as u8 {
            raw @ 0..=3 => {
                if raw >= 2 {
                    self.baselines.independent_boot_sound = Some(true);
                }
                Ok(raw)
            }
            other => Err(HardwareBackendError::Unsupported(format!(
                "Boot Animation & Startup Sound readback returned unsupported byte 0x{other:02X}."
            ))),
        }
    }

    // Bytes 0 and 1 occur in both protocols. Remember four-state evidence across
    // transitions, and check Type 172 on a cold start before choosing a payload.
    fn has_independent_boot_sound(&mut self) -> Result<bool, HardwareBackendError> {
        if let Some(supported) = self.baselines.independent_boot_sound {
            return Ok(supported);
        }
        let permit = self.wmi_lane.acquire(self.config.clock.as_ref())?;
        let session = match ensure_wmi_in(&mut self.subsystems) {
            Ok(session) => session,
            Err(e) => {
                permit.complete_err(self.monotonic_ms());
                return Err(e);
            }
        };
        let rows = match session.exec_query(WMI_SMBIOS_QUERY) {
            Ok(rows) => rows,
            Err(e) => return Err(permit.failed(e, self.monotonic_ms())),
        };
        permit.complete_ok(self.monotonic_ms());
        let version = rows
            .iter()
            .find_map(|row| {
                let bytes = row
                    .properties
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case("SMBiosData"))?
                    .1
                    .as_bytes()?;
                AcerEcLightingCapabilities::from_smbios(bytes)
            })
            .ok_or_else(|| {
                HardwareBackendError::TemporarilyUnavailable(
                    "Cannot determine boot sound support from SMBIOS Type 172.".into(),
                )
            })?;
        let supported = (version.major, version.minor) >= (2, 0x60);
        self.baselines.independent_boot_sound = Some(supported);
        Ok(supported)
    }

    /// Reads the authoritative firmware Boot Animation enabled flag (`0x06`).
    pub fn read_boot_animation_and_sound(&mut self) -> Result<bool, HardwareBackendError> {
        let raw = self.read_boot_animation_raw_state()?;
        Ok(matches!(raw, 1 | 2))
    }

    /// Sets the firmware Boot Animation & Startup Sound flag (`0x06`), skipping
    /// redundant writes, preserving independent mute on SMBIOS Type 172 `>= 2.96`,
    /// and confirming via authoritative getter readback.
    pub fn set_boot_animation_and_sound(
        &mut self,
        enabled: bool,
    ) -> Result<bool, HardwareBackendError> {
        let current_raw = self.read_boot_animation_raw_state()?;
        let current_enabled = matches!(current_raw, 1 | 2);
        if current_enabled == enabled {
            return Ok(current_enabled);
        }
        let target_byte = if self.has_independent_boot_sound()? {
            let muted = matches!(current_raw, 0 | 2);
            const TABLE: [u8; 4] = [3, 0, 1, 2];
            TABLE[usize::from(enabled) * 2 + usize::from(muted)]
        } else {
            u8::from(enabled)
        };
        let payload = WMI_MISC_BOOT_ANIMATION_AND_SOUND | (u64::from(target_byte) << 8);
        self.exec_gaming_wmi(wmi_defs::METHOD_SET_MISC_SETTING, payload)?;
        let after = self.read_boot_animation_raw_state()?;
        if after != target_byte {
            return Err(HardwareBackendError::Failed(format!(
                "Boot Animation & Startup Sound readback mismatch: expected {target_byte}, got {after}."
            )));
        }
        Ok(enabled)
    }

    /// Reads the USB Power-Off Charging cutoff percentage (`0`, `10`, `20`, or `30`)
    /// from `APGeAction.GetFunction(0x04)` (`AcerCCAgent.exe` `0x140364a10`).
    pub fn read_usb_power_off_charging_cutoff(&mut self) -> Result<u8, HardwareBackendError> {
        let out = self.exec_apge_wmi("GetFunction", WMI_APGE_USB_CHARGING_QUERY)?;
        let state = (out >> 8) & 0xFF;
        let limit = ((out >> 16) & 0xFF) as u8;
        match state {
            WMI_APGE_USB_STATE_OFF => Ok(0),
            WMI_APGE_USB_STATE_ON if matches!(limit, 10 | 20 | 30) => Ok(limit),
            other => Err(HardwareBackendError::Unsupported(format!(
                "USB Power-Off Charging returned unsupported state=0x{other:02X}, limit={limit}."
            ))),
        }
    }

    /// Sets USB Power-Off Charging cutoff (`0` = OFF, or `10`/`20`/`30` %) via
    /// `APGeAction.SetFunction` (`0x0A1F04` / `0x0A0F04` / `0x140F04` / `0x1E0F04`),
    /// skipping redundant writes and confirming via readback.
    pub fn set_usb_power_off_charging_cutoff(
        &mut self,
        percent: u8,
    ) -> Result<u8, HardwareBackendError> {
        let normalized = match percent {
            0 => 0u8,
            10 => 10u8,
            20 => 20u8,
            30 => 30u8,
            other => {
                return Err(HardwareBackendError::Rejected(format!(
                    "USB Power-Off Charging cutoff must be 0, 10, 20, or 30 (got {other})."
                )));
            }
        };
        let current = self.read_usb_power_off_charging_cutoff()?;
        if current == normalized {
            return Ok(current);
        }
        let payload: u64 = match normalized {
            0 => 0x0A_1F_04,
            10 => 0x0A_0F_04,
            20 => 0x14_0F_04,
            30 => 0x1E_0F_04,
            _ => unreachable!(),
        };
        self.exec_apge_wmi("SetFunction", payload)?;
        let after = self.read_usb_power_off_charging_cutoff()?;
        if after != normalized {
            return Err(HardwareBackendError::Failed(format!(
                "USB Power-Off Charging readback mismatch: expected {normalized}%, got {after}%."
            )));
        }
        Ok(after)
    }

    /// Applies the Acer 80% / 100% Battery Charge Limit through `BatteryService`
    /// (`root\WMI:BatteryControl.SetBatteryHealthControl(1, 1, enabled ? 1 : 0, [0; 5])`),
    /// serialized with calibration and gated behind `#188`'s WMI lane.
    pub fn set_battery_charge_limit(
        &mut self,
        enabled: bool,
    ) -> Result<bool, HardwareBackendError> {
        let permit = self.wmi_lane.acquire(self.config.clock.as_ref())?;
        let Some(svc) = self.subsystems.battery_service.as_ref() else {
            permit.complete_ok(self.monotonic_ms());
            return Err(HardwareBackendError::Unsupported(
                "BatteryControl WMI service unavailable.".to_owned(),
            ));
        };
        let mode = if enabled {
            BatteryChargeLimitMode::Optimized
        } else {
            BatteryChargeLimitMode::Full
        };
        let ok = svc.set_battery_limit(mode);
        let now_ms = self.monotonic_ms();
        if ok {
            permit.complete_ok(now_ms);
            Ok(enabled)
        } else {
            permit.complete_err(now_ms);
            Err(HardwareBackendError::Failed(
                "BatteryControl rejected charge-limit update.".to_owned(),
            ))
        }
    }

    fn resolve_mchbar_base(&mut self, driver: &DriverBackend) -> Option<u64> {
        if let Some(cached) = self.baselines.cached_mchbar {
            return Some(cached);
        }
        // Explicitly cross-validate host bridge via `preysense_driver::mchbar` as well.
        let decoded = if let (Some(id), Some(low), Some(high)) = (
            driver.try_read_host_bridge_config(0x00),
            driver.try_read_host_bridge_config(0x48),
            driver.try_read_host_bridge_config(0x4C),
        ) {
            mchbar::try_decode_base(id, low, high)
        } else {
            driver.try_read_mchbar()
        };
        if let Some(base) = decoded {
            self.baselines.cached_mchbar = Some(base);
        }
        decoded
    }

    fn resolve_eram_base(&mut self, driver: &DriverBackend) -> Option<u64> {
        let model = self.config.resolved_eram_model();
        let resolved = self
            .eram_region
            .try_resolve_verified(driver, self.subsystems.acpi_provider.as_ref(), Some(model))
            .map(|r| r.base_address);
        self.baselines.verified_eram_base = resolved;
        resolved
    }

    fn cached_or_resolve_eram_base(&mut self, driver: &DriverBackend) -> Option<u64> {
        if let Some(base) = self.baselines.verified_eram_base {
            return Some(base);
        }
        self.resolve_eram_base(driver)
    }

    fn ensure_gpu_power_cap(&mut self) -> Result<&GpuPowerCap, HardwareBackendError> {
        if self.subsystems.gpu_power_cap.is_none() {
            let Some(factory) = self.subsystems.gpu_power_cap_factory.take() else {
                return Err(HardwareBackendError::Unsupported(
                    "GPU power-cap backend is not configured.".to_string(),
                ));
            };
            let cap = factory().map_err(HardwareBackendError::TemporarilyUnavailable)?;
            self.subsystems.gpu_power_cap = Some(cap);
        }
        self.subsystems
            .gpu_power_cap
            .as_ref()
            .ok_or_else(|| HardwareBackendError::Unsupported("GPU power cap unavailable.".into()))
    }

    fn current_power_mode_byte(&mut self) -> Option<u8> {
        self.read_power_mode().ok().map(PowerMode::to_wmi_byte)
    }

    fn restore_auto_fan_behavior(&mut self) -> bool {
        let ok = self
            .exec_gaming_wmi(wmi_defs::METHOD_SET_FAN_BEHAVIOR, WMI_FAN_BEHAVIOR_AUTO)
            .is_ok();
        if ok {
            self.baselines.last_fan_mode = Some(FanControlMode::Auto);
            self.baselines.direct_ec_boost_applied = false;
            if let Some(wmi) = self.subsystems.direct_ec_wmi_adapter.as_mut() {
                wmi.invalidate_fan_targets();
            }
        }
        ok
    }

    fn release_gpu_resources_for_sleep(&mut self) {
        if let Some(nvml) = &self.subsystems.nvml {
            nvml.force_shutdown();
        }
        if let Some(nvapi) = &self.subsystems.nvapi_thermal {
            nvapi.reset();
        }
        self.baselines.last_nvapi_thermal = NvapiThermalReading::default();
        self.subsystems.power_gate.invalidate_cache();
        if let Some(mgr) = self.subsystems.display_manager.as_mut() {
            mgr.invalidate_primary_display_gpu_name_cache();
        }
    }

    // -----------------------------------------------------------------------
    // Extended Phase 1b transactional command handlers
    // -----------------------------------------------------------------------

    /// Updates demand tracking and suspends idle lazy resources when demand becomes `NONE`.
    pub fn update_telemetry_demand(&mut self, demand: TelemetryDemand) {
        self.demand_tracker.set_consumer(
            TelemetryDemand::MAIN_WINDOW,
            demand.contains(TelemetryDemand::MAIN_WINDOW),
        );
        self.demand_tracker.set_consumer(
            TelemetryDemand::OVERLAY,
            demand.contains(TelemetryDemand::OVERLAY),
        );
        self.demand_tracker.set_consumer(
            TelemetryDemand::FAN_CONTROLLER,
            demand.contains(TelemetryDemand::FAN_CONTROLLER),
        );
        self.demand_tracker.set_consumer(
            TelemetryDemand::FAN_WINDOW,
            demand.contains(TelemetryDemand::FAN_WINDOW),
        );
        self.demand_tracker.set_consumer(
            TelemetryDemand::METRICS_WINDOW,
            demand.contains(TelemetryDemand::METRICS_WINDOW),
        );
        self.demand_tracker.set_consumer(
            TelemetryDemand::BATTERY_WINDOW,
            demand.contains(TelemetryDemand::BATTERY_WINDOW),
        );
        self.subsystems.scheduler.set_telemetry_demand(demand);

        if !demand.needs_gpu() {
            if let Some(nvml) = &self.subsystems.nvml {
                nvml.force_shutdown();
            }
            if let Some(nvapi) = &self.subsystems.nvapi_thermal {
                nvapi.reset();
            }
            self.baselines.last_nvapi_thermal = NvapiThermalReading::default();
        }
        if demand.is_empty()
            && self.subsystems.lighting.lifecycle_state() == SubsystemLifecycleState::Active
        {
            self.subsystems.lighting.suspend();
        }
    }

    /// Sets independent CPU PL1/PL2 (5–250 W; `PL1 > PL2` explicitly allowed) and Tau via
    /// `preysense-driver::msr::CpuPowerLimitController` with verified readback and rollback.
    pub fn set_cpu_power_limits(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        pl1_watts: Option<u32>,
        pl2_watts: Option<u32>,
        tau_seconds: Option<u32>,
    ) -> CommandResult<serde_json::Value> {
        if let Err(msg) = crate::cpu::validate_cpu_power_limits(pl1_watts, pl2_watts, tau_seconds) {
            return CommandResult::rejected(request_id, generation, msg);
        }
        if pl1_watts.is_none() && pl2_watts.is_none() && tau_seconds.is_none() {
            return CommandResult::no_op(request_id, generation, None);
        }

        let driver_permit = match self.acquire_transport(TransportDomain::Driver) {
            Ok(p) => p,
            Err(e) => return backend_err_to_result(request_id, generation, e),
        };
        let driver = match self.ensure_driver() {
            Ok(d) => d,
            Err(e) => {
                driver_permit.complete_err(self.monotonic_ms());
                return backend_err_to_result(request_id, generation, e);
            }
        };
        let current = CpuPowerLimitController::read_msr_power_limits(driver.as_ref());
        if !current.success {
            driver_permit.complete_err(self.monotonic_ms());
            return CommandResult::temp_unavailable(
                request_id,
                generation,
                "Could not read MSR_PKG_POWER_LIMIT (0x610).",
            );
        }
        if current.msr_locked {
            driver_permit.complete_ok(self.monotonic_ms());
            return CommandResult::rejected(
                request_id,
                generation,
                "CPU power limits are locked in BIOS.",
            );
        }

        let target_pl1 = pl1_watts.map(|w| w as i32).unwrap_or(current.pl1_watts);
        let target_pl2 = pl2_watts.map(|w| w as i32).unwrap_or(current.pl2_watts);
        let Some(units) = driver.read_msr(preysense_driver::msr::MSR_RAPL_POWER_UNIT) else {
            driver_permit.complete_err(self.monotonic_ms());
            return CommandResult::temp_unavailable(
                request_id,
                generation,
                "Could not read MSR_RAPL_POWER_UNIT (0x606).",
            );
        };
        let current_tau_s = CpuPowerLimitController::decode_tau(current.pl1_tau_raw, units);
        let target_tau_s = tau_seconds.map(|t| t as f64).unwrap_or(current_tau_s);
        let target_tau_raw = CpuPowerLimitController::encode_tau(target_tau_s, units);
        let pl2_enable = pl2_watts.is_some() || current.pl2_enabled;

        let mchbar_base = self.resolve_mchbar_base(driver.as_ref()).unwrap_or(0);
        let mmio_before = (mchbar_base != 0)
            .then(|| CpuPowerLimitController::read_mmio_power_limits(driver.as_ref(), mchbar_base));
        let already_applied = current.pl1_enabled
            && current.pl1_watts == target_pl1
            && current.pl2_watts == target_pl2
            && current.pl1_tau_raw == target_tau_raw
            && current.pl2_enabled == pl2_enable
            && mmio_before.as_ref().is_none_or(|mmio| {
                mmio.success
                    && mmio.pl1_enabled
                    && mmio.pl1_watts == target_pl1
                    && mmio.pl2_watts == target_pl2
                    && mmio.pl1_tau_raw == target_tau_raw
                    && mmio.pl2_enabled == pl2_enable
            });
        if already_applied {
            driver_permit.complete_ok(self.monotonic_ms());
            return CommandResult::no_op(
                request_id,
                generation,
                Some(serde_json::json!({
                    "pl1_watts": current.pl1_watts,
                    "pl2_watts": current.pl2_watts,
                    "tau_raw": current.pl1_tau_raw,
                })),
            );
        }

        // Capture session baseline strictly before first mutation; clear it if no unrecovered write occurred.
        let captured_msr_here = if self.baselines.cpu_msr_610.is_none() {
            self.baselines.cpu_msr_610 = Some(current.raw_msr_value);
            true
        } else {
            false
        };
        let captured_mmio_here = if mchbar_base != 0
            && self.baselines.cpu_mmio_regs.is_none()
            && let Some(mmio) = mmio_before.as_ref()
            && mmio.success
        {
            self.baselines.cpu_mmio_regs = Some((mchbar_base, mmio.raw_reg1, mmio.raw_reg2));
            true
        } else {
            false
        };

        let tx_res = CpuPowerLimitController::execute_combined_transaction(
            driver.as_ref(),
            mchbar_base,
            target_pl1,
            target_pl2,
            pl2_enable,
            target_tau_s,
            self.config.cpu_static_pl1_floor_watts,
            self.config.cpu_static_pl2_floor_watts,
            false,
        );

        let keep_baseline =
            tx_res.success || (tx_res.rollback_attempted && !tx_res.rollback_succeeded);
        if !keep_baseline {
            if captured_msr_here {
                self.baselines.cpu_msr_610 = None;
            }
            if captured_mmio_here {
                self.baselines.cpu_mmio_regs = None;
            }
        }

        if tx_res.success {
            let after = CpuPowerLimitController::read_msr_power_limits(driver.as_ref());
            driver_permit.complete_ok(self.monotonic_ms());
            self.record_single_tx(
                request_id,
                generation,
                "cpu_power_limits",
                "cpu",
                "Write MSR 0x610 + optional MCHBAR MMIO power limits",
                StepRecoveryKind::RestoreCapturedValue,
                true,
                None,
            );
            CommandResult::applied(
                request_id,
                generation,
                Some(serde_json::json!({
                    "pl1_watts": after.pl1_watts,
                    "pl2_watts": after.pl2_watts,
                    "tau_raw": after.pl1_tau_raw,
                    "msr_updated": tx_res.msr_updated,
                    "mmio_updated": tx_res.mmio_updated,
                })),
            )
        } else if tx_res.rollback_attempted && !tx_res.rollback_succeeded {
            driver_permit.complete_err(self.monotonic_ms());
            self.record_single_tx(
                request_id,
                generation,
                "cpu_power_limits",
                "cpu",
                "Write MSR 0x610 + optional MCHBAR MMIO power limits",
                StepRecoveryKind::RestoreCapturedValue,
                false,
                Some(tx_res.status.clone()),
            );
            CommandResult::partial_failure(request_id, generation, None, tx_res.status)
        } else {
            driver_permit.complete_err(self.monotonic_ms());
            self.record_single_tx(
                request_id,
                generation,
                "cpu_power_limits",
                "cpu",
                "Write MSR 0x610 + optional MCHBAR MMIO power limits",
                StepRecoveryKind::RestoreCapturedValue,
                false,
                Some(tx_res.status.clone()),
            );
            CommandResult::failed(request_id, generation, tx_res.status)
        }
    }

    /// Writes CPU PROCHOT thermal activation limit via `MSR_TEMPERATURE_TARGET` (`0x1A2`).
    /// Strictly respects BIOS lock bit 31 and known writable TCC offset masks.
    pub fn set_cpu_thermal_limit(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        enabled: bool,
        target_celsius: Option<u8>,
    ) -> CommandResult<serde_json::Value> {
        let Some(masks) = self.config.resolved_writable_tcc_masks() else {
            return CommandResult::unsupported(
                request_id,
                generation,
                "Writable TCC offset mask is not verified for this CPU family/model.",
            );
        };
        let driver_permit = match self.acquire_transport(TransportDomain::Driver) {
            Ok(p) => p,
            Err(e) => return backend_err_to_result(request_id, generation, e),
        };
        let driver = match self.ensure_driver() {
            Ok(d) => d,
            Err(e) => {
                driver_permit.complete_err(self.monotonic_ms());
                return backend_err_to_result(request_id, generation, e);
            }
        };
        let Some(info) = driver.read_msr(MSR_PLATFORM_INFO) else {
            driver_permit.complete_err(self.monotonic_ms());
            return CommandResult::temp_unavailable(
                request_id,
                generation,
                "Could not read MSR_PLATFORM_INFO (0xCE) to verify programmable TCC offset.",
            );
        };
        if (info & PLATFORM_INFO_PROGRAMMABLE_TCC_OFFSET_BIT) == 0 {
            driver_permit.complete_ok(self.monotonic_ms());
            return CommandResult::unsupported(
                request_id,
                generation,
                "CPU does not advertise programmable TCC offset (MSR 0xCE bit 30 is clear).",
            );
        }
        let Some(raw) = driver.read_msr(MSR_TEMPERATURE_TARGET) else {
            driver_permit.complete_err(self.monotonic_ms());
            return CommandResult::temp_unavailable(
                request_id,
                generation,
                "Could not read MSR_TEMPERATURE_TARGET (0x1A2).",
            );
        };
        if (raw & TEMPERATURE_TARGET_LOCK_BIT) != 0 {
            driver_permit.complete_ok(self.monotonic_ms());
            return CommandResult::rejected(
                request_id,
                generation,
                "MSR_TEMPERATURE_TARGET (0x1A2) is locked by BIOS.",
            );
        }
        let Some(snapshot) = CpuProchotReadback::try_decode(raw, masks) else {
            driver_permit.complete_err(self.monotonic_ms());
            return CommandResult::temp_unavailable(
                request_id,
                generation,
                "Could not decode current TjMax/TCC offset safely.",
            );
        };

        let target_offset = if !enabled {
            match self.baselines.cpu_prochot_msr_1a2 {
                Some(orig) => CpuProchotReadback::try_decode(orig, masks)
                    .map(|s| s.offset_celsius)
                    .unwrap_or(0),
                None => 0,
            }
        } else {
            let Some(target_c) = target_celsius else {
                driver_permit.complete_ok(self.monotonic_ms());
                return CommandResult::rejected(
                    request_id,
                    generation,
                    "target_celsius is required when enabling CPU thermal limit.",
                );
            };
            let target_i = i32::from(target_c);
            if !(CpuProchotReadback::MIN_THERMAL_C..=snapshot.tj_max_celsius).contains(&target_i) {
                driver_permit.complete_ok(self.monotonic_ms());
                return CommandResult::rejected(
                    request_id,
                    generation,
                    format!(
                        "Target thermal limit {target_c}°C outside {}–{}°C.",
                        CpuProchotReadback::MIN_THERMAL_C,
                        snapshot.tj_max_celsius
                    ),
                );
            }
            let offset = snapshot.tj_max_celsius - target_i;
            if offset < 0 || (offset as u32) > masks.tcc_offset {
                driver_permit.complete_ok(self.monotonic_ms());
                return CommandResult::rejected(
                    request_id,
                    generation,
                    format!(
                        "TCC offset {offset}°C exceeds writable mask 0x{:X}.",
                        masks.tcc_offset
                    ),
                );
            }
            offset
        };

        if snapshot.offset_celsius == target_offset {
            driver_permit.complete_ok(self.monotonic_ms());
            return CommandResult::no_op(
                request_id,
                generation,
                Some(serde_json::json!({
                    "activation_celsius": snapshot.activation_temperature_celsius(),
                    "offset_celsius": snapshot.offset_celsius,
                })),
            );
        }

        let captured_here = if self.baselines.cpu_prochot_msr_1a2.is_none() {
            self.baselines.cpu_prochot_msr_1a2 = Some(raw);
            true
        } else {
            false
        };
        let field_mask = (masks.tcc_offset as u64) << 24;
        let desired_raw = (raw & !field_mask) | ((target_offset as u64) << 24);
        let plan = HardwareTransactionPlan {
            request_id,
            generation,
            steps: vec![transaction_step(
                "prochot_offset",
                "cpu_thermal",
                "Write MSR_TEMPERATURE_TARGET TCC offset",
                StepRecoveryKind::RestoreCapturedValue,
            )],
        };

        let mut handler = ProchotStepHandler {
            driver: driver.as_ref(),
            masks,
            orig_raw: raw,
            desired_raw,
            target_offset,
            captured: raw,
        };
        let mut handlers: Vec<Box<dyn TransactionStepHandler + '_>> = vec![Box::new(&mut handler)];
        let (outcome, report) = execute_transaction(&plan, &mut handlers);
        if matches!(
            outcome,
            CommandOutcome::Applied | CommandOutcome::NoOp | CommandOutcome::Rejected
        ) {
            driver_permit.complete_ok(self.monotonic_ms());
        } else {
            driver_permit.complete_err(self.monotonic_ms());
        }
        self.baselines.last_transaction = Some(report);

        match outcome {
            CommandOutcome::Applied => {
                if !enabled {
                    self.baselines.cpu_prochot_msr_1a2 = None;
                }
                self.cpu_telemetry.invalidate_temperature_target_cache();
                CommandResult::applied(
                    request_id,
                    generation,
                    Some(serde_json::json!({
                        "activation_celsius": snapshot.tj_max_celsius - target_offset,
                        "offset_celsius": target_offset,
                        "tj_max_celsius": snapshot.tj_max_celsius,
                    })),
                )
            }
            CommandOutcome::NoOp => {
                if captured_here {
                    self.baselines.cpu_prochot_msr_1a2 = None;
                }
                CommandResult::no_op(request_id, generation, None)
            }
            CommandOutcome::PartialFailure => CommandResult::partial_failure(
                request_id,
                generation,
                None,
                "PROCHOT write failed readback and rollback did not verify.",
            ),
            CommandOutcome::Rejected => {
                if captured_here {
                    self.baselines.cpu_prochot_msr_1a2 = None;
                }
                CommandResult::rejected(
                    request_id,
                    generation,
                    "PROCHOT write rejected during validation.",
                )
            }
            _ => {
                if captured_here {
                    self.baselines.cpu_prochot_msr_1a2 = None;
                }
                CommandResult::failed(
                    request_id,
                    generation,
                    "PROCHOT write failed readback; original value restored.",
                )
            }
        }
    }

    /// Writes an ACTP / ProjectHook adapter power-limit preset with inlet and staging verification.
    pub fn set_adapter_power_limit_watts(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        target_watts: Option<u32>,
    ) -> CommandResult<serde_json::Value> {
        let Some(profile) = self.adapter_power_limit.profile() else {
            return CommandResult::unsupported(
                request_id,
                generation,
                format!(
                    "No verified writable ACTP / ProjectHook profile for '{}'.",
                    self.config.product_name
                ),
            );
        };
        let watts = target_watts.unwrap_or(profile.factory_default_watts);
        let driver_permit = match self.acquire_transport(TransportDomain::Driver) {
            Ok(p) => p,
            Err(e) => return backend_err_to_result(request_id, generation, e),
        };
        let driver = match self.ensure_driver() {
            Ok(d) => d,
            Err(e) => {
                driver_permit.complete_err(self.monotonic_ms());
                return backend_err_to_result(request_id, generation, e);
            }
        };
        let model_hint = self.config.resolved_eram_model();
        let inlet = EcDiagnosticsReader::try_read_power_inlet_telemetry(
            driver.as_ref(),
            self.subsystems.acpi_provider.as_ref(),
            &mut self.eram_region,
            Some(model_hint),
        )
        .ok()
        .map(map_driver_inlet_to_core_inlet);

        let before = self.adapter_power_limit.read_preset(&DriverPhysMemBridge {
            driver: driver.as_ref(),
        });
        if before.success && before.watts == Some(watts) && !profile.requires_verified_barrel {
            driver_permit.complete_ok(self.monotonic_ms());
            return CommandResult::no_op(
                request_id,
                generation,
                Some(serde_json::json!({
                    "watts": watts,
                    "raw_code": before.raw_code,
                })),
            );
        }

        let mut bridge = DriverPhysMemBridge {
            driver: driver.as_ref(),
        };
        let apply = self.adapter_power_limit.apply_preset(
            &mut bridge,
            inlet,
            watts,
            self.config.rated_adapter_confirmed,
        );
        if apply.success {
            driver_permit.complete_ok(self.monotonic_ms());
            self.record_single_tx(
                request_id,
                generation,
                "adapter_power_limit",
                "ec",
                "Write ACTP / ProjectHook adapter preset",
                StepRecoveryKind::RestoreCapturedValue,
                true,
                None,
            );
            CommandResult::applied(
                request_id,
                generation,
                Some(serde_json::json!({
                    "watts": apply.readback_watts,
                    "raw_code": apply.readback_code,
                })),
            )
        } else if apply.requires_rated_adapter_confirmation {
            driver_permit.complete_ok(self.monotonic_ms());
            CommandResult::rejected(request_id, generation, apply.status)
        } else if apply
            .status
            .contains("original preset could not be verified")
        {
            driver_permit.complete_err(self.monotonic_ms());
            CommandResult::partial_failure(request_id, generation, None, apply.status)
        } else {
            driver_permit.complete_err(self.monotonic_ms());
            CommandResult::failed(request_id, generation, apply.status)
        }
    }

    /// Evaluates GPU mode capabilities passively without waking a sleeping dGPU.
    pub fn evaluate_gpu_mode_capabilities(
        &self,
        is_switch_in_progress: bool,
    ) -> GpuModeCapabilities {
        let disabled = self
            .subsystems
            .power_gate
            .provider()
            .read_nvidia_display_disabled();
        let discrete = self
            .subsystems
            .power_gate
            .provider()
            .is_discrete_gpu_only_display();
        let single_adapter = self
            .subsystems
            .power_gate
            .provider()
            .has_single_nvidia_display_adapter();
        GpuModeCapabilityEvaluator::evaluate(GpuModeEvalInput {
            is_pending: false,
            is_switch_in_progress,
            is_bios_discrete_active: discrete,
            is_bios_mux_supported: Some(
                self.subsystems.wmi_session.is_some()
                    || self.subsystems.wmi_session_factory.is_some(),
            ),
            is_dds_available: Some(self.subsystems.dds.is_some()),
            dds_status: None,
            was_dds_supported: self.subsystems.dds.as_ref().map(|_| true),
            nvidia_display_disabled: disabled,
            has_dds_blockers: false,
            nvidia_adapter_present: single_adapter,
            dds_initialization_may_recover: false,
        })
    }

    /// Switches GPU display mode tile via scoped DDS session, device disable (iGPU Only),
    /// or non-reversible BIOS MUX staging (dGPU Only), serialized by `HardwareOperationGate`.
    pub fn set_gpu_mode_tile(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        tile: GpuModeTile,
    ) -> CommandResult<serde_json::Value> {
        let hardware_gate = Arc::clone(&self.subsystems.hardware_gate);
        let _gate_lease = match hardware_gate.enter_display_switch(DEFAULT_GPU_SWITCH_LOCK_TIMEOUT)
        {
            Ok(l) => l,
            Err(e) => {
                return CommandResult::temp_unavailable(
                    request_id,
                    generation,
                    format!("GPU switch postponed: {e}"),
                );
            }
        };

        // Release active GPU telemetry handles before altering adapter topology.
        self.release_gpu_resources_for_sleep();

        match tile {
            GpuModeTile::Auto | GpuModeTile::Optimus | GpuModeTile::Dgpu => {
                if tile == GpuModeTile::Auto {
                    let provider = self.subsystems.power_gate.provider();
                    if provider.is_discrete_gpu_only_display() {
                        return match self.write_gpu_mux(GpuMuxMode::Automatic) {
                            Ok(actual) => {
                                self.record_single_tx(
                                    request_id,
                                    generation,
                                    "bios_gpu_mux",
                                    "gpu_mux",
                                    "Stage BIOS Automatic GPU MUX (reboot required)",
                                    StepRecoveryKind::NonReversible,
                                    true,
                                    None,
                                );
                                CommandResult::applied(
                                    request_id,
                                    generation,
                                    Some(serde_json::json!({
                                        "tile": "Auto",
                                        "mux": gpu_mux_mode_name(actual),
                                        "requires_reboot": true,
                                    })),
                                )
                            }
                            Err(e) => backend_err_to_result(request_id, generation, e),
                        };
                    }
                    if provider.read_nvidia_display_disabled() == Some(true) {
                        return match provider.set_nvidia_display_enabled(true) {
                            Ok(()) => {
                                self.subsystems.power_gate.invalidate_cache();
                                if let Some(mgr) = self.subsystems.display_manager.as_mut() {
                                    mgr.invalidate_primary_display_gpu_name_cache();
                                }
                                CommandResult::applied(
                                    request_id,
                                    generation,
                                    Some(serde_json::json!({
                                        "tile": "Auto",
                                        "adapter_reenabled": true,
                                    })),
                                )
                            }
                            Err(e) => CommandResult::failed(request_id, generation, e),
                        };
                    }
                }
                let target_mode = match tile {
                    GpuModeTile::Auto => DdsDisplayMode::Automatic,
                    GpuModeTile::Optimus => DdsDisplayMode::Optimus,
                    GpuModeTile::Dgpu => DdsDisplayMode::NvidiaGpuOnly,
                    _ => unreachable!(),
                };
                let Some(dds) = &self.subsystems.dds else {
                    return CommandResult::unsupported(
                        request_id,
                        generation,
                        "NVIDIA Advanced Optimus (DDS) service is unavailable.",
                    );
                };
                let (_, before_status) = dds.get_status();
                if before_status.is_some_and(|s| s.matches(target_mode)) {
                    return CommandResult::no_op(
                        request_id,
                        generation,
                        Some(serde_json::json!({ "tile": gpu_mode_tile_name(tile) })),
                    );
                }
                let res = dds.switch_mode(
                    target_mode,
                    self.config.dds_confirmation_attempts,
                    self.config.dds_confirmation_delay,
                );
                self.subsystems.power_gate.invalidate_cache();
                if let Some(mgr) = self.subsystems.display_manager.as_mut() {
                    mgr.invalidate_primary_display_gpu_name_cache();
                }
                if res.success {
                    self.record_single_tx(
                        request_id,
                        generation,
                        "dds_switch",
                        "gpu_dds",
                        "Scoped NVIDIA DDS display mode switch",
                        StepRecoveryKind::RestoreCapturedValue,
                        true,
                        None,
                    );
                    CommandResult::applied(
                        request_id,
                        generation,
                        Some(serde_json::json!({
                            "tile": gpu_mode_tile_name(tile),
                            "message": res.message,
                        })),
                    )
                } else if res.blocked {
                    CommandResult::rejected(request_id, generation, res.message)
                } else {
                    CommandResult::failed(request_id, generation, res.message)
                }
            }
            GpuModeTile::IgpuOnly => {
                if self
                    .subsystems
                    .power_gate
                    .provider()
                    .is_discrete_gpu_only_display()
                {
                    return CommandResult::rejected(
                        request_id,
                        generation,
                        "Cannot disable NVIDIA adapter while discrete-only BIOS MUX is active.",
                    );
                }
                let Some(mgr) = &self.subsystems.display_manager else {
                    return CommandResult::rejected(
                        request_id,
                        generation,
                        "Cannot verify active desktop display ownership without DisplayManager.",
                    );
                };
                if !mgr.can_disable_nvidia_display_adapter() {
                    return CommandResult::rejected(
                        request_id,
                        generation,
                        "Cannot disable NVIDIA adapter while it owns an active desktop display.",
                    );
                }
                let provider = self.subsystems.power_gate.provider();
                if provider.read_nvidia_display_disabled() == Some(true) {
                    return CommandResult::no_op(
                        request_id,
                        generation,
                        Some(serde_json::json!({ "tile": "IgpuOnly" })),
                    );
                }
                match provider.set_nvidia_display_enabled(false) {
                    Ok(()) => {
                        self.subsystems.power_gate.invalidate_cache();
                        CommandResult::applied(
                            request_id,
                            generation,
                            Some(serde_json::json!({ "tile": "IgpuOnly" })),
                        )
                    }
                    Err(e) => CommandResult::failed(request_id, generation, e),
                }
            }
            GpuModeTile::DgpuOnly => {
                if matches!(self.read_gpu_mux(), Ok(Some(GpuMuxMode::Discrete))) {
                    return CommandResult::no_op(
                        request_id,
                        generation,
                        Some(serde_json::json!({
                            "tile": "DgpuOnly",
                            "mux": "Discrete",
                        })),
                    );
                }
                // Reboot-scoped BIOS MUX switch is honestly classified as NonReversible.
                match self.write_gpu_mux(GpuMuxMode::Discrete) {
                    Ok(actual) => {
                        self.record_single_tx(
                            request_id,
                            generation,
                            "bios_gpu_mux",
                            "gpu_mux",
                            "Stage BIOS discrete GPU MUX (reboot required)",
                            StepRecoveryKind::NonReversible,
                            true,
                            None,
                        );
                        CommandResult::applied(
                            request_id,
                            generation,
                            Some(serde_json::json!({
                                "tile": "DgpuOnly",
                                "mux": gpu_mux_mode_name(actual),
                                "requires_reboot": true,
                            })),
                        )
                    }
                    Err(e) => backend_err_to_result(request_id, generation, e),
                }
            }
        }
    }

    /// Applies or clears GPU runtime power cap (1 W precision) strictly behind passive D0 gating.
    /// When the dGPU is sleeping in D3, returns `TemporarilyUnavailable` with ZERO NVML/NVAPI/NVPCF calls.
    pub fn set_gpu_power_cap_watts(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        target_watts: Option<u32>,
    ) -> CommandResult<serde_json::Value> {
        let target_watts_i32 = match target_watts {
            Some(watts) => match i32::try_from(watts).ok().filter(|&w| w > 0) {
                Some(w) => Some(w),
                None => {
                    return CommandResult::rejected(
                        request_id,
                        generation,
                        format!("GPU power cap {watts} W must be a positive wattage."),
                    );
                }
            },
            None => None,
        };
        let source = self.power_source();
        if target_watts_i32.is_some()
            && self.config.block_gpu_power_cap_on_battery
            && source == PowerSourceKind::Battery
        {
            return CommandResult::rejected(
                request_id,
                generation,
                "GPU power cap is blocked while running on battery.",
            );
        }
        if target_watts_i32.is_some() && self.config.block_gpu_power_cap_in_eco {
            if self.baselines.last_power_mode.is_none()
                && (self.subsystems.wmi_session.is_some()
                    || self.subsystems.wmi_session_factory.is_some())
                && let Ok(mode) = self.read_power_mode()
            {
                self.baselines.last_power_mode = Some(mode);
            }
            if self.baselines.last_power_mode == Some(PowerMode::Eco) {
                return CommandResult::rejected(
                    request_id,
                    generation,
                    "GPU power cap is blocked in Eco mode.",
                );
            }
        }

        // Passive CM_POWER_DATA D0 check MUST run before touching NVML/NVAPI/NVPCF/RawRM.
        let gpu_permit = match self.acquire_transport(TransportDomain::Gpu) {
            Ok(p) => p,
            Err(e) => return backend_err_to_result(request_id, generation, e),
        };
        let (allowed, power_state) = self.subsystems.power_gate.can_query_nvidia(false);
        if !allowed {
            if self.config.allow_sleep_safe_gpu_cap_in_d3
                && let Some(cap) = self.subsystems.gpu_power_cap.as_ref()
            {
                if let Some(w) = target_watts_i32 {
                    let (applied, _awake, _stale) = cap.try_apply_sleep_safe(w);
                    if let Some(state) = applied {
                        gpu_permit.complete_ok(self.monotonic_ms());
                        self.baselines.owned_gpu_cap = Some(state.clone());
                        return CommandResult::applied(
                            request_id,
                            generation,
                            Some(serde_json::json!({
                                "watts": w,
                                "applied_in_d3": true,
                            })),
                        );
                    }
                } else if let Some(owned) = self.baselines.owned_gpu_cap.clone() {
                    let (cleared, _awake, _stale) = cap.try_release_sleep_safe(&owned);
                    if cleared {
                        gpu_permit.complete_ok(self.monotonic_ms());
                        self.baselines.owned_gpu_cap = None;
                        return CommandResult::applied(
                            request_id,
                            generation,
                            Some(serde_json::json!({ "cleared": true, "applied_in_d3": true })),
                        );
                    }
                }
            }
            gpu_permit.complete_ok(self.monotonic_ms());
            return CommandResult::temp_unavailable(
                request_id,
                generation,
                format!(
                    "NVIDIA dGPU is not confirmed awake in D0 (power_state={power_state:?}); skipping NVPCF access."
                ),
            );
        }

        let owned = self.baselines.owned_gpu_cap.clone();
        let preserve_external = self.config.preserve_external_gpu_cap;
        let cap = match self.ensure_gpu_power_cap() {
            Ok(c) => c,
            Err(e) => {
                gpu_permit.complete_err(self.monotonic_ms());
                return backend_err_to_result(request_id, generation, e);
            }
        };

        let result = match target_watts_i32 {
            Some(watts) => {
                if owned
                    .as_ref()
                    .and_then(|o| o.cap_milliwatts)
                    .is_some_and(|mw| mw == watts.saturating_mul(1_000))
                {
                    CommandResult::no_op(
                        request_id,
                        generation,
                        Some(serde_json::json!({ "watts": watts })),
                    )
                } else {
                    match cap.apply(watts, owned.as_ref(), preserve_external) {
                        Ok(state) => {
                            if !state.managed_cap {
                                CommandResult::rejected(
                                    request_id,
                                    generation,
                                    format!(
                                        "Existing external GPU power cap ({:?} mW) was preserved and not overwritten.",
                                        state.cap_milliwatts
                                    ),
                                )
                            } else {
                                self.baselines.owned_gpu_cap = Some(state.clone());
                                self.record_single_tx(
                                    request_id,
                                    generation,
                                    "gpu_power_cap",
                                    "gpu_nvpcf",
                                    "Apply 1 W precision GPU runtime power cap",
                                    StepRecoveryKind::RestoreCapturedValue,
                                    true,
                                    None,
                                );
                                CommandResult::applied(
                                    request_id,
                                    generation,
                                    Some(serde_json::json!({
                                        "watts": watts,
                                        "cap_milliwatts": state.cap_milliwatts,
                                        "managed": state.managed_cap,
                                    })),
                                )
                            }
                        }
                        Err(e) => CommandResult::failed(request_id, generation, e),
                    }
                }
            }
            None => {
                if owned.is_none() {
                    CommandResult::no_op(
                        request_id,
                        generation,
                        Some(serde_json::json!({ "cleared": false })),
                    )
                } else {
                    match cap.release(owned.as_ref(), true) {
                        Ok(Some(state)) if state.cap_milliwatts.is_some() => {
                            self.baselines.owned_gpu_cap = None;
                            CommandResult::rejected(
                                request_id,
                                generation,
                                format!(
                                    "GPU power cap ({:?} mW) is owned externally and was not cleared.",
                                    state.cap_milliwatts
                                ),
                            )
                        }
                        Ok(_) => {
                            self.baselines.owned_gpu_cap = None;
                            CommandResult::applied(
                                request_id,
                                generation,
                                Some(serde_json::json!({ "cleared": true })),
                            )
                        }
                        Err(e) => CommandResult::failed(request_id, generation, e),
                    }
                }
            }
        };
        if matches!(
            result.outcome,
            CommandOutcome::Applied | CommandOutcome::NoOp | CommandOutcome::Rejected
        ) {
            gpu_permit.complete_ok(self.monotonic_ms());
        } else {
            gpu_permit.complete_err(self.monotonic_ms());
        }
        result
    }

    /// Sets internal-panel LCD Overdrive via `preysense_platform::wmi::LcdOverdriveControl`.
    pub fn set_lcd_overdrive(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        enabled: bool,
    ) -> CommandResult<serde_json::Value> {
        let wmi_permit = match self.wmi_lane.acquire(self.config.clock.as_ref()) {
            Ok(p) => p,
            Err(e) => return backend_err_to_result(request_id, generation, e),
        };
        let gaming_path = self.config.wmi_gaming_object_path.as_str();
        let wmi = match ensure_wmi_in(&mut self.subsystems) {
            Ok(w) => w,
            Err(e) => {
                wmi_permit.complete_err(self.monotonic_ms());
                return backend_err_to_result(request_id, generation, e);
            }
        };
        let mut current_state: Option<bool> = None;
        let mut failure = None;
        let mut supported = true;
        let mut wrote = false;
        let applied = {
            let mut ctrl = LcdOverdriveControl::new(|method, arg| {
                let res = wmi.exec_method(gaming_path, method, &[("gmInput", WmiValue::U64(arg))]);
                let output = match res {
                    Ok(out) => out.get_u64("gmOutput")?,
                    Err(e) => {
                        failure = Some(e);
                        return None;
                    }
                };
                if (output & 0xFF) != 0 {
                    return None;
                }
                if method == LcdOverdriveControl::<fn(&str, u64) -> Option<u64>>::GET_PROFILE_METHOD
                {
                    let byte6 = (output >> 48) & 0xFF;
                    if byte6 > 1 {
                        supported = false;
                    } else if current_state.is_none() {
                        current_state = Some(byte6 == 1);
                    }
                } else {
                    wrote = true;
                }
                Some(output)
            });
            ctrl.set(enabled)
        };
        if let Some(e) = failure {
            return backend_err_to_result(
                request_id,
                generation,
                wmi_permit.failed(e, self.monotonic_ms()),
            );
        }
        if !supported || current_state.is_none() {
            wmi_permit.complete_ok(self.monotonic_ms());
            return CommandResult::unsupported(
                request_id,
                generation,
                "LCD Overdrive is not supported on this panel/firmware.",
            );
        }
        if !applied {
            wmi_permit.complete_err(self.monotonic_ms());
            return CommandResult::failed(
                request_id,
                generation,
                "LCD Overdrive write failed readback verification.",
            );
        }
        wmi_permit.complete_ok(self.monotonic_ms());
        if !wrote {
            return CommandResult::no_op(
                request_id,
                generation,
                Some(serde_json::json!({ "enabled": enabled })),
            );
        }
        CommandResult::applied(
            request_id,
            generation,
            Some(serde_json::json!({ "enabled": enabled })),
        )
    }

    /// Sets display refresh rate enforcing exclusivity and internal-panel rules.
    pub fn set_display_refresh_hz(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        display_id: &str,
        refresh_hz: u32,
        purpose: DisplayWritePurpose,
    ) -> CommandResult<serde_json::Value> {
        let Some(mgr) = self.subsystems.display_manager.as_mut() else {
            return CommandResult::unsupported(
                request_id,
                generation,
                "Display manager backend is not configured.",
            );
        };
        let targets = mgr.read_display_targets();
        let target = if display_id.eq_ignore_ascii_case("internal") {
            let mut matches = targets.iter().filter(|t| t.is_internal);
            match (matches.next(), matches.next()) {
                (Some(t), None) => Some(t),
                (Some(_), Some(_)) => {
                    return CommandResult::rejected(
                        request_id,
                        generation,
                        "Multiple displays report internal identity; refresh rate write disabled.",
                    );
                }
                (None, _) => None,
            }
        } else {
            targets.iter().find(|t| {
                t.binding.as_ref().is_some_and(|b| {
                    b.source_name.eq_ignore_ascii_case(display_id)
                        || b.monitor_path.eq_ignore_ascii_case(display_id)
                })
            })
        };
        let Some(target) = target else {
            return CommandResult::rejected(
                request_id,
                generation,
                format!("Display target '{display_id}' not found among active displays."),
            );
        };
        match target.write_block {
            DisplayWriteBlock::SharedSource => {
                return CommandResult::rejected(
                    request_id,
                    generation,
                    "Display source is cloned/shared; refresh rate write disabled.",
                );
            }
            DisplayWriteBlock::IdentityUnavailable => {
                return CommandResult::rejected(
                    request_id,
                    generation,
                    "Display identity/binding could not be exclusively verified.",
                );
            }
            DisplayWriteBlock::ModeUnavailable => {
                return CommandResult::temp_unavailable(
                    request_id,
                    generation,
                    "Display modes are currently unavailable.",
                );
            }
            DisplayWriteBlock::None => {}
        }
        if matches!(
            purpose,
            DisplayWritePurpose::AutoPowerSource | DisplayWritePurpose::DdsRestoration
        ) && !target.is_internal
        {
            return CommandResult::rejected(
                request_id,
                generation,
                "Automatic refresh-rate changes target only the verified built-in panel.",
            );
        }
        let binding: DisplayRouteBinding = match &target.binding {
            Some(b) => b.clone(),
            None => {
                return CommandResult::rejected(
                    request_id,
                    generation,
                    "Display route binding is unavailable.",
                );
            }
        };
        if target.current_rate == refresh_hz {
            return CommandResult::no_op(
                request_id,
                generation,
                Some(serde_json::json!({
                    "display_id": binding.source_name,
                    "refresh_hz": refresh_hz,
                })),
            );
        }
        if !target.compatible_rates.contains(&refresh_hz) {
            return CommandResult::rejected(
                request_id,
                generation,
                format!(
                    "{refresh_hz} Hz is not compatible with active mode on '{}'.",
                    binding.source_name
                ),
            );
        }
        if !mgr.set_refresh_rate_for_purpose(&binding, refresh_hz, target.current_rate, purpose) {
            return CommandResult::failed(
                request_id,
                generation,
                format!(
                    "Failed to apply {refresh_hz} Hz on '{}' (binding or policy check rejected).",
                    binding.source_name
                ),
            );
        }
        let readback = mgr.read_bound_display_rate(&binding);
        if readback != refresh_hz {
            return CommandResult::partial_failure(
                request_id,
                generation,
                Some(serde_json::json!({
                    "display_id": binding.source_name,
                    "refresh_hz": readback,
                })),
                format!("Requested {refresh_hz} Hz, readback returned {readback} Hz."),
            );
        }
        CommandResult::applied(
            request_id,
            generation,
            Some(serde_json::json!({
                "display_id": binding.source_name,
                "refresh_hz": readback,
            })),
        )
    }

    /// Applies a qualified native EC fan curve profile honoring Stage 11 ceiling gates
    /// and registering ownership inside [`FanControlCoordinator`].
    pub fn apply_native_fan_profile(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        wmi_mode: u8,
        profile: &FanCurveProfile,
    ) -> CommandResult<serde_json::Value> {
        let Some(hw_profile) = self.fan_profile.as_ref() else {
            return CommandResult::unsupported(
                request_id,
                generation,
                "No qualified native EC fan profile matches this system identity.",
            );
        };
        if !hw_profile.layout.is_live_write_supported() {
            return CommandResult::unsupported(
                request_id,
                generation,
                format!(
                    "Native EC fan table writes are not live-qualified for '{}'.",
                    hw_profile.profile_id
                ),
            );
        }
        if (profile.native_custom_cpu_ceiling_rpm.is_some()
            || profile.native_custom_gpu_ceiling_rpm.is_some())
            && !hw_profile.layout.has_terminal_custom_ceiling
        {
            return CommandResult::rejected(
                request_id,
                generation,
                "Terminal Stage 11 custom RPM ceiling is not qualified on this firmware.",
            );
        }
        let (profile_id, stage11_ceiling_enabled, expected_family) = (
            hw_profile.profile_id,
            hw_profile.layout.has_terminal_custom_ceiling,
            hw_profile.family,
        );
        let Some(adapter_family) = self.subsystems.fan_adapter.as_ref().map(|a| a.family()) else {
            return CommandResult::unsupported(
                request_id,
                generation,
                "No native EC fan hardware adapter attached.",
            );
        };
        if adapter_family != expected_family {
            return CommandResult::unsupported(
                request_id,
                generation,
                format!(
                    "Attached fan adapter ({adapter_family:?}) does not match qualified profile family ({expected_family:?}).",
                ),
            );
        }
        let ec_permit = match acquire_transport_in(
            &self.transport_health,
            self.config.clock.as_ref(),
            TransportDomain::Ec,
        ) {
            Ok(p) => p,
            Err(e) => return backend_err_to_result(request_id, generation, e),
        };
        if !self.injected_fan_adapter {
            let _ = self.ensure_driver();
        } else {
            self.sync_shared_driver();
        }
        let Some(adapter) = self.subsystems.fan_adapter.as_mut() else {
            ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
            return CommandResult::unsupported(
                request_id,
                generation,
                "No native EC fan hardware adapter attached.",
            );
        };
        if self.subsystems.fan_coordinator.is_native_ec_table_applied()
            && let Some(prev_mode) = self.subsystems.fan_coordinator.owned_mode()
            && prev_mode != wmi_mode
            && let Err(e) = self
                .subsystems
                .fan_coordinator
                .try_restore_factory_table_if_owned(
                    adapter.as_mut(),
                    prev_mode,
                    self.config.fan_variant_bit,
                )
        {
            ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
            return CommandResult::partial_failure(
                request_id,
                generation,
                None,
                format!(
                    "Could not restore previously owned native fan table for mode 0x{prev_mode:02X}: {e}"
                ),
            );
        }
        let factory =
            match adapter.try_read_live_factory_table(wmi_mode, self.config.fan_variant_bit) {
                Ok(f) => f,
                Err(e) => {
                    ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
                    return CommandResult::temp_unavailable(request_id, generation, e);
                }
            };
        let table132 = match adapter.try_encode_firmware_profile(profile, &factory) {
            Ok(t) => t,
            Err(e) => {
                ec_permit.complete_ok(self.config.clock.monotonic_nanos() / 1_000_000);
                return CommandResult::rejected(request_id, generation, e);
            }
        };
        if adapter.has_owned_table()
            && !self.baselines.direct_ec_boost_applied
            && self.baselines.last_fan_mode == Some(FanControlMode::Custom)
            && self
                .subsystems
                .fan_coordinator
                .matches_owned_table(wmi_mode, &table132)
        {
            ec_permit.complete_ok(self.config.clock.monotonic_nanos() / 1_000_000);
            return CommandResult::no_op(
                request_id,
                generation,
                Some(serde_json::json!({
                    "wmi_mode": wmi_mode,
                    "bytes": table132.len(),
                    "profile_id": profile_id,
                    "stage11_ceiling_enabled": stage11_ceiling_enabled,
                    "native_table_size": NativeEcFanTableController::TABLE_SIZE_BYTES,
                })),
            );
        }
        if let Err(e) = self.subsystems.fan_coordinator.try_apply_native_table(
            adapter.as_mut(),
            wmi_mode,
            &table132,
        ) {
            ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
            return CommandResult::failed(request_id, generation, e);
        }
        ec_permit.complete_ok(self.config.clock.monotonic_nanos() / 1_000_000);
        self.baselines.last_fan_mode = Some(FanControlMode::Custom);
        CommandResult::applied(
            request_id,
            generation,
            Some(serde_json::json!({
                "wmi_mode": wmi_mode,
                "bytes": table132.len(),
                "profile_id": profile_id,
                "stage11_ceiling_enabled": stage11_ceiling_enabled,
                "native_table_size": NativeEcFanTableController::TABLE_SIZE_BYTES,
            })),
        )
    }

    // -----------------------------------------------------------------------
    // Power source, sleep/resume, and lighting lifecycle hooks
    // -----------------------------------------------------------------------

    /// Notifies the runtime of an AC <-> Battery transition and returns the resolved
    /// fallback mode when the active mode requires AC on battery.
    pub fn notify_power_source(&mut self, source: PowerSourceKind) -> Option<PowerMode> {
        self.baselines.last_power_source = source;
        self.subsystems.power_gate.invalidate_cache();
        if source == PowerSourceKind::Battery {
            if self.baselines.last_power_mode.is_none()
                && self.subsystems.wmi_session.is_some()
                && let Ok(current) = self.read_power_mode()
            {
                self.baselines.last_power_mode = Some(current);
            }
            if let Some(current) = self.baselines.last_power_mode
                && current.requires_ac()
            {
                let supported = self.query_supported_modes();
                let fallback = resolve_fallback_mode(current, &supported, source);
                if fallback != current {
                    return Some(fallback);
                }
            }
        }
        None
    }

    /// Suspends lighting lazy resources, resets GPU handles, and invalidates display caches.
    pub fn notify_suspend(&mut self) {
        self.baselines.suspended = true;
        self.baselines.verified_eram_base = None;
        self.baselines.lighting_was_active_before_suspend =
            self.subsystems.lighting.lifecycle_state() == SubsystemLifecycleState::Active;
        self.subsystems.lighting.suspend();
        self.release_gpu_resources_for_sleep();
    }

    /// Reconciles fan ownership proof, battery live state, and lighting after system resume.
    pub fn notify_resume(&mut self) -> Result<(), String> {
        self.baselines.suspended = false;
        self.baselines.verified_eram_base = None;
        self.subsystems.power_gate.invalidate_cache();
        if let Some(mgr) = self.subsystems.display_manager.as_mut() {
            mgr.invalidate_primary_display_gpu_name_cache();
        }
        self.cpu_telemetry.invalidate_temperature_target_cache();

        let fan_res = if self.subsystems.fan_adapter.is_some()
            || self.subsystems.fan_coordinator.is_native_ec_table_applied()
        {
            self.sync_shared_driver();
            let needs_mode = self.subsystems.fan_coordinator.is_native_ec_table_applied()
                || self
                    .subsystems
                    .fan_adapter
                    .as_ref()
                    .is_some_and(|a| a.has_owned_table());
            let active_mode = if needs_mode {
                self.current_power_mode_byte()
            } else {
                None
            };
            let variant_bit = self.config.fan_variant_bit;
            let mut auto_restored = false;
            let mut need_auto_restore = false;
            // Reconcile native fan table ownership proof first, then restore Auto via WMI if needed.
            // `DynFanAdapterRef` coerces `Box<dyn FanHardwareAdapter + 'static>` cleanly into
            // `Option<&'a mut (dyn FanHardwareAdapter + 'a)>`.
            let res = if let Some(boxed) = self.subsystems.fan_adapter.as_mut() {
                let mut wrapper = DynFanAdapterRef(boxed.as_mut());
                self.subsystems.fan_coordinator.reconcile_after_resume(
                    Some(&mut wrapper),
                    active_mode,
                    variant_bit,
                    || {
                        need_auto_restore = true;
                        true
                    },
                )
            } else {
                self.subsystems.fan_coordinator.reconcile_after_resume(
                    None,
                    active_mode,
                    variant_bit,
                    || {
                        need_auto_restore = true;
                        true
                    },
                )
            };
            if need_auto_restore || self.baselines.direct_ec_boost_applied {
                need_auto_restore = true;
                auto_restored = self.restore_auto_fan_behavior();
            }
            if let Err(e) = res {
                Err(e)
            } else if need_auto_restore && !auto_restored {
                Err("OEM Auto fan mode could not be confirmed after resume.".to_string())
            } else {
                Ok(())
            }
        } else if self.baselines.direct_ec_boost_applied {
            if self.restore_auto_fan_behavior() {
                Ok(())
            } else {
                Err("OEM Auto fan mode could not be confirmed after resume.".to_string())
            }
        } else {
            Ok(())
        };

        if let Some(reader) = self.subsystems.battery_power_reader.as_mut() {
            reader.invalidate_cache();
        }
        if let Some(battery) = &self.subsystems.battery_service {
            let _ = battery.reconcile_live_firmware_state(true);
        }

        if let Some(controller) = &self.subsystems.oem_lighting {
            controller.reassert_platform_enablement();
        }
        if self.baselines.lighting_was_active_before_suspend {
            self.baselines.lighting_was_active_before_suspend = false;
            self.subsystems.lighting.start();
        }
        self.baselines.last_lighting_tick_ms = None;
        fan_res
    }

    /// Advances the lighting engine when active; returns `None` with zero work when
    /// uninitialized, suspended, stopped, idle, or while the HID lane is in-flight/stalled.
    pub fn tick_lighting(&mut self, now_ms: u64) -> Option<EngineTickOutcome> {
        if self.baselines.suspended
            || self.subsystems.lighting.lifecycle_state() != SubsystemLifecycleState::Active
        {
            return None;
        }
        let hid_permit = self
            .transport_health
            .try_acquire(TransportDomain::Hid, now_ms)
            .ok()?;
        let delta_seconds = match self.baselines.last_lighting_tick_ms {
            Some(prev) => now_ms.saturating_sub(prev) as f64 / 1000.0,
            None => 0.0,
        };
        self.baselines.last_lighting_tick_ms = Some(now_ms);
        let outcome = self.subsystems.lighting.step_once(delta_seconds);
        hid_permit.complete_ok(now_ms);
        Some(outcome)
    }

    /// Applies a validated [`ResolvedHardwarePolicy`] directly (single authoritative policy path).
    pub fn apply_resolved_policy(
        &mut self,
        policy: &ResolvedHardwarePolicy,
    ) -> Vec<CommandResult<serde_json::Value>> {
        let mut results = Vec::new();
        let req = self.baselines.next_req_id();
        let generation = policy.generation;
        match self.write_power_mode(policy.power_mode) {
            Ok(actual) => results.push(CommandResult::applied(
                req,
                generation,
                Some(serde_json::to_value(actual).unwrap_or_default()),
            )),
            Err(e) => results.push(backend_err_to_result(req, generation, e)),
        }
        if policy.cpu.apply_limits {
            let req = self.baselines.next_req_id();
            results.push(self.set_cpu_power_limits(
                req,
                generation,
                policy.cpu.pl1_watts,
                policy.cpu.pl2_watts,
                policy.cpu.tau_seconds,
            ));
        }
        if let Some(target_c) = policy.cpu.thermal_limit_celsius {
            let req = self.baselines.next_req_id();
            results.push(self.set_cpu_thermal_limit(req, generation, true, Some(target_c)));
        }
        if policy.gpu.apply_limits {
            let req = self.baselines.next_req_id();
            results.push(self.set_gpu_power_cap_watts(req, generation, policy.gpu.power_cap_watts));
        }
        if let Some(watts) = policy.adapter_power_limit_watts {
            let req = self.baselines.next_req_id();
            results.push(self.set_adapter_power_limit_watts(req, generation, Some(watts)));
        }
        results
    }

    /// Exposes `BatteryService` charge-limit mode for tests/consumers without leaking internals.
    pub fn battery_charge_limit_mode(&self) -> Option<BatteryChargeLimitMode> {
        self.subsystems
            .battery_service
            .as_ref()
            .map(BatteryService::get_battery_limit)
    }

    /// Queries live `BatteryControl` calibration support on demand (never during tray idle).
    pub fn battery_calibration_status(
        &self,
    ) -> Option<(u8, preysense_contracts::RuntimeCapabilityState)> {
        let svc = self.subsystems.battery_service.as_ref()?;
        let (reading, cap) = svc.calibration_capability(true);
        Some((reading.function_list_mask.unwrap_or(0), cap.runtime_state))
    }

    #[allow(clippy::too_many_arguments)]
    fn record_single_tx(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        step_id: &str,
        subsystem: &str,
        description: &str,
        recovery: StepRecoveryKind,
        succeeded: bool,
        error: Option<String>,
    ) {
        let outcome = if succeeded {
            preysense_contracts::TransactionStepOutcome::AppliedAndVerified { detail: None }
        } else {
            preysense_contracts::TransactionStepOutcome::Failed {
                error: error.unwrap_or_else(|| "failed".into()),
                rolled_back: false,
            }
        };
        self.baselines.last_transaction = Some(HardwareTransactionReport {
            request_id,
            generation,
            step_outcomes: vec![(step_id.to_string(), outcome)],
            recovery_attempted: !succeeded && recovery != StepRecoveryKind::NonReversible,
            recovery_succeeded: succeeded,
        });
        let _ = (subsystem, description);
    }
}

impl HardwareBackend for ProductionHardwareBackend {
    fn power_source(&self) -> PowerSourceKind {
        (self.subsystems.power_source_reader)()
    }

    fn supported_power_modes(&self) -> Vec<PowerMode> {
        // Return cached modes if available without probing; only probe lazily if WMI is attached.
        if let Some(cached) = &self.baselines.cached_supported_modes {
            return cached.clone();
        }
        if self.subsystems.wmi_session.is_none() && self.subsystems.wmi_session_factory.is_none() {
            return Vec::new();
        }
        // `HardwareBackend::supported_power_modes(&self)` is immutable; return canonical list when
        // WMI is configured so `write_power_mode` / `CyclePowerMode` perform the authoritative WMI mask check.
        PowerMode::ALL.to_vec()
    }

    fn read_power_mode(&mut self) -> Result<PowerMode, HardwareBackendError> {
        let output =
            self.exec_gaming_wmi(wmi_defs::METHOD_GET_MISC_SETTING, WMI_MISC_POWER_MODE)?;
        let raw = ((output >> 8) & 0xFF) as u8;
        PowerMode::from_wmi_byte(raw).ok_or_else(|| {
            HardwareBackendError::Failed(format!("Unrecognized WMI power mode byte 0x{raw:02X}."))
        })
    }

    fn write_power_mode(&mut self, mode: PowerMode) -> Result<PowerMode, HardwareBackendError> {
        let supported = self.try_query_supported_modes_slice()?;
        if supported.is_empty() {
            return Err(HardwareBackendError::Unsupported(
                "No supported firmware performance modes.".to_string(),
            ));
        }
        if !supported.contains(&mode) {
            return Err(HardwareBackendError::Unsupported(format!(
                "Power mode {mode:?} is not supported by firmware."
            )));
        }
        if self.power_source() == PowerSourceKind::Battery && mode.requires_ac() {
            return Err(HardwareBackendError::TemporarilyUnavailable(format!(
                "Power mode {mode:?} requires AC power."
            )));
        }

        // Skip redundant write when live firmware already reports `mode`.
        if let Ok(current) = self.read_power_mode()
            && current == mode
        {
            self.baselines.last_power_mode = Some(current);
            return Ok(current);
        }

        let payload = WMI_MISC_POWER_MODE | ((mode.to_wmi_byte() as u64) << 8);
        self.exec_gaming_wmi(wmi_defs::METHOD_SET_MISC_SETTING, payload)?;
        self.baselines.last_fan_mode = None;
        if let Some(wmi) = self.subsystems.direct_ec_wmi_adapter.as_mut() {
            wmi.invalidate_fan_targets();
        }
        let actual = self.read_power_mode()?;
        self.baselines.last_power_mode = Some(actual);
        Ok(actual)
    }

    fn set_fan_mode(
        &mut self,
        mode: FanControlMode,
    ) -> Result<FanControlMode, HardwareBackendError> {
        let mut table_restore_err: Option<String> = None;
        if matches!(mode, FanControlMode::Auto | FanControlMode::Max)
            && (self.subsystems.fan_coordinator.is_native_ec_table_applied()
                || self
                    .subsystems
                    .fan_adapter
                    .as_ref()
                    .is_some_and(|a| a.has_owned_table()))
        {
            let active = self.current_power_mode_byte();
            let variant_bit = self.config.fan_variant_bit;
            let target = self.subsystems.fan_coordinator.owned_mode().or(active);
            self.sync_shared_driver();
            match self.acquire_transport(TransportDomain::Ec) {
                Ok(ec_permit) => match (self.subsystems.fan_adapter.as_deref_mut(), target) {
                    (Some(adapter), Some(wmi_mode)) => {
                        if let Err(e) = self
                            .subsystems
                            .fan_coordinator
                            .try_restore_factory_table_if_owned(adapter, wmi_mode, variant_bit)
                        {
                            ec_permit.complete_err(self.monotonic_ms());
                            table_restore_err = Some(e);
                        } else {
                            ec_permit.complete_ok(self.monotonic_ms());
                        }
                    }
                    _ => {
                        ec_permit.complete_err(self.monotonic_ms());
                        table_restore_err = Some(
                            "Could not restore factory fan table: adapter or mode absent.".into(),
                        );
                    }
                },
                Err(e) => {
                    table_restore_err = Some(format!("Could not restore factory fan table: {e}"));
                }
            }
        }
        let payload = match mode {
            FanControlMode::Auto => WMI_FAN_BEHAVIOR_AUTO,
            FanControlMode::Max => WMI_FAN_BEHAVIOR_MAX,
            FanControlMode::Custom => WMI_FAN_BEHAVIOR_CUSTOM,
        };
        let wmi_res = self.exec_gaming_wmi(wmi_defs::METHOD_SET_FAN_BEHAVIOR, payload);
        match (table_restore_err, wmi_res) {
            (Some(err), Ok(_)) => {
                self.baselines.last_fan_mode = Some(mode);
                if mode != FanControlMode::Custom {
                    self.baselines.direct_ec_boost_applied = false;
                    if let Some(wmi) = self.subsystems.direct_ec_wmi_adapter.as_mut() {
                        wmi.invalidate_fan_targets();
                    }
                }
                Err(HardwareBackendError::PartialFailure(err))
            }
            (Some(err), Err(wmi_err)) => Err(HardwareBackendError::PartialFailure(format!(
                "{err}; WMI fan mode update failed: {wmi_err}"
            ))),
            (None, Err(e)) => Err(e),
            (None, Ok(_)) => {
                self.baselines.last_fan_mode = Some(mode);
                if mode != FanControlMode::Custom {
                    self.baselines.direct_ec_boost_applied = false;
                    if let Some(wmi) = self.subsystems.direct_ec_wmi_adapter.as_mut() {
                        wmi.invalidate_fan_targets();
                    }
                }
                Ok(mode)
            }
        }
    }

    fn set_fan_boost(&mut self, cpu: u8, gpu: u8) -> Result<(u8, u8), HardwareBackendError> {
        // Every fan accepts 0 RPM / 0% requests (no artificial minimum RPM clamps).
        let clamped_cpu = EcFanPolicy::clamp_duty(i32::from(cpu.min(MAX_FAN_DUTY_PERCENT))) as u8;
        let clamped_gpu = EcFanPolicy::clamp_duty(i32::from(gpu.min(MAX_FAN_DUTY_PERCENT))) as u8;

        if self.subsystems.direct_ec_fan_boost.is_none() {
            return Err(HardwareBackendError::Unsupported(
                "Direct EC fan boost is unavailable; WMI fan-percentage fallback is disabled."
                    .to_string(),
            ));
        }
        let ec_permit = self.acquire_transport(TransportDomain::Ec)?;
        let driver = match self.ensure_driver() {
            Ok(d) => d,
            Err(e) => {
                ec_permit.complete_err(self.monotonic_ms());
                return Err(e);
            }
        };
        let eram_base = match self.resolve_eram_base(driver.as_ref()) {
            Some(b) => b,
            None => {
                ec_permit.complete_err(self.monotonic_ms());
                return Err(HardwareBackendError::TemporarilyUnavailable(
                    "Verified ERAM region unavailable for Direct EC fan boost.".to_string(),
                ));
            }
        };
        let Some(direct_ec) = self.subsystems.direct_ec_fan_boost.take() else {
            ec_permit.complete_err(self.monotonic_ms());
            return Err(HardwareBackendError::Unsupported(
                "Direct EC fan boost controller absent.".to_string(),
            ));
        };
        let Some(mut wmi_adapter) = self.subsystems.direct_ec_wmi_adapter.take() else {
            ec_permit.complete_err(self.monotonic_ms());
            self.subsystems.direct_ec_fan_boost = Some(direct_ec);
            return Err(HardwareBackendError::Unsupported(
                "Direct EC WMI handoff adapter absent.".to_string(),
            ));
        };

        let mut slot = DriverPhysMemSlot {
            driver: driver.as_ref(),
            writes: 0,
        };
        let ok =
            direct_ec.set_fan_speeds(&mut slot, wmi_adapter.as_mut(), clamped_cpu, clamped_gpu);
        let write_count = slot.writes;
        self.subsystems.direct_ec_fan_boost = Some(direct_ec);
        self.subsystems.direct_ec_wmi_adapter = Some(wmi_adapter);

        if ok {
            ec_permit.complete_ok(self.monotonic_ms());
            self.baselines.direct_ec_boost_applied = true;
            self.baselines.last_fan_mode = Some(FanControlMode::Custom);
            return Ok((clamped_cpu, clamped_gpu));
        }
        ec_permit.complete_err(self.monotonic_ms());

        // If any EC byte was written before failure, attempt Auto rollback and report honestly.
        let _ = eram_base;
        if write_count > 0 {
            let restored = self.restore_auto_fan_behavior();
            if restored {
                Err(HardwareBackendError::Failed(
                    "Direct EC fan boost write failed; restored OEM Auto fan mode.".to_string(),
                ))
            } else {
                // Keep dirty flags set so resume and shutdown retry Auto restoration.
                self.baselines.direct_ec_boost_applied = true;
                self.baselines.last_fan_mode = Some(FanControlMode::Custom);
                Err(HardwareBackendError::PartialFailure(
                    "Direct EC fan boost write failed mid-transaction and OEM Auto restore could not be confirmed."
                        .to_string(),
                ))
            }
        } else {
            Err(HardwareBackendError::Failed(
                "Direct EC fan boost rejected before EC write.".to_string(),
            ))
        }
    }

    fn set_cool_boost(&mut self, enabled: bool) -> Result<bool, HardwareBackendError> {
        if !self.config.cool_boost_supported {
            return Err(HardwareBackendError::Unsupported(
                "CoolBoost is not supported on this hardware.".to_string(),
            ));
        }
        let kind = self.exec_apge_wmi("GetFunction", WMI_APGE_COOL_BOOST_KIND_QUERY)?;
        if ((kind >> 16) & 0xFF) as u8 != WMI_APGE_KIND_COOL_BOOST {
            return Err(HardwareBackendError::Unsupported(
                "Firmware APGE function 0x0007 does not advertise CoolBoost.".to_string(),
            ));
        }
        let current = self.exec_apge_wmi("GetFunction", WMI_APGE_COOL_BOOST_STATE_QUERY)?;
        let current_raw = (current >> 8) & 0xFF;
        if current_raw > 1 {
            return Err(HardwareBackendError::Unsupported(format!(
                "CoolBoost state query returned unsupported byte 0x{current_raw:02X}."
            )));
        }
        let current_enabled = current_raw == 1;
        if current_enabled == enabled {
            return Ok(enabled);
        }
        let payload = if enabled {
            WMI_APGE_COOL_BOOST_ENABLE
        } else {
            WMI_APGE_COOL_BOOST_DISABLE
        };
        let _ = self.exec_apge_wmi("SetFunction", payload)?;
        let after = self.exec_apge_wmi("GetFunction", WMI_APGE_COOL_BOOST_STATE_QUERY)?;
        let after_raw = (after >> 8) & 0xFF;
        if after_raw > 1 {
            return Err(HardwareBackendError::Failed(format!(
                "CoolBoost readback returned invalid byte 0x{after_raw:02X}."
            )));
        }
        let after_enabled = after_raw == 1;
        if after_enabled != enabled {
            return Err(HardwareBackendError::Failed(format!(
                "CoolBoost readback mismatch: expected {enabled}, got {after_enabled}."
            )));
        }
        Ok(after_enabled)
    }

    fn restore_factory_fans(&mut self) -> Result<(), HardwareBackendError> {
        let active = self.current_power_mode_byte();
        let variant_bit = self.config.fan_variant_bit;
        let mut table_err: Option<String> = None;

        if self.subsystems.fan_coordinator.is_native_ec_table_applied()
            || self
                .subsystems
                .fan_adapter
                .as_ref()
                .is_some_and(|a| a.has_owned_table())
        {
            self.sync_shared_driver();
            let target = self.subsystems.fan_coordinator.owned_mode().or(active);
            match self.acquire_transport(TransportDomain::Ec) {
                Ok(ec_permit) => match (self.subsystems.fan_adapter.as_deref_mut(), target) {
                    (Some(adapter), Some(mode)) => {
                        if let Err(e) = self
                            .subsystems
                            .fan_coordinator
                            .try_restore_factory_table_if_owned(adapter, mode, variant_bit)
                        {
                            ec_permit.complete_err(self.monotonic_ms());
                            table_err = Some(e);
                        } else {
                            ec_permit.complete_ok(self.monotonic_ms());
                        }
                    }
                    _ => {
                        ec_permit.complete_err(self.monotonic_ms());
                        table_err = Some(
                            "Could not restore factory fan table: adapter or mode absent.".into(),
                        );
                    }
                },
                Err(e) => {
                    table_err = Some(format!("Could not restore factory fan table: {e}"));
                }
            }
        }

        let auto_ok = self.restore_auto_fan_behavior();
        match (table_err, auto_ok) {
            (None, true) => Ok(()),
            (Some(err), false) => Err(HardwareBackendError::PartialFailure(format!(
                "{err}; OEM Auto mode could not be confirmed."
            ))),
            (Some(err), true) => Err(HardwareBackendError::PartialFailure(err)),
            (None, false) => Err(HardwareBackendError::Failed(
                "OEM Auto fan mode could not be confirmed.".to_string(),
            )),
        }
    }

    fn read_gpu_mux(&mut self) -> Result<Option<GpuMuxMode>, HardwareBackendError> {
        let out = self.exec_gaming_wmi(wmi_defs::METHOD_GET_MISC_SETTING, WMI_MISC_GPU_MUX)?;
        if (out & 0xFF) != 0 {
            return Ok(None);
        }
        Ok(match out >> 8 {
            1 => Some(GpuMuxMode::Optimus),
            2 => Some(GpuMuxMode::Discrete),
            3 => Some(GpuMuxMode::Automatic),
            _ => None,
        })
    }

    fn write_gpu_mux(&mut self, mux: GpuMuxMode) -> Result<GpuMuxMode, HardwareBackendError> {
        // Matches `WmiController.GpuMuxPayload`:
        // Predator Sense GPU_MODE is 0 Optimus, 1 NVIDIA GPU only, 2 Automatic;
        // WMI payload is `((predator_mode + 1) << 8) | 0x02`.
        let predator_mode: u64 = match mux {
            GpuMuxMode::Optimus => 0,
            GpuMuxMode::Automatic => 2,
            GpuMuxMode::Discrete => 1,
        };
        let payload = ((predator_mode + 1) << 8) | WMI_MISC_GPU_MUX;
        self.exec_gaming_wmi(wmi_defs::METHOD_SET_MISC_SETTING, payload)?;
        Ok(mux)
    }

    fn sample_telemetry(&mut self, demand: TelemetryDemand, now_ns: u64) -> TelemetrySnapshot {
        // Zero-demand short circuit: zero sensor, driver, battery, or GPU probes.
        if demand.is_empty() {
            return TelemetrySnapshot::default();
        }

        let metrics = self
            .demand_tracker
            .requested_metrics()
            .union(demand_to_metrics(demand));
        let power_source = self.power_source();

        let mut cpu = CpuTelemetry {
            temp_celsius: TelemetrySample::unavailable(now_ns),
            package_power_watts: TelemetrySample::unavailable(now_ns),
            tj_max_celsius: TelemetrySample::unavailable(now_ns),
            effective_thermal_limit_celsius: TelemetrySample::unavailable(now_ns),
            throttle_reasons: TelemetrySample::unavailable(now_ns),
            usage_percent: TelemetrySample::unavailable(now_ns),
        };
        let mut fans = FanTelemetry {
            cpu_rpm: TelemetrySample::unavailable(now_ns),
            gpu_rpm: TelemetrySample::unavailable(now_ns),
            cpu_max_rpm: match self.config.max_cpu_rpm_fallback {
                Some(v) => TelemetrySample::fresh(v, now_ns),
                None => TelemetrySample::unavailable(now_ns),
            },
            gpu_max_rpm: match self.config.max_gpu_rpm_fallback {
                Some(v) => TelemetrySample::fresh(v, now_ns),
                None => TelemetrySample::unavailable(now_ns),
            },
            native_stage: TelemetrySample::unavailable(now_ns),
        };

        let need_cpu_thermal = metrics.contains(TelemetryMetrics::CPU_TEMPERATURE)
            || metrics.contains(TelemetryMetrics::CPU_THROTTLE_REASONS);
        let need_cpu_power = metrics.contains(TelemetryMetrics::CPU_POWER);
        let need_cpu_usage = metrics.contains(TelemetryMetrics::CPU_USAGE);
        let need_cpu_rpm = metrics.contains(TelemetryMetrics::CPU_FAN_RPM);
        let need_gpu_rpm = metrics.contains(TelemetryMetrics::GPU_FAN_RPM);
        let need_cpu_temp = metrics.contains(TelemetryMetrics::CPU_TEMPERATURE);

        if need_cpu_usage
            && let Some(times) = read_system_cpu_times()
            && let Some(usage) = self.cpu_usage_monitor.sample_aggregate(now_ns, times)
        {
            cpu.usage_percent = TelemetrySample::fresh(f32::from(usage.total_usage), now_ns);
        }

        if need_cpu_thermal || need_cpu_power || need_cpu_rpm || need_gpu_rpm {
            let driver = self
                .acquire_transport(TransportDomain::Driver)
                .and_then(|permit| match self.ensure_driver() {
                    Ok(driver) => Ok((permit, driver)),
                    Err(e) => {
                        permit.complete_err(self.monotonic_ms());
                        Err(e)
                    }
                });
            if let Ok((driver_permit, driver)) = driver {
                if need_cpu_thermal {
                    let thermal = self
                        .cpu_telemetry
                        .read_package_thermal_status(driver.as_ref());
                    if let Some(t) = thermal.temperature_c {
                        cpu.temp_celsius = TelemetrySample::fresh(t, now_ns);
                    }
                    if let Some(tj) = thermal.tj_max_c {
                        cpu.tj_max_celsius = TelemetrySample::fresh(tj, now_ns);
                    }
                    if let Some(lim) = thermal.effective_thermal_limit_c {
                        cpu.effective_thermal_limit_celsius = TelemetrySample::fresh(lim, now_ns);
                    }
                    if let Some(r) = thermal.throttle_reasons {
                        cpu.throttle_reasons = TelemetrySample::fresh(r, now_ns);
                    }
                }
                if need_cpu_power
                    && let Some(watts) =
                        self.cpu_telemetry.read_package_power_watts(driver.as_ref())
                {
                    cpu.package_power_watts = TelemetrySample::fresh(watts, now_ns);
                }

                let need_eram_cpu_temp = need_cpu_temp && cpu.temp_celsius.value.is_none();
                if need_eram_cpu_temp || need_cpu_rpm || need_gpu_rpm {
                    if let Ok(ec_permit) = self.acquire_transport(TransportDomain::Ec) {
                        if let Some(base) = self.cached_or_resolve_eram_base(driver.as_ref()) {
                            let ec_cpu_temp = need_eram_cpu_temp
                                .then(|| {
                                    DriverPhysMemAccess::read_physical_byte(
                                        driver.as_ref(),
                                        base + registers::eram::CPU_TEMP_OFFSET as u64,
                                    )
                                    .filter(|&v| v > 0 && v <= 125)
                                    .map(i32::from)
                                })
                                .flatten();
                            let ec_cpu_rpm = need_cpu_rpm
                                .then(|| {
                                    try_read_eram_u16_be(
                                        driver.as_ref(),
                                        base + registers::eram::CPU_FAN_RPM_OFFSET as u64,
                                    )
                                    .filter(|&v| v <= 15_000)
                                    .map(u32::from)
                                })
                                .flatten();
                            let ec_gpu_rpm = need_gpu_rpm
                                .then(|| {
                                    try_read_eram_u16_be(
                                        driver.as_ref(),
                                        base + registers::eram::GPU_FAN_RPM_OFFSET as u64,
                                    )
                                    .filter(|&v| v <= 15_000)
                                    .map(u32::from)
                                })
                                .flatten();
                            if ec_cpu_temp.is_some() || ec_cpu_rpm.is_some() || ec_gpu_rpm.is_some()
                            {
                                if let Some(t) = ec_cpu_temp {
                                    cpu.temp_celsius = TelemetrySample::fresh(t, now_ns);
                                }
                                if let Some(rpm) = ec_cpu_rpm {
                                    fans.cpu_rpm = TelemetrySample::fresh(rpm, now_ns);
                                }
                                if let Some(rpm) = ec_gpu_rpm {
                                    fans.gpu_rpm = TelemetrySample::fresh(rpm, now_ns);
                                }
                                if let Some(stage) = DriverPhysMemAccess::read_physical_byte(
                                    driver.as_ref(),
                                    base + registers::eram::FAN_STAGE_OFFSET as u64,
                                )
                                .filter(|&v| v <= 11)
                                {
                                    fans.native_stage = TelemetrySample::fresh(stage, now_ns);
                                }
                            }
                        }
                        ec_permit.complete_ok(self.monotonic_ms());
                    } else {
                        // EC lane is in-flight/stalled: preserve prior EC readings as Stale.
                        if need_eram_cpu_temp {
                            cpu.temp_celsius = stale_or_unavailable(
                                self.baselines
                                    .last_valid_cpu
                                    .as_ref()
                                    .map(|c| c.temp_celsius),
                                now_ns,
                            );
                        }
                        if need_cpu_rpm {
                            fans.cpu_rpm = stale_or_unavailable(
                                self.baselines.last_valid_fans.as_ref().map(|f| f.cpu_rpm),
                                now_ns,
                            );
                        }
                        if need_gpu_rpm {
                            fans.gpu_rpm = stale_or_unavailable(
                                self.baselines.last_valid_fans.as_ref().map(|f| f.gpu_rpm),
                                now_ns,
                            );
                        }
                    }
                }
                driver_permit.complete_ok(self.monotonic_ms());
                self.baselines.last_valid_cpu = Some(cpu.clone());
                self.baselines.last_valid_fans = Some(fans.clone());
            } else {
                // Driver lane is in-flight/stalled: never fabricate 0; downgrade prior readings to Stale.
                if let Some(prev_cpu) = self.baselines.last_valid_cpu.as_ref() {
                    cpu.temp_celsius = stale_or_unavailable(Some(prev_cpu.temp_celsius), now_ns);
                    cpu.package_power_watts =
                        stale_or_unavailable(Some(prev_cpu.package_power_watts), now_ns);
                    cpu.tj_max_celsius =
                        stale_or_unavailable(Some(prev_cpu.tj_max_celsius), now_ns);
                    cpu.effective_thermal_limit_celsius = stale_or_unavailable(
                        Some(prev_cpu.effective_thermal_limit_celsius),
                        now_ns,
                    );
                    cpu.throttle_reasons =
                        stale_or_unavailable(Some(prev_cpu.throttle_reasons), now_ns);
                }
                if let Some(prev_fans) = self.baselines.last_valid_fans.as_ref() {
                    fans.cpu_rpm = stale_or_unavailable(Some(prev_fans.cpu_rpm), now_ns);
                    fans.gpu_rpm = stale_or_unavailable(Some(prev_fans.gpu_rpm), now_ns);
                    fans.native_stage = stale_or_unavailable(Some(prev_fans.native_stage), now_ns);
                }
            }
        }

        let gpu = if !demand.needs_gpu() {
            GpuTelemetry::default()
        } else {
            self.sample_gpu_telemetry(demand, now_ns)
        };

        let battery = if demand.needs_battery() {
            if let Some(reader) = self.subsystems.battery_power_reader.as_mut() {
                reader.read().to_telemetry(now_ns)
            } else {
                BatteryTelemetry {
                    power_source,
                    ..BatteryTelemetry::default()
                }
            }
        } else {
            BatteryTelemetry {
                power_source,
                ..BatteryTelemetry::default()
            }
        };

        let seq = self.baselines.next_internal_req_id.saturating_add(1);
        self.baselines.next_internal_req_id = seq;
        TelemetrySnapshot {
            sequence: seq,
            captured_at_ns: now_ns,
            cpu,
            gpu,
            fans,
            battery,
        }
    }

    fn battery_calibration_capability(&mut self) -> ContractBatteryCalibrationCapability {
        if self.subsystems.battery_service.is_none() {
            return ContractBatteryCalibrationCapability {
                capability: RuntimeCapabilityDescriptor::unavailable(
                    false,
                    false,
                    Some("BatteryControl service unavailable.".to_string()),
                ),
                state: BatteryCalibrationState::Unsupported,
                requires_ac: true,
            };
        }
        let wmi_permit = match self.wmi_lane.acquire(self.config.clock.as_ref()) {
            Ok(permit) => permit,
            Err(err) => {
                return ContractBatteryCalibrationCapability {
                    capability: RuntimeCapabilityDescriptor::temporarily_inaccessible(
                        false,
                        self.config.battery_calibration_write_qualified,
                        Some(err.to_string()),
                        false,
                    ),
                    state: BatteryCalibrationState::Unsupported,
                    requires_ac: true,
                };
            }
        };
        let svc = self
            .subsystems
            .battery_service
            .as_ref()
            .expect("checked above");
        let (reading, mut cap) =
            svc.calibration_capability(self.config.battery_calibration_write_qualified);
        if reading.state == BatteryHealthControlState::TemporarilyInaccessible {
            wmi_permit.complete_err(self.monotonic_ms());
        } else {
            wmi_permit.complete_ok(self.monotonic_ms());
        }
        if cap.runtime_state == preysense_contracts::RuntimeCapabilityState::Available
            && cap.is_calibration_write_qualified
            && self.power_source() != PowerSourceKind::Ac
        {
            cap.runtime_state =
                preysense_contracts::RuntimeCapabilityState::TemporarilyInaccessible;
            cap.reason = "Connect AC power before starting battery calibration.".to_string();
        }
        cap.to_contract(reading.state)
    }

    fn set_battery_calibration(
        &mut self,
        start: bool,
    ) -> Result<BatteryCalibrationState, HardwareBackendError> {
        let Some(svc) = self.subsystems.battery_service.clone() else {
            return Err(HardwareBackendError::Unsupported(
                "BatteryControl service unavailable.".to_string(),
            ));
        };
        if start {
            if self.power_source() == PowerSourceKind::Battery {
                return Err(HardwareBackendError::TemporarilyUnavailable(
                    "Connect AC power before starting battery calibration.".to_string(),
                ));
            }
            let wmi_permit = self.wmi_lane.acquire(self.config.clock.as_ref())?;
            let power_reading = self
                .subsystems
                .battery_power_reader
                .as_mut()
                .map(BatteryPowerReader::read);
            let res = svc.try_start_calibration(
                power_reading.as_ref(),
                self.config.battery_calibration_write_qualified,
            );
            if res.started {
                wmi_permit.complete_ok(self.monotonic_ms());
                return Ok(BatteryCalibrationState::Active);
            }
            if !res.capability.has_battery_control_wmi_class {
                wmi_permit.complete_ok(self.monotonic_ms());
                return Err(HardwareBackendError::Unsupported(res.message));
            }
            if res.capability.runtime_state
                == preysense_contracts::RuntimeCapabilityState::TemporarilyInaccessible
            {
                wmi_permit.complete_err(self.monotonic_ms());
                return Err(HardwareBackendError::TemporarilyUnavailable(res.message));
            }
            if !res.capability.is_calibration_write_qualified {
                wmi_permit.complete_ok(self.monotonic_ms());
                return Err(HardwareBackendError::Unsupported(res.message));
            }
            if res
                .reading
                .as_ref()
                .is_some_and(|r| r.state == BatteryHealthControlState::Calibration)
            {
                wmi_permit.complete_ok(self.monotonic_ms());
                return Ok(BatteryCalibrationState::Active);
            }
            if res.message.contains("AC power") {
                wmi_permit.complete_ok(self.monotonic_ms());
                return Err(HardwareBackendError::TemporarilyUnavailable(res.message));
            }
            if res.message.contains("No battery") {
                wmi_permit.complete_ok(self.monotonic_ms());
                return Err(HardwareBackendError::Unsupported(res.message));
            }
            wmi_permit.complete_err(self.monotonic_ms());
            Err(HardwareBackendError::Failed(res.message))
        } else {
            let wmi_permit = self.wmi_lane.acquire(self.config.clock.as_ref())?;
            let res = svc.try_stop_calibration();
            if res.started {
                wmi_permit.complete_ok(self.monotonic_ms());
                return Ok(BatteryCalibrationState::Idle);
            }
            if !res.capability.has_battery_control_wmi_class {
                wmi_permit.complete_ok(self.monotonic_ms());
                return Err(HardwareBackendError::Unsupported(res.message));
            }
            if res
                .reading
                .as_ref()
                .is_some_and(|r| r.state != BatteryHealthControlState::Calibration)
            {
                wmi_permit.complete_ok(self.monotonic_ms());
                return Ok(BatteryCalibrationState::Idle);
            }
            wmi_permit.complete_err(self.monotonic_ms());
            Err(HardwareBackendError::Failed(res.message))
        }
    }

    fn shutdown_and_restore(&mut self) -> Result<(), HardwareBackendError> {
        if self.baselines.shutdown_done {
            return Ok(());
        }
        self.baselines.shutdown_done = true;
        let mut errors: Vec<String> = Vec::new();

        // 1. Restore fans only when this session mutated fan state or owns a native EC table.
        let fans_dirty = self.subsystems.fan_coordinator.is_native_ec_table_applied()
            || self
                .subsystems
                .fan_adapter
                .as_ref()
                .is_some_and(|a| a.has_owned_table())
            || self.baselines.direct_ec_boost_applied
            || matches!(
                self.baselines.last_fan_mode,
                Some(FanControlMode::Max | FanControlMode::Custom)
            );
        if fans_dirty && let Err(e) = self.restore_factory_fans() {
            errors.push(format!("fans: {e}"));
        }

        // 2. Restore modified CPU power limits & PROCHOT offset without starting a stopped driver.
        if let Some(driver) = self.active_driver() {
            if let Some(orig_msr) = self.baselines.cpu_msr_610.take()
                && !CpuPowerLimitController::rollback_msr_verified(driver.as_ref(), orig_msr)
            {
                errors.push("cpu_msr_610: rollback did not verify".to_string());
            }
            if let Some((base, r1, r2)) = self.baselines.cpu_mmio_regs.take()
                && !CpuPowerLimitController::rollback_mmio_verified(driver.as_ref(), base, r1, r2)
            {
                errors.push("cpu_mmio: rollback did not verify".to_string());
            }
            if let Some(orig_prochot) = self.baselines.cpu_prochot_msr_1a2.take() {
                let wrote = driver.write_msr(MSR_TEMPERATURE_TARGET, orig_prochot);
                let verified =
                    wrote && driver.read_msr(MSR_TEMPERATURE_TARGET) == Some(orig_prochot);
                if !verified {
                    errors.push("cpu_prochot: rollback did not verify".to_string());
                }
            }
        }

        // 3. Release owned GPU power cap ONLY when passively confirmed awake in D0.
        if let Some(owned) = self.baselines.owned_gpu_cap.take() {
            let (allowed, _) = self.subsystems.power_gate.can_query_nvidia(false);
            if !allowed {
                errors.push(
                    "gpu_power_cap: dGPU not in D0; owned runtime cap was not released without waking GPU"
                        .to_string(),
                );
            } else if let Some(cap) = &self.subsystems.gpu_power_cap
                && let Err(e) = cap.release(Some(&owned), false)
            {
                errors.push(format!("gpu_power_cap: {e}"));
            }
        }

        // 4. Release NVML / NVAPI thermal handles and stop lighting engine.
        self.release_gpu_resources_for_sleep();
        self.subsystems.lighting.stop();
        self.subsystems.scheduler.request_shutdown();

        // 5. Close driver handle and stop SCM service ONLY if PreySenseOwned (never ExternalAttached).
        self.baselines.verified_eram_base = None;
        self.subsystems.driver_factory = None;
        let driver_to_shutdown = self.subsystems.driver.take();
        self.sync_shared_driver();
        if let Some(driver) = driver_to_shutdown
            && let Err(e) = driver.shutdown()
        {
            errors.push(format!("driver: {e}"));
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(HardwareBackendError::PartialFailure(errors.join("; ")))
        }
    }
}

impl ProductionHardwareBackend {
    fn sample_gpu_telemetry(&mut self, demand: TelemetryDemand, now_ns: u64) -> GpuTelemetry {
        let Ok(gpu_permit) = self.acquire_transport(TransportDomain::Gpu) else {
            return match self.baselines.last_valid_gpu.as_ref() {
                Some(prev) => GpuTelemetry {
                    supply: prev.supply,
                    temp_celsius: stale_or_unavailable(Some(prev.temp_celsius), now_ns),
                    power_watts: stale_or_unavailable(Some(prev.power_watts), now_ns),
                    usage_percent: stale_or_unavailable(Some(prev.usage_percent), now_ns),
                    core_clock_mhz: stale_or_unavailable(Some(prev.core_clock_mhz), now_ns),
                    mem_clock_mhz: stale_or_unavailable(Some(prev.mem_clock_mhz), now_ns),
                },
                None => GpuTelemetry {
                    supply: GpuSensorSupply::Unavailable,
                    temp_celsius: TelemetrySample::unavailable(now_ns),
                    power_watts: TelemetrySample::unavailable(now_ns),
                    usage_percent: TelemetrySample::unavailable(now_ns),
                    core_clock_mhz: TelemetrySample::unavailable(now_ns),
                    mem_clock_mhz: TelemetrySample::unavailable(now_ns),
                },
            };
        };
        let Some(_lease) = self
            .subsystems
            .hardware_gate
            .try_enter_telemetry(Duration::ZERO)
        else {
            gpu_permit.complete_ok(self.monotonic_ms());
            return GpuTelemetry {
                supply: GpuSensorSupply::IdleSuppressed,
                temp_celsius: TelemetrySample::unavailable(now_ns),
                power_watts: TelemetrySample::unavailable(now_ns),
                usage_percent: TelemetrySample::unavailable(now_ns),
                core_clock_mhz: TelemetrySample::unavailable(now_ns),
                mem_clock_mhz: TelemetrySample::unavailable(now_ns),
            };
        };

        // Passive CM_POWER_DATA check BEFORE any NVML/NVAPI call.
        let (allowed, state) = self.subsystems.power_gate.can_query_nvidia(false);
        if !allowed {
            if let Some(nvml) = &self.subsystems.nvml {
                nvml.force_shutdown();
            }
            if let Some(nvapi) = &self.subsystems.nvapi_thermal {
                nvapi.reset();
            }
            self.baselines.last_nvapi_thermal = NvapiThermalReading::default();
            let supply = if state.is_some() {
                GpuSensorSupply::ConfirmedAsleep
            } else {
                GpuSensorSupply::Unavailable
            };
            gpu_permit.complete_ok(self.monotonic_ms());
            return GpuTelemetry {
                supply,
                temp_celsius: TelemetrySample::unavailable(now_ns),
                power_watts: TelemetrySample::unavailable(now_ns),
                usage_percent: TelemetrySample::unavailable(now_ns),
                core_clock_mhz: TelemetrySample::unavailable(now_ns),
                mem_clock_mhz: TelemetrySample::unavailable(now_ns),
            };
        }

        debug_assert_eq!(state, Some(POWER_DEVICE_D0));

        let mut out = GpuTelemetry {
            supply: GpuSensorSupply::Unavailable,
            temp_celsius: TelemetrySample::unavailable(now_ns),
            power_watts: TelemetrySample::unavailable(now_ns),
            usage_percent: TelemetrySample::unavailable(now_ns),
            core_clock_mhz: TelemetrySample::unavailable(now_ns),
            mem_clock_mhz: TelemetrySample::unavailable(now_ns),
        };

        if let Some(nvml) = &self.subsystems.nvml
            && let Some(lease) = nvml.acquire_if_awake(&self.subsystems.power_gate, false)
            && let Some(sample) = lease.sample_telemetry(0)
        {
            out.supply = GpuSensorSupply::Available;
            if let Some(t) = sample.temp_celsius {
                out.temp_celsius = TelemetrySample::fresh(t, now_ns);
            }
            if let Some(w) = sample.power_watts {
                out.power_watts = TelemetrySample::fresh(w, now_ns);
            }
            if let Some(u) = sample.utilization_percent {
                out.usage_percent = TelemetrySample::fresh(u as f32, now_ns);
            }
            if let Some(c) = sample.graphics_clock_mhz.filter(|&v| v >= 0) {
                out.core_clock_mhz = TelemetrySample::fresh(c as u32, now_ns);
            }
            if let Some(m) = sample.memory_clock_mhz.filter(|&v| v >= 0) {
                out.mem_clock_mhz = TelemetrySample::fresh(m as u32, now_ns);
            }
        }

        if (demand.contains(TelemetryDemand::METRICS_WINDOW)
            || demand.contains(TelemetryDemand::OVERLAY))
            && let Some(nvapi) = &self.subsystems.nvapi_thermal
        {
            self.baselines.last_nvapi_thermal =
                nvapi.read_temperatures_gated(&self.subsystems.power_gate, false, None, true, true);
        }

        if out.supply == GpuSensorSupply::Available {
            self.baselines.last_valid_gpu = Some(out.clone());
        }
        gpu_permit.complete_ok(self.monotonic_ms());
        out
    }
}

struct DynFanAdapterRef<'a>(&'a mut (dyn FanHardwareAdapter + 'static));

impl FanHardwareAdapter for DynFanAdapterRef<'_> {
    fn family(&self) -> crate::fans::types::FanFamilyId {
        self.0.family()
    }
    fn has_owned_table(&self) -> bool {
        self.0.has_owned_table()
    }
    fn requires_resume_ownership_proof(&self) -> bool {
        self.0.requires_resume_ownership_proof()
    }
    fn try_read_live_factory_table(
        &mut self,
        wmi_mode: u8,
        variant_bit: i32,
    ) -> Result<crate::fans::types::FactoryFanTable, String> {
        self.0.try_read_live_factory_table(wmi_mode, variant_bit)
    }
    fn try_verify_factory_table(&mut self, wmi_mode: u8, variant_bit: i32) -> Result<(), String> {
        self.0.try_verify_factory_table(wmi_mode, variant_bit)
    }
    fn try_apply_table(&mut self, wmi_mode: u8, table132: &[u8]) -> Result<(), String> {
        self.0.try_apply_table(wmi_mode, table132)
    }
    fn try_restore_factory_table(&mut self, wmi_mode: u8, variant_bit: i32) -> Result<(), String> {
        self.0.try_restore_factory_table(wmi_mode, variant_bit)
    }
    fn try_encode_firmware_profile(
        &self,
        profile: &FanCurveProfile,
        factory: &crate::fans::types::FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        self.0.try_encode_firmware_profile(profile, factory)
    }
    fn verify_owned_table_after_resume(
        &mut self,
        wmi_mode: u8,
        variant_bit: i32,
        expected_owned_table132: &[u8],
    ) -> bool {
        self.0
            .verify_owned_table_after_resume(wmi_mode, variant_bit, expected_owned_table132)
    }
}

struct ProchotStepHandler<'a> {
    driver: &'a DriverBackend,
    masks: IntelTccTempMasks,
    orig_raw: u64,
    desired_raw: u64,
    target_offset: i32,
    captured: u64,
}

impl TransactionStepHandler for &mut ProchotStepHandler<'_> {
    fn capture_baseline(&mut self) -> Result<(), String> {
        self.captured = self.orig_raw;
        Ok(())
    }

    fn apply(&mut self) -> Result<(), String> {
        if self
            .driver
            .write_msr(MSR_TEMPERATURE_TARGET, self.desired_raw)
        {
            Ok(())
        } else {
            Err("MSR_TEMPERATURE_TARGET write failed.".to_string())
        }
    }

    fn verify_readback(&mut self) -> Result<Option<String>, String> {
        let rb = CpuProchotReadback::read(self.driver, Some(self.masks))
            .ok_or_else(|| "PROCHOT readback unavailable.".to_string())?;
        if rb.offset_celsius == self.target_offset {
            Ok(Some(format!(
                "offset={}°C activation={}°C",
                rb.offset_celsius,
                rb.activation_temperature_celsius()
            )))
        } else {
            Err(format!(
                "expected offset {}°C, got {}°C",
                self.target_offset, rb.offset_celsius
            ))
        }
    }

    fn recover(&mut self, _kind: StepRecoveryKind) -> Result<(), String> {
        if self.driver.write_msr(MSR_TEMPERATURE_TARGET, self.captured)
            && self.driver.read_msr(MSR_TEMPERATURE_TARGET) == Some(self.captured)
        {
            Ok(())
        } else {
            Err("Failed to verify PROCHOT rollback.".to_string())
        }
    }
}

fn demand_to_metrics(demand: TelemetryDemand) -> TelemetryMetrics {
    let mut m = TelemetryMetrics::NONE;
    if demand.contains(TelemetryDemand::MAIN_WINDOW) {
        m = m.union(TelemetryMetrics::MAIN_WINDOW_METRICS);
    }
    if demand.contains(TelemetryDemand::OVERLAY) {
        m = m
            .union(TelemetryMetrics::TEMPERATURES)
            .union(TelemetryMetrics::CPU_POWER)
            .union(TelemetryMetrics::CPU_USAGE)
            .union(TelemetryMetrics::GPU_POWER);
    }
    if demand.contains(TelemetryDemand::FAN_CONTROLLER) {
        m = m
            .union(TelemetryMetrics::TEMPERATURES)
            .union(TelemetryMetrics::CPU_POWER)
            .union(TelemetryMetrics::CPU_THROTTLE_REASONS);
    }
    if demand.contains(TelemetryDemand::FAN_WINDOW) {
        m = m
            .union(TelemetryMetrics::TEMPERATURES)
            .union(TelemetryMetrics::CPU_FAN_RPM)
            .union(TelemetryMetrics::GPU_FAN_RPM);
    }
    if demand.contains(TelemetryDemand::METRICS_WINDOW) {
        m = m
            .union(TelemetryMetrics::METRICS_WINDOW_METRICS)
            .union(TelemetryMetrics::CPU_USAGE);
    }
    if demand.contains(TelemetryDemand::BATTERY_WINDOW) {
        m = m.union(TelemetryMetrics::BATTERY_POWER);
    }
    m
}

fn map_driver_inlet_to_core_inlet(
    inlet: preysense_driver::eram::EcPowerInletTelemetry,
) -> CoreInletTelemetry {
    let kind = match inlet.inlet {
        preysense_driver::eram::PowerInletKind::Unknown => CoreInletKind::Unknown,
        preysense_driver::eram::PowerInletKind::Battery => CoreInletKind::Battery,
        preysense_driver::eram::PowerInletKind::Barrel => CoreInletKind::Barrel,
        preysense_driver::eram::PowerInletKind::UsbCPd => CoreInletKind::UsbCPd,
    };
    CoreInletTelemetry {
        supported: inlet.supported,
        inlet: kind,
        source_mirror_matches: inlet.source_mirror_matches,
        negotiated_watts: inlet.contract.negotiated_watts,
    }
}

fn ensure_wmi_in(
    subsystems: &mut RuntimeSubsystems,
) -> Result<&mut Box<dyn SendWmiSession>, HardwareBackendError> {
    if subsystems.wmi_session.is_none() {
        let Some(factory) = subsystems.wmi_session_factory.as_mut() else {
            return Err(HardwareBackendError::Unsupported(
                "WMI session backend is not configured.".to_string(),
            ));
        };
        let session = factory().map_err(HardwareBackendError::TemporarilyUnavailable)?;
        subsystems.wmi_session = Some(session);
    }
    subsystems
        .wmi_session
        .as_mut()
        .ok_or_else(|| HardwareBackendError::Unsupported("WMI session unavailable.".into()))
}

fn acquire_transport_in(
    tracker: &TransportHealthTracker,
    clock: &dyn Clock,
    domain: TransportDomain,
) -> Result<TransportPermit, HardwareBackendError> {
    let now_ms = clock.monotonic_nanos() / 1_000_000;
    tracker
        .try_acquire(domain, now_ms)
        .map_err(|err| match err {
            TransportAcquireError::BusyInFlight {
                elapsed_ms,
                stalled,
            } => HardwareBackendError::TemporarilyUnavailable(format!(
                "{} transport is busy ({elapsed_ms} ms; stalled={stalled}).",
                domain.as_str()
            )),
            TransportAcquireError::Unavailable => HardwareBackendError::Unsupported(format!(
                "{} transport is unavailable.",
                domain.as_str()
            )),
        })
}

fn stale_or_unavailable<T: Copy>(
    prev: Option<TelemetrySample<T>>,
    now_ns: u64,
) -> TelemetrySample<T> {
    match prev {
        Some(sample) if sample.value.is_some() => TelemetrySample {
            value: sample.value,
            timestamp_ns: sample.timestamp_ns,
            freshness: TelemetryFreshness::Stale,
        },
        _ => TelemetrySample::unavailable(now_ns),
    }
}

#[allow(clippy::too_many_arguments)]
fn exec_wmi_checked(
    subsystems: &mut RuntimeSubsystems,
    wmi_lane: &WmiLane,
    clock: &dyn Clock,
    object_path: &str,
    method: &str,
    input_name: &str,
    input_val: u64,
    output_name: &str,
    label: &str,
) -> Result<u64, HardwareBackendError> {
    let permit = wmi_lane.acquire(clock)?;
    let wmi = match ensure_wmi_in(subsystems) {
        Ok(w) => w,
        Err(e) => {
            permit.complete_err(clock.monotonic_nanos() / 1_000_000);
            return Err(e);
        }
    };
    let out = match wmi.exec_method(
        object_path,
        method,
        &[(input_name, WmiValue::U64(input_val))],
    ) {
        Ok(o) => o,
        Err(e) => {
            return Err(permit.failed(e, clock.monotonic_nanos() / 1_000_000));
        }
    };
    let Some(val) = out.get_u64(output_name) else {
        permit.complete_err(clock.monotonic_nanos() / 1_000_000);
        return Err(HardwareBackendError::Failed(format!(
            "{label} {method} returned no {output_name}."
        )));
    };
    if (val & 0xFF) != 0 {
        permit.complete_err(clock.monotonic_nanos() / 1_000_000);
        return Err(HardwareBackendError::Failed(format!(
            "{label} {method}(0x{input_val:X}) returned non-zero status 0x{:02X}.",
            val & 0xFF
        )));
    }
    permit.complete_ok(clock.monotonic_nanos() / 1_000_000);
    Ok(val)
}

const fn gpu_mode_tile_name(tile: GpuModeTile) -> &'static str {
    match tile {
        GpuModeTile::Auto => "Auto",
        GpuModeTile::Optimus => "Optimus",
        GpuModeTile::Dgpu => "Dgpu",
        GpuModeTile::IgpuOnly => "IgpuOnly",
        GpuModeTile::DgpuOnly => "DgpuOnly",
    }
}

const fn gpu_mux_mode_name(mux: GpuMuxMode) -> &'static str {
    match mux {
        GpuMuxMode::Optimus => "Optimus",
        GpuMuxMode::Discrete => "Discrete",
        GpuMuxMode::Automatic => "Automatic",
    }
}

/// Complete Phase 1b runtime owning `HardwareCoordinator<ProductionHardwareBackend>` and
/// routing all `HardwareCommand` variants (including the 7 extended commands pending direct
/// `HardwareBackend` trait expansion in `orchestrator.rs`).
pub struct HardwareRuntime {
    coordinator: HardwareCoordinator<ProductionHardwareBackend>,
    event_tx: SyncSender<HardwareEvent>,
}

impl fmt::Debug for HardwareRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HardwareRuntime")
            .field("coordinator", &self.coordinator)
            .finish_non_exhaustive()
    }
}

impl HardwareRuntime {
    pub fn new(
        coordinator: HardwareCoordinator<ProductionHardwareBackend>,
        event_tx: SyncSender<HardwareEvent>,
    ) -> Self {
        Self {
            coordinator,
            event_tx,
        }
    }

    pub fn coordinator(&self) -> &HardwareCoordinator<ProductionHardwareBackend> {
        &self.coordinator
    }

    pub fn coordinator_mut(&mut self) -> &mut HardwareCoordinator<ProductionHardwareBackend> {
        &mut self.coordinator
    }

    pub fn transport_health(&self) -> &TransportHealthTracker {
        self.coordinator.backend().transport_health()
    }

    fn finish_extended_result(
        &mut self,
        mut res: CommandResult<serde_json::Value>,
    ) -> CommandResult<serde_json::Value> {
        if matches!(
            res.outcome,
            CommandOutcome::Applied | CommandOutcome::PartialFailure
        ) {
            res.state_generation = self.coordinator.bump_generation();
        }
        let _ = self
            .event_tx
            .try_send(HardwareEvent::CommandFinished(res.clone()));
        res
    }

    /// Executes any [`HardwareCommand`] envelope end-to-end through the coordinator's
    /// authoritative generation check and Phase 1b subsystem handlers.
    pub fn handle_command(&mut self, env: CommandEnvelope) -> CommandResult<serde_json::Value> {
        if let Some(expected) = env.expected_generation
            && expected != self.coordinator.state().generation
        {
            let res = CommandResult::rejected(
                env.request_id,
                self.coordinator.state().generation,
                format!(
                    "stale state generation: expected {}, current {}",
                    expected.0,
                    self.coordinator.state().generation.0
                ),
            );
            let _ = self
                .event_tx
                .try_send(HardwareEvent::CommandFinished(res.clone()));
            return res;
        }

        let current_gen = self.coordinator.state().generation;
        match env.command {
            HardwareCommand::SetPowerMode(mode)
                if self.coordinator.backend().power_source() == PowerSourceKind::Battery
                    && mode.requires_ac() =>
            {
                let res = CommandResult::temp_unavailable(
                    env.request_id,
                    current_gen,
                    format!("Power mode {mode:?} requires AC power."),
                );
                let _ = self
                    .event_tx
                    .try_send(HardwareEvent::CommandFinished(res.clone()));
                res
            }
            HardwareCommand::Fan(FanCommand::SetMode(mode))
                if matches!(mode, FanControlMode::Auto | FanControlMode::Max) && {
                    let b = self.coordinator.backend();
                    b.subsystems().fan_coordinator.is_native_ec_table_applied()
                        || b.subsystems()
                            .fan_adapter
                            .as_ref()
                            .is_some_and(|a| a.has_owned_table())
                        || b.baselines.direct_ec_boost_applied
                } =>
            {
                let res = match self.coordinator.backend_mut().set_fan_mode(mode) {
                    Ok(actual) => CommandResult::applied(
                        env.request_id,
                        current_gen,
                        Some(serde_json::to_value(actual).unwrap_or_default()),
                    ),
                    Err(e) => backend_err_to_result(env.request_id, current_gen, e),
                };
                self.finish_extended_result(res)
            }
            HardwareCommand::CyclePowerMode => {
                if self
                    .coordinator
                    .backend()
                    .subsystems()
                    .wmi_session
                    .is_some()
                    || self
                        .coordinator
                        .backend()
                        .subsystems()
                        .wmi_session_factory
                        .is_some()
                {
                    let _ = self.coordinator.backend_mut().probe_supported_power_modes();
                }
                self.coordinator.handle_command(env)
            }
            HardwareCommand::UpdateTelemetryDemand(demand) => {
                let res = self.coordinator.handle_command(env);
                self.coordinator
                    .backend_mut()
                    .update_telemetry_demand(demand);
                res
            }
            HardwareCommand::SetCpuPowerLimits {
                pl1_watts,
                pl2_watts,
                tau_seconds,
            } => {
                let res = self.coordinator.backend_mut().set_cpu_power_limits(
                    env.request_id,
                    current_gen,
                    pl1_watts,
                    pl2_watts,
                    tau_seconds,
                );
                self.finish_extended_result(res)
            }
            HardwareCommand::SetCpuThermalLimit {
                enabled,
                target_celsius,
            } => {
                let res = self.coordinator.backend_mut().set_cpu_thermal_limit(
                    env.request_id,
                    current_gen,
                    enabled,
                    target_celsius,
                );
                self.finish_extended_result(res)
            }
            HardwareCommand::SetAdapterPowerLimitWatts(watts) => {
                let res = self
                    .coordinator
                    .backend_mut()
                    .set_adapter_power_limit_watts(env.request_id, current_gen, watts);
                self.finish_extended_result(res)
            }
            HardwareCommand::SetGpuModeTile(tile) => {
                let res = self.coordinator.backend_mut().set_gpu_mode_tile(
                    env.request_id,
                    current_gen,
                    tile,
                );
                self.finish_extended_result(res)
            }
            HardwareCommand::SetGpuPowerCapWatts(watts) => {
                let res = self.coordinator.backend_mut().set_gpu_power_cap_watts(
                    env.request_id,
                    current_gen,
                    watts,
                );
                self.finish_extended_result(res)
            }
            HardwareCommand::SetLcdOverdrive(enabled) => {
                let res = self.coordinator.backend_mut().set_lcd_overdrive(
                    env.request_id,
                    current_gen,
                    enabled,
                );
                self.finish_extended_result(res)
            }
            HardwareCommand::SetDisplayRefreshHz {
                display_id,
                refresh_hz,
            } => {
                let res = self.coordinator.backend_mut().set_display_refresh_hz(
                    env.request_id,
                    current_gen,
                    &display_id,
                    refresh_hz,
                    DisplayWritePurpose::Manual,
                );
                self.finish_extended_result(res)
            }
            _ => self.coordinator.handle_command(env),
        }
    }

    /// Applies an automatic refresh-rate change (e.g., AC/battery or DDS restoration),
    /// strictly restricted to the verified built-in panel.
    pub fn set_auto_display_refresh_hz(
        &mut self,
        request_id: RequestId,
        display_id: &str,
        refresh_hz: u32,
        purpose: DisplayWritePurpose,
    ) -> CommandResult<serde_json::Value> {
        let generation = self.coordinator.state().generation;
        let res = self
            .coordinator
            .backend_mut()
            .set_display_refresh_hz(request_id, generation, display_id, refresh_hz, purpose);
        self.finish_extended_result(res)
    }

    pub fn poll_telemetry_if_demanded(&mut self) -> Option<TelemetrySnapshot> {
        self.coordinator.poll_telemetry_if_demanded()
    }

    pub fn notify_power_source(&mut self, source: PowerSourceKind) -> Option<PowerMode> {
        let _ = self
            .event_tx
            .try_send(HardwareEvent::PowerSourceChanged { source });
        self.coordinator.backend_mut().notify_power_source(source)
    }

    pub fn notify_suspend(&mut self) {
        self.coordinator.backend_mut().notify_suspend();
    }

    pub fn notify_resume(&mut self) -> Result<(), String> {
        self.coordinator.backend_mut().notify_resume()
    }

    pub fn tick_lighting(&mut self, now_ms: u64) -> Option<EngineTickOutcome> {
        self.coordinator.backend_mut().tick_lighting(now_ms)
    }

    pub fn read_boot_animation_and_sound(&mut self) -> Result<bool, HardwareBackendError> {
        self.coordinator
            .backend_mut()
            .read_boot_animation_and_sound()
    }

    pub fn set_boot_animation_and_sound(
        &mut self,
        enabled: bool,
    ) -> Result<bool, HardwareBackendError> {
        self.coordinator
            .backend_mut()
            .set_boot_animation_and_sound(enabled)
    }

    pub fn read_usb_power_off_charging_cutoff(&mut self) -> Result<u8, HardwareBackendError> {
        self.coordinator
            .backend_mut()
            .read_usb_power_off_charging_cutoff()
    }

    pub fn set_usb_power_off_charging_cutoff(
        &mut self,
        percent: u8,
    ) -> Result<u8, HardwareBackendError> {
        self.coordinator
            .backend_mut()
            .set_usb_power_off_charging_cutoff(percent)
    }

    pub fn set_battery_charge_limit(
        &mut self,
        enabled: bool,
    ) -> Result<bool, HardwareBackendError> {
        self.coordinator
            .backend_mut()
            .set_battery_charge_limit(enabled)
    }

    /// Queries live `BatteryControl` calibration support on demand (never during tray idle).
    pub fn battery_calibration_status(
        &self,
    ) -> Option<(u8, preysense_contracts::RuntimeCapabilityState)> {
        self.coordinator.backend().battery_calibration_status()
    }

    pub fn shutdown_and_restore(&mut self) -> Result<(), HardwareBackendError> {
        self.coordinator.shutdown_and_restore()
    }
}

/// Factory constructing strictly lazy [`HardwareRuntime`] instances.
#[derive(Debug, Default)]
pub struct HardwareRuntimeFactory;

impl HardwareRuntimeFactory {
    /// Opens a production runtime strictly lazily using OS subsystem factories.
    /// Guarantees zero hardware probes, driver opens, WMI queries, HID opens,
    /// lighting resource allocations, or dGPU wakes during tray-only startup.
    pub fn open_production_lazy(
        config: HardwareRuntimeConfig,
    ) -> (HardwareRuntime, std::sync::mpsc::Receiver<HardwareEvent>) {
        let subsystems = RuntimeSubsystems::production_lazy(&config);
        Self::open_with_subsystems(config, subsystems)
    }

    /// Opens a runtime over injected subsystems (used by tests and custom hosts).
    pub fn open_with_subsystems(
        config: HardwareRuntimeConfig,
        subsystems: RuntimeSubsystems,
    ) -> (HardwareRuntime, std::sync::mpsc::Receiver<HardwareEvent>) {
        let clock = Arc::clone(&config.clock);
        let backend = ProductionHardwareBackend::new(config, subsystems);
        let (event_tx, event_rx) = std::sync::mpsc::sync_channel(DEFAULT_EVENT_QUEUE_CAPACITY);
        let coordinator = HardwareCoordinator::new(backend, clock, event_tx.clone());
        (HardwareRuntime::new(coordinator, event_tx), event_rx)
    }
}

/// Convenience entry point for strictly lazy tray-only startup.
pub fn open_production_runtime_lazy(
    config: HardwareRuntimeConfig,
) -> (HardwareRuntime, std::sync::mpsc::Receiver<HardwareEvent>) {
    HardwareRuntimeFactory::open_production_lazy(config)
}

/// Helper re-export keeping `preysense_driver::eram::AcerErm4Table` wired into runtime checks.
pub fn verify_erm4_predator_signature(
    backend: &mut ProductionHardwareBackend,
    base_address: u64,
) -> Option<bool> {
    let driver = backend.active_driver()?;
    let mut table = AcerErm4Table::new();
    table.set_base(base_address);
    let ok = AcerErm4Table::has_predator_signature(driver.as_ref(), table.base());
    backend.erm4_table.set_base(base_address);
    Some(ok)
}

/// Helper checking `RuntimeTransport` + `RuntimeRecovery` types remain cleanly constructible
/// for downstream NVPCF wiring.
pub fn build_gpu_power_cap(
    transport: Arc<dyn RuntimeTransport>,
    recovery: Arc<dyn RuntimeRecovery>,
    clock: Arc<dyn Clock>,
    pcf_driver_status: Box<dyn Fn() -> String + Send + Sync>,
) -> GpuPowerCap {
    GpuPowerCap::new(transport, recovery, clock, pcf_driver_status)
}

#[cfg(test)]
mod wmi_worker_tests {
    use super::*;
    use preysense_contracts::{FakeClock, TransportHealthState};
    use preysense_gpu::power_gate::{FakePowerStateProvider, POWER_DEVICE_D3};
    use preysense_platform::wmi::MockWmiSession;
    use std::time::Instant;

    #[test]
    fn blocked_initialization_is_bounded_and_does_not_spawn_a_replacement() {
        let (release, blocked) = mpsc::channel::<()>();
        let mut proxy = ThreadedMtaWmiSession::with_factory(wmi_defs::NAMESPACE, move || {
            let _ = blocked.recv_timeout(Duration::from_secs(3));
            Ok(MockWmiSession::default())
        });
        proxy.timeout = Duration::from_millis(50);
        let start = Instant::now();
        for _ in 0..2 {
            assert!(matches!(
                proxy.get_object("a"),
                Err(WmiError::Stalled { .. })
            ));
        }
        drop(proxy);
        assert!(start.elapsed() < Duration::from_secs(1));
        drop(release);
    }

    struct BlockedProvider {
        requests: SyncSender<()>,
        blocked: Receiver<()>,
    }

    impl Drop for BlockedProvider {
        fn drop(&mut self) {
            let _ = self.blocked.recv_timeout(Duration::from_secs(3));
        }
    }

    impl WmiSession for BlockedProvider {
        fn namespace(&self) -> &str {
            wmi_defs::NAMESPACE
        }

        fn get_object(&mut self, _: &str) -> Result<WmiObject, WmiError> {
            Ok(WmiObject::default())
        }

        fn exec_query(&mut self, _: &str) -> Result<Vec<WmiObject>, WmiError> {
            unreachable!("test uses an explicitly bound path")
        }

        fn exec_method(
            &mut self,
            _: &str,
            _: &str,
            _: &[(&str, WmiValue)],
        ) -> Result<WmiObject, WmiError> {
            self.requests.try_send(()).unwrap();
            let _ = self.blocked.recv_timeout(Duration::from_secs(3));
            Ok(WmiObject::default())
        }
    }

    #[test]
    fn blocked_provider_teardown_cannot_hold_up_shutdown() {
        let (release, blocked) = mpsc::channel();
        let (requests, _) = mpsc::sync_channel(1);
        let mut proxy = ThreadedMtaWmiSession::with_factory(wmi_defs::NAMESPACE, move || {
            Ok(BlockedProvider { requests, blocked })
        });
        proxy.get_object("warmup").unwrap();
        let start = Instant::now();
        drop(proxy);
        assert!(start.elapsed() < Duration::from_secs(1));
        drop(release);
    }

    #[test]
    fn blocked_method_retains_wmi_permit_rejects_competitors_and_detaches_on_drop() {
        let (release, blocked) = mpsc::channel();
        let (requests, seen) = mpsc::sync_channel(2);
        let mut proxy = ThreadedMtaWmiSession::with_factory(wmi_defs::NAMESPACE, move || {
            Ok(BlockedProvider { requests, blocked })
        });
        proxy.get_object("warmup").unwrap();
        proxy.timeout = Duration::from_millis(100);
        let clock = Arc::new(FakeClock::default());
        let mut cfg = HardwareRuntimeConfig::new("test", clock.clone());
        cfg.wmi_gaming_object_path = "AcerGamingFunction.InstanceName='test'".into();
        let mut sub = RuntimeSubsystems::with_providers(
            clock,
            Arc::new(FakePowerStateProvider::with_power_state(Some(
                POWER_DEVICE_D3,
            ))),
            Arc::new(|| PowerSourceKind::Ac),
        );
        sub.wmi_session = Some(Box::new(proxy));
        let mut backend = ProductionHardwareBackend::new(cfg, sub);
        let tracker = backend.transport_health().clone();
        let start = Instant::now();
        assert!(matches!(
            backend.read_boot_animation_and_sound(),
            Err(HardwareBackendError::TemporarilyUnavailable(_))
        ));
        seen.recv_timeout(Duration::from_millis(500)).unwrap();
        let snap = tracker.snapshot(TransportDomain::Wmi, 5_000);
        assert_eq!(snap.state, TransportHealthState::Unavailable);
        assert!(snap.in_flight);
        assert_eq!(snap.last_completed_ms, None);
        assert!(tracker.try_acquire(TransportDomain::Wmi, 5_001).is_err());
        assert!(tracker.try_acquire(TransportDomain::Driver, 5_001).is_ok());
        assert!(backend.read_usb_power_off_charging_cutoff().is_err());
        let session = backend.subsystems_mut().wmi_session.as_mut().unwrap();
        assert!(matches!(
            session.get_object("retry"),
            Err(WmiError::Stalled { .. })
        ));
        assert!(seen.try_recv().is_err());
        drop(backend);
        assert!(tracker.try_acquire(TransportDomain::Wmi, 5_002).is_err());
        assert!(start.elapsed() < Duration::from_secs(1));
        drop(release);
    }
}
