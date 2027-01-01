//! Strictly lazy production hardware adapter factories for `preysense-core`:
//! - Production NVPCF [`RuntimeTransport`], file-backed [`RuntimeRecovery`], SCM `nvpcf`
//!   status query, and [`build_production_gpu_power_cap_factory`] bridging `preysense-gpu`.
//! - [`DriverPhysicalMemoryAccess`] implementing `preysense_lighting::devices::PhysicalMemoryByteAccess`
//!   over a shared lazy [`DriverBackend`].
//! - Lazy live native EC [`FanHardwareAdapter`] factory ([`build_production_fan_adapter`]) for
//!   all live-qualified `FanHardwareProfile` families (`Neo16S`, `Macan`, `Compass`, `Zpc`/`Zpd`,
//!   and `Discovery`), strictly enforcing `hw_profile.layout.is_live_write_supported()`.
//! - Lazy [`WmiDirectEcBoostAdapter`] implementing `SendDirectEcBoostWmiAdapter` for qualified
//!   direct-EC boost families.
//!
//! Safety & laziness invariant: constructing any adapter or factory in this module performs
//! ZERO hardware I/O, ZERO driver opens, ZERO WMI/COM calls, ZERO DLL loads, ZERO SCM queries,
//! and ZERO dGPU wakes.

use std::collections::HashMap;
use std::ffi::c_void;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use preysense_contracts::{Clock, PowerSourceKind};
use preysense_driver::driver_abi::{
    CpuDriverBackend, DriverBackend, DriverDeviceOps, IOCTL_PORT_READ, IOCTL_PORT_WRITE,
    IteChipInfo, PhysicalMemoryByteAccess as DriverPhysMemAccess,
};
use preysense_driver::eram::{
    ERAM_PHN16_71_BASE, read_it5570_xram_byte, read_it5570_xram_bytes,
};
use preysense_gpu::nvml::{
    NVML_FI_DEV_POWER_AVERAGE, NVML_FI_DEV_POWER_CURRENT_LIMIT, NVML_FI_DEV_POWER_DEFAULT_LIMIT,
    NVML_FI_DEV_POWER_INSTANT, NVML_FI_DEV_POWER_MAX_LIMIT, NVML_FI_DEV_POWER_MIN_LIMIT,
    NVML_SUCCESS, NVML_TEMPERATURE_GPU, NvmlFieldValue,
};
use preysense_gpu::nvpcf::{
    CLEAR_OVERRIDE_SENTINEL, GpuPowerCap, PcfTelemetryReadout, RuntimePcfPacket, V2_BANK0_TYPE,
    V2_BANK3_TYPE, V2_BANK5_TYPE, V2_BANK6_TYPE, V2_BANK7_TYPE, V2_BYTES,
    V2_UNOVERRIDDEN_BANK0_TYPE,
};
use preysense_gpu::power_gate::{
    AdapterIdentity, GpuPowerStateProvider, IdentityBinding, POWER_DEVICE_D0, POWER_DEVICE_D1,
    POWER_DEVICE_D3, PowerGate, SafeLibrary, WindowsAdapterInfo, can_query_adapter,
    get_kernel_boot_session_id, guard_ffi_call, sha256_upper_hex_fips,
};
use preysense_gpu::raw_rm::{
    PcfEntryPoints, PowerLimitField, RAW_RM_API, RAW_RM_PACKET_SIZE, RawRmAbi, RawRmChannel,
    RawRmContract, RawRmDispatcher, RawRmPacket, RecoveryAssessment, RecoveryTransitions,
    RuntimeObservation, RuntimeQualification, RuntimeRecovery, RuntimeSampling, RuntimeState,
    RuntimeTransport, SELECTOR_F7, SELECTOR_F8, SELECTOR_FE, SleepSafePcfContext,
    SleepSafeWriteResult, TelemetryConfidence, default_recovery_root, ensure_shared_nvapi_loaded,
    resolve_pcf_entry_points,
};
use preysense_platform::try_lock_unpoisoned;
use preysense_platform::win32::is_current_process_elevated;
use preysense_platform::windows::Win32::Foundation::{
    ERROR_SERVICE_DOES_NOT_EXIST, GetLastError, HMODULE,
};
use preysense_platform::windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleW,
};
use preysense_platform::windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_HANDLE,
    SC_MANAGER_CONNECT, SERVICE_CONTINUE_PENDING, SERVICE_PAUSE_PENDING, SERVICE_PAUSED,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STOP_PENDING, SERVICE_STOPPED,
};
use preysense_platform::windows_core::PCWSTR;
use serde_json::{Value, json};

use crate::cpu::adapter_power_limit::PhysicalMemoryByteAccess as CorePhysMemAccess;
use crate::diagnostics::zpc_validation::{
    ZPC_EXPECTED_CHIP_ID, ZPC_FAN_STAGE_ADDRESS, ZPC_FANM_ADDRESS, ZPC_SNAPSHOT_SIZE_BYTES,
    ZPC_TABLE_BASE_ADDRESS, ZPC_VARIANT_SELECTOR_ADDRESS, ZpcByteWriteStep, ZpcProbeSnapshot,
};
use crate::diagnostics::{
    PhysicalMemoryByteAccess as DiagPhysMemAccess, has_predator_signature_for_telemetry,
};
use crate::fans::controllers::{
    CompassFanTableCompiler, DirectEcBoostWmiAdapter, NativeEcFanTableController,
    ZpcFanTableCompiler,
};
use crate::fans::coordinator::{EtronFanAdapter, FanHardwareAdapter};
use crate::fans::discovery_controller::{
    DiscoveryEcTransport, DiscoveryFirmwareFanController, DiscoverySnapshot,
};
use crate::fans::quanta::{
    EXPECTED_ITE_CHIP_ID, FANM_ADDR, LOADED_SLOT_ADDR, QUANTA_TABLE_BASE, QuantaEcSnapshotReader,
    QuantaFanSlotMapping, SNAPSHOT_SIZE_BYTES, STAGE_ADDR, VARIANT_SELECTOR_ADDR,
};
use crate::fans::references::{
    CompassFanReference, DiscoveryFanReference, EtronFanReference, FactoryFanReference,
    MacanFanReference, ZpcFanReference, ZpcFanTable, ZpdFanReference,
};
use crate::fans::registry::{FanHardwareProfile, FanReferenceResolver};
use crate::fans::types::{
    FactoryFanTable, FanCurveProfile, FanFamilyId, FanReferenceIdentity, NativeFanTableLayout,
};
use crate::hardware_runtime::{
    GpuPowerCapFactory, PowerSourceReader, SendDirectEcBoostWmiAdapter, SharedPowerStateProvider,
};

// ---------------------------------------------------------------------------
// Shared lazy closure contracts
// ---------------------------------------------------------------------------

/// Lazy resolver returning a shared [`DriverBackend`] when available.
pub type DriverResolver = Arc<dyn Fn() -> Option<Arc<DriverBackend>> + Send + Sync>;

/// Lazy reader returning the active WMI power-mode byte (`0x00`/`0x01`/`0x04`/`0x05`/`0x06`).
pub type PowerModeReader = Arc<dyn Fn() -> Option<u8> + Send + Sync>;

/// Lazy predicate returning `true` when both CPU and GPU fans report OEM Auto via WMI.
pub type BothFansAutoReader = Arc<dyn Fn() -> bool + Send + Sync>;

/// Lazy `AcerGamingFunction` method invoker returning `Some(gmOutput)` only when status byte is 0.
pub type GamingWmiInvoker = Arc<dyn Fn(&str, u64) -> Option<u64> + Send + Sync>;

const WMI_MISC_POWER_MODE: u64 = 0x000B;
const WMI_FAN_BEHAVIOR_CUSTOM: u64 = 0xC3_0009;
const WMI_GET_FAN_BEHAVIOR_CPU: u64 = 1;
const WMI_GET_FAN_BEHAVIOR_GPU: u64 = 8;

/// Builds a lazy [`PowerModeReader`] from a [`GamingWmiInvoker`] (`GetGamingMiscSetting(0x000B)`).
pub fn power_mode_reader_from_wmi(invoker: GamingWmiInvoker) -> PowerModeReader {
    Arc::new(move || {
        let out = invoker("GetGamingMiscSetting", WMI_MISC_POWER_MODE)?;
        Some(((out >> 8) & 0xFF) as u8)
    })
}

/// Builds a lazy [`BothFansAutoReader`] matching `WmiController.BothFansReadBackAuto()`.
pub fn both_fans_auto_reader_from_wmi(invoker: GamingWmiInvoker) -> BothFansAutoReader {
    Arc::new(move || {
        let Some(cpu) = invoker("GetGamingFanBehavior", WMI_GET_FAN_BEHAVIOR_CPU) else {
            return false;
        };
        let Some(gpu) = invoker("GetGamingFanBehavior", WMI_GET_FAN_BEHAVIOR_GPU) else {
            return false;
        };
        ((cpu >> 8) & 3) == 1 && ((gpu >> 14) & 3) == 1
    })
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---------------------------------------------------------------------------
// 1. DriverPhysicalMemoryAccess (EC lighting bridge)
// ---------------------------------------------------------------------------

/// Strictly lazy physical-memory bridge implementing
/// [`preysense_lighting::devices::PhysicalMemoryByteAccess`] over a shared [`DriverBackend`].
///
/// Construction performs zero driver opens, service checks, or IOCTLs. Reads and writes
/// succeed only when the resolved backend is already initialized.
#[derive(Clone)]
pub struct DriverPhysicalMemoryAccess {
    resolver: DriverResolver,
}

impl fmt::Debug for DriverPhysicalMemoryAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DriverPhysicalMemoryAccess")
            .finish_non_exhaustive()
    }
}

impl DriverPhysicalMemoryAccess {
    /// Creates a lazy bridge resolving [`DriverBackend`] on demand.
    pub fn new(resolver: impl Fn() -> Option<Arc<DriverBackend>> + Send + Sync + 'static) -> Self {
        Self {
            resolver: Arc::new(resolver),
        }
    }

    /// Creates a lazy bridge referencing an existing [`Arc<DriverBackend>`] without opening it.
    pub fn from_shared(driver: Arc<DriverBackend>) -> Self {
        Self::new(move || Some(Arc::clone(&driver)))
    }

    /// Creates a lazy bridge reading from a shared optional driver slot without blocking or opening.
    pub fn from_shared_slot(slot: Arc<Mutex<Option<Arc<DriverBackend>>>>) -> Self {
        Self::new(move || try_lock_unpoisoned(&slot).and_then(|guard| guard.clone()))
    }
}

impl preysense_lighting::devices::PhysicalMemoryByteAccess for DriverPhysicalMemoryAccess {
    fn read_physical_byte(&self, physical_address: u64) -> Option<u8> {
        let driver = (self.resolver)()?;
        if !driver.is_initialized() {
            return None;
        }
        DriverPhysMemAccess::read_physical_byte(driver.as_ref(), physical_address)
    }

    fn write_physical_byte(&self, physical_address: u64, value: u8) -> bool {
        let Some(driver) = (self.resolver)() else {
            return false;
        };
        if !driver.is_initialized() {
            return false;
        }
        DriverPhysMemAccess::write_physical_byte(driver.as_ref(), physical_address, value)
    }
}

// ---------------------------------------------------------------------------
// 2. Production NVPCF: SCM status, FileRuntimeRecovery, WindowsNvpcfRuntimeTransport
// ---------------------------------------------------------------------------

struct ScHandleGuard(SC_HANDLE);

impl ScHandleGuard {
    fn new(handle: SC_HANDLE) -> Option<Self> {
        (!handle.is_invalid()).then_some(Self(handle))
    }

    fn raw(&self) -> SC_HANDLE {
        self.0
    }
}

impl Drop for ScHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` is a valid non-null handle returned by OpenSCManagerW/OpenServiceW.
            let _ = unsafe { CloseServiceHandle(self.0) };
        }
    }
}

/// Queries the Windows SCM status of the NVIDIA PCF driver (`nvpcf`), matching
/// `GpuPowerCap.ReadPcfDriverStatus()` in `PreySense.Core/Gpu/GpuPowerCap.cs`.
///
/// Only called by `GpuPowerCap::read_for_discovery` after a failed PCF acquisition.
pub fn read_pcf_driver_status() -> String {
    // SAFETY: Null machine/database selects the local active SCM database with read-only connect access.
    let scm = match unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) } {
        Ok(h) => match ScHandleGuard::new(h) {
            Some(g) => g,
            None => {
                // SAFETY: Reading thread-local Win32 last error is always safe.
                let code = unsafe { GetLastError().0 };
                return format!("Unknown (0x{code:08X})");
            }
        },
        Err(e) => return format!("Unknown (0x{:08X})", e.code().0 as u32),
    };

    let wide_name = to_wide_null("nvpcf");
    // SAFETY: `scm.raw()` is valid and `wide_name` is NUL-terminated for the call duration.
    let svc = match unsafe {
        OpenServiceW(scm.raw(), PCWSTR(wide_name.as_ptr()), SERVICE_QUERY_STATUS)
    } {
        Ok(h) => match ScHandleGuard::new(h) {
            Some(g) => g,
            None => {
                // SAFETY: Reading thread-local Win32 last error is always safe.
                let code = unsafe { GetLastError().0 };
                return if code == ERROR_SERVICE_DOES_NOT_EXIST.0 {
                    "Missing".to_string()
                } else {
                    format!("Unknown (0x{code:08X})")
                };
            }
        },
        Err(e) => {
            let win32 = e.code().0 as u32 & 0xFFFF;
            return if win32 == ERROR_SERVICE_DOES_NOT_EXIST.0 {
                "Missing".to_string()
            } else {
                format!("Unknown (0x{:08X})", e.code().0 as u32)
            };
        }
    };

    let mut status = SERVICE_STATUS::default();
    // SAFETY: `svc.raw()` is valid and `status` is properly aligned writable stack storage.
    if let Err(e) = unsafe { QueryServiceStatus(svc.raw(), &mut status) } {
        return format!("Unknown (0x{:08X})", e.code().0 as u32);
    }

    match status.dwCurrentState {
        x if x == SERVICE_STOPPED => "Stopped".to_string(),
        x if x == SERVICE_START_PENDING => "StartPending".to_string(),
        x if x == SERVICE_STOP_PENDING => "StopPending".to_string(),
        x if x == SERVICE_RUNNING => "Running".to_string(),
        x if x == SERVICE_CONTINUE_PENDING => "ContinuePending".to_string(),
        x if x == SERVICE_PAUSE_PENDING => "PausePending".to_string(),
        x if x == SERVICE_PAUSED => "Paused".to_string(),
        other => format!("Unknown ({})", other.0),
    }
}

type BootSessionFn = Arc<dyn Fn() -> Result<String, String> + Send + Sync>;

static RECOVERY_ARCHIVE_SEQ: AtomicU64 = AtomicU64::new(1);

fn default_nvpwr_root() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    local.join("NvpwrControl").join("state")
}

fn unix_timestamp_string() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("{secs}Z")
}

fn runtime_state_to_str(state: RuntimeState) -> &'static str {
    match state {
        RuntimeState::Ready => "Ready",
        RuntimeState::Applying => "Applying",
        RuntimeState::Verified => "Verified",
        RuntimeState::StoredLimitDiffers => "StoredLimitDiffers",
        RuntimeState::ExternalConstraint => "ExternalConstraint",
        RuntimeState::RequestChanging => "RequestChanging",
        RuntimeState::UnsupportedDriver => "UnsupportedDriver",
        RuntimeState::TransportUnavailable => "TransportUnavailable",
        RuntimeState::PendingRecovery => "PendingRecovery",
        RuntimeState::RecoveryPossible => "RecoveryPossible",
        RuntimeState::RecoveryVerifying => "RecoveryVerifying",
        RuntimeState::RecoveredVerified => "RecoveredVerified",
        RuntimeState::RecoveryFailed => "RecoveryFailed",
        RuntimeState::ExternalStateChanged => "ExternalStateChanged",
        RuntimeState::ManualIntervention => "ManualIntervention",
        RuntimeState::RejectedNoMutation => "RejectedNoMutation",
        RuntimeState::Cancelled => "Cancelled",
    }
}

fn parse_runtime_state(value: &Value) -> Option<RuntimeState> {
    if let Some(s) = value.as_str() {
        return match s {
            "Ready" => Some(RuntimeState::Ready),
            "Applying" => Some(RuntimeState::Applying),
            "Verified" => Some(RuntimeState::Verified),
            "StoredLimitDiffers" => Some(RuntimeState::StoredLimitDiffers),
            "ExternalConstraint" => Some(RuntimeState::ExternalConstraint),
            "RequestChanging" => Some(RuntimeState::RequestChanging),
            "UnsupportedDriver" => Some(RuntimeState::UnsupportedDriver),
            "TransportUnavailable" => Some(RuntimeState::TransportUnavailable),
            "PendingRecovery" => Some(RuntimeState::PendingRecovery),
            "RecoveryPossible" => Some(RuntimeState::RecoveryPossible),
            "RecoveryVerifying" => Some(RuntimeState::RecoveryVerifying),
            "RecoveredVerified" => Some(RuntimeState::RecoveredVerified),
            "RecoveryFailed" => Some(RuntimeState::RecoveryFailed),
            "ExternalStateChanged" => Some(RuntimeState::ExternalStateChanged),
            "ManualIntervention" => Some(RuntimeState::ManualIntervention),
            "RejectedNoMutation" => Some(RuntimeState::RejectedNoMutation),
            "Cancelled" => Some(RuntimeState::Cancelled),
            _ => None,
        };
    }
    match value.as_u64()? {
        0 => Some(RuntimeState::Ready),
        1 => Some(RuntimeState::Applying),
        2 => Some(RuntimeState::Verified),
        3 => Some(RuntimeState::StoredLimitDiffers),
        4 => Some(RuntimeState::ExternalConstraint),
        5 => Some(RuntimeState::RequestChanging),
        6 => Some(RuntimeState::UnsupportedDriver),
        7 => Some(RuntimeState::TransportUnavailable),
        8 => Some(RuntimeState::PendingRecovery),
        9 => Some(RuntimeState::RecoveryPossible),
        10 => Some(RuntimeState::RecoveryVerifying),
        11 => Some(RuntimeState::RecoveredVerified),
        12 => Some(RuntimeState::RecoveryFailed),
        13 => Some(RuntimeState::ExternalStateChanged),
        14 => Some(RuntimeState::ManualIntervention),
        15 => Some(RuntimeState::RejectedNoMutation),
        16 => Some(RuntimeState::Cancelled),
        _ => None,
    }
}

/// File-backed [`RuntimeRecovery`] matching `PreySense.GpuPower/Runtime/RuntimeRecovery.cs`.
///
/// Construction performs zero filesystem or kernel calls. Pending records are stored under
/// `%LocalAppData%\PreySense\GpuPower\runtime-recovery.json` and archived under `runtime-history`
/// once verified.
pub struct FileRuntimeRecovery {
    root: PathBuf,
    nvpwr_root: PathBuf,
    boot_session: BootSessionFn,
    gate: Mutex<()>,
}

impl fmt::Debug for FileRuntimeRecovery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileRuntimeRecovery")
            .field("root", &self.root)
            .field("nvpwr_root", &self.nvpwr_root)
            .finish_non_exhaustive()
    }
}

impl Default for FileRuntimeRecovery {
    fn default() -> Self {
        Self::new()
    }
}

impl FileRuntimeRecovery {
    /// Creates a lazy production recovery manager with default `%LocalAppData%` roots.
    pub fn new() -> Self {
        Self {
            root: default_recovery_root(),
            nvpwr_root: default_nvpwr_root(),
            boot_session: Arc::new(get_kernel_boot_session_id),
            gate: Mutex::new(()),
        }
    }

    /// Creates a recovery manager with explicit paths and boot-session provider (for tests).
    pub fn with_paths(
        root: PathBuf,
        nvpwr_root: PathBuf,
        boot_session: impl Fn() -> Result<String, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            root,
            nvpwr_root,
            boot_session: Arc::new(boot_session),
            gate: Mutex::new(()),
        }
    }

    fn pending_path(&self) -> PathBuf {
        self.root.join("runtime-recovery.json")
    }

    fn load_acknowledgement(&self) -> Option<(String, HashMap<String, String>)> {
        let ack_path = self.root.join("historical-recovery-acknowledgement.json");
        if !ack_path.is_file() {
            return None;
        }
        let text = fs::read_to_string(&ack_path).ok()?;
        let doc: Value = serde_json::from_str(&text).ok()?;
        let classification = doc.get("Classification")?.as_str()?;
        let saved_boot = doc.get("BootSession")?.as_str()?;
        let identity = doc.get("Identity")?.as_str()?.to_string();
        if classification != "HISTORICAL_UNVERIFIED_RESTORE_POST_RESTART" {
            return None;
        }
        let current_boot = (self.boot_session)().ok()?;
        if saved_boot != current_boot {
            return None;
        }
        let map_obj = doc.get("FileSha256")?.as_object()?;
        let mut hashes = HashMap::with_capacity(map_obj.len());
        for (k, v) in map_obj {
            if let Some(hex) = v.as_str() {
                hashes.insert(k.clone(), hex.to_string());
            }
        }
        Some((identity, hashes))
    }

    fn is_acknowledged_historical(&self, path: &Path) -> bool {
        let Some((_, hashes)) = self.load_acknowledgement() else {
            return false;
        };
        let full = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let full_str = full.to_string_lossy();
        let stripped = full_str.strip_prefix(r"\\?\").unwrap_or(&full_str);
        let raw_str = path.to_string_lossy();
        let expected = hashes
            .get(stripped)
            .or_else(|| hashes.get(raw_str.as_ref()))
            .or_else(|| {
                hashes.iter().find_map(|(k, v)| {
                    (k.eq_ignore_ascii_case(stripped) || k.eq_ignore_ascii_case(raw_str.as_ref()))
                        .then_some(v)
                })
            });
        let Some(expected) = expected else {
            return false;
        };
        let Ok(bytes) = fs::read(path) else {
            return false;
        };
        let Ok(actual) = sha256_upper_hex_fips(&bytes) else {
            return false;
        };
        actual.eq_ignore_ascii_case(expected)
    }

    fn inspect_locked(&self) -> RecoveryAssessment {
        let pending = self.pending_path();
        if pending.exists() {
            return match fs::read_to_string(&pending)
                .ok()
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            {
                Some(doc)
                    if doc.get("Identity").and_then(Value::as_str).is_some()
                        && doc.get("State").and_then(parse_runtime_state).is_some() =>
                {
                    let updated = doc
                        .get("UpdatedUtc")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown");
                    let details = doc.get("Details").and_then(Value::as_str).unwrap_or("");
                    RecoveryAssessment {
                        state: RuntimeState::PendingRecovery,
                        details: format!("GPU power recovery pending since {updated}. {details}"),
                    }
                }
                _ => RecoveryAssessment {
                    state: RuntimeState::ManualIntervention,
                    details: "GPU power recovery record is invalid.".to_string(),
                },
            };
        }

        for name in ["pcf-platform-policy-v2.txt", "compact-apply-journal.json"] {
            let path = self.nvpwr_root.join(name);
            if !path.exists() || self.is_acknowledged_historical(&path) {
                continue;
            }
            let text = match fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => {
                    return RecoveryAssessment {
                        state: RuntimeState::ManualIntervention,
                        details: format!("Recovery evidence could not be inspected: {e}"),
                    };
                }
            };
            let state = if name.ends_with(".json") {
                match serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|v| v.get("State")?.as_str().map(str::to_string))
                {
                    Some(s) => s,
                    None => {
                        return RecoveryAssessment {
                            state: RuntimeState::ManualIntervention,
                            details: format!(
                                "Recovery evidence could not be inspected: missing State in {name}."
                            ),
                        };
                    }
                }
            } else {
                text.lines()
                    .find_map(|line| line.strip_prefix("State="))
                    .unwrap_or("")
                    .trim()
                    .to_string()
            };
            if state != "RESTORED" && state != "COMMITTED" {
                return RecoveryAssessment {
                    state: RuntimeState::ManualIntervention,
                    details: format!(
                        "NvpwrControl {name} is {state}. Original evidence is preserved; exact PCF recovery requires manual assessment."
                    ),
                };
            }
        }

        RecoveryAssessment {
            state: RuntimeState::Ready,
            details:
                "No current recovery block. Accepted historical records remain preserved separately."
                    .to_string(),
        }
    }
}

impl RuntimeRecovery for FileRuntimeRecovery {
    fn inspect(&self) -> RecoveryAssessment {
        let _guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        self.inspect_locked()
    }

    fn prepare(
        &self,
        identity: &str,
        target_mw: u32,
        original: &RuntimeObservation,
    ) -> Result<(), String> {
        let _guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        fs::create_dir_all(&self.root)
            .map_err(|e| format!("Failed to create recovery directory: {e}"))?;
        if let Some((ack_identity, _)) = self.load_acknowledgement()
            && ack_identity != identity
        {
            return Err("Historical recovery acknowledgement belongs to another GPU.".to_string());
        }
        let assessment = self.inspect_locked();
        if assessment.blocks_apply() {
            return Err(assessment.details);
        }
        let record = json!({
            "Identity": identity,
            "TargetMw": target_mw,
            "Original": {
                "Identity": original.identity,
                "GpuName": original.gpu_name,
                "Driver": original.driver,
                "Vbios": original.vbios,
                "MaximumWatts": original.maximum_watts,
                "MinimumWatts": original.minimum_watts,
                "EnforcedWatts": original.enforced_watts,
                "PcfRuntimeMw": original.pcf_runtime_mw,
                "Bdf": original.bdf,
                "DriverBinding": original.driver_binding,
            },
            "State": runtime_state_to_str(RuntimeState::PendingRecovery),
            "Details": "Prepared before native dispatch. No automatic restoration is authorized.",
            "UpdatedUtc": unix_timestamp_string(),
        });
        let bytes = serde_json::to_vec_pretty(&record)
            .map_err(|e| format!("Failed to serialize recovery record: {e}"))?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.pending_path())
            .map_err(|e| format!("Failed to create pending recovery record: {e}"))?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("Failed to flush pending recovery record: {e}"))
    }

    fn record(&self, state: RuntimeState, details: &str) -> Result<(), String> {
        let _guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let pending = self.pending_path();
        let text = fs::read_to_string(&pending)
            .map_err(|e| format!("Failed to read pending recovery record: {e}"))?;
        let mut doc: Value = serde_json::from_str(&text)
            .map_err(|e| format!("Recovery record is invalid JSON: {e}"))?;
        let current = doc
            .get("State")
            .and_then(parse_runtime_state)
            .ok_or_else(|| "Recovery record is invalid.".to_string())?;
        if !RecoveryTransitions::allows(current, state) {
            return Err(format!(
                "Recovery transition {current:?} to {state:?} lacks verification."
            ));
        }
        doc["State"] = Value::String(runtime_state_to_str(state).to_string());
        doc["Details"] = Value::String(details.to_string());
        doc["UpdatedUtc"] = Value::String(unix_timestamp_string());

        let tmp = self.root.join("runtime-recovery.json.tmp");
        let bytes = serde_json::to_vec_pretty(&doc)
            .map_err(|e| format!("Failed to serialize recovery update: {e}"))?;
        {
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&tmp)
                .map_err(|e| format!("Failed to open temporary recovery record: {e}"))?;
            file.write_all(&bytes)
                .and_then(|()| file.sync_all())
                .map_err(|e| format!("Failed to flush temporary recovery record: {e}"))?;
        }
        fs::rename(&tmp, &pending)
            .map_err(|e| format!("Failed to replace pending recovery record: {e}"))?;

        if matches!(
            state,
            RuntimeState::Verified
                | RuntimeState::RecoveredVerified
                | RuntimeState::RejectedNoMutation
        ) {
            let archive = self.root.join("runtime-history");
            fs::create_dir_all(&archive)
                .map_err(|e| format!("Failed to create recovery archive directory: {e}"))?;
            let seq = RECOVERY_ARCHIVE_SEQ.fetch_add(1, Ordering::Relaxed);
            let now_ns = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let dest = archive.join(format!("{now_ns:032x}-{}-{seq}.json", std::process::id()));
            fs::rename(&pending, &dest)
                .map_err(|e| format!("Failed to archive completed recovery record: {e}"))?;
        }
        Ok(())
    }
}

/// Snapshot of a single passively-qualified awake NVIDIA adapter read via NVML.
#[derive(Debug, Clone)]
pub struct NvmlAdapterSnapshot {
    pub physical: AdapterIdentity,
    pub binding_readable: bool,
    pub binding_reason: String,
    pub name: String,
    pub driver: String,
    pub vbios: String,
    pub draw_watts: Option<f64>,
    pub enforced_watts: Option<f64>,
    pub default_watts: Option<f64>,
    pub minimum_watts: Option<f64>,
    pub maximum_watts: Option<f64>,
    pub temperature: Option<f64>,
    pub field_average_watts: Option<f64>,
    pub field_average_status: Option<i32>,
    pub field_instant_watts: Option<f64>,
    pub field_min_watts: Option<f64>,
    pub field_min_status: Option<i32>,
    pub field_max_watts: Option<f64>,
    pub field_max_status: Option<i32>,
    pub field_default_watts: Option<f64>,
    pub field_default_status: Option<i32>,
    pub field_current_watts: Option<f64>,
    pub field_current_status: Option<i32>,
}

/// Readout from a scoped NVAPI/PCF/RawRM session for one uniquely bound GPU.
#[derive(Debug, Clone, Default)]
pub struct PcfSessionProbe {
    pub pcf: PcfTelemetryReadout,
    pub has_pcf_set_interface: bool,
    pub raw_f7: Option<u32>,
    pub raw_f8: Option<u32>,
    pub raw_fe: Option<u32>,
    pub rm_failure: Option<String>,
}

/// Pluggable low-level NVML + NVAPI/NVPCF backend operations enabling deterministic tests
/// without touching live GPU hardware, NVML, NVAPI, or SetupDi.
pub trait NvpcfSessionOps: Send + Sync + fmt::Debug {
    fn is_elevated(&self) -> bool;
    fn query_nvml_adapter(
        &self,
        physical: &WindowsAdapterInfo,
        all_physical: &[AdapterIdentity],
    ) -> Result<NvmlAdapterSnapshot, String>;
    fn probe_pcf_and_rm(&self, bdf: &str, driver_binding: &str) -> Result<PcfSessionProbe, String>;
    fn write_pcf_bank5(
        &self,
        bdf: &str,
        driver_binding: &str,
        expected_mw: u32,
        target_mw: Option<u32>,
    ) -> Result<(), String>;
    fn set_pcf_bank5_sleep_safe(&self, target_mw: u32) -> Result<(), String>;
    fn clear_pcf_bank5_sleep_safe(&self) -> Result<(), String>;
}

/// Exact 68-byte C ABI layout of `nvmlPciInfo_t` (`nvmlDeviceGetPciInfo_v3`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvmlPciInfoRaw {
    bus_id_legacy: [u8; 16],
    domain: u32,
    bus: u32,
    device: u32,
    pci_device_id: u32,
    pci_sub_system_id: u32,
    bus_id: [u8; 32],
}

fn c_bytes_to_string(buf: &[u8]) -> String {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).trim().to_string()
}

// NVAPI private interface IDs verified in `PreySense.GpuPower/Runtime.Windows/WindowsRawRmSession.cs`.
const NVAPI_ID_INITIALIZE: u32 = 0x0150_E828;
const NVAPI_ID_ENUM_PHYSICAL_GPUS: u32 = 0xE5AC_921F;
const NVAPI_ID_GPU_GET_BUS_ID: u32 = 0x1BE0_B8E5;
const NVAPI_ID_GPU_GET_BUS_SLOT_ID: u32 = 0x2A0A_350F;
const NVAPI_ID_PCF_V2_GET: u32 = 0x9345_6591;
const NVAPI_ID_PCF_V2_SET: u32 = 0xB787_34AB;

type NvapiQueryInterfaceFn = unsafe extern "C" fn(u32) -> *const c_void;
type NvapiInitFn = unsafe extern "C" fn() -> i32;
type NvapiEnumPhysicalGpusFn = unsafe extern "C" fn(*mut usize, *mut u32) -> i32;
type NvapiGpuGetBusIdFn = unsafe extern "C" fn(usize, *mut u32) -> i32;
type NvapiGpuGetBusSlotIdFn = unsafe extern "C" fn(usize, *mut u32) -> i32;
type NvapiPcfGateFn = unsafe extern "C" fn(i32) -> u8;
type NvapiPcfAcquireFn = unsafe extern "C" fn(i32) -> i32;
type NvapiPcfPacketFn = unsafe extern "C" fn(*mut u8) -> i32;
type RawRmTransportFn = unsafe extern "C" fn(u32, *mut u8, u32, u32, u32, u32, u32) -> i32;

#[derive(Clone, Copy)]
struct CachedNvapiImpl {
    qi_addr: usize,
    impl_base: usize,
    pcf: Option<PcfEntryPoints>,
    transport_rva: Option<u32>,
}

#[derive(Default)]
struct CachedNvapiState {
    initialized: bool,
    qi_addr: usize,
    impl_meta: Option<CachedNvapiImpl>,
}

static NVAPI_PCF_CACHE: Mutex<CachedNvapiState> = Mutex::new(CachedNvapiState {
    initialized: false,
    qi_addr: 0,
    impl_meta: None,
});

struct RawRmFnDispatcher {
    func: RawRmTransportFn,
    gpu_handle: u32,
}

impl fmt::Debug for RawRmFnDispatcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawRmFnDispatcher")
            .field("gpu_handle", &self.gpu_handle)
            .finish_non_exhaustive()
    }
}

impl RawRmDispatcher for RawRmFnDispatcher {
    fn dispatch(
        &mut self,
        api: u32,
        packet: &mut [u8],
        bytes: u32,
        arg4: u32,
        arg5: u32,
        arg6: u32,
        arg7: u32,
    ) -> i32 {
        if api != RAW_RM_API
            || bytes as usize != packet.len()
            || bytes as usize != RAW_RM_PACKET_SIZE
            || arg4 != 0
            || arg5 != 1
            || arg6 != 0
            || arg7 != 0
            || RawRmPacket::validate_request(packet, self.gpu_handle).is_err()
        {
            return -1;
        }
        let func = self.func;
        let ptr = packet.as_mut_ptr();
        guard_ffi_call(-1, || {
            // SAFETY: `func` is a validated PE32+ x64 `.pdata` entry inside the process-pinned
            // `nvapi64_impl.dll` module, and `packet` is a validated `RAW_RM_PACKET_SIZE` buffer.
            unsafe { func(api, ptr, bytes, arg4, arg5, arg6, arg7) }
        })
    }
}

fn loaded_nvapi_module_handle() -> Option<HMODULE> {
    let try_module = |name: &str| -> Option<HMODULE> {
        let wide = to_wide_null(name);
        // SAFETY: `wide` is NUL-terminated UTF-16; GetModuleHandleW inspects already-loaded modules.
        unsafe { GetModuleHandleW(PCWSTR(wide.as_ptr())) }
            .ok()
            .filter(|h| !h.is_invalid())
    };
    try_module("nvapi64_impl.dll").or_else(|| try_module("nvapi64.dll"))
}

fn resolve_loaded_nvapi_impl()
-> Result<(usize, Option<PcfEntryPoints>, Option<RawRmContract>), String> {
    let hmod = loaded_nvapi_module_handle().ok_or_else(|| {
        "Raw RM requires a loaded nvapi64_impl.dll or nvapi64.dll module.".to_string()
    })?;

    let mut path_buf = vec![0u16; 4096];
    // SAFETY: `hmod` is a valid loaded module handle and `path_buf` is uniquely owned writable storage.
    let len = unsafe { GetModuleFileNameW(Some(hmod), &mut path_buf) } as usize;
    if len == 0 || len >= path_buf.len() {
        return Err("Raw RM could not resolve the on-disk path for nvapi64_impl.dll.".to_string());
    }
    let path_str = String::from_utf16_lossy(&path_buf[..len]);
    let bytes =
        fs::read(&path_str).map_err(|e| format!("Failed to read loaded NVAPI image: {e}"))?;
    let pcf =
        resolve_pcf_entry_points(&bytes).map(|(gate_rva, acquire_rva, refs_rva)| PcfEntryPoints {
            gate_rva,
            acquire_rva,
            refs_rva,
        });
    let contract = RawRmAbi::qualify(&bytes).ok();
    Ok((hmod.0 as usize, pcf, contract))
}

fn ensure_d0_nvapi_impl_cached() -> Result<CachedNvapiImpl, String> {
    let qi_ptr = ensure_shared_nvapi_loaded()?;
    let mut cache = try_lock_unpoisoned(&NVAPI_PCF_CACHE)
        .ok_or_else(|| "GPU power operation already in flight.".to_string())?;
    let qi_addr = qi_ptr as usize;
    // SAFETY: `qi_ptr` was validated as the exported `nvapi_QueryInterface` symbol of the
    // process-pinned System32 `nvapi64.dll`.
    let qi: NvapiQueryInterfaceFn = unsafe { std::mem::transmute(qi_ptr) };

    if !cache.initialized {
        // SAFETY: Querying standard NVAPI init interface `0x0150E828`.
        let init_ptr = guard_ffi_call(std::ptr::null(), || unsafe { qi(NVAPI_ID_INITIALIZE) });
        if init_ptr.is_null() {
            return Err("NVAPI interface 0x0150E828 is unavailable.".to_string());
        }
        // SAFETY: `init_ptr` is the non-null NVAPI `NvAPI_Initialize` function pointer.
        let init_fn: NvapiInitFn = unsafe { std::mem::transmute(init_ptr) };
        let status = guard_ffi_call(-1, || {
            // SAFETY: Calling `NvAPI_Initialize()` once under `NVAPI_PCF_CACHE` while GPU is in D0.
            unsafe { init_fn() }
        });
        if status != 0 {
            return Err(format!("NVAPI initialization returned {status}."));
        }
        cache.initialized = true;
        cache.qi_addr = qi_addr;
    }

    let loaded_base = loaded_nvapi_module_handle().map(|h| h.0 as usize);
    if let Some(base) = loaded_base
        && let Some(existing) = cache.impl_meta
        && existing.impl_base == base
        && existing.qi_addr == qi_addr
    {
        return Ok(existing);
    }

    let (impl_base, pcf, contract) = resolve_loaded_nvapi_impl()?;
    if let Some(existing) = cache.impl_meta
        && existing.impl_base == impl_base
        && existing.qi_addr == qi_addr
    {
        return Ok(existing);
    }
    let meta = CachedNvapiImpl {
        qi_addr,
        impl_base,
        pcf,
        transport_rva: contract.map(|c| c.transport_rva),
    };
    cache.impl_meta = Some(meta);
    Ok(meta)
}

fn parse_pci_bdf_components(bdf: &str) -> Result<(u32, u32, u32, u32), String> {
    let invalid = || format!("Invalid PCI BDF '{bdf}' for Raw RM handle binding.");
    let mut parts = bdf.split(':');
    let domain_hex = parts.next().ok_or_else(invalid)?;
    let bus_hex = parts.next().ok_or_else(invalid)?;
    let dev_fn = parts.next().ok_or_else(invalid)?;
    if parts.next().is_some() {
        return Err(invalid());
    }
    let (dev_hex, fn_hex) = dev_fn.split_once('.').ok_or_else(invalid)?;
    let domain = u32::from_str_radix(domain_hex.trim(), 16).map_err(|_| invalid())?;
    let bus = u32::from_str_radix(bus_hex.trim(), 16).map_err(|_| invalid())?;
    let device = u32::from_str_radix(dev_hex.trim(), 16).map_err(|_| invalid())?;
    let function = u32::from_str_radix(fn_hex.trim(), 16).map_err(|_| invalid())?;
    if bus > 0xFF || device > 0x1F || function > 0x07 {
        return Err(invalid());
    }
    Ok((domain, bus, device, function))
}

fn bind_nvapi_gpu_handle_for_bdf(qi: NvapiQueryInterfaceFn, bdf: &str) -> Result<u32, String> {
    let (expected_domain, expected_bus, expected_device, expected_function) =
        parse_pci_bdf_components(bdf)?;

    // SAFETY: Querying standard NVAPI enumeration and bus-ID interfaces on pinned `nvapi64.dll`.
    let enum_ptr = guard_ffi_call(std::ptr::null(), || unsafe {
        qi(NVAPI_ID_ENUM_PHYSICAL_GPUS)
    });
    // SAFETY: Querying `NvAPI_GPU_GetBusId` on pinned `nvapi64.dll`.
    let bus_ptr = guard_ffi_call(std::ptr::null(), || unsafe { qi(NVAPI_ID_GPU_GET_BUS_ID) });
    if enum_ptr.is_null() {
        return Err("NVAPI interface 0xE5AC921F is unavailable.".to_string());
    }
    if bus_ptr.is_null() {
        return Err("NVAPI interface 0x1BE0B8E5 is unavailable.".to_string());
    }
    // SAFETY: Querying optional `NvAPI_GPU_GetBusSlotId` on pinned `nvapi64.dll`.
    let slot_ptr = guard_ffi_call(std::ptr::null(), || unsafe {
        qi(NVAPI_ID_GPU_GET_BUS_SLOT_ID)
    });

    // SAFETY: Non-null NVAPI function pointers matching NVIDIA C ABI.
    let enum_fn: NvapiEnumPhysicalGpusFn = unsafe { std::mem::transmute(enum_ptr) };
    // SAFETY: Non-null NVAPI function pointer matching NVIDIA C ABI.
    let bus_fn: NvapiGpuGetBusIdFn = unsafe { std::mem::transmute(bus_ptr) };
    let slot_fn: Option<NvapiGpuGetBusSlotIdFn> = if slot_ptr.is_null() {
        None
    } else {
        // SAFETY: Non-null NVAPI function pointer matching NVIDIA C ABI.
        Some(unsafe {
            std::mem::transmute::<*const std::ffi::c_void, unsafe extern "C" fn(usize, *mut u32) -> i32>(
                slot_ptr,
            )
        })
    };

    let mut handles = [0usize; 64];
    let mut count = 0u32;
    let rc = guard_ffi_call(-1, || {
        // SAFETY: `handles` has space for 64 physical GPU handles as required by NVAPI.
        unsafe { enum_fn(handles.as_mut_ptr(), &mut count) }
    });
    if rc != 0 {
        return Err(format!("NVAPI physical GPU enumeration returned {rc}."));
    }
    if count == 0 || count > 64 {
        return Err(format!(
            "Raw RM found no NVIDIA physical GPUs (count={count})."
        ));
    }

    let mut selected = 0usize;
    let mut matched = 0usize;
    for &candidate in &handles[..count as usize] {
        if candidate == 0 {
            continue;
        }
        let mut observed_bus = 0u32;
        let brc = guard_ffi_call(-1, || {
            // SAFETY: `candidate` was returned by `NvAPI_EnumPhysicalGPUs` above.
            unsafe { bus_fn(candidate, &mut observed_bus) }
        });
        if brc == 0 && observed_bus == expected_bus {
            // NVAPI's public bus/slot getters expose bus + device/slot (not PCI domain or function).
            // Require device/slot match whenever `NvAPI_GPU_GetBusSlotId` is exposed and succeeds.
            let slot_ok = match slot_fn {
                Some(get_slot) => {
                    let mut observed_slot = 0u32;
                    let src = guard_ffi_call(-1, || {
                        // SAFETY: `candidate` was returned by `NvAPI_EnumPhysicalGPUs` above.
                        unsafe { get_slot(candidate, &mut observed_slot) }
                    });
                    src != 0 || observed_slot == expected_device
                }
                None => true,
            };
            if slot_ok {
                selected = candidate;
                matched += 1;
            }
        }
    }
    if matched != 1 || selected == 0 {
        return Err(format!(
            "Raw RM could not uniquely bind PCI {expected_domain:04X}:{expected_bus:02X}:{expected_device:02X}.{expected_function:X} (matched {matched} of {count} handles)."
        ));
    }
    u32::try_from(selected)
        .ok()
        .filter(|&v| v > 0)
        .ok_or_else(|| "GPU handle cannot be represented by this RM envelope.".to_string())
}

fn ensure_pcf_gate_open(impl_base: usize, pcf: PcfEntryPoints) -> Result<(), i32> {
    let gate_ptr = (impl_base + pcf.gate_rva as usize) as *const c_void;
    let acq_ptr = (impl_base + pcf.acquire_rva as usize) as *const c_void;
    // SAFETY: `gate_rva` and `acquire_rva` were resolved from a unique PE32+ signature inside
    // the loaded `nvapi64_impl.dll` image.
    let gate: NvapiPcfGateFn = unsafe { std::mem::transmute(gate_ptr) };
    // SAFETY: Same validated `nvapi64_impl.dll` image entry point.
    let acquire: NvapiPcfAcquireFn = unsafe { std::mem::transmute(acq_ptr) };

    let is_open = guard_ffi_call(0, || {
        // SAFETY: Querying PCF reference gate state with selector 1.
        unsafe { gate(1) }
    });
    if is_open != 0 {
        return Ok(());
    }
    let rc = guard_ffi_call(-1, || {
        // SAFETY: Acquiring private PCF reference with selector 1.
        unsafe { acquire(1) }
    });
    let after = guard_ffi_call(0, || {
        // SAFETY: Re-checking PCF reference gate state after acquire.
        unsafe { gate(1) }
    });
    if rc == 0 && after != 0 {
        Ok(())
    } else {
        Err(rc)
    }
}

fn invoke_pcf_packet(func: NvapiPcfPacketFn, packet: &mut [u8]) -> i32 {
    debug_assert_eq!(packet.len(), V2_BYTES);
    let ptr = packet.as_mut_ptr();
    guard_ffi_call(-1, || {
        // SAFETY: `func` is a validated NVAPI PCF V2 GET/SET function pointer and `packet` is a
        // uniquely owned writable `V2_BYTES` (5696-byte) buffer.
        unsafe { func(ptr) }
    })
}

/// Production Windows NVML + NVAPI/NVPCF backend operations.
/// Zero-sized and strictly lazy: performs zero hardware or OS calls on construction.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32NvpcfSessionOps;

impl NvpcfSessionOps for Win32NvpcfSessionOps {
    fn is_elevated(&self) -> bool {
        is_current_process_elevated().unwrap_or(false)
    }

    fn query_nvml_adapter(
        &self,
        physical: &WindowsAdapterInfo,
        all_physical: &[AdapterIdentity],
    ) -> Result<NvmlAdapterSnapshot, String> {
        let lib = SafeLibrary::load_system32("nvml.dll", true)?;
        let load = |sym: &str| lib.get_proc_address(sym);
        let init_ptr = load("nvmlInit_v2").ok_or_else(|| "nvmlInit_v2 missing.".to_string())?;
        let shutdown_ptr =
            load("nvmlShutdown").ok_or_else(|| "nvmlShutdown missing.".to_string())?;

        // SAFETY: Validated System32 `nvml.dll` C exports.
        let fn_init: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(init_ptr) };
        // SAFETY: Validated System32 `nvml.dll` C export.
        let fn_shutdown: unsafe extern "C" fn() -> i32 =
            unsafe { std::mem::transmute(shutdown_ptr) };

        let rc = guard_ffi_call(-1, || {
            // SAFETY: Calling `nvmlInit_v2` only after passive D0 confirmation.
            unsafe { fn_init() }
        });
        if rc != NVML_SUCCESS {
            return Err(format!("nvmlInit_v2 returned {rc}."));
        }

        struct NvmlGuard(unsafe extern "C" fn() -> i32);
        impl Drop for NvmlGuard {
            fn drop(&mut self) {
                let f = self.0;
                let _ = guard_ffi_call(-1, || {
                    // SAFETY: Paired with successful `nvmlInit_v2` above so RTD3 sleep can re-engage.
                    unsafe { f() }
                });
            }
        }
        let _nvml_guard = NvmlGuard(fn_shutdown);

        let driver = if let Some(ptr) = load("nvmlSystemGetDriverVersion") {
            // SAFETY: Validated `nvmlSystemGetDriverVersion` export.
            let f: unsafe extern "C" fn(*mut u8, u32) -> i32 = unsafe { std::mem::transmute(ptr) };
            let mut buf = [0u8; 128];
            let grc = guard_ffi_call(-1, || {
                // SAFETY: Valid writable 128-byte ASCII output buffer.
                unsafe { f(buf.as_mut_ptr(), buf.len() as u32) }
            });
            if grc == NVML_SUCCESS {
                c_bytes_to_string(&buf)
            } else {
                "N/A".to_string()
            }
        } else {
            "N/A".to_string()
        };

        let handle_ptr = load("nvmlDeviceGetHandleByPciBusId_v2")
            .ok_or_else(|| "nvmlDeviceGetHandleByPciBusId_v2 missing.".to_string())?;
        let pci_ptr = load("nvmlDeviceGetPciInfo_v3")
            .ok_or_else(|| "nvmlDeviceGetPciInfo_v3 missing.".to_string())?;
        // SAFETY: Validated `nvmlDeviceGetHandleByPciBusId_v2` export.
        let fn_by_bdf: unsafe extern "C" fn(*const u8, *mut usize) -> i32 =
            unsafe { std::mem::transmute(handle_ptr) };
        // SAFETY: Validated `nvmlDeviceGetPciInfo_v3` export.
        let fn_pci: unsafe extern "C" fn(usize, *mut NvmlPciInfoRaw) -> i32 =
            unsafe { std::mem::transmute(pci_ptr) };

        let mut gpu = 0usize;
        let mut pci = NvmlPciInfoRaw::default();
        let mut bdf_c = physical.identity.bdf.as_bytes().to_vec();
        bdf_c.push(0);
        let linked = !physical.identity.bdf.is_empty()
            && guard_ffi_call(-1, || {
                // SAFETY: `bdf_c` is NUL-terminated ASCII and `gpu` is a writable out handle.
                unsafe { fn_by_bdf(bdf_c.as_ptr(), &mut gpu) }
            }) == NVML_SUCCESS
            && gpu != 0
            && guard_ffi_call(-1, || {
                // SAFETY: `gpu` is a live NVML device handle and `pci` matches `nvmlPciInfo_t`.
                unsafe { fn_pci(gpu, &mut pci) }
            }) == NVML_SUCCESS
            && IdentityBinding::normalize_bdf(&c_bytes_to_string(&pci.bus_id))
                == IdentityBinding::normalize_bdf(&physical.identity.bdf);

        if !linked {
            return Ok(NvmlAdapterSnapshot {
                physical: physical.identity.clone(),
                binding_readable: false,
                binding_reason: "NVIDIA device association unavailable.".to_string(),
                name: physical.name.clone(),
                driver,
                vbios: "N/A".to_string(),
                draw_watts: None,
                enforced_watts: None,
                default_watts: None,
                minimum_watts: None,
                maximum_watts: None,
                temperature: None,
                field_average_watts: None,
                field_average_status: None,
                field_instant_watts: None,
                field_min_watts: None,
                field_min_status: None,
                field_max_watts: None,
                field_max_status: None,
                field_default_watts: None,
                field_default_status: None,
                field_current_watts: None,
                field_current_status: None,
            });
        }

        let runtime_id = AdapterIdentity {
            instance_hash: String::new(),
            bdf: c_bytes_to_string(&pci.bus_id),
            device: format!("{:04X}", (pci.pci_device_id >> 16) & 0xFFFF),
            subsystem: Some(format!("{:08X}", pci.pci_sub_system_id)),
            uuid_hash: None,
            pnp_instance_id: None,
            driver_binding: None,
        };
        let binding = IdentityBinding::bind(&runtime_id, all_physical);

        let read_str = |sym: &str, fallback: &str| -> String {
            let Some(ptr) = load(sym) else {
                return fallback.to_string();
            };
            // SAFETY: Validated NVML string getter export `(device, buf, len) -> nvmlReturn_t`.
            let f: unsafe extern "C" fn(usize, *mut u8, u32) -> i32 =
                unsafe { std::mem::transmute(ptr) };
            let mut buf = [0u8; 128];
            let r = guard_ffi_call(-1, || {
                // SAFETY: `gpu` is live and `buf` is a writable 128-byte buffer.
                unsafe { f(gpu, buf.as_mut_ptr(), buf.len() as u32) }
            });
            if r == NVML_SUCCESS {
                let s = c_bytes_to_string(&buf);
                if !s.is_empty() {
                    return s;
                }
            }
            fallback.to_string()
        };

        let read_u32_scaled = |sym: &str, scale: f64| -> Option<f64> {
            let ptr = load(sym)?;
            // SAFETY: Validated NVML u32 getter export `(device, *mut u32) -> nvmlReturn_t`.
            let f: unsafe extern "C" fn(usize, *mut u32) -> i32 =
                unsafe { std::mem::transmute(ptr) };
            let mut val = 0u32;
            let r = guard_ffi_call(-1, || {
                // SAFETY: `gpu` is live and `val` is writable stack storage.
                unsafe { f(gpu, &mut val) }
            });
            (r == NVML_SUCCESS).then_some(val as f64 / scale)
        };

        let name = read_str("nvmlDeviceGetName", &physical.name);
        let vbios = read_str("nvmlDeviceGetVbiosVersion", "N/A");
        let draw_watts = read_u32_scaled("nvmlDeviceGetPowerUsage", 1000.0);
        let enforced_watts = read_u32_scaled("nvmlDeviceGetEnforcedPowerLimit", 1000.0);
        let default_watts = read_u32_scaled("nvmlDeviceGetPowerManagementDefaultLimit", 1000.0);

        let (minimum_watts, maximum_watts) =
            if let Some(ptr) = load("nvmlDeviceGetPowerManagementLimitConstraints") {
                // SAFETY: Validated NVML constraints getter `(device, *mut u32, *mut u32) -> i32`.
                let f: unsafe extern "C" fn(usize, *mut u32, *mut u32) -> i32 =
                    unsafe { std::mem::transmute(ptr) };
                let (mut min_mw, mut max_mw) = (0u32, 0u32);
                let r = guard_ffi_call(-1, || {
                    // SAFETY: `gpu` is live and `min_mw`/`max_mw` are writable out pointers.
                    unsafe { f(gpu, &mut min_mw, &mut max_mw) }
                });
                if r == NVML_SUCCESS && min_mw > 0 && max_mw >= min_mw {
                    (Some(min_mw as f64 / 1000.0), Some(max_mw as f64 / 1000.0))
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            };

        let temperature = if let Some(ptr) = load("nvmlDeviceGetTemperature") {
            // SAFETY: Validated `nvmlDeviceGetTemperature` export.
            let f: unsafe extern "C" fn(usize, i32, *mut u32) -> i32 =
                unsafe { std::mem::transmute(ptr) };
            let mut c = 0u32;
            let r = guard_ffi_call(-1, || {
                // SAFETY: `gpu` is live and `c` is writable stack storage.
                unsafe { f(gpu, NVML_TEMPERATURE_GPU, &mut c) }
            });
            (r == NVML_SUCCESS).then_some(c as f64)
        } else {
            None
        };

        let mut field_vals = [
            NVML_FI_DEV_POWER_AVERAGE,
            NVML_FI_DEV_POWER_INSTANT,
            NVML_FI_DEV_POWER_MIN_LIMIT,
            NVML_FI_DEV_POWER_MAX_LIMIT,
            NVML_FI_DEV_POWER_DEFAULT_LIMIT,
            NVML_FI_DEV_POWER_CURRENT_LIMIT,
        ]
        .map(|id| NvmlFieldValue {
            field_id: id,
            scope_id: 0,
            timestamp: 0,
            latency_usec: 0,
            value_type: 0,
            nvml_return: -1,
            value_raw: 0,
        });

        let fi_rc = if let Some(ptr) = load("nvmlDeviceGetFieldValues") {
            // SAFETY: Validated `nvmlDeviceGetFieldValues` export with exact 40-byte `NvmlFieldValue`.
            let f: unsafe extern "C" fn(usize, i32, *mut NvmlFieldValue) -> i32 =
                unsafe { std::mem::transmute(ptr) };
            guard_ffi_call(-1, || {
                // SAFETY: `gpu` is live and `field_vals` has exactly 6 contiguous entries.
                unsafe { f(gpu, field_vals.len() as i32, field_vals.as_mut_ptr()) }
            })
        } else {
            -1
        };

        let field_entry = |idx: usize| -> (Option<f64>, Option<i32>) {
            let status = if fi_rc != NVML_SUCCESS {
                fi_rc
            } else {
                field_vals[idx].nvml_return
            };
            let watts = if fi_rc == NVML_SUCCESS {
                field_vals[idx].milliwatts_to_watts()
            } else {
                None
            };
            (watts, Some(status))
        };

        let (field_average_watts, field_average_status) = field_entry(0);
        let (field_instant_watts, _) = field_entry(1);
        let (field_min_watts, field_min_status) = field_entry(2);
        let (field_max_watts, field_max_status) = field_entry(3);
        let (field_default_watts, field_default_status) = field_entry(4);
        let (field_current_watts, field_current_status) = field_entry(5);

        Ok(NvmlAdapterSnapshot {
            physical: binding
                .physical
                .unwrap_or_else(|| physical.identity.clone()),
            binding_readable: binding.readable,
            binding_reason: binding.reason,
            name,
            driver,
            vbios,
            draw_watts,
            enforced_watts,
            default_watts,
            minimum_watts,
            maximum_watts,
            temperature,
            field_average_watts,
            field_average_status,
            field_instant_watts,
            field_min_watts,
            field_min_status,
            field_max_watts,
            field_max_status,
            field_default_watts,
            field_default_status,
            field_current_watts,
            field_current_status,
        })
    }

    fn probe_pcf_and_rm(
        &self,
        bdf: &str,
        _driver_binding: &str,
    ) -> Result<PcfSessionProbe, String> {
        let meta = ensure_d0_nvapi_impl_cached()?;
        // SAFETY: `meta.qi_addr` is the process-pinned `nvapi_QueryInterface` pointer.
        let qi: NvapiQueryInterfaceFn =
            unsafe { std::mem::transmute(meta.qi_addr as *const c_void) };
        let gpu_handle = bind_nvapi_gpu_handle_for_bdf(qi, bdf)?;

        let set_ptr = guard_ffi_call(std::ptr::null(), || {
            // SAFETY: Querying PCF V2 SET interface `0xB78734AB`.
            unsafe { qi(NVAPI_ID_PCF_V2_SET) }
        });
        let has_pcf_set_interface = meta.pcf.is_some() && !set_ptr.is_null();

        let pcf = match meta.pcf {
            None => PcfTelemetryReadout {
                available: false,
                details: "PCF entry points could not be resolved in nvapi64_impl.dll.".to_string(),
                ..Default::default()
            },
            Some(entry) => {
                let get_ptr = guard_ffi_call(std::ptr::null(), || {
                    // SAFETY: Querying PCF V2 GET interface `0x93456591`.
                    unsafe { qi(NVAPI_ID_PCF_V2_GET) }
                });
                if get_ptr.is_null() {
                    PcfTelemetryReadout {
                        available: false,
                        details: "PCF V2 GET (0x93456591) is unavailable.".to_string(),
                        ..Default::default()
                    }
                } else if let Err(rc) = ensure_pcf_gate_open(meta.impl_base, entry) {
                    PcfTelemetryReadout {
                        available: false,
                        details: format!("Private PCF GET initialization failed (rc={rc})."),
                        initialization_status: Some(rc),
                        ..Default::default()
                    }
                } else {
                    // SAFETY: Non-null PCF V2 GET function pointer matching NVIDIA ABI.
                    let get_fn: NvapiPcfPacketFn = unsafe { std::mem::transmute(get_ptr) };

                    let read_sel = |sel: u8| -> (i32, Vec<u8>) {
                        let mut pkt = RuntimePcfPacket::build_v2_get_request(sel);
                        let rc = invoke_pcf_packet(get_fn, &mut pkt);
                        (rc, pkt)
                    };

                    let (rc0, b0) = read_sel(V2_BANK0_TYPE);
                    let sum0 = (rc0 == 0)
                        .then(|| RuntimePcfPacket::read_bank0_summary(&b0))
                        .flatten();

                    let (rc5, b5) = read_sel(V2_BANK5_TYPE);
                    let b5_ov = (rc5 == 0)
                        .then(|| RuntimePcfPacket::read_bank5_runtime_override_mw(&b5))
                        .flatten();

                    let (rc3, b3) = read_sel(V2_BANK3_TYPE);
                    let sum3 = (rc3 == 0)
                        .then(|| RuntimePcfPacket::read_bank3_summary(&b3))
                        .flatten();

                    let (rc6, b6) = read_sel(V2_BANK6_TYPE);
                    let b6_ov = (rc6 == 0)
                        .then(|| RuntimePcfPacket::read_bank6_runtime_override_mw(&b6))
                        .flatten();

                    let (rc7, b7) = read_sel(V2_BANK7_TYPE);
                    let b7_ov = (rc7 == 0)
                        .then(|| RuntimePcfPacket::read_bank7_runtime_override_mw(&b7))
                        .flatten();

                    let (rc8, b8) = read_sel(V2_UNOVERRIDDEN_BANK0_TYPE);
                    let unov0 = (rc8 == 0)
                        .then(|| RuntimePcfPacket::read_unoverridden_bank0_summary(&b8))
                        .flatten();

                    PcfTelemetryReadout {
                        available: sum0.is_some() || sum3.is_some() || b5_ov.is_some(),
                        bank0_status: Some(rc0),
                        bank5_status: Some(rc5),
                        bank3_status: Some(rc3),
                        bank0: sum0,
                        bank3: sum3,
                        bank5_override_mw: b5_ov,
                        details: format!(
                            "PCF V2 GET statuses: Bank0={rc0}, Bank5={rc5}, Bank3={rc3}, Bank6={rc6}, Bank7={rc7}, Unoverridden={rc8}."
                        ),
                        bank6_override_mw: b6_ov,
                        bank7_override_mw: b7_ov,
                        unoverridden_bank0: unov0,
                        initialization_status: None,
                    }
                }
            }
        };

        // Legacy Raw RM F7/F8/FE selectors are optional supplemental telemetry.
        let (mut raw_f7, mut raw_f8, mut raw_fe, mut rm_failure) = (None, None, None, None);
        if let Some(transport_rva) = meta.transport_rva {
            let fn_ptr = (meta.impl_base + transport_rva as usize) as *const c_void;
            // SAFETY: `transport_rva` was dynamically qualified as a unique x64 `.pdata` entry in
            // `nvapi64_impl.dll`.
            let transport_fn: RawRmTransportFn = unsafe { std::mem::transmute(fn_ptr) };
            let dispatcher = RawRmFnDispatcher {
                func: transport_fn,
                gpu_handle,
            };
            if let Ok(mut ch) = RawRmChannel::new(dispatcher, gpu_handle) {
                match ch.read(SELECTOR_F7) {
                    Ok(v) => raw_f7 = Some(v),
                    Err(e) => rm_failure = Some(e),
                }
                raw_f8 = ch.read(SELECTOR_F8).ok();
                raw_fe = ch.read(SELECTOR_FE).ok();
            }
        }

        Ok(PcfSessionProbe {
            pcf,
            has_pcf_set_interface,
            raw_f7,
            raw_f8,
            raw_fe,
            rm_failure,
        })
    }

    fn write_pcf_bank5(
        &self,
        bdf: &str,
        _driver_binding: &str,
        expected_mw: u32,
        target_mw: Option<u32>,
    ) -> Result<(), String> {
        execute_d0_pcf_bank5_write(bdf, expected_mw, target_mw)
    }

    fn set_pcf_bank5_sleep_safe(&self, target_mw: u32) -> Result<(), String> {
        execute_sleep_safe_pcf_bank5_write(Some(target_mw))
    }

    fn clear_pcf_bank5_sleep_safe(&self) -> Result<(), String> {
        execute_sleep_safe_pcf_bank5_write(None)
    }
}

fn execute_d0_pcf_bank5_write(
    bdf: &str,
    expected_mw: u32,
    target_mw: Option<u32>,
) -> Result<(), String> {
    let meta = ensure_d0_nvapi_impl_cached()?;
    // SAFETY: `meta.qi_addr` is the process-pinned `nvapi_QueryInterface` pointer.
    let qi: NvapiQueryInterfaceFn = unsafe { std::mem::transmute(meta.qi_addr as *const c_void) };
    let _gpu_handle = bind_nvapi_gpu_handle_for_bdf(qi, bdf)?;
    let entry = meta
        .pcf
        .ok_or_else(|| "PCF entry points could not be resolved in nvapi64_impl.dll.".to_string())?;
    let current_base = loaded_nvapi_module_handle().map(|h| h.0 as usize);
    if current_base != Some(meta.impl_base) {
        return Err(
            "Loaded NVAPI module base changed since D0 qualification; refusing sleep-safe PCF write."
                .to_string(),
        );
    }

    // SAFETY: Querying PCF V2 GET and SET interfaces on pinned `nvapi64.dll`.
    let get_ptr = guard_ffi_call(std::ptr::null(), || unsafe { qi(NVAPI_ID_PCF_V2_GET) });
    // SAFETY: Querying PCF V2 SET interface on pinned `nvapi64.dll`.
    let set_ptr = guard_ffi_call(std::ptr::null(), || unsafe { qi(NVAPI_ID_PCF_V2_SET) });
    if get_ptr.is_null() || set_ptr.is_null() {
        return Err("PCF GET or SET NVAPI interface is unavailable.".to_string());
    }
    // SAFETY: Non-null PCF V2 GET/SET function pointers.
    let get_fn: NvapiPcfPacketFn = unsafe { std::mem::transmute(get_ptr) };
    // SAFETY: Non-null PCF V2 SET function pointer.
    let set_fn: NvapiPcfPacketFn = unsafe { std::mem::transmute(set_ptr) };

    ensure_pcf_gate_open(meta.impl_base, entry)
        .map_err(|rc| format!("Private PCF initialization returned {rc}."))?;

    let mut b5_before = RuntimePcfPacket::build_v2_get_request(V2_BANK5_TYPE);
    let rc_before = invoke_pcf_packet(get_fn, &mut b5_before);
    if rc_before != 0 {
        return Err(format!(
            "Baseline PCF Bank 5 GET failed: status={rc_before}."
        ));
    }

    let mut request = match target_mw {
        Some(mw) => {
            RuntimePcfPacket::prepare_bank5_runtime_override(&b5_before, mw, Some(expected_mw))?
        }
        None => RuntimePcfPacket::prepare_bank5_runtime_clear(&b5_before, Some(expected_mw))?,
    };
    let set_status = invoke_pcf_packet(set_fn, &mut request);
    if set_status != 0 {
        return Err(format!("PCF V2 SET returned status {set_status}."));
    }

    let mut b5_after = RuntimePcfPacket::build_v2_get_request(V2_BANK5_TYPE);
    let rc_after = invoke_pcf_packet(get_fn, &mut b5_after);
    if rc_after != 0 {
        return Err(format!(
            "Post-SET PCF Bank 5 GET failed: status={rc_after}."
        ));
    }

    let expected_after = target_mw.unwrap_or(0);
    RuntimePcfPacket::verify_bank5_mutation(&b5_before, &b5_after, expected_after)
}

fn execute_sleep_safe_pcf_bank5_write(target_mw: Option<u32>) -> Result<(), String> {
    // Strictly reuse prior D0-qualified NVAPI/PCF metadata: never load DLLs, initialize NVAPI,
    // enumerate GPUs, call NVML, or invoke PCF GET while in D3.
    let meta = {
        let cache = try_lock_unpoisoned(&NVAPI_PCF_CACHE)
            .ok_or_else(|| "GPU power operation already in flight.".to_string())?;
        if !cache.initialized {
            return Err(
                "Sleep-safe PCF write requires prior D0 session qualification.".to_string(),
            );
        }
        cache.impl_meta.ok_or_else(|| {
            "Sleep-safe PCF write requires prior D0 session qualification.".to_string()
        })?
    };
    let entry = meta
        .pcf
        .ok_or_else(|| "PCF entry points could not be resolved in nvapi64_impl.dll.".to_string())?;
    let current_base = loaded_nvapi_module_handle().map(|h| h.0 as usize);
    if current_base != Some(meta.impl_base) {
        return Err(
            "Loaded NVAPI module base changed since D0 qualification; refusing sleep-safe PCF write."
                .to_string(),
        );
    }
    // SAFETY: `meta.qi_addr` was validated and pinned during prior D0 qualification.
    let qi: NvapiQueryInterfaceFn = unsafe { std::mem::transmute(meta.qi_addr as *const c_void) };
    // SAFETY: Querying PCF V2 SET interface `0xB78734AB` without touching GPU registers.
    let set_ptr = guard_ffi_call(std::ptr::null(), || unsafe { qi(NVAPI_ID_PCF_V2_SET) });
    if set_ptr.is_null() {
        return Err("PCF SET NVAPI interface is unavailable.".to_string());
    }
    // SAFETY: Non-null PCF V2 SET function pointer.
    let set_fn: NvapiPcfPacketFn = unsafe { std::mem::transmute(set_ptr) };

    ensure_pcf_gate_open(meta.impl_base, entry)
        .map_err(|rc| format!("Private PCF initialization returned {rc}."))?;

    let mut request = match target_mw {
        Some(mw) => RuntimePcfPacket::prepare_sleep_safe_bank5_runtime_override(mw)?,
        None => RuntimePcfPacket::prepare_sleep_safe_bank5_runtime_clear(),
    };
    let set_status = invoke_pcf_packet(set_fn, &mut request);
    if set_status != 0 {
        return Err(format!(
            "Sleep-safe PCF V2 SET returned status {set_status}."
        ));
    }
    Ok(())
}

/// Strictly lazy production [`RuntimeTransport`] bridging `preysense-gpu::nvpcf` to Windows
/// passive SetupAPI power gating, NVML range/binding checks, and NVAPI PCF V2 Bank 5.
///
/// Passive `CM_POWER_DATA` D0 gating is checked before every NVML/NVAPI/PCF call and is never
/// bypassed.
pub struct WindowsNvpcfRuntimeTransport {
    power_gate: Arc<PowerGate<SharedPowerStateProvider>>,
    ops: Arc<dyn NvpcfSessionOps>,
    authorized_experiment: bool,
    allow_wake: bool,
}

impl fmt::Debug for WindowsNvpcfRuntimeTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowsNvpcfRuntimeTransport")
            .field("authorized_experiment", &self.authorized_experiment)
            .field("allow_wake", &self.allow_wake)
            .field("ops", &self.ops)
            .finish_non_exhaustive()
    }
}

impl WindowsNvpcfRuntimeTransport {
    /// Creates a strictly lazy production transport (zero OS/GPU calls on construction).
    pub fn production(
        power_gate: Arc<PowerGate<SharedPowerStateProvider>>,
        authorized_experiment: bool,
        allow_wake: bool,
    ) -> Self {
        Self::with_ops(
            power_gate,
            Arc::new(Win32NvpcfSessionOps),
            authorized_experiment,
            allow_wake,
        )
    }

    /// Creates a transport with injected low-level [`NvpcfSessionOps`] for deterministic tests.
    pub fn with_ops(
        power_gate: Arc<PowerGate<SharedPowerStateProvider>>,
        ops: Arc<dyn NvpcfSessionOps>,
        authorized_experiment: bool,
        allow_wake: bool,
    ) -> Self {
        Self {
            power_gate,
            ops,
            authorized_experiment,
            allow_wake,
        }
    }

    fn read_single_gpu(&self, identity: Option<&str>) -> Result<NvmlAdapterSnapshot, String> {
        self.read_single_gpu_with_wake(identity, self.allow_wake)
    }

    fn read_single_gpu_with_wake(
        &self,
        identity: Option<&str>,
        allow_wake: bool,
    ) -> Result<NvmlAdapterSnapshot, String> {
        let physical = self.power_gate.provider().read_windows_nvidia_adapters()?;
        if physical.is_empty() {
            return Err("Windows reported no NVIDIA adapters.".to_string());
        }
        let all_ids: Vec<AdapterIdentity> = physical.iter().map(|a| a.identity.clone()).collect();
        let mut rows = Vec::with_capacity(physical.len());
        for adapter in &physical {
            // Passive CM_POWER_DATA gate MUST pass unless caller authorized a one-time wake!
            if !can_query_adapter(adapter.power_state, allow_wake) {
                rows.push(NvmlAdapterSnapshot {
                    physical: adapter.identity.clone(),
                    binding_readable: false,
                    binding_reason:
                        "GPU is asleep or Windows power state is unavailable; sensor queries skipped."
                            .to_string(),
                    name: adapter.name.clone(),
                    driver: "N/A".to_string(),
                    vbios: "N/A".to_string(),
                    draw_watts: None,
                    enforced_watts: None,
                    default_watts: None,
                    minimum_watts: None,
                    maximum_watts: None,
                    temperature: None,
                    field_average_watts: None,
                    field_average_status: None,
                    field_instant_watts: None,
                    field_min_watts: None,
                    field_min_status: None,
                    field_max_watts: None,
                    field_max_status: None,
                    field_default_watts: None,
                    field_default_status: None,
                    field_current_watts: None,
                    field_current_status: None,
                });
                continue;
            }
            rows.push(self.ops.query_nvml_adapter(adapter, &all_ids)?);
        }

        let mut matches = rows.iter().enumerate().filter(|(_, r)| {
            r.binding_readable && identity.is_none_or(|wanted| r.physical.instance_hash == wanted)
        });
        let first = matches.next().map(|(index, _)| index);
        let count = usize::from(first.is_some()) + matches.count();
        if let Some(index) = first
            && count == 1
        {
            return Ok(rows.swap_remove(index));
        }
        Err(describe_binding_failure(&rows, count, identity.is_some()))
    }

    fn execute_sleep_safe(
        &self,
        context: &SleepSafePcfContext,
        target_mw: Option<u32>,
    ) -> SleepSafeWriteResult {
        let is_clear = target_mw.is_none();
        if !self.authorized_experiment {
            return SleepSafeWriteResult {
                state: RuntimeState::RejectedNoMutation,
                details: "Live PCF Runtime write has not been authorized.".to_string(),
                requested_mw: target_mw,
                applied_in_d3: false,
                adapter_awake: false,
            };
        }
        if !self.ops.is_elevated() {
            return SleepSafeWriteResult {
                state: RuntimeState::RejectedNoMutation,
                details: "Administrator elevation is required to apply or clear.".to_string(),
                requested_mw: target_mw,
                applied_in_d3: false,
                adapter_awake: false,
            };
        }
        if let Some(mw) = target_mw {
            let watts = mw as f64 / 1000.0;
            if watts < context.minimum_watts || watts > context.maximum_watts {
                return SleepSafeWriteResult {
                    state: RuntimeState::ExternalConstraint,
                    details: "Runtime target exceeds the qualified GPU limits.".to_string(),
                    requested_mw: target_mw,
                    applied_in_d3: false,
                    adapter_awake: false,
                };
            }
        }

        // Passive Windows SetupAPI check ONLY (zero NVML, zero PCF GET, zero wake).
        let adapters = match self.power_gate.provider().read_windows_nvidia_adapters() {
            Ok(a) => a,
            Err(e) => {
                return SleepSafeWriteResult {
                    state: RuntimeState::TransportUnavailable,
                    details: e,
                    requested_mw: target_mw,
                    applied_in_d3: false,
                    adapter_awake: false,
                };
            }
        };
        let matches: Vec<&WindowsAdapterInfo> = adapters
            .iter()
            .filter(|a| a.identity.instance_hash == context.identity)
            .collect();
        if matches.len() != 1 {
            return SleepSafeWriteResult {
                state: RuntimeState::ExternalStateChanged,
                details: "Bound NVIDIA adapter is no longer uniquely present.".to_string(),
                requested_mw: target_mw,
                applied_in_d3: false,
                adapter_awake: false,
            };
        }
        let matched = matches[0];
        let matched_binding = matched.identity.driver_binding.as_deref().unwrap_or("");
        if !matched.identity.bdf.eq_ignore_ascii_case(&context.bdf)
            || !matched_binding.eq_ignore_ascii_case(&context.driver_binding)
        {
            return SleepSafeWriteResult {
                state: RuntimeState::ExternalStateChanged,
                details: "Adapter PCI location or driver binding changed since qualification."
                    .to_string(),
                requested_mw: target_mw,
                applied_in_d3: false,
                adapter_awake: false,
            };
        }
        if matched.power_state == Some(POWER_DEVICE_D0) {
            return SleepSafeWriteResult {
                state: RuntimeState::RejectedNoMutation,
                details: "NVIDIA adapter is awake in D0; use verified D0 transaction.".to_string(),
                requested_mw: target_mw,
                applied_in_d3: false,
                adapter_awake: true,
            };
        }
        if !matches!(matched.power_state, Some(POWER_DEVICE_D1..=POWER_DEVICE_D3)) {
            return SleepSafeWriteResult {
                state: RuntimeState::RejectedNoMutation,
                details: format!(
                    "NVIDIA adapter power state ({:?}) is not a sleeping D-state.",
                    matched.power_state
                ),
                requested_mw: target_mw,
                applied_in_d3: false,
                adapter_awake: false,
            };
        }

        let res = match target_mw {
            Some(mw) => self.ops.set_pcf_bank5_sleep_safe(mw),
            None => self.ops.clear_pcf_bank5_sleep_safe(),
        };
        match res {
            Ok(()) => SleepSafeWriteResult {
                state: RuntimeState::Verified,
                details: if is_clear {
                    "Sleep-safe PCF Bank 5 CLEAR dispatched in D3 (D0 verification pending)."
                        .to_string()
                } else {
                    format!(
                        "Sleep-safe PCF Bank 5 SET ({} mW) dispatched in D3 (D0 verification pending).",
                        target_mw.unwrap_or_default()
                    )
                },
                requested_mw: target_mw,
                applied_in_d3: true,
                adapter_awake: false,
            },
            Err(e) => SleepSafeWriteResult {
                state: RuntimeState::TransportUnavailable,
                details: e,
                requested_mw: target_mw,
                applied_in_d3: false,
                adapter_awake: false,
            },
        }
    }
}

fn describe_binding_failure(
    rows: &[NvmlAdapterSnapshot],
    matches: usize,
    requested_identity: bool,
) -> String {
    if rows.is_empty() {
        return "Windows reported no NVIDIA adapters.".to_string();
    }
    if matches > 1 {
        return "Multiple awake NVIDIA adapters matched; a unique GPU is required.".to_string();
    }
    if requested_identity && rows.iter().any(|r| r.binding_readable) {
        return "The requested NVIDIA adapter is no longer bound.".to_string();
    }
    let mut reasons = Vec::new();
    for row in rows {
        if !reasons.iter().any(|r| r == &row.binding_reason) {
            reasons.push(row.binding_reason.clone());
        }
    }
    reasons.join(" ")
}

fn reconcile_nvml_watts(
    direct: Option<f64>,
    direct_name: &str,
    fi_value: Option<f64>,
    fi_status: Option<i32>,
    fi_id: u32,
    extra: &str,
) -> PowerLimitField<f64> {
    let source = format!("{direct_name} + NVML_FI_DEV_POWER_* ({fi_id})");
    if let (Some(d), Some(f)) = (direct, fi_value) {
        let matched = (d - f).abs() <= 0.001;
        let base = if matched {
            "Direct NVML and FieldId readback agree.".to_string()
        } else {
            format!("Direct={d} W, FieldId={f} W.")
        };
        let details = if extra.is_empty() {
            base
        } else {
            format!("{base} {extra}")
        };
        return PowerLimitField {
            value: Some(d),
            source,
            confidence: if matched {
                TelemetryConfidence::Verified
            } else {
                TelemetryConfidence::Observed
            },
            details,
        };
    }
    if direct.is_some() || fi_value.is_some() {
        let active_source = if direct.is_some() {
            direct_name.to_string()
        } else {
            format!("NVML FieldId {fi_id}")
        };
        return PowerLimitField {
            value: direct.or(fi_value),
            source: active_source,
            confidence: TelemetryConfidence::Observed,
            details: extra.to_string(),
        };
    }
    let details = match fi_status {
        Some(rc) => format!("Direct query and FieldId {fi_id} unavailable (nvmlReturn={rc})."),
        None => format!("Direct query and FieldId {fi_id} unavailable."),
    };
    PowerLimitField::unavailable(source, details)
}

impl RuntimeTransport for WindowsNvpcfRuntimeTransport {
    fn read(&self, identity: Option<&str>) -> Result<RuntimeObservation, String> {
        self.read_with_wake(identity, self.allow_wake)
    }

    fn read_with_wake(
        &self,
        identity: Option<&str>,
        allow_wake: bool,
    ) -> Result<RuntimeObservation, String> {
        let gpu = self.read_single_gpu_with_wake(identity, allow_wake)?;
        if allow_wake {
            // Refresh cached power state so NVAPI/PCF sees the freshly woken D0 state.
            self.power_gate.invalidate_cache();
            preysense_gpu::power_gate::invalidate_native_nvidia_power_cache();
        }
        let driver_binding = gpu.physical.driver_binding.as_deref().unwrap_or("");
        let (
            mut raw_f7,
            mut raw_f8,
            mut raw_fe,
            mut pcf_runtime_mw,
            mut unoverridden_baseline_mw,
            mut bank6_override_mw,
            mut bank7_override_mw,
        ) = (None, None, None, None, None, None, None);

        let qualification = match self.ops.probe_pcf_and_rm(&gpu.physical.bdf, driver_binding) {
            Ok(probe) => {
                raw_f7 = probe.raw_f7;
                raw_f8 = probe.raw_f8;
                raw_fe = probe.raw_fe;
                pcf_runtime_mw = probe.pcf.bank5_override_mw;
                unoverridden_baseline_mw = probe.pcf.unoverridden_bank0.and_then(|u| {
                    if u.target_mw > 0 {
                        Some(u.target_mw)
                    } else if u.total_mw > 0 {
                        Some(u.total_mw)
                    } else {
                        None
                    }
                });
                bank6_override_mw = probe
                    .pcf
                    .bank6_override_mw
                    .filter(|&v| v > 0 && v < CLEAR_OVERRIDE_SENTINEL);
                bank7_override_mw = probe
                    .pcf
                    .bank7_override_mw
                    .filter(|&v| v > 0 && v < CLEAR_OVERRIDE_SENTINEL);
                let elevated = self.ops.is_elevated();
                let can_write = pcf_runtime_mw.is_some()
                    && probe.has_pcf_set_interface
                    && self.authorized_experiment
                    && elevated;
                let details = if pcf_runtime_mw.is_none() {
                    format!(
                        "PCF V2 Bank 5 Runtime readback unavailable: {}",
                        probe.pcf.details
                    )
                } else if !probe.has_pcf_set_interface {
                    "PCF V2 Runtime SET interface is unavailable.".to_string()
                } else if !elevated {
                    "Administrator elevation is required to apply or clear.".to_string()
                } else if !self.authorized_experiment {
                    "Write access is disabled on this read-only session.".to_string()
                } else {
                    "PCF V2 Type 4 Bank 5 Runtime control ready.".to_string()
                };
                RuntimeQualification {
                    can_write,
                    details,
                    wire_contract_known: true,
                    pcf_initialization_status: probe.pcf.initialization_status,
                }
            }
            Err(e) => RuntimeQualification {
                can_write: false,
                details: format!("Raw Runtime transport unavailable: {e}"),
                wire_contract_known: false,
                pcf_initialization_status: None,
            },
        };

        Ok(RuntimeObservation {
            identity: gpu.physical.instance_hash,
            gpu_name: gpu.name,
            driver: gpu.driver,
            vbios: gpu.vbios,
            maximum_watts: gpu.maximum_watts,
            raw_f7,
            f8: raw_f8,
            fe: raw_fe,
            enforced_watts: gpu.enforced_watts,
            draw_watts: gpu.draw_watts,
            temperature: gpu.temperature,
            qualification,
            details: "PCF V2 Type 4 Bank 5 PCF Runtime path.".to_string(),
            pcf_runtime_mw,
            minimum_watts: gpu.minimum_watts,
            unoverridden_baseline_mw,
            bank6_override_mw,
            bank7_override_mw,
            bdf: Some(gpu.physical.bdf),
            driver_binding: gpu.physical.driver_binding,
        })
    }

    fn get_native_gpu_power_limits(
        &self,
        identity: Option<&str>,
    ) -> Result<preysense_gpu::raw_rm::NativeGpuPowerLimits, String> {
        let gpu = self.read_single_gpu(identity)?;
        let driver_binding = gpu.physical.driver_binding.as_deref().unwrap_or("");
        let (probe, rm_failure) = match self.ops.probe_pcf_and_rm(&gpu.physical.bdf, driver_binding)
        {
            Ok(p) => {
                let err = p.rm_failure.clone().unwrap_or_default();
                (Some(p), err)
            }
            Err(e) => (None, e),
        };

        let enforced_field = reconcile_nvml_watts(
            gpu.enforced_watts,
            "nvmlDeviceGetEnforcedPowerLimit",
            gpu.field_current_watts,
            gpu.field_current_status,
            NVML_FI_DEV_POWER_CURRENT_LIMIT,
            "",
        );
        let default_field = reconcile_nvml_watts(
            gpu.default_watts,
            "nvmlDeviceGetPowerManagementDefaultLimit",
            gpu.field_default_watts,
            gpu.field_default_status,
            NVML_FI_DEV_POWER_DEFAULT_LIMIT,
            "",
        );
        let max_field = reconcile_nvml_watts(
            gpu.maximum_watts,
            "nvmlDeviceGetPowerManagementLimitConstraints(max)",
            gpu.field_max_watts,
            gpu.field_max_status,
            NVML_FI_DEV_POWER_MAX_LIMIT,
            "",
        );
        let min_field = reconcile_nvml_watts(
            gpu.minimum_watts,
            "nvmlDeviceGetPowerManagementLimitConstraints(min)",
            gpu.field_min_watts,
            gpu.field_min_status,
            NVML_FI_DEV_POWER_MIN_LIMIT,
            "",
        );
        let instant_note = gpu
            .field_instant_watts
            .map(|w| format!("Instantaneous draw (FieldId 186): {w:.3} W."))
            .unwrap_or_default();
        let draw_field = reconcile_nvml_watts(
            gpu.draw_watts,
            "nvmlDeviceGetPowerUsage",
            gpu.field_average_watts,
            gpu.field_average_status,
            NVML_FI_DEV_POWER_AVERAGE,
            &instant_note,
        );

        let f7 = probe.as_ref().and_then(|p| p.raw_f7);
        let f8 = probe.as_ref().and_then(|p| p.raw_f8);
        let fe = probe.as_ref().and_then(|p| p.raw_fe);
        let pcf = probe.as_ref().map(|p| &p.pcf);

        let raw_f7_field = match f7.filter(|&v| v > 0 && v < u32::MAX) {
            Some(v) => PowerLimitField {
                value: Some(v),
                source: "Raw RM 0x2080A632 (0xF7)".to_string(),
                confidence: if RuntimeSampling::enforced_matches(
                    enforced_field.value,
                    v as f64 / 1000.0,
                ) {
                    TelemetryConfidence::Verified
                } else {
                    TelemetryConfidence::Observed
                },
                details: enforced_field
                    .value
                    .map(|e| format!("NVML enforced = {e:.3} W."))
                    .unwrap_or_default(),
            },
            None => PowerLimitField::unavailable(
                "Raw RM 0x2080A632 (0xF7)",
                if rm_failure.is_empty() {
                    "Raw F7 query returned invalid or unavailable value."
                } else {
                    &rm_failure
                },
            ),
        };
        let fmt_cap = |val: Option<u32>, sel: &str| match val {
            Some(v) => PowerLimitField {
                value: Some(v),
                source: format!("Raw RM 0x2080A632 ({sel})"),
                confidence: TelemetryConfidence::Observed,
                details: if v == u32::MAX {
                    "Inactive sentinel (0xFFFFFFFF).".to_string()
                } else {
                    format!("Finite external cap {:.3} W.", v as f64 / 1000.0)
                },
            },
            None => PowerLimitField::unavailable(format!("Raw RM 0x2080A632 ({sel})"), &rm_failure),
        };
        let raw_f8_field = fmt_cap(f8, "0xF8");
        let raw_fe_field = fmt_cap(fe, "0xFE");

        let to_mw = |w: Option<f64>| w.map(|v| (v * 1000.0).round() as u32);
        let oem_ceiling_field = RuntimePcfPacket::infer_nominal_mode_ceiling(
            to_mw(default_field.value),
            to_mw(min_field.value),
            to_mw(max_field.value),
            pcf.and_then(|p| p.bank0),
            pcf.and_then(|p| p.bank3),
            pcf.and_then(|p| p.bank0_status).unwrap_or(-1),
            pcf.and_then(|p| p.bank3_status).unwrap_or(-1),
        );

        let pcf_detail = pcf
            .map(|p| p.details.as_str())
            .unwrap_or(rm_failure.as_str());
        let b0_total = pcf.and_then(|p| p.bank0.map(|b| b.total_mw));
        let pcf_total_field = PowerLimitField {
            value: b0_total,
            source: "PCF V2 GET Bank 0 Total (rec+0x08)".to_string(),
            confidence: if b0_total.is_some_and(|v| v > 0) {
                if oem_ceiling_field.confidence == TelemetryConfidence::Verified {
                    TelemetryConfidence::Verified
                } else {
                    TelemetryConfidence::Observed
                }
            } else {
                TelemetryConfidence::Unavailable
            },
            details: pcf_detail.to_string(),
        };
        let b0_target = pcf.and_then(|p| p.bank0.map(|b| b.target_mw));
        let pcf_target_field = PowerLimitField {
            value: b0_target,
            source: "PCF V2 GET Bank 0 Target (rec+0x14)".to_string(),
            confidence: if b0_target.is_some_and(|v| v > 0) {
                if oem_ceiling_field.confidence == TelemetryConfidence::Verified {
                    TelemetryConfidence::Verified
                } else {
                    TelemetryConfidence::Observed
                }
            } else {
                TelemetryConfidence::Unavailable
            },
            details: pcf_detail.to_string(),
        };

        let b5_val = pcf.and_then(|p| p.bank5_override_mw);
        let b5_conf = match b5_val {
            None => TelemetryConfidence::Unavailable,
            Some(v) if v == 0 || RuntimeSampling::matches(f7, v) => TelemetryConfidence::Verified,
            Some(_) => TelemetryConfidence::Observed,
        };
        let pcf_bank5_field = PowerLimitField {
            value: b5_val,
            source: "PCF V2 GET Bank 5 Runtime Override (rec+0x80)".to_string(),
            confidence: b5_conf,
            details: match b5_val {
                Some(0) => "Inactive (0 mW; dynamic Bank 4 controls F7).".to_string(),
                Some(ov) => format!("Active override {ov} mW."),
                None => pcf_detail.to_string(),
            },
        };

        Ok(preysense_gpu::raw_rm::NativeGpuPowerLimits {
            identity: gpu.physical.instance_hash,
            gpu_name: gpu.name,
            enforced_limit_watts: enforced_field,
            raw_f7_mw: raw_f7_field,
            default_limit_watts: default_field,
            maximum_limit_watts: max_field,
            minimum_limit_watts: min_field,
            pcf_composite_total_mw: pcf_total_field,
            pcf_composite_target_mw: pcf_target_field,
            pcf_bank5_override_mw: pcf_bank5_field,
            raw_f8_cap_mw: raw_f8_field,
            raw_fe_cap_mw: raw_fe_field,
            oem_mode_ceiling_watts: oem_ceiling_field,
            current_draw_watts: draw_field,
        })
    }

    fn write_pcf_runtime(
        &self,
        identity: &str,
        expected_mw: u32,
        target_mw: Option<u32>,
    ) -> Result<(), String> {
        if !self.authorized_experiment {
            return Err("Live PCF Runtime write has not been authorized.".to_string());
        }
        if !self.ops.is_elevated() {
            return Err("Administrator elevation is required to apply or clear.".to_string());
        }
        let bound = self.read_single_gpu(Some(identity))?;
        if let Some(mw) = target_mw {
            let target = f64::from(mw) / 1000.0;
            if !matches!((bound.minimum_watts, bound.maximum_watts),
                (Some(min), Some(max)) if min > 0.0 && max.is_finite() && min <= target && target <= max)
            {
                return Err(
                    "Runtime target exceeds the freshly read active GPU limits.".to_string()
                );
            }
        }
        let binding = bound.physical.driver_binding.as_deref().unwrap_or("");
        self.ops
            .write_pcf_bank5(&bound.physical.bdf, binding, expected_mw, target_mw)
    }

    fn set_raw_f7(&self, _identity: &str, _target_mw: u32) -> Result<(), String> {
        Err("Direct raw Runtime writes are unavailable.".to_string())
    }

    fn set_pcf_runtime_sleep_safe(
        &self,
        context: &SleepSafePcfContext,
        target_mw: u32,
    ) -> SleepSafeWriteResult {
        self.execute_sleep_safe(context, Some(target_mw))
    }

    fn clear_pcf_runtime_sleep_safe(&self, context: &SleepSafePcfContext) -> SleepSafeWriteResult {
        self.execute_sleep_safe(context, None)
    }
}

/// Builds a strictly lazy [`GpuPowerCapFactory`] wiring [`WindowsNvpcfRuntimeTransport`],
/// [`FileRuntimeRecovery`], and [`read_pcf_driver_status`] into [`GpuPowerCap::new`].
///
/// Neither building the factory nor invoking it performs any hardware, NVML, NVAPI,
/// SetupAPI, SCM, or filesystem I/O. Passive D0 gating (`allow_wake = false`) is never bypassed.
pub fn build_production_gpu_power_cap_factory(
    power_gate: Arc<PowerGate<SharedPowerStateProvider>>,
    clock: Arc<dyn Clock>,
) -> GpuPowerCapFactory {
    Box::new(move || {
        let transport = Arc::new(WindowsNvpcfRuntimeTransport::production(
            Arc::clone(&power_gate),
            true,
            false,
        ));
        let recovery = Arc::new(FileRuntimeRecovery::new());
        Ok(GpuPowerCap::new(
            transport,
            recovery,
            Arc::clone(&clock),
            Box::new(read_pcf_driver_status),
        ))
    })
}

// ---------------------------------------------------------------------------
// 3. Lazy WmiDirectEcBoostAdapter
// ---------------------------------------------------------------------------

/// Returns `true` strictly when `(profile, identity)` qualifies for Direct EC Boost handoff.
pub fn is_direct_ec_boost_qualified(
    profile: &FanHardwareProfile,
    identity: &FanReferenceIdentity,
) -> bool {
    if !profile.capabilities.direct_ec_boost_supported {
        return false;
    }
    match profile.profile_id {
        "Neo16S" => FanReferenceResolver::matches_phn16s71(Some(identity)),
        "Macan" => MacanFanReference::matches(Some(identity)),
        "Zpc" => ZpcFanReference::matches_cached_boost(identity),
        "Zpd" => ZpdFanReference::matches(Some(identity)),
        "Etron" => EtronFanReference::matches(Some(identity)),
        _ => false,
    }
}

/// Strictly lazy WMI handoff adapter implementing [`DirectEcBoostWmiAdapter`] (and therefore
/// [`SendDirectEcBoostWmiAdapter`]) for qualified direct-EC boost families.
///
/// Construction performs zero WMI or COM calls; WMI `SetGamingFanBehavior(0xC30009)` is invoked
/// only when `ensure_custom_fan_behavior()` transitions into Custom mode.
pub struct WmiDirectEcBoostAdapter {
    identity: FanReferenceIdentity,
    set_custom_fan_behavior: Box<dyn FnMut() -> bool + Send>,
    in_custom_mode: bool,
    last_speeds: Option<(u8, u8)>,
}

impl fmt::Debug for WmiDirectEcBoostAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WmiDirectEcBoostAdapter")
            .field("identity", &self.identity)
            .field("in_custom_mode", &self.in_custom_mode)
            .field("last_speeds", &self.last_speeds)
            .finish_non_exhaustive()
    }
}

impl WmiDirectEcBoostAdapter {
    /// Creates a lazy adapter backed by a custom WMI `SetGamingFanBehavior(Custom)` closure.
    pub fn new(
        identity: FanReferenceIdentity,
        set_custom_fan_behavior: impl FnMut() -> bool + Send + 'static,
    ) -> Self {
        Self {
            identity,
            set_custom_fan_behavior: Box::new(set_custom_fan_behavior),
            in_custom_mode: false,
            last_speeds: None,
        }
    }

    /// Creates a lazy adapter backed by a shared [`GamingWmiInvoker`].
    pub fn with_wmi_invoker(identity: FanReferenceIdentity, invoker: GamingWmiInvoker) -> Self {
        Self::new(identity, move || {
            invoker("SetGamingFanBehavior", WMI_FAN_BEHAVIOR_CUSTOM).is_some()
        })
    }
}

impl DirectEcBoostWmiAdapter for WmiDirectEcBoostAdapter {
    fn ensure_custom_fan_behavior(&mut self) -> bool {
        if self.in_custom_mode {
            return true;
        }
        if (self.set_custom_fan_behavior)() {
            self.in_custom_mode = true;
            self.last_speeds = None;
            true
        } else {
            false
        }
    }

    fn last_custom_speeds(&self) -> Option<(u8, u8)> {
        self.in_custom_mode.then_some(self.last_speeds).flatten()
    }

    fn note_direct_fan_speeds(&mut self, cpu: u8, gpu: u8) {
        self.in_custom_mode = true;
        self.last_speeds = Some((cpu.min(100), gpu.min(100)));
    }

    fn invalidate_fan_targets(&mut self) {
        self.in_custom_mode = false;
        self.last_speeds = None;
    }

    fn system_identity(&self) -> FanReferenceIdentity {
        self.identity.clone()
    }
}

/// Constructs a strictly lazy [`WmiDirectEcBoostAdapter`] when `(hw_profile, identity)`
/// qualifies for Direct EC Boost; returns `None` for unqualified families (e.g. `Compass`,
/// `Discovery`, non-Emira-1.53 `Zpc`, or unknown hardware).
pub fn build_production_direct_ec_wmi_adapter(
    hw_profile: &FanHardwareProfile,
    identity: FanReferenceIdentity,
    invoker: GamingWmiInvoker,
) -> Option<Box<dyn SendDirectEcBoostWmiAdapter>> {
    if !is_direct_ec_boost_qualified(hw_profile, &identity) {
        return None;
    }
    Some(Box::new(WmiDirectEcBoostAdapter::with_wmi_invoker(
        identity, invoker,
    )))
}

// ---------------------------------------------------------------------------
// 4. Lazy Live Native EC Fan Adapters + build_production_fan_adapter
// ---------------------------------------------------------------------------

/// Lazy dependencies injected into [`build_production_fan_adapter`].
/// None of these closures are called during adapter construction.
pub struct ProductionFanAdapterDeps {
    pub get_driver: DriverResolver,
    pub try_get_power_mode: PowerModeReader,
    pub read_both_fans_auto: BothFansAutoReader,
    pub power_source_reader: PowerSourceReader,
}

impl fmt::Debug for ProductionFanAdapterDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProductionFanAdapterDeps")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone)]
struct Neo16SOwnedSlotRecord {
    committed_bytes: Vec<u8>,
    pending_before_bytes: Option<Vec<u8>>,
    pending_states: Option<Vec<Vec<u8>>>,
}

/// Strictly lazy live [`FanHardwareAdapter`] for Neo16S (PHN16S-71 ZBJ-KQ EC 1.08) and
/// Macan (PHN16-73 Macan_ARX EC 1.08) 12x11 coupled native EC fan tables.
///
/// Ported from `Neo16SMacanFanAdapter` (`FanHardwareAdapters.cs`) and
/// `NativeEcFanTableController.cs`. Performs zero hardware I/O on construction.
pub struct LiveNeo16SMacanFanAdapter {
    family: FanFamilyId,
    identity: FanReferenceIdentity,
    get_driver: DriverResolver,
    try_get_power_mode: PowerModeReader,
    owned_slots: HashMap<(u8, i32), Neo16SOwnedSlotRecord>,
}

impl fmt::Debug for LiveNeo16SMacanFanAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveNeo16SMacanFanAdapter")
            .field("family", &self.family)
            .field("identity", &self.identity)
            .field("owned_slot_count", &self.owned_slots.len())
            .finish_non_exhaustive()
    }
}

impl LiveNeo16SMacanFanAdapter {
    pub fn new(
        family: FanFamilyId,
        identity: FanReferenceIdentity,
        get_driver: DriverResolver,
        try_get_power_mode: PowerModeReader,
    ) -> Result<Self, String> {
        if !matches!(family, FanFamilyId::Neo16S | FanFamilyId::Macan) {
            return Err("Expected Neo16S or Macan family.".to_string());
        }
        Ok(Self {
            family,
            identity,
            get_driver,
            try_get_power_mode,
            owned_slots: HashMap::new(),
        })
    }

    fn is_supported_hardware(&self) -> Result<Arc<DriverBackend>, String> {
        let id_ok = match self.family {
            FanFamilyId::Neo16S => FanReferenceResolver::matches_phn16s71(Some(&self.identity)),
            FanFamilyId::Macan => MacanFanReference::matches(Some(&self.identity)),
            _ => false,
        };
        if !id_ok {
            return Err(
                "Native EC fan table requires verified Predator PHN16S-71 or PHN16-73 (EC 1.08) firmware family."
                    .to_string(),
            );
        }
        let driver = (self.get_driver)()
            .filter(|d| d.is_initialized())
            .ok_or_else(|| "PreySenseDriver is not initialized.".to_string())?;
        let chip = driver.try_read_ite_ec_chip_id();
        match chip {
            Some(info) if info.chip_id == EXPECTED_ITE_CHIP_ID => Ok(driver),
            Some(info) => Err(format!(
                "Expected ITE IT5570 (0x{EXPECTED_ITE_CHIP_ID:04X}), found 0x{:04X}.",
                info.chip_id
            )),
            None => Err(format!(
                "Expected ITE IT5570 (0x{EXPECTED_ITE_CHIP_ID:04X}), no ITE chip detected."
            )),
        }
    }

    fn decode_cooling_group(&self, selector: u8) -> Result<i32, String> {
        match self.family {
            FanFamilyId::Macan => Ok(MacanFanReference::decode_cooling_group(selector)),
            FanFamilyId::Neo16S => Ok(i32::from(selector & 1)),
            _ => Err("Unrecognized native EC fan-table layout.".to_string()),
        }
    }

    fn resolve_factory_for_selection(
        &self,
        wmi_mode: u8,
        selector: u8,
    ) -> Result<(i32, FactoryFanTable), String> {
        let group = self.decode_cooling_group(selector)?;
        let factory = match self.family {
            FanFamilyId::Macan => MacanFanReference::get_factory_table(wmi_mode, group),
            _ => FactoryFanReference::get_table(wmi_mode, group),
        }
        .ok_or_else(|| {
            "Could not resolve factory reference table for active cooling group.".to_string()
        })?;
        Ok((group, factory))
    }

    fn expected_loaded_slot(group: i32, fanm: u8) -> u8 {
        (group as u8).wrapping_mul(5).wrapping_add(fanm)
    }

    fn read_and_verify_selection(
        &self,
        driver: &DriverBackend,
        expected_fanm: u8,
    ) -> Result<(u8, i32, u8, FactoryFanTable), String> {
        let wmi_mode = QuantaFanSlotMapping::standard()
            .wmi_mode_for_slot(expected_fanm)
            .ok_or_else(|| {
                format!("Unrecognized active EC fan-table mode 0x{expected_fanm:02X}.")
            })?;
        let fanm = read_it5570_xram_byte(driver, FANM_ADDR)?;
        if fanm != expected_fanm {
            return Err(format!(
                "FANM mismatch (expected 0x{expected_fanm:02X}, got 0x{fanm:02X})."
            ));
        }
        let selector = read_it5570_xram_byte(driver, VARIANT_SELECTOR_ADDR)?;
        let (group, factory) = self.resolve_factory_for_selection(wmi_mode, selector)?;
        let expected_slot = Self::expected_loaded_slot(group, expected_fanm);
        let loaded_slot = read_it5570_xram_byte(driver, LOADED_SLOT_ADDR)?;
        if loaded_slot != expected_slot {
            return Err(format!(
                "Loaded EC fan-table slot mismatch (expected {expected_slot} for FANM 0x{expected_fanm:02X} / group {group}, got {loaded_slot})."
            ));
        }
        Ok((wmi_mode, group, expected_slot, factory))
    }

    fn check_active_selection(
        &self,
        driver: &DriverBackend,
        expected_fanm: u8,
        expected_group: i32,
        expected_slot: u8,
    ) -> Result<(), String> {
        let fanm = read_it5570_xram_byte(driver, FANM_ADDR)?;
        if fanm != expected_fanm {
            return Err(format!(
                "FANM changed to 0x{fanm:02X}, expected 0x{expected_fanm:02X}."
            ));
        }
        let selector = read_it5570_xram_byte(driver, VARIANT_SELECTOR_ADDR)?;
        let live_group = self.decode_cooling_group(selector)?;
        if live_group != expected_group {
            return Err(format!(
                "Cooling group changed (expected {expected_group}, got {live_group} from 0x{selector:02X})."
            ));
        }
        let loaded_slot = read_it5570_xram_byte(driver, LOADED_SLOT_ADDR)?;
        if loaded_slot != expected_slot {
            return Err(format!(
                "Loaded slot changed (expected {expected_slot}, got {loaded_slot})."
            ));
        }
        Ok(())
    }

    fn record_write_pending(&mut self, key: (u8, i32), before: &[u8], target: &[u8]) {
        let existing = self.owned_slots.get(&key);
        let committed = existing
            .map(|r| r.committed_bytes.clone())
            .unwrap_or_else(|| before.to_vec());
        let mut states = existing
            .and_then(|r| r.pending_states.clone())
            .unwrap_or_default();
        if !states.iter().any(|s| s.as_slice() == before) {
            states.push(before.to_vec());
        }
        if !states.iter().any(|s| s.as_slice() == target) {
            states.push(target.to_vec());
        }
        let effective_before = existing
            .and_then(|r| r.pending_before_bytes.clone())
            .unwrap_or_else(|| before.to_vec());
        self.owned_slots.insert(
            key,
            Neo16SOwnedSlotRecord {
                committed_bytes: committed,
                pending_before_bytes: Some(effective_before),
                pending_states: Some(states),
            },
        );
    }

    fn record_write_committed(&mut self, key: (u8, i32), committed: &[u8]) {
        self.owned_slots.insert(
            key,
            Neo16SOwnedSlotRecord {
                committed_bytes: committed.to_vec(),
                pending_before_bytes: None,
                pending_states: None,
            },
        );
    }

    fn is_recoverable_partial_mutation(
        live132: &[u8],
        allowed_states: &[Vec<u8>],
        factory_bytes: &[u8],
        wmi_mode: u8,
        group: i32,
        factory: &FactoryFanTable,
    ) -> bool {
        if live132.len() != NativeEcFanTableController::TABLE_SIZE_BYTES
            || allowed_states.is_empty()
            || !NativeEcFanTableController::matches_terminal_structure(live132, factory_bytes)
        {
            return false;
        }
        let Ok(live_table) =
            FactoryFanReference::try_decode_live_xram_table(live132, wmi_mode, group, true)
        else {
            return false;
        };
        if live_table.max_cpu_rpm() > factory.max_cpu_rpm()
            || live_table.max_gpu_rpm() > factory.max_gpu_rpm()
        {
            return false;
        }
        for (i, &live_byte) in live132.iter().enumerate() {
            if !allowed_states.iter().any(|s| {
                s.len() == NativeEcFanTableController::TABLE_SIZE_BYTES && s[i] == live_byte
            }) {
                return false;
            }
        }
        true
    }

    fn classify_live_baseline(
        &self,
        live132: &[u8],
        factory: &FactoryFanTable,
        factory_bytes: &[u8],
        wmi_mode: u8,
        group: i32,
        expected_slot: u8,
    ) -> Result<Vec<u8>, String> {
        if live132 == factory_bytes {
            return Ok(factory_bytes.to_vec());
        }
        if !NativeEcFanTableController::matches_terminal_structure(live132, factory_bytes) {
            return Err(
                "Live EC fan table does not match the active cooling group's factory or PreySense-owned layout."
                    .to_string(),
            );
        }
        let live_table =
            FactoryFanReference::try_decode_live_xram_table(live132, wmi_mode, group, true)
                .map_err(|_| {
                    "Live EC fan table does not match the active cooling group's factory or PreySense-owned layout."
                        .to_string()
                })?;
        if live_table.max_cpu_rpm() > factory.max_cpu_rpm()
            || live_table.max_gpu_rpm() > factory.max_gpu_rpm()
        {
            return Err(
                "Live EC fan table does not match the active cooling group's factory or PreySense-owned layout."
                    .to_string(),
            );
        }

        if let Some(tracked) = self.owned_slots.get(&(expected_slot, group)) {
            if tracked.pending_states.is_none() && live132 == tracked.committed_bytes.as_slice() {
                return Ok(tracked.committed_bytes.clone());
            }
            if let (Some(pending_before), Some(states)) = (
                tracked.pending_before_bytes.as_ref(),
                tracked.pending_states.as_ref(),
            ) && Self::is_recoverable_partial_mutation(
                live132,
                states,
                factory_bytes,
                wmi_mode,
                group,
                factory,
            ) {
                return Ok(pending_before.clone());
            }
        }

        Err(
            "Live EC fan table is an unknown non-factory table not owned by PreySense; refusing to overwrite."
                .to_string(),
        )
    }

    fn write_ordered_table(
        &self,
        driver: &DriverBackend,
        before: &[u8],
        desired: &[u8],
        expected_fanm: u8,
        expected_group: i32,
        expected_slot: u8,
    ) -> Result<(), String> {
        let plan = NativeEcFanTableController::build_ordered_write_plan(before, desired)?;
        for (addr, byte) in plan {
            self.check_active_selection(driver, expected_fanm, expected_group, expected_slot)?;
            driver.try_write_ite_ec_xram_bytes(addr, &[byte], Some(EXPECTED_ITE_CHIP_ID))?;
        }
        Ok(())
    }

    fn verify_restored_bytes(
        &self,
        driver: &DriverBackend,
        expected: &[u8],
        expected_fanm: u8,
        expected_group: i32,
        expected_slot: u8,
    ) -> bool {
        let mut first = [0u8; SNAPSHOT_SIZE_BYTES];
        let mut second = [0u8; SNAPSHOT_SIZE_BYTES];
        read_it5570_xram_bytes(driver, QUANTA_TABLE_BASE, &mut first).is_ok()
            && first.as_slice() == expected
            && read_it5570_xram_bytes(driver, QUANTA_TABLE_BASE, &mut second).is_ok()
            && second.as_slice() == expected
            && self
                .check_active_selection(driver, expected_fanm, expected_group, expected_slot)
                .is_ok()
    }

    #[allow(clippy::too_many_arguments)]
    fn try_verified_rollback(
        &mut self,
        driver: &DriverBackend,
        before_bytes: &[u8],
        target_bytes: &[u8],
        expected_fanm: u8,
        expected_group: i32,
        expected_slot: u8,
        factory_bytes: &[u8],
    ) -> bool {
        let mut current = [0u8; SNAPSHOT_SIZE_BYTES];
        if self
            .check_active_selection(driver, expected_fanm, expected_group, expected_slot)
            .is_err()
            || read_it5570_xram_bytes(driver, QUANTA_TABLE_BASE, &mut current).is_err()
            || !NativeEcFanTableController::matches_terminal_structure(&current, before_bytes)
        {
            return false;
        }
        // Only roll back a recoverable partial mutation between before_bytes and target_bytes.
        for i in 0..SNAPSHOT_SIZE_BYTES {
            if current[i] != before_bytes[i] && current[i] != target_bytes[i] {
                return false;
            }
        }
        let restored = self
            .write_ordered_table(
                driver,
                &current,
                before_bytes,
                expected_fanm,
                expected_group,
                expected_slot,
            )
            .is_ok()
            && self.verify_restored_bytes(
                driver,
                before_bytes,
                expected_fanm,
                expected_group,
                expected_slot,
            );
        if restored {
            if before_bytes == factory_bytes {
                self.owned_slots.remove(&(expected_slot, expected_group));
            } else {
                self.record_write_committed((expected_slot, expected_group), before_bytes);
            }
        }
        restored
    }

    fn try_read_live_table(
        &self,
        wmi_mode: u8,
        variant_bit: i32,
        allow_custom_terminal_ceiling: bool,
    ) -> Result<FactoryFanTable, String> {
        let driver = self.is_supported_hardware()?;
        let expected_ec_mode = QuantaFanSlotMapping::standard()
            .slot_for_mode(wmi_mode)
            .ok_or_else(|| format!("Unsupported WMI mode 0x{wmi_mode:02X}."))?;

        for _attempt in 0..3 {
            let mut fatal_mismatch: Option<String> = None;
            let snap = QuantaEcSnapshotReader::try_read_coherent_snapshot(
                || {
                    let actual_mode = (self.try_get_power_mode)();
                    if actual_mode != Some(wmi_mode) {
                        let msg =
                            format!("WMI mode mismatch before read (requested=0x{wmi_mode:02X}).");
                        fatal_mismatch = Some(msg.clone());
                        return Err(msg);
                    }
                    let ec_mode = read_it5570_xram_byte(&driver, FANM_ADDR)?;
                    if ec_mode != expected_ec_mode {
                        let msg = format!(
                            "EC FANM mismatch before read (expected={expected_ec_mode}, actual={ec_mode})."
                        );
                        fatal_mismatch = Some(msg.clone());
                        return Err(msg);
                    }
                    let selector = read_it5570_xram_byte(&driver, VARIANT_SELECTOR_ADDR)?;
                    let live_group = self.decode_cooling_group(selector)?;
                    if live_group != variant_bit {
                        let msg = format!(
                            "EC cooling group mismatch before read (requested={variant_bit}, live=0x{selector:02X} decoded={live_group})."
                        );
                        fatal_mismatch = Some(msg.clone());
                        return Err(msg);
                    }
                    let expected_slot = Self::expected_loaded_slot(live_group, ec_mode);
                    let loaded_slot = read_it5570_xram_byte(&driver, LOADED_SLOT_ADDR)?;
                    if loaded_slot != expected_slot {
                        let msg = format!(
                            "EC loaded slot mismatch before read (expected={expected_slot}, actual={loaded_slot})."
                        );
                        fatal_mismatch = Some(msg.clone());
                        return Err(msg);
                    }
                    Ok((ec_mode, selector, loaded_slot))
                },
                |len| {
                    let mut buf = vec![0u8; len];
                    read_it5570_xram_bytes(&driver, QUANTA_TABLE_BASE, &mut buf)?;
                    Ok(buf)
                },
                SNAPSHOT_SIZE_BYTES,
            );
            match snap {
                Ok(((ec_mode, _selector, _loaded_slot), raw132)) => {
                    let mut table = FactoryFanReference::try_decode_live_xram_table(
                        &raw132,
                        wmi_mode,
                        variant_bit,
                        allow_custom_terminal_ceiling,
                    )?;
                    table.ec_mode_code = i32::from(ec_mode);
                    if self.family == FanFamilyId::Macan {
                        table.layout = NativeFanTableLayout::macan();
                    }
                    return Ok(table);
                }
                Err(_) if fatal_mismatch.is_some() => {
                    return Err(fatal_mismatch.unwrap_or_default());
                }
                Err(_) => continue,
            }
        }
        Err("EC XRAM[0x0800..0x0883] did not stabilize for the requested mode.".to_string())
    }

    fn restore_for_active_mode(
        &mut self,
        variant_bit: i32,
        allow_write: bool,
    ) -> Result<(), String> {
        let driver = self.is_supported_hardware()?;
        let active_fanm = read_it5570_xram_byte(&driver, FANM_ADDR)?;
        let wmi_mode = QuantaFanSlotMapping::standard()
            .wmi_mode_for_slot(active_fanm)
            .ok_or_else(|| "Unrecognized active EC fan-table mode.".to_string())?;
        let selector = read_it5570_xram_byte(&driver, VARIANT_SELECTOR_ADDR)?;
        let (live_group, factory) = self.resolve_factory_for_selection(wmi_mode, selector)?;
        if variant_bit != live_group {
            return Err(format!(
                "Cooling group selector mismatch (requested {variant_bit}, live 0x{selector:02X} decoded group {live_group}); skipped restore."
            ));
        }
        let expected_slot = Self::expected_loaded_slot(live_group, active_fanm);
        let loaded_slot = read_it5570_xram_byte(&driver, LOADED_SLOT_ADDR)?;
        if loaded_slot != expected_slot {
            return Err(format!(
                "Loaded EC fan-table slot mismatch (expected {expected_slot}, got {loaded_slot}); skipped restore."
            ));
        }

        let factory_bytes = NativeEcFanTableController::encode_factory_table(&factory);
        if !allow_write {
            return if self.verify_restored_bytes(
                &driver,
                &factory_bytes,
                active_fanm,
                live_group,
                expected_slot,
            ) {
                Ok(())
            } else {
                Err(
                    "The active factory fan table could not be verified. An unowned table was left unchanged."
                        .to_string(),
                )
            };
        }

        let mut live = [0u8; SNAPSHOT_SIZE_BYTES];
        read_it5570_xram_bytes(&driver, QUANTA_TABLE_BASE, &mut live)?;
        let restore_baseline = self.classify_live_baseline(
            &live,
            &factory,
            &factory_bytes,
            wmi_mode,
            live_group,
            expected_slot,
        )?;
        if live.as_slice() == factory_bytes.as_slice() {
            self.owned_slots.clear();
            return Ok(());
        }

        self.record_write_pending(
            (expected_slot, live_group),
            &restore_baseline,
            &factory_bytes,
        );
        self.write_ordered_table(
            &driver,
            &live,
            &factory_bytes,
            active_fanm,
            live_group,
            expected_slot,
        )
        .map_err(|d| {
            format!("Factory table write did not complete in the original selection. {d}")
        })?;
        if !self.verify_restored_bytes(
            &driver,
            &factory_bytes,
            active_fanm,
            live_group,
            expected_slot,
        ) {
            return Err(
                "Factory EC fan-table restoration did not verify all 132 bytes and selectors in the expected mode."
                    .to_string(),
            );
        }
        self.owned_slots.clear();
        Ok(())
    }
}

impl FanHardwareAdapter for LiveNeo16SMacanFanAdapter {
    fn family(&self) -> FanFamilyId {
        self.family
    }

    fn has_owned_table(&self) -> bool {
        !self.owned_slots.is_empty()
    }

    fn try_read_cooling_variant(&self) -> Option<i32> {
        let driver = (self.get_driver)().filter(|d| d.is_initialized())?;
        if driver
            .try_read_ite_ec_chip_id()
            .is_none_or(|info| info.chip_id != EXPECTED_ITE_CHIP_ID)
        {
            return None;
        }
        let selector = driver.try_read_ite_ec_xram_byte_fast(VARIANT_SELECTOR_ADDR)?;
        self.decode_cooling_group(selector).ok()
    }

    fn requires_resume_ownership_proof(&self) -> bool {
        true
    }

    fn try_read_live_factory_table(
        &mut self,
        wmi_mode: u8,
        variant_bit: i32,
    ) -> Result<FactoryFanTable, String> {
        self.try_read_live_table(wmi_mode, variant_bit, false)
    }

    fn try_verify_factory_table(&mut self, _wmi_mode: u8, variant_bit: i32) -> Result<(), String> {
        self.restore_for_active_mode(variant_bit, false)
    }

    fn try_apply_table(&mut self, wmi_mode: u8, table132: &[u8]) -> Result<(), String> {
        let expected_fanm = QuantaFanSlotMapping::standard()
            .slot_for_mode(wmi_mode)
            .ok_or_else(|| {
                format!("Unsupported WMI mode 0x{wmi_mode:02X} for native EC fan table.")
            })?;
        let driver = self.is_supported_hardware()?;
        if table132.len() != NativeEcFanTableController::TABLE_SIZE_BYTES {
            return Err(format!("Invalid table length {}.", table132.len()));
        }

        let (resolved_wmi_mode, group, expected_slot, factory) =
            self.read_and_verify_selection(&driver, expected_fanm)?;
        let factory_bytes = NativeEcFanTableController::encode_factory_table(&factory);
        let candidate = FactoryFanReference::try_decode_live_xram_table(
            table132,
            resolved_wmi_mode,
            group,
            true,
        )
        .map_err(|e| format!("Invalid native EC fan table: {e}"))?;
        if !NativeEcFanTableController::matches_terminal_structure(table132, &factory_bytes) {
            return Err(
                "Requested native EC fan table Stage 11 structure does not match the active factory layout."
                    .to_string(),
            );
        }
        if candidate.max_cpu_rpm() > factory.max_cpu_rpm()
            || candidate.max_gpu_rpm() > factory.max_gpu_rpm()
        {
            return Err(
                "Requested ceiling is above the verified cooling variant's factory limits."
                    .to_string(),
            );
        }

        let stage_before = read_it5570_xram_byte(&driver, STAGE_ADDR)?;
        if usize::from(stage_before) >= NativeEcFanTableController::STAGE_COUNT {
            return Err(format!(
                "Invalid active EC fan stage 0x{stage_before:02X} before write."
            ));
        }

        let mut live_bytes = [0u8; SNAPSHOT_SIZE_BYTES];
        read_it5570_xram_bytes(&driver, QUANTA_TABLE_BASE, &mut live_bytes)?;
        let before_bytes = self.classify_live_baseline(
            &live_bytes,
            &factory,
            &factory_bytes,
            resolved_wmi_mode,
            group,
            expected_slot,
        )?;
        if !NativeEcFanTableController::matches_terminal_structure(&live_bytes, table132) {
            return Err(
                "Stage 11 structural bytes differ from the requested verified layout.".to_string(),
            );
        }
        self.check_active_selection(&driver, expected_fanm, group, expected_slot)
            .map_err(|d| {
                format!("Selection changed while capturing the rollback baseline ({d}); skipped the write.")
            })?;

        self.record_write_pending((expected_slot, group), &before_bytes, table132);
        if let Err(err) = self.write_ordered_table(
            &driver,
            &live_bytes,
            table132,
            expected_fanm,
            group,
            expected_slot,
        ) {
            let rb_ok = self.try_verified_rollback(
                &driver,
                &before_bytes,
                table132,
                expected_fanm,
                group,
                expected_slot,
                &factory_bytes,
            );
            return Err(format!(
                "EC fan-table write failed ({err}); rollback {}.",
                if rb_ok { "verified" } else { "FAILED" }
            ));
        }

        let mut rb1 = [0u8; SNAPSHOT_SIZE_BYTES];
        let mut rb2 = [0u8; SNAPSHOT_SIZE_BYTES];
        let readback_ok = read_it5570_xram_bytes(&driver, QUANTA_TABLE_BASE, &mut rb1).is_ok()
            && read_it5570_xram_bytes(&driver, QUANTA_TABLE_BASE, &mut rb2).is_ok()
            && rb1.as_slice() == table132
            && rb1 == rb2;
        if !readback_ok {
            let rb_ok = self.try_verified_rollback(
                &driver,
                &before_bytes,
                table132,
                expected_fanm,
                group,
                expected_slot,
                &factory_bytes,
            );
            return Err(format!(
                "Coherent 132-byte EC fan-table readback verification failed; rollback {}.",
                if rb_ok { "verified" } else { "FAILED" }
            ));
        }

        if let Err(sel_after) =
            self.check_active_selection(&driver, expected_fanm, group, expected_slot)
        {
            let rb_ok = self.try_verified_rollback(
                &driver,
                &before_bytes,
                table132,
                expected_fanm,
                group,
                expected_slot,
                &factory_bytes,
            );
            return Err(format!(
                "EC selection changed during write ({sel_after}); rollback {}.",
                if rb_ok { "verified" } else { "FAILED" }
            ));
        }

        if table132 == factory_bytes.as_slice() {
            self.owned_slots.remove(&(expected_slot, group));
        } else {
            self.record_write_committed((expected_slot, group), table132);
        }
        Ok(())
    }

    fn try_restore_factory_table(&mut self, _wmi_mode: u8, variant_bit: i32) -> Result<(), String> {
        self.restore_for_active_mode(variant_bit, true)
    }

    fn try_encode_firmware_profile(
        &self,
        profile: &FanCurveProfile,
        factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        let stages = profile.resolve_native_stages(factory);
        NativeEcFanTableController::try_encode_native_stages(
            &stages,
            factory,
            profile.native_custom_cpu_ceiling_rpm,
            profile.native_custom_gpu_ceiling_rpm,
        )
    }

    fn verify_owned_table_after_resume(
        &mut self,
        wmi_mode: u8,
        variant_bit: i32,
        expected_owned_table132: &[u8],
    ) -> bool {
        self.try_read_live_table(wmi_mode, variant_bit, true)
            .is_ok_and(|table| {
                NativeEcFanTableController::encode_factory_table(&table).as_slice()
                    == expected_owned_table132
            })
    }
}

#[derive(Debug, Clone)]
struct CompassSnapshot {
    wmi_mode: u8,
    fanm_slot: u8,
    cpu_stage: usize,
    table132: Vec<u8>,
}

#[derive(Debug)]
struct CompassApplyFailure {
    detail: String,
    restored: bool,
    baseline: Option<Vec<u8>>,
}

/// Strictly lazy live [`FanHardwareAdapter`] for Compass (PHN16-71 ZGRJ EC 1.05, 11x10).
///
/// Ported from `CompassFanAdapter` (`FanHardwareAdapters.cs`) and `CompassFanController.cs`.
/// Performs zero hardware I/O on construction.
pub struct LiveCompassFanAdapter {
    identity: FanReferenceIdentity,
    get_driver: DriverResolver,
    try_get_power_mode: PowerModeReader,
    read_both_fans_auto: Option<BothFansAutoReader>,
    has_owned_table: bool,
    owned_wmi_mode: Option<u8>,
    owned_table110: Option<Vec<u8>>,
    owned_baseline_snapshot132: Option<Vec<u8>>,
}

impl fmt::Debug for LiveCompassFanAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveCompassFanAdapter")
            .field("identity", &self.identity)
            .field("has_owned_table", &self.has_owned_table)
            .field("owned_wmi_mode", &self.owned_wmi_mode)
            .finish_non_exhaustive()
    }
}

impl LiveCompassFanAdapter {
    pub fn new(
        identity: FanReferenceIdentity,
        get_driver: DriverResolver,
        try_get_power_mode: PowerModeReader,
    ) -> Self {
        Self {
            identity,
            get_driver,
            try_get_power_mode,
            read_both_fans_auto: None,
            has_owned_table: false,
            owned_wmi_mode: None,
            owned_table110: None,
            owned_baseline_snapshot132: None,
        }
    }

    /// Attaches a lazy WMI OEM Auto fan-behavior check invoked before Compass table writes.
    pub fn with_both_fans_auto_reader(mut self, reader: BothFansAutoReader) -> Self {
        self.read_both_fans_auto = Some(reader);
        self
    }

    fn both_fans_auto(&self) -> bool {
        self.read_both_fans_auto.as_ref().is_none_or(|f| f())
    }

    fn is_supported_hardware(&self) -> Result<Arc<DriverBackend>, String> {
        if !CompassFanReference::matches(Some(&self.identity)) {
            return Err(
                "Native ZGRJ fan table requires Predator PHN16-71 with verified ZGRJ EC firmware (1.05)."
                    .to_string(),
            );
        }
        let driver = (self.get_driver)()
            .filter(|d| d.is_initialized())
            .ok_or_else(|| "PreySenseDriver is not initialized.".to_string())?;
        match driver.try_read_ite_ec_chip_id() {
            Some(c) if c.chip_id == EXPECTED_ITE_CHIP_ID => {}
            Some(c) => {
                return Err(format!(
                    "Expected ITE IT5570 (0x{EXPECTED_ITE_CHIP_ID:04X}), found 0x{:04X}.",
                    c.chip_id
                ));
            }
            None => {
                return Err(format!(
                    "Expected ITE IT5570 (0x{EXPECTED_ITE_CHIP_ID:04X}), no ITE chip detected."
                ));
            }
        }
        let fanm = read_it5570_xram_byte(&driver, FANM_ADDR)?;
        if QuantaFanSlotMapping::balanced_first()
            .wmi_mode_for_slot(fanm)
            .is_none()
        {
            return Err(format!("Unexpected ZGRJ FANM slot 0x{fanm:02X}."));
        }
        let cpu_stage = read_it5570_xram_byte(&driver, STAGE_ADDR)?;
        if usize::from(cpu_stage) >= CompassFanReference::STAGE_COUNT {
            return Err(format!("Unexpected ZGRJ CPU stage {cpu_stage}."));
        }
        let mut probe = [0u8; SNAPSHOT_SIZE_BYTES];
        read_it5570_xram_bytes(&driver, QUANTA_TABLE_BASE, &mut probe)?;
        CompassFanReference::try_decode_snapshot(&probe)
            .map_err(|e| format!("Live EC table failed ZGRJ validation: {e}"))?;
        Ok(driver)
    }

    fn read_coherent_snapshot(
        driver: &DriverBackend,
        expected_wmi_mode: u8,
    ) -> Result<CompassSnapshot, String> {
        let expected_slot = CompassFanReference::factory_slot_for_mode(expected_wmi_mode)
            .ok_or_else(|| format!("Unsupported WMI mode 0x{expected_wmi_mode:02X}."))?
            as u8;
        let mut last_err = String::new();
        for _attempt in 0..3 {
            let mut fatal_err: Option<String> = None;
            let result = QuantaEcSnapshotReader::try_read_coherent_snapshot(
                || {
                    let fanm = read_it5570_xram_byte(driver, FANM_ADDR)?;
                    let stage = read_it5570_xram_byte(driver, STAGE_ADDR)?;
                    if fanm != expected_slot {
                        let msg = format!(
                            "FANM slot mismatch (expected 0x{expected_slot:02X} for mode 0x{expected_wmi_mode:02X}, read 0x{fanm:02X})."
                        );
                        fatal_err = Some(msg.clone());
                        return Err(msg);
                    }
                    if usize::from(stage) >= CompassFanReference::STAGE_COUNT {
                        let msg = format!("Invalid ZGRJ CPU stage {stage}.");
                        fatal_err = Some(msg.clone());
                        return Err(msg);
                    }
                    Ok((fanm, stage))
                },
                |len| {
                    let mut buf = vec![0u8; len];
                    read_it5570_xram_bytes(driver, QUANTA_TABLE_BASE, &mut buf)?;
                    Ok(buf)
                },
                SNAPSHOT_SIZE_BYTES,
            );
            match result {
                Ok(((fanm, stage), bytes)) => {
                    CompassFanReference::try_decode_snapshot(&bytes)
                        .map_err(|e| format!("Invalid ZGRJ snapshot: {e}"))?;
                    return Ok(CompassSnapshot {
                        wmi_mode: expected_wmi_mode,
                        fanm_slot: fanm,
                        cpu_stage: usize::from(stage),
                        table132: bytes,
                    });
                }
                Err(_) if fatal_err.is_some() => {
                    return Err(fatal_err.unwrap_or_default());
                }
                Err(e) => {
                    last_err = e;
                }
            }
        }
        Err(if last_err.is_empty() {
            "EC fan table or selectors did not stabilize during coherent capture.".to_string()
        } else {
            last_err
        })
    }

    fn restore_transaction(
        driver: &DriverBackend,
        expected_wmi_mode: u8,
        baseline132: &[u8],
    ) -> bool {
        let Some(expected_slot) =
            CompassFanReference::factory_slot_for_mode(expected_wmi_mode).map(|s| s as u8)
        else {
            return false;
        };
        let Ok(current) = Self::read_coherent_snapshot(driver, expected_wmi_mode) else {
            return false;
        };
        if current.wmi_mode != expected_wmi_mode || current.fanm_slot != expected_slot {
            return false;
        }
        if current.table132.as_slice() == baseline132 {
            return true;
        }
        let tlen = CompassFanReference::TABLE_SIZE_BYTES;
        if current.table132[tlen..] != baseline132[tlen..] {
            return false;
        }
        let Ok(plan) = CompassFanTableCompiler::build_safe_write_order(
            &current.table132[..tlen],
            &baseline132[..tlen],
            CompassFanReference::STAGE_COUNT,
            Some(current.cpu_stage),
        ) else {
            return false;
        };
        for (addr, val) in plan {
            if driver
                .try_write_ite_ec_xram_bytes(addr, &[val], Some(EXPECTED_ITE_CHIP_ID))
                .is_err()
            {
                return false;
            }
        }
        Self::read_coherent_snapshot(driver, expected_wmi_mode).is_ok_and(|after| {
            after.wmi_mode == expected_wmi_mode
                && after.fanm_slot == expected_slot
                && after.table132.as_slice() == baseline132
        })
    }

    fn apply_transaction(
        driver: &DriverBackend,
        expected_wmi_mode: u8,
        target110: &[u8],
        owned_table110: Option<&[u8]>,
    ) -> Result<Vec<u8>, CompassApplyFailure> {
        let expected_slot = CompassFanReference::factory_slot_for_mode(expected_wmi_mode)
            .ok_or_else(|| CompassApplyFailure {
                detail: format!("Unsupported WMI mode 0x{expected_wmi_mode:02X}."),
                restored: false,
                baseline: None,
            })? as u8;
        let initial =
            Self::read_coherent_snapshot(driver, expected_wmi_mode).map_err(|reason| {
                CompassApplyFailure {
                    detail: format!(
                        "Could not capture a coherent ZGRJ baseline snapshot before write: {reason}"
                    ),
                    restored: false,
                    baseline: None,
                }
            })?;
        let baseline132 = initial.table132;
        let slot = CompassFanReference::factory_slot_for_mode(expected_wmi_mode).ok_or_else(
            || CompassApplyFailure {
                detail: format!("Unsupported WMI mode 0x{expected_wmi_mode:02X}."),
                restored: false,
                baseline: None,
            },
        )?;
        let factory_stages =
            CompassFanReference::load_table(slot).map_err(|detail| CompassApplyFailure {
                detail,
                restored: false,
                baseline: None,
            })?;
        let factory110 =
            CompassFanTableCompiler::compile(&factory_stages).map_err(|detail| {
                CompassApplyFailure {
                    detail,
                    restored: false,
                    baseline: None,
                }
            })?;
        let tlen = CompassFanReference::TABLE_SIZE_BYTES;
        let matches_factory = baseline132[..tlen] == factory110[..];
        let matches_owned = owned_table110
            .is_some_and(|owned| baseline132[..tlen] == owned[..]);
        if !matches_factory && !matches_owned {
            return Err(CompassApplyFailure {
                detail: "Live ZGRJ EC fan table does not match factory or PreySense-owned bytes; refusing to overwrite."
                    .to_string(),
                restored: false,
                baseline: None,
            });
        }
        let expected132 = CompassFanTableCompiler::apply_to_snapshot(&baseline132, target110)
            .map_err(|detail| CompassApplyFailure {
                detail,
                restored: false,
                baseline: Some(baseline132.clone()),
            })?;
        if baseline132 == expected132 {
            return Ok(baseline132);
        }
        let write_plan = CompassFanTableCompiler::build_safe_write_order(
            &baseline132[..tlen],
            target110,
            CompassFanReference::STAGE_COUNT,
            Some(initial.cpu_stage),
        )
        .map_err(|detail| CompassApplyFailure {
            detail,
            restored: false,
            baseline: Some(baseline132.clone()),
        })?;

        for (addr, val) in write_plan {
            if driver
                .try_write_ite_ec_xram_bytes(addr, &[val], Some(EXPECTED_ITE_CHIP_ID))
                .is_err()
            {
                let restored = Self::restore_transaction(driver, expected_wmi_mode, &baseline132);
                return Err(CompassApplyFailure {
                    detail: format!(
                        "EC fan-table write failed; rollback {}.",
                        if restored { "verified" } else { "FAILED" }
                    ),
                    restored,
                    baseline: Some(baseline132),
                });
            }
        }

        match Self::read_coherent_snapshot(driver, expected_wmi_mode) {
            Ok(after)
                if after.wmi_mode == expected_wmi_mode
                    && after.fanm_slot == expected_slot
                    && after.table132 == expected132 =>
            {
                Ok(baseline132)
            }
            Ok(after)
                if after.wmi_mode != expected_wmi_mode || after.fanm_slot != expected_slot =>
            {
                let restored = Self::restore_transaction(driver, expected_wmi_mode, &baseline132);
                Err(CompassApplyFailure {
                    detail: format!(
                        "Mode or FANM changed during write; rollback {}.",
                        if restored { "verified" } else { "FAILED" }
                    ),
                    restored,
                    baseline: Some(baseline132),
                })
            }
            _ => {
                let restored = Self::restore_transaction(driver, expected_wmi_mode, &baseline132);
                Err(CompassApplyFailure {
                    detail: format!(
                        "Coherent 132-byte EC fan-table readback verification failed; rollback {}.",
                        if restored { "verified" } else { "FAILED" }
                    ),
                    restored,
                    baseline: Some(baseline132),
                })
            }
        }
    }
}

impl FanHardwareAdapter for LiveCompassFanAdapter {
    fn family(&self) -> FanFamilyId {
        FanFamilyId::Compass
    }

    fn has_owned_table(&self) -> bool {
        self.has_owned_table
    }

    fn requires_resume_ownership_proof(&self) -> bool {
        false
    }

    fn try_read_live_factory_table(
        &mut self,
        wmi_mode: u8,
        _variant_bit: i32,
    ) -> Result<FactoryFanTable, String> {
        let driver = (self.get_driver)()
            .filter(|d| d.is_initialized())
            .ok_or_else(|| "PreySenseDriver is not initialized.".to_string())?;
        let snap = Self::read_coherent_snapshot(&driver, wmi_mode)?;
        let decoded = CompassFanReference::try_decode_snapshot(&snap.table132)?;
        FactoryFanReference::create_compass_table(wmi_mode, Some(&decoded))
            .ok_or_else(|| format!("Unsupported ZGRJ mode 0x{wmi_mode:02X}."))
    }

    fn try_verify_factory_table(&mut self, _wmi_mode: u8, _variant_bit: i32) -> Result<(), String> {
        let mode = (self.try_get_power_mode)()
            .ok_or_else(|| "Could not confirm the current Compass fan mode.".to_string())?;
        let driver = self.is_supported_hardware()?;
        let current = Self::read_coherent_snapshot(&driver, mode)?;
        let slot = CompassFanReference::factory_slot_for_mode(mode)
            .ok_or_else(|| format!("Unsupported ZGRJ mode 0x{mode:02X}."))?;
        let factory_stages = CompassFanReference::load_table(slot)?;
        let expected = CompassFanTableCompiler::compile(&factory_stages)?;
        if current.table132[..expected.len()] == expected[..] {
            Ok(())
        } else {
            Err("Compass factory table did not match.".to_string())
        }
    }

    fn try_apply_table(&mut self, wmi_mode: u8, table132: &[u8]) -> Result<(), String> {
        let target110 = if table132.len() == SNAPSHOT_SIZE_BYTES {
            &table132[..CompassFanReference::TABLE_SIZE_BYTES]
        } else {
            table132
        };
        let decoded = CompassFanReference::try_decode_table(target110)?;
        let _ = CompassFanTableCompiler::compile(&decoded)?;
        if !self.both_fans_auto() {
            return Err(
                "Compass native fan-table write requires both fans in OEM Auto.".to_string(),
            );
        }
        let driver = self.is_supported_hardware()?;

        match Self::apply_transaction(&driver, wmi_mode, target110, self.owned_table110.as_deref()) {
            Ok(baseline) => {
                self.has_owned_table = true;
                self.owned_wmi_mode = Some(wmi_mode);
                self.owned_table110 = Some(target110.to_vec());
                if self.owned_baseline_snapshot132.is_none() {
                    self.owned_baseline_snapshot132 = Some(baseline);
                }
                Ok(())
            }
            Err(failure) => {
                if failure.restored {
                    self.has_owned_table = false;
                    self.owned_wmi_mode = None;
                    self.owned_table110 = None;
                } else {
                    if failure.baseline.is_some() {
                        self.has_owned_table = true;
                        self.owned_wmi_mode = Some(wmi_mode);
                    }
                    if self.owned_baseline_snapshot132.is_none() {
                        self.owned_baseline_snapshot132 = failure.baseline;
                    }
                }
                Err(failure.detail)
            }
        }
    }

    fn try_restore_factory_table(&mut self, wmi_mode: u8, _variant_bit: i32) -> Result<(), String> {
        if !self.both_fans_auto() {
            return Err(
                "Compass factory fan-table restoration requires both fans in OEM Auto.".to_string(),
            );
        }
        let driver = self.is_supported_hardware()?;
        // Resolve the active mode from live WMI / FANM so a firmware mode switch
        // (e.g. Balanced -> Turbo) verifies or restores the live slot instead of
        // failing forever against a stale owned_mode.
        let active_mode = (self.try_get_power_mode)()
            .or_else(|| {
                read_it5570_xram_byte(&driver, FANM_ADDR)
                    .ok()
                    .and_then(|slot| QuantaFanSlotMapping::balanced_first().wmi_mode_for_slot(slot))
            })
            .unwrap_or(wmi_mode);
        let slot = CompassFanReference::factory_slot_for_mode(active_mode)
            .ok_or_else(|| format!("Unsupported WMI mode 0x{active_mode:02X}."))?;
        let factory_stages = CompassFanReference::load_table(slot)?;
        let factory110 = CompassFanTableCompiler::compile(&factory_stages)?;

        match Self::apply_transaction(
            &driver,
            active_mode,
            &factory110,
            self.owned_table110.as_deref(),
        ) {
            Ok(_) => {
                self.has_owned_table = false;
                self.owned_wmi_mode = None;
                self.owned_table110 = None;
                self.owned_baseline_snapshot132 = None;
                Ok(())
            }
            Err(failure) => Err(failure.detail),
        }
    }

    fn try_encode_firmware_profile(
        &self,
        profile: &FanCurveProfile,
        factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        CompassFanTableCompiler::compile_from_native_stages(&profile.resolve_native_stages(factory))
    }

    fn supports_software_rpm_targets(&self) -> bool {
        CompassFanReference::matches(Some(&self.identity))
    }

    fn check_software_table_ownership(&mut self) -> bool {
        let (Some(mode), Some(owned)) = (self.owned_wmi_mode, self.owned_table110.as_ref()) else {
            return false;
        };
        let Some(driver) = (self.get_driver)().filter(|d| d.is_initialized()) else {
            return false;
        };
        Self::read_coherent_snapshot(&driver, mode)
            .is_ok_and(|snap| snap.table132[..owned.len()] == owned[..])
    }

    fn try_apply_software_rpm_targets(
        &mut self,
        wmi_mode: u8,
        cpu_rpm: i32,
        gpu_rpm: i32,
        _stage: usize,
        _preserve_cooling_demand: bool,
        _factory: &FactoryFanTable,
    ) -> Result<Option<Vec<u8>>, String> {
        let slot = CompassFanReference::factory_slot_for_mode(wmi_mode)
            .ok_or_else(|| format!("Unsupported ZGRJ mode 0x{wmi_mode:02X}."))?;
        let mut stages = CompassFanReference::load_table(slot)?;
        let cpu = cpu_rpm.clamp(0, CompassFanReference::MAX_DEFENSIBLE_CPU_RPM);
        let gpu = gpu_rpm.clamp(0, CompassFanReference::MAX_DEFENSIBLE_GPU_RPM);
        for stage in &mut stages {
            stage.cpu_target_rpm = cpu;
            stage.gpu_target_rpm = gpu;
        }
        CompassFanTableCompiler::compile(&stages).map(Some)
    }

    fn verify_owned_table_after_resume(
        &mut self,
        _wmi_mode: u8,
        _variant_bit: i32,
        _expected_owned_table132: &[u8],
    ) -> bool {
        false
    }
}

fn read_xram_byte_via_device_ops(
    ops: &mut dyn DriverDeviceOps,
    chip: IteChipInfo,
    addr: u16,
) -> Option<u8> {
    let write_port = |ops: &mut dyn DriverDeviceOps, port: u16, val: u8| -> bool {
        let mut buf = [0u8; 5];
        buf[..2].copy_from_slice(&port.to_le_bytes());
        buf[4] = val;
        ops.device_io_control(IOCTL_PORT_WRITE, &buf, &mut [])
            .is_ok()
    };
    let read_port = |ops: &mut dyn DriverDeviceOps, port: u16| -> Option<u8> {
        let mut out = [0u8; 1];
        match ops.device_io_control(IOCTL_PORT_READ, &port.to_le_bytes(), &mut out) {
            Ok(1) => Some(out[0]),
            _ => None,
        }
    };
    let write_sio = |ops: &mut dyn DriverDeviceOps, idx: u8, val: u8| -> bool {
        write_port(ops, chip.index_port, idx) && write_port(ops, chip.data_port, val)
    };
    let hi = (addr >> 8) as u8;
    let lo = (addr & 0xFF) as u8;
    if write_sio(ops, 0x2E, 0x11)
        && write_sio(ops, 0x2F, hi)
        && write_sio(ops, 0x2E, 0x10)
        && write_sio(ops, 0x2F, lo)
        && write_sio(ops, 0x2E, 0x12)
        && write_port(ops, chip.index_port, 0x2F)
    {
        read_port(ops, chip.data_port)
    } else {
        None
    }
}

/// Lazy driver + WMI transport backing [`ZpcFirmwareFanController`] (`ZpcFirmwareFanController.cs`).
pub struct DriverZpcEcTransport {
    identity: FanReferenceIdentity,
    get_driver: DriverResolver,
    try_get_power_mode: PowerModeReader,
    read_both_fans_auto: BothFansAutoReader,
    power_source_reader: PowerSourceReader,
}

impl fmt::Debug for DriverZpcEcTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DriverZpcEcTransport")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl crate::fans::zpc_controller::ZpcEcTransport for DriverZpcEcTransport {
    fn identity(&self) -> Option<&FanReferenceIdentity> {
        Some(&self.identity)
    }

    fn chip_id(&mut self) -> Option<u16> {
        let driver = (self.get_driver)().filter(|d| d.is_initialized())?;
        driver.try_read_ite_ec_chip_id().map(|c| c.chip_id)
    }

    fn read_snapshot(&mut self) -> Option<ZpcProbeSnapshot> {
        let is_zpd = ZpdFanReference::matches(Some(&self.identity));
        if !is_zpd && !ZpcFanReference::matches(Some(&self.identity)) {
            return None;
        }
        let driver = (self.get_driver)().filter(|d| d.is_initialized())?;
        if driver.try_read_ite_ec_chip_id()?.chip_id != ZPC_EXPECTED_CHIP_ID {
            return None;
        }
        let mut zpc_snap = None;
        for _attempt in 0..3 {
            let res = QuantaEcSnapshotReader::try_read_coherent_snapshot(
                || {
                    let wmi_mode = (self.try_get_power_mode)()
                        .ok_or_else(|| "WMI power mode unavailable.".to_string())?;
                    let fanm = read_it5570_xram_byte(&driver, ZPC_FANM_ADDRESS)?;
                    let raw_variant = read_it5570_xram_byte(&driver, ZPC_VARIANT_SELECTOR_ADDRESS)?;
                    Ok((wmi_mode, fanm, i32::from(raw_variant & 1)))
                },
                |len| {
                    let mut buf = vec![0u8; len];
                    read_it5570_xram_bytes(&driver, ZPC_TABLE_BASE_ADDRESS, &mut buf)?;
                    Ok(buf)
                },
                ZPC_SNAPSHOT_SIZE_BYTES,
            );
            if let Ok(snap) = res {
                zpc_snap = Some(snap);
                break;
            }
        }
        let ((wmi_mode, fanm, variant_bit), snapshot_132) = zpc_snap?;
        let active_stage = read_it5570_xram_byte(&driver, ZPC_FAN_STAGE_ADDRESS)
            .map(usize::from)
            .unwrap_or(0);
        Some(ZpcProbeSnapshot {
            wmi_mode,
            fanm,
            variant_bit,
            active_stage,
            snapshot_132,
        })
    }

    fn write_byte(&mut self, address: u16, value: u8) -> bool {
        let Some(driver) = (self.get_driver)().filter(|d| d.is_initialized()) else {
            return false;
        };
        driver
            .try_write_ite_ec_xram_bytes(address, &[value], Some(ZPC_EXPECTED_CHIP_ID))
            .is_ok()
    }

    fn both_fans_auto(&mut self) -> bool {
        (self.read_both_fans_auto)()
    }

    fn is_ac_powered(&mut self) -> bool {
        (self.power_source_reader)() == PowerSourceKind::Ac
    }

    fn check_software_ownership(
        &mut self,
        expected: &crate::fans::zpc_controller::ZpcSnapshot,
    ) -> Option<bool> {
        let Some(driver) = (self.get_driver)().filter(|d| d.is_initialized()) else {
            return Some(false);
        };
        let owned = driver.try_read_ite_ec_xram_byte_fast(ZPC_FANM_ADDRESS)
            == Some(expected.probe.fanm)
            && driver
                .try_read_ite_ec_xram_byte_fast(ZPC_VARIANT_SELECTOR_ADDRESS)
                .is_some_and(|v| i32::from(v & 1) == expected.probe.variant_bit)
            && driver
                .try_read_ite_ec_xram_byte_fast(0x0564)
                .is_some_and(|c| (c & 0x30) == 0)
            && driver
                .try_read_ite_ec_xram_byte_fast(0x0563)
                .is_some_and(|m| (m & 0x10) == 0)
            && driver.try_read_ite_ec_xram_byte_fast(ZPC_TABLE_BASE_ADDRESS + 2) == Some(0);
        Some(owned)
    }

    fn write_software_target(
        &mut self,
        step: &ZpcByteWriteStep,
        expected: &crate::fans::zpc_controller::ZpcSnapshot,
    ) -> Option<bool> {
        let Some(driver) = (self.get_driver)().filter(|d| d.is_initialized()) else {
            return Some(false);
        };
        let expected_fanm = expected.probe.fanm;
        let expected_variant = expected.probe.variant_bit;
        let ok = driver.try_compare_write_ite_ec_xram_byte(
            step.address,
            step.original_byte,
            step.proposed_byte,
            ZPC_EXPECTED_CHIP_ID,
            |ops, chip| {
                read_xram_byte_via_device_ops(ops, chip, ZPC_FANM_ADDRESS) == Some(expected_fanm)
                    && read_xram_byte_via_device_ops(ops, chip, ZPC_VARIANT_SELECTOR_ADDRESS)
                        .is_some_and(|v| i32::from(v & 1) == expected_variant)
                    && read_xram_byte_via_device_ops(ops, chip, 0x0564)
                        .is_some_and(|c| (c & 0x30) == 0)
                    && read_xram_byte_via_device_ops(ops, chip, 0x0563)
                        .is_some_and(|m| (m & 0x10) == 0)
                    && read_xram_byte_via_device_ops(ops, chip, ZPC_TABLE_BASE_ADDRESS + 2)
                        == Some(0)
            },
        );
        Some(ok)
    }
}

/// Strictly lazy live [`FanHardwareAdapter`] for ZPC (PH16-73 EC 1.05) and ZPD (PH18-73 EC 1.09)
/// backed by [`ZpcFirmwareFanController`].
pub struct LiveZpcFanAdapter {
    controller: crate::fans::zpc_controller::ZpcFirmwareFanController<DriverZpcEcTransport>,
    get_driver: DriverResolver,
}

impl fmt::Debug for LiveZpcFanAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveZpcFanAdapter")
            .field("controller", &self.controller)
            .finish_non_exhaustive()
    }
}

impl LiveZpcFanAdapter {
    pub fn new(
        identity: FanReferenceIdentity,
        get_driver: DriverResolver,
        try_get_power_mode: PowerModeReader,
        read_both_fans_auto: BothFansAutoReader,
        power_source_reader: PowerSourceReader,
    ) -> Self {
        let transport = DriverZpcEcTransport {
            identity,
            get_driver: Arc::clone(&get_driver),
            try_get_power_mode,
            read_both_fans_auto,
            power_source_reader,
        };
        Self {
            controller: crate::fans::zpc_controller::ZpcFirmwareFanController::new(transport),
            get_driver,
        }
    }
}

impl FanHardwareAdapter for LiveZpcFanAdapter {
    fn family(&self) -> FanFamilyId {
        FanFamilyId::Zpc
    }

    fn has_owned_table(&self) -> bool {
        self.controller.has_owned_table()
    }

    fn try_read_cooling_variant(&self) -> Option<i32> {
        let driver = (self.get_driver)().filter(|d| d.is_initialized())?;
        if driver
            .try_read_ite_ec_chip_id()
            .is_none_or(|info| info.chip_id != ZPC_EXPECTED_CHIP_ID)
        {
            return None;
        }
        driver
            .try_read_ite_ec_xram_byte_fast(ZPC_VARIANT_SELECTOR_ADDRESS)
            .map(|selector| i32::from(selector & 1))
    }

    fn requires_resume_ownership_proof(&self) -> bool {
        false
    }

    fn try_read_live_factory_table(
        &mut self,
        wmi_mode: u8,
        _variant_bit: i32,
    ) -> Result<FactoryFanTable, String> {
        self.controller
            .read_live_factory(wmi_mode, true)
            .ok_or_else(|| {
                format!(
                    "A stable factory fan table for WMI mode 0x{wmi_mode:02X} was not verified."
                )
            })
    }

    fn try_verify_factory_table(&mut self, wmi_mode: u8, _variant_bit: i32) -> Result<(), String> {
        if self.controller.read_live_factory(wmi_mode, false).is_some() {
            Ok(())
        } else {
            Err("The selected factory fan table was not verified.".to_string())
        }
    }

    fn try_apply_table(&mut self, wmi_mode: u8, table132: &[u8]) -> Result<(), String> {
        self.controller.try_apply(wmi_mode, table132)
    }

    fn try_restore_factory_table(
        &mut self,
        _wmi_mode: u8,
        _variant_bit: i32,
    ) -> Result<(), String> {
        self.controller.try_restore()
    }

    fn try_encode_firmware_profile(
        &self,
        profile: &FanCurveProfile,
        factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        let stages = profile.resolve_native_stages(factory);
        if stages.len() < ZpcFanTableCompiler::WRITABLE_STAGE_COUNT {
            return Err("ZPC Firmware requires all normal stages.".to_string());
        }
        let zpc = ZpcFanTable {
            stages: factory.stages.clone(),
        };
        ZpcFanTableCompiler::try_compile_stages(
            &stages[..ZpcFanTableCompiler::WRITABLE_STAGE_COUNT],
            &zpc,
            true,
        )
    }

    fn supports_software_rpm_targets(&self) -> bool {
        true
    }

    fn try_read_software_factory_table(
        &mut self,
        wmi_mode: u8,
    ) -> Option<Result<FactoryFanTable, String>> {
        Some(
            self.controller
                .read_software_factory(wmi_mode)
                .ok_or_else(|| "ZPC Software factory table was not verified.".to_string()),
        )
    }

    fn check_software_table_ownership(&mut self) -> bool {
        self.controller.check_software_table_ownership()
    }

    fn try_apply_software_rpm_targets(
        &mut self,
        _wmi_mode: u8,
        cpu_rpm: i32,
        gpu_rpm: i32,
        _stage: usize,
        _preserve_cooling_demand: bool,
        factory: &FactoryFanTable,
    ) -> Result<Option<Vec<u8>>, String> {
        let zpc = ZpcFanTable {
            stages: factory.stages.clone(),
        };
        ZpcFanTableCompiler::build_software_targets(&zpc, cpu_rpm, gpu_rpm).map(Some)
    }

    fn verify_owned_table_after_resume(
        &mut self,
        _wmi_mode: u8,
        _variant_bit: i32,
        _expected_owned_table132: &[u8],
    ) -> bool {
        false
    }
}

/// Lazy driver + WMI transport backing [`DiscoveryFirmwareFanController`]
/// (`DiscoveryFirmwareFanController.cs`).
pub struct DriverDiscoveryEcTransport {
    identity: FanReferenceIdentity,
    get_driver: DriverResolver,
    try_get_power_mode: PowerModeReader,
    read_both_fans_auto: BothFansAutoReader,
}

impl fmt::Debug for DriverDiscoveryEcTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DriverDiscoveryEcTransport")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl DiscoveryEcTransport for DriverDiscoveryEcTransport {
    fn identity(&self) -> Option<&FanReferenceIdentity> {
        Some(&self.identity)
    }

    fn chip_id(&mut self) -> Option<u16> {
        let driver = (self.get_driver)().filter(|d| d.is_initialized())?;
        driver.try_read_ite_ec_chip_id().map(|c| c.chip_id)
    }

    fn read_snapshot(&mut self) -> Option<DiscoverySnapshot> {
        if !DiscoveryFanReference::matches(Some(&self.identity)) {
            return None;
        }
        let driver = (self.get_driver)().filter(|d| d.is_initialized())?;
        if driver.try_read_ite_ec_chip_id()?.chip_id != DiscoveryFanReference::EXPECTED_CHIP_ID {
            return None;
        }
        let mut discovery_snap = None;
        for _attempt in 0..3 {
            let mut fatal = false;
            let res = QuantaEcSnapshotReader::try_read_coherent_snapshot(
                || {
                    let mode = (self.try_get_power_mode)()
                        .ok_or_else(|| "WMI power mode unavailable.".to_string())?;
                    let variant_selector = read_it5570_xram_byte(&driver, VARIANT_SELECTOR_ADDR)?;
                    let fanm = read_it5570_xram_byte(&driver, FANM_ADDR)?;
                    let slot = read_it5570_xram_byte(&driver, LOADED_SLOT_ADDR)?;
                    let stage = read_it5570_xram_byte(&driver, STAGE_ADDR)?;
                    if slot >= 20
                        || (variant_selector & 0x03) != slot / 5
                        || slot % 5 != fanm
                        || QuantaFanSlotMapping::balanced_first().slot_for_mode(mode) != Some(fanm)
                        || usize::from(stage) >= DiscoveryFanReference::STAGE_COUNT
                    {
                        fatal = true;
                        return Err("Discovery EC selectors did not validate.".to_string());
                    }
                    Ok((mode, fanm, slot, stage, variant_selector))
                },
                |len| {
                    let mut buf = vec![0u8; len];
                    read_it5570_xram_bytes(&driver, QUANTA_TABLE_BASE, &mut buf)?;
                    Ok(buf)
                },
                SNAPSHOT_SIZE_BYTES,
            );
            match res {
                Ok(snap) => {
                    discovery_snap = Some(snap);
                    break;
                }
                Err(_) if fatal => return None,
                Err(_) => {}
            }
        }
        let ((mode, fanm, slot, stage, variant_selector), raw) = discovery_snap?;
        let bytes: [u8; SNAPSHOT_SIZE_BYTES] = raw.try_into().ok()?;
        Some(DiscoverySnapshot {
            mode,
            fanm,
            slot,
            stage,
            variant_selector,
            bytes,
        })
    }

    fn both_fans_auto(&mut self) -> bool {
        (self.read_both_fans_auto)()
    }

    fn write_byte(&mut self, address: u16, value: u8, expected: &DiscoverySnapshot) -> bool {
        if !DiscoveryFanReference::matches(Some(&self.identity)) {
            return false;
        }
        let Some(driver) = (self.get_driver)().filter(|d| d.is_initialized()) else {
            return false;
        };
        let expected_group = expected.slot / 5;
        let expected_fanm = expected.fanm;
        let expected_slot = expected.slot;
        driver.try_write_ite_ec_xram_byte_guarded(
            address,
            value,
            DiscoveryFanReference::EXPECTED_CHIP_ID,
            |ops, chip| {
                read_xram_byte_via_device_ops(ops, chip, VARIANT_SELECTOR_ADDR)
                    .is_some_and(|selector| (selector & 0x03) == expected_group)
                    && read_xram_byte_via_device_ops(ops, chip, FANM_ADDR) == Some(expected_fanm)
                    && read_xram_byte_via_device_ops(ops, chip, LOADED_SLOT_ADDR)
                        == Some(expected_slot)
            },
        )
    }
}

/// Strictly lazy live [`FanHardwareAdapter`] for Discovery / EQS (PH16-71 / PH18-71 ZGRB-E EC 1.06)
/// backed by [`DiscoveryFirmwareFanController`].
pub struct LiveDiscoveryFanAdapter {
    controller: DiscoveryFirmwareFanController<DriverDiscoveryEcTransport>,
    try_get_power_mode: PowerModeReader,
    get_driver: DriverResolver,
}

impl fmt::Debug for LiveDiscoveryFanAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveDiscoveryFanAdapter")
            .field("controller", &self.controller)
            .finish_non_exhaustive()
    }
}

impl LiveDiscoveryFanAdapter {
    pub fn new(
        identity: FanReferenceIdentity,
        get_driver: DriverResolver,
        try_get_power_mode: PowerModeReader,
        read_both_fans_auto: BothFansAutoReader,
    ) -> Self {
        let transport = DriverDiscoveryEcTransport {
            identity,
            get_driver: Arc::clone(&get_driver),
            try_get_power_mode: Arc::clone(&try_get_power_mode),
            read_both_fans_auto,
        };
        Self {
            controller: DiscoveryFirmwareFanController::new(transport),
            try_get_power_mode,
            get_driver,
        }
    }
}

impl FanHardwareAdapter for LiveDiscoveryFanAdapter {
    fn family(&self) -> FanFamilyId {
        FanFamilyId::Discovery
    }

    fn has_owned_table(&self) -> bool {
        self.controller.has_owned_table()
    }

    fn try_read_cooling_variant(&self) -> Option<i32> {
        let driver = (self.get_driver)().filter(|d| d.is_initialized())?;
        if driver
            .try_read_ite_ec_chip_id()
            .is_none_or(|info| info.chip_id != DiscoveryFanReference::EXPECTED_CHIP_ID)
        {
            return None;
        }
        driver
            .try_read_ite_ec_xram_byte_fast(VARIANT_SELECTOR_ADDR)
            .map(|selector| i32::from(selector & 0x03))
    }

    fn requires_resume_ownership_proof(&self) -> bool {
        false
    }

    fn try_read_live_factory_table(
        &mut self,
        wmi_mode: u8,
        _variant_bit: i32,
    ) -> Result<FactoryFanTable, String> {
        self.controller
            .try_get_factory(wmi_mode)
            .ok_or_else(|| "Discovery native table did not qualify.".to_string())
    }

    fn try_verify_factory_table(&mut self, _wmi_mode: u8, _variant_bit: i32) -> Result<(), String> {
        if self.controller.has_owned_table() {
            return Err("Discovery factory table unverified.".to_string());
        }
        let mode = (self.try_get_power_mode)()
            .ok_or_else(|| "Discovery factory table unverified.".to_string())?;
        self.controller
            .try_get_factory(mode)
            .map(|_| ())
            .ok_or_else(|| "Discovery factory table unverified.".to_string())
    }

    fn try_apply_table(&mut self, wmi_mode: u8, table132: &[u8]) -> Result<(), String> {
        let body = if table132.len() == SNAPSHOT_SIZE_BYTES {
            &table132[..DiscoveryFanReference::TABLE_SIZE_BYTES]
        } else {
            table132
        };
        self.controller
            .try_apply(wmi_mode, body)
            .map_err(str::to_string)
    }

    fn try_restore_factory_table(
        &mut self,
        _wmi_mode: u8,
        _variant_bit: i32,
    ) -> Result<(), String> {
        self.controller.try_restore().map_err(str::to_string)
    }

    fn try_encode_firmware_profile(
        &self,
        profile: &FanCurveProfile,
        factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        DiscoveryFanReference::try_compile(&profile.resolve_native_stages(factory))
    }

    fn supports_software_rpm_targets(&self) -> bool {
        true
    }

    fn try_read_software_factory_table(
        &mut self,
        wmi_mode: u8,
    ) -> Option<Result<FactoryFanTable, String>> {
        Some(self.try_read_live_factory_table(wmi_mode, 0))
    }

    fn check_software_table_ownership(&mut self) -> bool {
        self.controller.check_ownership()
    }

    fn try_apply_software_rpm_targets(
        &mut self,
        _wmi_mode: u8,
        cpu_rpm: i32,
        gpu_rpm: i32,
        _stage: usize,
        _preserve_cooling_demand: bool,
        factory: &FactoryFanTable,
    ) -> Result<Option<Vec<u8>>, String> {
        DiscoveryFanReference::build_software_targets(factory, cpu_rpm, gpu_rpm).map(Some)
    }

    fn verify_owned_table_after_resume(
        &mut self,
        _wmi_mode: u8,
        _variant_bit: i32,
        _expected_owned_table132: &[u8],
    ) -> bool {
        false
    }
}

/// Strictly lazy live Etron (`PH16-72 eTron_RTX ZGWB-E EC 1.05`) adapter supporting both
/// native 12x10 EC XRAM (`0x0800..0x0877`) Software/Firmware tables (copied from ROM `0x1013C`
/// by loader `0x10AE5`) and `EFN1`/`EFN2` headroom boost bytes.
/// Performs ZERO hardware I/O on construction.
pub struct LiveEtronFanAdapter {
    identity: FanReferenceIdentity,
    get_driver: DriverResolver,
    try_get_power_mode: PowerModeReader,
    state: Mutex<EtronAdapterState>,
}

#[derive(Debug, Clone)]
struct EtronOwnedTable {
    mode: u8,
    group: i32,
    fanm: u8,
    slot: u8,
    baseline: Vec<u8>,
    expected: Vec<u8>,
}

#[derive(Debug, Default)]
struct EtronAdapterState {
    qualified_driver_ptr: usize,
    qualified_group: Option<i32>,
    active_mode: Option<u8>,
    owned: Option<EtronOwnedTable>,
}

struct EtronDriverMem<'a>(&'a DriverBackend);

impl DiagPhysMemAccess for EtronDriverMem<'_> {
    fn read_physical_byte(&self, address: u64) -> Option<u8> {
        DriverPhysMemAccess::read_physical_byte(self.0, address)
    }
}

impl fmt::Debug for LiveEtronFanAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveEtronFanAdapter")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl LiveEtronFanAdapter {
    pub fn new(
        identity: FanReferenceIdentity,
        get_driver: DriverResolver,
        try_get_power_mode: PowerModeReader,
    ) -> Self {
        Self {
            identity,
            get_driver,
            try_get_power_mode,
            state: Mutex::new(EtronAdapterState::default()),
        }
    }

    pub fn is_available(&self) -> bool {
        let Some(driver) = (self.get_driver)().filter(|d| d.is_initialized()) else {
            return false;
        };
        let ptr = Arc::as_ptr(&driver) as usize;
        try_lock_unpoisoned(&self.state)
            .is_some_and(|st| st.qualified_group.is_some() && st.qualified_driver_ptr == ptr)
    }

    pub fn invalidate(&self) {
        if let Some(mut st) = try_lock_unpoisoned(&self.state) {
            st.active_mode = None;
        }
    }

    fn read_snapshot_checked(
        &self,
        driver: &DriverBackend,
        mode: u8,
    ) -> Result<(i32, u8, u8, Vec<u8>), String> {
        let mut last_err = String::new();
        let mut snap = None;
        for _attempt in 0..3 {
            let mut fatal_err: Option<String> = None;
            let res = QuantaEcSnapshotReader::try_read_coherent_snapshot(
                || {
                    let current = (self.try_get_power_mode)()
                        .ok_or_else(|| "Active WMI power mode unavailable.".to_string())?;
                    if current != mode {
                        let msg = "Active WMI power mode changed during ZGWB-E read.".to_string();
                        fatal_err = Some(msg.clone());
                        return Err(msg);
                    }
                    let selector = read_it5570_xram_byte(driver, VARIANT_SELECTOR_ADDR)?;
                    let fanm = read_it5570_xram_byte(driver, FANM_ADDR)?;
                    let slot = read_it5570_xram_byte(driver, LOADED_SLOT_ADDR)?;
                    Ok((selector, fanm, slot))
                },
                |len| {
                    let mut buf = vec![0u8; len];
                    read_it5570_xram_bytes(driver, QUANTA_TABLE_BASE, &mut buf)?;
                    Ok(buf)
                },
                EtronFanReference::TABLE_LENGTH,
            );
            match res {
                Ok(ok) => {
                    snap = Some(ok);
                    break;
                }
                Err(_) if fatal_err.is_some() => {
                    return Err(fatal_err.unwrap_or_default());
                }
                Err(e) => last_err = e,
            }
        }
        let (selectors, bytes) = snap.ok_or_else(|| {
            if last_err.is_empty() {
                "ZGWB-E EC snapshot did not stabilize during coherent capture.".to_string()
            } else {
                last_err
            }
        })?;
        let (selector, fanm, slot) = selectors;
        let group = i32::from(selector & 3);
        if QuantaFanSlotMapping::balanced_first().slot_for_mode(mode) != Some(fanm)
            || slot != (group as u8) * 5 + fanm
        {
            return Err("ZGWB-E selector/FANM/slot mismatch.".to_string());
        }
        Ok((group, fanm, slot, bytes))
    }

    fn verify_driver_ready(&self) -> Result<Arc<DriverBackend>, String> {
        if !EtronFanReference::matches(Some(&self.identity)) {
            return Err("ZGWB-E identity, ERAM or active factory slot unverified.".to_string());
        }
        let driver = (self.get_driver)()
            .filter(|d| d.is_initialized())
            .ok_or_else(|| "Driver not initialized.".to_string())?;
        if driver
            .try_read_ite_ec_chip_id()
            .is_none_or(|info| info.chip_id != EXPECTED_ITE_CHIP_ID)
        {
            return Err("Expected ITE IT5570 EC chip ID for ZGWB-E.".to_string());
        }
        if !has_predator_signature_for_telemetry(&EtronDriverMem(driver.as_ref()), ERAM_PHN16_71_BASE)
        {
            return Err("ZGWB-E ERAM signature at 0xFE708400 unverified.".to_string());
        }
        Ok(driver)
    }

    fn read_factory(&self, driver: &DriverBackend, mode: u8) -> Result<i32, String> {
        let (group, fanm, slot, bytes) = self.read_snapshot_checked(driver, mode)?;
        if !EtronFanReference::matches_factory(mode, group, fanm, slot, &bytes) {
            return Err("ZGWB-E factory slot verification failed.".to_string());
        }
        Ok(group)
    }

    fn rollback_bytes(driver: &DriverBackend, current: &[u8], baseline: &[u8]) -> bool {
        let mut ok = true;
        for (i, (&cur, &orig)) in current.iter().zip(baseline.iter()).enumerate() {
            if cur != orig
                && driver
                    .try_write_ite_ec_xram_bytes(
                        QUANTA_TABLE_BASE.wrapping_add(i as u16),
                        &[orig],
                        Some(EXPECTED_ITE_CHIP_ID),
                    )
                    .is_err()
            {
                ok = false;
            }
        }
        if !ok {
            return false;
        }
        let mut rb = vec![0u8; baseline.len()];
        read_it5570_xram_bytes(driver, QUANTA_TABLE_BASE, &mut rb).is_ok() && rb == baseline
    }

    /// Strictly read-only qualification verifying identity, ITE IT5570 chip ID, verified
    /// `0xFE708500` ERAM Predator signature, active WMI mode, and coherent factory slot bytes.
    pub fn try_qualify(&self) -> Result<i32, String> {
        let mut st = try_lock_unpoisoned(&self.state)
            .ok_or_else(|| "ZGWB-E adapter lock busy.".to_string())?;
        st.qualified_driver_ptr = 0;
        st.qualified_group = None;
        st.active_mode = None;

        if !EtronFanReference::matches(Some(&self.identity)) {
            return Err("ZGWB-E identity, ERAM or active factory slot unverified.".to_string());
        }
        let driver = (self.get_driver)()
            .filter(|d| d.is_initialized())
            .ok_or_else(|| "Driver not initialized.".to_string())?;
        if driver
            .try_read_ite_ec_chip_id()
            .is_none_or(|info| info.chip_id != EXPECTED_ITE_CHIP_ID)
        {
            return Err("Expected ITE IT5570 EC chip ID for ZGWB-E.".to_string());
        }
        if !has_predator_signature_for_telemetry(&EtronDriverMem(driver.as_ref()), ERAM_PHN16_71_BASE)
        {
            return Err("ZGWB-E ERAM signature at 0xFE708400 unverified.".to_string());
        }
        let mode = (self.try_get_power_mode)()
            .ok_or_else(|| "Active WMI power mode unavailable.".to_string())?;
        let group = self.read_factory(driver.as_ref(), mode)?;
        st.qualified_driver_ptr = Arc::as_ptr(&driver) as usize;
        st.qualified_group = Some(group);
        Ok(group)
    }

    /// Updates `EFN1`/`EFN2` headroom boost bytes after verifying Custom ownership and
    /// active factory slot coherence. Invalidates cached Custom state on any failure.
    pub fn try_set_boost(
        &self,
        memory: &mut dyn CorePhysMemAccess,
        wmi: &mut dyn DirectEcBoostWmiAdapter,
        mode: u8,
        group: i32,
        cpu: u8,
        gpu: u8,
    ) -> bool {
        let Some(driver) = (self.get_driver)().filter(|d| d.is_initialized()) else {
            return false;
        };
        let ptr = Arc::as_ptr(&driver) as usize;
        let Some(mut st) = try_lock_unpoisoned(&self.state) else {
            return false;
        };
        if st.qualified_group != Some(group) || st.qualified_driver_ptr != ptr {
            return false;
        }
        let Some(fanm) = QuantaFanSlotMapping::balanced_first().slot_for_mode(mode) else {
            return false;
        };
        if st.active_mode != Some(mode) || wmi.last_custom_speeds().is_none() {
            st.active_mode = None;
            if self.read_factory(driver.as_ref(), mode).ok() != Some(group)
                || !wmi.ensure_custom_fan_behavior()
            {
                return false;
            }
        }
        if !EtronFanAdapter::try_update_boost(memory, group, fanm, cpu, gpu) {
            st.active_mode = None;
            wmi.invalidate_fan_targets();
            return false;
        }
        st.active_mode = Some(mode);
        wmi.note_direct_fan_speeds(cpu, gpu);
        true
    }
}

impl FanHardwareAdapter for LiveEtronFanAdapter {
    fn family(&self) -> FanFamilyId {
        FanFamilyId::Etron
    }

    fn has_owned_table(&self) -> bool {
        try_lock_unpoisoned(&self.state).is_some_and(|st| st.owned.is_some())
    }

    fn requires_resume_ownership_proof(&self) -> bool {
        false
    }

    fn try_read_cooling_variant(&self) -> Option<i32> {
        self.try_qualify().ok()
    }

    fn try_read_live_factory_table(
        &mut self,
        wmi_mode: u8,
        variant_bit: i32,
    ) -> Result<FactoryFanTable, String> {
        let driver = self.verify_driver_ready()?;
        let (group, fanm, slot, bytes) = self.read_snapshot_checked(driver.as_ref(), wmi_mode)?;
        let owned_ok = try_lock_unpoisoned(&self.state).is_some_and(|st| {
            st.owned.as_ref().is_some_and(|o| {
                o.mode == wmi_mode && o.group == group && o.fanm == fanm && o.slot == slot && o.expected == bytes
            })
        });
        if !owned_ok && !EtronFanReference::matches_factory(wmi_mode, group, fanm, slot, &bytes) {
            return Err("ZGWB-E factory slot verification failed.".to_string());
        }
        if group != variant_bit {
            return Err("ZGWB-E cooling group changed.".to_string());
        }
        EtronFanReference::get_factory_table(wmi_mode, variant_bit)
            .ok_or_else(|| "ZGWB-E factory table unverified.".to_string())
    }

    fn try_verify_factory_table(&mut self, wmi_mode: u8, variant_bit: i32) -> Result<(), String> {
        if self.has_owned_table() {
            return Err("ZGWB-E table currently owned.".to_string());
        }
        let driver = self.verify_driver_ready()?;
        let current = self.read_factory(driver.as_ref(), wmi_mode)?;
        if current != variant_bit {
            return Err("ZGWB-E cooling group changed.".to_string());
        }
        Ok(())
    }

    fn try_apply_table(&mut self, wmi_mode: u8, table132: &[u8]) -> Result<(), String> {
        let body = if table132.len() == SNAPSHOT_SIZE_BYTES {
            &table132[..EtronFanReference::TABLE_LENGTH]
        } else {
            table132
        };
        if !EtronFanReference::is_valid_candidate(body) {
            return Err("Invalid ZGWB-E 12x10 native table candidate.".to_string());
        }
        let driver = self.verify_driver_ready()?;
        let (group, fanm, slot, live) = self.read_snapshot_checked(driver.as_ref(), wmi_mode)?;
        let baseline = {
            let st = try_lock_unpoisoned(&self.state)
                .ok_or_else(|| "ZGWB-E adapter lock busy.".to_string())?;
            if let Some(owned) = st.owned.as_ref()
                && owned.mode == wmi_mode
                && owned.group == group
                && owned.fanm == fanm
                && owned.slot == slot
                && owned.expected == live
            {
                owned.baseline.clone()
            } else if EtronFanReference::matches_factory(wmi_mode, group, fanm, slot, &live) {
                live.clone()
            } else {
                return Err("ZGWB-E live XRAM table does not match factory or owned state.".to_string());
            }
        };

        let mut staged = live.clone();
        for (i, &target_byte) in body.iter().enumerate() {
            if staged[i] == target_byte {
                continue;
            }
            let addr = QUANTA_TABLE_BASE.wrapping_add(i as u16);
            if let Err(err) = driver.try_write_ite_ec_xram_bytes(addr, &[target_byte], Some(EXPECTED_ITE_CHIP_ID)) {
                let _ = Self::rollback_bytes(driver.as_ref(), &staged, &baseline);
                return Err(format!("ZGWB-E XRAM write failed at 0x{addr:04X}: {err}"));
            }
            staged[i] = target_byte;
        }
        let (_, _, _, readback) = match self.read_snapshot_checked(driver.as_ref(), wmi_mode) {
            Ok(snap) => snap,
            Err(err) => {
                let _ = Self::rollback_bytes(driver.as_ref(), &staged, &baseline);
                return Err(format!("ZGWB-E post-write readback failed: {err}"));
            }
        };
        if readback != body {
            let restored = Self::rollback_bytes(driver.as_ref(), &readback, &baseline);
            return Err(if restored {
                "ZGWB-E post-write readback mismatch; factory table restored.".to_string()
            } else {
                "ZGWB-E post-write readback mismatch; rollback unconfirmed.".to_string()
            });
        }
        if let Some(mut st) = try_lock_unpoisoned(&self.state) {
            st.qualified_driver_ptr = Arc::as_ptr(&driver) as usize;
            st.qualified_group = Some(group);
            st.owned = Some(EtronOwnedTable {
                mode: wmi_mode,
                group,
                fanm,
                slot,
                baseline,
                expected: body.to_vec(),
            });
        }
        Ok(())
    }

    fn try_restore_factory_table(
        &mut self,
        wmi_mode: u8,
        variant_bit: i32,
    ) -> Result<(), String> {
        let owned = try_lock_unpoisoned(&self.state).and_then(|st| st.owned.clone());
        let Some(owned) = owned else {
            return self.try_verify_factory_table(wmi_mode, variant_bit);
        };
        let driver = self.verify_driver_ready()?;
        let live_mode = (self.try_get_power_mode)()
            .ok_or_else(|| "Active WMI power mode unavailable.".to_string())?;
        if live_mode != owned.mode {
            // Mode switched in firmware: verify the live slot already matches its
            // factory table before clearing stale ownership (zero EC writes).
            let (group, fanm, slot, current) = self.read_snapshot_checked(driver.as_ref(), live_mode)?;
            if !EtronFanReference::matches_factory(live_mode, group, fanm, slot, &current) {
                return Err("ZGWB-E mode changed and active table does not match factory.".to_string());
            }
            if let Some(mut st) = try_lock_unpoisoned(&self.state) {
                st.owned = None;
            }
            return Ok(());
        }
        let (_, _, _, current) = self.read_snapshot_checked(driver.as_ref(), owned.mode)?;
        if !Self::rollback_bytes(driver.as_ref(), &current, &owned.baseline) {
            return Err("ZGWB-E factory table restoration could not be verified.".to_string());
        }
        if let Some(mut st) = try_lock_unpoisoned(&self.state) {
            st.owned = None;
        }
        Ok(())
    }

    fn try_encode_firmware_profile(
        &self,
        profile: &FanCurveProfile,
        factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        EtronFanReference::try_compile(&profile.resolve_native_stages(factory))
    }

    fn supports_software_rpm_targets(&self) -> bool {
        true
    }

    fn try_read_software_factory_table(
        &mut self,
        wmi_mode: u8,
    ) -> Option<Result<FactoryFanTable, String>> {
        let group = try_lock_unpoisoned(&self.state)?.qualified_group.unwrap_or(0);
        Some(self.try_read_live_factory_table(wmi_mode, group))
    }

    fn check_software_table_ownership(&mut self) -> bool {
        let Some(owned) = try_lock_unpoisoned(&self.state).and_then(|st| st.owned.clone()) else {
            return false;
        };
        let Ok(driver) = self.verify_driver_ready() else {
            return false;
        };
        self.read_snapshot_checked(driver.as_ref(), owned.mode)
            .is_ok_and(|(group, fanm, slot, bytes)| {
                group == owned.group && fanm == owned.fanm && slot == owned.slot && bytes == owned.expected
            })
    }

    fn try_apply_software_rpm_targets(
        &mut self,
        _wmi_mode: u8,
        cpu_rpm: i32,
        gpu_rpm: i32,
        _stage: usize,
        _preserve_cooling_demand: bool,
        factory: &FactoryFanTable,
    ) -> Result<Option<Vec<u8>>, String> {
        EtronFanReference::build_software_targets(factory, cpu_rpm, gpu_rpm).map(Some)
    }

    fn verify_owned_table_after_resume(
        &mut self,
        wmi_mode: u8,
        variant_bit: i32,
        expected_table132: &[u8],
    ) -> bool {
        let body = if expected_table132.len() == SNAPSHOT_SIZE_BYTES {
            &expected_table132[..EtronFanReference::TABLE_LENGTH]
        } else {
            expected_table132
        };
        let Ok(driver) = self.verify_driver_ready() else {
            return false;
        };
        self.read_snapshot_checked(driver.as_ref(), wmi_mode)
            .is_ok_and(|(group, _, _, bytes)| group == variant_bit && bytes == body)
    }
}

/// Constructs a strictly lazy [`LiveEtronFanAdapter`] for verified `Etron` hardware.
/// Native table writes remain strictly refused by [`build_production_fan_adapter`].
pub fn build_production_etron_fan_adapter(
    hw_profile: &FanHardwareProfile,
    identity: FanReferenceIdentity,
    get_driver: DriverResolver,
    try_get_power_mode: PowerModeReader,
) -> Option<LiveEtronFanAdapter> {
    if hw_profile.family != FanFamilyId::Etron || !EtronFanReference::matches(Some(&identity)) {
        return None;
    }
    Some(LiveEtronFanAdapter::new(
        identity,
        get_driver,
        try_get_power_mode,
    ))
}

/// Strictly lazy production [`FanHardwareAdapter`] factory routing every live-qualified
/// [`FanHardwareProfile`] family (`Neo16S`, `Macan`, `Compass`, `Zpc`/`Zpd`, `Discovery`).
///
/// Enforces `hw_profile.layout.is_live_write_supported()`, `capabilities.firmware_table_supported`,
/// and exact identity matching: returns `None` for Etron, Compal, WMI-only, static-only, or
/// unqualified profiles. Performs ZERO hardware I/O, ZERO driver opens, and ZERO WMI calls on
/// construction.
pub fn build_production_fan_adapter(
    hw_profile: &FanHardwareProfile,
    identity: FanReferenceIdentity,
    deps: ProductionFanAdapterDeps,
) -> Option<Box<dyn FanHardwareAdapter>> {
    if !hw_profile.layout.is_live_write_supported()
        || !hw_profile.capabilities.firmware_table_supported
        || !hw_profile.matches(Some(&identity))
    {
        return None;
    }

    match hw_profile.family {
        FanFamilyId::Neo16S | FanFamilyId::Macan => LiveNeo16SMacanFanAdapter::new(
            hw_profile.family,
            identity,
            deps.get_driver,
            deps.try_get_power_mode,
        )
        .ok()
        .map(|a| Box::new(a) as Box<dyn FanHardwareAdapter>),
        FanFamilyId::Compass => Some(Box::new(
            LiveCompassFanAdapter::new(identity, deps.get_driver, deps.try_get_power_mode)
                .with_both_fans_auto_reader(deps.read_both_fans_auto),
        )),
        FanFamilyId::Zpc => Some(Box::new(LiveZpcFanAdapter::new(
            identity,
            deps.get_driver,
            deps.try_get_power_mode,
            deps.read_both_fans_auto,
            deps.power_source_reader,
        ))),
        FanFamilyId::Discovery => Some(Box::new(LiveDiscoveryFanAdapter::new(
            identity,
            deps.get_driver,
            deps.try_get_power_mode,
            deps.read_both_fans_auto,
        ))),
        FanFamilyId::Etron => Some(Box::new(LiveEtronFanAdapter::new(
            identity,
            deps.get_driver,
            deps.try_get_power_mode,
        ))),
        FanFamilyId::Compal => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    use preysense_contracts::FakeClock;
    use preysense_contracts::{
        CommandOutcome, HardwareBackend, PowerMode, RequestId, StateGeneration, TransportDomain,
    };
    use preysense_driver::driver_abi::{
        DEFAULT_SERVICE_NAME, DriverError, FakeDriverDeviceOps, IOCTL_PHYS_READ, IOCTL_PHYS_WRITE,
    };
    use preysense_gpu::nvpcf::{PcfBank0Summary, PcfBank3Summary};
    use preysense_gpu::power_gate::{FakePowerStateProvider, POWER_DEVICE_D2};
    use preysense_lighting::devices::PhysicalMemoryByteAccess as LightingPhysMem;
    use preysense_platform::wmi::{WmiError, WmiObject, WmiSession, WmiValue};

    use crate::fans::registry::FanHardwareProfileRegistry;
    use crate::fans::types::{NativeFanTableLayout, NativeWriteCapability};
    use crate::hardware_runtime::{
        HardwareRuntimeConfig, ProductionHardwareBackend, RuntimeSubsystems,
        open_production_runtime_lazy,
    };

    fn make_temp_dir(tag: &str) -> PathBuf {
        let seq = RECOVERY_ARCHIVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "preysense_prod_adapters_{tag}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seed_xram_slice(ops: &mut FakeDriverDeviceOps, base: u16, bytes: &[u8]) {
        for (i, &b) in bytes.iter().enumerate() {
            ops.ec_xram.insert(base.wrapping_add(i as u16), b);
        }
    }

    fn read_xram_slice(ops: &FakeDriverDeviceOps, base: u16, len: usize) -> Vec<u8> {
        (0..len)
            .map(|i| {
                ops.ec_xram
                    .get(&base.wrapping_add(i as u16))
                    .copied()
                    .unwrap_or(0)
            })
            .collect()
    }

    /// Driver device wrapper that can inject an I/O failure on the N-th EC2I XRAM byte write
    /// (D2DAT `0x12` write on port `0x2F`) for deterministic partial-write rollback tests.
    #[derive(Debug)]
    struct FaultyXramOps {
        inner: FakeDriverDeviceOps,
        fail_on_xram_write: Option<usize>,
        xram_writes: usize,
        last_sio_idx: u8,
        last_d2adr: u8,
    }

    impl FaultyXramOps {
        fn new(inner: FakeDriverDeviceOps) -> Self {
            Self {
                inner,
                fail_on_xram_write: None,
                xram_writes: 0,
                last_sio_idx: 0,
                last_d2adr: 0,
            }
        }
    }

    impl DriverDeviceOps for FaultyXramOps {
        fn is_open(&self) -> bool {
            self.inner.is_open()
        }
        fn open_device(&mut self, device_path: &str) -> Result<(), DriverError> {
            self.inner.open_device(device_path)
        }
        fn close_device(&mut self) {
            self.inner.close_device();
        }
        fn device_io_control(
            &mut self,
            ioctl_code: u32,
            in_buffer: &[u8],
            out_buffer: &mut [u8],
        ) -> Result<u32, DriverError> {
            if ioctl_code == IOCTL_PORT_WRITE && in_buffer.len() == 5 {
                let port = u16::from_le_bytes([in_buffer[0], in_buffer[1]]);
                let data = in_buffer[4];
                if port == 0x2E {
                    self.last_sio_idx = data;
                } else if port == 0x2F {
                    if self.last_sio_idx == 0x2E {
                        self.last_d2adr = data;
                    } else if self.last_sio_idx == 0x2F && self.last_d2adr == 0x12 {
                        self.xram_writes += 1;
                        if self.fail_on_xram_write == Some(self.xram_writes) {
                            // Fail once so subsequent rollback writes can succeed and verify.
                            self.fail_on_xram_write = None;
                            return Err(DriverError::Io("injected XRAM write failure".into()));
                        }
                    }
                }
            }
            self.inner
                .device_io_control(ioctl_code, in_buffer, out_buffer)
        }
        fn service_exists(&self, s: &str) -> bool {
            self.inner.service_exists(s)
        }
        fn is_service_running(&self, s: &str) -> (bool, Option<String>) {
            self.inner.is_service_running(s)
        }
        fn try_create_service(&mut self, s: &str, d: &str, b: &str) -> Result<(), String> {
            self.inner.try_create_service(s, d, b)
        }
        fn try_start_service(&mut self, s: &str) -> Result<(), String> {
            self.inner.try_start_service(s)
        }
        fn try_stop_service(&mut self, s: &str) -> Result<(), String> {
            self.inner.try_stop_service(s)
        }
        fn try_delete_service(&mut self, s: &str) -> Result<(), String> {
            self.inner.try_delete_service(s)
        }
        fn query_service_binary_path(&self, s: &str) -> Option<String> {
            self.inner.query_service_binary_path(s)
        }
    }

    #[derive(Debug)]
    struct FakeNvpcfOps {
        elevated: AtomicBool,
        nvml_calls: AtomicUsize,
        probe_calls: AtomicUsize,
        set_calls: AtomicUsize,
        clear_calls: AtomicUsize,
        sleep_set_calls: AtomicUsize,
        sleep_clear_calls: AtomicUsize,
        pcf_override_mw: Mutex<Option<u32>>,
        pcf_init_status: Mutex<Option<i32>>,
        has_set_interface: AtomicBool,
    }

    impl FakeNvpcfOps {
        fn new(initial_mw: Option<u32>) -> Self {
            Self {
                elevated: AtomicBool::new(true),
                nvml_calls: AtomicUsize::new(0),
                probe_calls: AtomicUsize::new(0),
                set_calls: AtomicUsize::new(0),
                clear_calls: AtomicUsize::new(0),
                sleep_set_calls: AtomicUsize::new(0),
                sleep_clear_calls: AtomicUsize::new(0),
                pcf_override_mw: Mutex::new(initial_mw),
                pcf_init_status: Mutex::new(None),
                has_set_interface: AtomicBool::new(true),
            }
        }

        fn total_calls(&self) -> usize {
            self.nvml_calls.load(Ordering::SeqCst)
                + self.probe_calls.load(Ordering::SeqCst)
                + self.set_calls.load(Ordering::SeqCst)
                + self.clear_calls.load(Ordering::SeqCst)
                + self.sleep_set_calls.load(Ordering::SeqCst)
                + self.sleep_clear_calls.load(Ordering::SeqCst)
        }
    }

    impl NvpcfSessionOps for FakeNvpcfOps {
        fn is_elevated(&self) -> bool {
            self.elevated.load(Ordering::SeqCst)
        }

        fn query_nvml_adapter(
            &self,
            physical: &WindowsAdapterInfo,
            _all_physical: &[AdapterIdentity],
        ) -> Result<NvmlAdapterSnapshot, String> {
            self.nvml_calls.fetch_add(1, Ordering::SeqCst);
            Ok(NvmlAdapterSnapshot {
                physical: physical.identity.clone(),
                binding_readable: true,
                binding_reason: "Unique physical adapter association. Runtime identity bound."
                    .to_string(),
                name: physical.name.clone(),
                driver: "621.47".to_string(),
                vbios: "95.07.12".to_string(),
                draw_watts: Some(42.5),
                enforced_watts: Some(115.0),
                default_watts: Some(115.0),
                minimum_watts: Some(5.0),
                maximum_watts: Some(140.0),
                temperature: Some(54.0),
                field_average_watts: Some(42.5),
                field_average_status: Some(0),
                field_instant_watts: Some(43.0),
                field_min_watts: Some(5.0),
                field_min_status: Some(0),
                field_max_watts: Some(140.0),
                field_max_status: Some(0),
                field_default_watts: Some(115.0),
                field_default_status: Some(0),
                field_current_watts: Some(115.0),
                field_current_status: Some(0),
            })
        }

        fn probe_pcf_and_rm(
            &self,
            _bdf: &str,
            _driver_binding: &str,
        ) -> Result<PcfSessionProbe, String> {
            self.probe_calls.fetch_add(1, Ordering::SeqCst);
            let b5 = *self.pcf_override_mw.lock().unwrap();
            let init_rc = *self.pcf_init_status.lock().unwrap();
            Ok(PcfSessionProbe {
                pcf: PcfTelemetryReadout {
                    available: b5.is_some(),
                    bank0_status: Some(0),
                    bank5_status: Some(if b5.is_some() { 0 } else { -1 }),
                    bank3_status: Some(0),
                    bank0: Some(PcfBank0Summary {
                        total_mw: 140_000,
                        default_mw: 115_000,
                        min_mw: 5_000,
                        target_mw: 125_000,
                        runtime_override_mw: b5.unwrap_or(0),
                    }),
                    bank3: Some(PcfBank3Summary {
                        signed_tgpa_mw: 0,
                        signed_tppa_mw: 25_000,
                        signed_maga_mw: 10_000,
                        signed_miga_mw: -110_000,
                    }),
                    bank5_override_mw: b5,
                    details: "fake pcf probe".to_string(),
                    bank6_override_mw: None,
                    bank7_override_mw: None,
                    unoverridden_bank0: Some(PcfBank0Summary {
                        total_mw: 140_000,
                        default_mw: 115_000,
                        min_mw: 5_000,
                        target_mw: 125_000,
                        runtime_override_mw: 0,
                    }),
                    initialization_status: init_rc,
                },
                has_pcf_set_interface: self.has_set_interface.load(Ordering::SeqCst),
                raw_f7: Some(115_000),
                raw_f8: Some(u32::MAX),
                raw_fe: Some(u32::MAX),
                rm_failure: None,
            })
        }

        fn write_pcf_bank5(
            &self,
            _bdf: &str,
            _driver_binding: &str,
            expected_mw: u32,
            target_mw: Option<u32>,
        ) -> Result<(), String> {
            let mut current = self.pcf_override_mw.lock().unwrap();
            if *current != Some(expected_mw) {
                return Err("Bank 5 override changed.".into());
            }
            if target_mw.is_some() {
                self.set_calls.fetch_add(1, Ordering::SeqCst);
            } else {
                self.clear_calls.fetch_add(1, Ordering::SeqCst);
            }
            *current = Some(target_mw.unwrap_or(0));
            Ok(())
        }

        fn set_pcf_bank5_sleep_safe(&self, target_mw: u32) -> Result<(), String> {
            self.sleep_set_calls.fetch_add(1, Ordering::SeqCst);
            *self.pcf_override_mw.lock().unwrap() = Some(target_mw);
            Ok(())
        }

        fn clear_pcf_bank5_sleep_safe(&self) -> Result<(), String> {
            self.sleep_clear_calls.fetch_add(1, Ordering::SeqCst);
            *self.pcf_override_mw.lock().unwrap() = Some(0);
            Ok(())
        }
    }

    fn sample_windows_adapter(power_state: Option<i32>) -> WindowsAdapterInfo {
        WindowsAdapterInfo {
            identity: AdapterIdentity {
                instance_hash: "GPU_HASH_0".to_string(),
                bdf: "00000000:01:00.0".to_string(),
                device: "2860".to_string(),
                subsystem: Some("10251789".to_string()),
                uuid_hash: None,
                pnp_instance_id: Some(r"PCI\VEN_10DE&DEV_2860&SUBSYS_10251789".to_string()),
                driver_binding: Some("nvlddmkm".to_string()),
            },
            name: "NVIDIA GeForce RTX Laptop".to_string(),
            power_state,
        }
    }

    struct SimpleFakeWmi {
        mode: u8,
        both_auto: bool,
        custom_behavior_calls: Arc<AtomicUsize>,
        total_calls: Arc<AtomicUsize>,
    }

    impl SimpleFakeWmi {
        fn new(mode: u8) -> Self {
            Self {
                mode,
                both_auto: true,
                custom_behavior_calls: Arc::new(AtomicUsize::new(0)),
                total_calls: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    impl WmiSession for SimpleFakeWmi {
        fn namespace(&self) -> &str {
            r"root\wmi"
        }
        fn get_object(&mut self, path: &str) -> Result<WmiObject, WmiError> {
            self.total_calls.fetch_add(1, Ordering::SeqCst);
            Err(WmiError::NotFound(path.to_string()))
        }
        fn exec_query(&mut self, _wql: &str) -> Result<Vec<WmiObject>, WmiError> {
            self.total_calls.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        }
        fn exec_method(
            &mut self,
            _path: &str,
            method: &str,
            inputs: &[(&str, WmiValue)],
        ) -> Result<WmiObject, WmiError> {
            self.total_calls.fetch_add(1, Ordering::SeqCst);
            let arg = inputs
                .first()
                .and_then(|(_, v)| v.as_u64())
                .unwrap_or_default();
            let mut obj = WmiObject::default();
            let out = match method {
                "GetGamingMiscSetting" if arg == WMI_MISC_POWER_MODE => u64::from(self.mode) << 8,
                "GetGamingFanBehavior" if arg == WMI_GET_FAN_BEHAVIOR_CPU => {
                    if self.both_auto {
                        1u64 << 8
                    } else {
                        3u64 << 8
                    }
                }
                "GetGamingFanBehavior" if arg == WMI_GET_FAN_BEHAVIOR_GPU => {
                    if self.both_auto {
                        1u64 << 14
                    } else {
                        3u64 << 14
                    }
                }
                "SetGamingFanBehavior" => {
                    if arg == WMI_FAN_BEHAVIOR_CUSTOM {
                        self.custom_behavior_calls.fetch_add(1, Ordering::SeqCst);
                    }
                    0
                }
                _ => 0,
            };
            obj.properties.insert("gmOutput".into(), WmiValue::U64(out));
            Ok(obj)
        }
    }

    #[test]
    fn nvml_pci_info_raw_matches_exact_68_byte_abi() {
        assert_eq!(std::mem::size_of::<NvmlPciInfoRaw>(), 68);
        assert_eq!(std::mem::offset_of!(NvmlPciInfoRaw, domain), 16);
        assert_eq!(std::mem::offset_of!(NvmlPciInfoRaw, bus), 20);
        assert_eq!(std::mem::offset_of!(NvmlPciInfoRaw, pci_device_id), 28);
        assert_eq!(std::mem::offset_of!(NvmlPciInfoRaw, pci_sub_system_id), 32);
        assert_eq!(std::mem::offset_of!(NvmlPciInfoRaw, bus_id), 36);
    }

    #[test]
    fn zero_hardware_io_at_construction_for_all_production_adapters() {
        let clock = Arc::new(FakeClock::new(1_000, 0));
        let power_provider = Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        )));
        let gate = Arc::new(PowerGate::new(SharedPowerStateProvider(
            power_provider.clone(),
        )));

        // 1. GPU power cap factory + invocation perform zero probes/wakes/SCM queries.
        let factory = build_production_gpu_power_cap_factory(gate.clone(), clock.clone());
        let cap = factory().expect("lazy GpuPowerCap creation");
        assert!(cap.qualified_context().is_none());
        assert_eq!(power_provider.state.lock().unwrap().query_count, 0);

        // 2. DriverPhysicalMemoryAccess performs zero resolver/driver calls on construction.
        let resolver_calls = Arc::new(AtomicUsize::new(0));
        let rc = resolver_calls.clone();
        let mem = DriverPhysicalMemoryAccess::new(move || {
            rc.fetch_add(1, Ordering::SeqCst);
            None
        });
        assert_eq!(resolver_calls.load(Ordering::SeqCst), 0);
        assert_eq!(mem.read_physical_byte(0xFE0B_0803), None);
        assert!(!mem.write_physical_byte(0xFE0B_0803, 0x10));
        assert_eq!(resolver_calls.load(Ordering::SeqCst), 2);

        // 3. All live fan adapters + WmiDirectEcBoostAdapter perform zero driver/WMI/power calls on construction.
        let drv_calls = Arc::new(AtomicUsize::new(0));
        let wmi_calls = Arc::new(AtomicUsize::new(0));
        let pwr_calls = Arc::new(AtomicUsize::new(0));
        let invoker: GamingWmiInvoker = {
            let w = wmi_calls.clone();
            Arc::new(move |_m, _a| {
                w.fetch_add(1, Ordering::SeqCst);
                None
            })
        };

        let qualified_cases = [
            FanReferenceIdentity::new("Predator PHN16S-71", None, Some("1.08"), None),
            FanReferenceIdentity::new(
                "Predator PHN16-73",
                Some("V1.28"),
                Some("1.08"),
                Some("Macan_ARX"),
            ),
            FanReferenceIdentity::new("Predator PHN16-71", None, Some("1.05"), None),
            FanReferenceIdentity::new(
                "Predator PH16-73",
                Some("V1.53"),
                Some("1.05"),
                Some("Emira_ARX"),
            ),
            FanReferenceIdentity::new(
                "Predator PH18-73",
                Some("V1.54"),
                Some("1.09"),
                Some("Vantage_ARX"),
            ),
            FanReferenceIdentity::new(
                "Predator PH16-71",
                None,
                Some("1.06"),
                Some("Discovery_RTX"),
            ),
        ];

        for id in qualified_cases {
            let profile = FanHardwareProfileRegistry::try_resolve(Some(&id)).unwrap();
            let d = drv_calls.clone();
            let p = pwr_calls.clone();
            let adapter = build_production_fan_adapter(
                &profile,
                id.clone(),
                ProductionFanAdapterDeps {
                    get_driver: Arc::new(move || {
                        d.fetch_add(1, Ordering::SeqCst);
                        None
                    }),
                    try_get_power_mode: power_mode_reader_from_wmi(Arc::clone(&invoker)),
                    read_both_fans_auto: both_fans_auto_reader_from_wmi(Arc::clone(&invoker)),
                    power_source_reader: Arc::new(move || {
                        p.fetch_add(1, Ordering::SeqCst);
                        PowerSourceKind::Ac
                    }),
                },
            );
            assert!(
                adapter.is_some(),
                "expected adapter for {}",
                profile.profile_id
            );
            let _boost = build_production_direct_ec_wmi_adapter(&profile, id, Arc::clone(&invoker));
        }

        assert_eq!(drv_calls.load(Ordering::SeqCst), 0);
        assert_eq!(wmi_calls.load(Ordering::SeqCst), 0);
        assert_eq!(pwr_calls.load(Ordering::SeqCst), 0);

        // 4. open_production_runtime_lazy wires gpu_power_cap_factory & lazy fan adapters with zero I/O.
        let mut cfg = HardwareRuntimeConfig::new("Predator PHN16S-71", clock);
        cfg.ec_version = Some("1.08".into());
        cfg.epo_config_path = None;
        let (mut rt, _rx) = open_production_runtime_lazy(cfg);
        assert!(
            rt.coordinator()
                .backend()
                .subsystems()
                .gpu_power_cap_factory
                .is_some()
        );
        assert!(
            rt.coordinator()
                .backend()
                .subsystems()
                .fan_adapter
                .is_some()
        );
        assert!(
            rt.coordinator()
                .backend()
                .subsystems()
                .direct_ec_wmi_adapter
                .is_some()
        );
        assert!(!rt.coordinator().backend().is_driver_initialized());
        assert!(rt.shutdown_and_restore().is_ok());
    }

    #[test]
    fn fan_adapter_factory_routes_all_qualified_families_and_refuses_unqualified_or_static() {
        let noop_invoker: GamingWmiInvoker = Arc::new(|_, _| None);
        let mk_deps = || ProductionFanAdapterDeps {
            get_driver: Arc::new(|| None),
            try_get_power_mode: power_mode_reader_from_wmi(Arc::clone(&noop_invoker)),
            read_both_fans_auto: both_fans_auto_reader_from_wmi(Arc::clone(&noop_invoker)),
            power_source_reader: Arc::new(|| PowerSourceKind::Ac),
        };

        // Qualified families route to their exact family IDs.
        let qualified = [
            (
                FanReferenceIdentity::new("Predator PHN16S-71", None, Some("1.08"), None),
                FanFamilyId::Neo16S,
                true,
                true,
            ),
            (
                FanReferenceIdentity::new(
                    "Predator PHN16-73",
                    Some("V1.28"),
                    Some("1.08"),
                    Some("Macan_ARX"),
                ),
                FanFamilyId::Macan,
                true,
                true,
            ),
            (
                FanReferenceIdentity::new("Predator PHN16-71", None, Some("1.05"), None),
                FanFamilyId::Compass,
                false,
                false,
            ),
            (
                FanReferenceIdentity::new(
                    "Predator PH16-73",
                    Some("V1.53"),
                    Some("1.05"),
                    Some("Emira_ARX"),
                ),
                FanFamilyId::Zpc,
                false,
                true,
            ),
            (
                FanReferenceIdentity::new(
                    "Predator PH18-73",
                    Some("V1.54"),
                    Some("1.09"),
                    Some("Vantage_ARX"),
                ),
                FanFamilyId::Zpc,
                false,
                true,
            ),
            (
                FanReferenceIdentity::new(
                    "Predator PH16-71",
                    None,
                    Some("1.06"),
                    Some("Discovery_RTX"),
                ),
                FanFamilyId::Discovery,
                false,
                false,
            ),
            (
                FanReferenceIdentity::new(
                    "Predator PH18-71",
                    Some("V1.18"),
                    Some("1.06"),
                    Some("EQS_RTX"),
                ),
                FanFamilyId::Discovery,
                false,
                false,
            ),
        ];

        for (id, expected_family, resume_proof, boost_qualified) in qualified {
            let profile = FanHardwareProfileRegistry::try_resolve(Some(&id)).unwrap();
            assert!(profile.layout.is_live_write_supported());
            let adapter = build_production_fan_adapter(&profile, id.clone(), mk_deps())
                .expect("qualified adapter");
            assert_eq!(adapter.family(), expected_family);
            assert_eq!(adapter.requires_resume_ownership_proof(), resume_proof);
            assert!(!adapter.has_owned_table());
            assert_eq!(
                build_production_direct_ec_wmi_adapter(&profile, id, Arc::clone(&noop_invoker))
                    .is_some(),
                boost_qualified
            );
        }

        // Etron ZGWB-E EC 1.05 qualifies for both native 12x10 tables and direct EC boost.
        let etron_id = FanReferenceIdentity::new(
            "Predator PH16-72",
            Some("V1.11"),
            Some("1.05"),
            Some("eTron_RTX"),
        );
        let etron_profile = FanHardwareProfileRegistry::try_resolve(Some(&etron_id)).unwrap();
        assert!(etron_profile.layout.is_live_write_supported());
        assert!(etron_profile.capabilities.firmware_table_supported);
        assert!(etron_profile.capabilities.native_table_software_supported);
        assert!(
            build_production_fan_adapter(&etron_profile, etron_id.clone(), mk_deps()).is_some()
        );
        assert!(
            build_production_direct_ec_wmi_adapter(
                &etron_profile,
                etron_id.clone(),
                Arc::clone(&noop_invoker)
            )
            .is_some()
        );

        // Live Etron native 12x10 XRAM write, readback, and exact factory restoration.
        {
            let mut ops = FakeDriverDeviceOps::new_running();
            ops.enable_ite_super_io(EXPECTED_ITE_CHIP_ID, false);
            ops.physical_bytes
                .extend((0..8).map(|i| (ERAM_PHN16_71_BASE - 0x100 + i as u64, b"Predator"[i])));
            ops.ec_xram.insert(VARIANT_SELECTOR_ADDR, 0x30); // group 0
            ops.ec_xram.insert(FANM_ADDR, 0x00); // Balanced
            ops.ec_xram.insert(LOADED_SLOT_ADDR, 0x00);
            let stock = EtronFanReference::get_raw_slot(0).unwrap();
            seed_xram_slice(&mut ops, QUANTA_TABLE_BASE, &stock);
            let shared_ops = Arc::new(Mutex::new(ops));
            let drv = Arc::new(
                DriverBackend::new(DEFAULT_SERVICE_NAME, shared_ops.clone(), None).unwrap(),
            );
            drv.initialize(false).unwrap();
            let mut adapter = LiveEtronFanAdapter::new(
                etron_id.clone(),
                Arc::new(move || Some(Arc::clone(&drv))),
                Arc::new(|| Some(0x01)),
            );
            let factory = adapter.try_read_live_factory_table(0x01, 0).unwrap();
            let custom = adapter
                .try_apply_software_rpm_targets(0x01, 3100, 3200, 2, false, &factory)
                .unwrap()
                .unwrap();
            adapter.try_apply_table(0x01, &custom).unwrap();
            assert!(adapter.has_owned_table());
            assert_eq!(
                read_xram_slice(&shared_ops.lock().unwrap(), QUANTA_TABLE_BASE, stock.len()),
                custom
            );
            adapter.try_restore_factory_table(0x01, 0).unwrap();
            assert!(!adapter.has_owned_table());
            assert_eq!(
                read_xram_slice(&shared_ops.lock().unwrap(), QUANTA_TABLE_BASE, stock.len()),
                stock
            );
        }

        let mut static_only_neo = FanHardwareProfileRegistry::try_get(FanFamilyId::Neo16S).unwrap();
        static_only_neo.layout = NativeFanTableLayout {
            write_capability: NativeWriteCapability::OfflineCompilableOnly,
            ..static_only_neo.layout
        };
        let neo_id = FanReferenceIdentity::new("Predator PHN16S-71", None, Some("1.08"), None);
        assert!(build_production_fan_adapter(&static_only_neo, neo_id, mk_deps()).is_none());

        // Mismatched EC version / unqualified identity MUST be refused.
        let neo_profile = FanHardwareProfileRegistry::try_get(FanFamilyId::Neo16S).unwrap();
        let bad_ec = FanReferenceIdentity::new("Predator PHN16S-71", None, Some("1.05"), None);
        assert!(build_production_fan_adapter(&neo_profile, bad_ec, mk_deps()).is_none());

        // ZPC without Emira_ARX V1.53 refuses cached direct-EC boost handoff.
        let zpc_unqualified_boost =
            FanReferenceIdentity::new("Predator PH16-73", Some("V1.40"), Some("1.05"), None);
        let zpc_profile =
            FanHardwareProfileRegistry::try_resolve(Some(&zpc_unqualified_boost)).unwrap();
        assert!(
            build_production_direct_ec_wmi_adapter(
                &zpc_profile,
                zpc_unqualified_boost,
                Arc::clone(&noop_invoker)
            )
            .is_none()
        );

        // Gated Compal models never resolve to a live fan profile.
        for gated in [
            FanReferenceIdentity::new(
                "Predator PHN16-72",
                Some("V1.20"),
                Some("1.15"),
                Some("EQE_RTX"),
            ),
            FanReferenceIdentity::new(
                "Predator PT314-51s",
                Some("V1.11"),
                Some("1.08"),
                Some("Clubman_TLM"),
            ),
            FanReferenceIdentity::new("Unknown Laptop", None, None, None),
        ] {
            assert!(FanHardwareProfileRegistry::try_resolve(Some(&gated)).is_none());
        }
    }

    #[test]
    fn driver_physical_memory_access_shares_driver_lazily_without_starting_service() {
        let mut fake = FakeDriverDeviceOps::new_running();
        fake.physical_bytes.insert(0xFE0B_0803, 0x10);
        let ops = Arc::new(Mutex::new(fake));
        let backend =
            Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());

        // Uninitialized driver: reads/writes fail cleanly with zero IOCTLs and no open.
        let mem = DriverPhysicalMemoryAccess::from_shared(Arc::clone(&backend));
        assert_eq!(mem.read_physical_byte(0xFE0B_0803), None);
        assert!(!mem.write_physical_byte(0xFE0B_0803, 0x14));
        assert!(!backend.is_initialized());
        assert!(ops.lock().unwrap().recorded_ioctls.is_empty());

        // Once initialized, reads/writes flow directly over the shared DriverBackend.
        backend.initialize(false).unwrap();
        assert_eq!(mem.read_physical_byte(0xFE0B_0803), Some(0x10));
        assert!(mem.write_physical_byte(0xFE0B_0803, 0x14));
        assert_eq!(mem.read_physical_byte(0xFE0B_0803), Some(0x14));
        let ioctls = &ops.lock().unwrap().recorded_ioctls;
        assert!(ioctls.iter().any(|r| r.code == IOCTL_PHYS_READ));
        assert!(ioctls.iter().any(|r| r.code == IOCTL_PHYS_WRITE));
    }

    #[test]
    fn nvpcf_transport_enforces_passive_d3_gate_d0_apply_clear_and_sleep_safe_checks() {
        let clock = Arc::new(FakeClock::new(10_000, 0));
        let provider = Arc::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        )));
        provider.state.lock().unwrap().adapters =
            vec![sample_windows_adapter(Some(POWER_DEVICE_D3))];
        let gate = Arc::new(PowerGate::new(SharedPowerStateProvider(provider.clone())));
        let fake_ops = Arc::new(FakeNvpcfOps::new(Some(0)));
        let transport = Arc::new(WindowsNvpcfRuntimeTransport::with_ops(
            gate.clone(),
            fake_ops.clone(),
            true,
            false,
        ));
        let cap = GpuPowerCap::new(
            transport.clone(),
            Arc::new(preysense_gpu::raw_rm::FakeRuntimeRecovery),
            clock.clone(),
            Box::new(|| "Missing".to_string()),
        );

        // Sleeping in D3: ZERO NVML or NVAPI/PCF calls allowed.
        assert!(cap.read().is_err());
        assert!(cap.apply(95, None, false).is_err());
        assert_eq!(fake_ops.total_calls(), 0);

        // Wake to D0: read, 1 W precision apply (97 W), native limits reconciliation, and clear.
        provider.state.lock().unwrap().adapters =
            vec![sample_windows_adapter(Some(POWER_DEVICE_D0))];
        provider.set_power_state(Some(POWER_DEVICE_D0));
        let initial = cap.read().expect("D0 read");
        assert_eq!(initial.minimum_watts, 5);
        assert_eq!(initial.maximum_watts, 140);
        assert_eq!(initial.cap_milliwatts, None);

        let limits = cap.read_native_limits(None).expect("native limits");
        assert_eq!(
            limits.oem_mode_ceiling_watts.confidence,
            TelemetryConfidence::Verified
        );
        assert_eq!(limits.oem_mode_ceiling_watts.value, Some(125.0));

        let applied = cap.apply(97, None, false).expect("D0 apply 97 W");
        assert_eq!(applied.cap_milliwatts, Some(97_000));
        assert!(applied.managed_cap);
        assert_eq!(fake_ops.set_calls.load(Ordering::SeqCst), 1);

        let cleared = cap
            .release(Some(&applied), false)
            .expect("D0 clear")
            .expect("state");
        assert_eq!(cleared.cap_milliwatts, None);
        assert_eq!(fake_ops.clear_calls.load(Ordering::SeqCst), 1);

        // Sleep-safe D3 write & clear invoke ZERO NVML/probe calls and respect D0/drift checks.
        let nvml_before = fake_ops.nvml_calls.load(Ordering::SeqCst);
        let probe_before = fake_ops.probe_calls.load(Ordering::SeqCst);
        // While still D0, sleep-safe refuses with adapter_awake = true.
        let (d0_res, awake, stale) = cap.try_apply_sleep_safe(103);
        assert!(d0_res.is_none() && awake && !stale);

        // Enter D2/D3: sleep-safe dispatches without NVML or PCF GET.
        provider.state.lock().unwrap().adapters =
            vec![sample_windows_adapter(Some(POWER_DEVICE_D2))];
        let (d3_applied, awake, stale) = cap.try_apply_sleep_safe(103);
        assert!(!awake && !stale);
        let d3_state = d3_applied.expect("D3 sleep-safe apply");
        assert_eq!(d3_state.cap_milliwatts, Some(103_000));
        let (d3_cleared, awake, stale) = cap.try_release_sleep_safe(&d3_state);
        assert!(d3_cleared && !awake && !stale);
        assert_eq!(fake_ops.nvml_calls.load(Ordering::SeqCst), nvml_before);
        assert_eq!(fake_ops.probe_calls.load(Ordering::SeqCst), probe_before);
        assert_eq!(fake_ops.sleep_set_calls.load(Ordering::SeqCst), 1);
        assert_eq!(fake_ops.sleep_clear_calls.load(Ordering::SeqCst), 1);

        // BDF drift in D3 invalidates qualification with ExternalStateChanged.
        let mut drifted = sample_windows_adapter(Some(POWER_DEVICE_D3));
        drifted.identity.bdf = "00000000:02:00.0".to_string();
        provider.state.lock().unwrap().adapters = vec![drifted];
        let (drift_res, awake, stale) = cap.try_apply_sleep_safe(100);
        assert!(drift_res.is_none() && !awake && stale);
        assert!(cap.qualified_context().is_none());

        // Failed PCF init status triggers pcf_driver_status diagnostics.
        provider.state.lock().unwrap().adapters =
            vec![sample_windows_adapter(Some(POWER_DEVICE_D0))];
        *fake_ops.pcf_override_mw.lock().unwrap() = None;
        *fake_ops.pcf_init_status.lock().unwrap() = Some(-5);
        let err = cap.read_for_discovery().unwrap_err();
        assert!(err.contains("nvpcf"));
        assert!(err.contains("rc=-5"));
    }

    #[test]
    fn file_runtime_recovery_tracks_pending_transitions_archive_and_acknowledgement() {
        let dir = make_temp_dir("recovery");
        let root = dir.join("GpuPower");
        let nvpwr = dir.join("NvpwrControl");
        let rec = FileRuntimeRecovery::with_paths(root.clone(), nvpwr.clone(), || {
            Ok("BOOT_SESSION_A".to_string())
        });

        // Construction did not create directories or files.
        assert!(!root.exists());
        assert_eq!(rec.inspect().state, RuntimeState::Ready);

        let sample_obs = RuntimeObservation {
            identity: "gpu0".into(),
            gpu_name: "RTX Test".into(),
            driver: "621.47".into(),
            vbios: "95.00".into(),
            maximum_watts: Some(140.0),
            raw_f7: None,
            f8: None,
            fe: None,
            enforced_watts: Some(115.0),
            draw_watts: None,
            temperature: None,
            qualification: RuntimeQualification {
                can_write: true,
                details: "ok".into(),
                wire_contract_known: true,
                pcf_initialization_status: None,
            },
            details: "test".into(),
            pcf_runtime_mw: Some(0),
            minimum_watts: Some(5.0),
            unoverridden_baseline_mw: None,
            bank6_override_mw: None,
            bank7_override_mw: None,
            bdf: Some("00000000:01:00.0".into()),
            driver_binding: Some("nvlddmkm".into()),
        };

        rec.prepare("gpu0", 95_000, &sample_obs).unwrap();
        assert_eq!(rec.inspect().state, RuntimeState::PendingRecovery);
        // Duplicate prepare blocked while pending.
        assert!(rec.prepare("gpu0", 90_000, &sample_obs).is_err());
        // Disallowed transition rejected (PendingRecovery -> RecoveredVerified).
        assert!(rec.record(RuntimeState::RecoveredVerified, "bad").is_err());
        // Verified transition archives pending file cleanly.
        rec.record(RuntimeState::Verified, "applied").unwrap();
        assert!(!root.join("runtime-recovery.json").exists());
        assert_eq!(rec.inspect().state, RuntimeState::Ready);
        let archived: Vec<_> = fs::read_dir(root.join("runtime-history"))
            .unwrap()
            .collect();
        assert_eq!(archived.len(), 1);

        // Unacknowledged historical NvpwrControl journal blocks apply with ManualIntervention.
        fs::create_dir_all(&nvpwr).unwrap();
        let journal = nvpwr.join("compact-apply-journal.json");
        let journal_bytes = br#"{"State":"PENDING_RESTORE"}"#;
        fs::write(&journal, journal_bytes).unwrap();
        assert_eq!(rec.inspect().state, RuntimeState::ManualIntervention);

        // Acknowledging with matching boot session + FIPS SHA-256 unblocks inspection.
        let sha = sha256_upper_hex_fips(journal_bytes).unwrap();
        let canonical = fs::canonicalize(&journal).unwrap();
        let canonical_str = canonical.to_string_lossy();
        let key = canonical_str
            .strip_prefix(r"\\?\")
            .unwrap_or(&canonical_str);
        let ack = json!({
            "Classification": "HISTORICAL_UNVERIFIED_RESTORE_POST_RESTART",
            "BootSession": "BOOT_SESSION_A",
            "Identity": "gpu0",
            "FileSha256": { key: sha },
        });
        fs::write(
            root.join("historical-recovery-acknowledgement.json"),
            serde_json::to_vec(&ack).unwrap(),
        )
        .unwrap();
        assert_eq!(rec.inspect().state, RuntimeState::Ready);
        assert!(rec.prepare("other_gpu", 90_000, &sample_obs).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_neo16s_adapter_applies_verifies_rolls_back_and_restores_factory() {
        let mode = 0x05u8; // Turbo -> FANM 0, variant 0 -> slot 0
        let factory = FactoryFanReference::get_table(mode, 0).unwrap();
        let factory_bytes = NativeEcFanTableController::encode_factory_table(&factory);

        let mut fake = FakeDriverDeviceOps::new_running();
        fake.enable_ite_super_io(EXPECTED_ITE_CHIP_ID, false);
        fake.ec_xram.insert(FANM_ADDR, 0);
        fake.ec_xram.insert(VARIANT_SELECTOR_ADDR, 0x00);
        fake.ec_xram.insert(LOADED_SLOT_ADDR, 0);
        fake.ec_xram.insert(STAGE_ADDR, 2);
        seed_xram_slice(&mut fake, QUANTA_TABLE_BASE, &factory_bytes);

        let faulty = Arc::new(Mutex::new(FaultyXramOps::new(fake)));
        let driver =
            Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, faulty.clone(), None).unwrap());
        driver.initialize(false).unwrap();

        let id = FanReferenceIdentity::new("Predator PHN16S-71", None, Some("1.08"), None);
        let mut adapter = LiveNeo16SMacanFanAdapter::new(
            FanFamilyId::Neo16S,
            id,
            Arc::new(move || Some(Arc::clone(&driver))),
            Arc::new(move || Some(mode)),
        )
        .unwrap();

        let live_factory = adapter.try_read_live_factory_table(mode, 0).unwrap();
        assert_eq!(live_factory.max_cpu_rpm(), factory.max_cpu_rpm());
        adapter.try_verify_factory_table(mode, 0).unwrap();

        // Build custom table with lowered Stage 11 CPU ceiling (5000 RPM) and valid monotonic Stage 1 target.
        let mut stages = FanCurveProfile::default_native_stages(&live_factory);
        for s in &mut stages {
            s.cpu_target_rpm = s.cpu_target_rpm.min(5000);
        }
        stages[1].cpu_target_rpm = 2250;
        let mut profile = FanCurveProfile::generic_default();
        profile.native_stages = Some(stages);
        profile.native_custom_cpu_ceiling_rpm = Some(5000);
        let custom132 = adapter
            .try_encode_firmware_profile(&profile, &live_factory)
            .unwrap();

        // 1. Mid-write failure must roll back cleanly to factory bytes.
        faulty.lock().unwrap().fail_on_xram_write = Some(4);
        let err = adapter.try_apply_table(mode, &custom132).unwrap_err();
        assert!(err.contains("rollback verified"), "unexpected error: {err}");
        assert_eq!(
            read_xram_slice(&faulty.lock().unwrap().inner, QUANTA_TABLE_BASE, 132),
            factory_bytes
        );
        assert!(!adapter.has_owned_table());

        // 2. Clean apply -> verified ownership + resume proof -> factory restoration.
        adapter.try_apply_table(mode, &custom132).unwrap();
        assert!(adapter.has_owned_table());
        assert!(adapter.verify_owned_table_after_resume(mode, 0, &custom132));
        assert!(adapter.try_verify_factory_table(mode, 0).is_err());

        adapter.try_restore_factory_table(mode, 0).unwrap();
        assert!(!adapter.has_owned_table());
        assert_eq!(
            read_xram_slice(&faulty.lock().unwrap().inner, QUANTA_TABLE_BASE, 132),
            factory_bytes
        );
        adapter.try_verify_factory_table(mode, 0).unwrap();

        // 3. Unknown valid third-party table is never overwritten.
        let mut foreign = factory_bytes.clone();
        foreign[18] ^= 0x01;
        seed_xram_slice(
            &mut faulty.lock().unwrap().inner,
            QUANTA_TABLE_BASE,
            &foreign,
        );
        let err = adapter.try_apply_table(mode, &custom132).unwrap_err();
        assert!(err.contains("not owned by PreySense"), "unexpected: {err}");
        assert_eq!(
            read_xram_slice(&faulty.lock().unwrap().inner, QUANTA_TABLE_BASE, 132),
            foreign
        );
    }

    fn assert_software_targets_round_trip(
        adapter: &mut dyn FanHardwareAdapter,
        mode: u8,
        factory: &FactoryFanTable,
    ) {
        assert!(adapter.supports_software_rpm_targets());
        for rpm in [2000, 2600] {
            let table = adapter
                .try_apply_software_rpm_targets(mode, rpm, rpm, 0, false, factory)
                .unwrap()
                .expect("encoded software table");
            adapter.try_apply_table(mode, &table).unwrap();
            assert!(adapter.check_software_table_ownership());
        }
        adapter.try_restore_factory_table(mode, 0).unwrap();
        assert!(!adapter.has_owned_table());
    }

    #[test]
    fn live_compass_adapter_applies_preserves_tail_rolls_back_and_restores() {
        let mode = 0x04u8; // Performance -> balanced_first slot 2
        let slot = CompassFanReference::factory_slot_for_mode(mode).unwrap();
        let factory_stages = CompassFanReference::load_table(slot).unwrap();
        let factory110 = CompassFanTableCompiler::compile(&factory_stages).unwrap();
        let mut initial132 = vec![0x5Au8; SNAPSHOT_SIZE_BYTES];
        initial132[..110].copy_from_slice(&factory110);

        let mut fake = FakeDriverDeviceOps::new_running();
        fake.enable_ite_super_io(EXPECTED_ITE_CHIP_ID, false);
        fake.ec_xram.insert(FANM_ADDR, slot as u8);
        fake.ec_xram.insert(STAGE_ADDR, 2);
        seed_xram_slice(&mut fake, QUANTA_TABLE_BASE, &initial132);

        let faulty = Arc::new(Mutex::new(FaultyXramOps::new(fake)));
        let driver =
            Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, faulty.clone(), None).unwrap());
        driver.initialize(false).unwrap();

        let id = FanReferenceIdentity::new("Predator PHN16-71", None, Some("1.05"), None);
        let mut adapter = LiveCompassFanAdapter::new(
            id,
            Arc::new(move || Some(Arc::clone(&driver))),
            Arc::new(move || Some(mode)),
        );

        let live = adapter.try_read_live_factory_table(mode, 0).unwrap();
        adapter.try_verify_factory_table(mode, 0).unwrap();

        let mut stages = FanCurveProfile::default_native_stages(&live);
        stages[4].cpu_target_rpm = 2600;
        stages[5].cpu_target_rpm = 2900;
        let mut profile = FanCurveProfile::generic_default();
        profile.native_stages = Some(stages);
        let custom110 = adapter
            .try_encode_firmware_profile(&profile, &live)
            .unwrap();

        // Mid-write failure rolls back cleanly and preserves trailing 22 bytes.
        faulty.lock().unwrap().fail_on_xram_write = Some(2);
        let err = adapter.try_apply_table(mode, &custom110).unwrap_err();
        assert!(err.contains("rollback verified"), "unexpected error: {err}");
        assert_eq!(
            read_xram_slice(&faulty.lock().unwrap().inner, QUANTA_TABLE_BASE, 132),
            initial132
        );

        // Clean apply + restore.
        adapter.try_apply_table(mode, &custom110).unwrap();
        assert!(adapter.has_owned_table());
        let after = read_xram_slice(&faulty.lock().unwrap().inner, QUANTA_TABLE_BASE, 132);
        assert_eq!(&after[..110], custom110.as_slice());
        assert_eq!(&after[110..], &initial132[110..]);

        adapter.try_restore_factory_table(mode, 0).unwrap();
        assert!(!adapter.has_owned_table());
        assert_software_targets_round_trip(&mut adapter, mode, &live);
        assert_eq!(
            read_xram_slice(&faulty.lock().unwrap().inner, QUANTA_TABLE_BASE, 132),
            initial132
        );

        // Regression for #199: Balanced factory max is 3350/3400, but Software targets
        // must reach CompassFanReference::MAX_DEFENSIBLE_{CPU,GPU}_RPM (6436/6100).
        let balanced = PowerMode::Balanced.to_wmi_byte();
        let balanced_factory =
            FactoryFanReference::create_compass_table(balanced, None).expect("balanced compass");
        assert_eq!(balanced_factory.max_cpu_rpm(), 3350);
        assert_eq!(balanced_factory.max_gpu_rpm(), 3400);
        let maxed_table = adapter
            .try_apply_software_rpm_targets(
                balanced,
                7000,
                7000,
                0,
                false,
                &balanced_factory,
            )
            .unwrap()
            .expect("encoded maxed software table");
        let decoded = CompassFanReference::try_decode_table(&maxed_table).unwrap();
        for stage in &decoded {
            assert_eq!(stage.cpu_target_rpm, CompassFanReference::MAX_DEFENSIBLE_CPU_RPM);
            assert_eq!(stage.gpu_target_rpm, CompassFanReference::MAX_DEFENSIBLE_GPU_RPM);
        }
    }

    #[test]
    fn live_zpc_and_zpd_adapters_enforce_ac_gate_apply_rollback_and_restore() {
        // Test ZPD (PH18-73 EC 1.09) including AC-power gate, guarded software write, rollback & restore.
        let mode = 0x05u8; // Turbo -> FANM 0
        let zpd_factory = ZpdFanReference::get_factory_table(0, 0).unwrap();
        let factory132 = ZpcFanTableCompiler::encode_table(&zpd_factory, true);

        let mut fake = FakeDriverDeviceOps::new_running();
        fake.enable_ite_super_io(ZPC_EXPECTED_CHIP_ID, false);
        fake.ec_xram.insert(ZPC_FANM_ADDRESS, 0);
        fake.ec_xram.insert(ZPC_VARIANT_SELECTOR_ADDRESS, 0);
        fake.ec_xram.insert(ZPC_FAN_STAGE_ADDRESS, 1);
        fake.ec_xram.insert(0x0563, 0);
        fake.ec_xram.insert(0x0564, 0);
        seed_xram_slice(&mut fake, ZPC_TABLE_BASE_ADDRESS, &factory132);

        let faulty = Arc::new(Mutex::new(FaultyXramOps::new(fake)));
        let driver =
            Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, faulty.clone(), None).unwrap());
        driver.initialize(false).unwrap();

        let ac_flag = Arc::new(AtomicBool::new(false));
        let ac_reader_flag = ac_flag.clone();
        let id = FanReferenceIdentity::new(
            "Predator PH18-73",
            Some("V1.54"),
            Some("1.09"),
            Some("Vantage_ARX"),
        );
        let mut adapter = LiveZpcFanAdapter::new(
            id,
            Arc::new(move || Some(Arc::clone(&driver))),
            Arc::new(move || Some(mode)),
            Arc::new(|| true),
            Arc::new(move || {
                if ac_reader_flag.load(Ordering::SeqCst) {
                    PowerSourceKind::Ac
                } else {
                    PowerSourceKind::Battery
                }
            }),
        );

        // On battery: read-only verify succeeds, but editing & apply are blocked for ZPD.
        adapter.try_verify_factory_table(mode, 0).unwrap();
        assert!(adapter.try_read_live_factory_table(mode, 0).is_err());

        // On AC: read, apply with rollback on failure, then clean apply + software replacement + restore.
        ac_flag.store(true, Ordering::SeqCst);
        let live = adapter.try_read_live_factory_table(mode, 0).unwrap();
        let mut target = factory132.clone();
        target[2] = 0;
        target[11 + 3] = 0;
        target[18] ^= 1;

        faulty.lock().unwrap().fail_on_xram_write = Some(2);
        assert!(adapter.try_apply_table(mode, &target).is_err());
        assert_eq!(
            read_xram_slice(&faulty.lock().unwrap().inner, ZPC_TABLE_BASE_ADDRESS, 132),
            factory132
        );
        assert!(!adapter.has_owned_table());

        adapter.try_apply_table(mode, &target).unwrap();
        assert!(adapter.has_owned_table());

        // Second replacement exercises DriverZpcEcTransport::write_software_target (atomic compare-write).
        let mut target2 = target.clone();
        target2[18] ^= 2;
        adapter.try_apply_table(mode, &target2).unwrap();
        assert_eq!(
            read_xram_slice(&faulty.lock().unwrap().inner, ZPC_TABLE_BASE_ADDRESS, 132),
            target2
        );

        adapter.try_restore_factory_table(mode, 0).unwrap();
        assert!(!adapter.has_owned_table());
        let software_factory = adapter
            .try_read_software_factory_table(mode)
            .unwrap()
            .unwrap();
        assert_eq!(software_factory, live);
        assert_software_targets_round_trip(&mut adapter, mode, &software_factory);
        assert_eq!(
            read_xram_slice(&faulty.lock().unwrap().inner, ZPC_TABLE_BASE_ADDRESS, 132),
            factory132
        );
    }

    #[test]
    fn live_discovery_adapter_applies_preserves_witness_rolls_back_and_restores() {
        let mode = 0x05u8; // Turbo -> balanced_first FANM 3, group 0 -> slot 3
        let raw_factory = DiscoveryFanReference::get_raw_slot(3).unwrap();
        let mut initial132 = [0xA5u8; SNAPSHOT_SIZE_BYTES];
        initial132[..DiscoveryFanReference::TABLE_SIZE_BYTES].copy_from_slice(&raw_factory);

        let mut fake = FakeDriverDeviceOps::new_running();
        fake.enable_ite_super_io(EXPECTED_ITE_CHIP_ID, false);
        fake.ec_xram.insert(VARIANT_SELECTOR_ADDR, 0x30);
        fake.ec_xram.insert(FANM_ADDR, 3);
        fake.ec_xram.insert(LOADED_SLOT_ADDR, 3);
        fake.ec_xram.insert(STAGE_ADDR, 1);
        seed_xram_slice(&mut fake, QUANTA_TABLE_BASE, &initial132);

        let faulty = Arc::new(Mutex::new(FaultyXramOps::new(fake)));
        let driver =
            Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, faulty.clone(), None).unwrap());
        driver.initialize(false).unwrap();

        let id = FanReferenceIdentity::new(
            "Predator PH16-71",
            None,
            Some("1.06"),
            Some("Discovery_RTX"),
        );
        let mut adapter = LiveDiscoveryFanAdapter::new(
            id,
            Arc::new(move || Some(Arc::clone(&driver))),
            Arc::new(move || Some(mode)),
            Arc::new(|| true),
        );

        let live = adapter.try_read_live_factory_table(mode, 0).unwrap();
        adapter.try_verify_factory_table(mode, 0).unwrap();

        let mut stages = FanCurveProfile::default_native_stages(&live);
        stages[2].cpu_target_rpm = 2400;
        let mut profile = FanCurveProfile::generic_default();
        profile.native_stages = Some(stages);
        let candidate = adapter
            .try_encode_firmware_profile(&profile, &live)
            .unwrap();

        // Mid-write failure rolls back all bytes cleanly.
        faulty.lock().unwrap().fail_on_xram_write = Some(2);
        assert!(adapter.try_apply_table(mode, &candidate).is_err());
        assert_eq!(
            read_xram_slice(&faulty.lock().unwrap().inner, QUANTA_TABLE_BASE, 132),
            initial132
        );
        assert!(!adapter.has_owned_table());

        // Clean apply preserves 12 trailing witness bytes, then restores exact 132 bytes.
        adapter.try_apply_table(mode, &candidate).unwrap();
        assert!(adapter.has_owned_table());
        let after = read_xram_slice(&faulty.lock().unwrap().inner, QUANTA_TABLE_BASE, 132);
        assert_eq!(&after[..120], candidate.as_slice());
        assert_eq!(&after[120..], &initial132[120..]);

        adapter.try_restore_factory_table(mode, 0).unwrap();
        assert!(!adapter.has_owned_table());
        let software_factory = adapter
            .try_read_software_factory_table(mode)
            .unwrap()
            .unwrap();
        assert_software_targets_round_trip(&mut adapter, mode, &software_factory);
        assert_eq!(
            read_xram_slice(&faulty.lock().unwrap().inner, QUANTA_TABLE_BASE, 132),
            initial132
        );
    }

    #[test]
    fn wmi_direct_ec_boost_adapter_is_lazy_skips_redundant_writes_and_honors_invalidation() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let invoker: GamingWmiInvoker = Arc::new(move |method, arg| {
            assert_eq!(method, "SetGamingFanBehavior");
            assert_eq!(arg, WMI_FAN_BEHAVIOR_CUSTOM);
            c.fetch_add(1, Ordering::SeqCst);
            Some(0)
        });
        let id = FanReferenceIdentity::new("Predator PHN16S-71", None, Some("1.08"), None);
        let mut adapter = WmiDirectEcBoostAdapter::with_wmi_invoker(id.clone(), invoker);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(adapter.last_custom_speeds(), None);
        assert_eq!(adapter.system_identity(), id);

        assert!(adapter.ensure_custom_fan_behavior());
        assert!(adapter.ensure_custom_fan_behavior());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        adapter.note_direct_fan_speeds(40, 120);
        assert_eq!(adapter.last_custom_speeds(), Some((40, 100)));

        adapter.invalidate_fan_targets();
        assert_eq!(adapter.last_custom_speeds(), None);
        assert!(adapter.ensure_custom_fan_behavior());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn production_backend_attaches_and_refreshes_adapters_respecting_injected_and_wmi_stall_gate() {
        let clock = Arc::new(FakeClock::new(1_000_000, 0));
        let factory = FactoryFanReference::get_table(0x01, 0).unwrap();
        let factory_bytes = NativeEcFanTableController::encode_factory_table(&factory);

        let mut fake = FakeDriverDeviceOps::new_running();
        fake.enable_ite_super_io(EXPECTED_ITE_CHIP_ID, false);
        fake.ec_xram.insert(FANM_ADDR, 2); // Balanced -> FANM 2
        fake.ec_xram.insert(VARIANT_SELECTOR_ADDR, 0);
        fake.ec_xram.insert(LOADED_SLOT_ADDR, 2);
        fake.ec_xram.insert(STAGE_ADDR, 1);
        seed_xram_slice(&mut fake, QUANTA_TABLE_BASE, &factory_bytes);

        let ops = Arc::new(Mutex::new(fake));
        let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
        driver.initialize(false).unwrap();

        let wmi = SimpleFakeWmi::new(PowerMode::Balanced.to_wmi_byte());
        let wmi_calls = wmi.total_calls.clone();

        let mut sub = RuntimeSubsystems::with_providers(
            clock.clone(),
            Arc::new(FakePowerStateProvider::with_power_state(Some(
                POWER_DEVICE_D3,
            ))),
            Arc::new(|| PowerSourceKind::Ac),
        );
        sub.driver = Some(driver);
        sub.wmi_session = Some(Box::new(wmi));

        // Start unqualified -> no adapters attached, zero WMI calls.
        let mut cfg = HardwareRuntimeConfig::new("Predator PHN16S-71", clock.clone());
        cfg.epo_config_path = None;
        let mut backend = ProductionHardwareBackend::new(cfg, sub);
        assert!(backend.subsystems().fan_adapter.is_none());
        assert!(backend.subsystems().direct_ec_wmi_adapter.is_none());
        assert_eq!(wmi_calls.load(Ordering::SeqCst), 0);

        // Lighting physical memory shares the backend's DriverBackend lazily.
        ops.lock().unwrap().physical_bytes.insert(0xFE0B_0803, 0x10);
        let lighting_mem = backend.lighting_physical_memory();
        assert_eq!(lighting_mem.read_physical_byte(0xFE0B_0803), Some(0x10));

        // Refresh identity to Neo16S EC 1.08 -> attaches lazy fan_adapter & direct_ec_wmi_adapter.
        backend.refresh_identity(None, None, Some("1.08".into()));
        assert_eq!(
            backend
                .subsystems()
                .fan_adapter
                .as_ref()
                .map(|a| a.family()),
            Some(FanFamilyId::Neo16S)
        );
        assert!(backend.subsystems().direct_ec_wmi_adapter.is_some());
        assert_eq!(wmi_calls.load(Ordering::SeqCst), 0);

        // #188 TransportHealthTracker: stalling WMI lane blocks WMI inside production fan adapter cleanly.
        let stalled_wmi = backend
            .transport_health()
            .try_acquire(TransportDomain::Wmi, 1)
            .expect("acquire WMI");
        let stalled_res = backend.apply_native_fan_profile(
            RequestId(1),
            StateGeneration(0),
            PowerMode::Balanced.to_wmi_byte(),
            &FanCurveProfile::generic_default(),
        );
        assert_eq!(stalled_res.outcome, CommandOutcome::TemporarilyUnavailable);
        stalled_wmi.complete_ok(2);

        // Release WMI stall -> full fake-backed apply + restore succeeds!
        let mut stages = FanCurveProfile::default_native_stages(&factory);
        stages[1].cpu_target_rpm = 1900;
        let mut profile = FanCurveProfile::generic_default();
        profile.native_stages = Some(stages);
        let applied = backend.apply_native_fan_profile(
            RequestId(2),
            StateGeneration(0),
            PowerMode::Balanced.to_wmi_byte(),
            &profile,
        );
        assert_eq!(applied.outcome, CommandOutcome::Applied);
        assert!(
            backend
                .subsystems()
                .fan_coordinator
                .is_native_ec_table_applied()
        );

        backend.restore_factory_fans().unwrap();
        assert!(
            !backend
                .subsystems()
                .fan_coordinator
                .is_native_ec_table_applied()
        );
        assert_eq!(
            read_xram_slice(&ops.lock().unwrap(), QUANTA_TABLE_BASE, 132),
            factory_bytes
        );

        // Refreshing to unqualified EC version clears auto-attached production adapters.
        backend.refresh_identity(None, None, Some("9.99".into()));
        assert!(backend.subsystems().fan_adapter.is_none());
        assert!(backend.subsystems().direct_ec_wmi_adapter.is_none());

        // Explicitly injected test adapters are NEVER overwritten by new() or refresh_identity().
        let mut sub_injected = RuntimeSubsystems::with_providers(
            clock.clone(),
            Arc::new(FakePowerStateProvider::with_power_state(Some(
                POWER_DEVICE_D3,
            ))),
            Arc::new(|| PowerSourceKind::Ac),
        );
        sub_injected.fan_adapter =
            Some(Box::new(crate::fans::coordinator::CompassFanAdapter::new()));
        sub_injected.direct_ec_wmi_adapter = Some(Box::new(WmiDirectEcBoostAdapter::new(
            FanReferenceIdentity::new("Injected", None, None, None),
            || true,
        )));
        let mut cfg_injected = HardwareRuntimeConfig::new("Predator PHN16S-71", clock);
        cfg_injected.ec_version = Some("1.08".into());
        cfg_injected.epo_config_path = None;
        let mut backend_injected = ProductionHardwareBackend::new(cfg_injected, sub_injected);
        assert_eq!(
            backend_injected
                .subsystems()
                .fan_adapter
                .as_ref()
                .map(|a| a.family()),
            Some(FanFamilyId::Compass)
        );
        assert_eq!(
            backend_injected
                .subsystems()
                .direct_ec_wmi_adapter
                .as_ref()
                .and_then(|a| a.system_identity().model),
            Some("Injected".to_string())
        );
        backend_injected.refresh_identity(None, None, Some("9.99".into()));
        assert_eq!(
            backend_injected
                .subsystems()
                .fan_adapter
                .as_ref()
                .map(|a| a.family()),
            Some(FanFamilyId::Compass)
        );
        assert_eq!(
            backend_injected
                .subsystems()
                .direct_ec_wmi_adapter
                .as_ref()
                .and_then(|a| a.system_identity().model),
            Some("Injected".to_string())
        );
    }

    #[test]
    fn live_macan_adapter_uses_4_group_selector_and_restores_factory() {
        let mode = 0x05u8; // Turbo -> FANM 0; selector 0x02 -> cooling group 2 -> slot 10
        let group = 2;
        let factory = MacanFanReference::get_factory_table(mode, group).unwrap();
        let factory_bytes = NativeEcFanTableController::encode_factory_table(&factory);

        let mut fake = FakeDriverDeviceOps::new_running();
        fake.enable_ite_super_io(EXPECTED_ITE_CHIP_ID, false);
        fake.ec_xram.insert(FANM_ADDR, 0);
        fake.ec_xram.insert(VARIANT_SELECTOR_ADDR, 0x02);
        fake.ec_xram.insert(LOADED_SLOT_ADDR, 10);
        fake.ec_xram.insert(STAGE_ADDR, 1);
        seed_xram_slice(&mut fake, QUANTA_TABLE_BASE, &factory_bytes);

        let ops = Arc::new(Mutex::new(fake));
        let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
        driver.initialize(false).unwrap();

        let id = FanReferenceIdentity::new(
            "Predator PHN16-73",
            Some("V1.28"),
            Some("1.08"),
            Some("Macan_ARX"),
        );
        let profile = FanHardwareProfileRegistry::try_resolve(Some(&id)).unwrap();
        let mut adapter = build_production_fan_adapter(
            &profile,
            id,
            ProductionFanAdapterDeps {
                get_driver: Arc::new(move || Some(Arc::clone(&driver))),
                try_get_power_mode: Arc::new(move || Some(mode)),
                read_both_fans_auto: Arc::new(|| true),
                power_source_reader: Arc::new(|| PowerSourceKind::Ac),
            },
        )
        .expect("Macan live adapter");
        assert_eq!(adapter.family(), FanFamilyId::Macan);

        let live = adapter.try_read_live_factory_table(mode, group).unwrap();
        assert_eq!(live.layout.layout_id, "PHN16-73-Macan");
        let mut stages = FanCurveProfile::default_native_stages(&live);
        stages[1].cpu_target_rpm = (stages[1].cpu_target_rpm + 100).min(stages[2].cpu_target_rpm);
        let mut curve = FanCurveProfile::generic_default();
        curve.native_stages = Some(stages);
        let custom = adapter.try_encode_firmware_profile(&curve, &live).unwrap();

        adapter.try_apply_table(mode, &custom).unwrap();
        assert!(adapter.has_owned_table());
        assert!(adapter.verify_owned_table_after_resume(mode, group, &custom));
        adapter.try_restore_factory_table(mode, group).unwrap();
        assert!(!adapter.has_owned_table());
        assert_eq!(
            read_xram_slice(&ops.lock().unwrap(), QUANTA_TABLE_BASE, 132),
            factory_bytes
        );
    }

    #[test]
    fn neo16s_variant_1_syncs_live_selector_and_resolves_4850_4900_ceiling() {
        let clock = Arc::new(FakeClock::new(1_000_000, 0));
        let mode = PowerMode::Turbo.to_wmi_byte();
        let variant1 = FactoryFanReference::get_table(mode, 1).expect("variant 1 Turbo table");
        assert_eq!(variant1.max_cpu_rpm(), 4850);
        assert_eq!(variant1.max_gpu_rpm(), 4900);
        let factory_bytes = NativeEcFanTableController::encode_factory_table(&variant1);

        let mut fake = FakeDriverDeviceOps::new_running();
        fake.enable_ite_super_io(EXPECTED_ITE_CHIP_ID, false);
        fake.ec_xram.insert(FANM_ADDR, 0);
        fake.ec_xram.insert(VARIANT_SELECTOR_ADDR, 0x01);
        fake.ec_xram.insert(LOADED_SLOT_ADDR, 5);
        fake.ec_xram.insert(STAGE_ADDR, 1);
        seed_xram_slice(&mut fake, QUANTA_TABLE_BASE, &factory_bytes);

        let ops = Arc::new(Mutex::new(fake));
        let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
        driver.initialize(false).unwrap();

        let mut sub = RuntimeSubsystems::with_providers(
            clock.clone(),
            Arc::new(FakePowerStateProvider::with_power_state(Some(
                POWER_DEVICE_D3,
            ))),
            Arc::new(|| PowerSourceKind::Ac),
        );
        sub.driver = Some(driver);
        sub.wmi_session = Some(Box::new(SimpleFakeWmi::new(mode)));

        let mut cfg = HardwareRuntimeConfig::new("Predator PHN16S-71", clock);
        cfg.epo_config_path = None;
        cfg.ec_version = Some("1.08".into());
        assert_eq!(cfg.fan_variant_bit, 0);

        let mut backend = ProductionHardwareBackend::new(cfg, sub);
        // Before syncing, factory_fan_table would wrongly return Variant 0 (6800/6400).
        let (before_table, before_caps) = backend.factory_fan_table(PowerMode::Turbo).unwrap();
        assert_eq!(before_table.max_cpu_rpm(), 6800);
        assert_eq!(before_table.max_gpu_rpm(), 6400);
        assert_eq!(before_caps.selectable_max_rpm(false), 6800);
        assert_eq!(before_caps.selectable_max_rpm(true), 6400);

        // Live sync reads XRAM[0x054E] == 0x01 and switches to Variant 1 (4850/4900).
        assert!(backend.sync_live_fan_variant_bit());
        assert_eq!(backend.config().fan_variant_bit, 1);
        let (after_table, after_caps) = backend.factory_fan_table(PowerMode::Turbo).unwrap();
        assert_eq!(after_table.max_cpu_rpm(), 4850);
        assert_eq!(after_table.max_gpu_rpm(), 4900);
        assert_eq!(after_caps.selectable_max_rpm(false), 4850);
        assert_eq!(after_caps.selectable_max_rpm(true), 4900);

        // Reading and encoding the live factory table now succeeds with Variant 1.
        let variant_bit = backend.config().fan_variant_bit;
        let adapter = backend.subsystems_mut().fan_adapter.as_mut().unwrap();
        assert_eq!(adapter.try_read_cooling_variant(), Some(1));
        let live = adapter
            .try_read_live_factory_table(mode, variant_bit)
            .unwrap();
        assert_eq!(live.max_cpu_rpm(), 4850);
        assert_eq!(live.max_gpu_rpm(), 4900);
    }

    #[test]
    fn macan_adapter_reports_live_cooling_group_selector() {
        let mode = PowerMode::Turbo.to_wmi_byte();
        let group = 2;
        let factory = MacanFanReference::get_factory_table(mode, group).unwrap();
        let factory_bytes = NativeEcFanTableController::encode_factory_table(&factory);
        let mut fake = FakeDriverDeviceOps::new_running();
        fake.enable_ite_super_io(EXPECTED_ITE_CHIP_ID, false);
        fake.ec_xram.insert(FANM_ADDR, 0);
        fake.ec_xram.insert(VARIANT_SELECTOR_ADDR, 0x02);
        fake.ec_xram.insert(LOADED_SLOT_ADDR, 10);
        fake.ec_xram.insert(STAGE_ADDR, 1);
        seed_xram_slice(&mut fake, QUANTA_TABLE_BASE, &factory_bytes);

        let ops = Arc::new(Mutex::new(fake));
        let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops, None).unwrap());
        driver.initialize(false).unwrap();

        let id = FanReferenceIdentity::new(
            "Predator PHN16-73",
            Some("V1.28"),
            Some("1.08"),
            Some("Macan_ARX"),
        );
        let profile = FanHardwareProfileRegistry::try_resolve(Some(&id)).unwrap();
        let adapter = build_production_fan_adapter(
            &profile,
            id,
            ProductionFanAdapterDeps {
                get_driver: Arc::new(move || Some(Arc::clone(&driver))),
                try_get_power_mode: Arc::new(move || Some(mode)),
                read_both_fans_auto: Arc::new(|| true),
                power_source_reader: Arc::new(|| PowerSourceKind::Ac),
            },
        )
        .expect("Macan live adapter");
        assert_eq!(adapter.try_read_cooling_variant(), Some(2));
    }

    #[test]
    fn compass_restore_resolves_live_mode_after_switch_and_preserves_snapshot_error() {
        let balanced = PowerMode::Balanced.to_wmi_byte();
        let turbo = PowerMode::Turbo.to_wmi_byte();
        let balanced_slot = CompassFanReference::factory_slot_for_mode(balanced).unwrap();
        let turbo_slot = CompassFanReference::factory_slot_for_mode(turbo).unwrap();
        let balanced_factory =
            CompassFanTableCompiler::compile(&CompassFanReference::load_table(balanced_slot).unwrap())
                .unwrap();
        let turbo_factory =
            CompassFanTableCompiler::compile(&CompassFanReference::load_table(turbo_slot).unwrap())
                .unwrap();

        let mut custom_stages = CompassFanReference::load_table(balanced_slot).unwrap();
        custom_stages[0].cpu_target_rpm = 1200;
        let custom_bytes = CompassFanTableCompiler::compile(&custom_stages).unwrap();

        let mut fake = FakeDriverDeviceOps::new_running();
        fake.enable_ite_super_io(EXPECTED_ITE_CHIP_ID, false);
        fake.ec_xram.insert(FANM_ADDR, balanced_slot as u8);
        fake.ec_xram.insert(STAGE_ADDR, 1);
        seed_xram_slice(&mut fake, QUANTA_TABLE_BASE, &balanced_factory);

        let ops = Arc::new(Mutex::new(fake));
        let driver = Arc::new(DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap());
        driver.initialize(false).unwrap();
        let live_mode = Arc::new(Mutex::new(balanced));
        let live_mode_reader = Arc::clone(&live_mode);
        let auto_ok = Arc::new(AtomicBool::new(true));
        let auto_reader = Arc::clone(&auto_ok);

        let id = FanReferenceIdentity::new("Predator PHN16-71", Some("V1.20"), Some("1.05"), None);
        let mut adapter = LiveCompassFanAdapter::new(
            id,
            Arc::new(move || Some(Arc::clone(&driver))),
            Arc::new(move || Some(*live_mode_reader.lock().unwrap())),
        )
        .with_both_fans_auto_reader(Arc::new(move || auto_reader.load(Ordering::SeqCst)));

        // Apply custom table in Balanced.
        adapter.try_apply_table(balanced, &custom_bytes).unwrap();
        assert!(adapter.has_owned_table());

        // Simulate firmware mode switch to Turbo: EC updates FANM and reloads Turbo factory table.
        *live_mode.lock().unwrap() = turbo;
        {
            let mut g = ops.lock().unwrap();
            g.ec_xram.insert(FANM_ADDR, turbo_slot as u8);
            seed_xram_slice(&mut g, QUANTA_TABLE_BASE, &turbo_factory);
        }

        // Restoring with stale Balanced wmi_mode must verify the live Turbo factory table and clear ownership.
        adapter.try_restore_factory_table(balanced, 0).unwrap();
        assert!(!adapter.has_owned_table());
        assert_eq!(
            read_xram_slice(&ops.lock().unwrap(), QUANTA_TABLE_BASE, turbo_factory.len()),
            turbo_factory
        );

        // Snapshot error detail must preserve the actual FANM mismatch instead of swallowing it.
        *live_mode.lock().unwrap() = balanced;
        let err = adapter.try_apply_table(balanced, &custom_bytes).unwrap_err();
        assert!(
            err.contains("FANM slot mismatch"),
            "expected FANM mismatch detail, got: {err}"
        );

        // Non-Auto state must still refuse table restoration.
        auto_ok.store(false, Ordering::SeqCst);
        let err = adapter.try_restore_factory_table(turbo, 0).unwrap_err();
        assert!(err.contains("OEM Auto"), "unexpected error: {err}");
    }
}
