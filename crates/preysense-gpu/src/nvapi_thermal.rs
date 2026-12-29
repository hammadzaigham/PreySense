//! Deferred NVAPI GPU hotspot and memory junction thermal reading strictly gated
//! behind passive `CM_POWER_DATA` D0 checks, with sleep-safe reset/shutdown.
//!
//! Ported from `PreySense.Core/Gpu/NvapiThermal.cs`.

use preysense_platform::try_lock_unpoisoned;
use std::ffi::c_void;
use std::fmt;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use crate::power_gate::{GpuPowerStateProvider, PowerGate, guard_ffi_call, native_nvidia_awake};

pub const NVAPI_ID_INITIALIZE: u32 = 0x0150_E828;
pub const NVAPI_ID_ENUM_PHYSICAL_GPUS: u32 = 0xE5AC_921F;
pub const NVAPI_ID_READ_SENSORS: u32 = 0x2EB3_C140;
pub const NVAPI_ID_READ_THERMAL_CHANNELS: u32 = 0x65FE_3AAD;
/// `NvAPI_GPU_ClientVoltRailsGetStatus` (`GPUApi.GetCurrentVoltage` in `NvAPIWrapper`).
pub const NVAPI_ID_GET_CURRENT_VOLTAGE: u32 = 0x465F_9BCF;

pub const HOTSPOT_REQUEST_LEN: usize = 0x1808;
pub const HOTSPOT_REQUEST_VERSION: u32 = 0x11808;
pub const CHANNEL_REQUEST_LEN: usize = 0x34C8;
pub const CHANNEL_REQUEST_VERSION: u32 = 0x334C8;
/// `PrivateVoltageStatusV1` / `NV_GPU_CLIENT_VOLT_RAILS_STATUS_V1` size (`0x4C` bytes).
pub const VOLTAGE_REQUEST_LEN: usize = 0x4C;
/// `MAKE_NVAPI_VERSION(PrivateVoltageStatusV1, 1)` = `(1 << 16) | 0x4C`.
pub const VOLTAGE_REQUEST_VERSION: u32 = 0x0001_004C;
/// Byte offset of `_ValueInuV` (`ValueInMicroVolt`) inside `PrivateVoltageStatusV1`.
pub const VOLTAGE_VALUE_OFFSET: usize = 0x28;
pub const SENSOR_IDS: &[u32; 6] = &[0xAD0A90, 0xAD0A94, 0xAD0A98, 0xAD0A9C, 0xAD0AA0, 0xAD0AA4];

/// Decodes a fixed-point hotspot sample (bit 30 valid flag, 1/256 °C scale).
pub fn decode_hotspot_sample(raw: u32) -> Option<f32> {
    if (raw & 0x4000_0000) == 0 || (raw & 0xFFFF_0000) == 0xBADF_0000 {
        return None;
    }
    let scaled = raw & 0x3FFF_FFFF;
    (scaled > 0 && scaled < 38_400).then_some(scaled as f32 / 256.0)
}

/// Builds the exact `0x1808`-byte NVAPI hotspot sensor request buffer.
pub fn build_hotspot_request(buf: &mut [u8]) {
    buf.fill(0);
    buf[0..4].copy_from_slice(&HOTSPOT_REQUEST_VERSION.to_le_bytes());
    buf[4..8].copy_from_slice(&(SENSOR_IDS.len() as u32).to_le_bytes());
    for (i, &id) in SENSOR_IDS.iter().enumerate() {
        let offset = 8 + i * 24;
        buf[offset..offset + 2].copy_from_slice(&0x15u16.to_le_bytes());
        buf[offset + 4..offset + 8].copy_from_slice(&id.to_le_bytes());
    }
}

/// Decodes GPU hotspot temperature from a completed `0x1808`-byte NVAPI sensor reply.
pub fn decode_hotspot_reply(buf: &[u8]) -> Option<f32> {
    if buf.len() < HOTSPOT_REQUEST_LEN {
        return None;
    }
    let version = u32::from_le_bytes(buf[0..4].try_into().ok()?);
    let count = u32::from_le_bytes(buf[4..8].try_into().ok()?);
    if version != HOTSPOT_REQUEST_VERSION || count != SENSOR_IDS.len() as u32 {
        return None;
    }
    let entry = 8 + 4 * 24;
    let kind = u16::from_le_bytes(buf[entry..entry + 2].try_into().ok()?);
    let pad = u16::from_le_bytes(buf[entry + 2..entry + 4].try_into().ok()?);
    let id = u32::from_le_bytes(buf[entry + 4..entry + 8].try_into().ok()?);
    let status = u64::from_le_bytes(buf[entry + 8..entry + 16].try_into().ok()?);
    let value = u64::from_le_bytes(buf[entry + 16..entry + 24].try_into().ok()?);
    if kind == 0x15 && pad == 0 && id == SENSOR_IDS[4] && status == 0 && value <= u32::MAX as u64 {
        decode_hotspot_sample(value as u32)
    } else {
        None
    }
}

/// Builds the exact `0x34C8`-byte NVAPI thermal-channel request buffer.
pub fn build_channel_request(buf: &mut [u8]) {
    buf.fill(0);
    buf[0..4].copy_from_slice(&CHANNEL_REQUEST_VERSION.to_le_bytes());
    buf[8..12].copy_from_slice(&6u32.to_le_bytes());
}

/// Decodes memory junction temperature from offset `0x160` of a `0x34C8`-byte channel reply.
pub fn decode_channel_memory_reply(buf: &[u8]) -> Option<f32> {
    if buf.len() < CHANNEL_REQUEST_LEN {
        return None;
    }
    let version = u32::from_le_bytes(buf[0..4].try_into().ok()?);
    let count = u32::from_le_bytes(buf[4..8].try_into().ok()?);
    if version != CHANNEL_REQUEST_VERSION || count < 2 {
        return None;
    }
    let raw = i32::from_le_bytes(buf[0x160..0x164].try_into().ok()?);
    (raw > 0 && raw < 38_400 && raw != 0xFF00).then_some(raw as f32 / 256.0)
}

/// Builds the exact `0x4C`-byte `PrivateVoltageStatusV1` request buffer.
pub fn build_voltage_request(buf: &mut [u8]) {
    buf.fill(0);
    buf[0..4].copy_from_slice(&VOLTAGE_REQUEST_VERSION.to_le_bytes());
}

/// Decodes GPU core voltage in volts (`V`) from a completed `0x4C`-byte `PrivateVoltageStatusV1`
/// reply, matching `NvidiaGpuControl.GetGpuVoltage` (`status.ValueInMicroVolt / 1_000_000.0`).
pub fn decode_voltage_reply(buf: &[u8]) -> Option<f32> {
    if buf.len() < VOLTAGE_REQUEST_LEN {
        return None;
    }
    let version = u32::from_le_bytes(buf[0..4].try_into().ok()?);
    if version != VOLTAGE_REQUEST_VERSION {
        return None;
    }
    let microvolts = u32::from_le_bytes(
        buf[VOLTAGE_VALUE_OFFSET..VOLTAGE_VALUE_OFFSET + 4]
            .try_into()
            .ok()?,
    );
    crate::power_gate::volts_from_microvolts(Some(microvolts), Some(0)).map(|v| v as f32)
}

/// Low-level NVAPI thermal API behind a safe trait for deterministic testing.
pub trait NvapiThermalApi: Send + fmt::Debug {
    fn initialize(&mut self) -> Result<Option<usize>, String>;
    fn read_sensors(&mut self, gpu: usize, buf: &mut [u8]) -> i32;
    fn read_channels(&mut self, gpu: usize, buf: &mut [u8]) -> i32;
    fn read_voltage(&mut self, _gpu: usize, _buf: &mut [u8]) -> i32 {
        -1
    }
    fn reset(&mut self);
}

/// Production Windows NVAPI thermal backend using System32-pinned `nvapi64.dll`.
/// Never unloads process-wide `nvapi64.dll`.
pub struct WindowsNvapiThermalApi {
    handles: Vec<usize>,
    fn_sensors: Option<unsafe extern "C" fn(usize, *mut u8) -> i32>,
    fn_channels: Option<unsafe extern "C" fn(usize, *mut u8) -> i32>,
    fn_voltage: Option<unsafe extern "C" fn(usize, *mut u8) -> i32>,
}

impl fmt::Debug for WindowsNvapiThermalApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowsNvapiThermalApi")
            .field("initialized", &!self.handles.is_empty())
            .finish()
    }
}

impl Default for WindowsNvapiThermalApi {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsNvapiThermalApi {
    pub fn new() -> Self {
        Self {
            handles: Vec::new(),
            fn_sensors: None,
            fn_channels: None,
            fn_voltage: None,
        }
    }
}

impl NvapiThermalApi for WindowsNvapiThermalApi {
    fn initialize(&mut self) -> Result<Option<usize>, String> {
        self.reset();
        let qi_ptr = crate::raw_rm::ensure_shared_nvapi_loaded()?;
        // SAFETY: Shared, process-pinned System32 nvapi_QueryInterface export.
        let qi: unsafe extern "C" fn(u32) -> *const c_void = unsafe { std::mem::transmute(qi_ptr) };
        let query = |id| crate::raw_rm::safe_query_nvapi_interface(qi, id);
        let Some(init_ptr) = query(NVAPI_ID_INITIALIZE) else {
            return Ok(None);
        };
        let Some(enum_ptr) = query(NVAPI_ID_ENUM_PHYSICAL_GPUS) else {
            return Ok(None);
        };
        // SAFETY: Matching documented NVAPI initialize export signature.
        let init_fn: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(init_ptr) };
        // SAFETY: Matching documented NVAPI enumerate physical GPUs export signature.
        let enum_fn: unsafe extern "C" fn(*mut usize, *mut i32) -> i32 =
            unsafe { std::mem::transmute(enum_ptr) };

        if !native_nvidia_awake() {
            return Ok(None);
        }
        if guard_ffi_call(-1, || {
            // SAFETY: `init_fn` is a non-null NVAPI initialize entry point in pinned `nvapi64.dll`.
            unsafe { init_fn() }
        }) != 0
        {
            return Ok(None);
        }
        let mut handles = [0usize; 64];
        let mut count = 0i32;
        if !native_nvidia_awake() {
            return Ok(None);
        }
        if guard_ffi_call(-1, || {
            // SAFETY: `handles` holds 64 slots and `count` is writable stack storage per NVAPI spec.
            unsafe { enum_fn(handles.as_mut_ptr(), &mut count) }
        }) != 0
            || count <= 0
            || count as usize > handles.len()
            || handles[0] == 0
        {
            return Ok(None);
        }

        // SAFETY: Only non-null, pinned NVAPI thermal/voltage entry points with this ABI.
        unsafe {
            self.fn_sensors = query(NVAPI_ID_READ_SENSORS).map(|p| std::mem::transmute(p));
            self.fn_channels =
                query(NVAPI_ID_READ_THERMAL_CHANNELS).map(|p| std::mem::transmute(p));
            self.fn_voltage =
                query(NVAPI_ID_GET_CURRENT_VOLTAGE).map(|p| std::mem::transmute(p));
        }
        // Match NvapiThermal.cs: do not mark initialized if no supported interface exists.
        if self.fn_sensors.is_none() && self.fn_channels.is_none() && self.fn_voltage.is_none() {
            return Ok(None);
        }
        self.handles.extend_from_slice(&handles[..count as usize]);
        Ok(Some(handles[0]))
    }

    fn read_sensors(&mut self, gpu: usize, buf: &mut [u8]) -> i32 {
        let Some(func) = self.fn_sensors else {
            return -1;
        };
        if gpu == 0
            || !self.handles.contains(&gpu)
            || buf.len() < HOTSPOT_REQUEST_LEN
            || !native_nvidia_awake()
        {
            return -1;
        }
        // SAFETY: `gpu` is valid and `buf` is at least `HOTSPOT_REQUEST_LEN` writable bytes.
        guard_ffi_call(-1, || unsafe { func(gpu, buf.as_mut_ptr()) })
    }

    fn read_channels(&mut self, gpu: usize, buf: &mut [u8]) -> i32 {
        let Some(func) = self.fn_channels else {
            return -1;
        };
        if gpu == 0
            || !self.handles.contains(&gpu)
            || buf.len() < CHANNEL_REQUEST_LEN
            || !native_nvidia_awake()
        {
            return -1;
        }
        // SAFETY: `gpu` is valid and `buf` is at least `CHANNEL_REQUEST_LEN` writable bytes.
        guard_ffi_call(-1, || unsafe { func(gpu, buf.as_mut_ptr()) })
    }

    fn read_voltage(&mut self, gpu: usize, buf: &mut [u8]) -> i32 {
        let Some(func) = self.fn_voltage else {
            return -1;
        };
        if gpu == 0
            || !self.handles.contains(&gpu)
            || buf.len() < VOLTAGE_REQUEST_LEN
            || !native_nvidia_awake()
        {
            return -1;
        }
        // SAFETY: `gpu` is valid and `buf` is at least `VOLTAGE_REQUEST_LEN` writable bytes.
        guard_ffi_call(-1, || unsafe { func(gpu, buf.as_mut_ptr()) })
    }

    fn reset(&mut self) {
        self.handles.clear();
        self.fn_sensors = None;
        self.fn_channels = None;
        self.fn_voltage = None;
    }
}

/// Hotspot and memory junction temperatures in degrees Celsius.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct NvapiThermalReading {
    pub hotspot_c: Option<f32>,
    pub memory_c: Option<f32>,
}

struct ReaderState<A: NvapiThermalApi> {
    api: A,
    initialized: bool,
    gpu_handle: Option<usize>,
    hotspot_buf: Vec<u8>,
    channel_buf: Vec<u8>,
    voltage_buf: Vec<u8>,
}

/// Deferred NVAPI thermal reader with passive D0 gating and sleep-safe reset.
pub struct NvapiThermalReader<A: NvapiThermalApi> {
    inner: Mutex<ReaderState<A>>,
    reset_requested: AtomicBool,
}

impl<A: NvapiThermalApi> fmt::Debug for NvapiThermalReader<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NvapiThermalReader")
            .field("initialized", &self.is_initialized())
            .finish()
    }
}

impl<A: NvapiThermalApi> NvapiThermalReader<A> {
    pub fn new(api: A) -> Self {
        Self {
            reset_requested: AtomicBool::new(false),
            inner: Mutex::new(ReaderState {
                api,
                initialized: false,
                gpu_handle: None,
                hotspot_buf: Vec::new(),
                channel_buf: Vec::new(),
                voltage_buf: Vec::new(),
            }),
        }
    }

    pub fn is_initialized(&self) -> bool {
        !self.reset_requested.load(Ordering::Acquire)
            && try_lock_unpoisoned(&self.inner).is_some_and(|st| st.initialized)
    }

    /// Invalidate immediately, including during a stalled call. The next owner
    /// resets cached handles before use. No concurrent NVAPI calls are made.
    pub fn reset(&self) {
        self.reset_requested.store(true, Ordering::Release);
        if let Some(mut st) = try_lock_unpoisoned(&self.inner) {
            self.reset_if_requested(&mut st);
        }
    }

    fn reset_if_requested(&self, st: &mut ReaderState<A>) {
        if self.reset_requested.swap(false, Ordering::AcqRel) {
            st.initialized = false;
            st.gpu_handle = None;
            st.api.reset();
        }
    }

    /// Reads hotspot and/or memory temperatures ONLY if `power_gate` confirms D0 (or `allow_wake`).
    /// When asleep in D3, resets state cleanly and performs ZERO NVAPI calls.
    pub fn read_temperatures_gated<P: GpuPowerStateProvider>(
        &self,
        power_gate: &PowerGate<P>,
        allow_wake: bool,
        explicit_handle: Option<usize>,
        read_hotspot: bool,
        read_memory: bool,
    ) -> NvapiThermalReading {
        let Some(mut st) = try_lock_unpoisoned(&self.inner) else {
            return NvapiThermalReading::default();
        };
        self.reset_if_requested(&mut st);
        let allowed = || {
            let awake = power_gate.can_query_nvidia(allow_wake).0;
            if !awake {
                self.reset_requested.store(true, Ordering::Release);
            }
            awake && !self.reset_requested.load(Ordering::Acquire)
        };
        if !allowed() {
            self.reset_if_requested(&mut st);
            return NvapiThermalReading::default();
        }
        if !read_hotspot && !read_memory {
            return NvapiThermalReading::default();
        }
        if !st.initialized {
            match st.api.initialize() {
                Ok(Some(handle)) if handle != 0 => {
                    st.gpu_handle = Some(handle);
                    st.initialized = true;
                }
                _ => return NvapiThermalReading::default(),
            }
        }
        let Some(gpu) = explicit_handle.or(st.gpu_handle) else {
            return NvapiThermalReading::default();
        };

        let state = &mut *st;
        let mut reading = NvapiThermalReading::default();
        if read_hotspot {
            if state.hotspot_buf.len() < HOTSPOT_REQUEST_LEN {
                state.hotspot_buf.resize(HOTSPOT_REQUEST_LEN, 0);
            }
            build_hotspot_request(&mut state.hotspot_buf);
            if !allowed() {
                self.reset_if_requested(state);
                return NvapiThermalReading::default();
            }
            let rc = state.api.read_sensors(gpu, &mut state.hotspot_buf);
            if rc == 0 {
                reading.hotspot_c = decode_hotspot_reply(&state.hotspot_buf);
            }
        }
        if read_memory {
            if state.channel_buf.len() < CHANNEL_REQUEST_LEN {
                state.channel_buf.resize(CHANNEL_REQUEST_LEN, 0);
            }
            build_channel_request(&mut state.channel_buf);
            if !allowed() {
                self.reset_if_requested(state);
                return NvapiThermalReading::default();
            }
            let rc = state.api.read_channels(gpu, &mut state.channel_buf);
            if rc == 0 {
                reading.memory_c = decode_channel_memory_reply(&state.channel_buf);
            }
        }
        if self.reset_requested.load(Ordering::Acquire) {
            self.reset_if_requested(state);
            return NvapiThermalReading::default();
        }
        reading
    }

    /// Reads GPU core voltage in volts (`V`) via NVAPI `GetCurrentVoltage` (`0x465F9BCF`)
    /// ONLY if `power_gate` confirms D0 (or `allow_wake`).
    /// When asleep in D3, resets state cleanly and performs ZERO NVAPI calls.
    pub fn read_voltage_gated<P: GpuPowerStateProvider>(
        &self,
        power_gate: &PowerGate<P>,
        allow_wake: bool,
        explicit_handle: Option<usize>,
    ) -> Option<f32> {
        let mut st = try_lock_unpoisoned(&self.inner)?;
        self.reset_if_requested(&mut st);
        let allowed = || {
            let awake = power_gate.can_query_nvidia(allow_wake).0;
            if !awake {
                self.reset_requested.store(true, Ordering::Release);
            }
            awake && !self.reset_requested.load(Ordering::Acquire)
        };
        if !allowed() {
            self.reset_if_requested(&mut st);
            return None;
        }
        if !st.initialized {
            match st.api.initialize() {
                Ok(Some(handle)) if handle != 0 => {
                    st.gpu_handle = Some(handle);
                    st.initialized = true;
                }
                _ => return None,
            }
        }
        let gpu = explicit_handle.or(st.gpu_handle)?;

        let state = &mut *st;
        if state.voltage_buf.len() < VOLTAGE_REQUEST_LEN {
            state.voltage_buf.resize(VOLTAGE_REQUEST_LEN, 0);
        }
        build_voltage_request(&mut state.voltage_buf);
        if !allowed() {
            self.reset_if_requested(state);
            return None;
        }
        let rc = state.api.read_voltage(gpu, &mut state.voltage_buf);
        if self.reset_requested.load(Ordering::Acquire) {
            self.reset_if_requested(state);
            return None;
        }
        if rc == 0 {
            decode_voltage_reply(&state.voltage_buf)
        } else {
            None
        }
    }
}

/// Deterministic fake [`NvapiThermalApi`] for testing D3 gating and sample decoding.
#[derive(Debug, Default)]
pub struct FakeNvapiThermalApi {
    pub init_calls: usize,
    pub sensor_calls: usize,
    pub channel_calls: usize,
    pub voltage_calls: usize,
    pub reset_calls: usize,
    pub hotspot_raw: Option<u32>,
    pub memory_raw: Option<i32>,
    pub voltage_uv: Option<u32>,
}

impl NvapiThermalApi for FakeNvapiThermalApi {
    fn initialize(&mut self) -> Result<Option<usize>, String> {
        self.init_calls += 1;
        Ok(Some(0x2002))
    }

    fn read_sensors(&mut self, _gpu: usize, buf: &mut [u8]) -> i32 {
        self.sensor_calls += 1;
        if let Some(raw) = self.hotspot_raw {
            let entry = 8 + 4 * 24;
            buf[entry + 16..entry + 24].copy_from_slice(&(raw as u64).to_le_bytes());
            0
        } else {
            -1
        }
    }

    fn read_channels(&mut self, _gpu: usize, buf: &mut [u8]) -> i32 {
        self.channel_calls += 1;
        if let Some(raw) = self.memory_raw {
            buf[4..8].copy_from_slice(&2u32.to_le_bytes());
            buf[0x160..0x164].copy_from_slice(&raw.to_le_bytes());
            0
        } else {
            -1
        }
    }

    fn read_voltage(&mut self, _gpu: usize, buf: &mut [u8]) -> i32 {
        self.voltage_calls += 1;
        if let Some(uv) = self.voltage_uv {
            buf[VOLTAGE_VALUE_OFFSET..VOLTAGE_VALUE_OFFSET + 4].copy_from_slice(&uv.to_le_bytes());
            0
        } else {
            -1
        }
    }

    fn reset(&mut self) {
        self.reset_calls += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power_gate::{FakePowerStateProvider, POWER_DEVICE_D0, POWER_DEVICE_D3};

    #[test]
    fn d3_sleep_gate_guarantees_zero_nvapi_thermal_calls() {
        let gate = PowerGate::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        )));
        let reader = NvapiThermalReader::new(FakeNvapiThermalApi {
            hotspot_raw: Some(0x4000_0000 | (82 * 256)),
            memory_raw: Some(74 * 256),
            ..Default::default()
        });

        let reading = reader.read_temperatures_gated(&gate, false, None, true, true);
        assert_eq!(reading, NvapiThermalReading::default());
        let st = reader.inner.lock().unwrap();
        assert_eq!(st.api.init_calls, 0);
        assert_eq!(st.api.sensor_calls, 0);
        assert_eq!(st.api.channel_calls, 0);
    }

    #[test]
    fn sleep_between_thermal_reads_suppresses_second_call_and_partial_sample() {
        let provider = FakePowerStateProvider::with_power_state(Some(POWER_DEVICE_D0));
        provider.state.lock().unwrap().sleep_after_queries = Some(2);
        let gate = PowerGate::new(provider);
        let reader = NvapiThermalReader::new(FakeNvapiThermalApi {
            hotspot_raw: Some(0x4000_0000 | (82 * 256)),
            ..Default::default()
        });
        let reading = reader.read_temperatures_gated(&gate, false, None, true, true);
        assert_eq!(reading, NvapiThermalReading::default());
        let state = reader.inner.lock().unwrap();
        assert_eq!(state.api.sensor_calls, 1);
        assert_eq!(state.api.channel_calls, 0);
        assert!(!state.initialized);
    }

    #[test]
    fn d0_decodes_hotspot_and_memory_and_resets_on_sleep() {
        let provider = FakePowerStateProvider::with_power_state(Some(POWER_DEVICE_D0));
        let gate = PowerGate::new(provider);
        let reader = NvapiThermalReader::new(FakeNvapiThermalApi {
            hotspot_raw: Some(0x4000_0000 | (82 * 256 + 128)), // 82.5 C
            memory_raw: Some(74 * 256),                        // 74.0 C
            ..Default::default()
        });

        let reading = reader.read_temperatures_gated(&gate, false, None, true, true);
        assert_eq!(reading.hotspot_c, Some(82.5));
        assert_eq!(reading.memory_c, Some(74.0));
        assert!(reader.is_initialized());

        // Transition to D3 resets state without issuing NVAPI reads.
        gate.provider().set_power_state(Some(POWER_DEVICE_D3));
        let asleep = reader.read_temperatures_gated(&gate, false, None, true, true);
        assert_eq!(asleep, NvapiThermalReading::default());
        assert!(!reader.is_initialized());
        let st = reader.inner.lock().unwrap();
        assert_eq!(st.api.sensor_calls, 1);
        assert_eq!(st.api.channel_calls, 1);
        assert_eq!(st.api.reset_calls, 1);
    }

    #[test]
    fn reset_during_busy_access_invalidates_before_the_next_read() {
        let gate = PowerGate::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D0,
        )));
        let reader = NvapiThermalReader::new(FakeNvapiThermalApi::default());
        reader.read_temperatures_gated(&gate, false, None, true, false);
        let busy = reader.inner.lock().unwrap();
        reader.reset();
        assert!(!reader.is_initialized());
        assert_eq!(
            reader.read_temperatures_gated(&gate, false, None, true, true),
            NvapiThermalReading::default()
        );
        assert_eq!(busy.api.sensor_calls, 1);
        assert_eq!(busy.api.channel_calls, 0);
        drop(busy);
        reader.read_temperatures_gated(&gate, false, None, false, true);
        let state = reader.inner.lock().unwrap();
        assert_eq!(state.api.reset_calls, 1);
        assert_eq!(state.api.init_calls, 2);
        assert_eq!(state.api.channel_calls, 1);
    }

    #[test]
    fn hotspot_sample_rejects_invalid_flag_badf_and_out_of_range() {
        assert_eq!(decode_hotspot_sample(0x4000_0000 | (70 * 256)), Some(70.0));
        assert_eq!(decode_hotspot_sample(70 * 256), None); // missing bit 30
        assert_eq!(decode_hotspot_sample(0xBADF_0001), None);
        assert_eq!(decode_hotspot_sample(0x4000_0000 | 40_000), None);
    }

    #[test]
    fn d3_sleep_gate_guarantees_zero_nvapi_voltage_calls() {
        let gate = PowerGate::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D3,
        )));
        let reader = NvapiThermalReader::new(FakeNvapiThermalApi {
            voltage_uv: Some(925_000),
            ..Default::default()
        });

        assert_eq!(reader.read_voltage_gated(&gate, false, None), None);
        let st = reader.inner.lock().unwrap();
        assert_eq!(st.api.init_calls, 0);
        assert_eq!(st.api.voltage_calls, 0);
    }

    #[test]
    fn d0_decodes_voltage_in_volts_and_rejects_zero_or_bad_version() {
        let gate = PowerGate::new(FakePowerStateProvider::with_power_state(Some(
            POWER_DEVICE_D0,
        )));
        let reader = NvapiThermalReader::new(FakeNvapiThermalApi {
            voltage_uv: Some(925_000),
            ..Default::default()
        });

        assert_eq!(reader.read_voltage_gated(&gate, false, None), Some(0.925));

        gate.provider().set_power_state(Some(POWER_DEVICE_D3));
        assert_eq!(reader.read_voltage_gated(&gate, false, None), None);
        assert!(!reader.is_initialized());
        let st = reader.inner.lock().unwrap();
        assert_eq!(st.api.voltage_calls, 1);
        assert_eq!(st.api.reset_calls, 1);

        let mut buf = [0u8; VOLTAGE_REQUEST_LEN];
        build_voltage_request(&mut buf);
        assert_eq!(decode_voltage_reply(&buf), None); // 0 uV rejected
        buf[VOLTAGE_VALUE_OFFSET..VOLTAGE_VALUE_OFFSET + 4]
            .copy_from_slice(&1_050_000u32.to_le_bytes());
        assert_eq!(decode_voltage_reply(&buf), Some(1.05));
        buf[0..4].copy_from_slice(&0x0002_004Cu32.to_le_bytes());
        assert_eq!(decode_voltage_reply(&buf), None); // wrong version rejected
    }
}
