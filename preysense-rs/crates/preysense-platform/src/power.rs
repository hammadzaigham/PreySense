//! Passive `CM_POWER_DATA` / `DEVPKEY_Device_PowerData` GPU power-state reader,
//! AC/battery/sleep/resume notifications, Windows power overlay GUIDs,
//! `AsyncChangeSignal`, and `HardwareOperationGate`.

use std::collections::HashMap;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use preysense_contracts::PowerSourceKind;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DEVNODE_STATUS_FLAGS, CM_Get_DevNode_PropertyW, CM_Get_DevNode_Status, CM_Get_Device_IDW,
    CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CM_PROB, CR_SUCCESS, DIGCF_PRESENT, DN_STARTED,
    HDEVINFO, SETUP_DI_REGISTRY_PROPERTY, SP_DEVINFO_DATA, SPDRP_HARDWAREID,
    SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW,
};
use windows::Win32::Devices::Properties::DEVPROPTYPE;
use windows::Win32::Foundation::{
    DEVPROPKEY, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS, HANDLE, HWND,
};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, HPOWERNOTIFY, RegisterPowerSettingNotification, SYSTEM_POWER_STATUS,
    UnregisterPowerSettingNotification,
};
use windows::Win32::System::Registry::REG_MULTI_SZ;
use windows::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_WINDOW_HANDLE, PBT_APMPOWERSTATUSCHANGE, PBT_APMRESUMEAUTOMATIC,
    PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE,
};

const SPDRP_DEVICE_POWER_DATA: SETUP_DI_REGISTRY_PROPERTY = SETUP_DI_REGISTRY_PROPERTY(0x1E);
use windows_core::{GUID, PCWSTR};

use crate::hid::OwnedDevInfoSet;
use crate::win32::{PlatformError, from_wide_null, to_wide_null};

/// Initial stack buffer size for `SPDRP_HARDWAREID` reads.
pub const HARDWARE_ID_INITIAL_BUFFER_BYTES: usize = 2048;
/// Maximum permitted `SPDRP_HARDWAREID` buffer size (16 KiB, matching `DeviceHelper.cs`).
pub const HARDWARE_ID_MAX_BUFFER_BYTES: usize = 16 * 1024;
const HARDWARE_ID_MAX_RETRIES: usize = 2;

/// Failure returned when reading or validating a display adapter's `SPDRP_HARDWAREID` list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareIdReadError {
    /// Win32 property read failed or returned an unexpected error code.
    ReadFailed(u32),
    /// Property exceeded `HARDWARE_ID_MAX_BUFFER_BYTES` or kept growing past retry limits.
    Oversized(usize),
    /// Property type was not `REG_MULTI_SZ` or UTF-16 `MULTI_SZ` framing/encoding was invalid.
    Malformed,
}

/// Raw result of a single `SetupDiGetDeviceRegistryPropertyW(SPDRP_HARDWAREID)` read attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawPropertyRead {
    Ok { reg_type: u32, bytes_read: usize },
    InsufficientBuffer { required_bytes: usize },
    Error(u32),
}

/// Single step yielded while passively enumerating present display-class devnodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayEnumStep<T> {
    Item {
        value: T,
        hardware_ids: Result<Vec<String>, HardwareIdReadError>,
    },
    End,
    Error(u32),
}

/// Outcome of resolving a unique present display adapter by hardware-ID substring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SingleDisplayMatch<T> {
    /// Enumeration completed cleanly with no read errors and exactly one matching adapter.
    Unique(T),
    /// Enumeration completed cleanly with no read errors and zero matching adapters.
    None,
    /// Two or more adapters matched the requested hardware-ID substring.
    Ambiguous,
    /// Enumeration or `SPDRP_HARDWAREID` validation failed; uniqueness could not be proven.
    ReadError,
}

fn win32_error_code(err: &windows_core::Error) -> u32 {
    let raw = err.code().0 as u32;
    if (raw & 0xFFFF_0000) == 0x8007_0000 {
        raw & 0xFFFF
    } else {
        raw
    }
}

/// Strictly parses a Windows `REG_MULTI_SZ` UTF-16LE byte buffer for `SPDRP_HARDWAREID`.
/// Rejects empty, odd-length, unterminated, trailing-data, embedded-empty, and lone-surrogate inputs.
pub fn parse_hardware_id_multi_sz(bytes: &[u8]) -> Result<Vec<String>, HardwareIdReadError> {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(2) {
        return Err(HardwareIdReadError::Malformed);
    }
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&chunk| u16::from_le_bytes(chunk))
        .collect();
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < units.len() {
        let Some(rel_end) = units[start..].iter().position(|&c| c == 0) else {
            return Err(HardwareIdReadError::Malformed);
        };
        if rel_end == 0 {
            if start + 1 != units.len() || out.is_empty() {
                return Err(HardwareIdReadError::Malformed);
            }
            return Ok(out);
        }
        let s = String::from_utf16(&units[start..start + rel_end])
            .map_err(|_| HardwareIdReadError::Malformed)?;
        out.push(s);
        start += rel_end + 1;
    }
    Err(HardwareIdReadError::Malformed)
}

/// Returns `true` when any parsed hardware ID contains `needle_upper` (ASCII case-insensitive).
pub fn hardware_ids_contain_ascii_ignore_case(hardware_ids: &[String], needle_upper: &str) -> bool {
    hardware_ids
        .iter()
        .any(|id| id.to_ascii_uppercase().contains(needle_upper))
}

/// Reads and strictly validates `SPDRP_HARDWAREID` using a bounded retry loop up to 16 KiB.
pub fn read_hardware_ids_with<F>(mut read_prop: F) -> Result<Vec<String>, HardwareIdReadError>
where
    F: FnMut(&mut [u8]) -> RawPropertyRead,
{
    let mut stack_buf = [0u8; HARDWARE_ID_INITIAL_BUFFER_BYTES];
    let mut required = match read_prop(&mut stack_buf) {
        RawPropertyRead::Ok {
            reg_type,
            bytes_read,
        } => {
            if reg_type != REG_MULTI_SZ.0 || bytes_read > stack_buf.len() {
                return Err(HardwareIdReadError::Malformed);
            }
            return parse_hardware_id_multi_sz(&stack_buf[..bytes_read]);
        }
        RawPropertyRead::InsufficientBuffer { required_bytes } => required_bytes,
        RawPropertyRead::Error(code) => return Err(HardwareIdReadError::ReadFailed(code)),
    };

    let mut current_capacity = stack_buf.len();
    for _ in 0..HARDWARE_ID_MAX_RETRIES {
        if required == 0 || required <= current_capacity {
            return Err(HardwareIdReadError::ReadFailed(ERROR_INSUFFICIENT_BUFFER.0));
        }
        if required > HARDWARE_ID_MAX_BUFFER_BYTES {
            return Err(HardwareIdReadError::Oversized(required));
        }
        let mut heap_buf = vec![0u8; required];
        current_capacity = heap_buf.len();
        match read_prop(&mut heap_buf) {
            RawPropertyRead::Ok {
                reg_type,
                bytes_read,
            } => {
                if reg_type != REG_MULTI_SZ.0 || bytes_read > heap_buf.len() {
                    return Err(HardwareIdReadError::Malformed);
                }
                return parse_hardware_id_multi_sz(&heap_buf[..bytes_read]);
            }
            RawPropertyRead::InsufficientBuffer { required_bytes } => {
                required = required_bytes;
            }
            RawPropertyRead::Error(code) => return Err(HardwareIdReadError::ReadFailed(code)),
        }
    }
    Err(HardwareIdReadError::Oversized(required))
}

/// Reads and strictly validates a devnode's `SPDRP_HARDWAREID` `REG_MULTI_SZ` list passively.
pub fn read_devnode_hardware_ids(
    dev_set: HDEVINFO,
    info: &SP_DEVINFO_DATA,
) -> Result<Vec<String>, HardwareIdReadError> {
    read_hardware_ids_with(|buf| {
        let mut reg_type = 0u32;
        let mut required = 0u32;
        // SAFETY: `dev_set` and `info` reference a live enumerated devnode; `buf` is writable.
        let result = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                dev_set,
                info,
                SPDRP_HARDWAREID,
                Some(&mut reg_type),
                Some(buf),
                Some(&mut required),
            )
        };
        match result {
            Ok(()) => RawPropertyRead::Ok {
                reg_type,
                bytes_read: required as usize,
            },
            Err(err) => {
                if err.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() {
                    RawPropertyRead::InsufficientBuffer {
                        required_bytes: required as usize,
                    }
                } else {
                    RawPropertyRead::Error(win32_error_code(&err))
                }
            }
        }
    })
}

/// Scans all display enumeration steps and returns `Unique` only when enumeration completes
/// with zero read/validation errors and exactly one adapter matching `needle_upper`.
pub fn select_single_display_adapter<T, F>(
    needle_upper: &str,
    mut next: F,
) -> SingleDisplayMatch<T>
where
    F: FnMut() -> DisplayEnumStep<T>,
{
    let mut found: Option<T> = None;
    loop {
        match next() {
            DisplayEnumStep::Item {
                value,
                hardware_ids,
            } => {
                let Ok(ids) = hardware_ids else {
                    return SingleDisplayMatch::ReadError;
                };
                if hardware_ids_contain_ascii_ignore_case(&ids, needle_upper) {
                    if found.is_some() {
                        return SingleDisplayMatch::Ambiguous;
                    }
                    found = Some(value);
                }
            }
            DisplayEnumStep::End => {
                return match found {
                    Some(value) => SingleDisplayMatch::Unique(value),
                    None => SingleDisplayMatch::None,
                };
            }
            DisplayEnumStep::Error(_) => return SingleDisplayMatch::ReadError,
        }
    }
}

/// Passively enumerates present display-class devnodes and invokes `map_match` only when
/// every enumerated adapter's `SPDRP_HARDWAREID` was validly read and exactly one matched.
pub fn find_single_present_display_device<R>(
    needle_upper: &str,
    map_match: impl FnOnce(HDEVINFO, &SP_DEVINFO_DATA) -> Option<R>,
) -> SingleDisplayMatch<R> {
    // SAFETY: Enumerates present display-class devnodes passively.
    let Ok(raw_set) = (unsafe {
        SetupDiGetClassDevsW(
            Some(&DISPLAY_CLASS_GUID),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT,
        )
    }) else {
        return SingleDisplayMatch::ReadError;
    };
    let Some(dev_set) = OwnedDevInfoSet::new(raw_set) else {
        return SingleDisplayMatch::ReadError;
    };

    let mut index = 0u32;
    let selection = select_single_display_adapter(needle_upper, || {
        let mut info = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `info.cbSize` is initialized properly.
        if let Err(err) = unsafe { SetupDiEnumDeviceInfo(dev_set.as_raw(), index, &mut info) } {
            return if err.code() == ERROR_NO_MORE_ITEMS.to_hresult() {
                DisplayEnumStep::End
            } else {
                DisplayEnumStep::Error(win32_error_code(&err))
            };
        }
        index += 1;
        let hardware_ids = read_devnode_hardware_ids(dev_set.as_raw(), &info);
        DisplayEnumStep::Item {
            value: info,
            hardware_ids,
        }
    });

    match selection {
        SingleDisplayMatch::Unique(info) => match map_match(dev_set.as_raw(), &info) {
            Some(value) => SingleDisplayMatch::Unique(value),
            None => SingleDisplayMatch::ReadError,
        },
        SingleDisplayMatch::None => SingleDisplayMatch::None,
        SingleDisplayMatch::Ambiguous => SingleDisplayMatch::Ambiguous,
        SingleDisplayMatch::ReadError => SingleDisplayMatch::ReadError,
    }
}

/// Fail-closed discrete-GPU-only evaluator over display enumeration steps.
/// Any hardware-ID read error or unexpected enumeration error conservatively returns `false`.
pub fn evaluate_discrete_gpu_only<T, FNext, FRunning>(
    mut next: FNext,
    mut is_running: FRunning,
) -> bool
where
    FNext: FnMut() -> DisplayEnumStep<T>,
    FRunning: FnMut(&T) -> bool,
{
    let mut integrated_running = false;
    let mut discrete_running = false;
    let mut has_integrated = false;
    let mut has_discrete = false;

    loop {
        match next() {
            DisplayEnumStep::Item {
                value,
                hardware_ids,
            } => {
                let Ok(ids) = hardware_ids else {
                    return false;
                };
                let is_integrated = hardware_ids_contain_ascii_ignore_case(&ids, "VEN_8086")
                    || hardware_ids_contain_ascii_ignore_case(&ids, "VEN_1002");
                let is_discrete =
                    !is_integrated && hardware_ids_contain_ascii_ignore_case(&ids, "VEN_10DE");
                if !is_integrated && !is_discrete {
                    continue;
                }
                has_integrated |= is_integrated;
                has_discrete |= is_discrete;
                if is_running(&value) {
                    integrated_running |= is_integrated;
                    discrete_running |= is_discrete;
                }
            }
            DisplayEnumStep::End => break,
            DisplayEnumStep::Error(_) => return false,
        }
    }

    if discrete_running || integrated_running {
        discrete_running && !integrated_running
    } else {
        has_discrete && !has_integrated
    }
}

/// Display adapter class GUID `{4d36e968-e325-11ce-bfc1-08002be10318}`.
pub const DISPLAY_CLASS_GUID: GUID = GUID::from_u128(0x4d36e968_e325_11ce_bfc1_08002be10318);

/// `DEVPKEY_Device_PowerData` (`{a45c254e-df1c-4efd-8020-67d146a850e0}`, pid 32).
pub const DEVPKEY_DEVICE_POWER_DATA: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 32,
};

/// Windows 11 Power Mode overlay scheme GUIDs matching `AcerWmi.cs`.
pub const WINDOWS_POWER_OVERLAY_EFFICIENCY: GUID =
    GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
pub const WINDOWS_POWER_OVERLAY_BALANCED: GUID = GUID::from_u128(0);
pub const WINDOWS_POWER_OVERLAY_PERFORMANCE: GUID =
    GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);

/// Passive Windows device power state (`PowerDeviceD0`..`PowerDeviceD3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DevicePowerState {
    D0 = 1,
    D1 = 2,
    D2 = 3,
    D3 = 4,
}

impl DevicePowerState {
    /// True only when Windows reports the device actively powered in D0.
    pub const fn is_awake(self) -> bool {
        matches!(self, Self::D0)
    }

    /// True when Windows reports any low-power sleep state (D1–D3/D3cold).
    pub const fn is_sleeping(self) -> bool {
        !self.is_awake()
    }
}

/// Decodes Windows `CM_POWER_DATA` bytes passively without touching the GPU driver.
pub fn decode_display_device_power_state(power_data: &[u8]) -> Option<DevicePowerState> {
    if power_data.len() < 8 {
        return None;
    }
    let size = u32::from_le_bytes([power_data[0], power_data[1], power_data[2], power_data[3]]);
    if size < 8 || size as usize > power_data.len() {
        return None;
    }
    let state = i32::from_le_bytes([power_data[4], power_data[5], power_data[6], power_data[7]]);
    match state {
        1 => Some(DevicePowerState::D0),
        2 => Some(DevicePowerState::D1),
        3 => Some(DevicePowerState::D2),
        4 => Some(DevicePowerState::D3),
        _ => None,
    }
}

/// Caches devnode instance IDs and passive `CM_POWER_DATA` reads with a short TTL.
#[derive(Debug)]
pub struct DisplayPowerStateCache {
    ttl: Duration,
    entries: Mutex<HashMap<String, CacheEntry>>,
}

#[derive(Debug, Clone)]
struct CacheEntry {
    instance_id: Option<String>,
    state: Option<DevicePowerState>,
    sampled_at: Instant,
}

impl Default for DisplayPowerStateCache {
    fn default() -> Self {
        Self::new(Duration::from_millis(500))
    }
}

impl DisplayPowerStateCache {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: Mutex::new(HashMap::new()),
        }
    }

    pub fn invalidate(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Reads the passive power state for the first display adapter matching `hw_id_substring`.
    pub fn read(&self, hw_id_substring: &str) -> Option<DevicePowerState> {
        let key = hw_id_substring.to_ascii_uppercase();
        let now = Instant::now();
        let cached_instance_id = {
            let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = entries.get(&key) {
                if now.duration_since(entry.sampled_at) < self.ttl {
                    return entry.state;
                }
                entry.instance_id.clone()
            } else {
                None
            }
        };

        let (instance_id, state) = if let Some(id) = cached_instance_id
            && let Some(st) = try_read_power_state_by_instance_id(&id)
        {
            (Some(id), Some(st))
        } else {
            query_display_device_power_state(&key)
        };

        {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            entries.insert(
                key,
                CacheEntry {
                    instance_id,
                    state,
                    sampled_at: now,
                },
            );
        }
        state
    }
}

fn try_read_power_state_by_instance_id(instance_id: &str) -> Option<DevicePowerState> {
    let mut dev_inst = 0u32;
    let wide = to_wide_null(instance_id);
    // SAFETY: `wide` is null-terminated; `CM_Locate_DevNodeW` is passive.
    let status = unsafe {
        CM_Locate_DevNodeW(
            &mut dev_inst,
            PCWSTR(wide.as_ptr()),
            CM_LOCATE_DEVNODE_NORMAL,
        )
    };
    if status != CR_SUCCESS {
        return None;
    }
    let mut buf = [0u8; 256];
    let mut buf_len = buf.len() as u32;
    let mut prop_type = DEVPROPTYPE::default();
    let key = DEVPKEY_DEVICE_POWER_DATA;
    // SAFETY: Reads Windows-maintained power-state metadata without waking the device.
    let status = unsafe {
        CM_Get_DevNode_PropertyW(
            dev_inst,
            &key,
            &mut prop_type,
            Some(buf.as_mut_ptr()),
            &mut buf_len,
            0,
        )
    };
    if status != CR_SUCCESS || buf_len as usize > buf.len() {
        return None;
    }
    decode_display_device_power_state(&buf[..buf_len as usize])
}

fn query_display_device_power_state(
    hw_id_upper: &str,
) -> (Option<String>, Option<DevicePowerState>) {
    match find_single_present_display_device(hw_id_upper, |dev_set, info| {
        let mut id_buf = [0u16; 512];
        // SAFETY: Reads the devnode instance ID string passively.
        let instance_id =
            if unsafe { CM_Get_Device_IDW(info.DevInst, &mut id_buf, 0) } == CR_SUCCESS {
                let s = from_wide_null(&id_buf);
                if s.trim().is_empty() { None } else { Some(s) }
            } else {
                None
            };

        let mut power_buf = [0u8; 256];
        let mut required = 0u32;
        // SAFETY: Reads `SPDRP_DEVICE_POWER_DATA` maintained by Configuration Manager.
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                dev_set,
                info,
                SPDRP_DEVICE_POWER_DATA,
                None,
                Some(&mut power_buf),
                Some(&mut required),
            )
        };
        let state = if ok.is_ok() && (required as usize) <= power_buf.len() {
            decode_display_device_power_state(&power_buf[..required as usize])
        } else {
            None
        };
        Some((instance_id, state))
    }) {
        SingleDisplayMatch::Unique(result) => result,
        SingleDisplayMatch::None
        | SingleDisplayMatch::Ambiguous
        | SingleDisplayMatch::ReadError => (None, None),
    }
}

/// Passive check returning true when a matching device (e.g. `VEN_10DE`) is present in the display class.
pub fn has_present_display_device(hw_id_substring: &str) -> bool {
    let needle_upper = hw_id_substring.to_ascii_uppercase();
    // SAFETY: Enumerates present display class devnodes passively.
    let Ok(raw_set) = (unsafe {
        SetupDiGetClassDevsW(
            Some(&DISPLAY_CLASS_GUID),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT,
        )
    }) else {
        return false;
    };
    let Some(dev_set) = OwnedDevInfoSet::new(raw_set) else {
        return false;
    };

    let mut index = 0u32;
    loop {
        let mut info = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `info.cbSize` is initialized.
        if unsafe { SetupDiEnumDeviceInfo(dev_set.as_raw(), index, &mut info) }.is_err() {
            break;
        }
        index += 1;
        if let Ok(ids) = read_devnode_hardware_ids(dev_set.as_raw(), &info)
            && hardware_ids_contain_ascii_ignore_case(&ids, &needle_upper)
        {
            return true;
        }
    }
    false
}

/// Passive check matching `DeviceHelper.IsDiscreteGpuOnlyDisplay`.
/// Never wakes a sleeping dGPU.
pub fn is_discrete_gpu_only_display() -> bool {
    // SAFETY: Passive Configuration Manager devnode status check.
    let Ok(raw_set) = (unsafe {
        SetupDiGetClassDevsW(
            Some(&DISPLAY_CLASS_GUID),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT,
        )
    }) else {
        return false;
    };
    let Some(dev_set) = OwnedDevInfoSet::new(raw_set) else {
        return false;
    };

    let mut index = 0u32;
    evaluate_discrete_gpu_only(
        || {
            let mut info = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            // SAFETY: `info.cbSize` is initialized.
            if let Err(err) = unsafe { SetupDiEnumDeviceInfo(dev_set.as_raw(), index, &mut info) } {
                return if err.code() == ERROR_NO_MORE_ITEMS.to_hresult() {
                    DisplayEnumStep::End
                } else {
                    DisplayEnumStep::Error(win32_error_code(&err))
                };
            }
            index += 1;
            let hardware_ids = read_devnode_hardware_ids(dev_set.as_raw(), &info);
            DisplayEnumStep::Item {
                value: info.DevInst,
                hardware_ids,
            }
        },
        |&dev_inst| {
            let mut status = CM_DEVNODE_STATUS_FLAGS(0);
            let mut problem = CM_PROB(0);
            // SAFETY: Reads CM status flags passively.
            (unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, dev_inst, 0) }) == CR_SUCCESS
                && problem.0 == 0
                && (status.0 & DN_STARTED.0) != 0
        },
    )
}

/// Passive query of whether a single NVIDIA display adapter is disabled (`CM_PROB_DISABLED = 22`).
pub fn read_nvidia_display_disabled() -> Option<bool> {
    let SingleDisplayMatch::Unique(dev_inst) =
        find_single_present_display_device("VEN_10DE", |_, info| Some(info.DevInst))
    else {
        return None;
    };
    let mut status = CM_DEVNODE_STATUS_FLAGS(0);
    let mut problem = CM_PROB(0);
    // SAFETY: Reads CM status flags passively.
    if unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, dev_inst, 0) } != CR_SUCCESS {
        return None;
    }
    match problem.0 {
        0 => Some(false),
        22 => Some(true),
        _ => None,
    }
}

/// Reads current AC/battery power source using `GetSystemPowerStatus`.
pub fn read_system_power_source() -> PowerSourceKind {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: Valid output struct pointer.
    if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
        return PowerSourceKind::Unknown;
    }
    match status.ACLineStatus {
        0 => PowerSourceKind::Battery,
        1 => PowerSourceKind::Ac,
        _ => PowerSourceKind::Unknown,
    }
}

/// Decoded `WM_POWERBROADCAST` notification code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemPowerEvent {
    PowerSourceChanged,
    Suspend,
    ResumeAutomatic,
    ResumeSuspend,
    PowerSettingChanged,
    Other(u32),
}

pub const fn decode_wm_powerbroadcast(wparam: usize) -> SystemPowerEvent {
    match wparam as u32 {
        PBT_APMPOWERSTATUSCHANGE => SystemPowerEvent::PowerSourceChanged,
        PBT_APMSUSPEND => SystemPowerEvent::Suspend,
        PBT_APMRESUMEAUTOMATIC => SystemPowerEvent::ResumeAutomatic,
        PBT_APMRESUMESUSPEND => SystemPowerEvent::ResumeSuspend,
        PBT_POWERSETTINGCHANGE => SystemPowerEvent::PowerSettingChanged,
        other => SystemPowerEvent::Other(other),
    }
}

/// RAII handle for `RegisterPowerSettingNotification`.
#[derive(Debug)]
pub struct OwnedPowerSettingNotification(HPOWERNOTIFY);

impl OwnedPowerSettingNotification {
    pub fn register(hwnd: HWND, setting_guid: &GUID) -> Result<Self, PlatformError> {
        // SAFETY: Registers a window handle for `WM_POWERBROADCAST` notifications.
        let handle = unsafe {
            RegisterPowerSettingNotification(
                HANDLE(hwnd.0),
                setting_guid,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
        }
        .map_err(|_| PlatformError::last_os("RegisterPowerSettingNotification"))?;
        Ok(Self(handle))
    }
}

impl Drop for OwnedPowerSettingNotification {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Balances `RegisterPowerSettingNotification`.
            unsafe {
                let _ = UnregisterPowerSettingNotification(self.0);
            }
        }
    }
}

/// Event-driven change signal backed by a `Mutex` + `Condvar` (zero polling timers).
#[derive(Debug, Default)]
pub struct AsyncChangeSignal {
    epoch: Mutex<u64>,
    cv: Condvar,
}

impl AsyncChangeSignal {
    pub fn new() -> Self {
        Self::default()
    }

    /// Captures the current epoch before checking shared state to prevent missed wakeups.
    pub fn snapshot_epoch(&self) -> u64 {
        *self.epoch.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Wakes all waiters.
    pub fn pulse(&self) {
        let mut epoch = self.epoch.lock().unwrap_or_else(|e| e.into_inner());
        *epoch = epoch.wrapping_add(1);
        self.cv.notify_all();
    }

    /// Blocks until `pulse()` advances past `seen_epoch` or `timeout` elapses.
    /// Returns `true` if signaled, `false` on timeout.
    pub fn wait_since(&self, seen_epoch: u64, timeout: Duration) -> bool {
        let guard = self.epoch.lock().unwrap_or_else(|e| e.into_inner());
        let (guard, result) = self
            .cv
            .wait_timeout_while(guard, timeout, |ep| *ep == seen_epoch)
            .unwrap_or_else(|e| e.into_inner());
        *guard != seen_epoch || !result.timed_out()
    }
}

/// Serializes telemetry reads against display/MUX switches so sensor handles are never
/// retained across GPU adapter transitions (matching `HardwareOperationGate.cs`).
#[derive(Debug, Default)]
pub struct HardwareOperationGate {
    busy: Mutex<bool>,
    cv: Condvar,
}

/// RAII lease releasing `HardwareOperationGate` on drop.
#[derive(Debug)]
pub struct HardwareGateLease<'a> {
    gate: &'a HardwareOperationGate,
}

impl Drop for HardwareGateLease<'_> {
    fn drop(&mut self) {
        let mut busy = self.gate.busy.lock().unwrap_or_else(|e| e.into_inner());
        *busy = false;
        self.gate.cv.notify_one();
    }
}

impl HardwareOperationGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Attempts to acquire the gate for telemetry sampling within `timeout`.
    pub fn try_enter_telemetry(&self, timeout: Duration) -> Option<HardwareGateLease<'_>> {
        self.try_acquire(timeout)
    }

    /// Acquires the gate for display switching (default 5s timeout matching C# oracle).
    pub fn enter_display_switch(
        &self,
        timeout: Duration,
    ) -> Result<HardwareGateLease<'_>, PlatformError> {
        self.try_acquire(timeout).ok_or_else(|| {
            PlatformError::Unavailable(
                "A sensor read is still running. GPU switching was postponed.".into(),
            )
        })
    }

    fn try_acquire(&self, timeout: Duration) -> Option<HardwareGateLease<'_>> {
        let mut busy = crate::try_lock_unpoisoned(&self.busy)?;
        if !*busy {
            *busy = true;
            return Some(HardwareGateLease { gate: self });
        }
        if timeout.is_zero() {
            return None;
        }
        let (mut guard, _result) = self
            .cv
            .wait_timeout_while(busy, timeout, |b| *b)
            .unwrap_or_else(|e| e.into_inner());
        if !*guard {
            *guard = true;
            Some(HardwareGateLease { gate: self })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_cm_power_data_validates_size_and_range() {
        assert_eq!(decode_display_device_power_state(&[]), None);
        assert_eq!(
            decode_display_device_power_state(&[8, 0, 0, 0, 1, 0, 0]),
            None
        );
        assert_eq!(
            decode_display_device_power_state(&[8, 0, 0, 0, 1, 0, 0, 0]),
            Some(DevicePowerState::D0)
        );
        assert_eq!(
            decode_display_device_power_state(&[56, 0, 0, 0, 4, 0, 0, 0]),
            None,
            "declared size exceeding buffer length must be rejected"
        );
        let mut full = vec![0u8; 56];
        full[0..4].copy_from_slice(&56u32.to_le_bytes());
        full[4..8].copy_from_slice(&4i32.to_le_bytes());
        assert_eq!(
            decode_display_device_power_state(&full),
            Some(DevicePowerState::D3)
        );
        assert!(DevicePowerState::D3.is_sleeping());
        assert!(DevicePowerState::D0.is_awake());

        full[4..8].copy_from_slice(&5i32.to_le_bytes());
        assert_eq!(decode_display_device_power_state(&full), None);
    }

    #[test]
    fn wm_powerbroadcast_codes_decode_correctly() {
        assert_eq!(
            decode_wm_powerbroadcast(PBT_APMPOWERSTATUSCHANGE as usize),
            SystemPowerEvent::PowerSourceChanged
        );
        assert_eq!(
            decode_wm_powerbroadcast(PBT_APMSUSPEND as usize),
            SystemPowerEvent::Suspend
        );
        assert_eq!(
            decode_wm_powerbroadcast(PBT_APMRESUMEAUTOMATIC as usize),
            SystemPowerEvent::ResumeAutomatic
        );
        assert_eq!(
            decode_wm_powerbroadcast(PBT_APMRESUMESUSPEND as usize),
            SystemPowerEvent::ResumeSuspend
        );
        assert_eq!(
            decode_wm_powerbroadcast(PBT_POWERSETTINGCHANGE as usize),
            SystemPowerEvent::PowerSettingChanged
        );
    }

    #[test]
    fn devpkey_device_power_data_matches_devpkey_h() {
        assert_eq!(
            DEVPKEY_DEVICE_POWER_DATA.fmtid,
            GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0)
        );
        assert_eq!(DEVPKEY_DEVICE_POWER_DATA.pid, 32);
    }

    #[test]
    fn gate_rejects_reentry_and_recovers_after_poison() {
        let gate = HardwareOperationGate::new();
        let _ = std::panic::catch_unwind(|| {
            let _busy = gate.busy.lock().unwrap();
            assert!(gate.try_enter_telemetry(Duration::ZERO).is_none());
            panic!("simulated gate failure");
        });
        let lease = gate.enter_display_switch(Duration::ZERO).unwrap();
        assert!(gate.try_enter_telemetry(Duration::ZERO).is_none());
        drop(lease);
        assert!(gate.try_enter_telemetry(Duration::ZERO).is_some());
    }

    #[test]
    fn async_change_signal_and_hardware_gate() {
        let sig = AsyncChangeSignal::new();
        let e0 = sig.snapshot_epoch();
        assert!(!sig.wait_since(e0, Duration::from_millis(10)));
        sig.pulse();
        assert!(sig.wait_since(e0, Duration::from_millis(50)));

        let gate = HardwareOperationGate::new();
        let lease = gate
            .try_enter_telemetry(Duration::ZERO)
            .expect("first lease must succeed");
        assert!(gate.try_enter_telemetry(Duration::ZERO).is_none());
        assert!(
            gate.enter_display_switch(Duration::from_millis(10))
                .is_err()
        );
        drop(lease);
        assert!(gate.enter_display_switch(Duration::ZERO).is_ok());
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

    fn build_oversized_multi_sz(target_bytes: usize, tail: &str) -> Vec<u8> {
        let pad_entry = "PCI\\VEN_0000&DEV_0000&SUBSYS_00000000&REV_00";
        let mut entries: Vec<String> = Vec::new();
        let tail_bytes = (tail.encode_utf16().count() + 2) * 2;
        let mut current_bytes = tail_bytes;
        while current_bytes < target_bytes {
            let remaining = target_bytes - current_bytes;
            let entry_bytes = (pad_entry.encode_utf16().count() + 1) * 2;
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

    #[test]
    fn parse_hardware_id_multi_sz_accepts_valid_and_rejects_malformed() {
        let valid = encode_multi_sz(&["PCI\\VEN_8086&DEV_7D55", "PCI\\VEN_8086"]);
        assert_eq!(
            parse_hardware_id_multi_sz(&valid).unwrap(),
            vec!["PCI\\VEN_8086&DEV_7D55", "PCI\\VEN_8086"]
        );

        let single = encode_multi_sz(&["PCI\\VEN_10DE&DEV_2860"]);
        assert_eq!(
            parse_hardware_id_multi_sz(&single).unwrap(),
            vec!["PCI\\VEN_10DE&DEV_2860"]
        );

        // Empty and too short.
        assert_eq!(
            parse_hardware_id_multi_sz(&[]),
            Err(HardwareIdReadError::Malformed)
        );
        assert_eq!(
            parse_hardware_id_multi_sz(&[0, 0]),
            Err(HardwareIdReadError::Malformed)
        );
        assert_eq!(
            parse_hardware_id_multi_sz(&[0, 0, 0, 0]),
            Err(HardwareIdReadError::Malformed)
        );

        // Odd byte length.
        let mut odd = single.clone();
        odd.push(0);
        assert_eq!(
            parse_hardware_id_multi_sz(&odd),
            Err(HardwareIdReadError::Malformed)
        );

        // Missing final NUL terminator (only single NUL).
        let single_nul = &single[..single.len() - 2];
        assert_eq!(
            parse_hardware_id_multi_sz(single_nul),
            Err(HardwareIdReadError::Malformed)
        );

        // No NUL terminator at all.
        let no_nul: Vec<u8> = "PCI\\VEN_10DE"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            parse_hardware_id_multi_sz(&no_nul),
            Err(HardwareIdReadError::Malformed)
        );

        // Embedded empty string before hidden VEN_10DE entry.
        let mut embedded_empty = encode_multi_sz(&["PCI\\VEN_8086"]);
        embedded_empty.extend(encode_multi_sz(&["PCI\\VEN_10DE"]));
        assert_eq!(
            parse_hardware_id_multi_sz(&embedded_empty),
            Err(HardwareIdReadError::Malformed)
        );

        // Extra trailing NUL after double-NUL terminator.
        let mut extra_nul = single.clone();
        extra_nul.extend_from_slice(&0u16.to_le_bytes());
        assert_eq!(
            parse_hardware_id_multi_sz(&extra_nul),
            Err(HardwareIdReadError::Malformed)
        );

        // Leading empty string.
        let mut leading_nul = vec![0u8, 0u8];
        leading_nul.extend_from_slice(&single);
        assert_eq!(
            parse_hardware_id_multi_sz(&leading_nul),
            Err(HardwareIdReadError::Malformed)
        );

        // Lone UTF-16 surrogate.
        let lone_surrogate: Vec<u8> = [0x0041u16, 0xD800u16, 0, 0]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            parse_hardware_id_multi_sz(&lone_surrogate),
            Err(HardwareIdReadError::Malformed)
        );
    }

    #[test]
    fn read_hardware_ids_with_retries_up_to_16k_and_bounds_failures() {
        // 4 KiB valid oversized list succeeds on retry.
        let four_kib = build_oversized_multi_sz(4096, "PCI\\VEN_10DE&DEV_2860");
        let mut calls = 0usize;
        let parsed = read_hardware_ids_with(|buf| {
            calls += 1;
            if buf.len() < four_kib.len() {
                RawPropertyRead::InsufficientBuffer {
                    required_bytes: four_kib.len(),
                }
            } else {
                buf[..four_kib.len()].copy_from_slice(&four_kib);
                RawPropertyRead::Ok {
                    reg_type: REG_MULTI_SZ.0,
                    bytes_read: four_kib.len(),
                }
            }
        })
        .expect("4 KiB MULTI_SZ must succeed via bounded retry");
        assert_eq!(calls, 2);
        assert!(hardware_ids_contain_ascii_ignore_case(&parsed, "VEN_10DE"));

        // Exact 16 KiB boundary succeeds.
        let exact_16k = build_oversized_multi_sz(HARDWARE_ID_MAX_BUFFER_BYTES, "PCI\\VEN_10DE");
        assert_eq!(exact_16k.len(), HARDWARE_ID_MAX_BUFFER_BYTES);
        let parsed_16k = read_hardware_ids_with(|buf| {
            if buf.len() < exact_16k.len() {
                RawPropertyRead::InsufficientBuffer {
                    required_bytes: exact_16k.len(),
                }
            } else {
                buf[..exact_16k.len()].copy_from_slice(&exact_16k);
                RawPropertyRead::Ok {
                    reg_type: REG_MULTI_SZ.0,
                    bytes_read: exact_16k.len(),
                }
            }
        })
        .expect("exact 16 KiB MULTI_SZ must succeed");
        assert!(hardware_ids_contain_ascii_ignore_case(
            &parsed_16k,
            "VEN_10DE"
        ));

        // 16 KiB + 2 bytes is rejected immediately without heap retry.
        let mut oversized_calls = 0usize;
        let err = read_hardware_ids_with(|_| {
            oversized_calls += 1;
            RawPropertyRead::InsufficientBuffer {
                required_bytes: HARDWARE_ID_MAX_BUFFER_BYTES + 2,
            }
        });
        assert_eq!(
            err,
            Err(HardwareIdReadError::Oversized(
                HARDWARE_ID_MAX_BUFFER_BYTES + 2
            ))
        );
        assert_eq!(oversized_calls, 1);

        // Wrong registry type (e.g. REG_SZ = 1) is rejected.
        let wrong_type = read_hardware_ids_with(|buf| {
            let bytes = encode_multi_sz(&["PCI\\VEN_10DE"]);
            buf[..bytes.len()].copy_from_slice(&bytes);
            RawPropertyRead::Ok {
                reg_type: 1,
                bytes_read: bytes.len(),
            }
        });
        assert_eq!(wrong_type, Err(HardwareIdReadError::Malformed));

        // Reported bytes_read exceeding buffer length is rejected.
        let overflow_len = read_hardware_ids_with(|buf| RawPropertyRead::Ok {
            reg_type: REG_MULTI_SZ.0,
            bytes_read: buf.len() + 2,
        });
        assert_eq!(overflow_len, Err(HardwareIdReadError::Malformed));

        // Property that keeps growing past retry limit terminates cleanly.
        let mut grow_calls = 0usize;
        let mut next_size = 3000usize;
        let growing = read_hardware_ids_with(|_| {
            grow_calls += 1;
            let req = next_size;
            next_size += 1024;
            RawPropertyRead::InsufficientBuffer {
                required_bytes: req,
            }
        });
        assert_eq!(growing, Err(HardwareIdReadError::Oversized(5048)));
        assert_eq!(grow_calls, HARDWARE_ID_MAX_RETRIES + 1);

        // Unreadable property error is propagated.
        let read_err = read_hardware_ids_with(|_| RawPropertyRead::Error(5));
        assert_eq!(read_err, Err(HardwareIdReadError::ReadFailed(5)));

        // Bogus insufficient buffer with required <= current capacity stops immediately.
        let bogus_req = read_hardware_ids_with(|_| RawPropertyRead::InsufficientBuffer {
            required_bytes: 512,
        });
        assert_eq!(
            bogus_req,
            Err(HardwareIdReadError::ReadFailed(ERROR_INSUFFICIENT_BUFFER.0))
        );
    }

    #[test]
    fn select_single_display_adapter_fails_closed_on_errors_and_ambiguity() {
        let run = |steps: Vec<DisplayEnumStep<u32>>| {
            let mut iter = steps.into_iter();
            select_single_display_adapter("VEN_10DE", || iter.next().unwrap_or(DisplayEnumStep::End))
        };

        // Unique match after iGPU.
        assert_eq!(
            run(vec![
                DisplayEnumStep::Item {
                    value: 1,
                    hardware_ids: Ok(vec!["PCI\\VEN_8086&DEV_7D55".into()]),
                },
                DisplayEnumStep::Item {
                    value: 2,
                    hardware_ids: Ok(vec!["PCI\\VEN_10DE&DEV_2860".into()]),
                },
                DisplayEnumStep::End,
            ]),
            SingleDisplayMatch::Unique(2)
        );

        // Two matching adapters -> Ambiguous.
        assert_eq!(
            run(vec![
                DisplayEnumStep::Item {
                    value: 1,
                    hardware_ids: Ok(vec!["PCI\\VEN_10DE&DEV_2860".into()]),
                },
                DisplayEnumStep::Item {
                    value: 2,
                    hardware_ids: Ok(vec!["PCI\\VEN_10DE&DEV_28E0".into()]),
                },
                DisplayEnumStep::End,
            ]),
            SingleDisplayMatch::Ambiguous
        );

        // Unreadable, malformed, or oversized sibling invalidates uniqueness.
        for bad in [
            HardwareIdReadError::ReadFailed(5),
            HardwareIdReadError::Malformed,
            HardwareIdReadError::Oversized(HARDWARE_ID_MAX_BUFFER_BYTES + 2),
        ] {
            assert_eq!(
                run(vec![
                    DisplayEnumStep::Item {
                        value: 1,
                        hardware_ids: Ok(vec!["PCI\\VEN_10DE&DEV_2860".into()]),
                    },
                    DisplayEnumStep::Item {
                        value: 2,
                        hardware_ids: Err(bad),
                    },
                    DisplayEnumStep::End,
                ]),
                SingleDisplayMatch::ReadError
            );
        }

        // Unexpected enumeration error after finding one NVIDIA adapter -> ReadError.
        assert_eq!(
            run(vec![
                DisplayEnumStep::Item {
                    value: 1,
                    hardware_ids: Ok(vec!["PCI\\VEN_10DE&DEV_2860".into()]),
                },
                DisplayEnumStep::Error(13),
            ]),
            SingleDisplayMatch::ReadError
        );

        // No matches with clean end -> None.
        assert_eq!(
            run(vec![
                DisplayEnumStep::Item {
                    value: 1,
                    hardware_ids: Ok(vec!["PCI\\VEN_8086&DEV_7D55".into()]),
                },
                DisplayEnumStep::End,
            ]),
            SingleDisplayMatch::None
        );
    }

    #[test]
    fn evaluate_discrete_gpu_only_fails_closed_on_errors() {
        let run = |steps: Vec<DisplayEnumStep<bool>>| {
            let mut iter = steps.into_iter();
            evaluate_discrete_gpu_only(
                || iter.next().unwrap_or(DisplayEnumStep::End),
                |&running| running,
            )
        };

        assert!(run(vec![
            DisplayEnumStep::Item {
                value: true,
                hardware_ids: Ok(vec!["PCI\\VEN_10DE&DEV_2860".into()]),
            },
            DisplayEnumStep::Item {
                value: false,
                hardware_ids: Ok(vec!["PCI\\VEN_8086&DEV_7D55".into()]),
            },
            DisplayEnumStep::End,
        ]));

        assert!(!run(vec![
            DisplayEnumStep::Item {
                value: true,
                hardware_ids: Ok(vec!["PCI\\VEN_10DE&DEV_2860".into()]),
            },
            DisplayEnumStep::Item {
                value: true,
                hardware_ids: Ok(vec!["PCI\\VEN_8086&DEV_7D55".into()]),
            },
            DisplayEnumStep::End,
        ]));

        // Unreadable iGPU must NOT falsely report discrete-only.
        assert!(!run(vec![
            DisplayEnumStep::Item {
                value: true,
                hardware_ids: Ok(vec!["PCI\\VEN_10DE&DEV_2860".into()]),
            },
            DisplayEnumStep::Item {
                value: true,
                hardware_ids: Err(HardwareIdReadError::Malformed),
            },
            DisplayEnumStep::End,
        ]));

        // Unexpected enum error must NOT falsely report discrete-only.
        assert!(!run(vec![
            DisplayEnumStep::Item {
                value: true,
                hardware_ids: Ok(vec!["PCI\\VEN_10DE&DEV_2860".into()]),
            },
            DisplayEnumStep::Error(87),
        ]));
    }
}
