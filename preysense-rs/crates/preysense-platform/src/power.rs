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
    SETUP_DI_REGISTRY_PROPERTY, SP_DEVINFO_DATA, SPDRP_HARDWAREID, SetupDiEnumDeviceInfo,
    SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW,
};
use windows::Win32::Devices::Properties::DEVPROPTYPE;
use windows::Win32::Foundation::{DEVPROPKEY, HANDLE, HWND};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, HPOWERNOTIFY, RegisterPowerSettingNotification, SYSTEM_POWER_STATUS,
    UnregisterPowerSettingNotification,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_WINDOW_HANDLE, PBT_APMPOWERSTATUSCHANGE, PBT_APMRESUMEAUTOMATIC,
    PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE,
};

const SPDRP_DEVICE_POWER_DATA: SETUP_DI_REGISTRY_PROPERTY = SETUP_DI_REGISTRY_PROPERTY(0x1E);
use windows_core::{GUID, PCWSTR};

use crate::hid::OwnedDevInfoSet;
use crate::win32::{PlatformError, from_wide_multi_sz, from_wide_null, to_wide_null};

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
    if status != CR_SUCCESS {
        return None;
    }
    decode_display_device_power_state(&buf[..buf_len.min(buf.len() as u32) as usize])
}

fn query_display_device_power_state(
    hw_id_upper: &str,
) -> (Option<String>, Option<DevicePowerState>) {
    // SAFETY: Enumerates present display class devnodes passively.
    let Ok(raw_set) = (unsafe {
        SetupDiGetClassDevsW(
            Some(&DISPLAY_CLASS_GUID),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT,
        )
    }) else {
        return (None, None);
    };
    let Some(dev_set) = OwnedDevInfoSet::new(raw_set) else {
        return (None, None);
    };

    let mut index = 0u32;
    loop {
        let mut info = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `info.cbSize` is initialized properly.
        if unsafe { SetupDiEnumDeviceInfo(dev_set.as_raw(), index, &mut info) }.is_err() {
            break;
        }
        index += 1;

        if !devnode_contains_hw_id(dev_set.as_raw(), &info, hw_id_upper) {
            continue;
        }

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
                dev_set.as_raw(),
                &info,
                SPDRP_DEVICE_POWER_DATA,
                None,
                Some(&mut power_buf),
                Some(&mut required),
            )
        };
        let state = if ok.is_ok() {
            let len = (required as usize).min(power_buf.len());
            decode_display_device_power_state(&power_buf[..len])
        } else {
            None
        };
        return (instance_id, state);
    }
    (None, None)
}

fn devnode_contains_hw_id(
    dev_set: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    info: &SP_DEVINFO_DATA,
    needle_upper: &str,
) -> bool {
    let mut buf = [0u8; 2048];
    let mut required = 0u32;
    // SAFETY: `SPDRP_HARDWAREID` reads the UTF-16 MULTI_SZ hardware ID list.
    let ok = unsafe {
        SetupDiGetDeviceRegistryPropertyW(
            dev_set,
            info,
            SPDRP_HARDWAREID,
            None,
            Some(&mut buf),
            Some(&mut required),
        )
    };
    if ok.is_err() {
        return false;
    }
    let len = (required as usize).min(buf.len());
    let units: Vec<u16> = buf[..len]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&chunk| u16::from_le_bytes(chunk))
        .collect();
    from_wide_multi_sz(&units)
        .iter()
        .any(|id| id.to_ascii_uppercase().contains(needle_upper))
}

/// Passive check returning true when NVIDIA (`VEN_10DE`) is present in the display class.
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
        if devnode_contains_hw_id(dev_set.as_raw(), &info, &needle_upper) {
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

    let mut integrated_running = false;
    let mut discrete_running = false;
    let mut has_integrated = false;
    let mut has_discrete = false;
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

        let is_integrated = devnode_contains_hw_id(dev_set.as_raw(), &info, "VEN_8086")
            || devnode_contains_hw_id(dev_set.as_raw(), &info, "VEN_1002");
        let is_discrete =
            !is_integrated && devnode_contains_hw_id(dev_set.as_raw(), &info, "VEN_10DE");
        if !is_integrated && !is_discrete {
            continue;
        }
        has_integrated |= is_integrated;
        has_discrete |= is_discrete;

        let mut status = CM_DEVNODE_STATUS_FLAGS(0);
        let mut problem = CM_PROB(0);
        // SAFETY: Reads CM status flags passively.
        if unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, info.DevInst, 0) }
            == CR_SUCCESS
            && problem.0 == 0
            && (status.0 & DN_STARTED.0) != 0
        {
            integrated_running |= is_integrated;
            discrete_running |= is_discrete;
        }
    }

    if discrete_running || integrated_running {
        discrete_running && !integrated_running
    } else {
        has_discrete && !has_integrated
    }
}

/// Passive query of whether a single NVIDIA display adapter is disabled (`CM_PROB_DISABLED = 22`).
pub fn read_nvidia_display_disabled() -> Option<bool> {
    // SAFETY: Passive Configuration Manager devnode status query.
    let raw_set = unsafe {
        SetupDiGetClassDevsW(
            Some(&DISPLAY_CLASS_GUID),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT,
        )
    }
    .ok()?;
    let dev_set = OwnedDevInfoSet::new(raw_set)?;

    let mut found: Option<u32> = None;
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
        if !devnode_contains_hw_id(dev_set.as_raw(), &info, "VEN_10DE") {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(info.DevInst);
    }

    let dev_inst = found?;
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
}
