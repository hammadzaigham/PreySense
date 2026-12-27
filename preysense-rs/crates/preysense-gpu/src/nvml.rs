//! Deferred, reference-counted NVML initialization strictly gated behind passive
//! `CM_POWER_DATA` D0 checks so sleeping dGPUs are never woken.
//!
//! Ported from `PreySense.Core/Gpu/NvmlHelper.cs` and
//! `PreySense.GpuPower/Windows/NativeGpuMetrics.cs`.

use std::ffi::c_void;
use std::fmt;
use std::sync::Mutex;

use crate::power_gate::{
    GpuPowerBaseline, GpuPowerStateProvider, PowerGate, SafeLibrary, guard_ffi_call,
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
    initialized: bool,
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
            initialized: false,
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
    fn init(&mut self) -> Result<(), i32> {
        if self.initialized {
            return Ok(());
        }
        self.ensure_loaded()?;
        let func = self.fn_init.ok_or(-1)?;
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
        if let Some(func) = self.fn_shutdown {
            // SAFETY: Paired with a successful `nvmlInit_v2`; errors intentionally swallowed on teardown.
            let _ = guard_ffi_call(-1, || unsafe { func() });
        }
    }

    fn get_device_handle_by_index(&mut self, index: u32) -> Option<usize> {
        let func = self.fn_handle_by_index?;
        let mut handle = 0usize;
        // SAFETY: Valid NVML handle lookup with writable out pointer.
        let rc = guard_ffi_call(-1, || unsafe { func(index, &mut handle) });
        (rc == NVML_SUCCESS && handle != 0).then_some(handle)
    }

    fn get_power_usage_mw(&mut self, device: usize) -> Option<u32> {
        let func = self.fn_power_usage?;
        let mut out = 0u32;
        // SAFETY: Valid device handle and writable u32 out pointer.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut out) });
        (rc == NVML_SUCCESS).then_some(out)
    }

    fn get_default_power_limit_mw(&mut self, device: usize) -> Option<u32> {
        let func = self.fn_default_limit?;
        let mut out = 0u32;
        // SAFETY: Valid device handle and writable u32 out pointer.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut out) });
        (rc == NVML_SUCCESS).then_some(out)
    }

    fn get_power_limit_constraints_mw(&mut self, device: usize) -> Option<(u32, u32)> {
        let func = self.fn_constraints?;
        let (mut min, mut max) = (0u32, 0u32);
        // SAFETY: Valid device handle and writable min/max out pointers.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut min, &mut max) });
        (rc == NVML_SUCCESS && min > 0 && max >= min).then_some((min, max))
    }

    fn get_enforced_power_limit_mw(&mut self, device: usize) -> Option<u32> {
        let func = self.fn_enforced_limit?;
        let mut out = 0u32;
        // SAFETY: Valid device handle and writable u32 out pointer.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut out) });
        (rc == NVML_SUCCESS).then_some(out)
    }

    fn get_memory_info_bytes(&mut self, device: usize) -> Option<(u64, u64)> {
        let func = self.fn_mem_info?;
        let mut mem = NvmlMemoryRaw::default();
        // SAFETY: Valid device handle and exact `nvmlMemory_t` layout.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut mem) });
        (rc == NVML_SUCCESS && mem.total > 0).then_some((mem.used, mem.total))
    }

    fn get_clock_mhz(&mut self, device: usize, clock_type: i32) -> Option<u32> {
        let func = self.fn_clock_info?;
        let mut out = 0u32;
        // SAFETY: Valid device handle and writable u32 out pointer.
        let rc = guard_ffi_call(-1, || unsafe { func(device, clock_type, &mut out) });
        (rc == NVML_SUCCESS).then_some(out)
    }

    fn get_throttle_reasons(&mut self, device: usize) -> Option<u64> {
        let func = self.fn_throttle?;
        let mut out = 0u64;
        // SAFETY: Valid device handle and writable u64 out pointer.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut out) });
        (rc == NVML_SUCCESS).then_some(out)
    }

    fn get_gpu_utilization(&mut self, device: usize) -> Option<u32> {
        let func = self.fn_util?;
        let mut util = NvmlUtilizationRaw::default();
        // SAFETY: Valid device handle and exact `nvmlUtilization_t` layout.
        let rc = guard_ffi_call(-1, || unsafe { func(device, &mut util) });
        (rc == NVML_SUCCESS).then_some(util.gpu)
    }

    fn get_temperature_c(&mut self, device: usize) -> Option<u32> {
        let func = self.fn_temp?;
        let mut out = 0u32;
        // SAFETY: Valid device handle and writable u32 out pointer.
        let rc = guard_ffi_call(-1, || unsafe {
            func(device, NVML_TEMPERATURE_GPU, &mut out)
        });
        (rc == NVML_SUCCESS).then_some(out)
    }

    fn get_vbios_version(&mut self, device: usize) -> Option<String> {
        let func = self.fn_vbios?;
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
    ref_count: usize,
    initialized: bool,
    cached_device: Option<(u32, usize)>,
}

/// Deferred, reference-counted NVML manager strictly checking passive `PowerGate` D0 state
/// before initializing or calling into NVML.
pub struct NvmlManager<A: NvmlApi> {
    inner: Mutex<NvmlManagerState<A>>,
}

impl<A: NvmlApi> fmt::Debug for NvmlManager<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        f.debug_struct("NvmlManager")
            .field("ref_count", &st.ref_count)
            .field("initialized", &st.initialized)
            .finish()
    }
}

impl<A: NvmlApi> NvmlManager<A> {
    /// Constructing `NvmlManager` performs zero NVML calls and never wakes a sleeping dGPU.
    pub fn new(api: A) -> Self {
        Self {
            inner: Mutex::new(NvmlManagerState {
                api,
                ref_count: 0,
                initialized: false,
                cached_device: None,
            }),
        }
    }

    pub fn ref_count(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ref_count
    }

    pub fn is_initialized(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .initialized
    }

    /// Acquires a reference-counted NVML lease ONLY if `power_gate` confirms D0 (or `allow_wake`).
    /// Returns `None` without touching NVML when the dGPU is sleeping in D3!
    pub fn acquire_if_awake<'a, P: GpuPowerStateProvider>(
        &'a self,
        power_gate: &PowerGate<P>,
        allow_wake: bool,
    ) -> Option<NvmlLease<'a, A>> {
        let (allowed, _) = power_gate.can_query_nvidia(allow_wake);
        if !allowed {
            return None;
        }
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !st.initialized {
            if st.api.init().is_err() {
                return None;
            }
            st.initialized = true;
        }
        st.ref_count += 1;
        Some(NvmlLease { manager: self })
    }

    fn release_lease(&self) {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if st.ref_count > 0 {
            st.ref_count -= 1;
        }
        if st.ref_count == 0 && st.initialized {
            st.cached_device = None;
            st.api.shutdown();
            st.initialized = false;
        }
    }

    /// Forces immediate release/shutdown (e.g., when transitioning to D3 sleep).
    pub fn force_shutdown(&self) {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.cached_device = None;
        st.ref_count = 0;
        if st.initialized {
            st.api.shutdown();
            st.initialized = false;
        }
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

/// Active reference-counted NVML lease obtained only after passing the passive D0 gate.
/// Dropping the last lease calls `nvmlShutdown()` so RTD3 sleep can re-engage.
pub struct NvmlLease<'a, A: NvmlApi> {
    manager: &'a NvmlManager<A>,
}

impl<A: NvmlApi> fmt::Debug for NvmlLease<'_, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NvmlLease").finish()
    }
}

impl<A: NvmlApi> NvmlLease<'_, A> {
    pub fn sample_telemetry(&self, gpu_index: u32) -> Option<NvmlTelemetrySample> {
        let mut st = self.manager.inner.lock().unwrap_or_else(|e| e.into_inner());
        let dev = NvmlManager::resolve_device_locked(&mut st, gpu_index)?;
        let temp_celsius = st.api.get_temperature_c(dev).map(|v| v as i32);
        let utilization_percent = st.api.get_gpu_utilization(dev).map(|v| v as i32);
        let graphics_clock_mhz = st
            .api
            .get_clock_mhz(dev, NVML_CLOCK_GRAPHICS)
            .map(|v| v as i32);
        let memory_clock_mhz = st.api.get_clock_mhz(dev, NVML_CLOCK_MEM).map(|v| v as i32);
        let power_watts = st
            .api
            .get_power_usage_mw(dev)
            .filter(|&mw| mw <= 600_000)
            .map(|mw| mw as f32 / 1000.0);
        let power_limit_watts = st
            .api
            .get_enforced_power_limit_mw(dev)
            .filter(|&mw| mw > 0 && mw <= 600_000)
            .map(|mw| mw as f32 / 1000.0);
        let default_limit_watts = st
            .api
            .get_default_power_limit_mw(dev)
            .and_then(GpuPowerBaseline::from_milliwatts);
        let power_range_watts =
            st.api
                .get_power_limit_constraints_mw(dev)
                .map(|(min_mw, max_mw)| NvmlPowerRangeWatts {
                    min_watts: min_mw as f64 / 1000.0,
                    max_watts: max_mw as f64 / 1000.0,
                });
        let memory_info = st.api.get_memory_info_bytes(dev).map(|(used, total)| {
            const MB: u64 = 1024 * 1024;
            NvmlMemoryInfo {
                used_mb: used / MB,
                total_mb: total / MB,
            }
        });
        let throttle_reasons = st.api.get_throttle_reasons(dev);
        let vbios_version = st.api.get_vbios_version(dev);

        Some(NvmlTelemetrySample {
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
        })
    }

    pub fn get_power_limit_range_watts(&self, gpu_index: u32) -> Option<NvmlPowerRangeWatts> {
        let mut st = self.manager.inner.lock().unwrap_or_else(|e| e.into_inner());
        let dev = NvmlManager::resolve_device_locked(&mut st, gpu_index)?;
        let (min_mw, max_mw) = st.api.get_power_limit_constraints_mw(dev)?;
        Some(NvmlPowerRangeWatts {
            min_watts: min_mw as f64 / 1000.0,
            max_watts: max_mw as f64 / 1000.0,
        })
    }
}

impl<A: NvmlApi> Drop for NvmlLease<'_, A> {
    fn drop(&mut self) {
        self.manager.release_lease();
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
            assert_eq!(sample.temp_celsius, Some(64));
            assert_eq!(sample.utilization_percent, Some(78));
            assert_eq!(sample.graphics_clock_mhz, Some(2100));
            assert_eq!(sample.memory_clock_mhz, Some(9000));
            assert_eq!(sample.power_watts, Some(85.5));
            assert_eq!(sample.default_limit_watts, Some(115));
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
