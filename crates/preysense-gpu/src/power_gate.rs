//! Passive `CM_POWER_DATA` / `DEVPKEY_Device_PowerData` D3 sleep gating,
//! hardened DLL loading (`LOAD_LIBRARY_SEARCH_SYSTEM32`), adapter identity binding,
//! kernel boot-session identity, and GPU telemetry conversion helpers.
//!
//! Ported from `PreySense.Core/Hardware/DeviceHelper.cs`, `PreySense.GpuPower/Core/Policy.cs`,
//! `PreySense.GpuPower/Windows/WindowsAdapters.cs`, `PreySense.GpuPower/Runtime.Windows/BootSession.cs`,
//! `PreySense.Core/Gpu/GpuClockReading.cs`, and `PreySense.Core/Driver/GpuPowerBaseline.cs`.

use std::collections::HashMap;
use std::ffi::c_void;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use preysense_platform::hid::OwnedDevInfoSet;
use preysense_platform::power::{
    SingleDisplayMatch, find_single_present_display_device,
    is_discrete_gpu_only_display as platform_is_discrete_gpu_only_display,
    read_nvidia_display_disabled as platform_read_nvidia_display_disabled,
};
use preysense_platform::windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DISABLE_UI_NOT_OK, CM_Disable_DevNode, CM_Enable_DevNode, CM_Get_DevNode_PropertyW,
    CM_Get_Device_IDW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
};
use preysense_platform::windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_PRESENT, SP_DEVINFO_DATA, SPDRP_ADDRESS, SPDRP_BUSNUMBER, SPDRP_DEVICEDESC,
    SPDRP_FRIENDLYNAME, SPDRP_SERVICE, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceRegistryPropertyW,
};
use preysense_platform::windows::Win32::Devices::Properties::{
    DEVPKEY_Device_PowerData, DEVPROP_TYPE_BINARY, DEVPROPTYPE,
};
use preysense_platform::windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, FreeLibrary, HMODULE};
use preysense_platform::windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS,
    BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash,
    BCryptFinishHash, BCryptHashData, BCryptOpenAlgorithmProvider,
};
use preysense_platform::windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};
use preysense_platform::windows_core::{GUID, PCSTR, PCWSTR};

/// Display adapter setup class GUID (`{4d36e968-e325-11ce-bfc1-08002be10318}`).
pub const DISPLAY_CLASS_GUID: GUID = GUID::from_u128(0x4d36_e968_e325_11ce_bfc1_0800_2be1_0318);
/// PCI hardware ID token for NVIDIA adapters.
pub const NVIDIA_VENDOR_TOKEN: &str = preysense_defs::pci::NVIDIA_VENDOR_TOKEN;
/// Maximum GPU power limit ceiling in watts (matching `GpuPowerLimitConfiguration.MaximumPowerLimitWatts`).
pub const GPU_POWER_MAX_WATTS: u32 = 999;

/// Windows `DEVICE_POWER_STATE` values contained inside `CM_POWER_DATA`.
pub const POWER_DEVICE_D0: i32 = 1;
pub const POWER_DEVICE_D1: i32 = 2;
pub const POWER_DEVICE_D2: i32 = 3;
pub const POWER_DEVICE_D3: i32 = 4;

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Decodes `PD_MostRecentPowerState` from a raw `CM_POWER_DATA` / `DEVPKEY_Device_PowerData` blob.
/// Returns `Some(1..=4)` (`1 = D0`, `2 = D1`, `3 = D2`, `4 = D3`), or `None` when malformed/unspecified.
pub fn decode_display_device_power_state(power_data: &[u8]) -> Option<i32> {
    if power_data.len() < 8 {
        return None;
    }
    let size = u32::from_le_bytes(power_data[0..4].try_into().ok()?) as usize;
    if size < 8 || size > power_data.len() {
        return None;
    }
    let state = i32::from_le_bytes(power_data[4..8].try_into().ok()?);
    (POWER_DEVICE_D0..=POWER_DEVICE_D3)
        .contains(&state)
        .then_some(state)
}

/// Returns `true` only when the adapter is passively confirmed awake in D0 (`1`)
/// or the caller explicitly authorized waking a sleeping GPU (`allow_wake = true`).
pub const fn can_query_adapter(power_state: Option<i32>, allow_wake: bool) -> bool {
    matches!(power_state, Some(POWER_DEVICE_D0)) || allow_wake
}

/// RTSS-compatible nearest-integer MHz conversion from kilohertz.
pub const fn clock_mhz_from_kilohertz(present: bool, kilohertz: u32) -> Option<i32> {
    if present && kilohertz > 0 {
        Some((((kilohertz as u64) + 500) / 1000) as i32)
    } else {
        None
    }
}

/// Converts NVAPI microvolts to volts only when status == 0 and value > 0.
pub fn volts_from_microvolts(value: Option<u32>, status: Option<i32>) -> Option<f64> {
    match (status, value) {
        (Some(0), Some(uv)) if uv > 0 => Some(uv as f64 / 1_000_000.0),
        _ => None,
    }
}

/// Baseline GPU power conversion helpers matching `GpuPowerBaseline.cs`.
#[derive(Debug, Default)]
pub struct GpuPowerBaseline;

impl GpuPowerBaseline {
    pub fn from_milliwatts(value: u32) -> Option<i32> {
        if !(1_000..=GPU_POWER_MAX_WATTS * 1_000).contains(&value) {
            return None;
        }
        Some((value as f64 / 1_000.0).round() as i32)
    }

    pub fn verified_saved_watts(watts: Option<i32>) -> Option<i32> {
        watts.filter(|&w| w > 0 && w <= GPU_POWER_MAX_WATTS as i32)
    }
}

/// Physical or runtime adapter identity record used for unique binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterIdentity {
    pub instance_hash: String,
    pub bdf: String,
    pub device: String,
    pub subsystem: Option<String>,
    pub uuid_hash: Option<String>,
    pub pnp_instance_id: Option<String>,
    pub driver_binding: Option<String>,
}

/// Result of binding a runtime NVML/NVAPI adapter to a passive Windows display adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityBindingResult {
    pub readable: bool,
    pub writable: bool,
    pub reason: String,
    pub physical: Option<AdapterIdentity>,
    pub runtime: Option<AdapterIdentity>,
}

/// Unique physical-to-runtime adapter binding rules matching `IdentityBinding.cs`.
#[derive(Debug, Default)]
pub struct IdentityBinding;

impl IdentityBinding {
    pub fn normalize_bdf(value: &str) -> String {
        let s = value.trim().to_ascii_uppercase();
        if s.len() == 12 { format!("0000{s}") } else { s }
    }

    pub fn bind(runtime: &AdapterIdentity, physical: &[AdapterIdentity]) -> IdentityBindingResult {
        if runtime.bdf.trim().is_empty() {
            return IdentityBindingResult {
                readable: false,
                writable: false,
                reason: "PCI address unavailable; cannot uniquely bind.".to_string(),
                physical: None,
                runtime: Some(runtime.clone()),
            };
        }
        let target_bdf = Self::normalize_bdf(&runtime.bdf);
        let matches: Vec<&AdapterIdentity> = physical
            .iter()
            .filter(|p| {
                Self::normalize_bdf(&p.bdf) == target_bdf
                    && p.device.eq_ignore_ascii_case(&runtime.device)
            })
            .collect();
        if matches.len() != 1 {
            return IdentityBindingResult {
                readable: false,
                writable: false,
                reason: format!("Physical binding has {} candidates.", matches.len()),
                physical: None,
                runtime: Some(runtime.clone()),
            };
        }
        let p = matches[0];
        let is_cross_flashed = match (&p.subsystem, &runtime.subsystem) {
            (Some(ps), Some(rs)) => !ps.eq_ignore_ascii_case(rs),
            _ => false,
        };
        let reason = if is_cross_flashed {
            "Unique physical adapter identified (cross-flashed VBIOS: Windows and NVIDIA subsystem IDs differ). Runtime identity bound."
        } else {
            "Unique physical adapter association. Runtime identity bound."
        };
        IdentityBindingResult {
            readable: true,
            writable: true,
            reason: reason.to_string(),
            physical: Some(p.clone()),
            runtime: Some(runtime.clone()),
        }
    }
}

/// Passive Windows display adapter snapshot read from SetupAPI / CfgMgr32.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsAdapterInfo {
    pub identity: AdapterIdentity,
    pub name: String,
    pub power_state: Option<i32>,
}

/// Computes uppercase hex SHA-256 via Windows CNG (`BCrypt`).
pub fn sha256_upper_hex_fips(data: &[u8]) -> Result<String, String> {
    struct AlgGuard(BCRYPT_ALG_HANDLE);
    impl Drop for AlgGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was opened by BCryptOpenAlgorithmProvider.
                let _ = unsafe { BCryptCloseAlgorithmProvider(self.0, 0) };
            }
        }
    }
    struct HashGuard(BCRYPT_HASH_HANDLE);
    impl Drop for HashGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was created by BCryptCreateHash.
                let _ = unsafe { BCryptDestroyHash(self.0) };
            }
        }
    }
    let mut alg = BCRYPT_ALG_HANDLE::default();
    // SAFETY: Opening OS-provided SHA-256 CNG provider.
    if unsafe {
        BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_SHA256_ALGORITHM,
            PCWSTR::null(),
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
    }
    .is_err()
    {
        return Err("BCryptOpenAlgorithmProvider(SHA256) failed.".to_string());
    }
    let alg = AlgGuard(alg);
    let mut hash = BCRYPT_HASH_HANDLE::default();
    // SAFETY: Valid algorithm handle; CNG allocates internal hash object.
    if unsafe { BCryptCreateHash(alg.0, &mut hash, None, None, 0) }.is_err() {
        return Err("BCryptCreateHash failed.".to_string());
    }
    let hash = HashGuard(hash);
    if !data.is_empty() {
        // SAFETY: Valid hash handle and readable input buffer.
        if unsafe { BCryptHashData(hash.0, data, 0) }.is_err() {
            return Err("BCryptHashData failed.".to_string());
        }
    }
    let mut digest = [0u8; 32];
    // SAFETY: Valid hash handle and 32-byte digest buffer.
    if unsafe { BCryptFinishHash(hash.0, &mut digest, 0) }.is_err() {
        return Err("BCryptFinishHash failed.".to_string());
    }
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02X}");
    }
    Ok(hex)
}

/// Validates an absolute local DLL path before loading (no traversal, UNC, NUL, or relative paths).
pub fn validate_absolute_dll_path(path: &str) -> Result<String, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("DLL path is empty or contains NUL.".to_string());
    }
    let bytes = trimmed.as_bytes();
    let is_local_drive =
        bytes.len() >= 4 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    if !is_local_drive {
        return Err(format!(
            "DLL path must be an absolute local path: '{trimmed}'."
        ));
    }
    if trimmed.split('\\').any(|seg| seg == "..") {
        return Err(format!(
            "DLL path must not contain traversal segments: '{trimmed}'."
        ));
    }
    if !trimmed.to_ascii_lowercase().ends_with(".dll") {
        return Err(format!("Library path must end with .dll: '{trimmed}'."));
    }
    Ok(trimmed.to_string())
}

/// RAII handle for a securely loaded native library.
pub struct SafeLibrary {
    module: HMODULE,
    unload_on_drop: bool,
}

// SAFETY: Windows `HMODULE` handles are process-global loader tokens safe to send across threads.
unsafe impl Send for SafeLibrary {}
// SAFETY: Export lookups via `GetProcAddress` on a live `HMODULE` are thread-safe.
unsafe impl Sync for SafeLibrary {}

impl fmt::Debug for SafeLibrary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SafeLibrary")
            .field("loaded", &!self.module.is_invalid())
            .field("unload_on_drop", &self.unload_on_drop)
            .finish()
    }
}

impl SafeLibrary {
    /// Loads a System32 DLL strictly with `LOAD_LIBRARY_SEARCH_SYSTEM32` (never searching CWD or PATH).
    pub fn load_system32(dll_name: &str, unload_on_drop: bool) -> Result<Self, String> {
        if dll_name.is_empty()
            || dll_name.contains('\\')
            || dll_name.contains('/')
            || dll_name.contains("..")
            || dll_name.contains('\0')
            || !dll_name.to_ascii_lowercase().ends_with(".dll")
        {
            return Err(format!("Invalid System32 DLL name: '{dll_name}'."));
        }
        let wide = to_wide_null(dll_name);
        // SAFETY: Valid NUL-terminated leaf DLL name loaded strictly from System32.
        let module =
            unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                .map_err(|e| format!("LoadLibraryExW({dll_name}, SYSTEM32) failed: {e}"))?;
        if module.is_invalid() {
            return Err(format!(
                "LoadLibraryExW({dll_name}, SYSTEM32) returned null."
            ));
        }
        Ok(Self {
            module,
            unload_on_drop,
        })
    }

    /// Loads an explicitly validated absolute DLL path with `LOAD_WITH_ALTERED_SEARCH_PATH`.
    /// Intended for NVIDIA vendor DLLs (`nvcpl.dll`) under `%ProgramFiles%\NVIDIA Corporation\...`
    /// whose sibling runtime dependencies reside next to the DLL.
    pub fn load_absolute_validated(abs_path: &str, unload_on_drop: bool) -> Result<Self, String> {
        let validated = validate_absolute_dll_path(abs_path)?;
        if !Path::new(&validated).is_file() {
            return Err(format!("DLL does not exist: '{validated}'."));
        }
        let wide = to_wide_null(&validated);
        // SAFETY: `validated` is an absolute local `.dll` path confirmed on disk without traversal.
        let module =
            unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_WITH_ALTERED_SEARCH_PATH) }
                .map_err(|e| format!("LoadLibraryExW('{validated}') failed: {e}"))?;
        if module.is_invalid() {
            return Err(format!("LoadLibraryExW('{validated}') returned null."));
        }
        Ok(Self {
            module,
            unload_on_drop,
        })
    }

    pub fn raw(&self) -> HMODULE {
        self.module
    }

    /// Resolves an exported symbol address as a non-null raw pointer.
    pub fn get_proc_address(&self, symbol: &str) -> Option<*const c_void> {
        let mut c_name = symbol.as_bytes().to_vec();
        c_name.push(0);
        // SAFETY: `self.module` is loaded and `c_name` is NUL-terminated ASCII.
        let addr = unsafe { GetProcAddress(self.module, PCSTR(c_name.as_ptr())) }?;
        Some(addr as *const c_void)
    }
}

impl Drop for SafeLibrary {
    fn drop(&mut self) {
        if self.unload_on_drop && !self.module.is_invalid() {
            // SAFETY: `self.module` is uniquely owned by `self` and permitted to unload.
            let _ = unsafe { FreeLibrary(self.module) };
        }
    }
}

/// Executes an FFI boundary closure under `std::panic::catch_unwind`.
pub fn guard_ffi_call<R, F: FnOnce() -> R>(fallback: R, f: F) -> R {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// Returns the current Windows kernel boot-session ID via `NtQuerySystemInformation(3)`.
pub fn get_kernel_boot_session_id() -> Result<String, String> {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQuerySystemInformation(
            information_class: i32,
            information: *mut c_void,
            size: u32,
            returned: *mut u32,
        ) -> i32;
    }
    let mut info = [0u8; 48];
    let mut returned = 0u32;
    // SAFETY: `info` is 48 writable bytes for SystemTimeOfDayInformation (class 3).
    let status = unsafe {
        NtQuerySystemInformation(
            3,
            info.as_mut_ptr().cast(),
            info.len() as u32,
            &mut returned,
        )
    };
    if status != 0 || returned < 8 {
        return Err(format!("Kernel boot identity unavailable: 0x{status:08X}."));
    }
    let boot_time = i64::from_le_bytes(info[0..8].try_into().unwrap());
    Ok(format!("{boot_time:016X}"))
}

/// Passive power-state query contract (never wakes a sleeping dGPU).
pub trait GpuPowerStateProvider: Send + Sync + fmt::Debug {
    fn invalidate_cache(&self) {}
    fn query_display_power_state(&self, hardware_id_substring: &str) -> Option<i32>;
    fn read_nvidia_display_disabled(&self) -> Option<bool>;
    fn has_single_nvidia_display_adapter(&self) -> bool;
    fn is_discrete_gpu_only_display(&self) -> bool;
    fn read_windows_nvidia_adapters(&self) -> Result<Vec<WindowsAdapterInfo>, String>;
    fn set_nvidia_display_enabled(&self, enabled: bool) -> Result<(), String>;
}

/// Passive power gate wrapping a [`GpuPowerStateProvider`].
pub struct PowerGate<P: GpuPowerStateProvider> {
    provider: P,
}

impl<P: GpuPowerStateProvider> fmt::Debug for PowerGate<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PowerGate")
            .field("provider", &self.provider)
            .finish()
    }
}

impl<P: GpuPowerStateProvider> PowerGate<P> {
    pub fn new(provider: P) -> Self {
        Self { provider }
    }

    pub fn provider(&self) -> &P {
        &self.provider
    }

    pub fn invalidate_cache(&self) {
        self.provider.invalidate_cache();
    }

    /// Reads the passive Windows `CM_POWER_DATA` device power state (`1=D0`, `2..=4=D1..=D3`).
    pub fn get_display_power_state(&self, hardware_id_substring: &str) -> Option<i32> {
        self.provider
            .query_display_power_state(hardware_id_substring)
    }

    /// Checks whether querying the NVIDIA dGPU is allowed without waking it.
    pub fn can_query_nvidia(&self, allow_wake: bool) -> (bool, Option<i32>) {
        let state = self.get_display_power_state(NVIDIA_VENDOR_TOKEN);
        (can_query_adapter(state, allow_wake), state)
    }
}

/// Deterministic fake [`GpuPowerStateProvider`] for unit tests.
#[derive(Debug)]
pub struct FakePowerStateProvider {
    pub state: Mutex<FakePowerStateInner>,
}

#[derive(Debug, Default)]
pub struct FakePowerStateInner {
    pub power_state: Option<i32>,
    pub nvidia_disabled: Option<bool>,
    pub single_adapter: bool,
    pub discrete_only: bool,
    pub adapters: Vec<WindowsAdapterInfo>,
    pub query_count: usize,
    #[cfg(test)]
    pub sleep_after_queries: Option<usize>,
    pub set_enabled_calls: Vec<bool>,
}

impl FakePowerStateProvider {
    pub fn with_power_state(power_state: Option<i32>) -> Self {
        Self {
            state: Mutex::new(FakePowerStateInner {
                power_state,
                nvidia_disabled: Some(false),
                single_adapter: true,
                ..Default::default()
            }),
        }
    }

    pub fn set_power_state(&self, state: Option<i32>) {
        self.state.lock().unwrap().power_state = state;
    }
}

impl GpuPowerStateProvider for FakePowerStateProvider {
    fn query_display_power_state(&self, _hardware_id_substring: &str) -> Option<i32> {
        let mut s = self.state.lock().unwrap();
        s.query_count += 1;
        #[cfg(test)]
        if s.sleep_after_queries
            .is_some_and(|limit| s.query_count > limit)
        {
            return Some(POWER_DEVICE_D3);
        }
        s.power_state
    }

    fn read_nvidia_display_disabled(&self) -> Option<bool> {
        self.state.lock().unwrap().nvidia_disabled
    }

    fn has_single_nvidia_display_adapter(&self) -> bool {
        self.state.lock().unwrap().single_adapter
    }

    fn is_discrete_gpu_only_display(&self) -> bool {
        self.state.lock().unwrap().discrete_only
    }

    fn read_windows_nvidia_adapters(&self) -> Result<Vec<WindowsAdapterInfo>, String> {
        Ok(self.state.lock().unwrap().adapters.clone())
    }

    fn set_nvidia_display_enabled(&self, enabled: bool) -> Result<(), String> {
        let mut s = self.state.lock().unwrap();
        s.set_enabled_calls.push(enabled);
        s.nvidia_disabled = Some(!enabled);
        Ok(())
    }
}

/// Production Windows SetupAPI / CfgMgr32 passive power-state provider.
#[derive(Debug, Default)]
pub struct WindowsPowerStateProvider {
    cached_instance_ids: Mutex<HashMap<String, Arc<[u16]>>>,
}

impl WindowsPowerStateProvider {
    pub fn new() -> Self {
        Self::default()
    }

    fn read_reg_prop(
        dev_set: preysense_platform::windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
        info: &SP_DEVINFO_DATA,
        prop: u32,
        buf: &mut [u8],
    ) -> Option<usize> {
        let mut required = 0u32;
        // SAFETY: Valid HDEVINFO, SP_DEVINFO_DATA, and writable byte buffer.
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                dev_set,
                info,
                preysense_platform::windows::Win32::Devices::DeviceAndDriverInstallation::SETUP_DI_REGISTRY_PROPERTY(prop),
                None,
                Some(buf),
                Some(&mut required),
            )
        };
        if ok.is_ok() && (required as usize) <= buf.len() {
            Some(required as usize)
        } else {
            None
        }
    }

    fn read_utf16_prop(
        dev_set: preysense_platform::windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
        info: &SP_DEVINFO_DATA,
        prop: u32,
    ) -> Option<String> {
        const MAX_PROP_BYTES: usize = 16 * 1024;
        let mut buf = vec![0u8; 2048];
        let len = loop {
            let mut required = 0u32;
            // SAFETY: Valid HDEVINFO, SP_DEVINFO_DATA, and writable byte buffer.
            let ok = unsafe {
                SetupDiGetDeviceRegistryPropertyW(
                    dev_set,
                    info,
                    preysense_platform::windows::Win32::Devices::DeviceAndDriverInstallation::SETUP_DI_REGISTRY_PROPERTY(prop),
                    None,
                    Some(&mut buf),
                    Some(&mut required),
                )
            };
            if ok.is_ok() && (required as usize) <= buf.len() {
                break required as usize;
            }
            let need = required as usize;
            if ok.is_err()
                && need > buf.len()
                && need <= MAX_PROP_BYTES
            {
                let grown = need.max(buf.len().saturating_mul(2)).min(MAX_PROP_BYTES);
                buf.resize(grown, 0);
                continue;
            }
            return None;
        };
        let words: Vec<u16> = buf[..len & !1]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&w| w != 0)
            .collect();
        let s = String::from_utf16_lossy(&words).trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    fn read_power_by_instance_id(wide: &[u16]) -> Option<Option<i32>> {
        let mut dev_inst = 0u32;
        // SAFETY: Valid NUL-terminated instance ID and out pointer.
        if unsafe {
            CM_Locate_DevNodeW(
                &mut dev_inst,
                PCWSTR(wide.as_ptr()),
                CM_LOCATE_DEVNODE_NORMAL,
            )
        } != CR_SUCCESS
        {
            return None;
        }
        let mut prop_type = DEVPROPTYPE::default();
        let mut buf = [0u8; 256];
        let mut size = buf.len() as u32;
        // SAFETY: Querying passive OS-maintained DEVPKEY_Device_PowerData without driver wake.
        if unsafe {
            CM_Get_DevNode_PropertyW(
                dev_inst,
                &DEVPKEY_Device_PowerData,
                &mut prop_type,
                Some(buf.as_mut_ptr()),
                &mut size,
                0,
            )
        } != CR_SUCCESS
        {
            return None;
        }
        if prop_type != DEVPROP_TYPE_BINARY || size as usize > buf.len() {
            return Some(None);
        }
        Some(decode_display_device_power_state(&buf[..size as usize]))
    }
}

fn apply_to_unique_nvidia_target<T, R>(
    selection: SingleDisplayMatch<T>,
    apply: impl FnOnce(T) -> Result<R, String>,
) -> Result<R, String> {
    match selection {
        SingleDisplayMatch::Unique(target) => apply(target),
        SingleDisplayMatch::ReadError => Err(
            "Windows display adapter identification failed; refusing to change NVIDIA adapter state."
                .to_string(),
        ),
        SingleDisplayMatch::None | SingleDisplayMatch::Ambiguous => {
            Err("Windows did not report exactly one NVIDIA display adapter.".to_string())
        }
    }
}

fn query_unique_display_power_state<T>(
    selection: SingleDisplayMatch<T>,
    read_power: impl FnOnce(&T) -> Option<i32>,
) -> Option<i32> {
    match selection {
        SingleDisplayMatch::Unique(target) => read_power(&target),
        SingleDisplayMatch::None
        | SingleDisplayMatch::Ambiguous
        | SingleDisplayMatch::ReadError => None,
    }
}

static NATIVE_NVIDIA_POWER_PROVIDER: OnceLock<WindowsPowerStateProvider> = OnceLock::new();

/// Clears the cached instance path used by [`native_nvidia_awake`] if initialized.
pub fn invalidate_native_nvidia_power_cache() {
    if let Some(provider) = NATIVE_NVIDIA_POWER_PROVIDER.get() {
        provider.cached_instance_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

/// Revalidate inside multi-step native initialization, including after DLL load.
/// Only the instance path is cached, never the D0 decision itself.
pub(crate) fn native_nvidia_awake() -> bool {
    let provider = NATIVE_NVIDIA_POWER_PROVIDER.get_or_init(WindowsPowerStateProvider::new);
    provider.query_display_power_state(NVIDIA_VENDOR_TOKEN) == Some(POWER_DEVICE_D0)
}

impl GpuPowerStateProvider for WindowsPowerStateProvider {
    fn invalidate_cache(&self) {
        self.cached_instance_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        invalidate_native_nvidia_power_cache();
    }

    fn query_display_power_state(&self, hardware_id_substring: &str) -> Option<i32> {
        // The NVIDIA telemetry path has an already-uppercase, static key.
        let key = if hardware_id_substring == NVIDIA_VENDOR_TOKEN {
            std::borrow::Cow::Borrowed(NVIDIA_VENDOR_TOKEN)
        } else {
            std::borrow::Cow::Owned(hardware_id_substring.to_ascii_uppercase())
        };
        let cached_id = self
            .cached_instance_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key.as_ref())
            .cloned();
        // Release the cache lock before crossing into Configuration Manager.
        if let Some(cached_id) = cached_id
            && let Some(power) = Self::read_power_by_instance_id(&cached_id)
        {
            return power;
        }

        // The D0 state of a second NVIDIA adapter cannot authorize a query of an
        // unbound device index on a sleeping adapter, nor can an unreadable or
        // malformed sibling hardware-ID list prove uniqueness.
        let selection = find_single_present_display_device(key.as_ref(), |_, info| {
            let mut id_buf = [0u16; 512];
            // SAFETY: Valid devinst and writable UTF-16 buffer.
            if unsafe { CM_Get_Device_IDW(info.DevInst, &mut id_buf, 0) } != CR_SUCCESS {
                return None;
            }
            let end = id_buf.iter().position(|&c| c == 0)?;
            if end == 0 {
                return None;
            }
            Some(Arc::<[u16]>::from(&id_buf[..=end]))
        });
        let result = query_unique_display_power_state(selection.clone(), |id| {
            Self::read_power_by_instance_id(id).flatten()
        });
        let mut cache = self
            .cached_instance_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let SingleDisplayMatch::Unique(id) = selection {
            cache.insert(key.into_owned(), id);
        } else {
            cache.remove(key.as_ref());
        }
        result
    }

    fn read_nvidia_display_disabled(&self) -> Option<bool> {
        platform_read_nvidia_display_disabled()
    }

    fn has_single_nvidia_display_adapter(&self) -> bool {
        matches!(
            find_single_present_display_device(NVIDIA_VENDOR_TOKEN, |_, info| Some(info.DevInst)),
            SingleDisplayMatch::Unique(_)
        )
    }

    fn is_discrete_gpu_only_display(&self) -> bool {
        platform_is_discrete_gpu_only_display()
    }

    fn read_windows_nvidia_adapters(&self) -> Result<Vec<WindowsAdapterInfo>, String> {
        // SAFETY: Enumerating present Display-class devices passively.
        let raw_set =
            unsafe { SetupDiGetClassDevsW(Some(&DISPLAY_CLASS_GUID), None, None, DIGCF_PRESENT) }
                .map_err(|e| format!("Windows display enumeration unavailable: {e}"))?;
        let devices = OwnedDevInfoSet::new(raw_set)
            .ok_or_else(|| "Windows display enumeration returned an invalid handle.".to_string())?;
        let mut rows = Vec::new();
        let mut index = 0u32;
        loop {
            let mut info = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            // SAFETY: Valid HDEVINFO and initialized cbSize.
            if let Err(error) = unsafe { SetupDiEnumDeviceInfo(devices.as_raw(), index, &mut info) }
            {
                if error.code() != ERROR_NO_MORE_ITEMS.to_hresult() {
                    return Err(format!("Windows display enumeration failed: {error}"));
                }
                break;
            }
            index += 1;
            let mut id_buf = [0u16; 1024];
            // SAFETY: Valid devinst and writable UTF-16 buffer.
            if unsafe { CM_Get_Device_IDW(info.DevInst, &mut id_buf, 0) } != CR_SUCCESS {
                return Err("Windows display adapter identity unavailable.".into());
            }
            let end = id_buf.iter().position(|&c| c == 0).filter(|&n| n != 0)
                .ok_or("Windows display adapter identity missing or truncated.")?;
            let instance = String::from_utf16(&id_buf[..end])
                .map_err(|_| "Malformed Windows display adapter identity.")?;
            if !instance.to_ascii_uppercase().contains(NVIDIA_VENDOR_TOKEN) {
                continue;
            }
            let read_u32 = |prop: u32| -> Option<u32> {
                let mut b = [0u8; 8];
                let len = Self::read_reg_prop(devices.as_raw(), &info, prop, &mut b)?;
                (len >= 4).then(|| u32::from_le_bytes(b[0..4].try_into().unwrap()))
            };
            let bus = read_u32(SPDRP_BUSNUMBER.0);
            let addr = read_u32(SPDRP_ADDRESS.0);
            let bdf = match (bus, addr) {
                (Some(b), Some(a)) => format!("00000000:{b:02X}:{:02X}.{:X}", a >> 16, a & 0xFFFF),
                _ => String::new(),
            };
            let mut pwr = [0u8; 256];
            let power_state = Self::read_reg_prop(devices.as_raw(), &info, 0x1E, &mut pwr)
                .and_then(|n| decode_display_device_power_state(&pwr[..n]));
            let driver_binding = Self::read_utf16_prop(devices.as_raw(), &info, SPDRP_SERVICE.0);
            let name = Self::read_utf16_prop(devices.as_raw(), &info, SPDRP_FRIENDLYNAME.0)
                .or_else(|| Self::read_utf16_prop(devices.as_raw(), &info, SPDRP_DEVICEDESC.0))
                .unwrap_or_else(|| "NVIDIA GPU".to_string());
            let hash = sha256_upper_hex_fips(instance.as_bytes()).unwrap_or_default();
            let device = extract_token(&instance, "DEV_", 4);
            let subsystem = {
                let s = extract_token(&instance, "SUBSYS_", 8);
                (!s.is_empty()).then_some(s)
            };
            rows.push(WindowsAdapterInfo {
                identity: AdapterIdentity {
                    instance_hash: hash,
                    bdf,
                    device,
                    subsystem,
                    uuid_hash: None,
                    pnp_instance_id: Some(instance),
                    driver_binding,
                },
                name,
                power_state,
            });
        }
        Ok(rows)
    }

    fn set_nvidia_display_enabled(&self, enabled: bool) -> Result<(), String> {
        let selection =
            find_single_present_display_device(NVIDIA_VENDOR_TOKEN, |_, info| Some(info.DevInst));
        let result = apply_to_unique_nvidia_target(selection, |dev_inst| {
            // SAFETY: Valid single NVIDIA devinst.
            let cr = unsafe {
                if enabled {
                    CM_Enable_DevNode(dev_inst, 0)
                } else {
                    CM_Disable_DevNode(dev_inst, CM_DISABLE_UI_NOT_OK)
                }
            };
            if cr == CR_SUCCESS {
                Ok(())
            } else {
                Err(format!(
                    "Windows Configuration Manager returned 0x{:X}.",
                    cr.0
                ))
            }
        });
        self.invalidate_cache();
        result
    }
}

fn extract_token(text: &str, key: &str, count: usize) -> String {
    let upper = text.to_ascii_uppercase();
    let Some(idx) = upper.find(&key.to_ascii_uppercase()) else {
        return String::new();
    };
    let start = idx + key.len();
    text.get(start..start + count)
        .map(str::to_string)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_power_data_validates_size_and_d_state_range() {
        // Valid D0 (1) and D3 (4).
        let mut d0 = vec![0u8; 56];
        d0[0..4].copy_from_slice(&56u32.to_le_bytes());
        d0[4..8].copy_from_slice(&1i32.to_le_bytes());
        assert_eq!(decode_display_device_power_state(&d0), Some(1));

        let mut d3 = vec![0u8; 56];
        d3[0..4].copy_from_slice(&56u32.to_le_bytes());
        d3[4..8].copy_from_slice(&4i32.to_le_bytes());
        assert_eq!(decode_display_device_power_state(&d3), Some(4));

        // Unspecified (0) or invalid (5) -> None.
        let mut unspec = d0.clone();
        unspec[4..8].copy_from_slice(&0i32.to_le_bytes());
        assert_eq!(decode_display_device_power_state(&unspec), None);

        // Size exceeds slice -> None.
        let mut bad_size = d0.clone();
        bad_size[0..4].copy_from_slice(&999u32.to_le_bytes());
        assert_eq!(decode_display_device_power_state(&bad_size), None);
        assert_eq!(decode_display_device_power_state(&[1, 2, 3]), None);
    }

    #[test]
    fn sleeping_gpu_can_be_queried_only_when_wake_is_allowed() {
        assert!(!can_query_adapter(Some(POWER_DEVICE_D3), false));
        assert!(!can_query_adapter(None, false));
        assert!(can_query_adapter(Some(POWER_DEVICE_D0), false));
        assert!(can_query_adapter(Some(POWER_DEVICE_D3), true));
    }

    #[test]
    fn identity_binding_normalizes_bdf_and_allows_cross_flashed_subsystem() {
        let runtime = AdapterIdentity {
            instance_hash: "r".into(),
            bdf: "0001:00:00.0".into(),
            device: "2860".into(),
            subsystem: Some("10DE0001".into()),
            uuid_hash: None,
            pnp_instance_id: None,
            driver_binding: None,
        };
        let phys = AdapterIdentity {
            instance_hash: "p".into(),
            bdf: "00000001:00:00.0".into(),
            device: "2860".into(),
            subsystem: Some("10251789".into()),
            uuid_hash: None,
            pnp_instance_id: None,
            driver_binding: None,
        };
        let res = IdentityBinding::bind(&runtime, std::slice::from_ref(&phys));
        assert!(res.readable);
        assert!(res.writable);
        assert!(res.reason.contains("cross-flashed VBIOS"));

        let ambiguous = IdentityBinding::bind(
            &runtime,
            &[
                phys.clone(),
                AdapterIdentity {
                    instance_hash: "p2".into(),
                    ..phys
                },
            ],
        );
        assert!(!ambiguous.readable);
        assert!(!ambiguous.writable);
    }

    #[test]
    fn baseline_clocks_voltage_and_dll_path_guards() {
        assert_eq!(GpuPowerBaseline::from_milliwatts(85_000), Some(85));
        assert_eq!(GpuPowerBaseline::from_milliwatts(115_000), Some(115));
        assert_eq!(GpuPowerBaseline::from_milliwatts(0), None);
        assert_eq!(GpuPowerBaseline::from_milliwatts(u32::MAX), None);
        assert_eq!(clock_mhz_from_kilohertz(true, 1_500_499), Some(1500));
        assert_eq!(clock_mhz_from_kilohertz(true, 1_500_500), Some(1501));
        assert_eq!(clock_mhz_from_kilohertz(false, 1_500_000), None);
        assert_eq!(volts_from_microvolts(Some(925_000), Some(0)), Some(0.925));
        assert_eq!(volts_from_microvolts(Some(0), Some(0)), None);
        assert_eq!(volts_from_microvolts(Some(925_000), Some(-1)), None);

        assert!(validate_absolute_dll_path(r"C:\Windows\System32\nvcpl.dll").is_ok());
        assert!(validate_absolute_dll_path(r"nvcpl.dll").is_err());
        assert!(validate_absolute_dll_path(r"C:\Foo\..\nvcpl.dll").is_err());
        assert!(validate_absolute_dll_path(r"\\server\share\nvcpl.dll").is_err());
        assert!(SafeLibrary::load_system32(r"..\evil.dll", true).is_err());
        assert_eq!(extract_token("DEV_2860&SUBSYS_1", "DEV_", 4), "2860");
        // Multi-byte UTF-8 following the matched key must not panic.
        assert_eq!(extract_token("DEV_ééé", "DEV_", 3), "");
    }

    fn encode_multi_sz(entries: &[&str]) -> Vec<u8> {
        let mut units = Vec::new();
        for entry in entries {
            units.extend(entry.encode_utf16());
            units.push(0);
        }
        units.push(0);
        units.into_iter().flat_map(u16::to_le_bytes).collect()
    }

    fn oversized_multi_sz(target_bytes: usize, tail: &str) -> Vec<u8> {
        let pad_entry = "PCI\\VEN_0000&DEV_0000&SUBSYS_00000000&REV_00";
        let mut entries: Vec<String> = Vec::new();
        let mut current_bytes = (tail.encode_utf16().count() + 2) * 2;
        while current_bytes < target_bytes {
            let entry_bytes = (pad_entry.encode_utf16().count() + 1) * 2;
            let remaining = target_bytes - current_bytes;
            if remaining >= entry_bytes {
                entries.push(pad_entry.to_string());
                current_bytes += entry_bytes;
            } else {
                let chars = remaining / 2 - 1;
                entries.push("X".repeat(chars));
                current_bytes += (chars + 1) * 2;
            }
        }
        entries.push(tail.to_string());
        let refs: Vec<&str> = entries.iter().map(String::as_str).collect();
        encode_multi_sz(&refs)
    }

    fn read_mock_multi_sz(
        bytes: &[u8],
        reg_type: u32,
    ) -> Result<Vec<String>, preysense_platform::power::HardwareIdReadError> {
        use preysense_platform::power::{RawPropertyRead, read_hardware_ids_with};
        read_hardware_ids_with(|buf| {
            if buf.len() < bytes.len() {
                RawPropertyRead::InsufficientBuffer {
                    required_bytes: bytes.len(),
                }
            } else {
                buf[..bytes.len()].copy_from_slice(bytes);
                RawPropertyRead::Ok {
                    reg_type,
                    bytes_read: bytes.len(),
                }
            }
        })
    }

    #[test]
    fn mocked_enumeration_protects_target_selection_and_passive_power_gating() {
        use preysense_platform::power::{
            DisplayEnumStep, HARDWARE_ID_MAX_BUFFER_BYTES, HardwareIdReadError,
            select_single_display_adapter,
        };
        const REG_MULTI_SZ_TYPE: u32 = 7;

        let run_selection = |steps: Vec<DisplayEnumStep<u32>>| {
            let mut iter = steps.into_iter();
            select_single_display_adapter(NVIDIA_VENDOR_TOKEN, || {
                iter.next().unwrap_or(DisplayEnumStep::End)
            })
        };

        // Valid oversized (4 KiB) NVIDIA property resolves uniquely and permits target action.
        let oversized_valid = oversized_multi_sz(4096, "PCI\\VEN_10DE&DEV_2860");
        let sel = run_selection(vec![
            DisplayEnumStep::Item {
                value: 1,
                hardware_ids: read_mock_multi_sz(
                    &encode_multi_sz(&["PCI\\VEN_8086&DEV_7D55"]),
                    REG_MULTI_SZ_TYPE,
                ),
            },
            DisplayEnumStep::Item {
                value: 2,
                hardware_ids: read_mock_multi_sz(&oversized_valid, REG_MULTI_SZ_TYPE),
            },
            DisplayEnumStep::End,
        ]);
        let mut applied = Vec::new();
        assert!(
            apply_to_unique_nvidia_target(sel, |dev| {
                applied.push(dev);
                Ok(())
            })
            .is_ok()
        );
        assert_eq!(applied, vec![2]);

        // Passive power gating still refuses to query a sleeping D3 adapter.
        let power = query_unique_display_power_state(sel, |_| Some(POWER_DEVICE_D3));
        assert_eq!(power, Some(POWER_DEVICE_D3));
        assert!(!can_query_adapter(power, false));
        assert!(can_query_adapter(power, true));

        // Oversized second NVIDIA adapter (4 KiB) must make selection ambiguous and block writes.
        let sel_ambiguous = run_selection(vec![
            DisplayEnumStep::Item {
                value: 1,
                hardware_ids: read_mock_multi_sz(
                    &encode_multi_sz(&["PCI\\VEN_10DE&DEV_2860"]),
                    REG_MULTI_SZ_TYPE,
                ),
            },
            DisplayEnumStep::Item {
                value: 2,
                hardware_ids: read_mock_multi_sz(&oversized_valid, REG_MULTI_SZ_TYPE),
            },
            DisplayEnumStep::End,
        ]);
        let mut write_called = false;
        assert!(
            apply_to_unique_nvidia_target(sel_ambiguous, |_| {
                write_called = true;
                Ok(())
            })
            .is_err()
        );
        assert!(!write_called);
        assert_eq!(
            query_unique_display_power_state(sel_ambiguous, |_| Some(POWER_DEVICE_D0)),
            None
        );

        // Unreadable, >16 KiB oversized, or malformed sibling must block writes and power D0 trust.
        let mut embedded_empty = encode_multi_sz(&["PCI\\VEN_8086"]);
        embedded_empty.extend(encode_multi_sz(&["PCI\\VEN_10DE"]));
        let cases = [
            Err(HardwareIdReadError::ReadFailed(5)),
            Err(HardwareIdReadError::Oversized(
                HARDWARE_ID_MAX_BUFFER_BYTES + 2,
            )),
            read_mock_multi_sz(&embedded_empty, REG_MULTI_SZ_TYPE),
            read_mock_multi_sz(&encode_multi_sz(&["PCI\\VEN_10DE"]), 1),
        ];
        for bad_ids in cases {
            let sel_bad = run_selection(vec![
                DisplayEnumStep::Item {
                    value: 1,
                    hardware_ids: read_mock_multi_sz(
                        &encode_multi_sz(&["PCI\\VEN_10DE&DEV_2860"]),
                        REG_MULTI_SZ_TYPE,
                    ),
                },
                DisplayEnumStep::Item {
                    value: 2,
                    hardware_ids: bad_ids,
                },
                DisplayEnumStep::End,
            ]);
            let mut called = false;
            let res = apply_to_unique_nvidia_target(sel_bad, |_| {
                called = true;
                Ok(())
            });
            assert!(res.is_err());
            assert!(res.unwrap_err().contains("identification failed"));
            assert!(!called);
            assert_eq!(
                query_unique_display_power_state(sel_bad, |_| {
                    called = true;
                    Some(POWER_DEVICE_D0)
                }),
                None
            );
            assert!(!called);
        }

        // Unexpected enumeration error after seeing one NVIDIA adapter blocks target selection.
        let sel_enum_err = run_selection(vec![
            DisplayEnumStep::Item {
                value: 1,
                hardware_ids: read_mock_multi_sz(
                    &encode_multi_sz(&["PCI\\VEN_10DE&DEV_2860"]),
                    REG_MULTI_SZ_TYPE,
                ),
            },
            DisplayEnumStep::Error(13),
        ]);
        let mut called = false;
        assert!(
            apply_to_unique_nvidia_target(sel_enum_err, |_| {
                called = true;
                Ok(())
            })
            .is_err()
        );
        assert!(!called);
    }
}
