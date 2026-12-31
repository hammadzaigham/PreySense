//! Deferred, reference-counted NVML initialization strictly gated behind passive
//! `CM_POWER_DATA` D0 checks so sleeping dGPUs are never woken.
//!
//! Ported from `PreySense.Core/Gpu/NvmlHelper.cs` and
//! `PreySense.GpuPower/Windows/NativeGpuMetrics.cs`.

use preysense_platform::try_lock_unpoisoned;
use std::ffi::c_void;
use std::fmt;
use std::sync::{Mutex, MutexGuard};

use crate::power_gate::{
    GpuPowerBaseline, GpuPowerStateProvider, NVIDIA_VENDOR_TOKEN, PowerGate, SafeLibrary,
    can_query_adapter, guard_ffi_call, native_nvidia_awake,
};

pub const NVML_SUCCESS: i32 = 0;
pub const NVML_CLOCK_GRAPHICS: i32 = 0;
pub const NVML_CLOCK_MEM: i32 = 2;
pub const NVML_TEMPERATURE_GPU: i32 = 0;

// NVML field IDs for power reconciliation.
pub const NVML_FI_DEV_POWER_AVERAGE: u32 = 185;
pub const NVML_FI_DEV_POWER_INSTANT: u32 = 186;
pub const NVML_FI_DEV_POWER_MIN_LIMIT: u32 = 187;
pub const NVML_FI_DEV_POWER_MAX_LIMIT: u32 = 188;
pub const NVML_FI_DEV_POWER_DEFAULT_LIMIT: u32 = 189;
pub const NVML_FI_DEV_POWER_CURRENT_LIMIT: u32 = 190;

/// Exact 40-byte `nvmlFieldValue_t` layout matching `NativeGpuMetrics.cs`.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct NvmlFieldValue {
    pub field_id: u32,
    pub scope_id: u32,
    pub timestamp: i64,
    pub latency_usec: i64,
    pub value_type: u32,
    pub nvml_return: i32,
    pub value_raw: u64,
}

impl fmt::Debug for NvmlFieldValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NvmlFieldValue")
            .field("field_id", &self.field_id)
            .field("value_type", &self.value_type)
            .field("nvml_return", &self.nvml_return)
            .field("value_raw", &self.value_raw)
            .finish()
    }
}

impl NvmlFieldValue {
    pub fn milliwatts_to_watts(&self) -> Option<f64> {
        if self.nvml_return != NVML_SUCCESS {
            return None;
        }
        let mw = match self.value_type {
            0 => f64::from_bits(self.value_raw),
            1 | 2 => (self.value_raw as u32) as f64,
            3 => self.value_raw as f64,
            4 => (self.value_raw as i64) as f64,
            5 => (self.value_raw as i32) as f64,
            _ => return None,
        };
        Some(mw / 1000.0)
    }
}

/// Memory usage snapshot returned by NVML in MiB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NvmlMemoryInfo {
    pub used_mb: u64,
    pub total_mb: u64,
}

/// Power-limit constraints in watts reported by NVML.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NvmlPowerRangeWatts {
    pub min_watts: f64,
    pub max_watts: f64,
}

/// Telemetry snapshot read while holding an active awake NVML lease.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NvmlTelemetrySample {
    pub temp_celsius: Option<i32>,
    pub utilization_percent: Option<i32>,
    pub graphics_clock_mhz: Option<i32>,
    pub memory_clock_mhz: Option<i32>,
    pub power_watts: Option<f32>,
    pub power_limit_watts: Option<f32>,
    pub default_limit_watts: Option<i32>,
    pub power_range_watts: Option<NvmlPowerRangeWatts>,
    pub memory_info: Option<NvmlMemoryInfo>,
    pub throttle_reasons: Option<u64>,
    pub vbios_version: Option<String>,
}

/// Formats raw NVML throttle reason bitmask into human-readable flags.
pub fn format_throttle_reasons(raw: Option<u64>) -> Option<String> {
    let bits = raw?;
    if bits == 0 {
        return Some("None active".to_string());
    }
    const NAMES: &[&str] = &[
        "GPU idle",
        "Application clocks",
        "Power cap",
        "Hardware slowdown",
        "Sync boost",
        "Thermal cap",
        "Hardware thermal",
        "Power brake",
        "Display clocks",
        "Board limit",
        "Reliability",
    ];
    let mut parts = Vec::new();
    let mut known = 0u64;
    for (i, &name) in NAMES.iter().enumerate() {
        let mask = 1u64 << i;
        known |= mask;
        if (bits & mask) != 0 {
            parts.push(name.to_string());
        }
    }
    let unknown = bits & !known;
    if unknown != 0 {
        parts.push(format!("Other 0x{unknown:X}"));
    }
    Some(parts.join(", "))
}

/// Low-level NVML API surface behind a safe trait for deterministic fake testing.
pub trait NvmlApi: Send + fmt::Debug {
    fn init(&mut self) -> Result<(), i32>;
    fn shutdown(&mut self);
    fn get_device_handle_by_index(&mut self, index: u32) -> Option<usize>;
    fn get_power_usage_mw(&mut self, device: usize) -> Option<u32>;
    fn get_default_power_limit_mw(&mut self, device: usize) -> Option<u32>;
    fn get_power_limit_constraints_mw(&mut self, device: usize) -> Option<(u32, u32)>;
    fn get_enforced_power_limit_mw(&mut self, device: usize) -> Option<u32>;
    fn get_memory_info_bytes(&mut self, device: usize) -> Option<(u64, u64)>;
    fn get_clock_mhz(&mut self, device: usize, clock_type: i32) -> Option<u32>;
    fn get_throttle_reasons(&mut self, device: usize) -> Option<u64>;
    fn get_gpu_utilization(&mut self, device: usize) -> Option<u32>;
    fn get_temperature_c(&mut self, device: usize) -> Option<u32>;
    fn get_vbios_version(&mut self, device: usize) -> Option<String>;
    /// Marks that the caller just verified passive D0 power state for the immediately
    /// following call so production APIs can skip a duplicate uncached CfgMgr32 probe.
    fn set_power_verified(&mut self, _verified: bool) {}
}

#[repr(C)]
#[derive(Default)]
struct NvmlMemoryRaw {
    total: u64,
    free: u64,
    used: u64,
}

#[repr(C)]
#[derive(Default)]
struct NvmlUtilizationRaw {
    gpu: u32,
    memory: u32,
}

/// Production Windows NVML backend loading `nvml.dll` strictly via `LOAD_LIBRARY_SEARCH_SYSTEM32`.
pub struct WindowsNvmlApi {
    lib: Option<SafeLibrary>,
    device: Option<usize>,
    initialized: bool,
    power_verified: bool,
    fn_init: Option<unsafe extern "C" fn() -> i32>,
    fn_shutdown: Option<unsafe extern "C" fn() -> i32>,
    fn_handle_by_index: Option<unsafe extern "C" fn(u32, *mut usize) -> i32>,
    fn_power_usage: Option<unsafe extern "C" fn(usize, *mut u32) -> i32>,
    fn_default_limit: Option<unsafe extern "C" fn(usize, *mut u32) -> i32>,
    fn_constraints: Option<unsafe extern "C" fn(usize, *mut u32, *mut u32) -> i32>,
    fn_enforced_limit: Option<unsafe extern "C" fn(usize, *mut u32) -> i32>,
    fn_mem_info: Option<unsafe extern "C" fn(usize, *mut NvmlMemoryRaw) -> i32>,
    fn_clock_info: Option<unsafe extern "C" fn(usize, i32, *mut u32) -> i32>,
    fn_throttle: Option<unsafe extern "C" fn(usize, *mut u64) -> i32>,
    fn_util: Option<unsafe extern "C" fn(usize, *mut NvmlUtilizationRaw) -> i32>,
    fn_temp: Option<unsafe extern "C" fn(usize, i32, *mut u32) -> i32>,
    fn_vbios: Option<unsafe extern "C" fn(usize, *mut u8, u32) -> i32>,
}

impl fmt::Debug for WindowsNvmlApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowsNvmlApi")
            .field("loaded", &self.lib.is_some())
            .finish()
    }
}

impl Default for WindowsNvmlApi {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsNvmlApi {
    pub fn new() -> Self {
        Self {
            lib: None,
            device: None,
            initialized: false,
            power_verified: false,
            fn_init: None,
            fn_shutdown: None,
            fn_handle_by_index: None,
            fn_power_usage: None,
            fn_default_limit: None,
            fn_constraints: None,
            fn_enforced_limit: None,
            fn_mem_info: None,
            fn_clock_info: None,
            fn_throttle: None,
            fn_util: None,
            fn_temp: None,
            fn_vbios: None,
        }
    }

    // The public low-level trait can also be used without NvmlManager. Do not
    // pass caller-supplied opaque handles to NVML unless we resolved them.
    fn check_device(&self, device: usize) -> Option<()> {
        (self.initialized
            && self.device == Some(device)
            && (self.power_verified || native_nvidia_awake()))
        .then_some(())
    }

    fn ensure_loaded(&mut self) -> Result<(), i32> {
        if self.lib.is_some() {
            return Ok(());
        }
        let lib = SafeLibrary::load_system32("nvml.dll", true).map_err(|_| -1)?;
        // SAFETY: Converting validated NVML C exports from System32 `nvml.dll` matching NVIDIA ABI.
        unsafe {
            let load = |sym: &str| -> Option<*const c_void> { lib.get_proc_address(sym) };
            let init = load("nvmlInit_v2").ok_or(-1)?;
            let shutdown = load("nvmlShutdown").ok_or(-1)?;
            self.fn_init = Some(std::mem::transmute::<
                *const c_void,
                unsafe extern "C" fn() -> i32,
            >(init));
            self.fn_shutdown = Some(std::mem::transmute::<
                *const c_void,
                unsafe extern "C" fn() -> i32,
            >(shutdown));
            self.fn_handle_by_index =
                load("nvmlDeviceGetHandleByIndex_v2").map(|p| std::mem::transmute(p));
            self.fn_power_usage = load("nvmlDeviceGetPowerUsage").map(|p| std::mem::transmute(p));
            self.fn_default_limit =
                load("nvmlDeviceGetPowerManagementDefaultLimit").map(|p| std::mem::transmute(p));
            self.fn_constraints = load("nvmlDeviceGetPowerManagementLimitConstraints")
                .map(|p| std::mem::transmute(p));
            self.fn_enforced_limit =
                load("nvmlDeviceGetEnforcedPowerLimit").map(|p| std::mem::transmute(p));
            self.fn_mem_info = load("nvmlDeviceGetMemoryInfo").map(|p| std::mem::transmute(p));
            self.fn_clock_info = load("nvmlDeviceGetClockInfo").map(|p| std::mem::transmute(p));
            self.fn_throttle =
                load("nvmlDeviceGetCurrentClocksThrottleReasons").map(|p| std::mem::transmute(p));
            self.fn_util = load("nvmlDeviceGetUtilizationRates").map(|p| std::mem::transmute(p));
            self.fn_temp = load("nvmlDeviceGetTemperature").map(|p| std::mem::transmute(p));
            self.fn_vbios = load("nvmlDeviceGetVbiosVersion").map(|p| std::mem::transmute(p));
        }
        self.lib = Some(lib);
        Ok(())
    }
}

impl Drop for WindowsNvmlApi {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl NvmlApi for WindowsNvmlApi {
    fn set_power_verified(&mut self, verified: bool) {
        self.power_verified = verified;
    }

    fn init(&mut self) -> Result<(), i32> {
        if self.initialized {
            return Ok(());
        }
        if !native_nvidia_awake() {
            return Err(-1);
        }
        self.ensure_loaded()?;
        let func = self.fn_init.ok_or(-1)?;
        if !native_nvidia_awake() {
            return Err(-1);
        }
        // SAFETY: Valid `nvmlInit_v2` function pointer inside pinned `self.lib`.
        let rc = guard_ffi_call(-1, || unsafe { func() });
        if rc == NVML_SUCCESS {
            self.initialized = true;
            Ok(())
        } else {
            Err(rc)
        }
    }

    fn shutdown(&mut self) {
        if !self.initialized {
            return;
        }
        self.initialized = false;
        self.device = None;
        if let Some(func) = self.fn_shutdown {
            // SAFETY: Paired with a successful `nvmlInit_v2`; errors intentionally swallowed on teardown.
            let _ = guard_ffi_call(-1, || unsafe { func() });
        }
    }

    fn get_device_handle_by_index(&mut self, index: u32) -> Option<usize> {
        let func = self.fn_handle_by_index?;
        if !self.initialized || !native_nvidia_awake() {
            return None;
        }
        let mut handle = 0usize;
        // SAFETY: Valid NVML handle lookup with writable out pointer.
        let rc = guard_ffi_call(-1, || unsafe { func(index, &mut handle) });
        let handle = (rc == NVML_SUCCESS && handle != 0).then_some(handle)?;
        self.device = Some(handle);
        Some(handle)
    }

    fn get_power_usage_mw(&mut self, device: usize) -> Option<u32> {
        let func = self.fn_power_usage?;
        self.check_device(device)?;
        let mut out = 0u32;
        // SAFETY: Valid device handle and writable u32 out pointer.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut out) });
        (rc == NVML_SUCCESS).then_some(out)
    }

    fn get_default_power_limit_mw(&mut self, device: usize) -> Option<u32> {
        let func = self.fn_default_limit?;
        self.check_device(device)?;
        let mut out = 0u32;
        // SAFETY: Valid device handle and writable u32 out pointer.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut out) });
        (rc == NVML_SUCCESS).then_some(out)
    }

    fn get_power_limit_constraints_mw(&mut self, device: usize) -> Option<(u32, u32)> {
        let func = self.fn_constraints?;
        self.check_device(device)?;
        let (mut min, mut max) = (0u32, 0u32);
        // SAFETY: Valid device handle and writable min/max out pointers.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut min, &mut max) });
        (rc == NVML_SUCCESS && min > 0 && max >= min).then_some((min, max))
    }

    fn get_enforced_power_limit_mw(&mut self, device: usize) -> Option<u32> {
        let func = self.fn_enforced_limit?;
        self.check_device(device)?;
        let mut out = 0u32;
        // SAFETY: Valid device handle and writable u32 out pointer.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut out) });
        (rc == NVML_SUCCESS).then_some(out)
    }

    fn get_memory_info_bytes(&mut self, device: usize) -> Option<(u64, u64)> {
        let func = self.fn_mem_info?;
        self.check_device(device)?;
        let mut mem = NvmlMemoryRaw::default();
        // SAFETY: Valid device handle and exact `nvmlMemory_t` layout.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut mem) });
        (rc == NVML_SUCCESS && mem.total > 0).then_some((mem.used, mem.total))
    }

    fn get_clock_mhz(&mut self, device: usize, clock_type: i32) -> Option<u32> {
        let func = self.fn_clock_info?;
        self.check_device(device)?;
        let mut out = 0u32;
        // SAFETY: Valid device handle and writable u32 out pointer.
        let rc = guard_ffi_call(-1, || unsafe { func(device, clock_type, &mut out) });
        (rc == NVML_SUCCESS).then_some(out)
    }

    fn get_throttle_reasons(&mut self, device: usize) -> Option<u64> {
        let func = self.fn_throttle?;
        self.check_device(device)?;
        let mut out = 0u64;
        // SAFETY: Valid device handle and writable u64 out pointer.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut out) });
        (rc == NVML_SUCCESS).then_some(out)
    }

    fn get_gpu_utilization(&mut self, device: usize) -> Option<u32> {
        let func = self.fn_util?;
        self.check_device(device)?;
        let mut util = NvmlUtilizationRaw::default();
        // SAFETY: Valid device handle and exact `nvmlUtilization_t` layout.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut util) });
        (rc == NVML_SUCCESS).then_some(util.gpu)
    }

    fn get_temperature_c(&mut self, device: usize) -> Option<u32> {
        let func = self.fn_temp?;
        self.check_device(device)?;
        let mut out = 0u32;
        // SAFETY: Valid device handle and writable u32 out pointer.
        let rc = guard_ffi_call(-1, || unsafe {
            func(device, NVML_TEMPERATURE_GPU, &mut out)
        });
        (rc == NVML_SUCCESS).then_some(out)
    }

    fn get_vbios_version(&mut self, device: usize) -> Option<String> {
        let func = self.fn_vbios?;
        self.check_device(device)?;
        let mut buf = [0u8; 32];
        // SAFETY: Valid device handle and 32-byte writable ASCII buffer.
        let rc = guard_ffi_call(-1, || unsafe {
            func(device, buf.as_mut_ptr(), buf.len() as u32)
        });
        if rc != NVML_SUCCESS {
            return None;
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let s = String::from_utf8_lossy(&buf[..end]).trim().to_string();
        (!s.is_empty()).then_some(s)
    }
}

struct NvmlManagerState<A: NvmlApi> {
    api: A,
    initialized: bool,
    cached_device: Option<(u32, usize)>,
    cached_vbios: Option<(usize, String)>,
    cached_default_limit_mw: Option<(usize, Option<u32>)>,
    cached_power_range_mw: Option<(usize, Option<(u32, u32)>)>,
}

#[derive(Default)]
struct Leases {
    generation: u64,
    count: usize,
}

impl<A: NvmlApi> NvmlManagerState<A> {
    fn shutdown(&mut self) {
        self.cached_device = None;
        self.cached_vbios = None;
        self.cached_default_limit_mw = None;
        self.cached_power_range_mw = None;
        if std::mem::take(&mut self.initialized) {
            self.api.shutdown();
        }
    }
}

/// Deferred, reference-counted NVML manager strictly checking passive `PowerGate` D0 state
/// before initializing or calling into NVML.
pub struct NvmlManager<A: NvmlApi> {
    inner: Mutex<NvmlManagerState<A>>,
    // Only counters are protected here. Never hold this across a provider call.
    leases: Mutex<Leases>,
}

impl<A: NvmlApi> fmt::Debug for NvmlManager<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NvmlManager")
            .field("ref_count", &self.ref_count())
            .field("initialized", &self.is_initialized())
            .finish()
    }
}

impl<A: NvmlApi> NvmlManager<A> {
    /// Constructing `NvmlManager` performs zero NVML calls and never wakes a sleeping dGPU.
    pub fn new(api: A) -> Self {
        Self {
            inner: Mutex::new(NvmlManagerState {
                api,
                initialized: false,
                cached_device: None,
                cached_vbios: None,
                cached_default_limit_mw: None,
                cached_power_range_mw: None,
            }),
            leases: Mutex::default(),
        }
    }

    fn leases(&self) -> MutexGuard<'_, Leases> {
        self.leases.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn ref_count(&self) -> usize {
        self.leases().count
    }

    pub fn is_initialized(&self) -> bool {
        self.ref_count() > 0
    }

    // Release the transport under the counter lock, or drain a deferred
    // shutdown ourselves. No competing call can slip between those decisions.
    fn access(&self) -> Option<NvmlAccess<'_, A>> {
        let leases = self.leases();
        Some(NvmlAccess {
            manager: self,
            generation: leases.generation,
            state: Some(try_lock_unpoisoned(&self.inner)?),
        })
    }

    pub fn acquire_if_awake<'a, P: GpuPowerStateProvider>(
        &'a self,
        power_gate: &'a PowerGate<P>,
        allow_wake: bool,
    ) -> Option<NvmlLease<'a, A>> {
        let mut access = self.access()?;
        let generation = access.generation;
        if !power_gate.can_query_nvidia(allow_wake).0 {
            self.force_shutdown();
            return None;
        }
        if generation != self.leases().generation {
            return None;
        }
        let st = access.state.as_mut()?;
        if !st.initialized {
            st.api.init().ok()?;
            st.initialized = true;
        }
        let mut leases = self.leases();
        if leases.generation != generation {
            return None;
        }
        leases.count += 1;
        Some(NvmlLease {
            manager: self,
            generation,
            provider: power_gate.provider(),
            allow_wake,
        })
    }

    fn release_lease(&self, generation: Option<u64>) {
        let mut leases = self.leases();
        if let Some(generation) = generation {
            if generation != leases.generation {
                return;
            }
            leases.count -= 1;
            if leases.count != 0 {
                return;
            }
        } else {
            leases.generation = leases.generation.wrapping_add(1);
            leases.count = 0;
        }
        let state = try_lock_unpoisoned(&self.inner);
        drop(leases);
        if let Some(mut st) = state {
            st.shutdown();
        }
    }

    /// Invalidates outstanding leases immediately. A busy reader pairs shutdown
    /// with initialization on its way out, never concurrently with a query.
    pub fn force_shutdown(&self) {
        self.release_lease(None);
    }

    fn resolve_device_locked(st: &mut NvmlManagerState<A>, gpu_index: u32) -> Option<usize> {
        if !st.initialized {
            return None;
        }
        if let Some((idx, handle)) = st.cached_device
            && idx == gpu_index
        {
            return Some(handle);
        }
        let handle = st.api.get_device_handle_by_index(gpu_index)?;
        st.cached_device = Some((gpu_index, handle));
        Some(handle)
    }
}

struct NvmlAccess<'a, A: NvmlApi> {
    manager: &'a NvmlManager<A>,
    generation: u64,
    state: Option<MutexGuard<'a, NvmlManagerState<A>>>,
}

impl<A: NvmlApi> Drop for NvmlAccess<'_, A> {
    fn drop(&mut self) {
        let leases = self.manager.leases();
        if leases.count == 0 {
            drop(leases);
            if let Some(st) = self.state.as_mut() {
                st.shutdown();
            }
        } else {
            drop(self.state.take());
        }
    }
}

/// Active reference-counted NVML lease obtained only after passing the passive D0 gate.
/// Dropping the last lease calls `nvmlShutdown()` so RTD3 sleep can re-engage.
pub struct NvmlLease<'a, A: NvmlApi> {
    manager: &'a NvmlManager<A>,
    generation: u64,
    provider: &'a dyn GpuPowerStateProvider,
    allow_wake: bool,
}

impl<A: NvmlApi> fmt::Debug for NvmlLease<'_, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NvmlLease").finish()
    }
}

impl<A: NvmlApi> NvmlLease<'_, A> {
    fn check_power(&self) -> Option<()> {
        if self.generation != self.manager.leases().generation {
            return None;
        }
        let state = self.provider.query_display_power_state(NVIDIA_VENDOR_TOKEN);
        if !can_query_adapter(state, self.allow_wake) {
            self.manager.force_shutdown();
            return None;
        }
        (self.generation == self.manager.leases().generation).then_some(())
    }

    pub fn sample_telemetry(&self, gpu_index: u32) -> Option<NvmlTelemetrySample> {
        self.sample_sensors(gpu_index, true)
    }

    /// Fan-only demand and Advanced Optimus return need no power, clock or firmware calls.
    pub fn sample_temperature_c(&self, gpu_index: u32) -> Option<i32> {
        let mut access = self.manager.access()?;
        self.check_power()?;
        let st = access.state.as_mut()?;
        let dev = NvmlManager::resolve_device_locked(st, gpu_index)?;
        self.check_power()?;
        let temp = st.api.get_temperature_c(dev)?;
        (self.generation == self.manager.leases().generation && (1..=125).contains(&temp))
            .then_some(temp as i32)
    }

    /// Periodic telemetry can omit the firmware string once the caller has cached it.
    pub fn sample_sensors(
        &self,
        gpu_index: u32,
        include_vbios: bool,
    ) -> Option<NvmlTelemetrySample> {
        let mut access = self.manager.access()?;
        self.check_power()?;
        let st = access.state.as_mut()?;
        struct PowerVerifiedGuard<'a, A: NvmlApi>(&'a mut NvmlManagerState<A>);
        impl<A: NvmlApi> Drop for PowerVerifiedGuard<'_, A> {
            fn drop(&mut self) {
                self.0.api.set_power_verified(false);
            }
        }
        st.api.set_power_verified(true);
        let guard = PowerVerifiedGuard(st);
        let st = &mut *guard.0;
        let dev = NvmlManager::resolve_device_locked(st, gpu_index)?;
        self.check_power()?;
        let temp_celsius = st.api.get_temperature_c(dev).map(|v| v as i32);
        self.check_power()?;
        let utilization_percent = st.api.get_gpu_utilization(dev).map(|v| v as i32);
        self.check_power()?;
        let graphics_clock_mhz = st
            .api
            .get_clock_mhz(dev, NVML_CLOCK_GRAPHICS)
            .map(|v| v as i32);
        self.check_power()?;
        let memory_clock_mhz = st.api.get_clock_mhz(dev, NVML_CLOCK_MEM).map(|v| v as i32);
        self.check_power()?;
        let power_watts = st
            .api
            .get_power_usage_mw(dev)
            .filter(|&mw| mw <= 600_000)
            .map(|mw| mw as f32 / 1000.0);
        self.check_power()?;
        let power_limit_watts = st
            .api
            .get_enforced_power_limit_mw(dev)
            .filter(|&mw| mw > 0 && mw <= 600_000)
            .map(|mw| mw as f32 / 1000.0);
        let default_limit_mw = match st.cached_default_limit_mw {
            Some((cached_dev, val)) if cached_dev == dev => val,
            _ => {
                self.check_power()?;
                let val = st.api.get_default_power_limit_mw(dev);
                st.cached_default_limit_mw = Some((dev, val));
                val
            }
        };
        let default_limit_watts = default_limit_mw.and_then(GpuPowerBaseline::from_milliwatts);
        let power_range_mw = match st.cached_power_range_mw {
            Some((cached_dev, val)) if cached_dev == dev => val,
            _ => {
                self.check_power()?;
                let val = st.api.get_power_limit_constraints_mw(dev);
                st.cached_power_range_mw = Some((dev, val));
                val
            }
        };
        let power_range_watts = power_range_mw.map(|(min_mw, max_mw)| NvmlPowerRangeWatts {
            min_watts: min_mw as f64 / 1000.0,
            max_watts: max_mw as f64 / 1000.0,
        });
        self.check_power()?;
        let memory_info = st.api.get_memory_info_bytes(dev).map(|(used, total)| {
            const MB: u64 = 1024 * 1024;
            NvmlMemoryInfo {
                used_mb: used / MB,
                total_mb: total / MB,
            }
        });
        self.check_power()?;
        let throttle_reasons = st.api.get_throttle_reasons(dev);
        let vbios_version = match st.cached_vbios {
            _ if !include_vbios => None,
            Some((cached_dev, ref v)) if cached_dev == dev => Some(v.clone()),
            _ => {
                self.check_power()?;
                let v = st.api.get_vbios_version(dev);
                if let Some(ref s) = v {
                    st.cached_vbios = Some((dev, s.clone()));
                }
                v
            }
        };

        let sample = NvmlTelemetrySample {
            temp_celsius,
            utilization_percent,
            graphics_clock_mhz,
            memory_clock_mhz,
            power_watts,
            power_limit_watts,
            default_limit_watts,
            power_range_watts,
            memory_info,
            throttle_reasons,
            vbios_version,
        };
        (self.generation == self.manager.leases().generation
            && sample != NvmlTelemetrySample::default())
        .then_some(sample)
    }

    pub fn get_power_limit_range_watts(&self, gpu_index: u32) -> Option<NvmlPowerRangeWatts> {
        let mut access = self.manager.access()?;
        self.check_power()?;
        let st = access.state.as_mut()?;
        let dev = NvmlManager::resolve_device_locked(st, gpu_index)?;
        self.check_power()?;
        let (min_mw, max_mw) = st.api.get_power_limit_constraints_mw(dev)?;
        if self.generation != self.manager.leases().generation {
            return None;
        }
        Some(NvmlPowerRangeWatts {
            min_watts: min_mw as f64 / 1000.0,
            max_watts: max_mw as f64 / 1000.0,
        })
    }

    pub fn get_default_power_limit_watts(&self, gpu_index: u32) -> Option<i32> {
        let mut access = self.manager.access()?;
        self.check_power()?;
        let st = access.state.as_mut()?;
        let dev = NvmlManager::resolve_device_locked(st, gpu_index)?;
        let default_limit_mw = match st.cached_default_limit_mw {
            Some((cached_dev, val)) if cached_dev == dev => val,
            _ => {
                self.check_power()?;
                let val = st.api.get_default_power_limit_mw(dev);
                st.cached_default_limit_mw = Some((dev, val));
                val
            }
        };
        if self.generation != self.manager.leases().generation {
            return None;
        }
        default_limit_mw.and_then(GpuPowerBaseline::from_milliwatts)
    }

    pub fn get_vbios_version(&self, gpu_index: u32) -> Option<String> {
        let mut access = self.manager.access()?;
        self.check_power()?;
        let st = access.state.as_mut()?;
        let dev = NvmlManager::resolve_device_locked(st, gpu_index)?;
        self.check_power()?;
        let vbios = st.api.get_vbios_version(dev)?;
        (self.generation == self.manager.leases().generation).then_some(vbios)
    }
}

impl<A: NvmlApi> Drop for NvmlLease<'_, A> {
    fn drop(&mut self) {
        self.manager.release_lease(Some(self.generation));
    }
}

/// Deterministic fake [`NvmlApi`] recording every call for sleep-gating verification.
#[derive(Debug, Default)]
pub struct FakeNvmlApi {
    pub init_calls: usize,
    pub shutdown_calls: usize,
    pub query_calls: usize,
    pub temp_c: u32,
    pub util_pct: u32,
    pub gfx_clock_mhz: u32,
    pub mem_clock_mhz: u32,
    pub power_mw: u32,
    pub enforced_mw: u32,
    pub default_mw: u32,
    pub min_mw: u32,
    pub max_mw: u32,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub throttle_reasons: u64,
    pub vbios: String,
}

impl NvmlApi for FakeNvmlApi {
    fn init(&mut self) -> Result<(), i32> {
        self.init_calls += 1;
        Ok(())
    }
    fn shutdown(&mut self) {
        self.shutdown_calls += 1;
    }
    fn get_device_handle_by_index(&mut self, _index: u32) -> Option<usize> {
        self.query_calls += 1;
        Some(0x1001)
    }
    fn get_power_usage_mw(&mut self, _device: usize) -> Option<u32> {
        self.query_calls += 1;
        Some(self.power_mw)
    }
    fn get_default_power_limit_mw(&mut self, _device: usize) -> Option<u32> {
        Some(self.default_mw)
    }
    fn get_power_limit_constraints_mw(&mut self, _device: usize) -> Option<(u32, u32)> {
        (self.min_mw > 0 && self.max_mw >= self.min_mw).then_some((self.min_mw, self.max_mw))
    }
    fn get_enforced_power_limit_mw(&mut self, _device: usize) -> Option<u32> {
        Some(self.enforced_mw)
    }
    fn get_memory_info_bytes(&mut self, _device: usize) -> Option<(u64, u64)> {
        (self.mem_total_bytes > 0).then_some((self.mem_used_bytes, self.mem_total_bytes))
    }
    fn get_clock_mhz(&mut self, _device: usize, clock_type: i32) -> Option<u32> {
        match clock_type {
            NVML_CLOCK_GRAPHICS => Some(self.gfx_clock_mhz),
            NVML_CLOCK_MEM => Some(self.mem_clock_mhz),
            _ => None,
        }
    }
    fn get_throttle_reasons(&mut self, _device: usize) -> Option<u64> {
        Some(self.throttle_reasons)
    }
    fn get_gpu_utilization(&mut self, _device: usize) -> Option<u32> {
        Some(self.util_pct)
    }
    fn get_temperature_c(&mut self, _device: usize) -> Option<u32> {
        Some(self.temp_c)
    }
    fn get_vbios_version(&mut self, _device: usize) -> Option<String> {
        (!self.vbios.is_empty()).then(|| self.vbios.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power_gate::{FakePowerStateProvider, POWER_DEVICE_D0, POWER_DEVICE_D3};

    #[test]
    fn d3_sleep_gate_guarantees_zero_nvml_calls() {
        let gate = PowerGate::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        )));
        let mgr = NvmlManager::new(FakeNvmlApi::default());

        assert!(mgr.acquire_if_awake(&gate, false).is_none());
        assert!(!mgr.is_initialized());
        let st = mgr.inner.lock().unwrap();
        assert_eq!(st.api.init_calls, 0);
        assert_eq!(st.api.shutdown_calls, 0);
        assert_eq!(st.api.query_calls, 0);
    }

    #[test]
    fn sleep_mid_sample_stops_nvml_dispatch_and_invalidates_the_lease() {
        let provider = FakePowerStateProvider::with_power_state(Some(POWER_DEVICE_D0));
        provider.state.lock().unwrap().sleep_after_queries = Some(3);
        let gate = PowerGate::new(provider);
        let mgr = NvmlManager::new(FakeNvmlApi::default());
        let lease = mgr.acquire_if_awake(&gate, false).unwrap();
        assert!(lease.sample_telemetry(0).is_none());
        assert_eq!(gate.provider().state.lock().unwrap().query_count, 4);
        assert_eq!(mgr.ref_count(), 0);
        let state = mgr.inner.lock().unwrap();
        assert_eq!(state.api.query_calls, 1);
        assert_eq!(state.api.shutdown_calls, 1);
    }

    #[test]
    fn reference_counted_nvml_leases_init_once_and_shutdown_on_last_drop() {
        let gate = PowerGate::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D0,
        )));
        let mgr = NvmlManager::new(FakeNvmlApi {
            temp_c: 64,
            util_pct: 78,
            gfx_clock_mhz: 2100,
            mem_clock_mhz: 9000,
            power_mw: 85_500,
            enforced_mw: 115_000,
            default_mw: 115_000,
            min_mw: 5_000,
            max_mw: 140_000,
            mem_used_bytes: 2048 * 1024 * 1024,
            mem_total_bytes: 8192 * 1024 * 1024,
            throttle_reasons: 0b100,
            vbios: "95.07.12".into(),
            ..Default::default()
        });

        {
            let lease1 = mgr.acquire_if_awake(&gate, false).unwrap();
            let lease2 = mgr.acquire_if_awake(&gate, false).unwrap();
            assert_eq!(mgr.ref_count(), 2);
            let sample = lease1.sample_telemetry(0).unwrap();
            assert_eq!(sample.vbios_version.as_deref(), Some("95.07.12"));
            assert!(
                lease2
                    .sample_sensors(0, false)
                    .unwrap()
                    .vbios_version
                    .is_none()
            );
            assert_eq!(sample.temp_celsius, Some(64));
            assert_eq!(sample.utilization_percent, Some(78));
            assert_eq!(sample.graphics_clock_mhz, Some(2100));
            assert_eq!(sample.memory_clock_mhz, Some(9000));
            assert_eq!(sample.power_watts, Some(85.5));
            assert_eq!(sample.default_limit_watts, Some(115));
            assert_eq!(lease1.get_default_power_limit_watts(0), Some(115));
            assert_eq!(
                sample.power_range_watts,
                Some(NvmlPowerRangeWatts {
                    min_watts: 5.0,
                    max_watts: 140.0
                })
            );
            assert_eq!(
                sample.memory_info,
                Some(NvmlMemoryInfo {
                    used_mb: 2048,
                    total_mb: 8192
                })
            );
            assert_eq!(
                format_throttle_reasons(sample.throttle_reasons).as_deref(),
                Some("Power cap")
            );
            drop(lease2);
            assert_eq!(mgr.ref_count(), 1);
            assert!(mgr.is_initialized());
        }

        assert_eq!(mgr.ref_count(), 0);
        assert!(!mgr.is_initialized());
        let st = mgr.inner.lock().unwrap();
        assert_eq!(st.api.init_calls, 1);
        assert_eq!(st.api.shutdown_calls, 1);
    }

    #[test]
    fn lease_cannot_outlive_power_or_release_a_new_generation() {
        let gate = PowerGate::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D0,
        )));
        let mgr = NvmlManager::new(FakeNvmlApi::default());
        let old = mgr.acquire_if_awake(&gate, false).unwrap();
        gate.provider().set_power_state(Some(POWER_DEVICE_D3));
        assert!(old.sample_telemetry(0).is_none());
        assert_eq!(mgr.inner.lock().unwrap().api.query_calls, 0);
        gate.provider().set_power_state(Some(POWER_DEVICE_D0));
        let new = mgr.acquire_if_awake(&gate, false).unwrap();
        assert!(old.get_power_limit_range_watts(0).is_none());
        drop(old);
        assert_eq!(mgr.ref_count(), 1);
        drop(new);
        assert_eq!(mgr.inner.lock().unwrap().api.shutdown_calls, 2);
    }

    #[test]
    fn shutdown_during_stalled_access_is_deferred_and_exclusive() {
        let gate = PowerGate::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D0,
        )));
        let mgr = NvmlManager::new(FakeNvmlApi::default());
        let lease = mgr.acquire_if_awake(&gate, false).unwrap();
        let access = mgr.access().unwrap();
        mgr.force_shutdown();
        assert_eq!(mgr.ref_count(), 0);
        assert!(lease.sample_telemetry(0).is_none());
        assert!(mgr.acquire_if_awake(&gate, false).is_none());
        assert_eq!(access.state.as_ref().unwrap().api.shutdown_calls, 0);
        drop(access);
        drop(lease);
        assert_eq!(mgr.inner.lock().unwrap().api.shutdown_calls, 1);
    }

    #[test]
    fn windows_nvml_api_tracks_init_state_to_prevent_unpaired_shutdown() {
        let mut api = WindowsNvmlApi::new();
        assert!(!api.initialized);
        // Calling shutdown without a prior successful init must be a no-op.
        api.shutdown();
        assert!(!api.initialized);
        drop(api);
    }

    #[test]
    fn nvml_field_value_size_is_40_bytes_and_decodes_milliwatts() {
        assert_eq!(std::mem::size_of::<NvmlFieldValue>(), 40);
        let fv_u = NvmlFieldValue {
            field_id: NVML_FI_DEV_POWER_AVERAGE,
            scope_id: 0,
            timestamp: 0,
            latency_usec: 0,
            value_type: 1,
            nvml_return: 0,
            value_raw: 85_000,
        };
        assert_eq!(fv_u.milliwatts_to_watts(), Some(85.0));
        let fv_err = NvmlFieldValue {
            nvml_return: -1,
            ..fv_u
        };
        assert_eq!(fv_err.milliwatts_to_watts(), None);
    }
}
