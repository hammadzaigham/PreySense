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

pub mod game_limits;
mod session;
mod sleeping_cap;

use std::borrow::Cow;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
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
use preysense_driver::epo::{
    DEFAULT_DRIVER_DATA_PATH, DTT_HEADER_SIZE, DTT_HEADER_VERSION, DTT_MAGIC, fnv1a32_seed0,
};
use preysense_driver::eram::{
    AcerEramRegion, AcerErm4Table, AcpiTableProvider, EcDiagnosticsReader, EcDiagnosticsSnapshot,
    NoopAcpiTableProvider, Win32AcpiTableProvider, find_region_base_in_dsdt,
    read_it5570_xram_bytes, try_read_eram_u16_be,
};
use preysense_driver::mchbar;
use preysense_driver::msr::{
    CpuPowerLimitController, CpuProchotReadback, CpuTelemetryReader, IntelTccTempMasks,
    MSR_PLATFORM_INFO, MSR_RAPL_POWER_UNIT, MSR_TEMPERATURE_TARGET,
    PLATFORM_INFO_PROGRAMMABLE_TCC_OFFSET_BIT, TEMPERATURE_TARGET_LOCK_BIT,
};
use preysense_driver::scm::{EmbeddedDriverExtractor, PreySenseDriverService};
use preysense_gpu::dds::{
    DdsDisplayMode, DdsStatus, DdsSwitchResult, GpuModeCapabilities, GpuModeCapabilityEvaluator,
    GpuModeEvalInput, NvCplBackend, NvCplSession, NvidiaDdsService, Win32NvCplBackend,
};
use preysense_gpu::nvapi_thermal::{
    NvapiThermalApi, NvapiThermalReader, NvapiThermalReading, WindowsNvapiThermalApi,
};
use preysense_gpu::nvml::{NvmlApi, NvmlManager, NvmlTelemetrySample, WindowsNvmlApi};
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
use crate::diagnostics::{
    EcThermalTelemetry, FanVariantSource, prefer_cpu_temperature, prefer_fan_rpms,
};
use crate::display::{
    DisplayManager, DisplayMode, DisplayOsAdapter, DisplayRefreshOutcome, DisplayWritePurpose,
    PanelRoute, apply_display_refresh, auto_refresh_target,
};
use crate::fans::controllers::{
    DirectEcBoostWmiAdapter, DirectEcFanBoostController, NativeEcFanTableController,
};
use crate::fans::coordinator::{
    CompalCalibration, CompalFanAdapter, FanControlCoordinator, FanHardwareAdapter,
};
use crate::fans::curve::SoftwareFanResponseMode;
use crate::fans::references::CompalFanCurve;
use crate::fans::registry::{FanHardwareProfile, FanHardwareProfileRegistry};
use crate::fans::software_loop::{
    SoftwareFanActuatorMode, SoftwareFanLoop, SoftwareFanTickDecision,
};
use crate::fans::types::{EcFanPolicy, FanCurveProfile, FanReferenceIdentity};
use crate::gpu_switch::{self, GpuSwitchHw, GpuSwitchOutcome};
use crate::orchestrator::{
    DEFAULT_EVENT_QUEUE_CAPACITY, HardwareCoordinator, TransactionStepHandler, execute_transaction,
    map_backend_err as backend_err_to_result, transaction_step,
};
use crate::policy::{PolicyResolutionInput, PolicyResolutionOutput, ProfileResolver};
use crate::production_adapters::{
    DriverPhysicalMemoryAccess, GamingWmiInvoker, LiveEtronFanAdapter, ProductionFanAdapterDeps,
    WmiDirectEcBoostAdapter, both_fans_auto_reader_from_wmi,
    build_production_direct_ec_wmi_adapter, build_production_etron_fan_adapter,
    build_production_fan_adapter, build_production_gpu_power_cap_factory,
    is_direct_ec_boost_qualified, power_mode_reader_from_wmi,
};
use crate::scheduler::DemandScheduler;
use crate::telemetry::cpu_details::{
    CpuClockWorker, metrics_need_cpu_clocks, metrics_need_driver, metrics_need_gpu_sensors,
    read_observed_cpu_power_limits,
};
use crate::telemetry::{
    CpuUsageMonitor, DisplayReturnGuard, DisplayReturnRouting, TelemetryDemandTracker,
    TelemetryMetrics, manual_mode_needs_display_return_protection,
    may_need_automatic_display_return, read_system_cpu_times,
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
const DEFAULT_GPU_SWITCH_LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_FAN_DUTY_PERCENT: u8 = 100;

/// Returns `true` for Acer models whose APGE `0x0007` CoolBoost handler is a known stub,
/// matching C# `WmiController.IsKnownCoolBoostStubModel`:
/// `(?<![A-Za-z0-9])(ANV16-[A-Za-z0-9]+|ANV16S-[A-Za-z0-9]+|ANV15-51|NL16-71G|PHN16-73|PHN16S-71|PT314-51s)(?![A-Za-z0-9])`
/// (case-insensitive, culture-invariant ASCII alphanumeric boundaries).
pub fn is_known_cool_boost_stub_model(model: &str) -> bool {
    if model.trim().is_empty() {
        return false;
    }
    const FIXED: &[&[u8]] = &[
        b"ANV15-51",
        b"NL16-71G",
        b"PHN16-73",
        b"PHN16S-71",
        b"PT314-51S",
    ];
    const PREFIXES: &[&[u8]] = &[b"ANV16-", b"ANV16S-"];

    let bytes = model.as_bytes();
    let len = bytes.len();
    for i in 0..len {
        if i > 0 && bytes[i - 1].is_ascii_alphanumeric() {
            continue;
        }
        let rest = &bytes[i..];
        for &pat in FIXED {
            if rest.len() >= pat.len() && rest[..pat.len()].eq_ignore_ascii_case(pat) {
                let end = i + pat.len();
                if end == len || !bytes[end].is_ascii_alphanumeric() {
                    return true;
                }
            }
        }
        for &prefix in PREFIXES {
            if rest.len() > prefix.len()
                && rest[..prefix.len()].eq_ignore_ascii_case(prefix)
                && rest[prefix.len()].is_ascii_alphanumeric()
            {
                let mut end = i + prefix.len();
                while end < len && bytes[end].is_ascii_alphanumeric() {
                    end += 1;
                }
                if end == len || !bytes[end].is_ascii_alphanumeric() {
                    return true;
                }
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Object-safe newtype adapters for concrete non-generic RuntimeSubsystems
// ---------------------------------------------------------------------------

/// Marker trait combining `WmiSession` with `Send` for coordinator-thread ownership.
pub trait SendWmiSession: WmiSession + Send {}
impl<T: WmiSession + Send> SendWmiSession for T {}

pub const DEFAULT_WMI_WORKER_QUEUE_CAPACITY: usize = 16;
const WMI_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(250);

// Battery and lighting can own separate MTA sessions. Serialize native Acer (`root\wmi`)
// and CIMV2 (`root\cimv2`) requests across sessions, including connection, and fail closed
// after a timeout (`#188` stall containment).
const CIMV2_NAMESPACE: &str = r"root\cimv2";
const NATIVE_WMI_GATE_WAIT: Duration = Duration::from_secs(2);

struct WorkerDoneInner {
    exited: bool,
    callbacks: Vec<Box<dyn FnOnce() + Send>>,
}

struct WorkerDone {
    inner: Mutex<WorkerDoneInner>,
}

impl WorkerDone {
    fn new() -> Self {
        Self {
            inner: Mutex::new(WorkerDoneInner {
                exited: false,
                callbacks: Vec::new(),
            }),
        }
    }

    fn has_exited(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .exited
    }

    fn on_exit(&self, callback: impl FnOnce() + Send + 'static) {
        let mut cb = Some(callback);
        let immediate = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.exited {
                true
            } else {
                if let Some(c) = cb.take() {
                    inner.callbacks.push(Box::new(c));
                }
                false
            }
        };
        if immediate && let Some(c) = cb {
            c();
        }
    }

    fn mark_exited(&self) {
        let callbacks = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.exited = true;
            std::mem::take(&mut inner.callbacks)
        };
        for cb in callbacks {
            cb();
        }
    }
}

struct WorkerDoneGuard(Arc<WorkerDone>);

impl Drop for WorkerDoneGuard {
    fn drop(&mut self) {
        self.0.mark_exited();
    }
}

struct NativeGateState {
    busy: bool,
    stalled: bool,
    recovery_callbacks: Vec<Box<dyn FnOnce() + Send>>,
}

struct NativeWmiGate {
    state: Mutex<NativeGateState>,
    ready: std::sync::Condvar,
    stalled_flag: std::sync::atomic::AtomicBool,
}

struct NativeWmiGateGuard<'a> {
    gate: &'a NativeWmiGate,
    detached: bool,
}

impl<'a> NativeWmiGateGuard<'a> {
    fn detach_into_stall(mut self) -> &'a NativeWmiGate {
        self.detached = true;
        self.gate.mark_stalled();
        self.gate
    }
}

impl Drop for NativeWmiGateGuard<'_> {
    fn drop(&mut self) {
        if self.detached {
            return;
        }
        let mut state = self.gate.state.lock().unwrap_or_else(|e| e.into_inner());
        state.busy = false;
        self.gate.ready.notify_all();
    }
}

impl NativeWmiGate {
    const fn new() -> Self {
        Self {
            state: Mutex::new(NativeGateState {
                busy: false,
                stalled: false,
                recovery_callbacks: Vec::new(),
            }),
            ready: std::sync::Condvar::new(),
            stalled_flag: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn is_stalled(&self) -> bool {
        self.stalled_flag.load(std::sync::atomic::Ordering::Acquire)
    }

    fn acquire(
        &self,
        operation: &'static str,
        busy_message: &'static str,
        max_wait: Duration,
    ) -> Result<NativeWmiGateGuard<'_>, WmiError> {
        if self.is_stalled() {
            return Err(WmiError::Stalled { operation });
        }
        let deadline = std::time::Instant::now() + max_wait;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while state.busy {
            if state.stalled {
                return Err(WmiError::Stalled { operation });
            }
            let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now())
            else {
                return Err(WmiError::Operation {
                    operation,
                    message: busy_message.into(),
                });
            };
            let (next, timeout) = self
                .ready
                .wait_timeout(state, remaining)
                .unwrap_or_else(|e| e.into_inner());
            state = next;
            if state.stalled {
                return Err(WmiError::Stalled { operation });
            }
            if state.busy && timeout.timed_out() {
                return Err(WmiError::Operation {
                    operation,
                    message: busy_message.into(),
                });
            }
        }
        if state.stalled {
            return Err(WmiError::Stalled { operation });
        }
        state.busy = true;
        Ok(NativeWmiGateGuard {
            gate: self,
            detached: false,
        })
    }

    fn mark_stalled(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.stalled = true;
        state.busy = true;
        self.stalled_flag
            .store(true, std::sync::atomic::Ordering::Release);
        self.ready.notify_all();
    }

    /// Registers `callback` to run when the current stall clears after the blocked
    /// worker thread unwinds. Runs immediately if the gate is no longer stalled.
    fn on_recover(&self, callback: impl FnOnce() + Send + 'static) {
        let mut cb = Some(callback);
        let immediate = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.stalled {
                if let Some(c) = cb.take() {
                    state.recovery_callbacks.push(Box::new(c));
                }
                false
            } else {
                true
            }
        };
        if immediate && let Some(c) = cb {
            c();
        }
    }

    fn clear_stalled(&self) {
        let callbacks = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.stalled = false;
            state.busy = false;
            self.stalled_flag
                .store(false, std::sync::atomic::Ordering::Release);
            let cbs = std::mem::take(&mut state.recovery_callbacks);
            self.ready.notify_all();
            cbs
        };
        for cb in callbacks {
            cb();
        }
    }
}

static ACER_WMI_GATE: NativeWmiGate = NativeWmiGate::new();
static CIMV2_WMI_GATE: NativeWmiGate = NativeWmiGate::new();
static OTHER_NATIVE_WMI_GATE: NativeWmiGate = NativeWmiGate::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NativeWmiGateKind {
    AcerWmi,
    Cimv2,
    Other,
}

impl NativeWmiGateKind {
    fn from_namespace(namespace: &str) -> Self {
        if namespace.eq_ignore_ascii_case(wmi_defs::NAMESPACE) {
            Self::AcerWmi
        } else if namespace.eq_ignore_ascii_case(CIMV2_NAMESPACE) {
            Self::Cimv2
        } else {
            Self::Other
        }
    }

    fn gate(self) -> &'static NativeWmiGate {
        match self {
            Self::AcerWmi => &ACER_WMI_GATE,
            Self::Cimv2 => &CIMV2_WMI_GATE,
            Self::Other => &OTHER_NATIVE_WMI_GATE,
        }
    }

    fn busy_message(self) -> &'static str {
        match self {
            Self::AcerWmi => "Acer WMI is busy.",
            Self::Cimv2 => "CIMV2 WMI is busy.",
            Self::Other => "Native WMI is busy.",
        }
    }
}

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
    done: Arc<WorkerDone>,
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
    stalled_worker: Option<Arc<WorkerDone>>,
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
            stalled_worker: None,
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

    fn ensure_worker(&mut self) -> Result<Option<Arc<WorkerDone>>, WmiError> {
        if self.worker.is_some() {
            return Ok(None);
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
        let done = Arc::new(WorkerDone::new());
        let worker_done = Arc::clone(&done);
        thread::Builder::new()
            .name("preysense-wmi-mta".into())
            .spawn(move || {
                let _done_guard = WorkerDoneGuard(worker_done);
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
                self.worker = Some(WmiWorkerHandle { tx, stopped, done });
                Ok(None)
            }
            Ok(Err(err)) => {
                if is_custom {
                    self.init_failed_permanently = true;
                }
                Err(err)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.stalled_worker = Some(Arc::clone(&done));
                Ok(Some(done))
            }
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
        if let Some(worker) = self.stalled_worker.as_ref() {
            if !worker.has_exited() {
                return Err(WmiError::Stalled { operation });
            }
            self.stalled_worker = None;
        }
        let native_gate = matches!(self.factory, Some(WmiWorkerFactorySource::Native))
            .then(|| NativeWmiGateKind::from_namespace(self.namespace.as_ref()));
        let gate_guard = if let Some(kind) = native_gate {
            let wait = self.timeout.min(NATIVE_WMI_GATE_WAIT);
            Some(kind.gate().acquire(operation, kind.busy_message(), wait)?)
        } else {
            None
        };
        let (result, stalled_done) = self.dispatch(operation, build_req);
        if matches!(result, Err(WmiError::Stalled { .. })) {
            match (gate_guard, stalled_done) {
                (Some(guard), Some(done)) => {
                    let gate = guard.detach_into_stall();
                    self.stalled_worker = Some(Arc::clone(&done));
                    done.on_exit(move || gate.clear_stalled());
                }
                (_, Some(done)) => {
                    self.stalled_worker = Some(done);
                }
                _ => {}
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
    ) -> (Result<T, WmiError>, Option<Arc<WorkerDone>>) {
        match self.ensure_worker() {
            Ok(Some(done)) => return (Err(WmiError::Stalled { operation: "Connect" }), Some(done)),
            Ok(None) => {}
            Err(err) => return (Err(err), None),
        }
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let req = build_req(reply_tx);
        let (send_failed, worker_done) = match self.worker.as_ref() {
            Some(worker) => (worker.tx.try_send(req).is_err(), Some(Arc::clone(&worker.done))),
            None => (true, None),
        };
        if send_failed {
            self.shutdown_worker();
            return (
                Err(WmiError::Operation {
                    operation,
                    message: "WMI worker channel closed unexpectedly.".to_string(),
                }),
                None,
            );
        }
        match reply_rx.recv_timeout(self.timeout) {
            Ok(res) => (res, None),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                (Err(WmiError::Stalled { operation }), worker_done)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.shutdown_worker();
                (
                    Err(WmiError::Operation {
                        operation,
                        message: "WMI worker exited before replying.".to_string(),
                    }),
                    None,
                )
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
    fn invalidate_cache(&self) {
        self.0.invalidate_cache();
        preysense_gpu::power_gate::invalidate_native_nvidia_power_cache();
    }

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
    fn read_voltage(&mut self, gpu: usize, buf: &mut [u8]) -> i32 {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .read_voltage(gpu, buf)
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

    fn open_session_for_switch(&self) -> Result<Box<dyn NvCplSession>, String> {
        self.0.open_session_for_switch()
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
/// Retained across transient initialization errors so a temporary failure never permanently
/// drops the GPU power-cap backend.
pub type GpuPowerCapFactory = Box<dyn Fn() -> Result<GpuPowerCap, String> + Send>;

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

impl crate::diagnostics::ec_telemetry::PhysicalMemoryByteAccess for DriverPhysMemBridge<'_> {
    fn read_physical_byte(&self, address: u64) -> Option<u8> {
        DriverPhysMemAccess::read_physical_byte(self.driver, address)
    }
}

impl CorePhysMemAccess for DriverPhysMemBridge<'_> {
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

impl crate::diagnostics::ec_telemetry::PhysicalMemoryByteAccess for DriverPhysMemSlot<'_> {
    fn read_physical_byte(&self, address: u64) -> Option<u8> {
        DriverPhysMemAccess::read_physical_byte(self.driver, address)
    }
}

impl CorePhysMemAccess for DriverPhysMemSlot<'_> {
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
            block_gpu_power_cap_on_battery: false,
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

    /// Derives `has_known_tcc_offset_width` from CPU masks matching C# `CpuTelemetryReader.cs`:
    /// `resolved_tcc_masks() != DEFAULT || resolved_writable_tcc_masks().is_some()` once an
    /// Intel family/model is known.
    pub fn resolved_has_known_tcc_offset_width(&self) -> bool {
        if self.has_known_tcc_offset_width {
            return true;
        }
        if self.intel_cpu_family_model.is_some()
            || IntelTccTempMasks::try_get_intel_family_model().is_some()
        {
            self.resolved_tcc_masks() != IntelTccTempMasks::DEFAULT
                || self.resolved_writable_tcc_masks().is_some()
        } else {
            false
        }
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
    pub dds: Option<Arc<NvidiaDdsService<SharedNvCplBackend>>>,

    // preysense-lighting
    pub lighting: UnifiedLightingEngine,
    pub oem_lighting: Option<Arc<OemLightingController>>,

    // preysense-platform
    pub wmi_session: Option<Box<dyn SendWmiSession>>,
    pub wmi_session_factory: Option<WmiSessionFactory>,
    pub firmware_mux_support: Arc<FirmwareMuxSupport>,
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
    /// App-shared Advanced Optimus display-return deferral (#95/#154/#159). Replace with
    /// the host's guard before opening the runtime so reopened runtimes share one state.
    pub display_return_guard: Arc<DisplayReturnGuard>,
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
    fn ensure_gpu_power_cap(&mut self) -> Result<&GpuPowerCap, HardwareBackendError> {
        if let Some(ref cap) = self.gpu_power_cap {
            return Ok(cap);
        }
        let Some(factory) = self.gpu_power_cap_factory.as_ref() else {
            return Err(HardwareBackendError::Unsupported(
                "GPU power-cap backend is not configured.".to_string(),
            ));
        };
        let cap = factory().map_err(HardwareBackendError::TemporarilyUnavailable)?;
        Ok(self.gpu_power_cap.insert(cap))
    }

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
        let dds = Some(Arc::new(NvidiaDdsService::new(SharedNvCplBackend(
            Arc::new(Win32NvCplBackend),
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
            firmware_mux_support: Arc::default(),
            battery_service: None,
            battery_power_reader: None,
            display_manager: None,
            fan_coordinator: FanControlCoordinator::new(),
            fan_adapter: None,
            scheduler: DemandScheduler::new(Arc::clone(&config.clock)),
            display_return_guard: Arc::new(DisplayReturnGuard::new(Arc::clone(&config.clock))),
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
            firmware_mux_support: Arc::default(),
            battery_service: None,
            battery_power_reader: None,
            display_manager: None,
            fan_coordinator: FanControlCoordinator::new(),
            fan_adapter: None,
            display_return_guard: Arc::new(DisplayReturnGuard::new(Arc::clone(&clock))),
            scheduler: DemandScheduler::new(clock),
        }
    }
}

/// Optional captured baselines persisted in memory strictly to restore owned mutations on shutdown.
#[derive(Debug, Clone, Default)]
struct SessionBaselines {
    driver_retry_after_ms: u64,
    independent_boot_sound: Option<bool>,
    adapter_power_limit_applied: bool,
    cpu_limits: Option<game_limits::GameCpuLimits>,
    limit_writes: game_limits::LimitWrites,
    static_cpu_limits: Option<(i32, i32)>,
    cpu_prochot_msr_1a2: Option<u64>,
    /// `(mode, verified_dedicated_factory_celsius)` owning the active app PROCHOT override.
    cpu_prochot_owner: Option<(PowerMode, Option<u8>)>,
    persisted_prochot_baseline: Option<PersistedProchotBaseline>,
    cool_boost_probe_cached: Option<bool>,
    fan_variant_source: FanVariantSource,
    owned_gpu_cap: Option<GpuPowerCapState>,
    pending_gpu_cap: Option<sleeping_cap::StagedCap>,
    cached_gpu_cap_state: Option<GpuPowerCapState>,
    cached_gpu_cap_error: Option<String>,
    cached_gpu_cap_range_watts: Option<(i32, i32)>,
    cached_gpu_default_power_limit_watts: Option<i32>,
    cached_vbios_version: Option<String>,
    direct_ec_boost_applied: bool,
    last_fan_mode: Option<FanControlMode>,
    last_power_mode: Option<PowerMode>,
    cached_supported_modes: Option<Vec<PowerMode>>,
    cached_supported_modes_is_fallback: bool,
    cached_mchbar: Option<u64>,
    seeded_mchbar_base: Option<u64>,
    verified_eram_base: Option<u64>,
    seeded_eram_base: Option<u64>,
    eram_probe_retry_after_ms: Option<u64>,
    mchbar_probe_retry_after_ms: Option<u64>,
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

/// A timeout only ends the caller's wait. Keep the original permit while the
/// blocked worker is still running so no competing native call is admitted.
/// When a stalled native worker finishes unwinding, the gate clears the stall
/// and releases this lane's permit so WMI recovers without restarting PreySense.
struct WmiLane {
    tracker: TransportHealthTracker,
    stalled: Arc<Mutex<Option<TransportPermit>>>,
}

impl WmiLane {
    fn is_stalled(&self) -> bool {
        self.stalled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
            || ACER_WMI_GATE.is_stalled()
    }

    fn acquire(&self, clock: &dyn Clock) -> Result<WmiPermit<'_>, HardwareBackendError> {
        if self.is_stalled() {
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
        let held_arc = Arc::clone(&self.lane.stalled);
        {
            let mut held = held_arc.lock().unwrap_or_else(|e| e.into_inner());
            if held.is_none() {
                *held = Some(self.permit);
            } else {
                drop(self.permit);
            }
        }
        if ACER_WMI_GATE.is_stalled() {
            let tracker = self.lane.tracker.clone();
            // Clear the lane permit and unavailability flag only when the native
            // worker actually finishes unwinding (never prematurely while blocked).
            ACER_WMI_GATE.on_recover(move || {
                let permit = held_arc.lock().unwrap_or_else(|e| e.into_inner()).take();
                drop(permit);
                tracker.clear_unavailable(TransportDomain::Wmi);
            });
        }
    }

    fn complete_ok(self, now_ms: u64) {
        // Battery adapters can translate a native error into a capability result.
        if ACER_WMI_GATE.is_stalled() {
            self.stall();
        } else {
            self.permit.complete_ok(now_ms);
        }
    }

    fn complete_err(self, now_ms: u64) {
        if ACER_WMI_GATE.is_stalled() {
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
    cpu_clock_worker: CpuClockWorker,
    eram_region: AcerEramRegion,
    erm4_table: AcerErm4Table,
    adapter_power_limit: AdapterPowerLimitService,
    demand_tracker: TelemetryDemandTracker,
    transport_health: TransportHealthTracker,
    wmi_lane: Arc<WmiLane>,
    fan_profile: Option<FanHardwareProfile>,
    compal_fan_adapter: CompalFanAdapter,
    etron_fan_adapter: Option<LiveEtronFanAdapter>,
    software_fan_loop: SoftwareFanLoop,
    software_hybrid_baseline_mode: Option<u8>,
    software_last_applied_percent: Option<(u8, u8)>,
    software_last_applied_rpm: Option<(i32, i32)>,
    software_last_native_recheck_ms: i64,
    software_power_mode_stale: bool,
    software_native_auto_applied: bool,
    software_live_factory: Option<(PowerMode, crate::fans::types::FactoryFanTable)>,
    baselines: SessionBaselines,
    shared_driver: Arc<Mutex<Option<Arc<DriverBackend>>>>,
    shared_wmi: Arc<Mutex<SharedWmiSlot>>,
    injected_fan_adapter: bool,
    injected_direct_ec_fan_boost: bool,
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
        config.has_known_tcc_offset_width = config.resolved_has_known_tcc_offset_width();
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
        let injected_direct_ec_fan_boost = subsystems.direct_ec_fan_boost.is_some();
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
            cpu_clock_worker: CpuClockWorker::default(),
            eram_region: AcerEramRegion::new(),
            erm4_table: AcerErm4Table::new(),
            adapter_power_limit,
            demand_tracker: TelemetryDemandTracker::new(),
            wmi_lane: Arc::new(WmiLane {
                tracker: transport_health.clone(),
                stalled: Arc::new(Mutex::new(None)),
            }),
            transport_health,
            fan_profile,
            compal_fan_adapter: CompalFanAdapter::new(),
            etron_fan_adapter: None,
            software_fan_loop: SoftwareFanLoop::new(),
            software_hybrid_baseline_mode: None,
            software_last_applied_percent: None,
            software_last_applied_rpm: None,
            software_last_native_recheck_ms: 0,
            software_power_mode_stale: true,
            software_native_auto_applied: false,
            software_live_factory: None,
            baselines: SessionBaselines::default(),
            shared_driver,
            shared_wmi,
            injected_fan_adapter,
            injected_direct_ec_fan_boost,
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
            self.subsystems.direct_ec_wmi_adapter = self
                .fan_profile
                .as_ref()
                .and_then(|profile| {
                    build_production_direct_ec_wmi_adapter(
                        profile,
                        identity.clone(),
                        Arc::clone(&invoker),
                    )
                })
                .or_else(|| {
                    FanHardwareProfileRegistry::supports_rom_boost(Some(&identity)).then(|| {
                        Box::new(WmiDirectEcBoostAdapter::with_wmi_invoker(
                            identity.clone(),
                            Arc::clone(&invoker),
                        )) as Box<dyn SendDirectEcBoostWmiAdapter>
                    })
                });
        }
        let driver_slot = Arc::clone(&self.shared_driver);
        self.etron_fan_adapter = self.fan_profile.as_ref().and_then(|profile| {
            build_production_etron_fan_adapter(
                profile,
                identity,
                Arc::new(move || {
                    preysense_platform::try_lock_unpoisoned(&driver_slot).and_then(|g| g.clone())
                }),
                power_mode_reader_from_wmi(Arc::clone(&invoker)),
            )
        });
    }

    fn has_owned_fan_table(&self) -> bool {
        self.subsystems.fan_coordinator.is_native_ec_table_applied()
            || self
                .subsystems
                .fan_adapter
                .as_ref()
                .is_some_and(|a| a.has_owned_table())
    }

    /// Syncs `config.fan_variant_bit` from the live EC cooling-group selector (`0x054E`)
    /// when no native fan table is currently owned and the driver is already initialized.
    /// Never starts a driver or writes hardware. Returns `true` if the variant changed.
    pub fn sync_live_fan_variant_bit(&mut self) -> bool {
        if self.has_owned_fan_table() {
            return false;
        }
        let live_variant = self
            .subsystems
            .fan_adapter
            .as_ref()
            .and_then(|a| a.try_read_cooling_variant())
            .or_else(|| {
                self.etron_fan_adapter
                    .as_ref()
                    .and_then(|a| a.try_read_cooling_variant())
            });
        let Some(live_variant) = live_variant else {
            return false;
        };
        let mode_byte = self
            .baselines
            .last_power_mode
            .unwrap_or(PowerMode::Balanced)
            .to_wmi_byte();
        let valid = self
            .fan_profile
            .as_ref()
            .is_some_and(|p| p.get_factory_table(mode_byte, live_variant).is_some());
        if !valid {
            return false;
        }
        self.baselines.fan_variant_source = FanVariantSource::DirectEcXramSelector;
        if live_variant == self.config.fan_variant_bit {
            return false;
        }
        self.config.fan_variant_bit = live_variant;
        self.software_live_factory = None;
        self.software_last_applied_rpm = None;
        self.software_hybrid_baseline_mode = None;
        true
    }

    /// Seeds identity-matched discovery hints loaded from `preysense.json`.
    /// Hints are still verified (8-byte ERM4 signature / PCI host-bridge enable bit)
    /// before use, skipping full ACPI DSDT parsing on boot and resume.
    pub fn seed_discovery_cache(
        &mut self,
        eram_base: Option<u64>,
        mchbar_base: Option<u64>,
        fan_variant_bit: Option<i32>,
    ) {
        self.baselines.seeded_eram_base = eram_base.filter(|&b| b > 0x100);
        self.baselines.seeded_mchbar_base = mchbar_base.filter(|&b| b > 0);
        if let Some(v @ 0..=7) = fan_variant_bit {
            self.config.fan_variant_bit = v;
        }
    }

    /// Returns the currently verified discovery addresses `(eram_base, mchbar_base, fan_variant_bit)`.
    pub fn discovery_cache_snapshot(&self) -> (Option<u64>, Option<u64>, Option<i32>) {
        let variant = (self.baselines.fan_variant_source
            == FanVariantSource::DirectEcXramSelector)
            .then_some(self.config.fan_variant_bit);
        (
            self.baselines.verified_eram_base,
            self.baselines.cached_mchbar,
            variant,
        )
    }

    /// Provenance of the active cooling-group variant selector (`fan_variant_bit`).
    pub fn fan_variant_source(&self) -> FanVariantSource {
        self.baselines.fan_variant_source
    }

    fn can_qualify_direct_ec_fan_boost(&self) -> bool {
        let identity = self.config.fan_identity();
        self.fan_profile
            .as_ref()
            .is_some_and(|profile| is_direct_ec_boost_qualified(profile, &identity))
    }

    fn ensure_direct_ec_fan_boost(&mut self, driver: &DriverBackend) -> bool {
        if self.subsystems.direct_ec_fan_boost.is_some() {
            return true;
        }
        if !self.can_qualify_direct_ec_fan_boost() {
            return false;
        }
        if driver
            .try_read_ite_ec_chip_id()
            .is_none_or(|c| c.chip_id != crate::diagnostics::actp_profiles::QUANTA_EXPECTED_CHIP_ID)
        {
            return false;
        }
        let Some(eram_base) = self.cached_or_resolve_eram_base(driver) else {
            return false;
        };
        if eram_base != u64::from(preysense_defs::registers::eram::PHN16S_71_BASE) {
            return false;
        }
        self.subsystems.direct_ec_fan_boost =
            Some(DirectEcFanBoostController::new(eram_base, true));
        true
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
        if self.has_owned_fan_table() || self.baselines.direct_ec_boost_applied {
            return;
        }
        self.config.board_product = board_product;
        self.config.bios_version = bios_version;
        self.config.ec_version = ec_version;
        self.baselines.verified_eram_base = None;
        self.baselines.seeded_eram_base = None;
        self.baselines.static_cpu_limits = None;
        self.baselines.cached_mchbar = None;
        self.baselines.seeded_mchbar_base = None;
        self.baselines.mchbar_probe_retry_after_ms = None;
        self.baselines.eram_probe_retry_after_ms = None;
        self.eram_region.reset();
        let fan_identity = self.config.fan_identity();
        self.adapter_power_limit =
            AdapterPowerLimitService::for_identity(&self.config.product_name, Some(&fan_identity));
        self.fan_profile = FanHardwareProfileRegistry::try_resolve(Some(&fan_identity));
        self.compal_fan_adapter = CompalFanAdapter::new();
        self.etron_fan_adapter = None;
        self.baselines.fan_variant_source = FanVariantSource::None;
        self.baselines.cool_boost_probe_cached = None;
        self.baselines.cached_supported_modes = None;
        self.baselines.cached_supported_modes_is_fallback = false;
        if is_known_cool_boost_stub_model(&self.config.product_name) {
            self.config.cool_boost_supported = false;
        }
        self.software_live_factory = None;
        self.software_last_applied_percent = None;
        self.software_last_applied_rpm = None;
        self.software_last_native_recheck_ms = 0;
        self.software_hybrid_baseline_mode = None;
        self.software_native_auto_applied = false;
        self.software_power_mode_stale = true;
        if !self.injected_direct_ec_fan_boost {
            self.subsystems.direct_ec_fan_boost = None;
        }
        self.attach_production_fan_adapters_if_uninjected();
    }

    pub fn subsystems(&self) -> &RuntimeSubsystems {
        &self.subsystems
    }

    /// Temporarily overrides `rated_adapter_confirmed` for an explicit user-authorized
    /// ACTP preset write and returns the previous flag so callers can restore it.
    pub fn set_rated_adapter_confirmed(&mut self, confirmed: bool) -> bool {
        std::mem::replace(&mut self.config.rated_adapter_confirmed, confirmed)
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

    /// Collects a read-only EC/ERAM/EUBC diagnostics snapshot using an already-open driver.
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

    /// Battery Details only needs the verified pack block, without ITE or XRAM discovery.
    pub fn sample_battery_ec_lazy(&mut self) -> Option<preysense_driver::eram::EcBatterySnapshot> {
        if self.baselines.suspended || self.eram_probe_deferred() {
            return None;
        }
        let driver = self.ensure_driver().ok()?;
        let permit = self.acquire_transport(TransportDomain::Ec).ok()?;
        // Recheck the signature for each pack sample, sharing discovery and failed-probe
        // backoff with telemetry. A stale base must never supply battery readings.
        let snapshot = self
            .resolve_eram_base(driver.as_ref())
            .map(|base| EcDiagnosticsReader::read_battery_details(driver.as_ref(), base));
        permit.complete_ok(self.monotonic_ms());
        snapshot
    }

    /// Lazily initializes the read-only driver if needed and reads an EC/ERAM/EUBC
    /// diagnostics snapshot (never called during tray-only startup).
    pub fn sample_ec_diagnostics_lazy(&mut self) -> Option<EcDiagnosticsSnapshot> {
        self.ensure_driver().ok()?;
        self.sample_ec_diagnostics()
    }

    /// Probes and caches firmware-supported power modes lazily via WMI `0x000A`.
    pub fn probe_supported_power_modes(&mut self) -> Vec<PowerMode> {
        self.query_supported_modes()
    }

    /// A compatibility fallback list is not firmware authorization for automatic recovery.
    fn firmware_advertises_mode(&self, mode: PowerMode) -> bool {
        !self.baselines.cached_supported_modes_is_fallback
            && self
                .baselines
                .cached_supported_modes
                .as_ref()
                .is_some_and(|m| m.contains(&mode))
    }

    /// Keep an unknown identifier distinct from a transport or firmware status error.
    pub fn read_power_mode_byte(&mut self) -> Result<u8, HardwareBackendError> {
        let output =
            self.exec_gaming_wmi(wmi_defs::METHOD_GET_MISC_SETTING, WMI_MISC_POWER_MODE)?;
        Ok((output >> 8) as u8)
    }

    fn apply_power_mode(&mut self, mode: PowerMode) -> Result<PowerMode, HardwareBackendError> {
        let payload = WMI_MISC_POWER_MODE | ((mode.to_wmi_byte() as u64) << 8);
        self.exec_gaming_wmi(wmi_defs::METHOD_SET_MISC_SETTING, payload)?;
        self.baselines.last_fan_mode = None;
        self.software_native_auto_applied = false;
        self.software_last_applied_percent = None;
        self.software_last_applied_rpm = None;
        self.software_last_native_recheck_ms = 0;
        if let Some(wmi) = self.subsystems.direct_ec_wmi_adapter.as_mut() {
            wmi.invalidate_fan_targets();
        }
        // Poll briefly for async Acer EC power-mode transitions so a stale 0 ms
        // readback does not cache the old mode and turn a successful switch into PartialFailure.
        let mut actual = match self.read_power_mode() {
            Ok(actual) => actual,
            Err(e) => {
                self.software_power_mode_stale = true;
                return Err(e);
            }
        };
        if actual != mode && !cfg!(test) {
            for _ in 0..4 {
                std::thread::sleep(std::time::Duration::from_millis(60));
                if let Ok(polled) = self.read_power_mode() {
                    actual = polled;
                    if actual == mode {
                        break;
                    }
                }
            }
        }
        self.baselines.last_power_mode = Some(actual);
        self.software_power_mode_stale = false;
        Ok(actual)
    }

    /// Verifies Intel DTT/EPO `.config` segment header and FNV-1a integrity lazily
    /// (zero I/O on startup). Matches the `<HHHHII>` layout in `preysense-driver/src/epo.rs`.
    pub fn verify_epo_config_header(&self) -> Result<bool, String> {
        let Some(path) = &self.config.epo_config_path else {
            return Err("No EPO config path configured.".to_string());
        };
        Self::verify_epo_file(path)
    }

    /// Read-only validation shared with the background settings probe.
    pub fn verify_epo_file(path: &Path) -> Result<bool, String> {
        if !path.is_file() {
            return Ok(false);
        }
        let bytes = fs::read(path)
            .map_err(|e| format!("Failed to read EPO config '{}': {e}", path.display()))?;
        if bytes.is_empty() {
            return Ok(false);
        }
        let mut pos = 0usize;
        while pos < bytes.len() {
            if pos + DTT_HEADER_SIZE > bytes.len() {
                return Ok(false);
            }
            let magic = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]);
            let version = u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]);
            let header_len = u16::from_le_bytes([bytes[pos + 6], bytes[pos + 7]]) as usize;
            let expected_crc = u32::from_le_bytes([
                bytes[pos + 8],
                bytes[pos + 9],
                bytes[pos + 10],
                bytes[pos + 11],
            ]);
            let payload_len = u32::from_le_bytes([
                bytes[pos + 12],
                bytes[pos + 13],
                bytes[pos + 14],
                bytes[pos + 15],
            ]) as usize;
            if magic != DTT_MAGIC || version != DTT_HEADER_VERSION || header_len < DTT_HEADER_SIZE {
                return Ok(false);
            }
            let Some(payload_start) = pos.checked_add(header_len) else {
                return Ok(false);
            };
            let Some(payload_end) = payload_start.checked_add(payload_len) else {
                return Ok(false);
            };
            let Some(payload) = bytes.get(payload_start..payload_end) else {
                return Ok(false);
            };
            if fnv1a32_seed0(payload) != expected_crc {
                return Ok(false);
            }
            pos = payload_end;
        }
        Ok(true)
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
            let (parsed, is_fallback) = match self
                .exec_gaming_wmi(wmi_defs::METHOD_GET_MISC_SETTING, WMI_MISC_SUPPORTED_MODES)
            {
                Ok(out) => {
                    let mask = ((out >> 8) & 0xFF) as u8;
                    let modes = parse_supported_profiles_mask(mask);
                    if !modes.is_empty() {
                        (modes, false)
                    } else {
                        match self
                            .exec_gaming_wmi(wmi_defs::METHOD_GET_MISC_SETTING, WMI_MISC_POWER_MODE)
                        {
                            Ok(_) => (PowerMode::ALL.to_vec(), true),
                            Err(e @ HardwareBackendError::TemporarilyUnavailable(_)) => {
                                return Err(e);
                            }
                            Err(err) => {
                                return Err(HardwareBackendError::TemporarilyUnavailable(format!(
                                    "Could not query supported firmware performance modes: {err}"
                                )));
                            }
                        }
                    }
                }
                Err(e @ HardwareBackendError::TemporarilyUnavailable(_)) => return Err(e),
                Err(_) => {
                    match self
                        .exec_gaming_wmi(wmi_defs::METHOD_GET_MISC_SETTING, WMI_MISC_POWER_MODE)
                    {
                        Ok(_) => (PowerMode::ALL.to_vec(), true),
                        Err(e @ HardwareBackendError::TemporarilyUnavailable(_)) => return Err(e),
                        Err(err) => {
                            return Err(HardwareBackendError::TemporarilyUnavailable(format!(
                                "Could not query supported firmware performance modes: {err}"
                            )));
                        }
                    }
                }
            };
            if !parsed.is_empty() {
                self.baselines.cached_supported_modes = Some(parsed);
                self.baselines.cached_supported_modes_is_fallback = is_fallback;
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

    /// Reads verified EUBC power-inlet telemetry to distinguish USB-C PD from barrel AC.
    /// Returns `Some((usb_c_pd_active, negotiated_watts))` when supported and consistent,
    /// or `None` on models without verified EUBC inlet telemetry.
    pub fn read_power_inlet_summary(&mut self) -> Option<(bool, Option<u32>)> {
        let driver_permit = self.acquire_transport(TransportDomain::Driver).ok()?;
        let driver = match self.ensure_driver() {
            Ok(d) => d,
            Err(_) => {
                driver_permit.complete_err(self.monotonic_ms());
                return None;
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
        driver_permit.complete_ok(self.monotonic_ms());
        let inlet = inlet?;
        if !inlet.supported
            || !inlet.source_mirror_matches
            || inlet.inlet == CoreInletKind::Unknown
        {
            return None;
        }
        let is_usb_c = inlet.inlet == CoreInletKind::UsbCPd;
        Some((is_usb_c, is_usb_c.then_some(inlet.negotiated_watts).flatten()))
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

    /// Re-sends the current raw `0x06` Boot Animation & Startup Sound byte without
    /// changing it, matching PredatorSense 5.2.109's `onApply("")` reset flow so
    /// firmware keeps `0x06` synchronized after restoring the default boot logo.
    pub fn resync_boot_animation_and_sound(&mut self) -> Result<bool, HardwareBackendError> {
        let raw = self.read_boot_animation_raw_state()?;
        let payload = WMI_MISC_BOOT_ANIMATION_AND_SOUND | (u64::from(raw) << 8);
        self.exec_gaming_wmi(wmi_defs::METHOD_SET_MISC_SETTING, payload)?;
        let after = self.read_boot_animation_raw_state()?;
        if after != raw {
            return Err(HardwareBackendError::Failed(format!(
                "Boot Animation & Startup Sound resync mismatch: expected {raw}, got {after}."
            )));
        }
        Ok(matches!(after, 1 | 2))
    }

    /// Reads the USB Power-Off Charging cutoff percentage (`0`, `10`, `20`, or `30`)
    /// from `APGeAction.GetFunction(0x04)` (`AcerCCAgent.exe` `0x140364a10`), strictly
    /// validating the full payload word via [`crate::battery::decode_usb_charging_level`].
    pub fn read_usb_power_off_charging_cutoff(&mut self) -> Result<u8, HardwareBackendError> {
        let out = self.exec_apge_wmi("GetFunction", WMI_APGE_USB_CHARGING_QUERY)?;
        crate::battery::decode_usb_charging_level(out).ok_or_else(|| {
            HardwareBackendError::Unsupported(format!(
                "USB Power-Off Charging returned unsupported payload 0x{out:06X}."
            ))
        })
    }

    /// Sets USB Power-Off Charging cutoff (`0` = OFF, or `10`/`20`/`30` %) via
    /// `APGeAction.SetFunction` (`0x0A1F04` / `0x0A0F04` / `0x140F04` / `0x1E0F04`),
    /// skipping redundant writes and confirming via readback.
    pub fn set_usb_power_off_charging_cutoff(
        &mut self,
        percent: u8,
    ) -> Result<u8, HardwareBackendError> {
        let Some(payload) = crate::battery::encode_usb_charging_level(percent) else {
            return Err(HardwareBackendError::Rejected(format!(
                "USB Power-Off Charging cutoff must be 0, 10, 20, or 30 (got {percent})."
            )));
        };
        let current = self.read_usb_power_off_charging_cutoff()?;
        if current == percent {
            return Ok(current);
        }
        self.exec_apge_wmi("SetFunction", payload)?;
        let after = self.read_usb_power_off_charging_cutoff()?;
        if after != percent {
            return Err(HardwareBackendError::Failed(format!(
                "USB Power-Off Charging readback mismatch: expected {percent}%, got {after}%."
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
        // MCHBAR is static for a given CPU + firmware identity (already validated via
        // enable-bit + non-zero base + PCI-ID layout when first persisted in preysense.json).
        if let Some(hint) = self.baselines.seeded_mchbar_base {
            self.baselines.cached_mchbar = Some(hint);
            self.baselines.mchbar_probe_retry_after_ms = None;
            return Some(hint);
        }
        let now_ms = self.monotonic_ms();
        if self
            .baselines
            .mchbar_probe_retry_after_ms
            .is_some_and(|retry_at| now_ms < retry_at)
        {
            return None;
        }
        // Full cross-validated host-bridge discovery when uncached for this identity.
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
            self.baselines.seeded_mchbar_base = Some(base);
            self.baselines.mchbar_probe_retry_after_ms = None;
        } else {
            self.baselines.mchbar_probe_retry_after_ms = Some(now_ms.saturating_add(60_000));
        }
        decoded
    }

    fn resolve_eram_base(&mut self, driver: &DriverBackend) -> Option<u64> {
        // Fast path: verify only the 8-byte Predator ERM4 signature at the cached address
        // (skips full ACPI DSDT table fetch and AML parsing on every launch and resume).
        if let Some(hint) = self.baselines.seeded_eram_base
            && let Some(erm4) = hint.checked_sub(0x100)
        {
            if preysense_driver::eram::AcerErm4Table::has_predator_signature(driver, erm4) {
                self.eram_region.set_base(hint);
                self.baselines.verified_eram_base = Some(hint);
                self.baselines.eram_probe_retry_after_ms = None;
                return Some(hint);
            }
            self.baselines.seeded_eram_base = None;
            self.eram_region.reset();
        }
        let model = self.config.resolved_eram_model();
        let resolved = self
            .eram_region
            .try_resolve_verified(driver, self.subsystems.acpi_provider.as_ref(), Some(model))
            .map(|r| r.base_address);
        self.baselines.verified_eram_base = resolved;
        if let Some(base) = resolved {
            self.baselines.seeded_eram_base = Some(base);
        }
        self.baselines.eram_probe_retry_after_ms = if resolved.is_some() {
            None
        } else {
            Some(self.monotonic_ms().saturating_add(60_000))
        };
        resolved
    }

    fn eram_probe_deferred(&self) -> bool {
        self.baselines
            .eram_probe_retry_after_ms
            .is_some_and(|at| self.monotonic_ms() < at)
    }

    fn cached_or_resolve_eram_base(&mut self, driver: &DriverBackend) -> Option<u64> {
        if let Some(base) = self.baselines.verified_eram_base {
            return Some(base);
        }
        if self.eram_probe_deferred() {
            return None;
        }
        self.resolve_eram_base(driver)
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
            if let Some(etron) = self.etron_fan_adapter.as_ref() {
                etron.invalidate();
            }
            if let Some(wmi) = self.subsystems.direct_ec_wmi_adapter.as_mut() {
                wmi.invalidate_fan_targets();
            }
        }
        ok
    }

    /// Thread-safe handles for an off-UI-thread GPU mode switch worker.
    pub fn gpu_switch_handles(&self) -> GpuSwitchHandles {
        GpuSwitchHandles {
            power_gate: Arc::clone(&self.subsystems.power_gate),
            hardware_gate: Arc::clone(&self.subsystems.hardware_gate),
            dds: self.subsystems.dds.clone(),
            nvml: self.subsystems.nvml.clone(),
            nvapi_thermal: self.subsystems.nvapi_thermal.clone(),
            wmi_configured: self.has_wmi_configured(),
            firmware_mux_support: Arc::clone(&self.subsystems.firmware_mux_support),
        }
    }

    /// BIOS GPU MUX capability from actual readback; `None` until the firmware has answered.
    pub fn firmware_mux_supported(&self) -> Option<bool> {
        if self.has_wmi_configured() {
            self.subsystems.firmware_mux_support.get()
        } else {
            Some(false)
        }
    }

    /// Reads the BIOS GPU MUX through the WMI lane and records whether the firmware has one.
    fn probe_gpu_mux(&mut self) -> GpuMuxProbe {
        let probe = match exec_wmi_raw(
            &mut self.subsystems,
            &self.wmi_lane,
            self.config.clock.as_ref(),
            &self.config.wmi_gaming_object_path,
            wmi_defs::METHOD_GET_MISC_SETTING,
            "gmInput",
            WMI_MISC_GPU_MUX,
            "gmOutput",
            "WMI",
        ) {
            Ok(out) => GpuMuxProbe::from_output(out),
            Err(e) => GpuMuxProbe::Failed(e.to_string()),
        };
        self.subsystems.firmware_mux_support.record(&probe);
        probe
    }

    /// Drops runtime-owned GPU caches after a worker changed the adapter topology.
    pub fn note_gpu_topology_changed(&mut self) {
        self.invalidate_gpu_cap_qualification();
        self.baselines.cached_gpu_default_power_limit_watts = None;
        self.baselines.cached_vbios_version = None;
        self.baselines.last_valid_gpu = None;
        self.release_gpu_resources_for_sleep();
    }

    /// Advanced Optimus display-return deferral shared with the host (#95/#154/#159).
    pub fn display_return_guard(&self) -> Arc<DisplayReturnGuard> {
        Arc::clone(&self.subsystems.display_return_guard)
    }

    /// `ShouldDeferBackgroundNvidiaAccessDuringGameExit`: passive power state and a fresh
    /// Windows internal-panel read only while a transition or grace window is pending.
    pub fn should_defer_background_nvidia_access(&mut self) -> bool {
        let guard = Arc::clone(&self.subsystems.display_return_guard);
        if !guard.is_engaged() {
            return false;
        }
        let (_, state) = self.subsystems.power_gate.can_query_nvidia(false);
        guard.should_defer(state, || {
            read_internal_panel_gpu_fresh(&mut self.subsystems.display_manager)
        })
    }

    /// `RestoreGlobalTuningSnapshotAsync` guard: game exit may need a display return
    /// whenever the internal panel is not verified on the integrated adapter.
    pub fn game_exit_needs_display_return_protection(
        &mut self,
        routing: DisplayReturnRouting,
    ) -> bool {
        let display = &mut self.subsystems.display_manager;
        may_need_automatic_display_return(routing, false, || read_internal_panel_gpu_fresh(display))
    }

    /// `NeedsManualDisplayReturnProtectionAsync` (#154/#159). Reads DDS only for a cached
    /// forced-dGPU selection on an adapter that passively reports D0 before and after the
    /// scoped NvCpl policy gate is entered; never wakes the dGPU.
    pub fn manual_mode_needs_display_return_protection(
        &mut self,
        routing: DisplayReturnRouting,
    ) -> bool {
        let power_gate = Arc::clone(&self.subsystems.power_gate);
        let dds = self.subsystems.dds.clone();
        let display = &mut self.subsystems.display_manager;
        manual_mode_needs_display_return_protection(
            routing,
            || read_internal_panel_gpu_fresh(display),
            || power_gate.can_query_nvidia(false).1,
            || {
                let dds = dds?;
                power_gate.invalidate_cache();
                if !power_gate.can_query_nvidia(false).0 {
                    return None;
                }
                dds.get_status().1
            },
        )
    }

    /// `ReleaseNvidiaResourcesAsync`: closes NVML and NVAPI thermal sessions before a
    /// protected transition. DDS sessions are already scoped to each operation, and the
    /// NVIDIA power-cap owner is left untouched.
    pub fn release_nvidia_resources_for_display_return(&mut self) {
        self.release_gpu_resources_for_sleep();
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

        if !demand.contains(TelemetryDemand::OVERLAY) {
            self.demand_tracker
                .set_overlay(false, TelemetryMetrics::NONE);
        }
        self.reconcile_overlay_resources(demand);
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
        let mchbar = self.resolve_mchbar_base(driver.as_ref());
        let mut before = match game_limits::GameCpuLimits::read(driver.as_ref(), mchbar) {
            Ok(limits) => limits,
            Err(msg) => {
                driver_permit.complete_err(self.monotonic_ms());
                return CommandResult::temp_unavailable(request_id, generation, msg);
            }
        };
        before.writes = self.baselines.limit_writes;
        // Prefer a complete, valid static calibration whenever present. Only fall back
        // to the live MSR pair before any PreySense limit write has occurred so existing
        // uncalibrated setups keep their initial floor without learning from our own writes.
        let configured_floors = self
            .config
            .cpu_static_pl1_floor_watts
            .zip(self.config.cpu_static_pl2_floor_watts)
            .filter(|(a, b)| (5..=1000).contains(a) && (5..=1000).contains(b));
        if configured_floors.is_some() {
            self.baselines.static_cpu_limits = configured_floors;
        } else if self.baselines.static_cpu_limits.is_none()
            && self.baselines.limit_writes.is_empty()
        {
            let raw = before.msr();
            if raw.pl1_enabled
                && raw.pl2_enabled
                && (5..=1000).contains(&raw.pl1_watts)
                && (5..=1000).contains(&raw.pl2_watts)
            {
                self.baselines.static_cpu_limits = Some((raw.pl1_watts, raw.pl2_watts));
            }
        }
        let (floor1, floor2) = self.baselines.static_cpu_limits.unzip();
        let request = preysense_driver::msr::PowerLimitWriteRequest {
            pl1_watts: pl1_watts.map(|w| w as i32),
            pl2_watts: pl2_watts.map(|w| w as i32),
            tau_seconds: tau_seconds.map(f64::from),
        };

        let mmio = before.mmio.map(|m| (m.pl1_reg, m.pl2_reg));
        let mut plan = match CpuPowerLimitController::plan_masked_power_limits(
            before.units,
            before.msr_610,
            mmio,
            request,
            floor1,
            floor2,
        ) {
            Ok(plan) => plan,
            Err(msg) => {
                driver_permit.complete_ok(self.monotonic_ms());
                return CommandResult::failed(request_id, generation, msg);
            }
        };
        if plan.is_noop() {
            driver_permit.complete_ok(self.monotonic_ms());
            return CommandResult::no_op(
                request_id,
                generation,
                Some(before.command_readback(false, false)),
            );
        }
        if plan.msr_target().is_some()
            && before.msr_610 & preysense_driver::msr::MSR_610_LOCK_BIT != 0
        {
            driver_permit.complete_ok(self.monotonic_ms());
            return CommandResult::rejected(
                request_id,
                generation,
                "CPU power limits are locked in BIOS.",
            );
        }
        let raw_before = before.msr();
        let msr_clamp_warning = (self.baselines.static_cpu_limits.is_none()
            && ((request.pl1_watts.is_some_and(|w| w > raw_before.pl1_watts)
                && raw_before.pl1_enabled)
                || (request.pl2_watts.is_some_and(|w| w > raw_before.pl2_watts)
                    && raw_before.pl2_enabled)))
        .then_some(
            "MSR 0x610 could not be raised without a verified static power-limit floor; CPU may stay clamped to the lower MSR limit.",
        );
        let tx_res = CpuPowerLimitController::apply_masked_plan_tracked(
            driver.as_ref(),
            mchbar.unwrap_or(0),
            &mut plan,
        );
        let after = before.planned(&plan);
        if tx_res.success || (tx_res.rollback_attempted && !tx_res.rollback_succeeded) {
            self.baselines.track_limits(before, after);
        }
        if tx_res.success {
            driver_permit.complete_ok(self.monotonic_ms());
            self.record_single_tx(
                request_id,
                generation,
                "cpu_power_limits",
                "cpu",
                "Write MSR 0x610 + optional MCHBAR MMIO power limits",
                StepRecoveryKind::RestoreCapturedValue,
                true,
                msr_clamp_warning.map(str::to_owned),
            );
            let mut result = CommandResult::applied(
                request_id,
                generation,
                Some(after.command_readback(tx_res.msr_updated, tx_res.mmio_updated)),
            );
            if let Some(warn) = msr_clamp_warning {
                result.detail = Some(warn.to_owned());
            }
            CommandResult { ..result }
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

    /// Returns the CPU hardware identity key used to guard persisted PROCHOT baselines.
    #[must_use]
    pub fn cpu_thermal_limit_hardware_key(&self) -> Option<String> {
        self.config
            .intel_cpu_family_model
            .map(|(f, m)| format!("{f:x}:{m:x}"))
    }

    /// Stores a persisted factory TCC offset baseline (with hardware identity and TjMax)
    /// so disabling PROCHOT across restarts restores the verified factory offset safely.
    pub fn set_persisted_cpu_thermal_limit_baseline(
        &mut self,
        baseline: Option<PersistedProchotBaseline>,
    ) {
        self.baselines.persisted_prochot_baseline = baseline;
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
        self.set_cpu_thermal_limit_with_baseline(
            request_id,
            generation,
            enabled,
            target_celsius,
            None,
        )
    }

    /// Same as [`Self::set_cpu_thermal_limit`], accepting an explicit persisted factory
    /// baseline that must match the current CPU `hardware_key` and `tj_max_celsius`.
    pub fn set_cpu_thermal_limit_with_baseline(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        enabled: bool,
        target_celsius: Option<u8>,
        baseline: Option<&PersistedProchotBaseline>,
    ) -> CommandResult<serde_json::Value> {
        self.set_cpu_thermal_limit_inner(
            request_id,
            generation,
            enabled,
            target_celsius,
            baseline,
            true,
        )
    }

    /// Re-applies a previously saved thermal limit override without capturing the
    /// current `MSR 0x1A2` value as the factory baseline when no verified baseline exists.
    pub fn reapply_cpu_thermal_limit_with_baseline(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        target_celsius: u8,
        baseline: Option<&PersistedProchotBaseline>,
    ) -> CommandResult<serde_json::Value> {
        self.set_cpu_thermal_limit_inner(
            request_id,
            generation,
            true,
            Some(target_celsius),
            baseline,
            false,
        )
    }

    fn set_cpu_thermal_limit_inner(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        enabled: bool,
        target_celsius: Option<u8>,
        baseline: Option<&PersistedProchotBaseline>,
        capture_baseline: bool,
    ) -> CommandResult<serde_json::Value> {
        let read_masks = self.config.resolved_tcc_masks();
        let Some(masks) = self
            .config
            .resolved_writable_tcc_masks()
            .filter(|&w| w == read_masks)
        else {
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

        let persisted = baseline.or(self.baselines.persisted_prochot_baseline.as_ref());
        let persisted_offset = persisted.and_then(|b| {
            match_persisted_prochot_baseline(
                b,
                self.cpu_thermal_limit_hardware_key().as_deref(),
                &snapshot,
            )
        });
        let target_offset = if !enabled {
            match self.baselines.cpu_prochot_msr_1a2 {
                Some(orig) => match CpuProchotReadback::try_decode(orig, read_masks)
                    .filter(|s| s.tj_max_celsius == snapshot.tj_max_celsius)
                {
                    Some(s) => s.offset_celsius,
                    None => {
                        driver_permit.complete_ok(self.monotonic_ms());
                        return CommandResult::rejected(
                            request_id,
                            generation,
                            "The verified thermal limit baseline is unavailable for the current firmware.",
                        );
                    }
                },
                None => {
                    if persisted.is_none() {
                        driver_permit.complete_ok(self.monotonic_ms());
                        return CommandResult::rejected(
                            request_id,
                            generation,
                            "The verified thermal limit baseline is unavailable for the current firmware.",
                        );
                    }
                    let Some(offset) = persisted_offset else {
                        driver_permit.complete_ok(self.monotonic_ms());
                        return CommandResult::rejected(
                            request_id,
                            generation,
                            "Persisted thermal limit baseline does not match the current hardware identity, TjMax, or verified offset range.",
                        );
                    };
                    offset
                }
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
            let minimum = snapshot.minimum_target_celsius();
            if !(minimum..=snapshot.tj_max_celsius).contains(&target_i) {
                driver_permit.complete_ok(self.monotonic_ms());
                return CommandResult::rejected(
                    request_id,
                    generation,
                    format!(
                        "Target thermal limit {target_c}°C outside {minimum}–{}°C.",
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

        // A saved override can survive restart. Retain its verified factory baseline
        // even when the target is already active and no MSR write is necessary.
        if persisted_offset.is_some()
            && let Some(b) = baseline
        {
            self.baselines.persisted_prochot_baseline = Some(b.clone());
        }
        if snapshot.offset_celsius == target_offset {
            if !enabled {
                self.baselines.cpu_prochot_msr_1a2 = None;
            }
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

        let captured_here = if capture_baseline
            && persisted_offset.is_none()
            && self.baselines.cpu_prochot_msr_1a2.is_none()
        {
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
            self.baselines.adapter_power_limit_applied = target_watts.is_some();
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
            is_bios_mux_supported: self.firmware_mux_supported(),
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

        // Fail closed unless the firmware confirmed it has no MUX — never assume Optimus/Auto
        // on a failed readback or on an unrecognized readback from a known MUX.
        let firmware_mux = if self.firmware_mux_supported() == Some(false) {
            None
        } else {
            match self.probe_gpu_mux() {
                GpuMuxProbe::Mode(mode) => Some(mode),
                GpuMuxProbe::Unsupported if self.firmware_mux_supported() == Some(false) => None,
                GpuMuxProbe::Unsupported => {
                    return CommandResult::temp_unavailable(
                        request_id,
                        generation,
                        "Unable to read current BIOS GPU MUX state; refusing to assume Optimus/Auto.",
                    );
                }
                GpuMuxProbe::Failed(e) => {
                    return CommandResult::temp_unavailable(
                        request_id,
                        generation,
                        format!("BIOS GPU MUX state could not be read: {e}"),
                    );
                }
            }
        };

        let bios_discrete = self
            .subsystems
            .power_gate
            .provider()
            .is_discrete_gpu_only_display()
            || firmware_mux == Some(GpuMuxMode::Discrete);

        match tile {
            GpuModeTile::Auto | GpuModeTile::Optimus | GpuModeTile::Dgpu => {
                if bios_discrete {
                    if tile == GpuModeTile::Auto {
                        if firmware_mux == Some(GpuMuxMode::Automatic) {
                            return CommandResult::no_op(
                                request_id,
                                generation,
                                Some(serde_json::json!({
                                    "tile": "Auto",
                                    "mux": "Automatic",
                                    "requires_reboot": true,
                                })),
                            );
                        }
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
                    return CommandResult::rejected(
                        request_id,
                        generation,
                        "Switch to Auto and restart before changing NVIDIA DDS mode.",
                    );
                }

                let restoring_nvidia = self
                    .subsystems
                    .power_gate
                    .provider()
                    .read_nvidia_display_disabled()
                    == Some(true);
                if restoring_nvidia {
                    let provider = self.subsystems.power_gate.provider();
                    if let Err(e) = provider.set_nvidia_display_enabled(true) {
                        return CommandResult::failed(request_id, generation, e);
                    }
                    self.subsystems.power_gate.invalidate_cache();
                    if let Some(mgr) = self.subsystems.display_manager.as_mut() {
                        mgr.invalidate_primary_display_gpu_name_cache();
                    }
                    if !wait_nvidia_reenabled(&self.subsystems.power_gate) {
                        return CommandResult::failed(
                            request_id,
                            generation,
                            "Windows did not confirm re-enabling the NVIDIA GPU.",
                        );
                    }
                }

                let target_mode = match tile {
                    GpuModeTile::Auto => DdsDisplayMode::Automatic,
                    GpuModeTile::Optimus => DdsDisplayMode::Optimus,
                    GpuModeTile::Dgpu => DdsDisplayMode::NvidiaGpuOnly,
                    _ => unreachable!(),
                };
                let Some(dds) = &self.subsystems.dds else {
                    if restoring_nvidia {
                        if tile == GpuModeTile::Auto {
                            return CommandResult::applied(
                                request_id,
                                generation,
                                Some(serde_json::json!({
                                    "tile": "Auto",
                                    "adapter_reenabled": true,
                                    "dds_reconciled": false,
                                })),
                            );
                        }
                        return CommandResult::partial_failure(
                            request_id,
                            generation,
                            Some(serde_json::json!({
                                "tile": gpu_mode_tile_name(tile),
                                "adapter_reenabled": true,
                                "dds_reconciled": false,
                            })),
                            "NVIDIA adapter was re-enabled, but NVIDIA Advanced Optimus (DDS) is unavailable.",
                        );
                    }
                    if tile == GpuModeTile::Auto && firmware_mux == Some(GpuMuxMode::Automatic) {
                        return CommandResult::no_op(
                            request_id,
                            generation,
                            Some(serde_json::json!({
                                "tile": "Auto",
                                "mux": "Automatic",
                            })),
                        );
                    }
                    return CommandResult::unsupported(
                        request_id,
                        generation,
                        "NVIDIA Advanced Optimus (DDS) service is unavailable.",
                    );
                };
                let (_, before_status) = dds.get_status();
                if before_status.is_some_and(|s| s.matches(target_mode)) {
                    if restoring_nvidia {
                        return CommandResult::applied(
                            request_id,
                            generation,
                            Some(serde_json::json!({
                                "tile": gpu_mode_tile_name(tile),
                                "adapter_reenabled": true,
                                "dds_reconciled": true,
                            })),
                        );
                    }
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
                    let payload = if restoring_nvidia {
                        serde_json::json!({
                            "tile": gpu_mode_tile_name(tile),
                            "adapter_reenabled": true,
                            "dds_reconciled": true,
                            "message": res.message,
                        })
                    } else {
                        serde_json::json!({
                            "tile": gpu_mode_tile_name(tile),
                            "message": res.message,
                        })
                    };
                    CommandResult::applied(request_id, generation, Some(payload))
                } else if restoring_nvidia {
                    CommandResult::partial_failure(
                        request_id,
                        generation,
                        Some(serde_json::json!({
                            "tile": gpu_mode_tile_name(tile),
                            "adapter_reenabled": true,
                            "dds_reconciled": false,
                            "blocked": res.blocked,
                        })),
                        format!(
                            "NVIDIA adapter was re-enabled, but DDS mode reconciliation failed: {}",
                            res.message
                        ),
                    )
                } else if res.blocked {
                    CommandResult::rejected(request_id, generation, res.message)
                } else {
                    CommandResult::failed(request_id, generation, res.message)
                }
            }
            GpuModeTile::IgpuOnly => {
                if bios_discrete {
                    return CommandResult::rejected(
                        request_id,
                        generation,
                        "Cannot disable NVIDIA adapter while discrete-only BIOS MUX is active.",
                    );
                }
                let handles = self.gpu_switch_handles();
                let Some(display) = self.subsystems.display_manager.as_mut() else {
                    return CommandResult::rejected(
                        request_id,
                        generation,
                        "Cannot verify active desktop display ownership without DisplayManager.",
                    );
                };
                let mut hw = RuntimeIgpuOnlyHw {
                    handles,
                    display,
                    firmware_mux,
                };
                let report = gpu_switch::enter_igpu_only(&mut hw);
                match report.outcome {
                    GpuSwitchOutcome::Applied => CommandResult::applied(
                        request_id,
                        generation,
                        Some(serde_json::json!({ "tile": "IgpuOnly" })),
                    ),
                    GpuSwitchOutcome::AlreadyActive => CommandResult::no_op(
                        request_id,
                        generation,
                        Some(serde_json::json!({ "tile": "IgpuOnly" })),
                    ),
                    GpuSwitchOutcome::Failed(message) if !report.topology_changed => {
                        CommandResult::rejected(request_id, generation, message)
                    }
                    GpuSwitchOutcome::Failed(message) => {
                        CommandResult::failed(request_id, generation, message)
                    }
                    GpuSwitchOutcome::ConfirmationRequired | GpuSwitchOutcome::RebootRequired | GpuSwitchOutcome::Cancelled => {
                        CommandResult::failed(
                            request_id,
                            generation,
                            "iGPU Only switch did not complete.",
                        )
                    }
                }
            }
            GpuModeTile::DgpuOnly => {
                if firmware_mux.is_none() {
                    return CommandResult::unsupported(
                        request_id,
                        generation,
                        "BIOS discrete GPU MUX is not supported on this hardware.",
                    );
                }
                if self
                    .subsystems
                    .power_gate
                    .provider()
                    .read_nvidia_display_disabled()
                    == Some(true)
                {
                    return CommandResult::rejected(
                        request_id,
                        generation,
                        "Re-enable the NVIDIA GPU (switch to Auto) before staging BIOS dGPU Only mode.",
                    );
                }
                if firmware_mux == Some(GpuMuxMode::Discrete) {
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

    /// Only a qualified SET/CLEAR can run during sleep. D0 verification is deferred.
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
        if target_watts_i32.is_some()
            && self.config.block_gpu_power_cap_on_battery
            && self.power_source() == PowerSourceKind::Battery
        {
            return CommandResult::rejected(
                request_id,
                generation,
                "GPU power cap is blocked while running on battery.",
            );
        }
        if target_watts_i32.is_none()
            && self.baselines.owned_gpu_cap.is_none()
            && !self.gpu_cap_verification_pending()
        {
            return CommandResult::no_op(
                request_id,
                generation,
                Some(serde_json::json!({"cleared":false})),
            );
        }
        if self.baselines.suspended {
            return CommandResult::temp_unavailable(request_id, generation, "System suspended.");
        }
        if self.should_defer_background_nvidia_access() {
            return CommandResult::temp_unavailable(
                request_id,
                generation,
                "Display return in progress.",
            );
        }
        let gpu_permit = match self.acquire_transport(TransportDomain::Gpu) {
            Ok(p) => p,
            Err(e) => return backend_err_to_result(request_id, generation, e),
        };
        self.subsystems.power_gate.invalidate_cache();
        if self
            .subsystems
            .power_gate
            .provider()
            .read_nvidia_display_disabled()
            != Some(false)
        {
            gpu_permit.complete_ok(self.monotonic_ms());
            return CommandResult::temp_unavailable(
                request_id,
                generation,
                "NVIDIA adapter is disabled or its enabled state is unknown.",
            );
        }
        let (allowed, power_state) = self.subsystems.power_gate.can_query_nvidia(false);
        if !allowed {
            let result =
                self.stage_sleeping_cap(request_id, generation, target_watts_i32, power_state);
            gpu_permit.complete_ok(self.monotonic_ms());
            return result;
        }
        let verifying_staged = self.gpu_cap_verification_pending();
        if let Err(msg) = self.verify_staged_cap() {
            gpu_permit.complete_ok(self.monotonic_ms());
            if self.baselines.pending_gpu_cap.is_none() {
                return CommandResult::rejected(request_id, generation, msg);
            }
            return CommandResult::temp_unavailable(request_id, generation, msg);
        }

        if target_watts_i32.is_none() && self.baselines.owned_gpu_cap.is_none() {
            gpu_permit.complete_ok(self.monotonic_ms());
            return CommandResult::no_op(
                request_id,
                generation,
                Some(serde_json::json!({"cleared":false})),
            );
        }
        let preserve_external = self.config.preserve_external_gpu_cap;
        let cap = match self.subsystems.ensure_gpu_power_cap() {
            Ok(c) => c,
            Err(e) => {
                gpu_permit.complete_err(self.monotonic_ms());
                return backend_err_to_result(request_id, generation, e);
            }
        };
        let owned = self.baselines.owned_gpu_cap.as_ref();

        let result = match target_watts_i32 {
            Some(watts) => {
                // Only staged reconciliation has already read Bank 5 on this D0 pass.
                // A cached owner alone can outlive a driver reset or external change.
                if verifying_staged
                    && owned
                        .and_then(|o| o.cap_milliwatts)
                        .is_some_and(|mw| mw == watts.saturating_mul(1_000))
                {
                    CommandResult::no_op(
                        request_id,
                        generation,
                        Some(serde_json::json!({ "watts": watts })),
                    )
                } else {
                    match cap.apply_with_change(watts, owned, preserve_external) {
                        Ok((state, changed)) => {
                            self.baselines.cached_gpu_cap_state = Some(state.clone());
                            self.baselines.cached_gpu_cap_range_watts =
                                Some((state.minimum_watts, state.maximum_watts));
                            if !state.managed_cap {
                                self.baselines.owned_gpu_cap = None;
                                CommandResult::rejected(
                                    request_id,
                                    generation,
                                    format!(
                                        "Existing external GPU power cap ({:?} mW) was preserved and not overwritten.",
                                        state.cap_milliwatts
                                    ),
                                )
                            } else if !changed {
                                self.baselines.owned_gpu_cap = Some(state);
                                CommandResult::no_op(
                                    request_id,
                                    generation,
                                    Some(serde_json::json!({ "watts": watts })),
                                )
                            } else {
                                let cap_milliwatts = state.cap_milliwatts;
                                self.baselines.owned_gpu_cap = Some(state);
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
                                        "cap_milliwatts": cap_milliwatts,
                                        "managed": true,
                                    })),
                                )
                            }
                        }
                        Err(e) => CommandResult::failed(request_id, generation, e),
                    }
                }
            }
            None => match cap.release(owned, false) {
                Ok(Some(state)) if state.cap_milliwatts.is_some() => {
                    let cap_milliwatts = state.cap_milliwatts;
                    self.baselines.cached_gpu_cap_state = Some(state);
                    self.baselines.owned_gpu_cap = None;
                    CommandResult::rejected(
                        request_id,
                        generation,
                        format!(
                            "GPU power cap ({cap_milliwatts:?} mW) is owned externally and was not cleared."
                        ),
                    )
                }
                Ok(state) => {
                    self.baselines.cached_gpu_cap_state = state;
                    self.baselines.owned_gpu_cap = None;
                    CommandResult::applied(
                        request_id,
                        generation,
                        Some(serde_json::json!({ "cleared": true })),
                    )
                }
                Err(e) => CommandResult::failed(request_id, generation, e),
            },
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
        let json = |display_id: String, refresh_hz: u32| {
            Some(serde_json::json!({
                "display_id": display_id,
                "refresh_hz": refresh_hz,
            }))
        };
        match apply_display_refresh(mgr, display_id, refresh_hz, purpose) {
            DisplayRefreshOutcome::Applied {
                display_id,
                refresh_hz,
            } => CommandResult::applied(request_id, generation, json(display_id, refresh_hz)),
            DisplayRefreshOutcome::NoOp {
                display_id,
                refresh_hz,
            } => CommandResult::no_op(request_id, generation, json(display_id, refresh_hz)),
            DisplayRefreshOutcome::Partial {
                display_id,
                refresh_hz,
                message,
            } => CommandResult::partial_failure(
                request_id,
                generation,
                json(display_id, refresh_hz),
                message,
            ),
            DisplayRefreshOutcome::Rejected(m) => {
                CommandResult::rejected(request_id, generation, m)
            }
            DisplayRefreshOutcome::TemporarilyUnavailable(m) => {
                CommandResult::temp_unavailable(request_id, generation, m)
            }
            DisplayRefreshOutcome::Failed(m) => CommandResult::failed(request_id, generation, m),
        }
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
            if let Err(err) = self.ensure_driver() {
                ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
                return backend_err_to_result(request_id, generation, err);
            }
        } else {
            self.sync_shared_driver();
        }
        if self.subsystems.fan_adapter.is_some() {
            let _ = self.sync_live_fan_variant_bit();
        }
        let need_cross_mode_restore = self.subsystems.fan_coordinator.is_native_ec_table_applied()
            && self
                .subsystems
                .fan_coordinator
                .owned_mode()
                .is_some_and(|prev| prev != wmi_mode);
        let ensure_auto = self.has_wmi_configured()
            && matches!(
                adapter_family,
                crate::fans::types::FanFamilyId::Neo16S
                    | crate::fans::types::FanFamilyId::Macan
                    | crate::fans::types::FanFamilyId::Compass
                    | crate::fans::types::FanFamilyId::Discovery
                    | crate::fans::types::FanFamilyId::Zpc
                    | crate::fans::types::FanFamilyId::Etron
            );
        if need_cross_mode_restore {
            if ensure_auto && self.baselines.last_fan_mode != Some(FanControlMode::Auto) {
                let _ = self.restore_auto_fan_behavior();
            }
            let prev_mode = self.subsystems.fan_coordinator.owned_mode().unwrap_or(wmi_mode);
            let variant_bit = self.config.fan_variant_bit;
            if let Some(adapter) = self.subsystems.fan_adapter.as_mut()
                && let Err(e) = self
                    .subsystems
                    .fan_coordinator
                    .try_restore_factory_table_if_owned(adapter.as_mut(), prev_mode, variant_bit)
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
        }
        let Some(adapter) = self.subsystems.fan_adapter.as_mut() else {
            ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
            return CommandResult::unsupported(
                request_id,
                generation,
                "No native EC fan hardware adapter attached.",
            );
        };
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
        // Leave any prior Max/direct-boost fan behavior before writing a native table
        // (Compass, Discovery, and ZPC strictly require both fans in OEM Auto).
        if ensure_auto && self.baselines.last_fan_mode != Some(FanControlMode::Auto) {
            let _ = self.restore_auto_fan_behavior();
        }
        let Some(adapter) = self.subsystems.fan_adapter.as_mut() else {
            ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
            return CommandResult::unsupported(
                request_id,
                generation,
                "No native EC fan hardware adapter attached.",
            );
        };
        if let Err(e) = self.subsystems.fan_coordinator.try_apply_native_table(
            adapter.as_mut(),
            wmi_mode,
            &table132,
        ) {
            ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
            return CommandResult::failed(request_id, generation, e);
        }
        ec_permit.complete_ok(self.config.clock.monotonic_nanos() / 1_000_000);
        self.software_fan_loop.disarm();
        self.software_hybrid_baseline_mode = None;
        self.software_last_applied_percent = None;
        self.software_last_applied_rpm = None;
        self.software_last_native_recheck_ms = 0;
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

    /// Configures or disarms the live closed-loop Software fan EMA controller.
    ///
    /// On Compal ROM-boost models (`PHN16-72` / `PT314-51s`) the profile must carry the
    /// active mode's ROM curve; without it Software control is refused (matching C#), and
    /// RPM-encoded rows are converted to whole-tens headroom requests against that curve.
    pub fn configure_software_fan_curve(
        &mut self,
        profile: Option<FanCurveProfile>,
        response_mode: SoftwareFanResponseMode,
    ) {
        let rom_boost_model =
            FanHardwareProfileRegistry::supports_rom_boost(Some(&self.config.fan_identity()));
        let profile = profile.and_then(|p| normalize_rom_boost_profile(p, rom_boost_model));
        let was_active = self.software_fan_loop.is_active();
        let prev_points_match = profile
            .as_ref()
            .zip(self.software_fan_loop.profile())
            .is_some_and(|(next, cur)| next.software_cooling_points == cur.software_cooling_points);
        self.software_fan_loop.configure(profile, response_mode);
        if !self.software_fan_loop.is_active() {
            let owned = self.baselines.direct_ec_boost_applied
                || self.subsystems.fan_coordinator.is_native_ec_table_applied()
                || self.software_last_applied_percent.is_some()
                || self.software_last_applied_rpm.is_some();
            self.software_hybrid_baseline_mode = None;
            self.software_last_applied_percent = None;
            self.software_last_applied_rpm = None;
            self.software_last_native_recheck_ms = 0;
            self.software_live_factory = None;
            self.software_native_auto_applied = false;
            if was_active && owned && self.set_fan_mode(FanControlMode::Auto).is_err() {
                self.baselines.last_fan_mode = None;
            }
        } else if !was_active || !prev_points_match {
            if !was_active {
                self.software_power_mode_stale = true;
            }
            self.software_last_applied_percent = None;
            self.software_last_applied_rpm = None;
            self.software_last_native_recheck_ms = 0;
        }
    }

    /// Evaluates one telemetry snapshot through the closed-loop Software fan EMA controller
    /// and dispatches the resulting fan target through the qualified hardware actuator.
    pub fn tick_software_fan_controller(&mut self, snapshot: &TelemetrySnapshot) {
        if !self.software_fan_loop.is_active() || self.baselines.suspended {
            return;
        }
        let now_ms = (snapshot.captured_at_ns / 1_000_000) as i64;
        let now_ms = if now_ms > 0 {
            now_ms
        } else {
            self.monotonic_ms() as i64
        };
        let active_mode = self.software_fan_power_mode();
        let wmi_mode = active_mode.to_wmi_byte();
        let factory_lookup = self.software_fan_factory_table(active_mode);
        let (factory_table, caps) = match factory_lookup {
            Some((table, caps)) => (Some(table), Some(caps)),
            None => (None, None),
        };
        let wants_hybrid_absolute = caps
            .as_ref()
            .is_some_and(|c| c.hybrid_absolute_software_supported && c.absolute_rpm_supported);
        if self.subsystems.direct_ec_fan_boost.is_none()
            && self.etron_fan_adapter.is_none()
            && wants_hybrid_absolute
            && self.can_qualify_direct_ec_fan_boost()
        {
            let Ok(ec_permit) = self.acquire_transport(TransportDomain::Ec) else {
                return;
            };
            let Ok(driver) = self.ensure_driver() else {
                ec_permit.complete_err(self.monotonic_ms());
                return;
            };
            let qualified = self.ensure_direct_ec_fan_boost(driver.as_ref());
            ec_permit.complete_ok(self.monotonic_ms());
            if !qualified {
                return;
            }
        }
        let hybrid_absolute = wants_hybrid_absolute
            && self.subsystems.fan_adapter.is_some()
            && self.subsystems.direct_ec_fan_boost.is_some();

        let native_table_software = !hybrid_absolute
            && caps
                .as_ref()
                .is_some_and(|c| c.absolute_rpm_supported && c.native_table_software_supported)
            && self
                .subsystems
                .fan_adapter
                .as_ref()
                .is_some_and(|a| a.supports_software_rpm_targets());
        if !native_table_software
            && self
                .fan_profile
                .as_ref()
                .is_some_and(|p| p.capabilities.native_table_software_supported)
        {
            // Native-table Software families have no qualified fallback actuator.
            if self.subsystems.fan_coordinator.is_native_ec_table_applied() {
                let _ = self.set_fan_mode(FanControlMode::Auto);
            }
            return;
        }

        let nvidia_display_in_d0 = match snapshot.gpu.supply {
            GpuSensorSupply::Available => Some(true),
            GpuSensorSupply::ConfirmedAsleep | GpuSensorSupply::IdleSuppressed => Some(false),
            GpuSensorSupply::Unavailable | GpuSensorSupply::Unknown => None,
        };

        let actuator = if native_table_software && let Some(ref factory) = factory_table {
            let effective_caps = caps.as_ref().map(|c| c.for_factory_table(factory));
            let max_cpu_rpm = effective_caps
                .as_ref()
                .map(|c| c.selectable_max_rpm(false))
                .filter(|&m| m > 0)
                .unwrap_or_else(|| factory.max_cpu_rpm());
            let max_gpu_rpm = effective_caps
                .as_ref()
                .map(|c| c.selectable_max_rpm(true))
                .filter(|&m| m > 0)
                .unwrap_or_else(|| factory.max_gpu_rpm());
            SoftwareFanActuatorMode::AbsoluteRpm {
                min_cpu_rpm: 0,
                max_cpu_rpm,
                min_gpu_rpm: 0,
                max_gpu_rpm,
            }
        } else {
            SoftwareFanActuatorMode::Percent {
                absolute_of_max_rpm: hybrid_absolute,
            }
        };

        let decision = self.software_fan_loop.evaluate_tick(
            snapshot,
            now_ms,
            nvidia_display_in_d0,
            factory_table.as_ref(),
            actuator,
        );

        match decision {
            SoftwareFanTickDecision::NoAction => {}
            SoftwareFanTickDecision::RelinquishToAuto { .. } => {
                let restored = self.set_fan_mode(FanControlMode::Auto).is_ok();
                self.software_last_applied_percent = None;
                self.software_last_applied_rpm = None;
                self.software_last_native_recheck_ms = 0;
                self.software_hybrid_baseline_mode = None;
                self.software_fan_loop
                    .record_auto_restore_outcome(restored, now_ms);
            }
            SoftwareFanTickDecision::ApplyPercent {
                cpu_percent,
                gpu_percent,
                absolute_of_max_rpm,
                ..
            } => {
                if absolute_of_max_rpm
                    && let Some(ref factory) = factory_table
                    && !self.ensure_hybrid_absolute_baseline(wmi_mode, factory)
                {
                    return;
                }
                const COMPAL_OWNERSHIP_RECHECK_MS: i64 = 4_000;
                let compal_recheck_due = self.compal_fan_adapter.calibration().is_some()
                    && (self.software_last_native_recheck_ms == 0
                        || now_ms.saturating_sub(self.software_last_native_recheck_ms)
                            >= COMPAL_OWNERSHIP_RECHECK_MS);
                if self.software_last_applied_percent == Some((cpu_percent, gpu_percent))
                    && self.baselines.direct_ec_boost_applied
                    && !compal_recheck_due
                {
                    return;
                }
                if self.set_fan_boost(cpu_percent, gpu_percent).is_ok() {
                    self.software_last_applied_percent = Some((cpu_percent, gpu_percent));
                    if self.compal_fan_adapter.calibration().is_some() {
                        self.software_last_native_recheck_ms = now_ms;
                    }
                }
            }
            SoftwareFanTickDecision::ApplyAbsoluteRpm {
                cpu_rpm,
                gpu_rpm,
                stage,
                in_grace,
                ..
            } => {
                let Some(ref factory) = factory_table else {
                    return;
                };
                const NATIVE_OWNERSHIP_RECHECK_MS: i64 = 4_000;
                let unchanged = self.software_last_applied_rpm == Some((cpu_rpm, gpu_rpm))
                    && self.software_last_native_recheck_ms > 0
                    && now_ms.saturating_sub(self.software_last_native_recheck_ms)
                        < NATIVE_OWNERSHIP_RECHECK_MS;
                if unchanged {
                    return;
                }
                if let Some(prev_mode) = self.subsystems.fan_coordinator.owned_mode()
                    && prev_mode != wmi_mode
                    && self.set_fan_mode(FanControlMode::Auto).is_err()
                {
                    return;
                }
                let (cpu_rpm, gpu_rpm) = match self.software_last_applied_rpm {
                    Some((prev_cpu, prev_gpu)) if in_grace => {
                        (cpu_rpm.max(prev_cpu), gpu_rpm.max(prev_gpu))
                    }
                    _ => (cpu_rpm, gpu_rpm),
                };
                // Native-table Software regulation runs with both fans in OEM Auto.
                if !self.software_native_auto_applied
                    || self.baselines.direct_ec_boost_applied
                    || !matches!(
                        self.baselines.last_fan_mode,
                        Some(FanControlMode::Custom | FanControlMode::Auto)
                    )
                {
                    if !self.restore_auto_fan_behavior() {
                        return;
                    }
                    self.software_native_auto_applied = true;
                }
                let Ok(ec_permit) = acquire_transport_in(
                    &self.transport_health,
                    self.config.clock.as_ref(),
                    TransportDomain::Ec,
                ) else {
                    return;
                };
                if !self.injected_fan_adapter {
                    if self.ensure_driver().is_err() {
                        ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
                        return;
                    }
                } else {
                    self.sync_shared_driver();
                }
                let Some(adapter) = self.subsystems.fan_adapter.as_mut() else {
                    ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
                    return;
                };
                match adapter.try_apply_software_rpm_targets(
                    wmi_mode, cpu_rpm, gpu_rpm, stage, in_grace, factory,
                ) {
                    Ok(Some(table132)) => {
                        if self
                            .subsystems
                            .fan_coordinator
                            .matches_owned_table(wmi_mode, &table132)
                            && adapter.check_software_table_ownership()
                        {
                            ec_permit.complete_ok(self.config.clock.monotonic_nanos() / 1_000_000);
                            self.software_last_applied_rpm = Some((cpu_rpm, gpu_rpm));
                            self.software_last_native_recheck_ms = now_ms;
                            return;
                        }
                        if self
                            .subsystems
                            .fan_coordinator
                            .try_apply_native_table(adapter.as_mut(), wmi_mode, &table132)
                            .is_ok()
                        {
                            ec_permit.complete_ok(self.config.clock.monotonic_nanos() / 1_000_000);
                            self.baselines.last_fan_mode = Some(FanControlMode::Custom);
                            self.software_last_applied_rpm = Some((cpu_rpm, gpu_rpm));
                            self.software_last_native_recheck_ms = now_ms;
                        } else {
                            ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
                            self.software_native_auto_applied = false;
                            self.software_live_factory = None;
                        }
                    }
                    Ok(None) => {
                        ec_permit.complete_ok(self.config.clock.monotonic_nanos() / 1_000_000);
                        self.baselines.last_fan_mode = Some(FanControlMode::Custom);
                        self.software_last_applied_rpm = Some((cpu_rpm, gpu_rpm));
                        self.software_last_native_recheck_ms = now_ms;
                    }
                    Err(_) => {
                        let now = self.config.clock.monotonic_nanos() / 1_000_000;
                        if adapter.supports_software_rpm_targets() {
                            ec_permit.complete_err(now);
                        } else {
                            ec_permit.complete_ok(now);
                        }
                    }
                }
            }
        }
    }

    /// Resolves the factory table for the Software fan loop, using the live ZPC or
    /// Discovery baseline when the adapter provides one.
    fn software_fan_factory_table(
        &mut self,
        mode: PowerMode,
    ) -> Option<(
        crate::fans::types::FactoryFanTable,
        crate::fans::types::FanHardwareCapabilities,
    )> {
        let _ = self.sync_live_fan_variant_bit();
        let profile = self.fan_profile.as_ref()?;
        let caps = profile.capabilities.clone();
        if !caps.native_table_software_supported
            || !self
                .subsystems
                .fan_adapter
                .as_ref()
                .is_some_and(|a| a.supports_software_rpm_targets())
        {
            return self.factory_fan_table(mode);
        }
        if let Some((cached_mode, table)) = self.software_live_factory.as_ref()
            && *cached_mode == mode
        {
            return Some((table.clone(), caps));
        }
        let ec_permit = acquire_transport_in(
            &self.transport_health,
            self.config.clock.as_ref(),
            TransportDomain::Ec,
        )
        .ok()?;
        if !self.injected_fan_adapter {
            if self.ensure_driver().is_err() {
                ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
                return None;
            }
        } else {
            self.sync_shared_driver();
        }
        let live = self
            .subsystems
            .fan_adapter
            .as_mut()
            .and_then(|a| a.try_read_software_factory_table(mode.to_wmi_byte()));
        // An unverified baseline is a qualification miss, not a transport fault.
        ec_permit.complete_ok(self.monotonic_ms());
        match live {
            Some(Ok(table)) => {
                self.software_live_factory = Some((mode, table.clone()));
                Some((table, caps))
            }
            Some(Err(_)) => None,
            None => self.factory_fan_table(mode),
        }
    }

    /// Returns the cached power mode used by the Software fan loop, reading WMI only
    /// when the cache is empty or was invalidated by resume or a power-source change.
    fn software_fan_power_mode(&mut self) -> PowerMode {
        if std::mem::take(&mut self.software_power_mode_stale)
            && let Ok(live) = self.read_power_mode()
        {
            self.baselines.last_power_mode = Some(live);
        }
        self.baselines
            .last_power_mode
            .unwrap_or(PowerMode::Balanced)
    }

    fn ensure_hybrid_absolute_baseline(
        &mut self,
        wmi_mode: u8,
        factory: &crate::fans::types::FactoryFanTable,
    ) -> bool {
        if self.software_hybrid_baseline_mode == Some(wmi_mode)
            && self.subsystems.fan_coordinator.is_native_ec_table_applied()
        {
            return true;
        }
        let baseline = NativeEcFanTableController::build_absolute_hybrid_baseline(factory);
        if baseline.is_empty() {
            return false;
        }
        let Ok(ec_permit) = acquire_transport_in(
            &self.transport_health,
            self.config.clock.as_ref(),
            TransportDomain::Ec,
        ) else {
            return false;
        };
        if !self.injected_fan_adapter {
            if self.ensure_driver().is_err() {
                ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
                return false;
            }
        } else {
            self.sync_shared_driver();
        }
        let _ = self.sync_live_fan_variant_bit();
        let Some(adapter) = self.subsystems.fan_adapter.as_mut() else {
            ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
            return false;
        };
        if self.subsystems.fan_coordinator.is_native_ec_table_applied()
            && let Some(prev_mode) = self.subsystems.fan_coordinator.owned_mode()
            && prev_mode != wmi_mode
            && self
                .subsystems
                .fan_coordinator
                .try_restore_factory_table_if_owned(
                    adapter.as_mut(),
                    prev_mode,
                    self.config.fan_variant_bit,
                )
                .is_err()
        {
            ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
            return false;
        }
        let applied = self
            .subsystems
            .fan_coordinator
            .try_apply_native_table(adapter.as_mut(), wmi_mode, &baseline)
            .is_ok();
        if applied {
            ec_permit.complete_ok(self.config.clock.monotonic_nanos() / 1_000_000);
            self.software_hybrid_baseline_mode = Some(wmi_mode);
            true
        } else {
            ec_permit.complete_err(self.config.clock.monotonic_nanos() / 1_000_000);
            false
        }
    }

    // -----------------------------------------------------------------------
    // Power source, sleep/resume, and lighting lifecycle hooks
    // -----------------------------------------------------------------------

    /// Notifies the runtime of an AC <-> Battery transition and returns the resolved
    /// fallback mode when the active mode requires AC on battery.
    pub fn notify_power_source(&mut self, source: PowerSourceKind) -> Option<PowerMode> {
        if source != self.baselines.last_power_source {
            // Firmware may change active limits or reset Bank 5 on unplug/reconnect.
            // Keep ownership and pending receipts for the next natural D0 read.
            self.invalidate_gpu_cap_qualification();
        }
        self.baselines.last_power_source = source;
        self.software_power_mode_stale = true;
        self.software_live_factory = None;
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

    /// Supplies the overlay's selected hardware metrics. Call before polling so RAM-only
    /// selections skip driver and GPU work, including when the selection changes at runtime.
    pub fn set_overlay_metrics(&mut self, metrics: TelemetryMetrics) {
        if self.demand_tracker.matches_overlay_selection(metrics) {
            return;
        }
        self.demand_tracker.set_overlay(true, metrics);
        let demand = self.demand_tracker.demand().union(TelemetryDemand::OVERLAY);
        self.reconcile_overlay_resources(demand);
    }

    fn resolved_sample_metrics(&self, demand: TelemetryDemand) -> TelemetryMetrics {
        self.demand_tracker.resolved_metrics(demand)
    }

    fn gpu_sampling_needed(&self, demand: TelemetryDemand, metrics: TelemetryMetrics) -> bool {
        let non_overlay = demand.without(TelemetryDemand::OVERLAY);
        if non_overlay.needs_gpu() {
            return true;
        }
        if self.demand_tracker.has_overlay_selection() {
            metrics_need_gpu_sensors(metrics)
        } else {
            demand.needs_gpu()
        }
    }

    fn reconcile_overlay_resources(&mut self, demand: TelemetryDemand) {
        let metrics = self.resolved_sample_metrics(demand);
        if !self.gpu_sampling_needed(demand, metrics) {
            if let Some(nvml) = &self.subsystems.nvml {
                nvml.force_shutdown();
            }
            if let Some(nvapi) = &self.subsystems.nvapi_thermal {
                nvapi.reset();
            }
            self.baselines.last_nvapi_thermal = NvapiThermalReading::default();
        }
        if !metrics_need_cpu_clocks(metrics) {
            self.cpu_clock_worker.invalidate();
        }
    }

    /// Suspends lighting lazy resources, resets GPU handles, and invalidates display caches.
    pub fn notify_suspend(&mut self) {
        self.invalidate_gpu_cap_qualification();
        self.baselines.suspended = true;
        self.cpu_clock_worker.invalidate();
        self.cpu_telemetry.reset_frequency_baselines();
        self.cpu_usage_monitor.invalidate_baseline();
        self.baselines.verified_eram_base = None;
        self.baselines.eram_probe_retry_after_ms = None;
        self.baselines.mchbar_probe_retry_after_ms = None;
        self.software_fan_loop.reset_runtime_state();
        self.software_hybrid_baseline_mode = None;
        self.software_last_applied_percent = None;
        self.software_last_applied_rpm = None;
        self.software_last_native_recheck_ms = 0;
        self.software_live_factory = None;
        self.baselines.lighting_was_active_before_suspend =
            self.subsystems.lighting.lifecycle_state() == SubsystemLifecycleState::Active;
        self.subsystems.lighting.suspend();
        self.release_gpu_resources_for_sleep();
    }

    /// Reconciles fan ownership proof, battery live state, and lighting after system resume.
    pub fn notify_resume(&mut self) -> Result<(), String> {
        self.baselines.suspended = false;
        self.software_fan_loop.reset_runtime_state();
        self.software_hybrid_baseline_mode = None;
        self.software_last_applied_percent = None;
        self.software_last_applied_rpm = None;
        self.software_last_native_recheck_ms = 0;
        self.software_live_factory = None;
        self.cpu_clock_worker.invalidate();
        self.baselines.verified_eram_base = None;
        self.baselines.eram_probe_retry_after_ms = None;
        self.baselines.mchbar_probe_retry_after_ms = None;
        self.baselines.cool_boost_probe_cached = None;
        if self.baselines.cached_supported_modes_is_fallback
            || self
                .baselines
                .cached_supported_modes
                .as_ref()
                .is_none_or(Vec::is_empty)
        {
            self.baselines.cached_supported_modes = None;
            self.baselines.cached_supported_modes_is_fallback = false;
        }
        self.subsystems.power_gate.invalidate_cache();
        if let Some(mgr) = self.subsystems.display_manager.as_mut() {
            mgr.invalidate_primary_display_gpu_name_cache();
        }
        self.cpu_telemetry.invalidate_temperature_target_cache();

        let fan_res = if self.subsystems.fan_adapter.is_some()
            || self.subsystems.fan_coordinator.is_native_ec_table_applied()
        {
            self.sync_shared_driver();
            let active_mode = if self.has_owned_fan_table() {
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

        // Firmware may reset fan behavior across sleep; force the next mode request through.
        if !self.baselines.direct_ec_boost_applied
            && !self.subsystems.fan_coordinator.is_native_ec_table_applied()
        {
            self.baselines.last_fan_mode = None;
        }
        self.software_power_mode_stale = true;
        self.software_live_factory = None;
        self.software_native_auto_applied = false;

        if let Some(reader) = self.subsystems.battery_power_reader.as_mut() {
            reader.invalidate_cache();
        }
        if let Some(battery) = &self.subsystems.battery_service
            && let Ok(wmi_permit) = self.wmi_lane.acquire(self.config.clock.as_ref())
        {
            let (reading, _) = battery.reconcile_live_firmware_state(true);
            if reading.state
                == crate::battery::BatteryHealthControlState::TemporarilyInaccessible
            {
                wmi_permit.complete_err(self.monotonic_ms());
            } else {
                wmi_permit.complete_ok(self.monotonic_ms());
            }
        }

        if let Some(controller) = &self.subsystems.oem_lighting
            && let Ok(wmi_permit) = self.wmi_lane.acquire(self.config.clock.as_ref())
        {
            controller.reassert_platform_enablement();
            wmi_permit.complete_ok(self.monotonic_ms());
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
        } else if self.baselines.cpu_limits.is_some() {
            let req = self.baselines.next_req_id();
            if let Some(driver) = self.active_driver() {
                let mchbar = self.resolve_mchbar_base(driver.as_ref());
                results.push(
                    match self.baselines.restore_limits(driver.as_ref(), mchbar) {
                        Ok(()) => CommandResult::applied(req, generation, None),
                        Err(e) => CommandResult::partial_failure(req, generation, None, e.status()),
                    },
                );
            } else {
                results.push(CommandResult::temp_unavailable(
                    req,
                    generation,
                    "Driver unavailable to restore CPU power limits.",
                ));
            }
        }
        if let Some(target_c) = policy.cpu.thermal_limit_celsius {
            let req = self.baselines.next_req_id();
            results.push(self.set_cpu_thermal_limit(req, generation, true, Some(target_c)));
        } else if self.baselines.cpu_prochot_msr_1a2.is_some() {
            let req = self.baselines.next_req_id();
            results.push(self.set_cpu_thermal_limit(req, generation, false, None));
        }
        if policy.gpu.apply_limits {
            let req = self.baselines.next_req_id();
            results.push(self.set_gpu_power_cap_watts(req, generation, policy.gpu.power_cap_watts));
        } else if self.baselines.owned_gpu_cap.is_some() || self.baselines.pending_gpu_cap.is_some()
        {
            let req = self.baselines.next_req_id();
            results.push(self.set_gpu_power_cap_watts(req, generation, None));
        }
        if let Some(watts) = policy.adapter_power_limit_watts {
            let req = self.baselines.next_req_id();
            results.push(self.set_adapter_power_limit_watts(req, generation, Some(watts)));
        } else if self.baselines.adapter_power_limit_applied {
            let req = self.baselines.next_req_id();
            results.push(self.set_adapter_power_limit_watts(req, generation, None));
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

    fn read_calibration_capability(
        &self,
        svc: &RuntimeBatteryService,
    ) -> (
        crate::battery::BatteryHealthControlReading,
        crate::battery::BatteryCalibrationCapability,
    ) {
        use preysense_contracts::RuntimeCapabilityState;

        // BatteryControl can be readable even when calibration writes are unqualified.
        let (reading, mut cap) =
            svc.calibration_capability(self.config.battery_calibration_write_qualified);
        if cap.runtime_state == RuntimeCapabilityState::Available
            && !cap.is_calibration_write_qualified
        {
            cap.runtime_state = RuntimeCapabilityState::Unavailable;
        }
        (reading, cap)
    }

    fn decode_prochot_status(
        &self,
        driver: &DriverBackend,
    ) -> Option<(CpuProchotStatusSnapshot, Option<i32>)> {
        let read_masks = self.config.resolved_tcc_masks();
        let write_masks = self.config.resolved_writable_tcc_masks();
        let info = driver.read_msr(MSR_PLATFORM_INFO);
        let raw = driver.read_msr(MSR_TEMPERATURE_TARGET)?;
        let locked = (raw & TEMPERATURE_TARGET_LOCK_BIT) != 0;
        let programmable =
            info.is_some_and(|v| (v & PLATFORM_INFO_PROGRAMMABLE_TCC_OFFSET_BIT) != 0);
        let known_decoded = CpuProchotReadback::try_decode(raw, read_masks);
        let tcc_offset_celsius = known_decoded.map(|d| d.offset_celsius);
        let decoded = known_decoded.or_else(|| {
            let tj = ((raw >> 16) & 0xFF) as i32;
            (50..=125)
                .contains(&tj)
                .then_some(preysense_driver::msr::ProchotSnapshot {
                    offset_celsius: 0,
                    tj_max_celsius: tj,
                    locked,
                    tcc_offset_mask: read_masks.tcc_offset,
                })
        })?;
        let effective_celsius = decoded.tj_max_celsius - decoded.offset_celsius;
        let current_key = self.cpu_thermal_limit_hardware_key();
        let factory_celsius = self
            .baselines
            .cpu_prochot_msr_1a2
            .and_then(|orig| CpuProchotReadback::try_decode(orig, read_masks))
            .filter(|s| s.tj_max_celsius == decoded.tj_max_celsius)
            .map(|s| s.tj_max_celsius - s.offset_celsius)
            .or_else(|| {
                self.baselines
                    .persisted_prochot_baseline
                    .as_ref()
                    .and_then(|b| {
                        match_persisted_prochot_baseline(b, current_key.as_deref(), &decoded)
                    })
                    .map(|off| decoded.tj_max_celsius - off)
            })
            .unwrap_or(effective_celsius);
        let can_write = known_decoded.is_some()
            && write_masks == Some(read_masks)
            && programmable
            && !locked;
        Some((
            CpuProchotStatusSnapshot {
                tj_max_celsius: decoded.tj_max_celsius,
                effective_celsius,
                factory_celsius,
                can_write,
                locked,
                minimum_celsius: decoded.minimum_target_celsius(),
            },
            tcc_offset_celsius,
        ))
    }

    /// Strictly read-only access to an already-open driver and ACPI table provider.
    pub fn open_driver_and_acpi(&self) -> Option<(Arc<DriverBackend>, Arc<dyn AcpiTableProvider>)> {
        let driver = self.active_driver()?;
        Some((driver, Arc::clone(&self.subsystems.acpi_provider)))
    }

    /// Lazily opens the driver (without mutating hardware) and returns it with the ACPI provider.
    pub fn ensure_driver_and_acpi(
        &mut self,
    ) -> Option<(Arc<DriverBackend>, Arc<dyn AcpiTableProvider>)> {
        let driver = self.ensure_driver().ok()?;
        Some((driver, Arc::clone(&self.subsystems.acpi_provider)))
    }

    /// Returns the last discovered VBIOS / NVPCF GPU power-limit range `(min, max)` in watts.
    pub fn cached_gpu_power_cap_range_watts(&self) -> Option<(i32, i32)> {
        self.baselines.cached_gpu_cap_range_watts
    }

    /// Returns the last passively observed NVML default power limit (vBIOS baseline TGP) in watts.
    pub fn cached_gpu_default_power_limit_watts(&self) -> Option<i32> {
        self.baselines.cached_gpu_default_power_limit_watts
    }

    /// Probes and caches the GPU power-cap state and VBIOS `(min, max)` range in watts.
    /// Only qualify during a natural D0. A sleeping adapter can still use its cached range.
    pub fn probe_gpu_power_cap_range_watts(&mut self) -> Option<(i32, i32)> {
        self.probe_gpu_power_cap_range_watts_with_wake(false)
    }

    /// Probes the GPU power-cap state and VBIOS `(min, max)` range in watts.
    /// When `allow_wake` is `true` (startup capability detection only), bypasses
    /// cached defaults and the passive D0 gate so a sleeping NVIDIA adapter is
    /// woken for fresh qualification. Disabled (`iGPU Only`) adapters are never woken.
    pub fn probe_gpu_power_cap_range_watts_with_wake(
        &mut self,
        allow_wake: bool,
    ) -> Option<(i32, i32)> {
        if self.baselines.suspended {
            return None;
        }
        if !allow_wake
            && self.baselines.cached_gpu_cap_state.is_some()
            && let Some(cached) = self.baselines.cached_gpu_cap_range_watts
        {
            return Some(cached);
        }
        if self.should_defer_background_nvidia_access() {
            return None;
        }
        if self
            .subsystems
            .power_gate
            .provider()
            .read_nvidia_display_disabled()
            != Some(false)
        {
            return None;
        }
        self.subsystems.power_gate.invalidate_cache();
        if !allow_wake && !self.subsystems.power_gate.can_query_nvidia(false).0 {
            return None;
        }
        if allow_wake {
            // Never stay stuck with previous cached defaults during startup capability detection.
            self.invalidate_gpu_cap_qualification();
        }
        match self.subsystems.ensure_gpu_power_cap() {
            Ok(cap) => match cap.read_for_discovery_with_wake(allow_wake) {
                Ok(Some(state)) => {
                    self.baselines.cached_gpu_cap_error = None;
                    if state.maximum_watts > 0 {
                        let range = (state.minimum_watts.max(1), state.maximum_watts);
                        self.baselines.cached_gpu_cap_range_watts = Some(range);
                    }
                    self.baselines.cached_gpu_cap_state = Some(state);
                    // Capture vBIOS and default power baseline once while the GPU is already awake (zero extra wake).
                    if self.baselines.cached_vbios_version.is_none()
                        || self.baselines.cached_gpu_default_power_limit_watts.is_none()
                    {
                        if allow_wake {
                            self.subsystems.power_gate.invalidate_cache();
                        }
                        if let Some(nvml) = &self.subsystems.nvml
                            && let Some(lease) =
                                nvml.acquire_if_awake(&self.subsystems.power_gate, false)
                        {
                            if self.baselines.cached_vbios_version.is_none()
                                && let Some(vbios) = lease.get_vbios_version(0)
                            {
                                self.baselines.cached_vbios_version = Some(vbios);
                            }
                            if self.baselines.cached_gpu_default_power_limit_watts.is_none()
                                && let Some(default_w) = lease.get_default_power_limit_watts(0)
                            {
                                self.baselines.cached_gpu_default_power_limit_watts =
                                    Some(default_w);
                            }
                        }
                    }
                    if let Some(range) = self.baselines.cached_gpu_cap_range_watts {
                        return Some(range);
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    self.baselines.cached_gpu_cap_error = Some(err);
                }
            },
            Err(err) => {
                self.baselines.cached_gpu_cap_error = Some(err.to_string());
            }
        }
        if let Some(nvml) = &self.subsystems.nvml
            && let Some(lease) = nvml.acquire_if_awake(&self.subsystems.power_gate, allow_wake)
        {
            if self.baselines.cached_vbios_version.is_none()
                && let Some(vbios) = lease.get_vbios_version(0)
            {
                self.baselines.cached_vbios_version = Some(vbios);
            }
            if self.baselines.cached_gpu_default_power_limit_watts.is_none()
                && let Some(default_w) = lease.get_default_power_limit_watts(0)
            {
                self.baselines.cached_gpu_default_power_limit_watts = Some(default_w);
            }
            if let Some(r) = lease.get_power_limit_range_watts(0)
                && r.min_watts.is_finite()
                && r.max_watts.is_finite()
                && r.max_watts > 0.0
            {
                let lo = r.min_watts.round_ties_even().max(1.0) as i32;
                let hi = r.max_watts.round_ties_even().max(lo as f64) as i32;
                self.baselines.cached_gpu_cap_range_watts = Some((lo, hi));
                return Some((lo, hi));
            }
        }
        self.baselines.cached_gpu_cap_range_watts
    }

    /// Strictly read-only CPU PROCHOT (`MSR_TEMPERATURE_TARGET` `0x1A2`) status query.
    pub fn read_cpu_thermal_limit_status(&mut self) -> Option<CpuProchotStatusSnapshot> {
        let driver_permit = self.acquire_transport(TransportDomain::Driver).ok()?;
        let driver = match self.ensure_driver() {
            Ok(d) => d,
            Err(_) => {
                driver_permit.complete_err(self.monotonic_ms());
                return None;
            }
        };
        let status = self.decode_prochot_status(driver.as_ref()).map(|(s, _)| s);
        driver_permit.complete_ok(self.monotonic_ms());
        status
    }

    fn has_initialized_wmi(&self) -> bool {
        preysense_platform::try_lock_unpoisoned(&self.shared_wmi)
            .is_some_and(|guard| guard.session.is_some())
    }

    fn has_wmi_configured(&self) -> bool {
        self.subsystems.wmi_session.is_some()
            || self.subsystems.wmi_session_factory.is_some()
            || preysense_platform::try_lock_unpoisoned(&self.shared_wmi)
                .is_some_and(|guard| guard.session.is_some() || guard.factory.is_some())
    }

    fn probe_cool_boost_state(&mut self) -> Result<Option<bool>, HardwareBackendError> {
        if is_known_cool_boost_stub_model(&self.config.product_name) {
            self.baselines.cool_boost_probe_cached = Some(false);
            self.config.cool_boost_supported = false;
            return Err(HardwareBackendError::Unsupported(
                "CoolBoost is not supported on this model.".to_string(),
            ));
        }
        if self.baselines.cool_boost_probe_cached == Some(false) {
            return Err(HardwareBackendError::Unsupported(
                "CoolBoost is not supported on this hardware.".to_string(),
            ));
        }
        if self.baselines.cool_boost_probe_cached.is_none() {
            let kind = self.exec_apge_wmi("GetFunction", WMI_APGE_COOL_BOOST_KIND_QUERY)?;
            if ((kind >> 16) & 0xFF) as u8 != WMI_APGE_KIND_COOL_BOOST {
                self.baselines.cool_boost_probe_cached = Some(false);
                self.config.cool_boost_supported = false;
                return Err(HardwareBackendError::Unsupported(
                    "Firmware APGE function 0x0007 does not advertise CoolBoost.".to_string(),
                ));
            }
        }
        let val = self.exec_apge_wmi("GetFunction", WMI_APGE_COOL_BOOST_STATE_QUERY)?;
        self.baselines.cool_boost_probe_cached = Some(true);
        self.config.cool_boost_supported = true;
        let raw = (val >> 8) & 0xFF;
        match raw {
            0 => Ok(Some(false)),
            1 => Ok(Some(true)),
            _ => Ok(None),
        }
    }

    fn read_cool_boost_readonly(&mut self) -> (Option<bool>, Option<bool>) {
        if is_known_cool_boost_stub_model(&self.config.product_name) {
            self.baselines.cool_boost_probe_cached = Some(false);
            self.config.cool_boost_supported = false;
            return (Some(false), None);
        }
        if self.config.wmi_apge_object_path.is_none() || self.wmi_lane.is_stalled() {
            return (self.config.cool_boost_supported.then_some(true), None);
        }
        match self.probe_cool_boost_state() {
            Ok(state) => (Some(true), state),
            Err(HardwareBackendError::Unsupported(_)) => (Some(false), None),
            Err(_) => (self.baselines.cool_boost_probe_cached, None),
        }
    }

    fn read_internal_panel_details(
        &self,
        input: &RuntimeDiagnosticsInput,
    ) -> (Option<String>, Option<String>, Vec<i32>) {
        let mut panel_id: Option<String> = None;
        let mut current_hz: u32 = 0;
        let mut supported_hz: Vec<u32> = Vec::new();

        if let Some(mgr) = self.subsystems.display_manager.as_ref() {
            let info = mgr.read_internal_panel();
            panel_id = info.panel_id;
            current_hz = info.current_rate;
            supported_hz = info.supported_rates;

            // CCD `monitorDevicePath` uses `\\?\DISPLAY#ID#...` rather than WMI `DISPLAY\ID\...`;
            // extract the built-in panel ID and refresh rates directly from the embedded route
            // when `read_internal_panel()` leaves them empty (never falls back to GPU adapter name).
            if panel_id.is_none() || current_hz == 0 || supported_hz.is_empty() {
                let routes = mgr.adapter().read_panel_routes(false);
                let embedded: Vec<&PanelRoute> =
                    routes.iter().filter(|r| r.is_embedded_route()).collect();
                if let [route] = embedded.as_slice() {
                    if panel_id.is_none()
                        && let Some(path) = route.device_path.as_deref()
                    {
                        panel_id = crate::display::extract_monitor_enum_instance(path)
                            .and_then(|inst| crate::display::read_panel_id(&inst));
                    }
                    if (current_hz == 0 || supported_hz.is_empty())
                        && let Some(source) = route.source.as_deref()
                        && let Some(cur) = mgr.adapter().current_display_mode(source)
                    {
                        if current_hz == 0 && cur.display_frequency > 1 {
                            current_hz = cur.display_frequency;
                        }
                        if supported_hz.is_empty() {
                            let mut rates: Vec<u32> = mgr
                                .adapter()
                                .enumerate_display_modes(source)
                                .into_iter()
                                .filter(|m| {
                                    crate::display::is_same_display_mode(&cur, m)
                                        && m.display_frequency > 1
                                })
                                .map(|m| m.display_frequency)
                                .collect();
                            rates.sort_unstable_by(|a, b| b.cmp(a));
                            rates.dedup();
                            supported_hz = rates;
                        }
                    }
                }
            }
        }

        let panel_name = panel_id.or_else(|| input.built_in_panel_id.clone());
        let current_refresh_rate = if current_hz > 1 {
            Some(format!("{current_hz} Hz"))
        } else {
            input
                .built_in_panel_current_refresh_hz
                .filter(|&hz| hz > 1)
                .map(|hz| format!("{hz} Hz"))
        };
        let supported_rates: Vec<i32> = if !supported_hz.is_empty() {
            supported_hz
                .into_iter()
                .filter_map(|hz| i32::try_from(hz).ok())
                .collect()
        } else {
            input
                .built_in_panel_supported_rates_hz
                .iter()
                .copied()
                .filter(|&hz| hz > 1)
                .filter_map(|hz| i32::try_from(hz).ok())
                .collect()
        };
        (panel_name, current_refresh_rate, supported_rates)
    }

    /// Strictly read-only hardware diagnostics collector matching C#
    /// `HardwareDiagnosticsService.Collect` / `DiagnosticsWindow.BuildHardwareContext`.
    ///
    /// Guarantees:
    /// - Zero EC, MSR, MMIO, WMI, NVPCF, or display mutations.
    /// - Passive `CM_POWER_DATA` D0 gating before every NVML / NVPCF call (never wakes a sleeping dGPU).
    /// - Built-in laptop panel ID comes strictly from the internal display route (never the GPU adapter name).
    /// - Unavailable or out-of-range ERAM bytes remain `None` / `Unavailable` (never fabricated zeros).
    pub fn collect_diagnostics_report(
        &mut self,
        input: &RuntimeDiagnosticsInput,
    ) -> crate::diagnostics::HardwareDiagnosticsReport {
        use crate::diagnostics::{
            DiagnosticHardwareContext, DiagnosticProbeFailure, EcDiagnosticsSnapshot,
            GpuDisplayDetails, PowerLimitDetails, collect_diagnostics, describe_intel_epo_check,
            ec_diagnostics_from_driver, format_cpu_boost_policy, format_utc_timestamp,
            matches_macan, read_macan_live_table,
        };
        use preysense_contracts::TransportHealthState;
        use preysense_driver::msr::CpuTurboFrequencyLimits;
        use preysense_gpu::power_gate::NVIDIA_VENDOR_TOKEN;

        let now_ms = self.monotonic_ms();
        let mut probe_failures = Vec::<DiagnosticProbeFailure>::new();
        for lane in self.transport_health.snapshot_all(now_ms) {
            match lane.state {
                TransportHealthState::Slow => probe_failures.push(DiagnosticProbeFailure::warning(
                    "Transport",
                    format!(
                        "{} slow ({} ms)",
                        lane.domain.as_str(),
                        lane.in_flight_elapsed_ms
                    ),
                )),
                TransportHealthState::Stalled => {
                    probe_failures.push(DiagnosticProbeFailure::error(
                        "Transport",
                        format!(
                            "{} stalled ({} ms)",
                            lane.domain.as_str(),
                            lane.in_flight_elapsed_ms
                        ),
                    ));
                }
                TransportHealthState::Healthy | TransportHealthState::Unavailable => {}
            }
        }

        // 1. Driver handle (lazy read-only open only when explicitly permitted).
        let (driver, driver_ok, driver_status, driver_error) = if input.is_mock_hardware {
            (None, false, "Simulated (hardware-free)".to_owned(), None)
        } else if input.allow_lazy_probe {
            match self.ensure_driver() {
                Ok(d) => {
                    let ok = d.is_initialized();
                    (Some(d), ok, "Initialized".to_owned(), None)
                }
                Err(e) => {
                    let msg = e.to_string();
                    probe_failures.push(DiagnosticProbeFailure::error("Driver", msg.clone()));
                    (None, false, "Unavailable".to_owned(), Some(msg))
                }
            }
        } else if let Some(d) = self.active_driver() {
            (Some(d), true, "Initialized".to_owned(), None)
        } else {
            (None, false, "Not initialized".to_owned(), None)
        };

        // 2. System identity metadata (passive registry fallbacks on Windows; never logs serials).
        let reg_bios_subkey = r"HARDWARE\DESCRIPTION\System\BIOS";
        let manufacturer = read_hklm_sz(reg_bios_subkey, "SystemManufacturer")
            .unwrap_or_else(|| "Unknown".to_owned());
        let model = if !self.config.product_name.trim().is_empty() {
            self.config.product_name.trim().to_owned()
        } else {
            read_hklm_sz(reg_bios_subkey, "SystemProductName")
                .unwrap_or_else(|| "Unknown".to_owned())
        };
        let bios_version = self
            .config
            .bios_version
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| read_hklm_sz(reg_bios_subkey, "BIOSVersion"))
            .unwrap_or_else(|| "Unknown".to_owned());
        let motherboard = self
            .config
            .board_product
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| "Unknown".to_owned());
        let ec_firmware_version = self
            .config
            .ec_version
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| "Unknown".to_owned());
        let windows_version = input
            .windows_version
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(read_windows_version_from_registry)
            .unwrap_or_else(|| format!("Windows ({})", std::env::consts::ARCH));
        let cpu_model = input
            .cpu_model
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                read_hklm_sz(
                    r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
                    "ProcessorNameString",
                )
            })
            .unwrap_or_else(|| "Unknown".to_owned());
        let app_version = input
            .preysense_version
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| preysense_defs::APP_VERSION.to_owned());
        let commit_revision = input
            .commit_revision
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "unknown".to_owned());
        let generated_at_utc = input
            .generated_at_utc
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format_utc_timestamp(current_unix_secs()));

        // 3. Read-only WMI probes (strictly gated behind `wmi_lane`, never lazy when disallowed).
        let can_probe_wmi = !input.is_mock_hardware
            && if input.allow_lazy_probe {
                self.has_wmi_configured()
            } else {
                self.has_initialized_wmi()
            };
        let (has_gaming_wmi, has_battery_wmi) = if can_probe_wmi {
            let g = probe_wmi_class_exists(
                &mut self.subsystems,
                &self.wmi_lane,
                self.config.clock.as_ref(),
                wmi_defs::CLASS_GAMING_FUNCTION,
                &mut probe_failures,
            );
            let b = if self.wmi_lane.is_stalled() {
                None
            } else {
                probe_wmi_class_exists(
                    &mut self.subsystems,
                    &self.wmi_lane,
                    self.config.clock.as_ref(),
                    wmi_defs::CLASS_BATTERY_CONTROL,
                    &mut probe_failures,
                )
            };
            (g, b)
        } else {
            (None, None)
        };

        let wmi_alive = can_probe_wmi && !self.wmi_lane.is_stalled();

        let supported_modes_vec: Vec<PowerMode> = if wmi_alive && has_gaming_wmi == Some(true) {
            self.query_supported_modes()
        } else {
            self.baselines
                .cached_supported_modes
                .clone()
                .unwrap_or_default()
        };
        let supported_performance_modes: Vec<String> = supported_modes_vec
            .iter()
            .map(|m| format!("{m:?}"))
            .collect();

        let active_power_mode =
            if input.active_performance_mode.is_none() && wmi_alive && has_gaming_wmi == Some(true)
            {
                self.read_power_mode()
                    .ok()
                    .or(self.baselines.last_power_mode)
            } else {
                self.baselines.last_power_mode
            };
        let active_performance_mode = input
            .active_performance_mode
            .clone()
            .or_else(|| active_power_mode.map(|m| format!("{m:?}")));

        let active_gpu_mux = if wmi_alive && has_gaming_wmi == Some(true) {
            match self.probe_gpu_mux() {
                GpuMuxProbe::Mode(mode) => Some(mode),
                GpuMuxProbe::Unsupported | GpuMuxProbe::Failed(_) => None,
            }
        } else {
            None
        };

        let (cool_boost_supported, cool_boost_enabled) = if wmi_alive {
            let (sup, en) = self.read_cool_boost_readonly();
            (sup, en.or(input.configured_cool_boost_enabled))
        } else if is_known_cool_boost_stub_model(&self.config.product_name) {
            (Some(false), input.configured_cool_boost_enabled)
        } else {
            (
                self.config.cool_boost_supported.then_some(true),
                input.configured_cool_boost_enabled,
            )
        };

        // 4. EC/ERAM/XRAM snapshot + Macan live table (read-only; rejects out-of-range ERAM bytes).
        let diag_identity = crate::diagnostics::FanReferenceIdentity::new(
            &model,
            &bios_version,
            &ec_firmware_version,
        )
        .with_board(&motherboard);
        let (ec_diagnostics, macan_live_table) =
            if let Some(drv) = driver.as_ref().filter(|_| !input.is_mock_hardware) {
                if let Ok(ec_permit) = self.acquire_transport(TransportDomain::Ec) {
                    let model_hint = self.config.resolved_eram_model();
                    let raw_snap = EcDiagnosticsReader::read_snapshot(
                        drv.as_ref(),
                        self.subsystems.acpi_provider.as_ref(),
                        &mut self.eram_region,
                        Some(model_hint),
                    );
                    let macan = matches_macan(&diag_identity).then(|| {
                        let reader = DriverEcXramReader(drv.as_ref());
                        read_macan_live_table(&reader)
                    });
                    ec_permit.complete_ok(self.monotonic_ms());
                    (ec_diagnostics_from_driver(&raw_snap), macan)
                } else {
                    (EcDiagnosticsSnapshot::default(), None)
                }
            } else {
                (EcDiagnosticsSnapshot::default(), None)
            };

        // 5. CPU MSR / MMIO / Platform 0x65C / PROCHOT / Frequencies (strictly read-only).
        let mut msr_details = PowerLimitDetails::default();
        let mut mmio_details = PowerLimitDetails::default();
        let mut platform_65c = (None, None, None);
        let mut prochot_snap: Option<(CpuProchotStatusSnapshot, Option<i32>)> = None;
        let mut freq_limits = CpuTurboFrequencyLimits::default();
        if let Some(drv) = driver.as_ref()
            && let Ok(drv_permit) = self.acquire_transport(TransportDomain::Driver)
        {
            let units = drv.read_msr(MSR_RAPL_POWER_UNIT);
            let msr = CpuPowerLimitController::read_msr_power_limits(drv.as_ref());
            if msr.success {
                msr_details = PowerLimitDetails {
                    pl1_watts: Some(msr.pl1_watts),
                    pl2_watts: Some(msr.pl2_watts),
                    tau_seconds: units
                        .map(|u| CpuPowerLimitController::decode_tau(msr.pl1_tau_raw, u)),
                    pl1_enabled: Some(msr.pl1_enabled),
                    pl2_enabled: Some(msr.pl2_enabled),
                    locked: Some(msr.msr_locked),
                };
            }
            let p65 = CpuPowerLimitController::read_msr_platform_power_limits(drv.as_ref());
            if p65.success {
                platform_65c = (
                    Some(p65.pl1_watts),
                    Some(p65.pl2_watts),
                    Some(p65.msr_locked),
                );
            }
            let mchbar_base = self.resolve_mchbar_base(drv.as_ref()).unwrap_or(0);
            if mchbar_base != 0 {
                let mmio =
                    CpuPowerLimitController::read_mmio_power_limits(drv.as_ref(), mchbar_base);
                if mmio.success {
                    mmio_details = PowerLimitDetails {
                        pl1_watts: Some(mmio.pl1_watts),
                        pl2_watts: Some(mmio.pl2_watts),
                        tau_seconds: units
                            .map(|u| CpuPowerLimitController::decode_tau(mmio.pl1_tau_raw, u)),
                        pl1_enabled: Some(mmio.pl1_enabled),
                        pl2_enabled: Some(mmio.pl2_enabled),
                        locked: Some(mmio.mmio_locked),
                    };
                }
            }
            prochot_snap = self.decode_prochot_status(drv.as_ref());
            if self
                .config
                .intel_cpu_family_model
                .or_else(IntelTccTempMasks::try_get_intel_family_model)
                .is_some()
            {
                freq_limits = crate::cpu::windows_policy::cpu_frequency_limits(Some(drv.as_ref()));
            }
            drv_permit.complete_ok(self.monotonic_ms());
        }

        // Intel EPO `.config` integrity check (strictly read-only; no local paths leaked).
        let (intel_epo_config_valid, intel_epo_status) = if input.is_mock_hardware {
            (None, None)
        } else {
            let file_exists = self
                .config
                .epo_config_path
                .as_deref()
                .map(|p| Path::new(p).is_file());
            let res = self.verify_epo_config_header();
            describe_intel_epo_check(res.as_ref().copied().map_err(String::as_str), file_exists)
        };

        // 6. Passive GPU power state, NVML/NVPCF (strictly D0-gated), and built-in display panel.
        let (has_nvidia, nv_d, nvidia_display_disabled, bios_discrete_active) =
            if input.is_mock_hardware {
                (false, None, None, None)
            } else {
                let provider = self.subsystems.power_gate.provider();
                let state = provider.query_display_power_state(NVIDIA_VENDOR_TOKEN);
                let present = state.is_some() || provider.has_single_nvidia_display_adapter();
                let disabled = provider.read_nvidia_display_disabled();
                let discrete = provider.is_discrete_gpu_only_display();
                (
                    present,
                    state.and_then(|s| u32::try_from(s).ok()),
                    disabled,
                    Some(discrete),
                )
            };
        let dgpu_active = has_nvidia && nv_d == Some(POWER_DEVICE_D0 as u32);
        let gpu_mode_caps = self.evaluate_gpu_mode_capabilities(false);
        let available_gpu_modes_summary = build_available_gpu_modes_summary(&gpu_mode_caps);

        let mut vbios_version: Option<String> = self.baselines.cached_vbios_version.clone();
        let mut default_power_limit_watts: Option<i32> = None;
        let mut enforced_power_limit_watts: Option<i32> = None;
        let mut nvml_power_range: Option<String> = None;
        let mut gpu_power_cap_summary: Option<String> = None;
        let mut gpu_power_cap_unavailable_reason: Option<String> = None;
        let mut is_mode_gpu_power_tuning_available: Option<bool> = None;
        let mut nvapi_hotspot_celsius: Option<i32> = None;
        let mut nvapi_memory_celsius: Option<i32> = None;

        let gpu_discovery_allowed = input.allow_lazy_probe
            && !input.is_mock_hardware
            && has_nvidia
            && nvidia_display_disabled != Some(true);
        if dgpu_active && !input.is_mock_hardware && !self.should_defer_background_nvidia_access() {
            if let Some(nvml) = &self.subsystems.nvml
                && let Some(lease) = nvml.acquire_if_awake(&self.subsystems.power_gate, false)
                && let Some(sample) = lease.sample_telemetry(0)
            {
                if let Some(v) = sample.vbios_version.filter(|s| !s.trim().is_empty()) {
                    self.baselines.cached_vbios_version = Some(v.clone());
                    vbios_version = Some(v);
                }
                default_power_limit_watts = sample.default_limit_watts;
                if let Some(w) = sample.default_limit_watts {
                    self.baselines.cached_gpu_default_power_limit_watts = Some(w);
                }
                enforced_power_limit_watts = sample
                    .power_limit_watts
                    .filter(|w| w.is_finite() && *w > 0.0)
                    .map(|w| w.round_ties_even() as i32);
                nvml_power_range = sample
                    .power_range_watts
                    .filter(|r| {
                        r.min_watts.is_finite() && r.max_watts.is_finite() && r.max_watts > 0.0
                    })
                    .map(|r| format_gpu_power_range_nvml(r.min_watts, r.max_watts));
                if let Some(sample_range) = sample.power_range_watts.filter(|r| {
                    r.min_watts.is_finite() && r.max_watts.is_finite() && r.max_watts > 0.0
                }) {
                    let lo = sample_range.min_watts.round_ties_even().max(1.0) as i32;
                    let hi = sample_range.max_watts.round_ties_even().max(lo as f64) as i32;
                    self.baselines
                        .cached_gpu_cap_range_watts
                        .get_or_insert((lo, hi));
                }
            }
            if gpu_discovery_allowed
                && self.subsystems.gpu_power_cap.is_none()
                && let Err(err) = self.subsystems.ensure_gpu_power_cap()
            {
                let msg = err.to_string();
                self.baselines.cached_gpu_cap_error = Some(msg.clone());
                is_mode_gpu_power_tuning_available = Some(false);
                gpu_power_cap_unavailable_reason = Some(msg);
            }
            if let Some(cap) = &self.subsystems.gpu_power_cap {
                match cap.read_for_discovery() {
                    Ok(Some(state)) => {
                        self.baselines.cached_gpu_cap_error = None;
                        is_mode_gpu_power_tuning_available = Some(true);
                        if state.maximum_watts > 0 {
                            self.baselines.cached_gpu_cap_range_watts =
                                Some((state.minimum_watts.max(1), state.maximum_watts));
                        }
                        gpu_power_cap_summary =
                            Some(format!("{}–{} W", state.minimum_watts, state.maximum_watts));
                        if enforced_power_limit_watts.is_none() {
                            enforced_power_limit_watts =
                                state.enforced_milliwatts.map(|mw| mw / 1_000);
                        }
                        self.baselines.cached_gpu_cap_state = Some(state);
                    }
                    Ok(None) => {
                        let reason =
                            "NVPCF baseline or power range unavailable in current power state."
                                .to_owned();
                        self.baselines.cached_gpu_cap_error = Some(reason.clone());
                        is_mode_gpu_power_tuning_available = Some(false);
                        gpu_power_cap_unavailable_reason = Some(reason);
                    }
                    Err(e) => {
                        self.baselines.cached_gpu_cap_error = Some(e.clone());
                        is_mode_gpu_power_tuning_available = Some(false);
                        gpu_power_cap_unavailable_reason = Some(e);
                    }
                }
            }
            nvapi_hotspot_celsius = self
                .baselines
                .last_nvapi_thermal
                .hotspot_c
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| v.round_ties_even() as i32);
            nvapi_memory_celsius = self
                .baselines
                .last_nvapi_thermal
                .memory_c
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| v.round_ties_even() as i32);
        } else if !input.is_mock_hardware {
            // Reuse the last natural D0 observation.
            if let Some(state) = &self.baselines.cached_gpu_cap_state {
                is_mode_gpu_power_tuning_available = Some(true);
                gpu_power_cap_summary =
                    Some(format!("{}–{} W", state.minimum_watts, state.maximum_watts));
                if enforced_power_limit_watts.is_none() {
                    enforced_power_limit_watts = state.enforced_milliwatts.map(|mw| mw / 1_000);
                }
            } else if let Some(err) = &self.baselines.cached_gpu_cap_error {
                is_mode_gpu_power_tuning_available = Some(false);
                gpu_power_cap_unavailable_reason = Some(err.clone());
            }
        }

        let (panel_name, current_refresh_rate, supported_rates) =
            self.read_internal_panel_details(input);

        let gpu_display_details = GpuDisplayDetails {
            vbios_version,
            panel_name,
            current_refresh_rate,
            supported_rates,
            default_power_limit_watts,
            enforced_power_limit_watts,
            power_range: nvml_power_range,
        };

        // 7. Battery charge limit, health, power, and calibration status (strictly read-only).
        let battery_limit_percent = self
            .battery_charge_limit_mode()
            .map(|m| if m.is_enabled() { 80 } else { 100 })
            .or(input.configured_battery_limit_percent)
            .unwrap_or(100);

        let (battery_calibration_state, battery_calibration_function_mask) = if wmi_alive
            && let Some(svc) = self.subsystems.battery_service.as_ref()
            && let Ok(wmi_permit) = self.wmi_lane.acquire(self.config.clock.as_ref())
        {
            let (reading, _cap) = self.read_calibration_capability(svc);
            if reading.state == BatteryHealthControlState::TemporarilyInaccessible {
                wmi_permit.complete_err(self.monotonic_ms());
            } else {
                wmi_permit.complete_ok(self.monotonic_ms());
            }
            (
                Some(format_calibration_state(reading.state)),
                reading.function_list_mask,
            )
        } else {
            (None, None)
        };

        let mut design_mwh = input.battery_design_mwh;
        let mut full_mwh = input.battery_full_charge_mwh;
        let mut cycle_count = input.battery_cycle_count;
        if wmi_alive && (design_mwh.is_none() || full_mwh.is_none() || cycle_count.is_none()) {
            if design_mwh.is_none() {
                design_mwh = query_wmi_positive_i32(
                    &mut self.subsystems,
                    &self.wmi_lane,
                    self.config.clock.as_ref(),
                    "SELECT DesignedCapacity FROM BatteryStaticData",
                    "DesignedCapacity",
                );
            }
            if full_mwh.is_none() {
                full_mwh = query_wmi_positive_i32(
                    &mut self.subsystems,
                    &self.wmi_lane,
                    self.config.clock.as_ref(),
                    "SELECT FullChargedCapacity FROM BatteryFullChargedCapacity",
                    "FullChargedCapacity",
                );
            }
            if cycle_count.is_none() {
                cycle_count = query_wmi_positive_i32(
                    &mut self.subsystems,
                    &self.wmi_lane,
                    self.config.clock.as_ref(),
                    "SELECT CycleCount FROM BatteryCycleCount",
                    "CycleCount",
                );
            }
        }

        let battery_power_watts = input.battery_power_watts.or_else(|| {
            if input.is_mock_hardware {
                return None;
            }
            self.subsystems
                .battery_power_reader
                .as_mut()
                .and_then(|reader| reader.read().power_watts)
        });

        // 8. Fans & thermal summary.
        let _ = self.sync_live_fan_variant_bit();
        let mode_byte = active_power_mode
            .unwrap_or(PowerMode::Balanced)
            .to_wmi_byte();
        let (fan_factory_ref, fan_max_cpu, fan_max_gpu, native_supported, variant_bit) =
            if let Some(profile) = self.fan_profile.as_ref() {
                let table = profile.get_factory_table(mode_byte, self.config.fan_variant_bit);
                let ref_src = format!(
                    "{} (EC {})",
                    profile.capabilities.model, profile.capabilities.ec_version
                );
                (
                    Some(ref_src),
                    table
                        .as_ref()
                        .map(|t| t.max_cpu_rpm())
                        .or(Some(profile.capabilities.max_cpu_rpm).filter(|&v| v > 0)),
                    table
                        .as_ref()
                        .map(|t| t.max_gpu_rpm())
                        .or(Some(profile.capabilities.max_gpu_rpm).filter(|&v| v > 0)),
                    Some(profile.capabilities.firmware_table_supported),
                    Some(self.config.fan_variant_bit),
                )
            } else {
                (None, None, None, None, None)
            };
        let native_active = self.has_owned_fan_table();
        let fan_control_backend = format_fan_backend_summary(
            native_active,
            self.baselines.direct_ec_boost_applied,
            input.configured_fan_backend.as_deref(),
        );
        let fallback_cpu_temp = self
            .baselines
            .last_valid_cpu
            .as_ref()
            .and_then(|c| c.temp_celsius.value)
            .filter(|&t| t > 0);
        let fallback_gpu_temp = dgpu_active
            .then(|| {
                self.baselines
                    .last_valid_gpu
                    .as_ref()
                    .and_then(|g| g.temp_celsius.value)
                    .filter(|&t| t > 0)
            })
            .flatten();

        let is_adapter_power_limit_available =
            self.adapter_power_limit.profile().map(|_| driver.is_some());
        let cpu_boost_policy_name = match input.cpu_boost_policy_ac_dc {
            Some((ac, dc)) => format_cpu_boost_policy(ac, dc),
            None => "Unavailable".to_owned(),
        };
        let power_source_label = match self.power_source() {
            PowerSourceKind::Ac => "AC",
            PowerSourceKind::Battery => "Battery",
            PowerSourceKind::Unknown => "Unknown",
        };
        let ec_hid_status = match (
            input.ec_reported_brightness,
            input.ec_backlight_enabled,
            input.ec_timeout_seconds,
        ) {
            (Some(bri), en, to) => Some(crate::diagnostics::EcHidBacklightStatus {
                brightness: bri,
                enabled: en.unwrap_or(bri > 0),
                timeout_seconds: to.unwrap_or(0),
            }),
            _ => None,
        };

        let ctx = DiagnosticHardwareContext {
            active_performance_mode,
            power_source: Some(power_source_label.to_owned()),
            configured_pl1_watts: input.configured_pl1_watts,
            configured_pl2_watts: input.configured_pl2_watts,
            configured_tau_seconds: input.configured_tau_seconds,
            is_dds_hardware_supported: gpu_mode_caps.is_dds_supported,
            is_bios_mux_hardware_supported: gpu_mode_caps.is_bios_mux_supported,
            fan_control_backend: Some(fan_control_backend),
            configured_rgb_brightness: input.configured_rgb_brightness,
            backlight_timeout_seconds: input.backlight_timeout_seconds,
            is_mock_hardware: input.is_mock_hardware,
            is_hardware_tuning_enabled: Some(driver_ok),
            supported_pl1_range: input.software_pl1_range.clone(),
            supported_pl2_range: input.software_pl2_range.clone(),
            supported_tau_range: input.software_tau_range.clone(),
            factory_mode_limits: input.factory_mode_limits.clone(),
            factory_mode_limit_source: input.factory_mode_limit_source.clone(),
            dtt_apat_diagnostics: input.dtt_apat_diagnostics.clone(),
            is_adapter_power_limit_available,
            configured_adapter_limit_watts: input.configured_adapter_limit_watts,
            is_mode_gpu_power_tuning_available,
            gpu_power_cap_summary,
            gpu_power_cap_unavailable_reason,
            factory_gpu_power_limit_watts: input.factory_gpu_power_limit_watts,
            configured_gpu_power_limit_watts: input.configured_gpu_power_limit_watts,
            enforced_gpu_power_limit_watts: enforced_power_limit_watts,
            is_bios_discrete_gpu_active: bios_discrete_active,
            active_gpu_mux_mode: active_gpu_mux.map(|m| match m {
                GpuMuxMode::Optimus => 0,
                GpuMuxMode::Discrete => 1,
                GpuMuxMode::Automatic => 2,
            }),
            gpu_mux_mode_name: active_gpu_mux.map(|m| gpu_mux_mode_name(m).to_owned()),
            available_gpu_modes_summary,
            nvidia_display_disabled,
            is_dds_available: gpu_mode_caps.is_dds_supported,
            is_gpu_detection_pending: false,
            gpu_diagnostics_summary: Some(gpu_mode_caps.diagnostics_summary().to_owned()),
            is_rgb_available: input.is_rgb_available,
            keyboard_lighting_capability_state: input.keyboard_lighting_capability_state,
            lighting_device_summaries: input.lighting_device_summaries.clone(),
            lighting_transports_summary: input.lighting_transports_summary.clone(),
            brightness_source_label: input.brightness_source_label.clone(),
            uses_ec_backlight_brightness: input.uses_ec_backlight_brightness,
            backlight_timeout_owner: input.backlight_timeout_owner.clone(),
            configured_fan_backend: input.configured_fan_backend.clone(),
            fan_factory_reference_source: fan_factory_ref,
            fan_cooling_variant_bit: variant_bit,
            fan_cooling_variant_source: if variant_bit.is_some() {
                match self.baselines.fan_variant_source {
                    FanVariantSource::None => FanVariantSource::AssumedDefaultVariant0,
                    resolved => resolved,
                }
            } else {
                FanVariantSource::None
            },
            fan_factory_max_cpu_rpm: fan_max_cpu,
            fan_factory_max_gpu_rpm: fan_max_gpu,
            cool_boost_supported,
            cool_boost_enabled,
            native_fan_table_active: native_active,
            native_fan_table_supported: native_supported,
            cpu_temperature_c: fallback_cpu_temp,
            gpu_temperature_c: fallback_gpu_temp,
            supported_performance_modes,
            probe_failures,
            prochot_tj_max_celsius: prochot_snap.map(|(s, _)| s.tj_max_celsius),
            prochot_effective_celsius: prochot_snap.map(|(s, _)| s.effective_celsius),
            prochot_factory_celsius: prochot_snap.map(|(s, _)| s.factory_celsius),
            prochot_tcc_offset_celsius: prochot_snap.and_then(|(_, off)| off),
            prochot_locked: prochot_snap.map(|(s, _)| s.locked),
            prochot_writable: prochot_snap.map(|(s, _)| s.can_write),
            cpu_p_core_base_mhz: freq_limits.performance_base_mhz,
            cpu_p_core_turbo_mhz: freq_limits.performance_mhz,
            cpu_e_core_base_mhz: freq_limits.efficiency_base_mhz,
            cpu_e_core_turbo_mhz: freq_limits.efficiency_mhz,
            intel_epo_config_valid,
            intel_epo_status,
            factory_mode_tau_seconds: input.factory_mode_tau_seconds.clone(),
            nvapi_hotspot_celsius,
            nvapi_memory_celsius,
            battery_power_watts,
            battery_calibration_state,
            battery_calibration_function_mask,
            ..Default::default()
        };

        let probe = RuntimeDiagnosticsProbeSnapshot {
            manufacturer,
            model,
            bios_version,
            motherboard,
            ec_firmware_version,
            windows_version,
            app_version,
            commit_revision,
            cpu_model,
            gpu_models: input.gpu_models.clone(),
            driver_ok,
            driver_status,
            driver_error,
            has_gaming_wmi,
            has_battery_wmi,
            has_nvidia,
            nvidia_d_state: nv_d,
            battery_limit_percent,
            battery_health_mwh: (design_mwh, full_mwh, cycle_count),
            recent_errors: input.recent_errors.clone(),
            cpu_boost_policy_name,
            ec_diagnostics,
            msr_details,
            mmio_details,
            platform_65c,
            gpu_display_details,
            ec_hid_status,
            macan_live_table,
            generated_at_utc,
        };

        collect_diagnostics(&probe, &ctx)
    }

    /// Strictly read-only lookup of the verified factory fan table for `mode`.
    pub fn factory_fan_table(
        &self,
        mode: PowerMode,
    ) -> Option<(
        crate::fans::types::FactoryFanTable,
        crate::fans::types::FanHardwareCapabilities,
    )> {
        let profile = self.fan_profile.as_ref()?;
        let table = profile.get_factory_table(mode.to_wmi_byte(), self.config.fan_variant_bit)?;
        let caps = profile.capabilities.for_factory_table(&table);
        Some((table, caps))
    }

    /// Strictly read-only lookup of the cached Compal ROM fan curve for `mode`.
    pub fn rom_fan_curve(&self, mode: PowerMode) -> Option<CompalFanCurve> {
        self.compal_fan_adapter.get_curve(mode.to_wmi_byte())
    }

    /// Strictly read-only qualification of Compal PECM ROM-boost systems (`PHN16-72` / `PT314-51s`).
    /// Performs zero EC writes; caches the verified calibration once qualified.
    pub fn qualify_compal_rom_boost(&mut self) -> Option<CompalCalibration> {
        if let Some(cal) = self.compal_fan_adapter.calibration() {
            return Some(cal);
        }
        let identity = self.config.fan_identity();
        if !FanHardwareProfileRegistry::supports_rom_boost(Some(&identity)) {
            return None;
        }
        let verified_pecm_base = self
            .subsystems
            .acpi_provider
            .get_acpi_table(b"DSDT")
            .and_then(|dsdt| find_region_base_in_dsdt(&dsdt, b"PECM"));
        let driver = self.ensure_driver().ok()?;
        let slot = DriverPhysMemSlot {
            driver: driver.as_ref(),
            writes: 0,
        };
        self.compal_fan_adapter
            .try_qualify(Some(&identity), &slot, verified_pecm_base)
            .ok()
    }

    /// Qualifies Compal PECM ROM boost on demand (read-only) and returns `mode`'s ROM curve.
    pub fn rom_fan_curve_or_qualify(&mut self, mode: PowerMode) -> Option<CompalFanCurve> {
        let _ = self.qualify_compal_rom_boost()?;
        self.rom_fan_curve(mode)
    }

    /// Queries live `BatteryControl` calibration support on demand (never during tray idle),
    /// gated behind `#188`'s WMI stall lane.
    /// Applies JSON-only `AdvancedCpuTuning` per-physical-P-core max ratio overrides
    /// through the single owned `DriverBackend` instance (processor-dependent; no BIOS/EC hardcode).
    pub fn apply_advanced_cpu_tuning(
        &mut self,
        requests: &[(String, Option<i32>)],
    ) -> Result<usize, String> {
        if !preysense_driver::msr::CpuAdvancedTuning::is_qualified_platform() {
            return Err("Advanced CPU tuning is unavailable for this CPU.".to_owned());
        }
        let driver = self.ensure_driver().map_err(|e| e.to_string())?;
        preysense_driver::msr::CpuAdvancedTuning::apply(driver.as_ref(), requests)
    }

    pub fn battery_calibration_status(
        &self,
    ) -> Option<(u8, preysense_contracts::RuntimeCapabilityState)> {
        let svc = self.subsystems.battery_service.as_ref()?;
        let Ok(wmi_permit) = self.wmi_lane.acquire(self.config.clock.as_ref()) else {
            return Some((
                0,
                preysense_contracts::RuntimeCapabilityState::TemporarilyInaccessible,
            ));
        };
        let (reading, cap) = self.read_calibration_capability(svc);
        if reading.state == BatteryHealthControlState::TemporarilyInaccessible {
            wmi_permit.complete_err(self.monotonic_ms());
        } else {
            wmi_permit.complete_ok(self.monotonic_ms());
        }
        Some((reading.function_list_mask.unwrap_or(0), cap.runtime_state))
    }

    /// Captures live pre-game global tuning state for `GameSessionCoordinator` without
    /// starting a stopped driver or waking a sleeping dGPU.
    pub fn capture_global_tuning_snapshot(
        &mut self,
        fallback_mode: PowerMode,
        cpu_boost_mode: i32,
    ) -> crate::games::GlobalTuningSnapshot {
        let power_mode = self
            .read_power_mode()
            .ok()
            .or(self.baselines.last_power_mode)
            .unwrap_or(fallback_mode)
            .to_wmi_byte();

        let (cpu_pl1_watts, cpu_pl2_watts, cpu_tau_seconds) =
            if let Some(driver) = self.active_driver() {
                let mchbar = self.resolve_mchbar_base(driver.as_ref());
                game_limits::GameCpuLimits::read(driver.as_ref(), mchbar)
                    .map(|limits| {
                        let values = limits.effective();
                        (
                            values.pl1_watts,
                            values.pl2_watts,
                            values.tau_seconds.round() as i32,
                        )
                    })
                    .unwrap_or_default()
            } else {
                (0, 0, 0)
            };

        let gpu_power_limit_watts = self
            .baselines
            .owned_gpu_cap
            .as_ref()
            .and_then(|state| state.cap_milliwatts)
            .map(|mw| mw / 1_000);

        let fan_mode = self.baselines.last_fan_mode.unwrap_or(FanControlMode::Auto);

        crate::games::GlobalTuningSnapshot {
            power_mode,
            cpu_pl1_watts,
            cpu_pl2_watts,
            cpu_tau_seconds,
            cpu_boost_mode,
            gpu_power_limit_watts,
            fan_mode,
        }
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
        let raw = self.read_power_mode_byte()?;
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

        self.apply_power_mode(mode)
    }

    fn set_fan_mode(
        &mut self,
        mode: FanControlMode,
    ) -> Result<FanControlMode, HardwareBackendError> {
        let mut table_restore_err: Option<String> = None;
        if matches!(mode, FanControlMode::Auto | FanControlMode::Max) {
            self.software_hybrid_baseline_mode = None;
            self.software_last_applied_percent = None;
            self.software_last_applied_rpm = None;
            self.software_last_native_recheck_ms = 0;
            self.software_native_auto_applied = false;
        }
        let payload = match mode {
            FanControlMode::Auto => WMI_FAN_BEHAVIOR_AUTO,
            FanControlMode::Max => WMI_FAN_BEHAVIOR_MAX,
            FanControlMode::Custom => WMI_FAN_BEHAVIOR_CUSTOM,
        };
        // On Auto/Max handoff, leave any prior Max/Custom behavior before restoring
        // factory tables on families that require both fans in OEM Auto (Compass,
        // Discovery, ZPC). Matches C# v3.4.8.5 MainViewModel.Fans.cs.
        let mut wmi_res = None;
        if mode == FanControlMode::Auto {
            wmi_res = Some(self.exec_gaming_wmi(wmi_defs::METHOD_SET_FAN_BEHAVIOR, payload));
        } else if mode == FanControlMode::Max && self.has_owned_fan_table() {
            let _ = self.restore_auto_fan_behavior();
        }
        if matches!(mode, FanControlMode::Auto | FanControlMode::Max)
            && self.has_owned_fan_table()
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
        let wmi_res = wmi_res
            .unwrap_or_else(|| self.exec_gaming_wmi(wmi_defs::METHOD_SET_FAN_BEHAVIOR, payload));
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

        struct TrackingWmi<'a> {
            inner: &'a mut dyn SendDirectEcBoostWmiAdapter,
            entered_custom: bool,
        }
        impl DirectEcBoostWmiAdapter for TrackingWmi<'_> {
            fn ensure_custom_fan_behavior(&mut self) -> bool {
                let ok = self.inner.ensure_custom_fan_behavior();
                if ok {
                    self.entered_custom = true;
                }
                ok
            }
            fn last_custom_speeds(&self) -> Option<(u8, u8)> {
                self.inner.last_custom_speeds()
            }
            fn note_direct_fan_speeds(&mut self, cpu: u8, gpu: u8) {
                self.inner.note_direct_fan_speeds(cpu, gpu);
            }
            fn invalidate_fan_targets(&mut self) {
                self.inner.invalidate_fan_targets();
            }
            fn system_identity(&self) -> FanReferenceIdentity {
                self.inner.system_identity()
            }
        }

        if self
            .fan_profile
            .as_ref()
            .is_some_and(|p| p.profile_id == "Etron")
        {
            let ec_permit = self.acquire_transport(TransportDomain::Ec)?;
            let driver = match self.ensure_driver() {
                Ok(d) => d,
                Err(e) => {
                    ec_permit.complete_err(self.monotonic_ms());
                    return Err(e);
                }
            };
            self.sync_shared_driver();
            let Some(etron) = self.etron_fan_adapter.take() else {
                ec_permit.complete_err(self.monotonic_ms());
                return Err(HardwareBackendError::Unsupported(
                    "Etron direct EC fan boost adapter absent.".to_string(),
                ));
            };
            let group = match etron.try_qualify() {
                Ok(g) => g,
                Err(err) => {
                    self.etron_fan_adapter = Some(etron);
                    ec_permit.complete_err(self.monotonic_ms());
                    return Err(HardwareBackendError::TemporarilyUnavailable(err));
                }
            };
            self.baselines.fan_variant_source = FanVariantSource::DirectEcXramSelector;
            if self.config.fan_variant_bit != group {
                self.config.fan_variant_bit = group;
                self.software_live_factory = None;
                self.software_last_applied_rpm = None;
                self.software_hybrid_baseline_mode = None;
            }
            let Some(mode) = self.current_power_mode_byte() else {
                self.etron_fan_adapter = Some(etron);
                ec_permit.complete_err(self.monotonic_ms());
                return Err(HardwareBackendError::TemporarilyUnavailable(
                    "Active WMI power mode unavailable for Etron direct EC fan boost.".to_string(),
                ));
            };
            let Some(mut wmi_adapter) = self.subsystems.direct_ec_wmi_adapter.take() else {
                self.etron_fan_adapter = Some(etron);
                ec_permit.complete_err(self.monotonic_ms());
                return Err(HardwareBackendError::Unsupported(
                    "Etron direct EC WMI handoff adapter absent.".to_string(),
                ));
            };
            let mut slot = DriverPhysMemSlot {
                driver: driver.as_ref(),
                writes: 0,
            };
            let (ok, wmi_entered_custom) = {
                let mut tracked = TrackingWmi {
                    inner: wmi_adapter.as_mut(),
                    entered_custom: false,
                };
                let ok = etron.try_set_boost(
                    &mut slot,
                    &mut tracked,
                    mode,
                    group,
                    clamped_cpu,
                    clamped_gpu,
                );
                (ok, tracked.entered_custom)
            };
            let write_count = slot.writes;
            self.etron_fan_adapter = Some(etron);
            self.subsystems.direct_ec_wmi_adapter = Some(wmi_adapter);
            if ok {
                ec_permit.complete_ok(self.monotonic_ms());
                self.baselines.direct_ec_boost_applied = true;
                self.baselines.last_fan_mode = Some(FanControlMode::Custom);
                return Ok((clamped_cpu, clamped_gpu));
            }
            ec_permit.complete_err(self.monotonic_ms());
            if write_count > 0 || wmi_entered_custom {
                let restored = self.restore_auto_fan_behavior();
                if restored {
                    return Err(HardwareBackendError::Failed(
                        "Etron direct EC fan boost write failed; restored OEM Auto fan mode."
                            .to_string(),
                    ));
                }
                self.baselines.direct_ec_boost_applied = true;
                self.baselines.last_fan_mode = Some(FanControlMode::Custom);
                return Err(HardwareBackendError::PartialFailure(
                    "Etron direct EC fan boost write failed mid-transaction and OEM Auto restore could not be confirmed."
                        .to_string(),
                ));
            }
            return Err(HardwareBackendError::Failed(
                "Etron direct EC fan boost rejected before EC write.".to_string(),
            ));
        }

        if self.subsystems.direct_ec_fan_boost.is_none() && self.can_qualify_direct_ec_fan_boost() {
            let ec_permit = self.acquire_transport(TransportDomain::Ec)?;
            let driver = match self.ensure_driver() {
                Ok(d) => d,
                Err(e) => {
                    ec_permit.complete_err(self.monotonic_ms());
                    return Err(e);
                }
            };
            let _ = self.ensure_direct_ec_fan_boost(driver.as_ref());
            ec_permit.complete_ok(self.monotonic_ms());
        }

        if self.subsystems.direct_ec_fan_boost.is_none() {
            if self.compal_fan_adapter.calibration().is_some()
                || self.qualify_compal_rom_boost().is_some()
            {
                let step_cpu = (clamped_cpu / 10) * 10;
                let step_gpu = (clamped_gpu / 10) * 10;
                let ec_permit = self.acquire_transport(TransportDomain::Ec)?;
                let driver = match self.ensure_driver() {
                    Ok(d) => d,
                    Err(e) => {
                        ec_permit.complete_err(self.monotonic_ms());
                        return Err(e);
                    }
                };
                let Some(mut wmi_adapter) = self.subsystems.direct_ec_wmi_adapter.take() else {
                    ec_permit.complete_err(self.monotonic_ms());
                    return Err(HardwareBackendError::Unsupported(
                        "Compal PECM WMI handoff adapter absent.".to_string(),
                    ));
                };
                let mut slot = DriverPhysMemSlot {
                    driver: driver.as_ref(),
                    writes: 0,
                };
                let ok = self.compal_fan_adapter.try_set_boost(
                    &mut slot,
                    wmi_adapter.as_mut(),
                    step_cpu,
                    step_gpu,
                );
                self.subsystems.direct_ec_wmi_adapter = Some(wmi_adapter);
                if ok {
                    ec_permit.complete_ok(self.monotonic_ms());
                    self.baselines.direct_ec_boost_applied = true;
                    self.baselines.last_fan_mode = Some(FanControlMode::Custom);
                    return Ok((step_cpu, step_gpu));
                }
                ec_permit.complete_err(self.monotonic_ms());
                // `try_set_boost` may have switched WMI fan behavior to Custom before the PECM
                // ownership check failed, so always hand the fans back to OEM Auto and keep the
                // dirty flag set when that cannot be confirmed so resume/shutdown retry.
                let restored = self.restore_auto_fan_behavior();
                if !restored {
                    self.baselines.direct_ec_boost_applied = true;
                }
                return Err(HardwareBackendError::Failed(if restored {
                    "Compal PECM fan boost write failed; restored OEM Auto fan mode.".to_string()
                } else {
                    "Compal PECM fan boost write failed and OEM Auto restore could not be confirmed."
                        .to_string()
                }));
            }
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
        let (ok, wmi_entered_custom) = {
            let mut tracked = TrackingWmi {
                inner: wmi_adapter.as_mut(),
                entered_custom: false,
            };
            let ok =
                direct_ec.set_fan_speeds(&mut slot, &mut tracked, clamped_cpu, clamped_gpu);
            (ok, tracked.entered_custom)
        };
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

        // If any EC byte was written OR WMI switched to Custom before ownership verification
        // failed, attempt Auto rollback (and full table restore for Hybrid baseline) honestly.
        let _ = eram_base;
        if write_count > 0 || wmi_entered_custom {
            let restored = if self.software_hybrid_baseline_mode.is_some() {
                self.set_fan_mode(FanControlMode::Auto).is_ok()
            } else {
                self.restore_auto_fan_behavior()
            };
            if restored {
                self.software_hybrid_baseline_mode = None;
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
        let Some(current_enabled) = self.probe_cool_boost_state()? else {
            return Err(HardwareBackendError::Unsupported(
                "CoolBoost state query returned an unsupported byte.".to_string(),
            ));
        };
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

        // Return both fans to OEM Auto before restoring native tables (Compass,
        // Discovery, ZPC require both fans in Auto). Matches C# v3.4.8.5.
        let auto_ok = self.restore_auto_fan_behavior();
        if self.has_owned_fan_table() {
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
        Ok(decode_gpu_mux_readback(out))
    }

    fn write_gpu_mux(&mut self, mux: GpuMuxMode) -> Result<GpuMuxMode, HardwareBackendError> {
        self.exec_gaming_wmi(
            wmi_defs::METHOD_SET_MISC_SETTING,
            gpu_mux_write_payload(mux),
        )?;
        let readback = self.read_gpu_mux()?;
        if readback != Some(mux) {
            return Err(HardwareBackendError::Failed(format!(
                "GPU MUX write readback mismatch: requested {mux:?}, got {readback:?}."
            )));
        }
        Ok(mux)
    }

    fn sample_telemetry(&mut self, demand: TelemetryDemand, now_ns: u64) -> TelemetrySnapshot {
        // Zero-demand short circuit: zero sensor, driver, battery, or GPU probes.
        if demand.is_empty() || self.baselines.suspended {
            return TelemetrySnapshot::default();
        }

        let metrics = self.resolved_sample_metrics(demand);
        self.reconcile_overlay_resources(demand);
        let power_source = self.power_source();

        let mut cpu = CpuTelemetry {
            pl1_watts: TelemetrySample::unavailable(now_ns),
            pl2_watts: TelemetrySample::unavailable(now_ns),
            voltage: TelemetrySample::unavailable(now_ns),
            active_clock_mhz: TelemetrySample::unavailable(now_ns),
            effective_clock_mhz: TelemetrySample::unavailable(now_ns),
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
        let need_cpu_voltage = metrics.contains(TelemetryMetrics::CPU_VOLTAGE);
        let need_cpu_limits = metrics.contains(TelemetryMetrics::CPU_POWER_LIMIT);
        let need_cpu_clocks = metrics_need_cpu_clocks(metrics);
        let need_driver = metrics_need_driver(metrics);

        if need_cpu_usage
            && let Some(times) = read_system_cpu_times()
            && let Some(usage) = self.cpu_usage_monitor.sample_aggregate(now_ns, times)
        {
            cpu.usage_percent = TelemetrySample::fresh(f32::from(usage.total_usage), now_ns);
        }

        let mut clock_driver = None;
        let mut pkg_temp_c: Option<i32> = None;
        let mut ec_thermal: Option<EcThermalTelemetry> = None;
        let mut driver_or_ec_stalled = false;
        let mut ec_lane_stalled = false;
        if need_driver {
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
                clock_driver = Some(Arc::clone(&driver));
                if need_cpu_thermal {
                    let thermal = self
                        .cpu_telemetry
                        .read_package_thermal_status(driver.as_ref());
                    pkg_temp_c = thermal.temperature_c;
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
                if need_cpu_voltage
                    && let Some(volts) = self.cpu_telemetry.read_core_voltage_vid(
                        driver.as_ref(),
                        self.config
                            .intel_cpu_family_model
                            .or_else(IntelTccTempMasks::try_get_intel_family_model),
                    )
                {
                    cpu.voltage = TelemetrySample::fresh(volts, now_ns);
                }
                if need_cpu_limits {
                    let mchbar = self
                        .baselines
                        .cached_mchbar
                        .or_else(|| self.resolve_mchbar_base(driver.as_ref()));
                    let (pl1, pl2) = read_observed_cpu_power_limits(driver.as_ref(), mchbar);
                    if let Some(watts) = pl1 {
                        cpu.pl1_watts = TelemetrySample::fresh(watts, now_ns);
                    }
                    if let Some(watts) = pl2 {
                        cpu.pl2_watts = TelemetrySample::fresh(watts, now_ns);
                    }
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
                                let stage = DriverPhysMemAccess::read_physical_byte(
                                    driver.as_ref(),
                                    base + registers::eram::FAN_STAGE_OFFSET as u64,
                                )
                                .filter(|&v| v <= 11);
                                ec_thermal = Some(EcThermalTelemetry {
                                    cpu_temp_c: ec_cpu_temp,
                                    gpu_temp_c: None,
                                    cpu_rpm: ec_cpu_rpm.map(|v| v as i32),
                                    gpu_rpm: ec_gpu_rpm.map(|v| v as i32),
                                    fan_stage: stage.map(i32::from),
                                    dgpu_active: false,
                                });
                                if let Some(t) = ec_cpu_temp {
                                    cpu.temp_celsius = TelemetrySample::fresh(t, now_ns);
                                }
                                if let Some(rpm) = ec_cpu_rpm {
                                    fans.cpu_rpm = TelemetrySample::fresh(rpm, now_ns);
                                }
                                if let Some(rpm) = ec_gpu_rpm {
                                    fans.gpu_rpm = TelemetrySample::fresh(rpm, now_ns);
                                }
                                if let Some(stage) = stage {
                                    fans.native_stage = TelemetrySample::fresh(stage, now_ns);
                                }
                            }
                        }
                        ec_permit.complete_ok(self.monotonic_ms());
                    } else {
                        ec_lane_stalled = true;
                    }
                }
                driver_permit.complete_ok(self.monotonic_ms());
            } else {
                driver_or_ec_stalled = true;
            }
        }

        // Read-only WMI `GetGamingSysInfo` fallback ONLY for missing requested channels when
        // driver/ERAM did not supply valid readings (never WMI fan-percentage writes).
        if need_cpu_temp
            && cpu.temp_celsius.value.is_none()
            && let Some(t) = prefer_cpu_temperature(
                ec_thermal.as_ref(),
                pkg_temp_c,
                Some(|| self.read_wmi_sysinfo_sensor(wmi_defs::SENSOR_CPU_TEMP)),
            )
        {
            cpu.temp_celsius = TelemetrySample::fresh(t, now_ns);
        }
        if (need_cpu_rpm && fans.cpu_rpm.value.is_none())
            || (need_gpu_rpm && fans.gpu_rpm.value.is_none())
        {
            let selected = prefer_fan_rpms(
                ec_thermal.as_ref(),
                need_cpu_rpm,
                need_gpu_rpm,
                |want_c, want_g| {
                    let wc = want_c
                        .then(|| {
                            self.read_wmi_sysinfo_sensor(wmi_defs::SENSOR_CPU_FAN_RPM)
                                .filter(|&v| (0..=15_000).contains(&v))
                        })
                        .flatten();
                    let wg = want_g
                        .then(|| {
                            self.read_wmi_sysinfo_sensor(wmi_defs::SENSOR_GPU_FAN_RPM)
                                .filter(|&v| (0..=15_000).contains(&v))
                        })
                        .flatten();
                    (wc, wg)
                },
            );
            if need_cpu_rpm
                && fans.cpu_rpm.value.is_none()
                && let Some(rpm) = selected.cpu
            {
                fans.cpu_rpm = TelemetrySample::fresh(rpm as u32, now_ns);
            }
            if need_gpu_rpm
                && fans.gpu_rpm.value.is_none()
                && let Some(rpm) = selected.gpu
            {
                fans.gpu_rpm = TelemetrySample::fresh(rpm as u32, now_ns);
            }
        }

        // Preserve prior readings as Stale when EC/driver lane was in-flight/stalled and no
        // fresh fallback sample was obtained.
        if ec_lane_stalled {
            if need_cpu_temp && cpu.temp_celsius.value.is_none() {
                cpu.temp_celsius = stale_or_unavailable(
                    self.baselines
                        .last_valid_cpu
                        .as_ref()
                        .map(|c| c.temp_celsius),
                    now_ns,
                );
            }
            if need_cpu_rpm && fans.cpu_rpm.value.is_none() {
                fans.cpu_rpm = stale_or_unavailable(
                    self.baselines.last_valid_fans.as_ref().map(|f| f.cpu_rpm),
                    now_ns,
                );
            }
            if need_gpu_rpm && fans.gpu_rpm.value.is_none() {
                fans.gpu_rpm = stale_or_unavailable(
                    self.baselines.last_valid_fans.as_ref().map(|f| f.gpu_rpm),
                    now_ns,
                );
            }
            if need_cpu_rpm || need_gpu_rpm {
                fans.native_stage = stale_or_unavailable(
                    self.baselines
                        .last_valid_fans
                        .as_ref()
                        .map(|f| f.native_stage),
                    now_ns,
                );
            }
        }
        if driver_or_ec_stalled {
            if let Some(prev_cpu) = self.baselines.last_valid_cpu.as_ref() {
                if need_cpu_temp && cpu.temp_celsius.value.is_none() {
                    cpu.temp_celsius = stale_or_unavailable(Some(prev_cpu.temp_celsius), now_ns);
                }
                if need_cpu_power {
                    cpu.package_power_watts =
                        stale_or_unavailable(Some(prev_cpu.package_power_watts), now_ns);
                }
                if need_cpu_thermal {
                    cpu.tj_max_celsius =
                        stale_or_unavailable(Some(prev_cpu.tj_max_celsius), now_ns);
                    cpu.effective_thermal_limit_celsius =
                        stale_or_unavailable(Some(prev_cpu.effective_thermal_limit_celsius), now_ns);
                    cpu.throttle_reasons =
                        stale_or_unavailable(Some(prev_cpu.throttle_reasons), now_ns);
                }
                if need_cpu_voltage {
                    cpu.voltage = stale_or_unavailable(Some(prev_cpu.voltage), now_ns);
                }
                if need_cpu_limits {
                    cpu.pl1_watts = stale_or_unavailable(Some(prev_cpu.pl1_watts), now_ns);
                    cpu.pl2_watts = stale_or_unavailable(Some(prev_cpu.pl2_watts), now_ns);
                }
                if need_cpu_clocks {
                    cpu.active_clock_mhz =
                        stale_or_unavailable(Some(prev_cpu.active_clock_mhz), now_ns);
                    cpu.effective_clock_mhz =
                        stale_or_unavailable(Some(prev_cpu.effective_clock_mhz), now_ns);
                }
            }
            if let Some(prev_fans) = self.baselines.last_valid_fans.as_ref() {
                if need_cpu_rpm && fans.cpu_rpm.value.is_none() {
                    fans.cpu_rpm = stale_or_unavailable(Some(prev_fans.cpu_rpm), now_ns);
                }
                if need_gpu_rpm && fans.gpu_rpm.value.is_none() {
                    fans.gpu_rpm = stale_or_unavailable(Some(prev_fans.gpu_rpm), now_ns);
                }
                if need_cpu_rpm || need_gpu_rpm {
                    fans.native_stage =
                        stale_or_unavailable(Some(prev_fans.native_stage), now_ns);
                }
            }
        }
        if need_cpu_rpm || need_gpu_rpm {
            merge_fresh_fans(&mut self.baselines.last_valid_fans, &fans);
        }

        if need_cpu_clocks && !self.baselines.suspended {
            if let Some(driver) = clock_driver
                && !self.cpu_clock_worker.is_busy()
            {
                self.cpu_clock_worker.request_sample(
                    metrics.contains(TelemetryMetrics::CPU_EFFECTIVE_CLOCK),
                    driver,
                    self.transport_health.clone(),
                    Arc::clone(&self.config.clock),
                    self.config.resolved_tcc_masks(),
                    self.config.resolved_has_known_tcc_offset_width(),
                );
            }
            if let Some(clocks) = self.cpu_clock_worker.latest(
                now_ns,
                (crate::telemetry::DEFAULT_STALE_SNAPSHOT_SECS * 1_000_000_000.0) as u64,
            ) {
                if metrics.contains(TelemetryMetrics::CPU_CLOCK)
                    && let Some(active) = clocks.active_mhz
                {
                    cpu.active_clock_mhz = TelemetrySample::fresh(active, now_ns);
                }
                if metrics.contains(TelemetryMetrics::CPU_EFFECTIVE_CLOCK)
                    && let Some(effective) = clocks.effective_mhz
                {
                    cpu.effective_clock_mhz = TelemetrySample::fresh(effective, now_ns);
                }
            }
        } else if !need_cpu_clocks {
            self.cpu_clock_worker.invalidate();
        }

        if need_driver {
            merge_fresh_cpu(&mut self.baselines.last_valid_cpu, &cpu);
        }

        let gpu = if !self.gpu_sampling_needed(demand, metrics) {
            GpuTelemetry::default()
        } else {
            self.sample_gpu_telemetry(demand, metrics, now_ns)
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
        let (reading, mut cap) = self.read_calibration_capability(svc);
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
            if !res.capability.has_battery_control_wmi_class {
                wmi_permit.complete_ok(self.monotonic_ms());
                return Err(HardwareBackendError::Unsupported(res.message));
            }
            match res.reading.as_ref().map(|r| r.state) {
                Some(BatteryHealthControlState::Full | BatteryHealthControlState::Optimized) => {
                    wmi_permit.complete_ok(self.monotonic_ms());
                    Ok(BatteryCalibrationState::Idle)
                }
                Some(BatteryHealthControlState::TemporarilyInaccessible) => {
                    wmi_permit.complete_err(self.monotonic_ms());
                    Err(HardwareBackendError::TemporarilyUnavailable(
                        "Battery calibration status is temporarily inaccessible.".into(),
                    ))
                }
                Some(BatteryHealthControlState::Unknown) | None => {
                    wmi_permit.complete_err(self.monotonic_ms());
                    Err(HardwareBackendError::Failed(
                        "Could not verify battery calibration status.".into(),
                    ))
                }
                _ => {
                    wmi_permit.complete_err(self.monotonic_ms());
                    Err(HardwareBackendError::Failed(res.message))
                }
            }
        }
    }

    fn shutdown_and_restore(&mut self) -> Result<(), HardwareBackendError> {
        if self.baselines.shutdown_done {
            return Ok(());
        }
        self.cpu_clock_worker.stop();
        let mut errors: Vec<String> = Vec::new();
        let mut needs_driver_for_retry = false;

        // 1. Restore fans only when this session mutated fan state or owns a native EC table.
        self.software_fan_loop.disarm();
        self.software_hybrid_baseline_mode = None;
        self.software_last_applied_percent = None;
        self.software_last_applied_rpm = None;
        self.software_last_native_recheck_ms = 0;
        let fans_dirty = self.has_owned_fan_table()
            || self.baselines.direct_ec_boost_applied
            || matches!(
                self.baselines.last_fan_mode,
                Some(FanControlMode::Max | FanControlMode::Custom)
            );
        if fans_dirty && let Err(e) = self.restore_factory_fans() {
            needs_driver_for_retry = self.has_owned_fan_table();
            errors.push(format!("fans: {e}"));
        }

        // 2. Restore modified CPU power limits without starting a stopped driver.
        if let Some(driver) = self.active_driver() {
            if self.baselines.cpu_limits.is_some() {
                let mchbar = self.resolve_mchbar_base(driver.as_ref());
                if let Err(error) = self.baselines.restore_limits(driver.as_ref(), mchbar) {
                    needs_driver_for_retry = true;
                    errors.push(format!("CPU power limits: {}", error.status()));
                }
            }
            // PROCHOT (MSR 0x1A2) is set-and-forget: do not revert on shutdown.
            self.baselines.cpu_prochot_msr_1a2 = None;
        } else if self.baselines.cpu_limits.is_some() {
            needs_driver_for_retry = true;
            errors.push("cpu_restore: driver unavailable; baselines remain dirty".to_string());
        }

        // 3. Never wake NVIDIA to restore a managed cap.
        if self.baselines.owned_gpu_cap.is_some() || self.baselines.pending_gpu_cap.is_some() {
            let req = self.baselines.next_req_id();
            let release = self.set_gpu_power_cap_watts(req, StateGeneration(0), None);
            if !matches!(
                release.outcome,
                CommandOutcome::Applied | CommandOutcome::NoOp
            ) {
                errors.push(
                    "gpu_power_cap: could not release the owned cap without waking NVIDIA"
                        .to_owned(),
                );
            }
        }

        // 4. Release NVML / NVAPI thermal handles and stop lighting engine.
        self.release_gpu_resources_for_sleep();
        self.subsystems.lighting.stop();
        self.subsystems.scheduler.request_shutdown();

        // 5. Close driver handle and stop SCM service ONLY if PreySenseOwned (never ExternalAttached).
        // Both native fan tables and CPU limits require the open driver for recovery.
        if !needs_driver_for_retry {
            self.baselines.verified_eram_base = None;
            self.baselines.eram_probe_retry_after_ms = None;
            self.subsystems.driver_factory = None;
            let driver_to_shutdown = self.subsystems.driver.take();
            self.sync_shared_driver();
            if let Some(driver) = driver_to_shutdown
                && let Err(e) = driver.shutdown()
            {
                self.subsystems.driver = Some(driver);
                self.sync_shared_driver();
                errors.push(format!("driver: {e}"));
            }
        }

        if errors.is_empty() {
            self.baselines.shutdown_done = true;
            Ok(())
        } else {
            Err(HardwareBackendError::PartialFailure(errors.join("; ")))
        }
    }
}

impl ProductionHardwareBackend {
    fn read_wmi_sysinfo_sensor(&mut self, sensor_id: u32) -> Option<i32> {
        if !self.has_wmi_configured() || self.wmi_lane.is_stalled() {
            return None;
        }
        let raw = self
            .exec_gaming_wmi(
                wmi_defs::METHOD_GET_SYSTEM_INFO,
                0x0001u64 | (u64::from(sensor_id) << 8),
            )
            .ok()?;
        Some(((raw >> 8) & 0xFFFF) as i32)
    }

    fn sample_gpu_telemetry(
        &mut self,
        demand: TelemetryDemand,
        metrics: TelemetryMetrics,
        now_ns: u64,
    ) -> GpuTelemetry {
        let Ok(gpu_permit) = self.acquire_transport(TransportDomain::Gpu) else {
            return match self.baselines.last_valid_gpu.as_ref() {
                Some(prev) => GpuTelemetry {
                    supply: prev.supply,
                    temp_celsius: stale_or_unavailable(Some(prev.temp_celsius), now_ns),
                    power_watts: stale_or_unavailable(Some(prev.power_watts), now_ns),
                    power_limit_watts: stale_or_unavailable(Some(prev.power_limit_watts), now_ns),
                    usage_percent: stale_or_unavailable(Some(prev.usage_percent), now_ns),
                    core_clock_mhz: stale_or_unavailable(Some(prev.core_clock_mhz), now_ns),
                    mem_clock_mhz: stale_or_unavailable(Some(prev.mem_clock_mhz), now_ns),
                    mem_used_mb: stale_or_unavailable(Some(prev.mem_used_mb), now_ns),
                    throttle_reasons: stale_or_unavailable(Some(prev.throttle_reasons), now_ns),
                    voltage: stale_or_unavailable(Some(prev.voltage), now_ns),
                },
                None => gpu_telemetry_unavailable(GpuSensorSupply::Unavailable, now_ns),
            };
        };
        let hardware_gate = Arc::clone(&self.subsystems.hardware_gate);
        let Some(_lease) = hardware_gate.try_enter_telemetry(Duration::ZERO) else {
            gpu_permit.complete_ok(self.monotonic_ms());
            return gpu_telemetry_unavailable(GpuSensorSupply::IdleSuppressed, now_ns);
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
            return gpu_telemetry_unavailable(supply, now_ns);
        }

        debug_assert_eq!(state, Some(POWER_DEVICE_D0));

        // D0 can persist during automatic display return (#95/#154/#159).
        let guard = Arc::clone(&self.subsystems.display_return_guard);
        if guard.is_engaged()
            && guard.should_defer(state, || {
                read_internal_panel_gpu_fresh(&mut self.subsystems.display_manager)
            })
        {
            let out = if demand.contains(TelemetryDemand::FAN_CONTROLLER)
                && metrics.contains(TelemetryMetrics::GPU_TEMPERATURE)
            {
                self.sample_gpu_temperature(now_ns, GpuSensorSupply::Unknown)
            } else {
                gpu_telemetry_unavailable(GpuSensorSupply::Unknown, now_ns)
            };
            gpu_permit.complete_ok(self.monotonic_ms());
            return out;
        }

        let mut out = gpu_telemetry_unavailable(GpuSensorSupply::Unavailable, now_ns);

        if metrics.intersect(TelemetryMetrics::GPU_SENSORS) == TelemetryMetrics::GPU_TEMPERATURE {
            out = self.sample_gpu_temperature(now_ns, GpuSensorSupply::Unavailable);
        } else if let Some(nvml) = &self.subsystems.nvml
            && let Some(lease) = nvml.acquire_if_awake(&self.subsystems.power_gate, false)
            && let Some(mut sample) =
                lease.sample_sensors(0, self.baselines.cached_vbios_version.is_none())
        {
            if let Some(v) = sample.vbios_version.take().filter(|s| !s.trim().is_empty()) {
                self.baselines.cached_vbios_version = Some(v);
            }
            if let Some(w) = sample.default_limit_watts {
                self.baselines.cached_gpu_default_power_limit_watts = Some(w);
            }
            apply_nvml_gpu_sample(&mut out, &sample, now_ns);
        }

        let (want_hotspot, want_memory) =
            if demand.contains(TelemetryDemand::METRICS_WINDOW) {
                (true, true)
            } else if self.demand_tracker.has_overlay_selection() {
                (
                    metrics.contains(TelemetryMetrics::GPU_HOTSPOT),
                    metrics.contains(TelemetryMetrics::GPU_MEMORY_TEMPERATURE),
                )
            } else if demand.contains(TelemetryDemand::OVERLAY) {
                (true, true)
            } else {
                (false, false)
            };
        if (want_hotspot || want_memory)
            && let Some(nvapi) = &self.subsystems.nvapi_thermal
        {
            self.baselines.last_nvapi_thermal = nvapi.read_temperatures_gated(
                &self.subsystems.power_gate,
                false,
                None,
                want_hotspot,
                want_memory,
            );
        }
        let want_voltage = if self.demand_tracker.has_overlay_selection() {
            metrics.contains(TelemetryMetrics::GPU_VOLTAGE)
        } else {
            demand.contains(TelemetryDemand::OVERLAY)
        };
        if want_voltage
            && let Some(nvapi) = &self.subsystems.nvapi_thermal
            && let Some(volts) =
                nvapi.read_voltage_gated(&self.subsystems.power_gate, false, None)
        {
            out.voltage = TelemetrySample::fresh(volts, now_ns);
        }

        if out.supply == GpuSensorSupply::Available {
            self.baselines.last_valid_gpu = Some(out.clone());
        }
        gpu_permit.complete_ok(self.monotonic_ms());
        out
    }

    /// Native GPU temperature only, including during Advanced Optimus display return.
    fn sample_gpu_temperature(&self, now_ns: u64, fallback: GpuSensorSupply) -> GpuTelemetry {
        let mut out = gpu_telemetry_unavailable(fallback, now_ns);
        if let Some(nvml) = &self.subsystems.nvml
            && let Some(lease) = nvml.acquire_if_awake(&self.subsystems.power_gate, false)
            && let Some(temp) = lease.sample_temperature_c(0)
        {
            out.supply = GpuSensorSupply::Available;
            out.temp_celsius = TelemetrySample::fresh(temp, now_ns);
        }
        out
    }
}

/// Passive Windows read of the verified built-in panel's adapter. The cache is dropped
/// first because Advanced Optimus can move the panel without a runtime topology event.
fn read_internal_panel_gpu_fresh(
    display: &mut Option<DisplayManager<BoxDisplayOsAdapter>>,
) -> Option<String> {
    let mgr = display.as_mut()?;
    mgr.invalidate_primary_display_gpu_name_cache();
    mgr.get_internal_display_gpu_name()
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
    fn supports_software_rpm_targets(&self) -> bool {
        self.0.supports_software_rpm_targets()
    }
    fn try_read_software_factory_table(
        &mut self,
        wmi_mode: u8,
    ) -> Option<Result<crate::fans::types::FactoryFanTable, String>> {
        self.0.try_read_software_factory_table(wmi_mode)
    }
    fn check_software_table_ownership(&mut self) -> bool {
        self.0.check_software_table_ownership()
    }
    fn try_apply_software_rpm_targets(
        &mut self,
        wmi_mode: u8,
        cpu_rpm: i32,
        gpu_rpm: i32,
        stage: usize,
        preserve_cooling_demand: bool,
        factory: &crate::fans::types::FactoryFanTable,
    ) -> Result<Option<Vec<u8>>, String> {
        self.0.try_apply_software_rpm_targets(
            wmi_mode,
            cpu_rpm,
            gpu_rpm,
            stage,
            preserve_cooling_demand,
            factory,
        )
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

/// Enforces Compal ROM-boost Software profile invariants: refuses ROM-boost models without a
/// ROM curve and converts RPM-encoded rows into whole-tens headroom requests on that curve.
fn normalize_rom_boost_profile(
    mut profile: FanCurveProfile,
    rom_boost_model: bool,
) -> Option<FanCurveProfile> {
    use crate::fans::types::FanBoostReference as _;
    let Some(rom) = profile.rom_curve.clone() else {
        return (!rom_boost_model).then_some(profile);
    };
    for point in &mut profile.software_cooling_points {
        if let (Some(cpu_rpm), Some(gpu_rpm)) = (point.cpu_target_rpm, point.gpu_target_rpm) {
            let cpu = rom.estimate_boost_percent_at_temp(point.cpu_temp_c, cpu_rpm, false);
            let gpu = rom.estimate_boost_percent_at_temp(point.gpu_temp_c, gpu_rpm, true);
            point.cooling_percent = cpu;
            point.gpu_cooling_percent = Some(gpu);
            point.cpu_target_rpm = None;
            point.gpu_target_rpm = None;
        } else {
            point.cooling_percent = (point.cooling_percent.clamp(0, 100) / 10) * 10;
            point.gpu_cooling_percent = point
                .gpu_cooling_percent
                .map(|v| (v.clamp(0, 100) / 10) * 10);
        }
    }
    Some(profile)
}

fn gpu_telemetry_unavailable(supply: GpuSensorSupply, now_ns: u64) -> GpuTelemetry {
    GpuTelemetry {
        supply,
        temp_celsius: TelemetrySample::unavailable(now_ns),
        power_watts: TelemetrySample::unavailable(now_ns),
        power_limit_watts: TelemetrySample::unavailable(now_ns),
        usage_percent: TelemetrySample::unavailable(now_ns),
        core_clock_mhz: TelemetrySample::unavailable(now_ns),
        mem_clock_mhz: TelemetrySample::unavailable(now_ns),
        mem_used_mb: TelemetrySample::unavailable(now_ns),
        throttle_reasons: TelemetrySample::unavailable(now_ns),
        voltage: TelemetrySample::unavailable(now_ns),
    }
}

/// Copies live NVML snapshot fields already collected by the gated lease.
/// Missing sensors stay unavailable; VRAM used `0` and throttle mask `0` are valid.
fn apply_nvml_gpu_sample(out: &mut GpuTelemetry, sample: &NvmlTelemetrySample, now_ns: u64) {
    out.supply = GpuSensorSupply::Available;
    if let Some(t) = sample.temp_celsius {
        out.temp_celsius = TelemetrySample::fresh(t, now_ns);
    }
    if let Some(w) = sample.power_watts {
        out.power_watts = TelemetrySample::fresh(w, now_ns);
    }
    if let Some(w) = sample
        .power_limit_watts
        .filter(|w| w.is_finite() && *w > 0.0)
    {
        out.power_limit_watts = TelemetrySample::fresh(w, now_ns);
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
    if let Some(info) = sample.memory_info
        && let Ok(used_mb) = u32::try_from(info.used_mb)
    {
        out.mem_used_mb = TelemetrySample::fresh(used_mb, now_ns);
    }
    if let Some(bits) = sample.throttle_reasons {
        out.throttle_reasons = TelemetrySample::fresh(bits, now_ns);
    }
}

fn merge_fresh_cpu(slot: &mut Option<CpuTelemetry>, incoming: &CpuTelemetry) {
    fn pick<T: Copy>(dst: &mut TelemetrySample<T>, src: TelemetrySample<T>) {
        if src.freshness == preysense_contracts::TelemetryFreshness::Fresh {
            *dst = src;
        }
    }
    match slot {
        None => *slot = Some(incoming.clone()),
        Some(prev) => {
            pick(&mut prev.temp_celsius, incoming.temp_celsius);
            pick(&mut prev.package_power_watts, incoming.package_power_watts);
            pick(&mut prev.tj_max_celsius, incoming.tj_max_celsius);
            pick(
                &mut prev.effective_thermal_limit_celsius,
                incoming.effective_thermal_limit_celsius,
            );
            pick(&mut prev.throttle_reasons, incoming.throttle_reasons);
            pick(&mut prev.voltage, incoming.voltage);
            pick(&mut prev.pl1_watts, incoming.pl1_watts);
            pick(&mut prev.pl2_watts, incoming.pl2_watts);
            pick(&mut prev.active_clock_mhz, incoming.active_clock_mhz);
            pick(&mut prev.effective_clock_mhz, incoming.effective_clock_mhz);
        }
    }
}

fn merge_fresh_fans(slot: &mut Option<FanTelemetry>, incoming: &FanTelemetry) {
    fn pick<T: Copy>(dst: &mut TelemetrySample<T>, src: TelemetrySample<T>) {
        if src.freshness == preysense_contracts::TelemetryFreshness::Fresh {
            *dst = src;
        }
    }
    match slot {
        None => *slot = Some(incoming.clone()),
        Some(prev) => {
            pick(&mut prev.cpu_rpm, incoming.cpu_rpm);
            pick(&mut prev.gpu_rpm, incoming.gpu_rpm);
            pick(&mut prev.native_stage, incoming.native_stage);
        }
    }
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
    exec_wmi_lane(
        subsystems,
        wmi_lane,
        clock,
        object_path,
        method,
        input_name,
        input_val,
        output_name,
        label,
        true,
    )
}

/// Like [`exec_wmi_checked`], but returns a firmware answer with a non-zero status byte
/// instead of treating it as a failed call.
#[allow(clippy::too_many_arguments)]
fn exec_wmi_raw(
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
    exec_wmi_lane(
        subsystems,
        wmi_lane,
        clock,
        object_path,
        method,
        input_name,
        input_val,
        output_name,
        label,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn exec_wmi_lane(
    subsystems: &mut RuntimeSubsystems,
    wmi_lane: &WmiLane,
    clock: &dyn Clock,
    object_path: &str,
    method: &str,
    input_name: &str,
    input_val: u64,
    output_name: &str,
    label: &str,
    require_ok_status: bool,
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
    if require_ok_status && (val & 0xFF) != 0 {
        permit.complete_err(clock.monotonic_nanos() / 1_000_000);
        return Err(HardwareBackendError::Failed(format!(
            "{label} {method}(0x{input_val:X}) returned non-zero status 0x{:02X}.",
            val & 0xFF
        )));
    }
    permit.complete_ok(clock.monotonic_nanos() / 1_000_000);
    Ok(val)
}

/// Decodes `GetGamingMiscSetting(0x02)`: 1 Optimus, 2 Discrete, 3 Automatic.
pub const fn decode_gpu_mux_readback(out: u64) -> Option<GpuMuxMode> {
    if (out & 0xFF) != 0 {
        return None;
    }
    match out >> 8 {
        1 => Some(GpuMuxMode::Optimus),
        2 => Some(GpuMuxMode::Discrete),
        3 => Some(GpuMuxMode::Automatic),
        _ => None,
    }
}

/// Matches `WmiController.GpuMuxPayload`: Predator Sense GPU_MODE is 0 Optimus,
/// 1 NVIDIA GPU only, 2 Automatic; the payload is `((predator_mode + 1) << 8) | 0x02`.
pub const fn gpu_mux_write_payload(mux: GpuMuxMode) -> u64 {
    let predator_mode: u64 = match mux {
        GpuMuxMode::Optimus => 0,
        GpuMuxMode::Automatic => 2,
        GpuMuxMode::Discrete => 1,
    };
    ((predator_mode + 1) << 8) | WMI_MISC_GPU_MUX
}

/// Executes one Acer gaming WMI method on a caller-owned session, requiring a zero status byte.
pub fn exec_gaming_wmi_on(
    session: &mut dyn WmiSession,
    method: &str,
    gm_input: u64,
) -> Result<u64, String> {
    let out = session
        .exec_method(
            wmi_defs::CLASS_GAMING_FUNCTION,
            method,
            &[("gmInput", WmiValue::U64(gm_input))],
        )
        .map_err(|e| format!("WMI {method} failed: {e}"))?;
    let val = out
        .get_u64("gmOutput")
        .ok_or_else(|| format!("WMI {method} returned no gmOutput."))?;
    if (val & 0xFF) != 0 {
        return Err(format!(
            "WMI {method}(0x{gm_input:X}) returned non-zero status 0x{:02X}.",
            val & 0xFF
        ));
    }
    Ok(val)
}

/// Reads the BIOS GPU MUX on a caller-owned WMI session.
pub fn read_gpu_mux_on(session: &mut dyn WmiSession) -> Result<Option<GpuMuxMode>, String> {
    exec_gaming_wmi_on(session, wmi_defs::METHOD_GET_MISC_SETTING, WMI_MISC_GPU_MUX)
        .map(decode_gpu_mux_readback)
}

/// One `GetGamingMiscSetting(0x02)` readback, separating a firmware answer from a failed call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuMuxProbe {
    Mode(GpuMuxMode),
    /// The platform explicitly reports that the MUX is unsupported.
    Unsupported,
    /// The WMI call failed or returned no output; MUX presence is not established.
    Failed(String),
}

impl GpuMuxProbe {
    pub fn from_output(out: u64) -> Self {
        // A transient firmware error or an unknown byte must never permanently
        // bypass the pre-disable MUX guard on this machine.
        decode_gpu_mux_readback(out).map_or_else(
            || Self::Failed("Firmware returned an invalid GPU MUX readback.".into()),
            Self::Mode,
        )
    }

    /// `GpuSwitchHw::read_firmware_mux` shape: `Ok(None)` is a firmware answer without a MUX.
    pub fn into_readback(self) -> Result<Option<GpuMuxMode>, String> {
        match self {
            Self::Mode(mode) => Ok(Some(mode)),
            Self::Unsupported => Ok(None),
            Self::Failed(e) => Err(e),
        }
    }
}

/// Probes the BIOS GPU MUX on a caller-owned WMI session.
pub fn probe_gpu_mux_on(session: &mut dyn WmiSession) -> GpuMuxProbe {
    match session.exec_method(
        wmi_defs::CLASS_GAMING_FUNCTION,
        wmi_defs::METHOD_GET_MISC_SETTING,
        &[("gmInput", WmiValue::U64(WMI_MISC_GPU_MUX))],
    ) {
        Ok(out) => out.get_u64("gmOutput").map_or_else(
            || GpuMuxProbe::Failed("WMI GetGamingMiscSetting returned no gmOutput.".into()),
            GpuMuxProbe::from_output,
        ),
        Err(e) => GpuMuxProbe::Failed(format!("WMI GetGamingMiscSetting failed: {e}")),
    }
}

/// Session-wide BIOS GPU MUX capability learned from actual readback. A confirmed MUX is never
/// downgraded, so a later unreadable or unrecognized readback fails closed.
#[derive(Debug, Default)]
pub struct FirmwareMuxSupport(AtomicU8);

impl FirmwareMuxSupport {
    const UNKNOWN: u8 = 0;
    const SUPPORTED: u8 = 1;
    const UNSUPPORTED: u8 = 2;

    pub fn get(&self) -> Option<bool> {
        match self.0.load(Ordering::Acquire) {
            Self::SUPPORTED => Some(true),
            Self::UNSUPPORTED => Some(false),
            _ => None,
        }
    }

    pub fn record(&self, probe: &GpuMuxProbe) {
        match probe {
            GpuMuxProbe::Mode(_) => self.0.store(Self::SUPPORTED, Ordering::Release),
            GpuMuxProbe::Unsupported => {
                let _ = self.0.compare_exchange(
                    Self::UNKNOWN,
                    Self::UNSUPPORTED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
            }
            GpuMuxProbe::Failed(_) => {}
        }
    }
}

/// Stages a BIOS GPU MUX change on a caller-owned WMI session (reboot required).
pub fn write_gpu_mux_on(session: &mut dyn WmiSession, mux: GpuMuxMode) -> Result<(), String> {
    exec_gaming_wmi_on(
        session,
        wmi_defs::METHOD_SET_MISC_SETTING,
        gpu_mux_write_payload(mux),
    )
    .map(|_| ())
}

/// Thread-safe GPU handles shared with a background GPU mode switch worker.
#[derive(Clone)]
pub struct GpuSwitchHandles {
    pub power_gate: Arc<PowerGate<SharedPowerStateProvider>>,
    pub hardware_gate: Arc<HardwareOperationGate>,
    pub dds: Option<Arc<NvidiaDdsService<SharedNvCplBackend>>>,
    pub nvml: Option<Arc<NvmlManager<SharedNvmlApi>>>,
    pub nvapi_thermal: Option<Arc<NvapiThermalReader<SharedNvapiThermalApi>>>,
    /// Whether the runtime has an Acer gaming WMI session; without one there is no BIOS MUX.
    pub wmi_configured: bool,
    pub firmware_mux_support: Arc<FirmwareMuxSupport>,
}

impl fmt::Debug for GpuSwitchHandles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuSwitchHandles")
            .field("dds", &self.dds.is_some())
            .field("firmware_mux_supported", &self.firmware_mux_supported())
            .finish_non_exhaustive()
    }
}

impl GpuSwitchHandles {
    /// `GpuSwitchHw::firmware_mux_supported` for workers sharing the runtime's readback state.
    pub fn firmware_mux_supported(&self) -> Option<bool> {
        if self.wmi_configured {
            self.firmware_mux_support.get()
        } else {
            Some(false)
        }
    }

    /// `GpuSwitchHw::read_firmware_mux` on a worker-owned session; records the outcome.
    pub fn read_firmware_mux_on(
        &self,
        session: &mut dyn WmiSession,
    ) -> Result<Option<GpuMuxMode>, String> {
        let probe = probe_gpu_mux_on(session);
        self.firmware_mux_support.record(&probe);
        probe.into_readback()
    }

    /// Releases NVML/NVAPI handles before the adapter topology changes.
    pub fn release_gpu_resources(&self) {
        if let Some(nvml) = &self.nvml {
            nvml.force_shutdown();
        }
        if let Some(nvapi) = &self.nvapi_thermal {
            nvapi.reset();
        }
        self.power_gate.invalidate_cache();
    }
}

fn wait_nvidia_reenabled(power_gate: &PowerGate<SharedPowerStateProvider>) -> bool {
    for attempt in 0..gpu_switch::NVIDIA_STATE_POLL_ATTEMPTS {
        if attempt > 0 {
            thread::sleep(gpu_switch::NVIDIA_STATE_POLL_DELAY);
        }
        if power_gate.provider().read_nvidia_display_disabled() == Some(false) {
            return true;
        }
    }
    false
}

/// Runtime-owned surface for [`gpu_switch::enter_igpu_only`] only. DDS re-routing, BIOS MUX
/// writes and refresh changes are refused so iGPU Only can never fall back to another mode.
struct RuntimeIgpuOnlyHw<'a> {
    handles: GpuSwitchHandles,
    display: &'a mut DisplayManager<BoxDisplayOsAdapter>,
    /// BIOS MUX readback taken under the current display-switch lease.
    firmware_mux: Option<GpuMuxMode>,
}

impl GpuSwitchHw for RuntimeIgpuOnlyHw<'_> {
    fn nvidia_display_disabled(&mut self) -> Option<bool> {
        self.handles
            .power_gate
            .provider()
            .read_nvidia_display_disabled()
    }

    fn set_nvidia_display_enabled(&mut self, enabled: bool) -> Result<(), String> {
        let result = self
            .handles
            .power_gate
            .provider()
            .set_nvidia_display_enabled(enabled);
        self.handles.power_gate.invalidate_cache();
        self.display.invalidate_primary_display_gpu_name_cache();
        result
    }

    fn bios_discrete_display(&mut self) -> bool {
        self.handles
            .power_gate
            .provider()
            .is_discrete_gpu_only_display()
    }

    fn nvidia_adapter_present(&mut self) -> bool {
        self.handles
            .power_gate
            .provider()
            .has_single_nvidia_display_adapter()
    }

    fn can_disable_nvidia_display_adapter(&mut self) -> bool {
        self.display.can_disable_nvidia_display_adapter()
    }

    fn dds_installed(&self) -> bool {
        self.handles.dds.is_some()
    }

    fn dds_status(&mut self, allow_wake: bool) -> Option<DdsStatus> {
        let dds = self.handles.dds.as_ref()?;
        if allow_wake {
            dds.get_status_for_switch()
        } else {
            dds.get_status().1
        }
    }

    fn passive_dds_probe_allowed(&mut self) -> bool {
        false
    }

    fn switch_dds(
        &mut self,
        _mode: DdsDisplayMode,
        _attempts: usize,
        _delay: Duration,
    ) -> DdsSwitchResult {
        DdsSwitchResult {
            success: false,
            message: "iGPU Only never re-routes NVIDIA Advanced Optimus.".into(),
            status: None,
            blocked: false,
        }
    }

    fn firmware_mux_supported(&self) -> Option<bool> {
        self.handles.firmware_mux_supported()
    }

    fn read_firmware_mux(&mut self) -> Result<Option<GpuMuxMode>, String> {
        Ok(self.firmware_mux)
    }

    fn write_firmware_mux(&mut self, _mux: GpuMuxMode) -> Result<(), String> {
        Err("iGPU Only never stages a BIOS GPU MUX change.".into())
    }

    fn release_gpu_resources(&mut self) {
        self.handles.release_gpu_resources();
        self.display.invalidate_primary_display_gpu_name_cache();
    }

    fn internal_refresh_rate(&mut self) -> u32 {
        0
    }

    fn apply_post_switch_refresh(&mut self, _previous_hz: u32) -> Option<u32> {
        None
    }

    fn wait(&mut self, delay: Duration) -> bool {
        thread::sleep(delay);
        true
    }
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

    /// Temporarily overrides `rated_adapter_confirmed` for an explicit user-authorized
    /// ACTP preset write and returns the previous flag so callers can restore it.
    pub fn set_rated_adapter_confirmed(&mut self, confirmed: bool) -> bool {
        self.coordinator
            .backend_mut()
            .set_rated_adapter_confirmed(confirmed)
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

    /// Startup/resume only, after a bounded discovery retry. Return a mode that
    /// became valid before the write, or None if Balanced was written and verified.
    pub fn recover_balanced_mode(
        &mut self,
        source: PowerSourceKind,
    ) -> Result<Option<PowerMode>, HardwareBackendError> {
        let backend = self.coordinator.backend_mut();
        if !backend.firmware_advertises_mode(PowerMode::Balanced) {
            return Err(HardwareBackendError::Unsupported(
                "Balanced support unconfirmed".into(),
            ));
        }
        // The normal setter only skips a redundant target. Recovery must also
        // preserve any other valid mode and stop on a failed provider read.
        let raw = backend.read_power_mode_byte()?;
        if let Some(current) = PowerMode::from_wmi_byte(raw)
            && backend.firmware_advertises_mode(current)
        {
            return Ok(Some(current));
        }
        if source == PowerSourceKind::Unknown || backend.power_source() != source {
            return Err(HardwareBackendError::TemporarilyUnavailable(
                "power source changed or unknown".into(),
            ));
        }
        self.coordinator.sync_power_mode(None);
        self.coordinator.bump_generation();
        let result = self
            .coordinator
            .backend_mut()
            .apply_power_mode(PowerMode::Balanced);
        self.sync_coordinator_fan_mode();
        let actual = result?;
        if actual != PowerMode::Balanced {
            return Err(HardwareBackendError::Failed(format!(
                "requested Balanced, readback returned {actual:?}"
            )));
        }
        Ok(None)
    }

    /// Executes any [`HardwareCommand`] envelope end-to-end through the coordinator's
    /// authoritative generation check and Phase 1b subsystem handlers.
    pub fn handle_command(&mut self, env: CommandEnvelope) -> CommandResult<serde_json::Value> {
        let touches_fans = matches!(
            env.command,
            HardwareCommand::SetPowerMode(_)
                | HardwareCommand::CyclePowerMode
                | HardwareCommand::Fan(
                    FanCommand::SetMode(_)
                        | FanCommand::SetBoostPercent { .. }
                        | FanCommand::RestoreFactory
                )
        );
        if touches_fans {
            self.sync_coordinator_fan_mode();
        }
        let res = self.dispatch_command(env);
        if touches_fans {
            self.sync_coordinator_fan_mode();
        }
        res
    }

    fn sync_coordinator_fan_mode(&mut self) {
        let b = self.coordinator.backend();
        let actual = if b.baselines.direct_ec_boost_applied {
            None
        } else {
            b.baselines.last_fan_mode
        };
        self.coordinator.sync_fan_mode(actual);
    }

    fn dispatch_command(&mut self, env: CommandEnvelope) -> CommandResult<serde_json::Value> {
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

    /// Selects and applies the automatic AC/Battery refresh rate on the verified
    /// built-in panel only (`60 Hz` or lowest `>= 60 Hz` on battery; highest supported on AC).
    pub fn apply_auto_display_refresh_for_power_source(
        &mut self,
        request_id: RequestId,
        source: PowerSourceKind,
    ) -> CommandResult<serde_json::Value> {
        let generation = self.coordinator.state().generation;
        if source == PowerSourceKind::Unknown {
            return self.finish_extended_result(CommandResult::no_op(request_id, generation, None));
        }
        let target_hz = {
            let Some(mgr) = self
                .coordinator
                .backend_mut()
                .subsystems
                .display_manager
                .as_mut()
            else {
                return self.finish_extended_result(CommandResult::unsupported(
                    request_id,
                    generation,
                    "Display manager backend is not configured.",
                ));
            };
            match auto_refresh_target(&mgr.read_display_targets(), source) {
                Ok(hz) => hz,
                Err(reason) => {
                    return self.finish_extended_result(CommandResult::rejected(
                        request_id, generation, reason,
                    ));
                }
            }
        };
        let res = self.coordinator.backend_mut().set_display_refresh_hz(
            request_id,
            generation,
            "internal",
            target_hz,
            DisplayWritePurpose::AutoPowerSource,
        );
        self.finish_extended_result(res)
    }

    pub fn poll_telemetry_if_demanded(&mut self) -> Option<TelemetrySnapshot> {
        let snap = self.coordinator.poll_telemetry_if_demanded()?;
        self.coordinator
            .backend_mut()
            .tick_software_fan_controller(&snap);
        if self.is_software_fan_curve_active() {
            self.sync_coordinator_fan_mode();
        }
        Some(snap)
    }

    /// Applies a qualified native EC firmware fan table profile and registers ownership.
    pub fn apply_native_fan_profile(
        &mut self,
        request_id: RequestId,
        wmi_mode: u8,
        profile: &FanCurveProfile,
    ) -> CommandResult<serde_json::Value> {
        let generation = self.coordinator.state().generation;
        let res = self
            .coordinator
            .backend_mut()
            .apply_native_fan_profile(request_id, generation, wmi_mode, profile);
        self.sync_coordinator_fan_mode();
        self.finish_extended_result(res)
    }

    /// Configures or disarms the live closed-loop Software fan EMA controller.
    pub fn configure_software_fan_curve(
        &mut self,
        profile: Option<FanCurveProfile>,
        response_mode: SoftwareFanResponseMode,
    ) {
        self.coordinator
            .backend_mut()
            .configure_software_fan_curve(profile, response_mode);
        self.sync_coordinator_fan_mode();
    }

    /// Returns `true` when the live closed-loop Software fan EMA controller is armed.
    #[must_use]
    pub fn is_software_fan_curve_active(&self) -> bool {
        self.coordinator.backend().software_fan_loop.is_active()
    }

    /// Forwards overlay metric selection to [`ProductionHardwareBackend::set_overlay_metrics`].
    pub fn set_overlay_metrics(&mut self, metrics: TelemetryMetrics) {
        self.coordinator.backend_mut().set_overlay_metrics(metrics);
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
        let res = self.coordinator.backend_mut().notify_resume();
        self.coordinator.sync_fan_mode(None);
        res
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

    pub fn resync_boot_animation_and_sound(&mut self) -> Result<bool, HardwareBackendError> {
        self.coordinator
            .backend_mut()
            .resync_boot_animation_and_sound()
    }

    pub fn read_power_inlet_summary(&mut self) -> Option<(bool, Option<u32>)> {
        self.coordinator.backend_mut().read_power_inlet_summary()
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

    pub fn capture_game_tuning_snapshot(
        &mut self,
        fallback_mode: PowerMode,
        cpu_boost_mode: i32,
        needs_cpu_limits: bool,
    ) -> crate::games::GlobalTuningSnapshot {
        if needs_cpu_limits {
            // Missing baseline readings will block only the corresponding game writes.
            let _ = self.coordinator.backend_mut().ensure_driver();
        }
        self.capture_global_tuning_snapshot(fallback_mode, cpu_boost_mode)
    }

    pub fn capture_global_tuning_snapshot(
        &mut self,
        fallback_mode: PowerMode,
        cpu_boost_mode: i32,
    ) -> crate::games::GlobalTuningSnapshot {
        self.coordinator
            .backend_mut()
            .capture_global_tuning_snapshot(fallback_mode, cpu_boost_mode)
    }

    /// Applies JSON-only `AdvancedCpuTuning` per-physical-P-core max ratio overrides
    /// through the single owned `DriverBackend` instance (processor-dependent; no BIOS/EC hardcode).
    pub fn apply_advanced_cpu_tuning(
        &mut self,
        requests: &[(String, Option<i32>)],
    ) -> Result<usize, String> {
        self.coordinator
            .backend_mut()
            .apply_advanced_cpu_tuning(requests)
    }

    /// Strictly read-only access to an already-open driver and ACPI table provider.
    pub fn open_driver_and_acpi(&self) -> Option<(Arc<DriverBackend>, Arc<dyn AcpiTableProvider>)> {
        self.coordinator.backend().open_driver_and_acpi()
    }

    /// Lazily opens the driver (without mutating hardware) and returns it with the ACPI provider.
    pub fn ensure_driver_and_acpi(
        &mut self,
    ) -> Option<(Arc<DriverBackend>, Arc<dyn AcpiTableProvider>)> {
        self.coordinator.backend_mut().ensure_driver_and_acpi()
    }

    /// Returns the last discovered VBIOS / NVPCF GPU power-limit range `(min, max)` in watts.
    pub fn cached_gpu_power_cap_range_watts(&self) -> Option<(i32, i32)> {
        self.coordinator
            .backend()
            .cached_gpu_power_cap_range_watts()
    }

    /// Returns the last passively observed NVML default power limit (vBIOS baseline TGP) in watts.
    pub fn cached_gpu_default_power_limit_watts(&self) -> Option<i32> {
        self.coordinator
            .backend()
            .cached_gpu_default_power_limit_watts()
    }

    /// Passively probes and caches the GPU power-limit range `(min, max)` in watts if the
    /// dGPU is already confirmed awake in D0. Never wakes a sleeping dGPU.
    pub fn probe_gpu_power_cap_range_watts(&mut self) -> Option<(i32, i32)> {
        self.coordinator
            .backend_mut()
            .probe_gpu_power_cap_range_watts()
    }

    /// Probes GPU power-cap state and VBIOS `(min, max)` range in watts, optionally waking
    /// a sleeping NVIDIA adapter (`allow_wake = true` is for one-time startup detection only).
    pub fn probe_gpu_power_cap_range_watts_with_wake(
        &mut self,
        allow_wake: bool,
    ) -> Option<(i32, i32)> {
        self.coordinator
            .backend_mut()
            .probe_gpu_power_cap_range_watts_with_wake(allow_wake)
    }

    /// Strictly read-only CPU PROCHOT (`MSR_TEMPERATURE_TARGET` `0x1A2`) status query.
    pub fn read_cpu_thermal_limit_status(&mut self) -> Option<CpuProchotStatusSnapshot> {
        self.coordinator
            .backend_mut()
            .read_cpu_thermal_limit_status()
    }

    /// Returns the CPU hardware identity key used to guard persisted PROCHOT baselines.
    #[must_use]
    pub fn cpu_thermal_limit_hardware_key(&self) -> Option<String> {
        self.coordinator
            .backend()
            .cpu_thermal_limit_hardware_key()
    }

    /// Stores a persisted factory TCC offset baseline (with hardware identity and TjMax)
    /// for safe PROCHOT restoration when disabling after restart.
    pub fn set_persisted_cpu_thermal_limit_baseline(
        &mut self,
        baseline: Option<PersistedProchotBaseline>,
    ) {
        self.coordinator
            .backend_mut()
            .set_persisted_cpu_thermal_limit_baseline(baseline);
    }

    /// Restores previously owned MSR/MMIO CPU power limits when `ApplyCpuLimits` is turned off.
    /// Discards any saved pre-override CPU power limit baseline without writing hardware
    /// (used when a firmware mode switch has already reloaded the new mode's factory limits).
    /// Discards any saved pre-override CPU thermal limit baseline without writing hardware
    /// (used when a firmware mode switch has already reloaded a mode-specific policy).
    pub fn discard_cpu_prochot_baseline(&mut self) {
        let b = self.coordinator.backend_mut();
        b.baselines.cpu_prochot_msr_1a2 = None;
        b.baselines.cpu_prochot_owner = None;
    }

    /// Returns whether an in-session CPU thermal limit baseline is currently owned.
    pub fn has_cpu_prochot_baseline(&self) -> bool {
        self.coordinator
            .backend()
            .baselines
            .cpu_prochot_msr_1a2
            .is_some()
            || self.coordinator.backend().baselines.cpu_prochot_owner.is_some()
    }

    /// Bounded post-mode-switch settle: waits until the EC reports `target` and
    /// `MCHBAR+0x59A0` / `MSR 0x1A2` stabilize across two consecutive 40 ms samples
    /// (capped at 500 ms total, returning immediately once firmware finishes applying).
    pub fn settle_after_power_mode_switch(&mut self, target: PowerMode) {
        let _ = self.settle_after_power_mode_switch_cancellable(target, || false);
    }

    /// Cancellable variant of [`Self::settle_after_power_mode_switch`]. Returns `false`
    /// immediately if `is_cancelled()` becomes true (e.g. a newer mode switch superseded it).
    pub fn settle_after_power_mode_switch_cancellable(
        &mut self,
        target: PowerMode,
        is_cancelled: impl Fn() -> bool,
    ) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        let step = std::time::Duration::from_millis(40);
        let mut prev_pair: Option<(Option<u32>, Option<u64>)> = None;
        while std::time::Instant::now() < deadline {
            if is_cancelled() {
                return false;
            }
            let mode_ok = self.coordinator.backend_mut().read_power_mode().ok() == Some(target);
            let backend = self.coordinator.backend_mut();
            let pair = if let Some(driver) = backend.active_driver() {
                let mchbar = backend.resolve_mchbar_base(driver.as_ref());
                let mm1 = mchbar.and_then(|base| driver.read_physical_dword(base + 0x59A0));
                let m1a2 = driver.read_msr(MSR_TEMPERATURE_TARGET);
                (mm1, m1a2)
            } else {
                (None, None)
            };
            if mode_ok && (pair == (None, None) || prev_pair == Some(pair)) {
                return true;
            }
            if mode_ok {
                prev_pair = Some(pair);
            }
            std::thread::sleep(step);
        }
        !is_cancelled()
    }

    /// Reads the live integer `MMIO` PL1 (`MCHBAR + 0x59A0`) in watts, if accessible.
    pub fn read_mmio_pl1_watts(&mut self) -> Option<i32> {
        let backend = self.coordinator.backend_mut();
        let driver = backend.active_driver()?;
        let mchbar = backend.resolve_mchbar_base(driver.as_ref())?;
        let raw = driver.read_physical_dword(mchbar + 0x59A0)?;
        Some(((raw & 0x7FFF) as i32) / 8)
    }

    /// Unified mode/game PROCHOT transition owning `cpu_prochot_owner` and
    /// `cpu_prochot_msr_1a2`. Never captures a previous mode's transient register value
    /// when a dedicated mode factory policy (`mode_factory_celsius`) is known.
    pub fn apply_prochot_for_mode(
        &mut self,
        request_id: RequestId,
        mode: PowerMode,
        target_override: Option<u8>,
        mode_factory_celsius: Option<u8>,
        persisted: Option<&PersistedProchotBaseline>,
    ) -> CommandResult<serde_json::Value> {
        let generation = self.coordinator.state().generation;
        if let Some(target_c) = target_override {
            let synthetic_factory = mode_factory_celsius.and_then(|fc| {
                let backend = self.coordinator.backend_mut();
                let key = backend.cpu_thermal_limit_hardware_key()?;
                let driver = backend.active_driver()?;
                let masks = backend.config.resolved_tcc_masks();
                let raw = driver.read_msr(MSR_TEMPERATURE_TARGET)?;
                let snap = CpuProchotReadback::try_decode(raw, masks)?;
                let off = snap.tj_max_celsius - i32::from(fc);
                (off >= 0).then_some(PersistedProchotBaseline {
                    hardware_key: key,
                    tj_max_celsius: snap.tj_max_celsius,
                    offset_celsius: off,
                })
            });
            let eff_baseline = synthetic_factory.as_ref().or(persisted);
            let res = self.coordinator.backend_mut().set_cpu_thermal_limit_inner(
                request_id,
                generation,
                true,
                Some(target_c),
                eff_baseline,
                synthetic_factory.is_none(),
            );
            if matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
                self.coordinator.backend_mut().baselines.cpu_prochot_owner =
                    Some((mode, mode_factory_celsius));
                if synthetic_factory.is_some() {
                    self.coordinator.backend_mut().baselines.cpu_prochot_msr_1a2 = None;
                }
            }
            return res;
        }
        // No override requested for `mode`.
        if let Some(factory_c) = mode_factory_celsius {
            let res = self.coordinator.backend_mut().set_cpu_thermal_limit_inner(
                request_id,
                generation,
                true,
                Some(factory_c),
                persisted,
                false,
            );
            if matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
                let b = self.coordinator.backend_mut();
                b.baselines.cpu_prochot_msr_1a2 = None;
                b.baselines.cpu_prochot_owner = None;
            }
            return res;
        }
        // Destination mode has no dedicated factory policy (e.g., Eco):
        // if an app override was active on a mode with a known verified factory value,
        // restore THAT owner's factory value so neither the custom override nor an
        // unrelated mode's register value leaks onto Eco.
        let owner = self.coordinator.backend().baselines.cpu_prochot_owner;
        if let Some((_, Some(owner_fc))) = owner {
            let res = self.coordinator.backend_mut().set_cpu_thermal_limit_inner(
                request_id,
                generation,
                true,
                Some(owner_fc),
                persisted,
                false,
            );
            if matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
                let b = self.coordinator.backend_mut();
                b.baselines.cpu_prochot_msr_1a2 = None;
                b.baselines.cpu_prochot_owner = None;
            }
            return res;
        }
        if matches!(owner, Some((m, None)) if m == mode) {
            return self.restore_cpu_prochot_baseline(request_id);
        }
        // No app override applies here: discard any stale foreign baseline and leave firmware alone.
        self.discard_cpu_prochot_baseline();
        CommandResult::no_op(request_id, generation, None)
    }

    /// Restores the in-session pre-override `MSR_TEMPERATURE_TARGET (0x1A2)` baseline
    /// when returning to a mode without a dedicated factory policy (such as `Eco`).
    pub fn restore_cpu_prochot_baseline(
        &mut self,
        request_id: RequestId,
    ) -> CommandResult<serde_json::Value> {
        let generation = self.coordinator.state().generation;
        if self
            .coordinator
            .backend()
            .baselines
            .cpu_prochot_msr_1a2
            .is_none()
        {
            self.coordinator.backend_mut().baselines.cpu_prochot_owner = None;
            return CommandResult::no_op(request_id, generation, None);
        }
        let res = self.coordinator.backend_mut().set_cpu_thermal_limit_inner(
            request_id,
            generation,
            false,
            None,
            None,
            false,
        );
        if matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
            let b = self.coordinator.backend_mut();
            b.baselines.cpu_prochot_msr_1a2 = None;
            b.baselines.cpu_prochot_owner = None;
        }
        res
    }

    pub fn discard_cpu_power_limits_baseline(&mut self) {
        self.coordinator.backend_mut().baselines.cpu_limits = None;
    }

    pub fn restore_cpu_power_limits(
        &mut self,
        request_id: RequestId,
    ) -> CommandResult<serde_json::Value> {
        let generation = self.coordinator.state().generation;
        let backend = self.coordinator.backend_mut();
        if backend.baselines.cpu_limits.is_none() {
            return CommandResult::no_op(request_id, generation, None);
        }
        let Some(driver) = backend.active_driver() else {
            return CommandResult::temp_unavailable(
                request_id,
                generation,
                "Driver unavailable to restore CPU power limits.",
            );
        };
        let mchbar = backend.resolve_mchbar_base(driver.as_ref());
        match backend.baselines.restore_limits(driver.as_ref(), mchbar) {
            Ok(()) => CommandResult::applied(request_id, generation, None),
            Err(e) => CommandResult::partial_failure(request_id, generation, None, e.status()),
        }
    }

    /// Applies or disables CPU PROCHOT thermal limit with an explicit persisted factory
    /// baseline that must match the current CPU `hardware_key` and `tj_max_celsius`.
    pub fn set_cpu_thermal_limit_with_baseline(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        enabled: bool,
        target_celsius: Option<u8>,
        baseline: Option<&PersistedProchotBaseline>,
    ) -> CommandResult<serde_json::Value> {
        self.coordinator
            .backend_mut()
            .set_cpu_thermal_limit_with_baseline(
                request_id,
                generation,
                enabled,
                target_celsius,
                baseline,
            )
    }

    pub fn reapply_cpu_thermal_limit_with_baseline(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        target_celsius: u8,
        baseline: Option<&PersistedProchotBaseline>,
    ) -> CommandResult<serde_json::Value> {
        self.coordinator
            .backend_mut()
            .reapply_cpu_thermal_limit_with_baseline(
                request_id,
                generation,
                target_celsius,
                baseline,
            )
    }

    /// Returns `true` when the resolved hardware family supports full curve/table fan control.
    #[must_use]
    pub fn has_complete_custom_fan_authority(&self) -> bool {
        self.coordinator
            .backend()
            .fan_profile()
            .is_some_and(|p| p.capabilities.has_complete_custom_control_authority())
    }

    /// Strictly read-only lookup of the verified factory fan table for `mode`.
    pub fn factory_fan_table(
        &self,
        mode: PowerMode,
    ) -> Option<(
        crate::fans::types::FactoryFanTable,
        crate::fans::types::FanHardwareCapabilities,
    )> {
        self.coordinator.backend().factory_fan_table(mode)
    }

    /// Reads the live EC cooling-group selector into `fan_variant_bit` when the driver is
    /// already initialized and no native table is currently owned. Never starts a driver or
    /// writes hardware.
    pub fn refresh_live_fan_variant(&mut self) -> bool {
        self.coordinator.backend_mut().sync_live_fan_variant_bit()
    }

    /// Seeds identity-matched discovery hints loaded from `preysense.json`.
    pub fn seed_discovery_cache(
        &mut self,
        eram_base: Option<u64>,
        mchbar_base: Option<u64>,
        fan_variant_bit: Option<i32>,
    ) {
        self.coordinator
            .backend_mut()
            .seed_discovery_cache(eram_base, mchbar_base, fan_variant_bit);
    }

    /// Returns verified discovery addresses `(eram_base, mchbar_base, fan_variant_bit)`.
    pub fn discovery_cache_snapshot(&self) -> (Option<u64>, Option<u64>, Option<i32>) {
        self.coordinator.backend().discovery_cache_snapshot()
    }

    /// Returns the provenance of the active cooling-group variant selector (`fan_variant_bit`).
    pub fn fan_variant_source(&self) -> FanVariantSource {
        self.coordinator.backend().fan_variant_source()
    }

    /// Strictly read-only lookup of the cached Compal ROM fan curve for `mode`.
    pub fn rom_fan_curve(&self, mode: PowerMode) -> Option<CompalFanCurve> {
        self.coordinator.backend().rom_fan_curve(mode)
    }

    /// Qualifies Compal PECM ROM boost on demand (read-only) and returns `mode`'s ROM curve.
    pub fn rom_fan_curve_or_qualify(&mut self, mode: PowerMode) -> Option<CompalFanCurve> {
        self.coordinator
            .backend_mut()
            .rom_fan_curve_or_qualify(mode)
    }

    /// Queries live `BatteryControl` calibration support on demand (never during tray idle).
    pub fn battery_calibration_status(
        &self,
    ) -> Option<(u8, preysense_contracts::RuntimeCapabilityState)> {
        self.coordinator.backend().battery_calibration_status()
    }

    /// Collects a complete, strictly read-only [`crate::diagnostics::HardwareDiagnosticsReport`]
    /// reusing the coordinator's serialized driver, WMI, passive GPU power-gate, display, and
    /// battery services (zero hardware mutations and zero sleeping-dGPU wakeups).
    pub fn collect_diagnostics_report(
        &mut self,
        input: &RuntimeDiagnosticsInput,
    ) -> crate::diagnostics::HardwareDiagnosticsReport {
        self.coordinator
            .backend_mut()
            .collect_diagnostics_report(input)
    }

    pub fn shutdown_and_restore(&mut self) -> Result<(), HardwareBackendError> {
        self.coordinator.shutdown_and_restore()
    }
}

/// Optional host/UI configuration and metadata folded into a read-only
/// [`crate::diagnostics::HardwareDiagnosticsReport`].
#[derive(Debug, Clone, Default)]
pub struct RuntimeDiagnosticsInput {
    pub active_performance_mode: Option<String>,
    pub windows_version: Option<String>,
    pub cpu_model: Option<String>,
    pub gpu_models: Vec<String>,
    pub preysense_version: Option<String>,
    pub commit_revision: Option<String>,
    pub generated_at_utc: Option<String>,
    pub configured_pl1_watts: Option<i32>,
    pub configured_pl2_watts: Option<i32>,
    pub configured_tau_seconds: Option<i32>,
    pub software_pl1_range: Option<String>,
    pub software_pl2_range: Option<String>,
    pub software_tau_range: Option<String>,
    pub factory_mode_limits: Vec<crate::diagnostics::FactoryModePowerLimit>,
    pub factory_mode_tau_seconds: Vec<(String, Option<i32>)>,
    pub factory_mode_limit_source: Option<String>,
    pub dtt_apat_diagnostics: Option<crate::diagnostics::DttApatDiagnostics>,
    pub configured_adapter_limit_watts: Option<i32>,
    pub factory_gpu_power_limit_watts: Option<i32>,
    pub configured_gpu_power_limit_watts: Option<i32>,
    pub configured_fan_backend: Option<String>,
    pub configured_cool_boost_enabled: Option<bool>,
    pub is_rgb_available: Option<bool>,
    pub keyboard_lighting_capability_state: Option<crate::diagnostics::CapabilitySupportState>,
    pub lighting_device_summaries: Vec<String>,
    pub lighting_transports_summary: Option<String>,
    pub configured_rgb_brightness: Option<i32>,
    pub brightness_source_label: Option<String>,
    pub uses_ec_backlight_brightness: Option<bool>,
    pub backlight_timeout_seconds: Option<i32>,
    pub backlight_timeout_owner: Option<String>,
    pub ec_reported_brightness: Option<i32>,
    pub ec_backlight_enabled: Option<bool>,
    pub ec_timeout_seconds: Option<i32>,
    pub configured_battery_limit_percent: Option<i32>,
    pub battery_design_mwh: Option<i32>,
    pub battery_full_charge_mwh: Option<i32>,
    pub battery_cycle_count: Option<i32>,
    pub battery_power_watts: Option<f64>,
    pub built_in_panel_id: Option<String>,
    pub built_in_panel_current_refresh_hz: Option<u32>,
    pub built_in_panel_supported_rates_hz: Vec<u32>,
    pub recent_errors: Vec<String>,
    pub cpu_boost_policy_ac_dc: Option<(Option<u32>, Option<u32>)>,
    /// Permits lazy read-only driver/WMI initialization (never writes hardware or wakes dGPU).
    pub allow_lazy_probe: bool,
    pub is_mock_hardware: bool,
}

struct DriverEcXramReader<'a>(&'a DriverBackend);

impl crate::diagnostics::EcXramReader for DriverEcXramReader<'_> {
    fn read_chip_id(&self) -> Option<u16> {
        self.0.try_read_ite_ec_chip_id().map(|c| c.chip_id)
    }

    fn read_xram_byte(&self, address: u16) -> Option<u8> {
        self.0.try_read_ite_ec_xram_byte(address).ok()
    }

    fn read_xram_bytes(&self, address: u16, len: usize) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; len];
        self.0.try_read_ite_ec_xram_bytes(address, &mut buf).ok()?;
        Some(buf)
    }
}

struct RuntimeDiagnosticsProbeSnapshot {
    manufacturer: String,
    model: String,
    bios_version: String,
    motherboard: String,
    ec_firmware_version: String,
    windows_version: String,
    app_version: String,
    commit_revision: String,
    cpu_model: String,
    gpu_models: Vec<String>,
    driver_ok: bool,
    driver_status: String,
    driver_error: Option<String>,
    has_gaming_wmi: Option<bool>,
    has_battery_wmi: Option<bool>,
    has_nvidia: bool,
    nvidia_d_state: Option<u32>,
    battery_limit_percent: i32,
    battery_health_mwh: (Option<i32>, Option<i32>, Option<i32>),
    recent_errors: Vec<String>,
    cpu_boost_policy_name: String,
    ec_diagnostics: crate::diagnostics::EcDiagnosticsSnapshot,
    msr_details: crate::diagnostics::PowerLimitDetails,
    mmio_details: crate::diagnostics::PowerLimitDetails,
    platform_65c: (Option<i32>, Option<i32>, Option<bool>),
    gpu_display_details: crate::diagnostics::GpuDisplayDetails,
    ec_hid_status: Option<crate::diagnostics::EcHidBacklightStatus>,
    macan_live_table: Option<String>,
    generated_at_utc: String,
}

impl crate::diagnostics::HardwareDiagnosticsProbe for RuntimeDiagnosticsProbeSnapshot {
    fn manufacturer(&self) -> String {
        self.manufacturer.clone()
    }
    fn model(&self) -> String {
        self.model.clone()
    }
    fn bios_version(&self) -> String {
        self.bios_version.clone()
    }
    fn motherboard(&self) -> String {
        self.motherboard.clone()
    }
    fn ec_firmware_version(&self) -> String {
        self.ec_firmware_version.clone()
    }
    fn windows_version(&self) -> String {
        self.windows_version.clone()
    }
    fn app_version(&self) -> String {
        self.app_version.clone()
    }
    fn commit_revision(&self) -> String {
        self.commit_revision.clone()
    }
    fn cpu_model(&self) -> String {
        self.cpu_model.clone()
    }
    fn gpu_models(&self) -> Vec<String> {
        self.gpu_models.clone()
    }
    fn driver_status(&self) -> (bool, String, Option<String>) {
        (
            self.driver_ok,
            self.driver_status.clone(),
            self.driver_error.clone(),
        )
    }
    fn has_gaming_wmi(&self) -> Option<bool> {
        self.has_gaming_wmi
    }
    fn has_battery_wmi(&self) -> Option<bool> {
        self.has_battery_wmi
    }
    fn has_nvidia_adapter(&self) -> bool {
        self.has_nvidia
    }
    fn nvidia_d_state(&self) -> Option<u32> {
        self.nvidia_d_state
    }
    fn configured_battery_limit_percent(&self) -> i32 {
        self.battery_limit_percent
    }
    fn battery_health_mwh(&self) -> (Option<i32>, Option<i32>, Option<i32>) {
        self.battery_health_mwh
    }
    fn recent_errors(&self) -> Vec<String> {
        self.recent_errors.clone()
    }
    fn cpu_boost_policy_name(&self) -> String {
        self.cpu_boost_policy_name.clone()
    }
    fn ec_diagnostics(&self, _model: &str) -> crate::diagnostics::EcDiagnosticsSnapshot {
        self.ec_diagnostics.clone()
    }
    fn msr_cpu_power_details(&self) -> crate::diagnostics::PowerLimitDetails {
        self.msr_details.clone()
    }
    fn mmio_cpu_power_details(&self) -> crate::diagnostics::PowerLimitDetails {
        self.mmio_details.clone()
    }
    fn msr_platform_power_limits(&self) -> (Option<i32>, Option<i32>, Option<bool>) {
        self.platform_65c
    }
    fn gpu_display_details(&self, _dgpu_active: bool) -> crate::diagnostics::GpuDisplayDetails {
        self.gpu_display_details.clone()
    }
    fn ec_hid_keyboard_backlight_status(&self) -> Option<crate::diagnostics::EcHidBacklightStatus> {
        self.ec_hid_status
    }
    fn read_macan_fan_table(&self) -> Option<String> {
        self.macan_live_table.clone()
    }
    fn generated_at_utc(&self) -> String {
        self.generated_at_utc.clone()
    }
}

fn probe_wmi_class_exists(
    subsystems: &mut RuntimeSubsystems,
    wmi_lane: &WmiLane,
    clock: &dyn Clock,
    class_name: &str,
    failures: &mut Vec<crate::diagnostics::DiagnosticProbeFailure>,
) -> Option<bool> {
    let permit = match wmi_lane.acquire(clock) {
        Ok(p) => p,
        Err(e) => {
            failures.push(crate::diagnostics::DiagnosticProbeFailure::error(
                "WMI",
                e.to_string(),
            ));
            return None;
        }
    };
    let wmi = match ensure_wmi_in(subsystems) {
        Ok(w) => w,
        Err(e) => {
            permit.complete_err(clock.monotonic_nanos() / 1_000_000);
            failures.push(crate::diagnostics::DiagnosticProbeFailure::error(
                "WMI",
                e.to_string(),
            ));
            return None;
        }
    };
    let query = format!("SELECT __CLASS FROM {class_name}");
    match wmi.exec_query(&query) {
        Ok(rows) => {
            permit.complete_ok(clock.monotonic_nanos() / 1_000_000);
            Some(!rows.is_empty())
        }
        Err(WmiError::NotFound(_)) => {
            permit.complete_ok(clock.monotonic_nanos() / 1_000_000);
            Some(false)
        }
        Err(WmiError::Operation { message, .. })
            if message.contains("0x80041010")
                || message.contains("0x8004100E")
                || preysense_defs::contains_ignore_ascii_case(&message, "invalid class")
                || preysense_defs::contains_ignore_ascii_case(&message, "invalid namespace") =>
        {
            permit.complete_ok(clock.monotonic_nanos() / 1_000_000);
            Some(false)
        }
        Err(e @ WmiError::Stalled { .. }) => {
            let msg = e.to_string();
            let _ = permit.failed(e, clock.monotonic_nanos() / 1_000_000);
            failures.push(crate::diagnostics::DiagnosticProbeFailure::error(
                "WMI", msg,
            ));
            None
        }
        Err(e) => {
            let msg = e.to_string();
            permit.complete_err(clock.monotonic_nanos() / 1_000_000);
            failures.push(crate::diagnostics::DiagnosticProbeFailure::warning(
                "WMI",
                format!("{class_name} query failed: {msg}"),
            ));
            None
        }
    }
}

fn query_wmi_positive_i32(
    subsystems: &mut RuntimeSubsystems,
    wmi_lane: &WmiLane,
    clock: &dyn Clock,
    wql: &str,
    property: &str,
) -> Option<i32> {
    if wmi_lane.is_stalled() {
        return None;
    }
    let permit = wmi_lane.acquire(clock).ok()?;
    let wmi = match ensure_wmi_in(subsystems) {
        Ok(w) => w,
        Err(_) => {
            permit.complete_err(clock.monotonic_nanos() / 1_000_000);
            return None;
        }
    };
    match wmi.exec_query(wql) {
        Ok(rows) => {
            permit.complete_ok(clock.monotonic_nanos() / 1_000_000);
            rows.into_iter().find_map(|row| {
                row.get_u64(property)
                    .filter(|&v| v > 0 && v <= i32::MAX as u64)
                    .map(|v| v as i32)
            })
        }
        Err(e) => {
            let _ = permit.failed(e, clock.monotonic_nanos() / 1_000_000);
            None
        }
    }
}

fn format_gpu_power_range_nvml(min_watts: f64, max_watts: f64) -> String {
    let fmt_val = |v: f64| {
        if (v - v.round()).abs() < 0.05 {
            format!("{:.0}", v.round())
        } else {
            format!("{v:.1}")
        }
    };
    format!("{}–{} W (NVML)", fmt_val(min_watts), fmt_val(max_watts))
}

fn format_calibration_state(state: BatteryHealthControlState) -> String {
    match state {
        BatteryHealthControlState::Full => "Idle (Full)".into(),
        BatteryHealthControlState::Optimized => "Idle (Optimized)".into(),
        BatteryHealthControlState::Calibration => "Active".into(),
        BatteryHealthControlState::Unsupported => "Unsupported".into(),
        BatteryHealthControlState::TemporarilyInaccessible => "Temporarily Inaccessible".into(),
        BatteryHealthControlState::Unknown => "Unknown".into(),
    }
}

fn build_available_gpu_modes_summary(caps: &GpuModeCapabilities) -> Option<String> {
    use preysense_gpu::dds::GpuModeAvailability;
    let modes = [
        ("Auto", &caps.auto),
        ("Optimus", &caps.optimus),
        ("dGPU", &caps.advanced_optimus),
        ("iGPU Only", &caps.igpu_only),
        ("dGPU Only", &caps.dgpu_only),
    ];
    let available: Vec<&str> = modes
        .into_iter()
        .filter(|(_, state)| state.availability != GpuModeAvailability::Unsupported)
        .map(|(name, _)| name)
        .collect();
    (!available.is_empty()).then(|| available.join(", "))
}

fn format_fan_backend_summary(
    native_active: bool,
    direct_ec_boost: bool,
    configured: Option<&str>,
) -> String {
    if native_active {
        "NativeFanTable (Direct EC)".into()
    } else if direct_ec_boost {
        "DirectEcBoost (Direct EC)".into()
    } else if let Some(cfg) = configured.filter(|s| !s.trim().is_empty()) {
        format!("{cfg} (WMI)")
    } else {
        "WMI".into()
    }
}

fn current_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(windows)]
fn read_hklm_sz(subkey: &str, value_name: &str) -> Option<String> {
    use preysense_platform::win32::to_wide_null;
    use preysense_platform::windows::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
    };
    use preysense_platform::windows_core::PCWSTR;
    let subkey_w = to_wide_null(subkey);
    let name_w = to_wide_null(value_name);
    let mut buf = [0u16; 256];
    let mut size_bytes = (buf.len() * 2) as u32;
    // SAFETY: Passive read-only registry query into a writable stack buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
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
    let text = String::from_utf16_lossy(&buf[..end]).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(not(windows))]
fn read_hklm_sz(_subkey: &str, _value_name: &str) -> Option<String> {
    None
}

#[cfg(windows)]
fn read_hklm_dword(subkey: &str, value_name: &str) -> Option<u32> {
    use preysense_platform::win32::to_wide_null;
    use preysense_platform::windows::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
    };
    use preysense_platform::windows_core::PCWSTR;
    let subkey_w = to_wide_null(subkey);
    let name_w = to_wide_null(value_name);
    let mut val = 0u32;
    let mut size_bytes = std::mem::size_of::<u32>() as u32;
    // SAFETY: Passive read-only registry query into a 4-byte stack `u32`.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut val).cast()),
            Some(&mut size_bytes),
        )
    };
    (status.is_ok() && size_bytes == 4).then_some(val)
}

#[cfg(not(windows))]
fn read_hklm_dword(_subkey: &str, _value_name: &str) -> Option<u32> {
    None
}

fn read_windows_version_from_registry() -> Option<String> {
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let product = read_hklm_sz(key, "ProductName")?;
    let display = read_hklm_sz(key, "DisplayVersion");
    let build =
        read_hklm_sz(key, "CurrentBuild").or_else(|| read_hklm_sz(key, "CurrentBuildNumber"));
    let ubr = read_hklm_dword(key, "UBR");
    Some(crate::diagnostics::format_windows_version(
        &product,
        display.as_deref(),
        build.as_deref(),
        ubr,
    ))
}

/// Read-only snapshot of CPU PROCHOT / `MSR_TEMPERATURE_TARGET` (`0x1A2`) state.
/// Persisted factory CPU PROCHOT (`MSR_TEMPERATURE_TARGET` `0x1A2`) baseline
/// paired with the CPU identity key and TjMax that authorized it (matching C#
/// `CpuThermalLimitController.MatchBaseline`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedProchotBaseline {
    pub hardware_key: String,
    pub tj_max_celsius: i32,
    pub offset_celsius: i32,
}

fn match_persisted_prochot_baseline(
    baseline: &PersistedProchotBaseline,
    current_key: Option<&str>,
    snapshot: &preysense_driver::msr::ProchotSnapshot,
) -> Option<i32> {
    let key = current_key.filter(|k| !k.is_empty())?;
    if baseline.hardware_key.is_empty() || baseline.hardware_key != key {
        return None;
    }
    if baseline.tj_max_celsius != snapshot.tj_max_celsius {
        return None;
    }
    if baseline.offset_celsius < 0
        || (baseline.offset_celsius as u32) > snapshot.tcc_offset_mask
        || snapshot.tj_max_celsius - baseline.offset_celsius < CpuProchotReadback::MIN_THERMAL_C
    {
        return None;
    }
    Some(baseline.offset_celsius)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuProchotStatusSnapshot {
    pub tj_max_celsius: i32,
    pub effective_celsius: i32,
    pub factory_celsius: i32,
    pub can_write: bool,
    pub locked: bool,
    pub minimum_celsius: i32,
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
        cfg.wmi_gaming_object_path = r#"AcerGamingFunction.InstanceName="ACPI\\PNP0C14\\0""#.into();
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

    #[test]
    fn cimv2_native_gate_is_distinct_and_stalled_wmi_lane_gates_battery_status() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        assert_eq!(
            NativeWmiGateKind::from_namespace(r"root\wmi"),
            NativeWmiGateKind::AcerWmi
        );
        assert_eq!(
            NativeWmiGateKind::from_namespace(r"ROOT\CIMV2"),
            NativeWmiGateKind::Cimv2
        );
        assert_eq!(
            NativeWmiGateKind::from_namespace(r"root\standardcimv2"),
            NativeWmiGateKind::Other
        );

        // NativeWmiGate serializes brief healthy overlaps instead of failing immediately,
        // and immediately releases waiters when a call marks the gate stalled.
        let gate = Arc::new(NativeWmiGate::new());
        let g1 = gate.acquire("ExecQuery", "busy", Duration::from_secs(1)).unwrap();
        let g_bg = Arc::clone(&gate);
        let waiter = std::thread::spawn(move || {
            g_bg.acquire("ExecQuery", "busy", Duration::from_secs(1)).is_ok()
        });
        std::thread::sleep(Duration::from_millis(25));
        drop(g1);
        assert!(waiter.join().unwrap());

        let stalled_gate = Arc::new(NativeWmiGate::new());
        let g2 = stalled_gate
            .acquire("ExecQuery", "busy", Duration::from_secs(1))
            .unwrap();
        let s_bg = Arc::clone(&stalled_gate);
        let stalled_waiter = std::thread::spawn(move || {
            s_bg.acquire("ExecQuery", "busy", Duration::from_secs(2))
                .err()
        });
        std::thread::sleep(Duration::from_millis(25));
        let detached = g2.detach_into_stall();
        assert!(matches!(
            stalled_waiter.join().unwrap(),
            Some(WmiError::Stalled { .. })
        ));
        assert!(detached.is_stalled());
        let recovered = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let r_flag = Arc::clone(&recovered);
        detached.on_recover(move || r_flag.store(true, Ordering::Release));
        assert!(!recovered.load(Ordering::Acquire));
        assert!(matches!(
            detached.acquire("ExecQuery", "busy", Duration::from_millis(50)),
            Err(WmiError::Stalled { .. })
        ));
        // Clearing after the blocked worker unwinds unlocks the gate and runs callbacks.
        detached.clear_stalled();
        assert!(!detached.is_stalled());
        assert!(recovered.load(Ordering::Acquire));
        assert!(
            detached
                .acquire("ExecQuery", "busy", Duration::from_millis(50))
                .is_ok()
        );

        // Verify ThreadedMtaWmiSession itself recovers after a stalled worker finishes unwinding.
        let (release, blocked) = mpsc::channel();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        struct SlowThenUnwind {
            calls: Arc<AtomicUsize>,
            blocked: Receiver<()>,
        }
        impl WmiSession for SlowThenUnwind {
            fn namespace(&self) -> &str {
                wmi_defs::NAMESPACE
            }
            fn get_object(&mut self, _: &str) -> Result<WmiObject, WmiError> {
                Ok(WmiObject::default())
            }
            fn exec_query(&mut self, _: &str) -> Result<Vec<WmiObject>, WmiError> {
                Ok(Vec::new())
            }
            fn exec_method(
                &mut self,
                _: &str,
                _: &str,
                _: &[(&str, WmiValue)],
            ) -> Result<WmiObject, WmiError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                let _ = self.blocked.recv_timeout(Duration::from_secs(2));
                Ok(WmiObject::default())
            }
        }
        let mut session = ThreadedMtaWmiSession::with_factory(wmi_defs::NAMESPACE, move || {
            Ok(SlowThenUnwind {
                calls: calls_ref,
                blocked,
            })
        });
        session.get_object("warmup").unwrap();
        session.timeout = Duration::from_millis(60);
        assert!(matches!(
            session.exec_method("path", "method", &[]),
            Err(WmiError::Stalled { .. })
        ));
        // Still stalled while worker is blocked.
        assert!(matches!(
            session.get_object("retry"),
            Err(WmiError::Stalled { .. })
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        drop(release);
        // Wait for the worker thread to finish unwinding.
        let deadline = Instant::now() + Duration::from_secs(1);
        while session
            .stalled_worker
            .as_ref()
            .is_some_and(|w| !w.has_exited())
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        // Custom factories are one-shot, so recovery clears the stall and reports factory consumed
        // rather than permanently returning WmiError::Stalled.
        assert!(matches!(
            session.get_object("after_unwind"),
            Err(WmiError::Connect { .. })
        ));

        struct CountingBatteryWmi(Arc<AtomicUsize>);
        impl BatteryWmiTransport for CountingBatteryWmi {
            fn read_health_control_status(
                &mut self,
            ) -> crate::battery::BatteryHealthControlReading {
                self.0.fetch_add(1, Ordering::SeqCst);
                crate::battery::BatteryHealthControlReading {
                    state: BatteryHealthControlState::Full,
                    function_list_mask: Some(0x03),
                    raw_status_byte: Some(0x01),
                    return_code: Some(0),
                    is_wmi_class_present: true,
                    detail: String::new(),
                }
            }
            fn set_battery_health_control(&mut self, _args: SetBatteryHealthControlArgs) -> bool {
                self.0.fetch_add(1, Ordering::SeqCst);
                true
            }
        }
        struct NoopBatteryConfig;
        impl BatteryConfigStore for NoopBatteryConfig {
            fn read_charge_limit_enabled(&self) -> Option<bool> {
                Some(false)
            }
            fn write_charge_limit_enabled(&mut self, _: bool) -> Result<(), String> {
                Ok(())
            }
            fn read_calibration_in_progress(&self) -> Option<bool> {
                Some(false)
            }
            fn write_calibration_in_progress(&mut self, _: bool) -> Result<(), String> {
                Ok(())
            }
            fn write_last_calibrated_unix_ms(&mut self, _: i64) -> Result<(), String> {
                Ok(())
            }
        }
        struct NoopSleepGuard;
        impl BatterySleepGuard for NoopSleepGuard {
            fn acquire(&mut self) -> bool {
                true
            }
            fn release(&mut self) {}
            fn is_active(&self) -> bool {
                false
            }
        }

        let (release, blocked) = mpsc::channel();
        let (requests, seen) = mpsc::sync_channel(1);
        let mut proxy = ThreadedMtaWmiSession::with_factory(wmi_defs::NAMESPACE, move || {
            Ok(BlockedProvider { requests, blocked })
        });
        proxy.get_object("warmup").unwrap();
        proxy.timeout = Duration::from_millis(60);

        let wmi_calls = Arc::new(AtomicUsize::new(0));
        let clock = Arc::new(FakeClock::default());
        let mut cfg = HardwareRuntimeConfig::new("test", clock.clone());
        cfg.wmi_gaming_object_path = r#"AcerGamingFunction.InstanceName="ACPI\\PNP0C14\\0""#.into();
        let mut sub = RuntimeSubsystems::with_providers(
            clock,
            Arc::new(FakePowerStateProvider::with_power_state(Some(
                POWER_DEVICE_D3,
            ))),
            Arc::new(|| PowerSourceKind::Ac),
        );
        sub.wmi_session = Some(Box::new(proxy));
        sub.battery_service = Some(BatteryService::new(
            BoxBatteryWmiTransport(Box::new(CountingBatteryWmi(wmi_calls.clone()))),
            BoxBatteryConfigStore(Box::new(NoopBatteryConfig)),
            BoxBatterySleepGuard(Box::new(NoopSleepGuard)),
        ));
        let mut backend = ProductionHardwareBackend::new(cfg, sub);

        // Stall the WMI lane via a blocked method call.
        assert!(matches!(
            backend.read_boot_animation_and_sound(),
            Err(HardwareBackendError::TemporarilyUnavailable(_))
        ));
        seen.recv_timeout(Duration::from_millis(500)).unwrap();

        // Both battery_calibration_status() and notify_resume() must fail closed without invoking WMI.
        let status = backend.battery_calibration_status();
        assert_eq!(
            status,
            Some((
                0,
                preysense_contracts::RuntimeCapabilityState::TemporarilyInaccessible
            ))
        );
        assert!(backend.notify_resume().is_ok());
        assert_eq!(wmi_calls.load(Ordering::SeqCst), 0);

        drop(backend);
        drop(release);
    }

    #[test]
    fn usb_power_off_charging_rejects_bogus_off_payloads() {
        let clock = Arc::new(FakeClock::default());

        for (raw, expected) in [
            (0x0A_1F_00u64, Ok(0)),
            (0x14_1F_00u64, Ok(0)),
            (0x1E_1F_00u64, Ok(0)),
            (0x0A_0F_00u64, Ok(10)),
            (0x14_0F_00u64, Ok(20)),
            (0x1E_0F_00u64, Ok(30)),
            (0x00_1F_00u64, Err(())),
            (0x05_1F_00u64, Err(())),
            (0x28_0F_00u64, Err(())),
        ] {
            let mut cfg = HardwareRuntimeConfig::new("test", clock.clone());
            cfg.wmi_apge_object_path = Some(r#"APGeAction.InstanceName="ACPI\\PNP0C14\\0""#.into());
            let mut mock = MockWmiSession::new(wmi_defs::NAMESPACE);
            let mut out = WmiObject::default();
            out.properties.insert("uiOutput".into(), WmiValue::U64(raw));
            mock.method_responses.insert(
                (
                    r#"APGeAction.InstanceName="ACPI\\PNP0C14\\0""#.into(),
                    "GetFunction".into(),
                ),
                out,
            );
            let mut sub = RuntimeSubsystems::with_providers(
                clock.clone(),
                Arc::new(FakePowerStateProvider::with_power_state(Some(
                    POWER_DEVICE_D3,
                ))),
                Arc::new(|| PowerSourceKind::Ac),
            );
            sub.wmi_session = Some(Box::new(mock));
            let mut backend = ProductionHardwareBackend::new(cfg, sub);
            let res = backend.read_usb_power_off_charging_cutoff();
            match expected {
                Ok(v) => assert_eq!(res.unwrap(), v, "raw=0x{raw:06X}"),
                Err(()) => assert!(res.is_err(), "expected error for raw=0x{raw:06X}"),
            }
        }
    }

    #[test]
    fn diagnostics_collector_respects_d3_sleep_and_reports_panel_id_not_gpu_name() {
        use preysense_gpu::nvml::FakeNvmlApi;

        struct StubDisplayOs;
        impl DisplayOsAdapter for StubDisplayOs {
            fn read_panel_routes(&self, _include_inactive: bool) -> Vec<PanelRoute> {
                vec![PanelRoute {
                    source: Some(r"\\.\DISPLAY1".into()),
                    technology: 11, // DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
                    base_technology: 11,
                    device_path: Some(
                        r"\\?\DISPLAY#BOE0C29#4&1234&0&UID8388688#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
                            .into(),
                    ),
                    friendly_name: None,
                    source_adapter: 1,
                    source_id: 0,
                    target_adapter: 1,
                    target_id: 0,
                    target_available: true,
                }]
            }
            fn enum_display_devices(&self) -> Vec<crate::display::DisplayDeviceInfo> {
                Vec::new()
            }
            fn enum_monitor_interfaces(
                &self,
                _adapter_device_name: &str,
            ) -> Vec<crate::display::DisplayDeviceInfo> {
                Vec::new()
            }
            fn current_display_mode(&self, _device_name: &str) -> Option<DisplayMode> {
                Some(DisplayMode {
                    width: 2560,
                    height: 1600,
                    bits_per_pel: 32,
                    display_frequency: 240,
                    ..DisplayMode::default()
                })
            }
            fn enumerate_display_modes(&self, _device_name: &str) -> Vec<DisplayMode> {
                vec![
                    DisplayMode {
                        width: 2560,
                        height: 1600,
                        bits_per_pel: 32,
                        display_frequency: 60,
                        ..DisplayMode::default()
                    },
                    DisplayMode {
                        width: 2560,
                        height: 1600,
                        bits_per_pel: 32,
                        display_frequency: 240,
                        ..DisplayMode::default()
                    },
                ]
            }
            fn change_display_frequency(
                &mut self,
                _device_name: &str,
                _mode: &DisplayMode,
                _hz: u32,
            ) -> Result<(), i32> {
                Err(-1)
            }
            fn read_monitor_edid(&self, _device_path: &str) -> Option<Vec<u8>> {
                None
            }
            fn read_active_internal_monitor_instances(&self) -> Vec<String> {
                vec![
                    r"\\?\DISPLAY#BOE0C29#4&1234&0&UID8388688#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
                        .into(),
                ]
            }
        }

        let nvml_api = Arc::new(Mutex::new(FakeNvmlApi::default()));
        let clock = Arc::new(FakeClock::default());
        let cfg = HardwareRuntimeConfig::new("Predator PHN16S-71", clock.clone());
        let mut sub = RuntimeSubsystems::with_providers(
            clock,
            Arc::new(FakePowerStateProvider::with_power_state(Some(
                POWER_DEVICE_D3,
            ))),
            Arc::new(|| PowerSourceKind::Ac),
        );
        sub.nvml = Some(Arc::new(NvmlManager::new(SharedNvmlApi(nvml_api.clone()))));
        sub.display_manager = Some(DisplayManager::new(BoxDisplayOsAdapter(Box::new(
            StubDisplayOs,
        ))));
        let factory_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fc_wmi = factory_calls.clone();
        sub.wmi_session_factory = Some(Box::new(move || {
            fc_wmi.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err("should not probe".into())
        }));

        let mut backend = ProductionHardwareBackend::new(cfg, sub);
        let input = RuntimeDiagnosticsInput {
            gpu_models: vec!["NVIDIA GeForce RTX 5070 Ti Laptop GPU".into()],
            allow_lazy_probe: false,
            ..Default::default()
        };
        let report = backend.collect_diagnostics_report(&input);

        // Must never invoke lazy factories when allow_lazy_probe == false.
        assert_eq!(factory_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        // Must never initialize/wake NVML while dGPU is in D3.
        let guard = nvml_api.lock().unwrap();
        assert_eq!(guard.init_calls, 0);
        assert_eq!(guard.query_calls, 0);
        drop(guard);

        assert_eq!(
            report.gpu_display.dgpu_power_state.as_deref(),
            Some("D3 (Asleep)")
        );
        assert_eq!(report.gpu_display.display_panel.as_deref(), Some("BOE0C29"));
        assert_eq!(
            report.gpu_display.current_refresh_rate.as_deref(),
            Some("240 Hz")
        );
        assert_eq!(
            report.gpu_display.supported_refresh_rates.as_deref(),
            Some("240 Hz, 60 Hz")
        );
        assert_ne!(report.cpu_power.available_interfaces, "Lazy / Unprobed");
        assert_eq!(report.cpu_power.msr_pl1_watts, None);
        assert_eq!(report.cpu_power.mmio_pl1_watts, None);
        assert_eq!(format_gpu_power_range_nvml(50.0, 115.0), "50–115 W (NVML)");
        assert_eq!(
            format_gpu_power_range_nvml(50.5, 115.0),
            "50.5–115 W (NVML)"
        );
    }

    #[test]
    fn verify_epo_config_header_matches_dtt_segment_layout() {
        let seg1_payload = b"hello-dtt-seg1";
        let seg2_payload = b"second-segment-data";
        let mut raw = Vec::new();
        for payload in [seg1_payload.as_slice(), seg2_payload.as_slice()] {
            let crc = fnv1a32_seed0(payload);
            raw.extend_from_slice(&DTT_MAGIC.to_le_bytes());
            raw.extend_from_slice(&DTT_HEADER_VERSION.to_le_bytes());
            raw.extend_from_slice(&1u16.to_le_bytes()); // flags = LZMA
            raw.extend_from_slice(&(DTT_HEADER_SIZE as u16).to_le_bytes());
            raw.extend_from_slice(&crc.to_le_bytes()); // [8..12] CRC
            raw.extend_from_slice(&(payload.len() as u32).to_le_bytes()); // [12..16] length
            raw.extend_from_slice(payload);
        }

        let dir = std::env::temp_dir().join(format!(
            "preysense_epo_hdr_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("epo.config");
        std::fs::write(&file, &raw).unwrap();

        let clock = Arc::new(FakeClock::default());
        let mut cfg = HardwareRuntimeConfig::new("Predator PHN16S-71", clock.clone());
        cfg.epo_config_path = Some(file.clone());
        let sub = RuntimeSubsystems::with_providers(
            clock,
            Arc::new(FakePowerStateProvider::with_power_state(Some(
                POWER_DEVICE_D3,
            ))),
            Arc::new(|| PowerSourceKind::Ac),
        );
        let backend = ProductionHardwareBackend::new(cfg, sub);
        assert_eq!(backend.verify_epo_config_header(), Ok(true));

        // Corrupting the second segment CRC must fail validation.
        let bad_offset = DTT_HEADER_SIZE + seg1_payload.len() + 8;
        raw[bad_offset] ^= 0xFF;
        std::fs::write(&file, &raw).unwrap();
        assert_eq!(backend.verify_epo_config_header(), Ok(false));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod gpu_nvml_overlay_field_tests {
    use super::*;
    use preysense_gpu::nvml::NvmlMemoryInfo;

    #[test]
    fn apply_nvml_gpu_sample_maps_memory_used_power_limit_and_throttle() {
        let mut out = gpu_telemetry_unavailable(GpuSensorSupply::Unavailable, 42);
        let sample = NvmlTelemetrySample {
            temp_celsius: Some(64),
            utilization_percent: Some(78),
            graphics_clock_mhz: Some(2100),
            memory_clock_mhz: Some(9000),
            power_watts: Some(85.5),
            power_limit_watts: Some(115.0),
            memory_info: Some(NvmlMemoryInfo {
                used_mb: 2048,
                total_mb: 8192,
            }),
            throttle_reasons: Some(0x004),
            ..NvmlTelemetrySample::default()
        };

        apply_nvml_gpu_sample(&mut out, &sample, 42);

        assert_eq!(out.supply, GpuSensorSupply::Available);
        assert_eq!(out.mem_used_mb, TelemetrySample::fresh(2048, 42));
        assert_eq!(out.power_limit_watts, TelemetrySample::fresh(115.0, 42));
        assert_eq!(out.throttle_reasons, TelemetrySample::fresh(0x004, 42));
        assert_eq!(out.temp_celsius.value, Some(64));
        assert_eq!(out.power_watts.value, Some(85.5));
    }

    #[test]
    fn apply_nvml_gpu_sample_keeps_missing_fields_unavailable_and_accepts_zero() {
        let mut missing = gpu_telemetry_unavailable(GpuSensorSupply::Unavailable, 7);
        apply_nvml_gpu_sample(
            &mut missing,
            &NvmlTelemetrySample {
                temp_celsius: Some(50),
                power_limit_watts: Some(0.0),
                memory_info: None,
                throttle_reasons: None,
                ..NvmlTelemetrySample::default()
            },
            7,
        );
        assert_eq!(missing.mem_used_mb.value, None);
        assert_eq!(missing.power_limit_watts.value, None);
        assert_eq!(missing.throttle_reasons.value, None);

        let mut zero = gpu_telemetry_unavailable(GpuSensorSupply::Unavailable, 8);
        apply_nvml_gpu_sample(
            &mut zero,
            &NvmlTelemetrySample {
                memory_info: Some(NvmlMemoryInfo {
                    used_mb: 0,
                    total_mb: 8192,
                }),
                throttle_reasons: Some(0),
                power_limit_watts: Some(f32::NAN),
                ..NvmlTelemetrySample::default()
            },
            8,
        );
        assert_eq!(zero.mem_used_mb, TelemetrySample::fresh(0, 8));
        assert_eq!(zero.throttle_reasons, TelemetrySample::fresh(0, 8));
        assert_eq!(zero.power_limit_watts.value, None);
    }
}

#[cfg(test)]
mod rom_boost_profile_tests {
    use super::normalize_rom_boost_profile;
    use crate::fans::references::CompalFanCurve;
    use crate::fans::types::{FanBoostReference, FanCurveProfile, SoftwareCoolingPoint};

    #[test]
    fn rom_boost_models_refuse_software_without_rom_curve_and_convert_rpm_rows() {
        let profile = FanCurveProfile::generic_default();
        assert!(normalize_rom_boost_profile(profile.clone(), true).is_none());
        assert_eq!(
            normalize_rom_boost_profile(profile.clone(), false),
            Some(profile)
        );

        let rom = CompalFanCurve::for_unidentified_neo(0x01).unwrap();
        let rpm_60 = rom.estimate_target_rpm_at_temp(60, 20, false);
        let gpu_rpm_65 = rom.estimate_target_rpm_at_temp(65, 30, true);
        let mut with_rom = FanCurveProfile::generic_default();
        with_rom.rom_curve = Some(rom);
        with_rom.software_cooling_points = vec![
            SoftwareCoolingPoint {
                cpu_temp_c: 60,
                gpu_temp_c: 65,
                cooling_percent: 0,
                gpu_cooling_percent: None,
                cpu_target_rpm: Some(rpm_60),
                gpu_target_rpm: Some(gpu_rpm_65),
            },
            SoftwareCoolingPoint {
                cpu_temp_c: 80,
                gpu_temp_c: 80,
                cooling_percent: 47,
                gpu_cooling_percent: Some(55),
                cpu_target_rpm: None,
                gpu_target_rpm: None,
            },
        ];
        let normalized = normalize_rom_boost_profile(with_rom, true).unwrap();
        let p0 = &normalized.software_cooling_points[0];
        assert_eq!((p0.cooling_percent, p0.gpu_cooling_percent), (20, Some(30)));
        assert_eq!((p0.cpu_target_rpm, p0.gpu_target_rpm), (None, None));
        let p1 = &normalized.software_cooling_points[1];
        assert_eq!((p1.cooling_percent, p1.gpu_cooling_percent), (40, Some(50)));
    }
}
