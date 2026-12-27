//! Concrete `preysense_core::battery` platform adapters:
//! - `ConfigBatteryStore` persisting directly into `preysense_config::ConfigurationStore`
//!   (calibration methods never mutate `charge_limit_enabled`).
//! - `SystemBatterySleepGuard` wrapping Win32 `PowerCreateRequest` /
//!   `PowerSetRequest(PowerRequestSystemRequired)` / `PowerClearRequest` with RAII `Drop`.
//! - `Win32BatteryTelemetrySource` reading `GetSystemPowerStatus` and `IOCTL_BATTERY_QUERY_*`
//!   lazily on demand.
//! - `WmiBatteryTransport` querying and invoking `root\WMI:BatteryControl` lazily through
//!   `ThreadedMtaWmiSession`.

use std::ffi::c_void;
use std::sync::Arc;

use preysense_config::schema::{ConfigurationStore, SparseField};
use preysense_core::battery::{
    BatteryConfigStore, BatteryDeviceHandle, BatteryHealthControlReading,
    BatteryHealthControlState, BatterySleepGuard, BatteryTelemetrySource, BatteryWmiTransport,
    BatteryWmiValue, RawBatteryStatus, SetBatteryHealthControlArgs, SystemPowerInfo,
    decode_health_control_status,
};
use preysense_core::hardware_runtime::{SendWmiSession, ThreadedMtaWmiSession};
use preysense_platform::hid::OwnedDevInfoSet;
use preysense_platform::win32::{OwnedHandle, from_wide_null, to_wide_null};
use preysense_platform::windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW,
};
use preysense_platform::windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE};
use preysense_platform::windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use preysense_platform::windows::Win32::System::IO::DeviceIoControl;
use preysense_platform::windows::Win32::System::Power::{
    GetSystemPowerStatus, PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired,
    PowerSetRequest, SYSTEM_POWER_STATUS,
};
use preysense_platform::windows::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};
use preysense_platform::windows_core::{GUID, HSTRING, PCWSTR};
use preysense_platform::wmi::{WmiError, WmiObject, WmiValue};

const GUID_DEVINTERFACE_BATTERY: GUID = GUID::from_u128(0x72631e54_78a4_11d0_bcf7_00aa00b7b32a);
const IOCTL_BATTERY_QUERY_TAG: u32 = 0x0029_4040;
const IOCTL_BATTERY_QUERY_INFORMATION: u32 = 0x0029_4044;
const IOCTL_BATTERY_QUERY_STATUS: u32 = 0x0029_404C;
const BATTERY_CONTROL_QUERY: &str = "SELECT * FROM BatteryControl";
const METHOD_GET_HEALTH_CONTROL_STATUS: &str = "GetBatteryHealthControlStatus";
const METHOD_SET_HEALTH_CONTROL: &str = "SetBatteryHealthControl";
const WBEM_E_INVALID_CLASS_HEX: &str = "80041010";
const WBEM_E_INVALID_METHOD_HEX: &str = "8004102E";
const WBEM_E_NOT_FOUND_HEX: &str = "80041002";

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct BatteryQueryInformation {
    battery_tag: u32,
    information_level: i32,
    at_rate: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct BatteryInformation {
    capabilities: u32,
    technology: u8,
    reserved: [u8; 3],
    chemistry: u32,
    designed_capacity: u32,
    full_charged_capacity: u32,
    default_alert1: u32,
    default_alert2: u32,
    critical_bias: u32,
    cycle_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct BatteryWaitStatus {
    battery_tag: u32,
    timeout: u32,
    power_state: u32,
    low_capacity: u32,
    high_capacity: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct BatteryStatus {
    power_state: u32,
    capacity: u32,
    voltage: u32,
    rate: i32,
}

/// Strictly lazy Windows battery telemetry source (`GetSystemPowerStatus` +
/// `SetupDi*` + `IOCTL_BATTERY_QUERY_*`). Opens zero handles during construction.
#[derive(Debug, Default)]
pub struct Win32BatteryTelemetrySource;

impl Win32BatteryTelemetrySource {
    pub const fn new() -> Self {
        Self
    }
}

struct Win32BatteryDeviceHandle {
    handle: OwnedHandle,
}

impl BatteryDeviceHandle for Win32BatteryDeviceHandle {
    fn try_query_tag(&mut self) -> Option<u32> {
        let wait_ms: u32 = 0;
        let mut tag: u32 = 0;
        let mut bytes_returned: u32 = 0;
        // SAFETY: Valid input/output stack `u32` buffers matching `IOCTL_BATTERY_QUERY_TAG`.
        let ok = unsafe {
            DeviceIoControl(
                self.handle.as_raw(),
                IOCTL_BATTERY_QUERY_TAG,
                Some((&wait_ms as *const u32).cast::<c_void>()),
                std::mem::size_of::<u32>() as u32,
                Some((&mut tag as *mut u32).cast::<c_void>()),
                std::mem::size_of::<u32>() as u32,
                Some(&mut bytes_returned),
                None,
            )
        };
        (ok.is_ok() && bytes_returned >= std::mem::size_of::<u32>() as u32 && tag != 0)
            .then_some(tag)
    }

    fn try_query_information(&mut self, tag: u32) -> Option<u32> {
        let query = BatteryQueryInformation {
            battery_tag: tag,
            information_level: 0, // BatteryInformation
            at_rate: 0,
        };
        let mut info = BatteryInformation::default();
        let mut bytes_returned: u32 = 0;
        // SAFETY: `query` and `info` are `#[repr(C)]` buffers matching `IOCTL_BATTERY_QUERY_INFORMATION`.
        let ok = unsafe {
            DeviceIoControl(
                self.handle.as_raw(),
                IOCTL_BATTERY_QUERY_INFORMATION,
                Some((&query as *const BatteryQueryInformation).cast::<c_void>()),
                std::mem::size_of::<BatteryQueryInformation>() as u32,
                Some((&mut info as *mut BatteryInformation).cast::<c_void>()),
                std::mem::size_of::<BatteryInformation>() as u32,
                Some(&mut bytes_returned),
                None,
            )
        };
        (ok.is_ok() && bytes_returned >= std::mem::size_of::<u32>() as u32)
            .then_some(info.capabilities)
    }

    fn try_query_status(&mut self, tag: u32) -> Option<RawBatteryStatus> {
        let wait = BatteryWaitStatus {
            battery_tag: tag,
            timeout: 0,
            power_state: 0,
            low_capacity: 0,
            high_capacity: 0,
        };
        let mut status = BatteryStatus::default();
        let mut bytes_returned: u32 = 0;
        // SAFETY: `wait` and `status` are `#[repr(C)]` buffers matching `IOCTL_BATTERY_QUERY_STATUS`.
        let ok = unsafe {
            DeviceIoControl(
                self.handle.as_raw(),
                IOCTL_BATTERY_QUERY_STATUS,
                Some((&wait as *const BatteryWaitStatus).cast::<c_void>()),
                std::mem::size_of::<BatteryWaitStatus>() as u32,
                Some((&mut status as *mut BatteryStatus).cast::<c_void>()),
                std::mem::size_of::<BatteryStatus>() as u32,
                Some(&mut bytes_returned),
                None,
            )
        };
        if ok.is_err() || bytes_returned < std::mem::size_of::<BatteryStatus>() as u32 {
            return None;
        }
        Some(RawBatteryStatus {
            power_state: status.power_state,
            rate_milliwatts: status.rate,
            remaining_mwh: (status.capacity != u32::MAX).then_some(status.capacity),
            voltage_mv: (status.voltage > 0 && status.voltage < u32::MAX).then_some(status.voltage),
        })
    }
}

impl BatteryTelemetrySource for Win32BatteryTelemetrySource {
    fn system_power_info(&mut self) -> SystemPowerInfo {
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: Valid mutable `SYSTEM_POWER_STATUS` output pointer.
        if unsafe { GetSystemPowerStatus(&mut status) }.is_err()
            || !matches!(status.ACLineStatus, 0 | 1)
        {
            return SystemPowerInfo {
                is_valid: false,
                is_ac_connected: false,
                battery_percent: None,
                runtime_seconds: None,
            };
        }
        let battery_percent =
            (status.BatteryLifePercent <= 100).then_some(f32::from(status.BatteryLifePercent));
        let runtime_seconds = (status.BatteryLifeTime != u32::MAX)
            .then(|| i32::try_from(status.BatteryLifeTime).ok())
            .flatten();
        SystemPowerInfo {
            is_valid: true,
            is_ac_connected: status.ACLineStatus == 1,
            battery_percent,
            runtime_seconds,
        }
    }

    fn enumerate_device_paths(&mut self) -> Vec<String> {
        let mut paths = Vec::new();
        // SAFETY: Enumerates present battery device interfaces passively.
        let Ok(raw_set) = (unsafe {
            SetupDiGetClassDevsW(
                Some(&GUID_DEVINTERFACE_BATTERY),
                PCWSTR::null(),
                None,
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        }) else {
            return paths;
        };
        let Some(dev_set) = OwnedDevInfoSet::new(raw_set) else {
            return paths;
        };

        let mut index = 0u32;
        loop {
            let mut did = SP_DEVICE_INTERFACE_DATA {
                cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            // SAFETY: `did.cbSize` is initialized and `dev_set` is valid.
            if unsafe {
                SetupDiEnumDeviceInterfaces(
                    dev_set.as_raw(),
                    None,
                    &GUID_DEVINTERFACE_BATTERY,
                    index,
                    &mut did,
                )
            }
            .is_err()
            {
                break;
            }
            index += 1;

            let mut required: u32 = 0;
            // SAFETY: Size probe call with null detail buffer.
            let _ = unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    dev_set.as_raw(),
                    &did,
                    None,
                    0,
                    Some(&mut required),
                    None,
                )
            };
            if !(6..=4096).contains(&required) {
                continue;
            }
            // Allocate `u32`-aligned storage so `SP_DEVICE_INTERFACE_DETAIL_DATA_W` is aligned.
            let words = (required as usize).div_ceil(std::mem::size_of::<u32>());
            let mut buf = vec![0u32; words];
            let detail_ptr = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            // SAFETY: Buffer has `required` bytes and `u32` alignment; `cbSize` matches Windows ABI.
            unsafe {
                (*detail_ptr).cbSize =
                    std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            }
            // SAFETY: `detail_ptr` holds `required` writable bytes matching the probe above.
            if unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    dev_set.as_raw(),
                    &did,
                    Some(detail_ptr),
                    required,
                    None,
                    None,
                )
            }
            .is_ok()
            {
                let header_bytes =
                    std::mem::offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
                let byte_slice = {
                    // SAFETY: `buf` is initialized for `required` bytes.
                    unsafe {
                        std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), required as usize)
                    }
                };
                if byte_slice.len() > header_bytes {
                    let units: Vec<u16> = byte_slice[header_bytes..]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&c| u16::from_le_bytes(c))
                        .collect();
                    let path = from_wide_null(&units);
                    if !path.trim().is_empty() {
                        paths.push(path);
                    }
                }
            }
        }
        paths
    }

    fn open_device(&mut self, device_path: &str) -> Option<Box<dyn BatteryDeviceHandle>> {
        let wide = to_wide_null(device_path);
        // SAFETY: Opens the enumerated battery interface read-only for `IOCTL_BATTERY_QUERY_*`.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .ok()?;
        let owned = OwnedHandle::new(handle)?;
        Some(Box::new(Win32BatteryDeviceHandle { handle: owned }))
    }
}

/// Live Windows battery details read lazily when `Battery.Window` opens or refreshes.
#[derive(Debug, Clone, Default)]
pub struct LiveBatteryDetails {
    pub charge_percent: Option<u8>,
    pub power_source: Option<preysense_contracts::PowerSourceKind>,
    pub design_mwh: Option<u32>,
    pub full_charge_mwh: Option<u32>,
    pub remaining_mwh: Option<u32>,
    pub cycle_count: Option<u32>,
    pub voltage_mv: Option<u32>,
    pub current_ma: Option<i32>,
    pub signed_power_watts: Option<f64>,
    pub temperature_c: Option<f64>,
    pub runtime_seconds: Option<i32>,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub chemistry: Option<String>,
}

fn query_battery_string_info(handle: HANDLE, tag: u32, level: i32) -> Option<String> {
    let query = BatteryQueryInformation {
        battery_tag: tag,
        information_level: level,
        at_rate: 0,
    };
    let mut buf = [0u16; 256];
    let mut bytes_returned: u32 = 0;
    // SAFETY: Valid input struct and writable UTF-16 output buffer matching `IOCTL_BATTERY_QUERY_INFORMATION`.
    let ok = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_BATTERY_QUERY_INFORMATION,
            Some((&query as *const BatteryQueryInformation).cast::<c_void>()),
            std::mem::size_of::<BatteryQueryInformation>() as u32,
            Some(buf.as_mut_ptr().cast::<c_void>()),
            (buf.len() * 2) as u32,
            Some(&mut bytes_returned),
            None,
        )
    };
    if ok.is_err() || bytes_returned < 2 {
        return None;
    }
    let units = (bytes_returned as usize / 2).min(buf.len());
    let s = from_wide_null(&buf[..units]);
    let trimmed = s.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Passively reads live battery health, electrical, and identification fields from Windows.
pub fn read_live_battery_details() -> LiveBatteryDetails {
    let mut out = LiveBatteryDetails::default();
    let mut src = Win32BatteryTelemetrySource::new();
    let sys = src.system_power_info();
    if sys.is_valid {
        out.charge_percent = sys
            .battery_percent
            .map(|p| p.clamp(0.0, 100.0).round() as u8);
        out.power_source = Some(if sys.is_ac_connected {
            preysense_contracts::PowerSourceKind::Ac
        } else {
            preysense_contracts::PowerSourceKind::Battery
        });
        out.runtime_seconds = sys.runtime_seconds;
    }

    for path in src.enumerate_device_paths() {
        let wide = to_wide_null(&path);
        // SAFETY: Opens present battery device interface read-only for query IOCTLs.
        let Ok(raw_handle) = (unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }) else {
            continue;
        };
        let Some(owned) = OwnedHandle::new(raw_handle) else {
            continue;
        };
        let mut wait_ms: u32 = 0;
        let mut tag: u32 = 0;
        let mut bytes_returned: u32 = 0;
        // SAFETY: Stack `u32` buffers matching `IOCTL_BATTERY_QUERY_TAG`.
        let tag_ok = unsafe {
            DeviceIoControl(
                owned.as_raw(),
                IOCTL_BATTERY_QUERY_TAG,
                Some((&mut wait_ms as *mut u32).cast::<c_void>()),
                std::mem::size_of::<u32>() as u32,
                Some((&mut tag as *mut u32).cast::<c_void>()),
                std::mem::size_of::<u32>() as u32,
                Some(&mut bytes_returned),
                None,
            )
        };
        if tag_ok.is_err() || tag == 0 {
            continue;
        }

        // Level 0: BatteryInformation
        let info_q = BatteryQueryInformation {
            battery_tag: tag,
            information_level: 0,
            at_rate: 0,
        };
        let mut info = BatteryInformation::default();
        // SAFETY: `#[repr(C)]` buffers matching `IOCTL_BATTERY_QUERY_INFORMATION`.
        if unsafe {
            DeviceIoControl(
                owned.as_raw(),
                IOCTL_BATTERY_QUERY_INFORMATION,
                Some((&info_q as *const BatteryQueryInformation).cast::<c_void>()),
                std::mem::size_of::<BatteryQueryInformation>() as u32,
                Some((&mut info as *mut BatteryInformation).cast::<c_void>()),
                std::mem::size_of::<BatteryInformation>() as u32,
                Some(&mut bytes_returned),
                None,
            )
        }
        .is_ok()
            && bytes_returned >= std::mem::size_of::<BatteryInformation>() as u32
        {
            out.design_mwh = (info.designed_capacity > 0 && info.designed_capacity < u32::MAX)
                .then_some(info.designed_capacity);
            out.full_charge_mwh = (info.full_charged_capacity > 0
                && info.full_charged_capacity < u32::MAX)
                .then_some(info.full_charged_capacity);
            out.cycle_count =
                (info.cycle_count > 0 && info.cycle_count < u32::MAX).then_some(info.cycle_count);
            let chem_bytes = info.chemistry.to_le_bytes();
            let chem = String::from_utf8_lossy(&chem_bytes)
                .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
                .to_owned();
            if !chem.is_empty() && chem.chars().all(|c| c.is_ascii_graphic()) {
                out.chemistry = Some(chem);
            }
        }

        // Level 2: BatteryTemperature (tenths of Kelvin)
        let temp_q = BatteryQueryInformation {
            battery_tag: tag,
            information_level: 2,
            at_rate: 0,
        };
        let mut temp_dk: u32 = 0;
        // SAFETY: Stack `u32` buffer matching `BatteryTemperature`.
        if unsafe {
            DeviceIoControl(
                owned.as_raw(),
                IOCTL_BATTERY_QUERY_INFORMATION,
                Some((&temp_q as *const BatteryQueryInformation).cast::<c_void>()),
                std::mem::size_of::<BatteryQueryInformation>() as u32,
                Some((&mut temp_dk as *mut u32).cast::<c_void>()),
                std::mem::size_of::<u32>() as u32,
                Some(&mut bytes_returned),
                None,
            )
        }
        .is_ok()
            && bytes_returned >= std::mem::size_of::<u32>() as u32
            && temp_dk > 0
            && temp_dk < u32::MAX
        {
            let c = temp_dk as f64 / 10.0 - 273.15;
            if (-20.0..=100.0).contains(&c) {
                out.temperature_c = Some(c);
            }
        }

        // Level 4: BatteryDeviceName (model), Level 6: BatteryManufactureName
        out.model = query_battery_string_info(owned.as_raw(), tag, 4);
        out.manufacturer = query_battery_string_info(owned.as_raw(), tag, 6);

        // Live status
        let wait = BatteryWaitStatus {
            battery_tag: tag,
            timeout: 0,
            power_state: 0,
            low_capacity: 0,
            high_capacity: 0,
        };
        let mut st = BatteryStatus::default();
        // SAFETY: `#[repr(C)]` buffers matching `IOCTL_BATTERY_QUERY_STATUS`.
        if unsafe {
            DeviceIoControl(
                owned.as_raw(),
                IOCTL_BATTERY_QUERY_STATUS,
                Some((&wait as *const BatteryWaitStatus).cast::<c_void>()),
                std::mem::size_of::<BatteryWaitStatus>() as u32,
                Some((&mut st as *mut BatteryStatus).cast::<c_void>()),
                std::mem::size_of::<BatteryStatus>() as u32,
                Some(&mut bytes_returned),
                None,
            )
        }
        .is_ok()
            && bytes_returned >= std::mem::size_of::<BatteryStatus>() as u32
        {
            out.remaining_mwh = (st.capacity != u32::MAX).then_some(st.capacity);
            out.voltage_mv = (st.voltage > 0 && st.voltage < u32::MAX).then_some(st.voltage);
            if st.rate != i32::MIN {
                out.signed_power_watts = Some(st.rate as f64 / 1000.0);
                if let Some(mv) = out.voltage_mv
                    && mv > 0
                {
                    out.current_ma = Some(((st.rate as i64 * 1000) / mv as i64) as i32);
                }
            }
            if out.charge_percent.is_none()
                && let (Some(rem), Some(full)) = (out.remaining_mwh, out.full_charge_mwh)
                && full > 0
            {
                out.charge_percent = Some(
                    ((rem as f64 * 100.0) / full as f64)
                        .clamp(0.0, 100.0)
                        .round() as u8,
                );
            }
        }
        break;
    }
    out
}

type WmiSessionFactory = Box<dyn FnMut() -> Result<Box<dyn SendWmiSession>, WmiError> + Send>;

/// Strictly lazy `root\WMI:BatteryControl` transport over [`SendWmiSession`].
/// Opens zero threads or COM apartments until the first battery control call.
pub struct WmiBatteryTransport {
    session: Option<Box<dyn SendWmiSession>>,
    factory: WmiSessionFactory,
    cached_object_path: Option<String>,
}

impl std::fmt::Debug for WmiBatteryTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WmiBatteryTransport")
            .field("connected", &self.session.is_some())
            .field("cached_object_path", &self.cached_object_path)
            .finish()
    }
}

impl Default for WmiBatteryTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl WmiBatteryTransport {
    pub fn new() -> Self {
        Self::with_factory(|| Ok(Box::new(ThreadedMtaWmiSession::acer_wmi())))
    }

    pub fn with_factory<F>(factory: F) -> Self
    where
        F: FnMut() -> Result<Box<dyn SendWmiSession>, WmiError> + Send + 'static,
    {
        Self {
            session: None,
            factory: Box::new(factory),
            cached_object_path: None,
        }
    }

    fn ensure_session(&mut self) -> Result<&mut dyn SendWmiSession, WmiError> {
        if self.session.is_none() {
            let created = (self.factory)()?;
            self.session = Some(created);
        }
        Ok(self.session.as_mut().expect("session populated").as_mut())
    }

    fn discover_object_path(&mut self) -> Result<Option<String>, WmiError> {
        if let Some(path) = self.cached_object_path.as_ref() {
            return Ok(Some(path.clone()));
        }
        let session = self.ensure_session()?;
        let rows = session.exec_query(BATTERY_CONTROL_QUERY)?;
        let Some(first) = rows.first() else {
            return Ok(None);
        };
        let path = first
            .path
            .clone()
            .filter(|p| !p.trim().is_empty())
            .or_else(|| {
                read_prop_ci(first, "InstanceName")
                    .and_then(WmiValue::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(|inst| {
                        let escaped = inst.replace('\\', "\\\\").replace('\'', "\\'");
                        format!("BatteryControl.InstanceName='{escaped}'")
                    })
            });
        self.cached_object_path = path.clone();
        Ok(path)
    }

    fn invalidate_cache(&mut self) {
        self.cached_object_path = None;
    }
}

fn read_prop_ci<'a>(obj: &'a WmiObject, name: &str) -> Option<&'a WmiValue> {
    obj.properties
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

fn to_battery_wmi_value(val: Option<&WmiValue>) -> BatteryWmiValue {
    match val {
        None | Some(WmiValue::Null) | Some(WmiValue::String(_)) => BatteryWmiValue::Null,
        Some(WmiValue::Bool(b)) => BatteryWmiValue::Bool(*b),
        Some(WmiValue::U8(b)) => BatteryWmiValue::U8(*b),
        Some(WmiValue::I32(i)) => BatteryWmiValue::I32(*i),
        Some(WmiValue::U32(u)) => BatteryWmiValue::U32(*u),
        Some(WmiValue::I64(l)) => {
            i32::try_from(*l).map_or(BatteryWmiValue::Null, BatteryWmiValue::I32)
        }
        Some(WmiValue::U64(u)) => {
            if let Ok(b) = u8::try_from(*u) {
                BatteryWmiValue::U8(b)
            } else if let Ok(us) = u16::try_from(*u) {
                BatteryWmiValue::U16(us)
            } else if let Ok(uu) = u32::try_from(*u) {
                BatteryWmiValue::U32(uu)
            } else {
                BatteryWmiValue::Null
            }
        }
        Some(WmiValue::ByteArray(bytes)) => BatteryWmiValue::Bytes(bytes.clone()),
    }
}

fn is_battery_mode_accepted(
    firmware_status: Option<&WmiValue>,
    return_value: Option<&WmiValue>,
) -> bool {
    let fw_ok = match firmware_status {
        None | Some(WmiValue::Null) => true,
        Some(v) => v.as_u64() == Some(0),
    };
    let ret_ok = match return_value {
        Some(WmiValue::Bool(true)) => true,
        Some(v) if v.as_u64() == Some(0) => true,
        None | Some(WmiValue::Null) => firmware_status.and_then(WmiValue::as_u64) == Some(0),
        _ => false,
    };
    fw_ok && ret_ok
}

fn is_unsupported_wmi_error(err: &WmiError, class_present: bool) -> bool {
    let msg = err.to_string().to_ascii_uppercase();
    if !class_present {
        return msg.contains(WBEM_E_INVALID_CLASS_HEX) || msg.contains("INVALID CLASS");
    }
    msg.contains(WBEM_E_NOT_FOUND_HEX)
        || msg.contains(WBEM_E_INVALID_METHOD_HEX)
        || msg.contains("NOT FOUND")
        || msg.contains("INVALID METHOD")
        || msg.contains("NOT IMPLEMENTED")
}

impl BatteryWmiTransport for WmiBatteryTransport {
    fn read_health_control_status(&mut self) -> BatteryHealthControlReading {
        let object_path = match self.discover_object_path() {
            Ok(Some(path)) => path,
            Ok(None) => {
                return BatteryHealthControlReading {
                    state: BatteryHealthControlState::Unsupported,
                    raw_status_byte: None,
                    return_code: None,
                    is_wmi_class_present: false,
                    detail: "BatteryControl WMI class is not present.".to_owned(),
                    function_list_mask: None,
                };
            }
            Err(err) => {
                self.invalidate_cache();
                if is_unsupported_wmi_error(&err, false) {
                    return BatteryHealthControlReading {
                        state: BatteryHealthControlState::Unsupported,
                        raw_status_byte: None,
                        return_code: None,
                        is_wmi_class_present: false,
                        detail: format!("BatteryControl WMI query unsupported ({err})."),
                        function_list_mask: None,
                    };
                }
                return BatteryHealthControlReading {
                    state: BatteryHealthControlState::TemporarilyInaccessible,
                    raw_status_byte: None,
                    return_code: None,
                    is_wmi_class_present: true,
                    detail: format!("BatteryControl WMI query failed temporarily ({err})."),
                    function_list_mask: None,
                };
            }
        };

        let primary = [
            ("uBatteryNo", WmiValue::U8(1)),
            ("uFunctionQuery", WmiValue::U8(1)),
            ("uReserved", WmiValue::ByteArray(vec![0, 0])),
        ];
        let fallback = [
            ("uBatteryNo", WmiValue::U8(1)),
            ("uFunctionMask", WmiValue::U8(1)),
            ("uReservedIn", WmiValue::ByteArray(vec![0, 0])),
        ];

        let out = {
            let Ok(session) = self.ensure_session() else {
                self.invalidate_cache();
                return BatteryHealthControlReading {
                    state: BatteryHealthControlState::TemporarilyInaccessible,
                    raw_status_byte: None,
                    return_code: None,
                    is_wmi_class_present: true,
                    detail: "BatteryControl WMI session unavailable.".to_owned(),
                    function_list_mask: None,
                };
            };
            match session.exec_method(&object_path, METHOD_GET_HEALTH_CONTROL_STATUS, &primary) {
                Ok(obj) => Ok(obj),
                Err(first_err)
                    if !first_err
                        .to_string()
                        .to_ascii_lowercase()
                        .contains("timed out") =>
                {
                    session
                        .exec_method(&object_path, METHOD_GET_HEALTH_CONTROL_STATUS, &fallback)
                        .map_err(|_| first_err)
                }
                Err(err) => Err(err),
            }
        };

        match out {
            Ok(obj) => decode_health_control_status(
                &to_battery_wmi_value(read_prop_ci(&obj, "uFunctionStatus")),
                &to_battery_wmi_value(read_prop_ci(&obj, "uReturn")),
                &to_battery_wmi_value(read_prop_ci(&obj, "ReturnValue")),
                true,
                &to_battery_wmi_value(read_prop_ci(&obj, "uFunctionList")),
            ),
            Err(err) => {
                self.invalidate_cache();
                if is_unsupported_wmi_error(&err, true) {
                    BatteryHealthControlReading {
                        state: BatteryHealthControlState::Unsupported,
                        raw_status_byte: None,
                        return_code: None,
                        is_wmi_class_present: true,
                        detail: format!("BatteryControl WMI query unsupported ({err})."),
                        function_list_mask: None,
                    }
                } else {
                    BatteryHealthControlReading {
                        state: BatteryHealthControlState::TemporarilyInaccessible,
                        raw_status_byte: None,
                        return_code: None,
                        is_wmi_class_present: true,
                        detail: format!("BatteryControl WMI query failed temporarily ({err})."),
                        function_list_mask: None,
                    }
                }
            }
        }
    }

    fn set_battery_health_control(&mut self, args: SetBatteryHealthControlArgs) -> bool {
        let Ok(Some(object_path)) = self.discover_object_path() else {
            self.invalidate_cache();
            return false;
        };
        let inputs = [
            ("uBatteryNo", WmiValue::U8(args.battery_no)),
            ("uFunctionMask", WmiValue::U8(args.function_mask)),
            ("uFunctionStatus", WmiValue::U8(args.function_status)),
            (
                "uReservedIn",
                WmiValue::ByteArray(args.reserved_in.to_vec()),
            ),
        ];
        let Ok(session) = self.ensure_session() else {
            self.invalidate_cache();
            return false;
        };
        match session.exec_method(&object_path, METHOD_SET_HEALTH_CONTROL, &inputs) {
            Ok(out) => is_battery_mode_accepted(
                read_prop_ci(&out, "uReturn"),
                read_prop_ci(&out, "ReturnValue"),
            ),
            Err(_) => {
                self.invalidate_cache();
                false
            }
        }
    }
}

/// Adapts `ConfigurationStore` to `BatteryConfigStore` without mutating
/// `charge_limit_enabled` during calibration start/stop/event persistence.
#[derive(Clone, Debug)]
pub struct ConfigBatteryStore {
    store: Arc<ConfigurationStore>,
}

impl ConfigBatteryStore {
    pub fn new(store: Arc<ConfigurationStore>) -> Self {
        Self { store }
    }
}

impl BatteryConfigStore for ConfigBatteryStore {
    fn read_charge_limit_enabled(&self) -> Option<bool> {
        Some(self.store.snapshot().battery.charge_limit_enabled)
    }

    fn write_charge_limit_enabled(&mut self, enabled: bool) -> Result<(), String> {
        self.store
            .update(|cfg| {
                cfg.battery.charge_limit_enabled = enabled;
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn read_calibration_in_progress(&self) -> Option<bool> {
        Some(self.store.snapshot().battery.calibration_in_progress)
    }

    fn write_calibration_in_progress(&mut self, active: bool) -> Result<(), String> {
        self.store
            .update(|cfg| {
                cfg.battery.calibration_in_progress = active;
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn write_last_calibrated_unix_ms(&mut self, unix_ms: i64) -> Result<(), String> {
        let iso = format_unix_ms_iso(unix_ms);
        self.store
            .update(|cfg| {
                cfg.battery.last_calibrated_utc = SparseField::Value(iso);
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// Formats Unix milliseconds as UTC ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ`) without extra crates.
pub fn format_unix_ms_iso(unix_ms: i64) -> String {
    let total_secs = unix_ms.div_euclid(1000);
    let days = total_secs.div_euclid(86_400);
    let sod = total_secs.rem_euclid(86_400);
    let hour = sod / 3600;
    let minute = (sod % 3600) / 60;
    let second = sod % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// RAII Win32 `PowerCreateRequest` / `PowerRequestSystemRequired` guard.
/// Keeps the system awake only while Battery Calibration is actively running.
#[derive(Debug, Default)]
pub struct SystemBatterySleepGuard {
    handle_raw: Option<isize>,
}

impl BatterySleepGuard for SystemBatterySleepGuard {
    fn is_active(&self) -> bool {
        self.handle_raw.is_some()
    }

    fn acquire(&mut self) -> bool {
        if self.handle_raw.is_some() {
            return true;
        }
        let reason = HSTRING::from("PreySense battery calibration in progress");
        let context = REASON_CONTEXT {
            Version: 0,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: preysense_platform::windows_core::PWSTR(
                    reason.as_ptr() as *mut u16
                ),
            },
        };
        // SAFETY: `reason` outlives `PowerCreateRequest`, which copies the UTF-16 string.
        let Ok(handle) = (unsafe { PowerCreateRequest(&context) }) else {
            return false;
        };
        if handle.is_invalid() {
            return false;
        }
        // SAFETY: `handle` is a valid power request handle created above.
        if unsafe { PowerSetRequest(handle, PowerRequestSystemRequired) }.is_err() {
            // SAFETY: Close the handle we just created before returning failure.
            let _ = unsafe { CloseHandle(handle) };
            return false;
        }
        self.handle_raw = Some(handle.0 as isize);
        true
    }

    fn release(&mut self) {
        if let Some(raw) = self.handle_raw.take() {
            let handle = HANDLE(raw as *mut std::ffi::c_void);
            // SAFETY: `handle` was created and set by `acquire` and is cleared/closed once.
            let _ = unsafe { PowerClearRequest(handle, PowerRequestSystemRequired) };
            // SAFETY: `handle` is owned exclusively by this guard.
            let _ = unsafe { CloseHandle(handle) };
        }
    }
}

impl Drop for SystemBatterySleepGuard {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn formats_iso_utc_and_calibration_never_mutates_charge_limit() {
        assert_eq!(format_unix_ms_iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            format_unix_ms_iso(1_704_067_200_000),
            "2024-01-01T00:00:00Z"
        );

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("preysense_bat_store_{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let (store, _) = ConfigurationStore::open(dir.join("preysense.json")).expect("open store");
        let mut adapter = ConfigBatteryStore::new(Arc::new(store));

        adapter
            .write_charge_limit_enabled(false)
            .expect("disable charge limit");
        adapter
            .write_calibration_in_progress(true)
            .expect("mark calibration active");
        adapter
            .write_last_calibrated_unix_ms(1_704_067_200_000)
            .expect("record calibrated timestamp");

        assert_eq!(adapter.read_charge_limit_enabled(), Some(false));
        assert_eq!(adapter.read_calibration_in_progress(), Some(true));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wmi_battery_transport_decodes_status_falls_back_params_and_sends_exact_args() {
        use preysense_platform::wmi::{MockWmiSession, RecordedWmiCall, WmiSession};
        use std::sync::Mutex;

        struct SharedMock(Arc<Mutex<MockWmiSession>>);
        impl WmiSession for SharedMock {
            fn namespace(&self) -> &str {
                "root\\wmi"
            }
            fn get_object(&mut self, object_path: &str) -> Result<WmiObject, WmiError> {
                self.0.lock().unwrap().get_object(object_path)
            }
            fn exec_query(&mut self, wql: &str) -> Result<Vec<WmiObject>, WmiError> {
                self.0.lock().unwrap().exec_query(wql)
            }
            fn exec_method(
                &mut self,
                object_path: &str,
                method_name: &str,
                inputs: &[(&str, WmiValue)],
            ) -> Result<WmiObject, WmiError> {
                self.0
                    .lock()
                    .unwrap()
                    .exec_method(object_path, method_name, inputs)
            }
        }

        let mut mock = MockWmiSession::new("root\\wmi");
        let mut row = WmiObject::default();
        row.properties.insert(
            "InstanceName".to_owned(),
            WmiValue::String(r"ACPI\PNP0C14\0".to_owned()),
        );
        mock.query_results
            .insert(BATTERY_CONTROL_QUERY.to_owned(), vec![row]);

        let mut get_out = WmiObject::default();
        get_out.properties.insert(
            "uFunctionStatus".to_owned(),
            WmiValue::ByteArray(vec![1, 0]),
        );
        get_out
            .properties
            .insert("uReturn".to_owned(), WmiValue::U64(0));
        get_out
            .properties
            .insert("ReturnValue".to_owned(), WmiValue::Bool(true));
        get_out
            .properties
            .insert("uFunctionList".to_owned(), WmiValue::U64(0x03));
        let path = r"BatteryControl.InstanceName='ACPI\\PNP0C14\\0'".to_owned();
        mock.method_responses.insert(
            (path.clone(), METHOD_GET_HEALTH_CONTROL_STATUS.to_owned()),
            get_out,
        );

        let mut set_out = WmiObject::default();
        set_out
            .properties
            .insert("uReturn".to_owned(), WmiValue::U64(0));
        set_out
            .properties
            .insert("ReturnValue".to_owned(), WmiValue::Bool(true));
        mock.method_responses.insert(
            (path.clone(), METHOD_SET_HEALTH_CONTROL.to_owned()),
            set_out,
        );

        let shared = Arc::new(Mutex::new(mock));
        let shared_for_factory = Arc::clone(&shared);
        let mut transport = WmiBatteryTransport::with_factory(move || {
            Ok(Box::new(SharedMock(Arc::clone(&shared_for_factory))))
        });

        // Zero calls before first invocation.
        assert!(shared.lock().unwrap().recorded_calls.is_empty());

        let reading = transport.read_health_control_status();
        assert_eq!(reading.state, BatteryHealthControlState::Optimized);
        assert_eq!(reading.function_list_mask, Some(0x03));
        assert!(reading.is_wmi_class_present);

        assert!(
            transport.set_battery_health_control(SetBatteryHealthControlArgs {
                battery_no: 1,
                function_mask: 2,
                function_status: 1,
                reserved_in: [0; 5],
            })
        );

        let calls: Vec<RecordedWmiCall> = shared.lock().unwrap().recorded_calls.clone();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].object_path, path);
        assert_eq!(calls[1].method_name, METHOD_SET_HEALTH_CONTROL);
        assert_eq!(
            calls[1].inputs,
            vec![
                ("uBatteryNo".to_owned(), WmiValue::U8(1)),
                ("uFunctionMask".to_owned(), WmiValue::U8(2)),
                ("uFunctionStatus".to_owned(), WmiValue::U8(1)),
                ("uReservedIn".to_owned(), WmiValue::ByteArray(vec![0; 5])),
            ]
        );
    }
}
