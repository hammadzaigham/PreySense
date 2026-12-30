//! SetupAPI and HID enumeration, report I/O, hotkey classification,
//! Dashboard activation deduplication, and `WM_DEVICECHANGE` arrival notifications.

use std::sync::{Arc, Mutex};

use preysense_defs::smbios_and_lighting as hw_ids;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetAttributes,
    HidD_GetHidGuid, HidD_GetPreparsedData, HidP_GetCaps, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, GENERIC_READ, GENERIC_WRITE, HANDLE, HWND};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE, DBT_DEVTYP_DEVICEINTERFACE,
    DEV_BROADCAST_DEVICEINTERFACE_W, DEVICE_NOTIFY_WINDOW_HANDLE, HDEVNOTIFY,
    RegisterDeviceNotificationW, UnregisterDeviceNotification,
};
use windows_core::{GUID, PCWSTR};

use crate::overlapped::OverlappedDevice;
use crate::try_lock_unpoisoned;
use crate::win32::{OwnedHandle, PlatformError, from_wide_null, to_wide_null, win32_error_code};

pub const ACER_EC_HARDWARE_ID: &str = "1025174B";
pub const CHICONY_VENDOR_ID: u16 = 0x04F2;
pub const CHICONY_SPECIAL_KEY_USAGE_PAGE: u16 = 0x0088;
pub const NITRO_SPECIAL_KEY_USAGE: u16 = 0x0001;

/// RAII wrapper around a SetupAPI `HDEVINFO` handle.
#[derive(Debug)]
pub struct OwnedDevInfoSet(HDEVINFO);

impl OwnedDevInfoSet {
    pub fn new(raw: HDEVINFO) -> Option<Self> {
        if raw.is_invalid() || raw.0 == 0 {
            None
        } else {
            Some(Self(raw))
        }
    }

    pub const fn as_raw(&self) -> HDEVINFO {
        self.0
    }
}

impl Drop for OwnedDevInfoSet {
    fn drop(&mut self) {
        if !self.0.is_invalid() && self.0.0 != 0 {
            // SAFETY: Exclusively owns this SetupAPI device information set.
            unsafe {
                let _ = SetupDiDestroyDeviceInfoList(self.0);
            }
        }
    }
}

/// Filter for enumerating HID collections via SetupAPI.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HidFilter {
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
    pub usage_page: Option<u16>,
    pub usage: Option<u16>,
    pub exclude_windows_exclusive: bool,
}

impl HidFilter {
    pub fn matches(&self, info: &HidDeviceInfo) -> bool {
        if self.exclude_windows_exclusive && info.is_windows_exclusive {
            return false;
        }
        if let Some(vid) = self.vendor_id
            && info.vendor_id != vid
        {
            return false;
        }
        if let Some(pid) = self.product_id
            && info.product_id != pid
        {
            return false;
        }
        if let Some(page) = self.usage_page
            && info.usage_page != page
        {
            return false;
        }
        if let Some(usage) = self.usage
            && info.usage != usage
        {
            return false;
        }
        true
    }
}

/// Metadata snapshot describing one enumerated HID collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidDeviceInfo {
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub version_number: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub input_report_len: u16,
    pub output_report_len: u16,
    pub feature_report_len: u16,
    pub is_windows_exclusive: bool,
}

/// True for keyboard/mouse class interfaces (`...\kbd`, `...\mou`) that Windows locks exclusively.
pub fn is_windows_exclusive_hid_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with("\\kbd") || lower.ends_with("\\mou")
}

/// True for Chicony special-key HID interface paths (`VID_04F2` + shared PID table).
pub fn is_chicony_special_key_path(path: &str) -> bool {
    if path.is_empty() || is_windows_exclusive_hid_path(path) {
        return false;
    }
    let bytes = path.as_bytes();
    let has_vid = bytes
        .windows(8)
        .any(|w| w.eq_ignore_ascii_case(b"VID_04F2"));
    if !has_vid {
        return false;
    }
    bytes.windows(8).any(|w| {
        w[..4].eq_ignore_ascii_case(b"PID_")
            && std::str::from_utf8(&w[4..])
                .ok()
                .and_then(|hex| u16::from_str_radix(hex, 16).ok())
                .is_some_and(|pid| hw_ids::CHICONY_MODE_KEY_PRODUCT_IDS.contains(&pid))
    })
}

pub const fn is_chicony_special_key_caps(usage_page: u16, input_report_len: u16) -> bool {
    usage_page == CHICONY_SPECIAL_KEY_USAGE_PAGE && input_report_len >= 3
}

pub fn is_nitro_special_key_path(path: &str) -> bool {
    if path.is_empty() || is_windows_exclusive_hid_path(path) || is_chicony_special_key_path(path) {
        return false;
    }
    let upper = path.to_ascii_uppercase();
    !(upper.contains(ACER_EC_HARDWARE_ID) && upper.contains("COL08"))
}

pub const fn is_nitro_special_key_caps(usage_page: u16, usage: u16, input_report_len: u16) -> bool {
    usage_page == CHICONY_SPECIAL_KEY_USAGE_PAGE
        && usage == NITRO_SPECIAL_KEY_USAGE
        && input_report_len >= 3
}

/// Enumerates all present HID device interfaces matching `filter`.
pub fn enumerate_hid_devices(filter: &HidFilter) -> Result<Vec<HidDeviceInfo>, PlatformError> {
    // SAFETY: `HidD_GetHidGuid` writes the well-known HID interface class GUID.
    let hid_guid = unsafe { HidD_GetHidGuid() };
    // SAFETY: Requests present HID device interfaces only.
    let raw_set = unsafe {
        SetupDiGetClassDevsW(
            Some(&hid_guid),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    }
    .map_err(|_| PlatformError::last_os("SetupDiGetClassDevsW(HID)"))?;
    let dev_set = OwnedDevInfoSet::new(raw_set)
        .ok_or_else(|| PlatformError::last_os("SetupDiGetClassDevsW(HID)"))?;

    let mut out = Vec::new();
    let mut index = 0u32;
    loop {
        let mut iface = SP_DEVICE_INTERFACE_DATA {
            cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `iface` is initialized with `cbSize`.
        let ok = unsafe {
            SetupDiEnumDeviceInterfaces(dev_set.as_raw(), None, &hid_guid, index, &mut iface)
        };
        if let Err(error) = ok {
            if error.code() == ERROR_NO_MORE_ITEMS.to_hresult() {
                break;
            }
            return Err(PlatformError::Win32 {
                context: "SetupDiEnumDeviceInterfaces",
                code: win32_error_code(&error),
            });
        }
        index += 1;

        if let Some(path) = get_interface_device_path(dev_set.as_raw(), &mut iface) {
            let info = query_hid_info(&path);
            if filter.matches(&info) {
                out.push(info);
            }
        }
    }
    Ok(out)
}

fn get_interface_device_path(
    dev_set: HDEVINFO,
    iface: &mut SP_DEVICE_INTERFACE_DATA,
) -> Option<String> {
    let mut required = 0u32;
    // SAFETY: First call queries required buffer size in bytes.
    unsafe {
        let _ =
            SetupDiGetDeviceInterfaceDetailW(dev_set, iface, None, 0, Some(&mut required), None);
    }
    if required < std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32 {
        return None;
    }

    // Align allocation for `SP_DEVICE_INTERFACE_DETAIL_DATA_W`.
    let mut buffer = vec![0u32; (required as usize).div_ceil(4)];
    let detail_ptr = buffer
        .as_mut_ptr()
        .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
    // SAFETY: Buffer is large enough and properly aligned for `SP_DEVICE_INTERFACE_DETAIL_DATA_W`.
    unsafe {
        (*detail_ptr).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
        SetupDiGetDeviceInterfaceDetailW(dev_set, iface, Some(detail_ptr), required, None, None)
            .ok()?;
        let path_start = std::ptr::addr_of!((*detail_ptr).DevicePath).cast::<u16>();
        let byte_offset = (path_start as usize).saturating_sub(detail_ptr as usize);
        let wchar_len = (required as usize).saturating_sub(byte_offset) / 2;
        let slice = std::slice::from_raw_parts(path_start, wchar_len);
        Some(from_wide_null(slice))
    }
}

fn query_hid_info(path: &str) -> HidDeviceInfo {
    let mut info = empty_hid_info(path);
    let wide = to_wide_null(path);
    // Open with desiredAccess = 0 so metadata reads work even on Windows-exclusive collections.
    // SAFETY: `wide` is null-terminated; handle is immediately wrapped in `OwnedHandle`.
    let raw = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    let Ok(raw_handle) = raw else {
        return info;
    };
    let Some(handle) = OwnedHandle::new(raw_handle) else {
        return info;
    };
    populate_hid_info(handle.as_raw(), &mut info);
    info
}

fn empty_hid_info(path: &str) -> HidDeviceInfo {
    HidDeviceInfo {
        path: path.to_string(),
        vendor_id: 0,
        product_id: 0,
        version_number: 0,
        usage_page: 0,
        usage: 0,
        input_report_len: 0,
        output_report_len: 0,
        feature_report_len: 0,
        is_windows_exclusive: is_windows_exclusive_hid_path(path),
    }
}

fn populate_hid_info(handle: HANDLE, info: &mut HidDeviceInfo) {
    let mut attrs = HIDD_ATTRIBUTES {
        Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    // SAFETY: `attrs` has `Size` initialized and `handle` is a live HID collection handle.
    if unsafe { HidD_GetAttributes(handle, &mut attrs) } != 0 {
        info.vendor_id = attrs.VendorID;
        info.product_id = attrs.ProductID;
        info.version_number = attrs.VersionNumber;
    }

    let mut preparsed = PHIDP_PREPARSED_DATA::default();
    // SAFETY: `preparsed` is freed immediately via `HidD_FreePreparsedData` below.
    if unsafe { HidD_GetPreparsedData(handle, &mut preparsed) } != 0 {
        let mut caps = HIDP_CAPS::default();
        // SAFETY: `preparsed` was returned by `HidD_GetPreparsedData`.
        if unsafe { HidP_GetCaps(preparsed, &mut caps) } == HIDP_STATUS_SUCCESS {
            info.usage_page = caps.UsagePage;
            info.usage = caps.Usage;
            info.input_report_len = caps.InputReportByteLength;
            info.output_report_len = caps.OutputReportByteLength;
            info.feature_report_len = caps.FeatureReportByteLength;
        }
        // SAFETY: Balances successful `HidD_GetPreparsedData`.
        unsafe {
            let _ = HidD_FreePreparsedData(preparsed);
        }
    }
}

fn query_hid_info_handle(handle: HANDLE, path: &str) -> HidDeviceInfo {
    let mut info = empty_hid_info(path);
    populate_hid_info(handle, &mut info);
    info
}

/// Owned read/write handle to a single HID collection.
#[derive(Debug)]
pub struct HidDevice {
    handle: Mutex<OverlappedDevice>,
    raw: usize,
    info: HidDeviceInfo,
}

impl HidDevice {
    /// Opens a HID collection for bounded input/output/feature report access.
    pub fn open(path: &str, writable: bool) -> Result<Self, PlatformError> {
        let wide = to_wide_null(path);
        let access = if writable {
            GENERIC_READ.0 | GENERIC_WRITE.0
        } else {
            GENERIC_READ.0
        };
        // SAFETY: `wide` is null-terminated; returned handle is immediately wrapped in `OwnedHandle`.
        let raw = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .map_err(|_| PlatformError::last_os("CreateFileW(HID)"))?;
        let handle = OwnedHandle::new(raw)
            .ok_or_else(|| PlatformError::Unavailable(format!("HID handle invalid: {path}")))?;
        let info = query_hid_info_handle(handle.as_raw(), path);
        Ok(Self {
            handle: Mutex::new(OverlappedDevice::new(handle)?),
            raw: raw.0 as usize,
            info,
        })
    }

    pub const fn info(&self) -> &HidDeviceInfo {
        &self.info
    }

    pub fn raw_handle(&self) -> HANDLE {
        HANDLE(self.raw as *mut _)
    }

    fn device(&self) -> Result<std::sync::MutexGuard<'_, OverlappedDevice>, PlatformError> {
        try_lock_unpoisoned(&self.handle)
            .ok_or_else(|| PlatformError::Unavailable("HID report already in flight".into()))
    }

    pub fn read_input_report(&self, buffer: &mut [u8]) -> Result<usize, PlatformError> {
        if buffer.is_empty() {
            return Err(PlatformError::InvalidArgument(
                "empty HID input report".into(),
            ));
        }
        let count = self.device()?.read(buffer)?;
        if count == 0 {
            return Err(PlatformError::Unavailable("Empty HID input report".into()));
        }
        Ok(count as usize)
    }

    pub fn write_output_report(&self, data: &[u8]) -> Result<usize, PlatformError> {
        if data.is_empty() {
            return Err(PlatformError::InvalidArgument(
                "empty HID output report".into(),
            ));
        }
        let count = self.device()?.write(data)? as usize;
        if count != data.len() {
            return Err(PlatformError::Unavailable(
                "Incomplete HID output report".into(),
            ));
        }
        Ok(count)
    }

    /// Reads a feature report (caller sets buffer[0] to the target report ID).
    pub fn get_feature_report(&self, buffer: &mut [u8]) -> Result<(), PlatformError> {
        // hidclass.h HID_OUT_CTL_CODE(100), report ID in the output buffer.
        const IOCTL_HID_GET_FEATURE: u32 = 0x000B_0192;
        if buffer.is_empty() {
            return Err(PlatformError::InvalidArgument(
                "empty HID feature report".into(),
            ));
        }
        let count = self.device()?.ioctl(IOCTL_HID_GET_FEATURE, &[], buffer)?;
        if count == 0 {
            return Err(PlatformError::Unavailable(
                "Empty HID feature report".into(),
            ));
        }
        Ok(())
    }

    /// Sends a feature report (first byte is the report ID).
    pub fn set_feature_report(&self, data: &[u8]) -> Result<(), PlatformError> {
        // hidclass.h HID_IN_CTL_CODE(100), report ID in the input buffer.
        const IOCTL_HID_SET_FEATURE: u32 = 0x000B_0191;
        if data.is_empty() {
            return Err(PlatformError::InvalidArgument(
                "empty HID feature report".into(),
            ));
        }
        self.device()?.ioctl(IOCTL_HID_SET_FEATURE, data, &mut [])?;
        Ok(())
    }
}

/// Originating HID transport source used during report classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HidReportSource {
    ChiconyModeKey,
    AcerEc,
    NitroSpecialKey,
}

/// Semantic hotkey classification emitted by HID special-key reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyKind {
    None,
    Mode,
    BrightnessDown,
    BrightnessUp,
    Dashboard,
    DashboardRelease,
}

/// Brightness down codes mirrored from `HotkeyCodeTable.cs`.
pub const fn is_brightness_down_code(code: u32) -> bool {
    matches!(
        code,
        0x11 | 0x1A | 0x44 | 0x57 | 0x78 | 0x7A | 0x7D | 0x8B | 0xC5
    )
}

/// Brightness up codes mirrored from `HotkeyCodeTable.cs`.
pub const fn is_brightness_up_code(code: u32) -> bool {
    matches!(
        code,
        0x12 | 0x1B | 0x45 | 0x58 | 0x07 | 0x79 | 0x7C | 0x8C | 0xC4
    )
}

/// Classifies a raw HID special-key report with exact parity to `HidModeKeyWatcher.ClassifyReport`.
pub fn classify_report(buffer: &[u8], source: HidReportSource) -> HotkeyKind {
    if buffer.len() < 2 {
        return HotkeyKind::None;
    }
    // Feature/command channel for lighting and EC misc — never a key press.
    if buffer[0] == 0xA0 {
        return HotkeyKind::None;
    }

    let id = buffer[0];
    let payload = buffer[1];
    let vendor_key = id == 0x04 && buffer.len() >= 3 && buffer[2] == 0xFF;

    if vendor_key && is_brightness_down_code(payload as u32) {
        return HotkeyKind::BrightnessDown;
    }
    if vendor_key && is_brightness_up_code(payload as u32) {
        return HotkeyKind::BrightnessUp;
    }

    if (id == 0x01 || id == 0x03) && buffer.len() <= 8 {
        if matches!(payload, 0x11 | 0x1A | 0x7A | 0x8B | 0xC5) {
            return HotkeyKind::BrightnessDown;
        }
        if matches!(payload, 0x12 | 0x1B | 0x79 | 0x8C | 0xC4) {
            return HotkeyKind::BrightnessUp;
        }
    }

    if buffer.len() <= 8 {
        if buffer[1..].iter().any(|&b| matches!(b, 0x7A | 0x11 | 0x7D)) {
            return HotkeyKind::BrightnessDown;
        }
        if buffer[1..].iter().any(|&b| matches!(b, 0x79 | 0x12 | 0x7C)) {
            return HotkeyKind::BrightnessUp;
        }
    }

    if source == HidReportSource::NitroSpecialKey
        && buffer.len() >= 3
        && payload == 0x81
        && buffer[2] == 0xFF
    {
        return HotkeyKind::Dashboard;
    }

    if source == HidReportSource::ChiconyModeKey {
        if vendor_key && payload == 0x81 {
            return HotkeyKind::Dashboard;
        }
        if id == 0x04 && buffer.len() >= 3 && payload == 0x00 && buffer[2] == 0x00 {
            return HotkeyKind::DashboardRelease;
        }
    }

    if id == 0x04 && payload == 0x85 {
        return HotkeyKind::Mode;
    }
    if buffer.len() >= 3 && id == 0x04 && payload == 0x05 && buffer[2] == 1 {
        return HotkeyKind::Mode;
    }
    if buffer.windows(2).any(|w| w[0] == 0x85 && w[1] == 0xFF) {
        return HotkeyKind::Mode;
    }
    HotkeyKind::None
}

/// Coalesces duplicate Dashboard activations across `WH_KEYBOARD_LL` scan `0x75` and HID `0x88`.
#[derive(Debug)]
pub struct DashboardActivationDeduplicator {
    window_ms: i64,
    state: Mutex<DedupState>,
}

#[derive(Debug, Default)]
struct DedupState {
    keyboard_down_ms: Option<i64>,
    unpaired_hid_ms: Option<i64>,
    keyboard_release_awaiting_hid_ms: Option<i64>,
    hid_paired: bool,
    suppress_keyboard_tap: bool,
    hid_down_ms: Option<i64>,
    hid_used_in_combo: bool,
    hid_handled_by_keyboard: bool,
}

impl DashboardActivationDeduplicator {
    pub const DEFAULT_WINDOW_MS: i64 = 400;
    pub const KEYBOARD_HOLD_TIMEOUT_MS: i64 = 5000;

    pub fn new(window_ms: i64) -> Self {
        Self {
            window_ms: window_ms.max(0),
            state: Mutex::new(DedupState::default()),
        }
    }

    fn is_active_hold(ts: Option<i64>, now_ms: i64) -> bool {
        matches!(ts, Some(down) if now_ms >= down && now_ms - down <= Self::KEYBOARD_HOLD_TIMEOUT_MS)
    }

    fn within_window(&self, ts: Option<i64>, now_ms: i64) -> bool {
        matches!(ts, Some(then) if now_ms >= then && now_ms - then < self.window_ms)
    }

    pub fn keyboard_pressed(&self, now_ms: i64) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.keyboard_down_ms = Some(now_ms);
        s.suppress_keyboard_tap = self.within_window(s.unpaired_hid_ms, now_ms);
        s.hid_paired = s.suppress_keyboard_tap;
        if Self::is_active_hold(s.hid_down_ms, now_ms) {
            s.hid_handled_by_keyboard = true;
            s.suppress_keyboard_tap |= s.hid_used_in_combo;
            s.hid_paired = true;
        }
        s.unpaired_hid_ms = None;
        s.keyboard_release_awaiting_hid_ms = None;
    }

    pub fn keyboard_released(&self, now_ms: i64, tap: bool) -> bool {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.keyboard_down_ms.is_none() {
            return false;
        }
        s.keyboard_down_ms = None;
        s.keyboard_release_awaiting_hid_ms = if s.hid_paired { None } else { Some(now_ms) };
        tap && !s.suppress_keyboard_tap
    }

    pub fn hid_pressed(&self, now_ms: i64) -> bool {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if Self::is_active_hold(s.hid_down_ms, now_ms) {
            return false;
        }
        s.hid_down_ms = Some(now_ms);
        s.hid_used_in_combo = false;
        if Self::is_active_hold(s.keyboard_down_ms, now_ms) {
            s.hid_paired = true;
            s.hid_handled_by_keyboard = true;
        } else {
            s.hid_handled_by_keyboard = false;
        }
        true
    }

    pub fn mark_hid_used_in_combo(&self, now_ms: i64) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if Self::is_active_hold(s.hid_down_ms, now_ms) {
            s.hid_used_in_combo = true;
        }
    }

    pub fn hid_released(&self, now_ms: i64) -> bool {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.hid_down_ms.is_none() {
            return false;
        }
        let tap = Self::is_active_hold(s.hid_down_ms, now_ms)
            && !s.hid_used_in_combo
            && !s.hid_handled_by_keyboard;
        s.hid_down_ms = None;
        s.hid_used_in_combo = false;
        s.hid_handled_by_keyboard = false;
        if !tap {
            return false;
        }
        if Self::is_active_hold(s.keyboard_down_ms, now_ms) {
            s.hid_paired = true;
            return false;
        }
        s.keyboard_down_ms = None;
        if self.within_window(s.keyboard_release_awaiting_hid_ms, now_ms) {
            s.keyboard_release_awaiting_hid_ms = None;
            return false;
        }
        s.keyboard_release_awaiting_hid_ms = None;
        s.unpaired_hid_ms = Some(now_ms);
        true
    }

    pub fn try_activate_hid(&self, now_ms: i64) -> bool {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if Self::is_active_hold(s.keyboard_down_ms, now_ms) {
            s.hid_paired = true;
            return false;
        }
        s.keyboard_down_ms = None;
        if self.within_window(s.keyboard_release_awaiting_hid_ms, now_ms) {
            s.keyboard_release_awaiting_hid_ms = None;
            return false;
        }
        s.keyboard_release_awaiting_hid_ms = None;
        s.unpaired_hid_ms = Some(now_ms);
        true
    }
}

/// Decoded `WM_DEVICECHANGE` arrival/removal kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceChangeKind {
    Arrived,
    Removed,
    Other(usize),
}

pub const fn decode_wm_devicechange(wparam: usize) -> DeviceChangeKind {
    match wparam as u32 {
        DBT_DEVICEARRIVAL => DeviceChangeKind::Arrived,
        DBT_DEVICEREMOVECOMPLETE => DeviceChangeKind::Removed,
        _ => DeviceChangeKind::Other(wparam),
    }
}

/// RAII handle for `RegisterDeviceNotificationW` watching HID interface arrivals/removals.
#[derive(Debug)]
pub struct OwnedDeviceNotification(HDEVNOTIFY);

impl OwnedDeviceNotification {
    pub fn register_hid_interface(hwnd: HWND) -> Result<Self, PlatformError> {
        // SAFETY: `HidD_GetHidGuid` returns the global HID interface class GUID.
        let hid_guid: GUID = unsafe { HidD_GetHidGuid() };
        let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
            dbcc_size: std::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
            dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
            dbcc_reserved: 0,
            dbcc_classguid: hid_guid,
            dbcc_name: [0],
        };
        // SAFETY: `filter` is fully initialized with `dbcc_size` and valid for the synchronous call.
        let notify = unsafe {
            RegisterDeviceNotificationW(
                HANDLE(hwnd.0),
                (&filter as *const DEV_BROADCAST_DEVICEINTERFACE_W).cast(),
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
        }
        .map_err(|_| PlatformError::last_os("RegisterDeviceNotificationW(HID)"))?;
        Ok(Self(notify))
    }
}

impl Drop for OwnedDeviceNotification {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Balances `RegisterDeviceNotificationW`.
            unsafe {
                let _ = UnregisterDeviceNotification(self.0);
            }
        }
    }
}

type ArrivalHandler = Arc<Mutex<Box<dyn Fn() + Send + 'static>>>;

/// Zero-polling fan-out hub notified from `WM_DEVICECHANGE`.
#[derive(Default)]
pub struct HidArrivalHub {
    handlers: Mutex<Vec<ArrivalHandler>>,
}

impl std::fmt::Debug for HidArrivalHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self
            .handlers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len();
        f.debug_struct("HidArrivalHub")
            .field("subscriber_count", &count)
            .finish()
    }
}

impl HidArrivalHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe<F>(&self, handler: F)
    where
        F: Fn() + Send + 'static,
    {
        self.handlers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::new(Mutex::new(Box::new(handler))));
    }

    pub fn notify_arrived(&self) {
        let snapshot = self
            .handlers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for handler in snapshot {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Some(cb) = try_lock_unpoisoned(&handler) {
                    cb();
                }
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hid_path_and_report_classification_match_oracle() {
        assert!(is_windows_exclusive_hid_path(
            r"\\?\hid#1025174b&col05#1\kbd"
        ));
        assert!(is_chicony_special_key_path(
            r"\\?\hid#vid_04f2&pid_0117&mi_01#7"
        ));
        assert!(!is_chicony_special_key_path(
            r"\\?\hid#vid_04f2&pid_9999&mi_01#7"
        ));
        assert!(is_chicony_special_key_caps(0x0088, 3));
        assert!(is_nitro_special_key_caps(0x0088, 0x0001, 4));
        assert!(!is_nitro_special_key_path(r"\\?\hid#1025174b&col08#1"));

        // Feature channel never classifies as key press.
        assert_eq!(
            classify_report(&[0xA0, 0x85, 0xFF], HidReportSource::AcerEc),
            HotkeyKind::None
        );
        // Mode key (PHN16S/Macan).
        assert_eq!(
            classify_report(&[0x04, 0x85, 0xFF], HidReportSource::AcerEc),
            HotkeyKind::Mode
        );
        // Chicony PredatorSense press/release.
        assert_eq!(
            classify_report(&[0x04, 0x81, 0xFF], HidReportSource::ChiconyModeKey),
            HotkeyKind::Dashboard
        );
        assert_eq!(
            classify_report(&[0x04, 0x00, 0x00], HidReportSource::ChiconyModeKey),
            HotkeyKind::DashboardRelease
        );
        // Brightness checked before Mode.
        assert_eq!(
            classify_report(&[0x04, 0x7A, 0xFF], HidReportSource::ChiconyModeKey),
            HotkeyKind::BrightnessDown
        );
        assert_eq!(
            classify_report(&[0x04, 0x79, 0xFF], HidReportSource::ChiconyModeKey),
            HotkeyKind::BrightnessUp
        );
    }

    #[test]
    fn dashboard_deduplicator_suppresses_paired_keyboard_and_hid() {
        let dedup = DashboardActivationDeduplicator::new(400);
        assert!(dedup.hid_pressed(1000));
        dedup.keyboard_pressed(1020);
        assert!(!dedup.hid_released(1080));
        assert!(dedup.keyboard_released(1100, true));

        let dedup2 = DashboardActivationDeduplicator::new(400);
        assert!(dedup2.try_activate_hid(2000));
        dedup2.keyboard_pressed(2150);
        assert!(!dedup2.keyboard_released(2200, true));
    }

    #[test]
    fn hid_arrival_skips_busy_subscriber_and_recovers_after_unwind() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let hub = Arc::new(HidArrivalHub::new());
        let weak = Arc::downgrade(&hub);
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        hub.subscribe(move || {
            if count.fetch_add(1, Ordering::Relaxed) == 0 {
                weak.upgrade().unwrap().notify_arrived();
                panic!("simulated subscriber failure");
            }
        });
        hub.notify_arrived();
        hub.notify_arrived();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn hid_arrival_hub_isolates_panicking_subscriber() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let hub = Arc::new(HidArrivalHub::new());
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let hub_for_sub = Arc::clone(&hub);
        hub.subscribe(|| panic!("subscriber failure should be contained"));
        hub.subscribe(move || {
            hits_clone.fetch_add(1, Ordering::SeqCst);
            // Re-entrant subscribe inside notification must not deadlock.
            hub_for_sub.subscribe(|| {});
        });
        hub.notify_arrived();
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }
}
