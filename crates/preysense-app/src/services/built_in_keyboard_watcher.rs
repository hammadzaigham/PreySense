//! Built-in keyboard wake and activity watcher matching
//! `PreySense.Frontend/Services/BuiltInKeyboardWatcher.cs`.
//!
//! Uses Windows Raw Input (`WM_INPUT` + `RIDEV_INPUTSINK` + `RIDEV_DEVNOTIFY`)
//! and PnP metadata (`CM_*` / `DEVPKEY_Device_*`) behind the pluggable
//! [`RawInputTransport`] trait so deterministic unit tests never require
//! physical HID devices or OS hooks.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use preysense_lighting::SharedKeyPressFeed;
use preysense_lighting::transports::{OemUsbKeyboardFamily, OemUsbLightingProtocol};
use preysense_platform::win32::{from_utf16_bytes_lossy, from_wide_null, to_wide_null};
use preysense_platform::windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_Device_Interface_PropertyW, CM_LOCATE_DEVNODE_NORMAL,
    CM_Locate_DevNodeW, CR_BUFFER_SMALL, CR_SUCCESS,
};
use preysense_platform::windows::Win32::Devices::Properties::{
    DEVPKEY_Device_InLocalMachineContainer, DEVPKEY_Device_InstanceId, DEVPKEY_Device_Parent,
    DEVPKEY_Device_RemovalPolicy, DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_STRING, DEVPROP_TYPE_UINT32,
    DEVPROPTYPE,
};
use preysense_platform::windows::Win32::Foundation::{
    DEVPROPKEY, ERROR_INSUFFICIENT_BUFFER, HANDLE, HWND,
};
use preysense_platform::windows::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, GetRawInputDeviceList, HRAWINPUT, RAWINPUT,
    RAWINPUTDEVICE, RAWINPUTDEVICELIST, RAWINPUTHEADER, RAWKEYBOARD, RID_INPUT, RIDEV_DEVNOTIFY,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RIDI_DEVICENAME, RIM_TYPEKEYBOARD, RegisterRawInputDevices,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    RI_KEY_BREAK, RI_KEY_E0, WM_INPUT, WM_INPUT_DEVICE_CHANGE,
};
use preysense_platform::windows_core::PCWSTR;

use crate::services::keyboard_activity::{InputClock, KeyboardActivityMonitor, Win32InputClock};

/// Generic Desktop HID usage page for keyboard Raw Input registration.
pub const HID_USAGE_PAGE_GENERIC: u16 = 0x01;
/// Generic Desktop Keyboard HID usage for Raw Input registration.
pub const HID_USAGE_GENERIC_KEYBOARD: u16 = 0x06;
/// Windows `CM_REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL` (`3`).
pub const REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL: u32 = 3;
/// Maximum cached device-handle classifications before clearing stale entries.
pub const MAX_DEVICE_CACHE_ENTRIES: usize = 64;
const MAX_PNP_PROPERTY_BYTES: u32 = 4096;
const MAX_DEVICE_NAME_CHARS: u32 = 4096;
const MAX_RAW_INPUT_DEVICES: u32 = 4096;
const MAX_DEVICE_LIST_RETRIES: usize = 3;

/// PnP metadata queried for non-ACPI keyboard device classification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardPnpMetadata {
    pub parent_instance_id: Option<String>,
    pub in_local_machine_container: Option<bool>,
    pub removal_policy: Option<u32>,
}

/// Entry returned by [`RawInputTransport::list_devices`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawKeyboardDevice {
    pub handle: isize,
    pub is_keyboard: bool,
}

/// Decoded keyboard Raw Input packet returned by [`RawInputTransport::read_keyboard_input`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawKeyboardInput {
    pub device_handle: isize,
    pub is_keyboard: bool,
    pub make_code: u16,
    pub flags: u16,
    pub vkey: u16,
}

/// Built-in keyboard transition event forwarded to subscribers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltInTransitionEvent {
    pub device_handle: isize,
    pub vkey: u16,
    pub make_code: u16,
    pub extended: bool,
    pub is_key_down: bool,
    pub tick_ms: u64,
}

/// Pluggable Raw Input + PnP transport so unit tests never touch physical HID or OS hooks.
pub trait RawInputTransport: Send + Sync {
    /// Registers a background keyboard Raw Input sink targeting `hwnd`.
    fn register_keyboard_sink(&self, hwnd: isize) -> Result<(), String>;
    /// Removes a previously registered background keyboard Raw Input sink.
    /// Defaults to a no-op so custom/test transports remain source-compatible.
    fn unregister_keyboard_sink(&self) {}
    /// Reads a keyboard Raw Input record identified by `h_raw_input` (`WM_INPUT` `lparam`).
    fn read_keyboard_input(&self, h_raw_input: isize) -> Option<RawKeyboardInput>;
    /// Enumerates Raw Input devices currently attached to the system.
    fn list_devices(&self) -> Option<Vec<RawKeyboardDevice>>;
    /// Resolves the device interface path for a Raw Input device handle.
    fn device_name(&self, h_device: isize) -> Option<String>;
    /// Queries PnP parent/container/removal-policy metadata for `device_interface_path`.
    fn query_pnp_metadata(&self, device_interface_path: &str) -> Option<KeyboardPnpMetadata>;
}

/// Production Windows Raw Input and Configuration Manager transport.
///
/// Note: Uses the Windows SDK `DEVPKEY_Device_RemovalPolicy` constant
/// (`{a45c254e-df1c-4efd-8020-67d146a850e0}`, pid 33) rather than the C#
/// reference's mistaken `{4340a6c5-...}, 12` (`DEVPKEY_Device_ProblemStatus`).
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32RawInputTransport;

impl RawInputTransport for Win32RawInputTransport {
    fn register_keyboard_sink(&self, hwnd: isize) -> Result<(), String> {
        if hwnd == 0 {
            return Err("Raw Input sink HWND must be non-null.".to_owned());
        }
        let devices = [RAWINPUTDEVICE {
            usUsagePage: HID_USAGE_PAGE_GENERIC,
            usUsage: HID_USAGE_GENERIC_KEYBOARD,
            dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
            hwndTarget: HWND(hwnd as *mut core::ffi::c_void),
        }];
        let cb_size = core::mem::size_of::<RAWINPUTDEVICE>() as u32;
        // SAFETY: `devices` is a valid initialized slice with exact element size `cb_size`.
        unsafe { RegisterRawInputDevices(&devices, cb_size) }.map_err(|err| {
            format!("RegisterRawInputDevices failed ({err}); falling back to global keyboard wake.")
        })
    }

    fn unregister_keyboard_sink(&self) {
        let devices = [RAWINPUTDEVICE {
            usUsagePage: HID_USAGE_PAGE_GENERIC,
            usUsage: HID_USAGE_GENERIC_KEYBOARD,
            dwFlags: RIDEV_REMOVE,
            // Win32 requires `hwndTarget` to be NULL when `RIDEV_REMOVE` is specified.
            hwndTarget: HWND::default(),
        }];
        let cb_size = core::mem::size_of::<RAWINPUTDEVICE>() as u32;
        // SAFETY: `devices` is initialized with `RIDEV_REMOVE` and null `hwndTarget`.
        let _ = unsafe { RegisterRawInputDevices(&devices, cb_size) };
    }

    fn read_keyboard_input(&self, h_raw_input: isize) -> Option<RawKeyboardInput> {
        if h_raw_input == 0 {
            return None;
        }
        let mut raw = RAWINPUT::default();
        let header_size = core::mem::size_of::<RAWINPUTHEADER>() as u32;
        let min_keyboard_size = header_size + core::mem::size_of::<RAWKEYBOARD>() as u32;
        let mut size = core::mem::size_of::<RAWINPUT>() as u32;
        // SAFETY: `raw` is initialized with `size == size_of::<RAWINPUT>()`.
        let read = unsafe {
            GetRawInputData(
                HRAWINPUT(h_raw_input as *mut core::ffi::c_void),
                RID_INPUT,
                Some((&mut raw as *mut RAWINPUT).cast()),
                &mut size,
                header_size,
            )
        };
        if read == u32::MAX || read < min_keyboard_size {
            return None;
        }
        let is_keyboard = raw.header.dwType == RIM_TYPEKEYBOARD.0;
        let device_handle = raw.header.hDevice.0 as isize;
        if !is_keyboard || device_handle == 0 {
            return None;
        }
        // SAFETY: `dwType == RIM_TYPEKEYBOARD.0` confirms the `keyboard` union variant
        // is initialized, and `read >= size_of::<RAWINPUTHEADER>() + size_of::<RAWKEYBOARD>()`.
        let kb = unsafe { raw.data.keyboard };
        Some(RawKeyboardInput {
            device_handle,
            is_keyboard,
            make_code: kb.MakeCode,
            flags: kb.Flags,
            vkey: kb.VKey,
        })
    }

    fn list_devices(&self) -> Option<Vec<RawKeyboardDevice>> {
        let struct_size = core::mem::size_of::<RAWINPUTDEVICELIST>() as u32;
        let mut count = 0u32;
        // SAFETY: Querying required element count with `None` buffer.
        if unsafe { GetRawInputDeviceList(None, &mut count, struct_size) } != 0
            || count == 0
            || count > MAX_RAW_INPUT_DEVICES
        {
            return None;
        }
        for _ in 0..MAX_DEVICE_LIST_RETRIES {
            if count == 0 || count > MAX_RAW_INPUT_DEVICES {
                return None;
            }
            let mut list = vec![RAWINPUTDEVICELIST::default(); count as usize];
            // SAFETY: `list` has room for `count` `RAWINPUTDEVICELIST` entries of size `struct_size`.
            let filled =
                unsafe { GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut count, struct_size) };
            if filled != u32::MAX {
                let valid = (filled as usize).min(list.len());
                return Some(
                    list[..valid]
                        .iter()
                        .map(|entry| RawKeyboardDevice {
                            handle: entry.hDevice.0 as isize,
                            is_keyboard: entry.dwType == RIM_TYPEKEYBOARD,
                        })
                        .collect(),
                );
            }
            if std::io::Error::last_os_error().raw_os_error()
                != Some(ERROR_INSUFFICIENT_BUFFER.0 as i32)
            {
                return None;
            }
        }
        None
    }

    fn device_name(&self, h_device: isize) -> Option<String> {
        if h_device == 0 {
            return None;
        }
        let handle = Some(HANDLE(h_device as *mut core::ffi::c_void));
        let mut char_count = 0u32;
        // SAFETY: First call queries required UTF-16 character count for `RIDI_DEVICENAME`.
        if unsafe { GetRawInputDeviceInfoW(handle, RIDI_DEVICENAME, None, &mut char_count) } != 0
            || char_count == 0
            || char_count > MAX_DEVICE_NAME_CHARS
        {
            return None;
        }
        let mut buffer = vec![0u16; char_count as usize];
        // SAFETY: `buffer` holds `char_count` UTF-16 code units matching `RIDI_DEVICENAME`.
        let written = unsafe {
            GetRawInputDeviceInfoW(
                handle,
                RIDI_DEVICENAME,
                Some(buffer.as_mut_ptr().cast()),
                &mut char_count,
            )
        };
        if written == u32::MAX || written == 0 {
            return None;
        }
        let valid = (written as usize).min(buffer.len());
        let name = from_wide_null(&buffer[..valid]);
        if name.is_empty() { None } else { Some(name) }
    }

    fn query_pnp_metadata(&self, device_interface_path: &str) -> Option<KeyboardPnpMetadata> {
        let instance_id = query_interface_instance_id(device_interface_path)
            .or_else(|| try_parse_instance_id_from_device_interface_path(device_interface_path))?;
        if instance_id.is_empty() {
            return None;
        }

        let wide_instance = to_wide_null(&instance_id);
        let mut dev_inst = 0u32;
        // SAFETY: `wide_instance` is NUL-terminated; `CM_Locate_DevNodeW` is read-only.
        let status = unsafe {
            CM_Locate_DevNodeW(
                &mut dev_inst,
                PCWSTR(wide_instance.as_ptr()),
                CM_LOCATE_DEVNODE_NORMAL,
            )
        };
        if status != CR_SUCCESS || dev_inst == 0 {
            return None;
        }

        let parent_instance_id = query_devnode_string(dev_inst, &DEVPKEY_Device_Parent);
        let in_local_machine_container =
            query_devnode_bool(dev_inst, &DEVPKEY_Device_InLocalMachineContainer);
        let removal_policy = query_devnode_u32(dev_inst, &DEVPKEY_Device_RemovalPolicy);
        Some(KeyboardPnpMetadata {
            parent_instance_id,
            in_local_machine_container,
            removal_policy,
        })
    }
}

fn query_interface_instance_id(device_interface_path: &str) -> Option<String> {
    let wide_iface = to_wide_null(device_interface_path);
    let mut size = 0u32;
    let mut prop_type = DEVPROPTYPE::default();
    let key = DEVPKEY_Device_InstanceId;
    // SAFETY: Queries required byte size for `DEVPKEY_Device_InstanceId`.
    let cr = unsafe {
        CM_Get_Device_Interface_PropertyW(
            PCWSTR(wide_iface.as_ptr()),
            &key,
            &mut prop_type,
            None,
            &mut size,
            0,
        )
    };
    if (cr != CR_BUFFER_SMALL && cr != CR_SUCCESS) || !(2..=MAX_PNP_PROPERTY_BYTES).contains(&size)
    {
        return None;
    }
    let mut buffer = vec![0u8; size as usize];
    // SAFETY: `buffer` matches the requested byte length for `CM_Get_Device_Interface_PropertyW`.
    let cr = unsafe {
        CM_Get_Device_Interface_PropertyW(
            PCWSTR(wide_iface.as_ptr()),
            &key,
            &mut prop_type,
            Some(buffer.as_mut_ptr()),
            &mut size,
            0,
        )
    };
    if cr != CR_SUCCESS || prop_type != DEVPROP_TYPE_STRING || size < 2 {
        return None;
    }
    let valid = (size as usize).min(buffer.len());
    let decoded = from_utf16_bytes_lossy(&buffer[..valid]);
    if decoded.is_empty() {
        None
    } else {
        Some(decoded)
    }
}

fn query_devnode_string(dev_inst: u32, key: &DEVPROPKEY) -> Option<String> {
    let mut size = 0u32;
    let mut prop_type = DEVPROPTYPE::default();
    // SAFETY: Queries required byte size for a read-only devnode string property.
    let cr = unsafe { CM_Get_DevNode_PropertyW(dev_inst, key, &mut prop_type, None, &mut size, 0) };
    if (cr != CR_BUFFER_SMALL && cr != CR_SUCCESS) || !(2..=MAX_PNP_PROPERTY_BYTES).contains(&size)
    {
        return None;
    }
    let mut buffer = vec![0u8; size as usize];
    // SAFETY: `buffer` matches the requested byte length for `CM_Get_DevNode_PropertyW`.
    let cr = unsafe {
        CM_Get_DevNode_PropertyW(
            dev_inst,
            key,
            &mut prop_type,
            Some(buffer.as_mut_ptr()),
            &mut size,
            0,
        )
    };
    if cr != CR_SUCCESS || prop_type != DEVPROP_TYPE_STRING || size < 2 {
        return None;
    }
    let valid = (size as usize).min(buffer.len());
    let decoded = from_utf16_bytes_lossy(&buffer[..valid]);
    if decoded.is_empty() {
        None
    } else {
        Some(decoded)
    }
}

fn query_devnode_bool(dev_inst: u32, key: &DEVPROPKEY) -> Option<bool> {
    let mut buffer = [0u8; 4];
    let mut size = 1u32;
    let mut prop_type = DEVPROPTYPE::default();
    // SAFETY: `buffer` is large enough for a 1-byte `DEVPROP_TYPE_BOOLEAN` value.
    let cr = unsafe {
        CM_Get_DevNode_PropertyW(
            dev_inst,
            key,
            &mut prop_type,
            Some(buffer.as_mut_ptr()),
            &mut size,
            0,
        )
    };
    if cr != CR_SUCCESS || prop_type != DEVPROP_TYPE_BOOLEAN || size < 1 {
        return None;
    }
    Some(buffer[0] != 0)
}

fn query_devnode_u32(dev_inst: u32, key: &DEVPROPKEY) -> Option<u32> {
    let mut buffer = [0u8; 4];
    let mut size = 4u32;
    let mut prop_type = DEVPROPTYPE::default();
    // SAFETY: `buffer` holds exactly 4 bytes matching `DEVPROP_TYPE_UINT32`.
    let cr = unsafe {
        CM_Get_DevNode_PropertyW(
            dev_inst,
            key,
            &mut prop_type,
            Some(buffer.as_mut_ptr()),
            &mut size,
            0,
        )
    };
    if cr != CR_SUCCESS || prop_type != DEVPROP_TYPE_UINT32 || size < 4 {
        return None;
    }
    Some(u32::from_le_bytes(buffer))
}

/// Checks whether a `(VID, PID)` pair belongs to a verified internal OEM laptop keyboard.
pub fn is_known_internal_oem_keyboard(vid: u16, pid: u16) -> bool {
    match vid {
        0x04F2 => {
            matches!(pid, 0x0117 | 0x0119 | 0x011A)
                || OemUsbLightingProtocol::is_known_product(OemUsbKeyboardFamily::Acer, pid)
        }
        0x0D62 => OemUsbLightingProtocol::is_known_product(OemUsbKeyboardFamily::Darfon, pid),
        0x05AF => OemUsbLightingProtocol::is_known_product(OemUsbKeyboardFamily::Sunrex, pid),
        _ => false,
    }
}

/// Extracts hex `VID_XXXX` and `PID_XXXX` from a Windows device interface path.
pub fn try_parse_vid_pid(device_name: &str) -> Option<(u16, u16)> {
    let upper = device_name.to_ascii_uppercase();
    let vid_idx = upper.find("VID_")?;
    let pid_idx = upper.find("PID_")?;
    let vid_hex = upper.get(vid_idx + 4..vid_idx + 8)?;
    let pid_hex = upper.get(pid_idx + 4..pid_idx + 8)?;
    if !vid_hex.bytes().all(|b| b.is_ascii_hexdigit())
        || !pid_hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let vid = u16::from_str_radix(vid_hex, 16).ok()?;
    let pid = u16::from_str_radix(pid_hex, 16).ok()?;
    Some((vid, pid))
}

/// Converts a Windows device interface path (e.g. `\\?\ACPI#...#{guid}`) into a
/// PnP devnode instance ID (`ACPI\...`).
pub fn try_parse_instance_id_from_device_interface_path(
    device_interface_path: &str,
) -> Option<String> {
    if device_interface_path.trim().is_empty() {
        return None;
    }
    let trimmed = device_interface_path
        .strip_prefix(r"\\?\")
        .unwrap_or(device_interface_path);
    let trimmed = match trimmed.rfind("#{") {
        Some(idx) if idx > 0 => &trimmed[..idx],
        _ => trimmed,
    };
    let candidate = trimmed.replace('#', r"\");
    if candidate.contains('\\') {
        Some(candidate)
    } else {
        None
    }
}

/// Optional PnP metadata lookup callback used during keyboard classification.
pub type PnpProbe<'a> = dyn Fn(&str) -> Option<KeyboardPnpMetadata> + 'a;

/// Classifies whether a Raw Input keyboard interface represents the laptop's built-in keyboard.
pub fn classify_keyboard_device(
    device_name: Option<&str>,
    pnp_probe: Option<&PnpProbe<'_>>,
) -> bool {
    let Some(name) = device_name.filter(|s| !s.trim().is_empty()) else {
        return false;
    };
    let upper = name.to_ascii_uppercase();

    // Explicitly reject virtual, remote desktop, Bluetooth, and button-converter devices.
    if upper.contains("RDP_KBD")
        || upper.contains("TS_KBD")
        || upper.contains("TERMINPUT")
        || upper.contains("CONVERTEDDEVICE")
        || upper.contains("BTH#")
        || upper.contains("BTHENUM#")
        || upper.contains("BTHLE#")
        || upper.contains("{00001812-")
    {
        return false;
    }

    // Traditional PS/2 and ACPI keyboards.
    if upper.contains("ACPI#") {
        return true;
    }

    // Acer EC HID keyboard collection (modern Predator/Nitro EC-HID laptops).
    if upper.contains("HID#1025174B") {
        return true;
    }

    // Known internal OEM USB per-key laptop keyboards (Acer/Chicony, Darfon, Sunrex).
    if let Some((vid, pid)) = try_parse_vid_pid(name)
        && is_known_internal_oem_keyboard(vid, pid)
    {
        return true;
    }

    // General non-ACPI detection via Windows PnP container / parent / removal policy metadata.
    let Some(meta) = pnp_probe.and_then(|probe| probe(name)) else {
        return false;
    };

    if let Some(parent) = meta.parent_instance_id.as_deref()
        && !parent.is_empty()
    {
        let parent_upper = parent.to_ascii_uppercase();
        if parent_upper.starts_with("BTH") || parent_upper.starts_with(r"BUTTONCONVERTER\") {
            return false;
        }
        if parent_upper.starts_with(r"ACPI\")
            || parent_upper.starts_with(r"I2C\")
            || parent_upper.starts_with(r"SPI\")
        {
            return true;
        }
    }

    meta.in_local_machine_container == Some(true)
        && meta.removal_policy != Some(REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL)
}

type TransitionCallback = Arc<dyn Fn(BuiltInTransitionEvent) + Send + Sync>;
type ResetCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct WatcherState {
    disposed: bool,
    registered: bool,
    cache_generation: u64,
    device_built_in_cache: HashMap<isize, bool>,
    on_built_in_transition: Option<TransitionCallback>,
    on_devices_reset: Option<ResetCallback>,
}

/// Built-in keyboard wake isolation watcher forwarding Raw Input transitions into
/// [`KeyboardActivityMonitor`] without polling.
pub struct BuiltInKeyboardWatcher<
    C: InputClock = Win32InputClock,
    T: RawInputTransport = Win32RawInputTransport,
> {
    monitor: Arc<KeyboardActivityMonitor<C>>,
    transport: T,
    lighting: Option<Arc<SharedKeyPressFeed>>,
    state: Mutex<WatcherState>,
}

impl<C: InputClock + core::fmt::Debug, T: RawInputTransport + core::fmt::Debug> core::fmt::Debug
    for BuiltInKeyboardWatcher<C, T>
{
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("BuiltInKeyboardWatcher")
            .field("monitor", &self.monitor)
            .field("transport", &self.transport)
            .field("registered", &self.is_registered())
            .field("disposed", &self.is_disposed())
            .finish_non_exhaustive()
    }
}

impl<C: InputClock> BuiltInKeyboardWatcher<C, Win32RawInputTransport> {
    /// Creates a lazy watcher backed by [`Win32RawInputTransport`].
    /// Does not register OS hooks or windows until [`Self::initialize`] is called.
    pub fn new(monitor: Arc<KeyboardActivityMonitor<C>>) -> Self {
        let mut watcher = Self::with_transport(monitor, Win32RawInputTransport);
        watcher.lighting = Some(Arc::clone(crate::tray_host::shared_key_press_feed()));
        watcher
    }
}

impl<C: InputClock, T: RawInputTransport> BuiltInKeyboardWatcher<C, T> {
    /// Creates a lazy watcher using a caller-supplied [`RawInputTransport`].
    pub fn with_transport(monitor: Arc<KeyboardActivityMonitor<C>>, transport: T) -> Self {
        Self {
            monitor,
            transport,
            lighting: None,
            state: Mutex::new(WatcherState::default()),
        }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn monitor(&self) -> &Arc<KeyboardActivityMonitor<C>> {
        &self.monitor
    }

    pub fn is_registered(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .registered
    }

    pub fn is_disposed(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .disposed
    }

    pub fn is_built_in_cached(&self, h_device: isize) -> Option<bool> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .device_built_in_cache
            .get(&h_device)
            .copied()
    }

    pub fn set_on_built_in_transition<F>(&self, callback: F)
    where
        F: Fn(BuiltInTransitionEvent) + Send + Sync + 'static,
    {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_built_in_transition = Some(Arc::new(callback));
    }

    pub fn set_on_devices_reset<F>(&self, callback: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_devices_reset = Some(Arc::new(callback));
    }

    /// Registers the keyboard Raw Input sink on `hwnd` and refreshes built-in wake isolation.
    /// On failure, disables isolation so global keyboard wake remains active.
    pub fn initialize(&self, hwnd: isize) -> Result<bool, String> {
        if self.is_disposed() {
            return Ok(false);
        }
        if let Err(err) = self.transport.register_keyboard_sink(hwnd) {
            let was_registered = {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let prev = st.registered;
                st.registered = false;
                prev
            };
            self.monitor.set_built_in_wake_isolation_active(false);
            if was_registered {
                if let Some(feed) = &self.lighting {
                    feed.set_raw_input_registered(false);
                }
                self.transport.unregister_keyboard_sink();
            }
            return Err(err);
        }
        let disposed_during_register = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.disposed {
                st.registered = false;
                true
            } else {
                st.registered = true;
                if let Some(feed) = &self.lighting {
                    feed.set_raw_input_registered(true);
                }
                false
            }
        };
        if disposed_during_register {
            self.monitor.set_built_in_wake_isolation_active(false);
            self.transport.unregister_keyboard_sink();
            return Ok(false);
        }
        Ok(self.refresh_isolation_state())
    }

    /// Clears idle timers, held scan keys, and device cache after resume, notifies listeners,
    /// and renews the Raw Input registration on `hwnd`.
    pub fn recover_after_wake(&self, hwnd: isize) -> Result<bool, String> {
        if self.is_disposed() {
            return Ok(false);
        }
        self.monitor.reset_on_wake();
        let on_reset = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.disposed {
                return Ok(false);
            }
            st.cache_generation = st.cache_generation.wrapping_add(1);
            st.device_built_in_cache.clear();
            st.on_devices_reset.clone()
        };
        if let Some(cb) = on_reset {
            let _ = catch_unwind(AssertUnwindSafe(move || cb()));
        }
        self.initialize(hwnd)
    }

    /// Routes `WM_INPUT` and `WM_INPUT_DEVICE_CHANGE` messages forwarded from a window procedure.
    /// Returns `true` when the message belonged to this watcher.
    pub fn handle_window_message(&self, msg: u32, lparam: isize) -> bool {
        if self.is_disposed() {
            return false;
        }
        if msg == WM_INPUT {
            let _ = self.process_raw_input(lparam);
            true
        } else if msg == WM_INPUT_DEVICE_CHANGE {
            self.handle_device_or_power_change();
            true
        } else {
            false
        }
    }

    /// Processes a `WM_INPUT` handle, updates [`KeyboardActivityMonitor`], and notifies
    /// the built-in transition callback when the event came from the built-in keyboard.
    pub fn process_raw_input(&self, h_raw_input: isize) -> Option<BuiltInTransitionEvent> {
        if self.is_disposed() {
            return None;
        }
        let raw = self.transport.read_keyboard_input(h_raw_input)?;
        if !raw.is_keyboard || raw.device_handle == 0 {
            return None;
        }
        let is_key_down = (raw.flags as u32 & RI_KEY_BREAK) == 0;
        let extended = (raw.flags as u32 & RI_KEY_E0) != 0;
        // Lighting reacts to physical keyboards independently of built-in
        // wake isolation and the user's backlight timeout setting.
        if let Some(feed) = &self.lighting {
            feed.push_raw_key(
                raw.make_code.into(),
                extended,
                raw.vkey.into(),
                !is_key_down,
            );
        }
        let built_in = self.is_built_in_keyboard_device(raw.device_handle);
        if self.is_disposed() {
            return None;
        }
        self.monitor.note_keyboard_transition(
            raw.make_code as u32,
            extended,
            is_key_down,
            raw.vkey as u32,
            true,
            built_in,
        );
        if !built_in {
            return None;
        }
        let event = BuiltInTransitionEvent {
            device_handle: raw.device_handle,
            vkey: raw.vkey,
            make_code: raw.make_code,
            extended,
            is_key_down,
            tick_ms: self.monitor.clock().tick_count_ms(),
        };
        let cb = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_built_in_transition
            .clone();
        if let Some(cb) = cb {
            let _ = catch_unwind(AssertUnwindSafe(move || cb(event)));
        }
        Some(event)
    }

    /// Invalidates cached device classifications and re-evaluates built-in isolation
    /// after `WM_INPUT_DEVICE_CHANGE` or power transitions.
    pub fn handle_device_or_power_change(&self) -> bool {
        let on_reset = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.disposed || !st.registered {
                return false;
            }
            if let Some(feed) = &self.lighting {
                // A detached keyboard may never send its last break.
                feed.reset_held_keys();
            }
            st.cache_generation = st.cache_generation.wrapping_add(1);
            st.device_built_in_cache.clear();
            st.on_devices_reset.clone()
        };
        if let Some(cb) = on_reset {
            let _ = catch_unwind(AssertUnwindSafe(move || cb()));
        }
        self.refresh_isolation_state()
    }

    /// Enumerates attached keyboards and updates [`KeyboardActivityMonitor`] isolation state.
    pub fn refresh_isolation_state(&self) -> bool {
        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.disposed || !st.registered {
                self.monitor.set_built_in_wake_isolation_active(false);
                return false;
            }
        }
        let found = self.has_built_in_keyboard();
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.disposed || !st.registered {
            self.monitor.set_built_in_wake_isolation_active(false);
            return false;
        }
        self.monitor.set_built_in_wake_isolation_active(found);
        found
    }

    /// Disposes watcher state idempotently, disables built-in wake isolation,
    /// and removes the OS Raw Input sink registration if active.
    pub fn dispose(&self) {
        let was_registered = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.disposed {
                return;
            }
            let prev = st.registered;
            st.disposed = true;
            st.registered = false;
            st.cache_generation = st.cache_generation.wrapping_add(1);
            st.device_built_in_cache.clear();
            st.on_built_in_transition = None;
            st.on_devices_reset = None;
            prev
        };
        self.monitor.set_built_in_wake_isolation_active(false);
        if was_registered {
            if let Some(feed) = &self.lighting {
                feed.set_raw_input_registered(false);
            }
            self.transport.unregister_keyboard_sink();
        }
    }

    fn is_built_in_keyboard_device(&self, h_device: isize) -> bool {
        let cache_generation = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = st.device_built_in_cache.get(&h_device).copied() {
                return cached;
            }
            st.cache_generation
        };
        let name = self.transport.device_name(h_device);
        let probe = |path: &str| self.transport.query_pnp_metadata(path);
        let is_built_in = classify_keyboard_device(name.as_deref(), Some(&probe));

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.disposed && st.cache_generation == cache_generation {
            if st.device_built_in_cache.len() >= MAX_DEVICE_CACHE_ENTRIES {
                st.device_built_in_cache.clear();
            }
            st.device_built_in_cache.insert(h_device, is_built_in);
        }
        is_built_in
    }

    fn has_built_in_keyboard(&self) -> bool {
        let Some(devices) = self.transport.list_devices() else {
            return false;
        };
        let probe = |path: &str| self.transport.query_pnp_metadata(path);
        devices.into_iter().any(|dev| {
            dev.is_keyboard
                && classify_keyboard_device(
                    self.transport.device_name(dev.handle).as_deref(),
                    Some(&probe),
                )
        })
    }
}

impl<C: InputClock, T: RawInputTransport> Drop for BuiltInKeyboardWatcher<C, T> {
    fn drop(&mut self) {
        self.dispose();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    #[derive(Debug)]
    struct FakeClock(AtomicU64);

    impl InputClock for Arc<FakeClock> {
        fn last_input_tick_ms(&self) -> Option<u32> {
            Some(self.0.load(Ordering::Acquire) as u32)
        }

        fn tick_count_ms(&self) -> u64 {
            self.0.load(Ordering::Acquire)
        }
    }

    #[derive(Debug, Default)]
    struct FakeRawState {
        register_calls: usize,
        unregister_calls: usize,
        fail_register: bool,
        devices: Vec<RawKeyboardDevice>,
        names: HashMap<isize, String>,
        pnp: HashMap<String, KeyboardPnpMetadata>,
        inputs: HashMap<isize, RawKeyboardInput>,
        name_queries: usize,
    }

    #[derive(Debug, Clone, Default)]
    struct FakeTransport(Arc<Mutex<FakeRawState>>);

    impl RawInputTransport for FakeTransport {
        fn register_keyboard_sink(&self, hwnd: isize) -> Result<(), String> {
            let mut st = self.0.lock().unwrap();
            st.register_calls += 1;
            if st.fail_register || hwnd == 0 {
                Err("mock registration failure".to_owned())
            } else {
                Ok(())
            }
        }

        fn unregister_keyboard_sink(&self) {
            self.0.lock().unwrap().unregister_calls += 1;
        }

        fn read_keyboard_input(&self, h_raw_input: isize) -> Option<RawKeyboardInput> {
            self.0.lock().unwrap().inputs.get(&h_raw_input).copied()
        }

        fn list_devices(&self) -> Option<Vec<RawKeyboardDevice>> {
            let devs = self.0.lock().unwrap().devices.clone();
            if devs.is_empty() { None } else { Some(devs) }
        }

        fn device_name(&self, h_device: isize) -> Option<String> {
            let mut st = self.0.lock().unwrap();
            st.name_queries += 1;
            st.names.get(&h_device).cloned()
        }

        fn query_pnp_metadata(&self, device_interface_path: &str) -> Option<KeyboardPnpMetadata> {
            self.0
                .lock()
                .unwrap()
                .pnp
                .get(device_interface_path)
                .cloned()
        }
    }

    #[test]
    fn parses_vid_pid_and_device_instance_paths_safely() {
        assert_eq!(
            try_parse_vid_pid(
                r"\\?\HID#VID_04f2&PID_0117&MI_00#7&1234#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"
            ),
            Some((0x04F2, 0x0117))
        );
        assert_eq!(try_parse_vid_pid("VID_04F2&PID_01"), None);
        assert_eq!(try_parse_vid_pid("VID_éééé&PID_0117"), None);
        assert_eq!(try_parse_vid_pid("VID_+4F2&PID_0117"), None);
        assert_eq!(try_parse_vid_pid("no ids here"), None);

        assert_eq!(
            try_parse_instance_id_from_device_interface_path(
                r"\\?\ACPI#PNP0303#4&12345678&0#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"
            )
            .as_deref(),
            Some(r"ACPI\PNP0303\4&12345678&0")
        );
        assert_eq!(
            try_parse_instance_id_from_device_interface_path("NO_SEPARATOR"),
            None
        );
        assert_eq!(
            try_parse_instance_id_from_device_interface_path("   "),
            None
        );
    }

    #[test]
    fn classifies_internal_external_bluetooth_and_pnp_keyboards() {
        assert!(!classify_keyboard_device(None, None));
        assert!(!classify_keyboard_device(Some("   "), None));

        for rejected in [
            r"\\?\ROOT#RDP_KBD#0000#{guid}",
            r"\\?\ROOT#TS_KBD#0000#{guid}",
            r"\\?\ROOT#TERMINPUT#0000#{guid}",
            r"\\?\HID#CONVERTEDDEVICE#0000#{guid}",
            r"\\?\BTH#Dev_1234#{guid}",
            r"\\?\BTHENUM#Dev_1234#{guid}",
            r"\\?\BTHLE#Dev_1234#{guid}",
            r"\\?\HID#{00001812-0000-1000-8000-00805f9b34fb}_Dev#{guid}",
        ] {
            assert!(!classify_keyboard_device(Some(rejected), None));
        }

        assert!(classify_keyboard_device(
            Some(r"\\?\ACPI#PNP0303#0#{guid}"),
            None
        ));
        assert!(classify_keyboard_device(
            Some(r"\\?\HID#1025174B&Col01#0#{guid}"),
            None
        ));
        assert!(is_known_internal_oem_keyboard(0x04F2, 0x0117));
        assert!(classify_keyboard_device(
            Some(r"\\?\HID#VID_04F2&PID_011A&MI_00#0#{guid}"),
            None
        ));

        let i2c = |_: &str| {
            Some(KeyboardPnpMetadata {
                parent_instance_id: Some(r"I2C\SYNA0001\0".to_owned()),
                in_local_machine_container: Some(false),
                removal_policy: Some(REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL),
            })
        };
        assert!(classify_keyboard_device(
            Some(r"\\?\HID#VID_9999&PID_0001#0#{guid}"),
            Some(&i2c)
        ));

        let bt_parent = |_: &str| {
            Some(KeyboardPnpMetadata {
                parent_instance_id: Some(r"BTHENUM\Dev\0".to_owned()),
                in_local_machine_container: Some(true),
                removal_policy: Some(1),
            })
        };
        assert!(!classify_keyboard_device(
            Some(r"\\?\HID#VID_9999&PID_0002#0#{guid}"),
            Some(&bt_parent)
        ));

        let internal_container = |_: &str| {
            Some(KeyboardPnpMetadata {
                parent_instance_id: Some(r"USB\ROOT_HUB30\0".to_owned()),
                in_local_machine_container: Some(true),
                removal_policy: Some(1),
            })
        };
        assert!(classify_keyboard_device(
            Some(r"\\?\HID#VID_9999&PID_0003#0#{guid}"),
            Some(&internal_container)
        ));

        let surprise_removable = |_: &str| {
            Some(KeyboardPnpMetadata {
                parent_instance_id: Some(r"USB\ROOT_HUB30\0".to_owned()),
                in_local_machine_container: Some(true),
                removal_policy: Some(REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL),
            })
        };
        assert!(!classify_keyboard_device(
            Some(r"\\?\HID#VID_9999&PID_0004#0#{guid}"),
            Some(&surprise_removable)
        ));

        let null_policy_internal = |_: &str| {
            Some(KeyboardPnpMetadata {
                parent_instance_id: None,
                in_local_machine_container: Some(true),
                removal_policy: None,
            })
        };
        assert!(classify_keyboard_device(
            Some(r"\\?\HID#VID_9999&PID_0005#0#{guid}"),
            Some(&null_policy_internal)
        ));
    }

    #[test]
    fn tray_raw_input_reaches_reactive_lighting_without_hook_delivery() {
        exercise_tray_lighting(|_| {});
    }

    #[test]
    #[ignore = "Requires an interactive desktop and temporarily activates the simulated Dashboard"]
    fn typing_lighting_across_dashboard_focus_changes() {
        use crate::app_host::{AppHostOptions, AppRuntimeCore};
        use crate::services::simulator::SimulatorScenario;
        use crate::window_specs::WindowSurfaceId;
        use preysense_platform::windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
            SW_MINIMIZE, ShowWindow,
        };
        use preysense_ui::window::{bring_window_to_foreground, is_window_minimized};

        let dir = std::env::temp_dir().join(format!("preysense-focus-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut core = AppRuntimeCore::open(&AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::Phn16s71),
            config_path: dir.join("preysense.json"),
            log_dir: Some(dir.clone()),
        })
        .unwrap();
        core.show_dashboard();
        let hwnd = core.hwnd_for_surface(WindowSurfaceId::Dashboard).unwrap();
        // SAFETY: Only change keyboard focus on the test thread's dashboard.
        exercise_tray_lighting(|state| unsafe {
            match state {
                0 | 3 => {
                    bring_window_to_foreground(hwnd);
                    let _ = SetFocus(Some(hwnd));
                }
                1 => {
                    let _ = SetFocus(None);
                }
                _ => {
                    let _ = ShowWindow(hwnd, SW_MINIMIZE);
                }
            }
            assert_eq!(
                GetFocus() == hwnd,
                matches!(state, 0 | 3),
                "focus state {state}"
            );
            assert_eq!(is_window_minimized(hwnd), state == 2);
        });
        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    fn exercise_tray_lighting(mut change_focus: impl FnMut(usize)) {
        use crate::tray_host::{TrayHost, TrayHostConfig};
        use preysense_lighting::{
            EffectRegistry, KeyMap, PreySenseKeyPressSource, UnifiedLightingEngine,
        };
        use preysense_platform::windows::Win32::Foundation::{LPARAM, WPARAM};
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::SendMessageW;

        let mut tray = TrayHost::create(TrayHostConfig {
            install_keyboard_hook: false,
            ..Default::default()
        })
        .expect("tray window");
        let transport = FakeTransport::default();
        for (handle, flags) in [(100, 0), (101, RI_KEY_BREAK as u16)] {
            transport.0.lock().unwrap().inputs.insert(
                handle,
                RawKeyboardInput {
                    device_handle: 1,
                    is_keyboard: true,
                    make_code: 0x1e,
                    flags,
                    vkey: 0x41,
                },
            );
        }
        let monitor = Arc::new(KeyboardActivityMonitor::new(Win32InputClock));
        let feed = Arc::new(SharedKeyPressFeed::new());
        let mut watcher = BuiltInKeyboardWatcher::with_transport(monitor, transport);
        watcher.lighting = Some(Arc::clone(&feed));
        let watcher = Arc::new(watcher);
        feed.set_active(true);
        watcher.initialize(tray.wake_handle_raw()).unwrap();
        let handler = Arc::clone(&watcher);
        tray.set_raw_input_handler(Some(Arc::new(move |msg, param| {
            handler.handle_window_message(msg, param)
        })));
        let mut engine = UnifiedLightingEngine::new();
        engine.set_key_source_factory(PreySenseKeyPressSource::lazy_factory(Some(Arc::clone(
            &feed,
        ))));
        engine.set_effect(EffectRegistry::create("reactive").unwrap());
        engine.settings_mut().auto_color = true;
        engine.start();
        engine.step_once(0.01);
        let cell = KeyMap::find("A").unwrap().cell;
        let resting = engine.latest_frame().get(cell);
        assert!(feed.has_consumer());
        for (state, code) in [0, 1, 1, 0].into_iter().enumerate() {
            change_focus(state);
            let send = |packet| {
                // SAFETY: The tray lives on this thread. Only the fake transport reads packet IDs.
                unsafe {
                    SendMessageW(
                        tray.hwnd(),
                        WM_INPUT,
                        Some(WPARAM(code)),
                        Some(LPARAM(packet)),
                    )
                };
            };
            send(100);
            engine.step_once(0.01);
            assert_ne!(
                engine.latest_frame().get(cell),
                resting,
                "WM_INPUT code {code}"
            );
            assert!(!feed.push_hook_key(0x1e, false, 0x41, true, false));
            assert!(!feed.push_hook_key(0x1e, false, 0x41, false, false));
            engine.step_once(1.0);
            send(100); // Held key auto-repeat
            engine.step_once(0.01);
            assert_eq!(engine.latest_frame().get(cell), resting);
            send(101);
            engine.step_once(0.01);
        }
        watcher.transport().0.lock().unwrap().fail_register = true;
        assert!(watcher.recover_after_wake(tray.wake_handle_raw()).is_err());
        assert!(!feed.push_hook_key(0x1e, false, 0x41, false, true));
        assert!(feed.push_hook_key(0x1e, false, 0x41, false, false));
        engine.step_once(0.01);
        assert_ne!(engine.latest_frame().get(cell), resting);
    }

    #[test]
    fn wake_registration_can_recover_after_a_transient_failure() {
        let clock = Arc::new(FakeClock(AtomicU64::new(10_000)));
        let monitor = Arc::new(KeyboardActivityMonitor::new(clock));
        let transport = FakeTransport::default();
        let watcher = BuiltInKeyboardWatcher::with_transport(monitor, transport.clone());
        watcher.initialize(42).unwrap();
        transport.0.lock().unwrap().fail_register = true;
        assert!(watcher.recover_after_wake(42).is_err());
        assert!(!watcher.is_registered());
        transport.0.lock().unwrap().fail_register = false;
        watcher.initialize(42).unwrap();
        assert!(watcher.is_registered());
    }

    #[test]
    fn watcher_isolates_external_keyboards_caches_and_recovers_after_wake() {
        let clock = Arc::new(FakeClock(AtomicU64::new(10_000)));
        let monitor = Arc::new(KeyboardActivityMonitor::new(Arc::clone(&clock)));
        let transport = FakeTransport::default();
        {
            let mut st = transport.0.lock().unwrap();
            st.devices = vec![
                RawKeyboardDevice {
                    handle: 1,
                    is_keyboard: true,
                },
                RawKeyboardDevice {
                    handle: 2,
                    is_keyboard: true,
                },
            ];
            st.names.insert(1, r"\\?\ACPI#PNP0303#0#{guid}".to_owned());
            st.names
                .insert(2, r"\\?\HID#VID_1234&PID_5678#0#{guid}".to_owned());
            st.inputs.insert(
                100,
                RawKeyboardInput {
                    device_handle: 1,
                    is_keyboard: true,
                    make_code: 0x1E,
                    flags: 0,
                    vkey: 0x41,
                },
            );
            st.inputs.insert(
                101,
                RawKeyboardInput {
                    device_handle: 2,
                    is_keyboard: true,
                    make_code: 0x1F,
                    flags: 0,
                    vkey: 0x53,
                },
            );
            st.inputs.insert(
                102,
                RawKeyboardInput {
                    device_handle: 1,
                    is_keyboard: true,
                    make_code: 0x1E,
                    flags: RI_KEY_BREAK as u16,
                    vkey: 0x41,
                },
            );
        }

        let watcher =
            BuiltInKeyboardWatcher::with_transport(Arc::clone(&monitor), transport.clone());
        let events = Arc::new(Mutex::new(Vec::new()));
        let resets = Arc::new(AtomicUsize::new(0));
        let ev_c = Arc::clone(&events);
        let rs_c = Arc::clone(&resets);
        watcher.set_on_built_in_transition(move |e| ev_c.lock().unwrap().push(e));
        watcher.set_on_devices_reset(move || {
            rs_c.fetch_add(1, Ordering::Relaxed);
        });

        assert!(watcher.initialize(42).expect("initialize ok"));
        assert!(monitor.is_built_in_wake_isolation_active());

        let queries_after_init = transport.0.lock().unwrap().name_queries;
        assert!(watcher.handle_window_message(WM_INPUT, 101)); // external
        assert!(watcher.handle_window_message(WM_INPUT, 100)); // built-in down
        assert!(watcher.handle_window_message(WM_INPUT, 102)); // built-in up
        assert_eq!(watcher.is_built_in_cached(1), Some(true));
        assert_eq!(watcher.is_built_in_cached(2), Some(false));

        // Second packet from the same device hits cache without re-querying device_name.
        let queries_before_repeat = transport.0.lock().unwrap().name_queries;
        assert_eq!(queries_before_repeat, queries_after_init + 2);
        let _ = watcher.process_raw_input(102);
        assert_eq!(
            transport.0.lock().unwrap().name_queries,
            queries_before_repeat
        );

        let captured = events.lock().unwrap().clone();
        assert_eq!(captured.len(), 3);
        assert!(captured[0].is_key_down);
        assert_eq!(captured[0].device_handle, 1);
        assert!(!captured[1].is_key_down);

        // Device change clears cache and triggers reset callback.
        assert!(watcher.handle_window_message(WM_INPUT_DEVICE_CHANGE, 0));
        assert_eq!(resets.load(Ordering::Relaxed), 1);
        assert_eq!(watcher.is_built_in_cached(1), None);

        // Wake recovery clears idle timers, held keys, resets cache, and re-registers Raw Input.
        clock.0.store(90_000, Ordering::Release);
        assert!(monitor.idle_duration_ms() == 0); // FakeClock reports last_input == now
        assert!(monitor.key_idle_duration_ms() >= 80_000);
        assert!(watcher.recover_after_wake(42).expect("recover ok"));
        assert_eq!(monitor.last_key_tick_ms(), 90_000);
        assert_eq!(monitor.key_idle_duration_ms(), 0);
        assert_eq!(resets.load(Ordering::Relaxed), 2);
        assert_eq!(transport.0.lock().unwrap().register_calls, 2);

        // Cache evicts cleanly beyond MAX_DEVICE_CACHE_ENTRIES.
        {
            let mut st = transport.0.lock().unwrap();
            for handle in 10..=(10 + MAX_DEVICE_CACHE_ENTRIES as isize + 2) {
                st.names
                    .insert(handle, r"\\?\ACPI#PNP0303#0#{guid}".to_owned());
                st.inputs.insert(
                    1000 + handle,
                    RawKeyboardInput {
                        device_handle: handle,
                        is_keyboard: true,
                        make_code: 0x20,
                        flags: RI_KEY_E0 as u16,
                        vkey: 0x44,
                    },
                );
            }
        }
        for handle in 10..=(10 + MAX_DEVICE_CACHE_ENTRIES as isize + 2) {
            let _ = watcher.process_raw_input(1000 + handle);
            assert!(
                watcher.state.lock().unwrap().device_built_in_cache.len()
                    <= MAX_DEVICE_CACHE_ENTRIES
            );
        }

        // Panicking callbacks are isolated and never break watcher state.
        watcher.set_on_built_in_transition(|_| panic!("isolated transition panic"));
        watcher.set_on_devices_reset(|| panic!("isolated reset panic"));
        assert!(watcher.handle_window_message(WM_INPUT_DEVICE_CHANGE, 0));
        assert!(watcher.process_raw_input(100).is_some());

        // Registration failure after prior success disables isolation so the global
        // hook stream can update idle and wake a dimmed backlight.
        transport.0.lock().unwrap().fail_register = true;
        let unreg_before = transport.0.lock().unwrap().unregister_calls;
        assert!(watcher.initialize(42).is_err());
        assert!(!monitor.is_built_in_wake_isolation_active());
        assert!(monitor.uses_global_keyboard_fallback());
        clock.0.store(120_000, Ordering::Release);
        assert!(monitor.key_idle_duration_ms() >= 30_000);
        let fallback = monitor.note_global_hook_transition(0x1E, true, 0x41, 0, false, false);
        assert!(fallback.published_built_in);
        assert_eq!(monitor.key_idle_duration_ms(), 0);
        assert!(!watcher.is_registered());
        assert_eq!(
            transport.0.lock().unwrap().unregister_calls,
            unreg_before + 1
        );

        // Dispose after failed registration does not issue a redundant unregister.
        watcher.dispose();
        assert!(watcher.is_disposed());
        assert!(!watcher.handle_window_message(WM_INPUT, 100));
        assert_eq!(
            transport.0.lock().unwrap().unregister_calls,
            unreg_before + 1
        );

        // Disposing an actively registered watcher unregisters once and is idempotent.
        transport.0.lock().unwrap().fail_register = false;
        let watcher2 =
            BuiltInKeyboardWatcher::with_transport(Arc::clone(&monitor), transport.clone());
        assert!(watcher2.initialize(42).expect("init watcher2"));
        watcher2.dispose();
        watcher2.dispose();
        assert_eq!(
            transport.0.lock().unwrap().unregister_calls,
            unreg_before + 2
        );
    }

    #[test]
    fn dispose_during_refresh_never_re_enables_isolation_or_repopulates_cache() {
        use std::sync::Barrier;

        #[derive(Clone)]
        struct HookedTransport {
            entered: Arc<Barrier>,
            proceed: Arc<Barrier>,
            gate_enabled: Arc<std::sync::atomic::AtomicBool>,
        }

        impl RawInputTransport for HookedTransport {
            fn register_keyboard_sink(&self, _hwnd: isize) -> Result<(), String> {
                Ok(())
            }

            fn read_keyboard_input(&self, _h_raw_input: isize) -> Option<RawKeyboardInput> {
                None
            }

            fn list_devices(&self) -> Option<Vec<RawKeyboardDevice>> {
                if self.gate_enabled.swap(false, Ordering::AcqRel) {
                    self.entered.wait();
                    self.proceed.wait();
                }
                Some(vec![RawKeyboardDevice {
                    handle: 7,
                    is_keyboard: true,
                }])
            }

            fn device_name(&self, _h_device: isize) -> Option<String> {
                if self.gate_enabled.swap(false, Ordering::AcqRel) {
                    self.entered.wait();
                    self.proceed.wait();
                }
                Some(r"\\?\ACPI#PNP0303#0#{guid}".to_owned())
            }

            fn query_pnp_metadata(&self, _path: &str) -> Option<KeyboardPnpMetadata> {
                None
            }
        }

        // Case 1: dispose() while refresh_isolation_state() is enumerating devices.
        let clock = Arc::new(FakeClock(AtomicU64::new(1)));
        let monitor = Arc::new(KeyboardActivityMonitor::new(Arc::clone(&clock)));
        let entered = Arc::new(Barrier::new(2));
        let proceed = Arc::new(Barrier::new(2));
        let gate_enabled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watcher = Arc::new(BuiltInKeyboardWatcher::with_transport(
            Arc::clone(&monitor),
            HookedTransport {
                entered: Arc::clone(&entered),
                proceed: Arc::clone(&proceed),
                gate_enabled: Arc::clone(&gate_enabled),
            },
        ));
        assert!(watcher.initialize(1).expect("init"));
        gate_enabled.store(true, Ordering::Release);

        let w = Arc::clone(&watcher);
        let t = std::thread::spawn(move || w.refresh_isolation_state());
        entered.wait();
        watcher.dispose();
        proceed.wait();
        assert!(!t.join().unwrap());
        assert!(!monitor.is_built_in_wake_isolation_active());

        // Case 2: device_name() resolves after cache clear must not insert stale classification.
        let entered2 = Arc::new(Barrier::new(2));
        let proceed2 = Arc::new(Barrier::new(2));
        let gate2 = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watcher2 = Arc::new(BuiltInKeyboardWatcher::with_transport(
            Arc::clone(&monitor),
            HookedTransport {
                entered: Arc::clone(&entered2),
                proceed: Arc::clone(&proceed2),
                gate_enabled: Arc::clone(&gate2),
            },
        ));
        assert!(watcher2.initialize(1).expect("init"));
        gate2.store(true, Ordering::Release);

        let w2 = Arc::clone(&watcher2);
        let t2 = std::thread::spawn(move || w2.is_built_in_keyboard_device(99));
        entered2.wait();
        {
            let mut st = watcher2.state.lock().unwrap();
            st.cache_generation = st.cache_generation.wrapping_add(1);
            st.device_built_in_cache.clear();
        }
        proceed2.wait();
        let _ = t2.join().unwrap();
        assert_eq!(watcher2.is_built_in_cached(99), None);
    }
}
