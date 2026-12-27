//! Deferred NVAPI GPU hotspot and memory junction thermal reading strictly gated
//! behind passive `CM_POWER_DATA` D0 checks, with sleep-safe reset/shutdown.
//!
//! Ported from `PreySense.Core/Gpu/NvapiThermal.cs`.

use std::ffi::c_void;
use std::fmt;
use std::sync::Mutex;

use crate::power_gate::{GpuPowerStateProvider, PowerGate, SafeLibrary, guard_ffi_call};

pub const NVAPI_ID_INITIALIZE: u32 = 0x0150_E828;
pub const NVAPI_ID_ENUM_PHYSICAL_GPUS: u32 = 0xE5AC_921F;
pub const NVAPI_ID_READ_SENSORS: u32 = 0x2EB3_C140;
pub const NVAPI_ID_READ_THERMAL_CHANNELS: u32 = 0x65FE_3AAD;

pub const HOTSPOT_REQUEST_LEN: usize = 0x1808;
pub const HOTSPOT_REQUEST_VERSION: u32 = 0x11808;
pub const CHANNEL_REQUEST_LEN: usize = 0x34C8;
pub const CHANNEL_REQUEST_VERSION: u32 = 0x334C8;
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

/// Low-level NVAPI thermal API behind a safe trait for deterministic testing.
pub trait NvapiThermalApi: Send + fmt::Debug {
    fn initialize(&mut self) -> Result<Option<usize>, String>;
    fn read_sensors(&mut self, gpu: usize, buf: &mut [u8]) -> i32;
    fn read_channels(&mut self, gpu: usize, buf: &mut [u8]) -> i32;
    fn reset(&mut self);
}

/// Production Windows NVAPI thermal backend using System32-pinned `nvapi64.dll`.
/// Never unloads process-wide `nvapi64.dll`.
pub struct WindowsNvapiThermalApi {
    lib: Option<SafeLibrary>,
    fn_sensors: Option<unsafe extern "C" fn(usize, *mut u8) -> i32>,
    fn_channels: Option<unsafe extern "C" fn(usize, *mut u8) -> i32>,
}

impl fmt::Debug for WindowsNvapiThermalApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowsNvapiThermalApi")
            .field("loaded", &self.lib.is_some())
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
            lib: None,
            fn_sensors: None,
            fn_channels: None,
        }
    }
}

impl NvapiThermalApi for WindowsNvapiThermalApi {
    fn initialize(&mut self) -> Result<Option<usize>, String> {
        if self.lib.is_none() {
            // Never unload process-wide nvapi64.dll on drop.
            let lib = SafeLibrary::load_system32("nvapi64.dll", false)?;
            self.lib = Some(lib);
        }
        let qi_ptr = self
            .lib
            .as_ref()
            .and_then(|l| l.get_proc_address("nvapi_QueryInterface"))
            .ok_or_else(|| "nvapi_QueryInterface export not found.".to_string())?;
        // SAFETY: Valid `nvapi_QueryInterface` export from System32 `nvapi64.dll`.
        let qi: unsafe extern "C" fn(u32) -> *const c_void = unsafe { std::mem::transmute(qi_ptr) };

        let init_ptr = guard_ffi_call(std::ptr::null(), || {
            // SAFETY: `qi` is a valid `nvapi_QueryInterface` pointer from System32 `nvapi64.dll`.
            unsafe { qi(NVAPI_ID_INITIALIZE) }
        });
        let enum_ptr = guard_ffi_call(std::ptr::null(), || {
            // SAFETY: `qi` is a valid `nvapi_QueryInterface` pointer from System32 `nvapi64.dll`.
            unsafe { qi(NVAPI_ID_ENUM_PHYSICAL_GPUS) }
        });
        if init_ptr.is_null() || enum_ptr.is_null() {
            return Ok(None);
        }
        // SAFETY: Matching documented NVAPI initialize export signature.
        let init_fn: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(init_ptr) };
        // SAFETY: Matching documented NVAPI enumerate physical GPUs export signature.
        let enum_fn: unsafe extern "C" fn(*mut usize, *mut i32) -> i32 =
            unsafe { std::mem::transmute(enum_ptr) };

        if guard_ffi_call(-1, || {
            // SAFETY: `init_fn` is a non-null NVAPI initialize entry point in pinned `nvapi64.dll`.
            unsafe { init_fn() }
        }) != 0
        {
            return Ok(None);
        }
        let mut handles = [0usize; 64];
        let mut count = 0i32;
        if guard_ffi_call(-1, || {
            // SAFETY: `handles` holds 64 slots and `count` is writable stack storage per NVAPI spec.
            unsafe { enum_fn(handles.as_mut_ptr(), &mut count) }
        }) != 0
            || count <= 0
        {
            return Ok(None);
        }

        let s_ptr = guard_ffi_call(std::ptr::null(), || {
            // SAFETY: Querying private thermal sensors entry point via valid `qi`.
            unsafe { qi(NVAPI_ID_READ_SENSORS) }
        });
        let c_ptr = guard_ffi_call(std::ptr::null(), || {
            // SAFETY: Querying private thermal channels entry point via valid `qi`.
            unsafe { qi(NVAPI_ID_READ_THERMAL_CHANNELS) }
        });
        // SAFETY: Converting non-null NVAPI thermal read exports matching `(handle, buf) -> status`.
        unsafe {
            self.fn_sensors = (!s_ptr.is_null()).then(|| std::mem::transmute(s_ptr));
            self.fn_channels = (!c_ptr.is_null()).then(|| std::mem::transmute(c_ptr));
        }
        // Match NvapiThermal.cs: do not mark initialized if neither thermal interface exists.
        if self.fn_sensors.is_none() && self.fn_channels.is_none() {
            return Ok(None);
        }
        Ok((handles[0] != 0).then_some(handles[0]))
    }

    fn read_sensors(&mut self, gpu: usize, buf: &mut [u8]) -> i32 {
        let Some(func) = self.fn_sensors else {
            return -1;
        };
        if buf.len() < HOTSPOT_REQUEST_LEN {
            return -1;
        }
        // SAFETY: `gpu` is valid and `buf` is at least `HOTSPOT_REQUEST_LEN` writable bytes.
        guard_ffi_call(-1, || unsafe { func(gpu, buf.as_mut_ptr()) })
    }

    fn read_channels(&mut self, gpu: usize, buf: &mut [u8]) -> i32 {
        let Some(func) = self.fn_channels else {
            return -1;
        };
        if buf.len() < CHANNEL_REQUEST_LEN {
            return -1;
        }
        // SAFETY: `gpu` is valid and `buf` is at least `CHANNEL_REQUEST_LEN` writable bytes.
        guard_ffi_call(-1, || unsafe { func(gpu, buf.as_mut_ptr()) })
    }

    fn reset(&mut self) {
        self.fn_sensors = None;
        self.fn_channels = None;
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
}

/// Deferred NVAPI thermal reader with passive D0 gating and sleep-safe reset.
pub struct NvapiThermalReader<A: NvapiThermalApi> {
    inner: Mutex<ReaderState<A>>,
}

impl<A: NvapiThermalApi> fmt::Debug for NvapiThermalReader<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        f.debug_struct("NvapiThermalReader")
            .field("initialized", &st.initialized)
            .finish()
    }
}

impl<A: NvapiThermalApi> NvapiThermalReader<A> {
    pub fn new(api: A) -> Self {
        Self {
            inner: Mutex::new(ReaderState {
                api,
                initialized: false,
                gpu_handle: None,
                hotspot_buf: Vec::new(),
                channel_buf: Vec::new(),
            }),
        }
    }

    pub fn is_initialized(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .initialized
    }

    /// Sleep-safe reset clearing cached handles without calling into NVAPI.
    pub fn reset(&self) {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.initialized = false;
        st.gpu_handle = None;
        st.api.reset();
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
        let (allowed, _) = power_gate.can_query_nvidia(allow_wake);
        if !allowed {
            self.reset();
            return NvapiThermalReading::default();
        }
        if !read_hotspot && !read_memory {
            return NvapiThermalReading::default();
        }

        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !st.initialized {
            match st.api.initialize() {
                Ok(handle) => {
                    st.gpu_handle = handle;
                    st.initialized = handle.is_some();
                }
                Err(_) => return NvapiThermalReading::default(),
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
            let rc = state.api.read_channels(gpu, &mut state.channel_buf);
            if rc == 0 {
                reading.memory_c = decode_channel_memory_reply(&state.channel_buf);
            }
        }
        reading
    }
}

/// Deterministic fake [`NvapiThermalApi`] for testing D3 gating and sample decoding.
#[derive(Debug, Default)]
pub struct FakeNvapiThermalApi {
    pub init_calls: usize,
    pub sensor_calls: usize,
    pub channel_calls: usize,
    pub reset_calls: usize,
    pub hotspot_raw: Option<u32>,
    pub memory_raw: Option<i32>,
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
    fn hotspot_sample_rejects_invalid_flag_badf_and_out_of_range() {
        assert_eq!(decode_hotspot_sample(0x4000_0000 | (70 * 256)), Some(70.0));
        assert_eq!(decode_hotspot_sample(70 * 256), None); // missing bit 30
        assert_eq!(decode_hotspot_sample(0xBADF_0001), None);
        assert_eq!(decode_hotspot_sample(0x4000_0000 | 40_000), None);
    }
}
