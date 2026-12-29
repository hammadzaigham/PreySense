//! Exact `PreySenseDriver.sys` IOCTL ABI, Win32 device/SCM operations,
//! Super I/O EC2I XRAM helpers, and deterministic fake transport.
//!
//! Ported from `PreySense.Core/Hardware/PreySenseDriverBackend.cs`,
//! `Win32PreySenseDriverDeviceOperations.cs`, `ICpuDriverBackend.cs`,
//! and `IPhysicalMemoryByteAccess.cs`.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use preysense_platform::windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DRIVER_BLOCKED, ERROR_FILE_NOT_FOUND, ERROR_GEN_FAILURE,
    ERROR_INVALID_IMAGE_HASH, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST,
    ERROR_SERVICE_EXISTS, ERROR_SERVICE_MARKED_FOR_DELETE, ERROR_SERVICE_NOT_ACTIVE, GENERIC_READ,
    GENERIC_WRITE, GetLastError, INVALID_HANDLE_VALUE,
};
use preysense_platform::windows::Win32::Storage::FileSystem::{
    CreateFileW, DELETE, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE,
    OPEN_EXISTING,
};
use preysense_platform::windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
    RegOpenKeyExW, RegQueryValueExW,
};
use preysense_platform::windows::Win32::System::Services::{
    ChangeServiceConfigW, CloseServiceHandle, ControlService, CreateServiceW, DeleteService,
    ENUM_SERVICE_TYPE, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_HANDLE,
    SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE, SERVICE_CHANGE_CONFIG, SERVICE_CONTROL_STOP,
    SERVICE_DEMAND_START, SERVICE_ERROR, SERVICE_ERROR_NORMAL, SERVICE_KERNEL_DRIVER,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START, SERVICE_START_TYPE, SERVICE_STATUS,
    SERVICE_STOP, StartServiceW,
};
use preysense_platform::windows_core::{PCWSTR, PWSTR};
use preysense_platform::{overlapped::OverlappedDevice, try_lock_unpoisoned, win32::OwnedHandle};
use thiserror::Error;

use crate::mchbar;

/// Verified `PreySenseDriver.sys` IOCTL code: read 1 byte from an x86 I/O port.
pub const IOCTL_PORT_READ: u32 = 0x8000_6430;
/// Verified `PreySenseDriver.sys` IOCTL code: write 1 byte to an x86 I/O port.
pub const IOCTL_PORT_WRITE: u32 = 0x8000_6434;
/// Verified `PreySenseDriver.sys` IOCTL code: read 64-bit MSR.
pub const IOCTL_MSR_READ: u32 = 0x8000_6448;
/// Verified `PreySenseDriver.sys` IOCTL code: write 64-bit MSR.
pub const IOCTL_MSR_WRITE: u32 = 0x8000_644C;
/// Verified `PreySenseDriver.sys` IOCTL code: read physical memory (1 byte or 4-byte dword).
pub const IOCTL_PHYS_READ: u32 = 0x8000_6498;
/// Verified `PreySenseDriver.sys` IOCTL code: write physical memory (1 byte or 4-byte dword).
pub const IOCTL_PHYS_WRITE: u32 = 0x8000_649C;
/// Verified `PreySenseDriver.sys` IOCTL code: read PCI config dword via `HalGetBusDataByOffset`.
pub const IOCTL_PCI_CONFIG_READ: u32 = 0x8000_64A0;

/// Default Windows kernel service name.
pub const DEFAULT_SERVICE_NAME: &str = "PreySenseDriver";

/// Safety guardrails: prevent writes to critical OS kernel MSRs.
/// - `0x174..=0x176`: `IA32_SYSENTER_CS`, `IA32_SYSENTER_ESP`, `IA32_SYSENTER_EIP`
/// - `0xC0000080..=0xC0000084`: `IA32_EFER`, `IA32_STAR`, `IA32_LSTAR`, `IA32_CSTAR`, `IA32_SFMASK`
pub const RESTRICTED_MSR_RANGES: &[(u32, u32)] =
    &[(0x0000_0174, 0x0000_0176), (0xC000_0080, 0xC000_0084)];

/// Returns `true` when writing `msr` is blocked by safety guardrails.
pub fn is_msr_restricted(msr: u32) -> bool {
    RESTRICTED_MSR_RANGES
        .iter()
        .any(|&(min, max)| msr >= min && msr <= max)
}

/// Ownership classification of the kernel driver Windows service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DriverServiceOwnership {
    /// Service state is unknown or unmanaged.
    #[default]
    Unknown,
    /// Service was already running or registered externally.
    /// PreySense attaches to it and MUST NOT stop or delete it on shutdown or drop.
    ExternalAttached,
    /// Service was started directly by PreySense.
    /// PreySense owns stopping it on shutdown or drop.
    PreySenseOwned,
}

/// Typed errors emitted by driver ABI, SCM, and transport layers.
#[derive(Debug, Error)]
pub enum DriverError {
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("driver backend has been shut down")]
    Disposed,
    #[error("device not found: {0}")]
    DeviceNotFound(String),
    #[error("access denied: {0}")]
    AccessDenied(String),
    #[error("service error: {0}")]
    ServiceError(String),
    #[error("integrity verification failed: {0}")]
    IntegrityError(String),
    #[error("I/O error: {0}")]
    Io(String),
}

/// Abstraction for low-level Win32 device handle and SCM service operations.
pub trait DriverDeviceOps: Send + fmt::Debug {
    fn is_open(&self) -> bool;
    fn open_device(&mut self, device_path: &str) -> Result<(), DriverError>;
    fn close_device(&mut self);
    fn device_io_control(
        &mut self,
        ioctl_code: u32,
        in_buffer: &[u8],
        out_buffer: &mut [u8],
    ) -> Result<u32, DriverError>;
    fn service_exists(&self, service_name: &str) -> bool;
    fn is_service_running(&self, service_name: &str) -> (bool, Option<String>);
    fn try_create_service(
        &mut self,
        service_name: &str,
        display_name: &str,
        binary_path: &str,
    ) -> Result<(), String>;
    fn try_change_service_binary_path(
        &mut self,
        _service_name: &str,
        _binary_path: &str,
    ) -> Result<(), String> {
        Err("The service backend does not support in-place registration repair.".to_string())
    }
    fn try_start_service(&mut self, service_name: &str) -> Result<(), String>;
    /// A successful attachment to a service started by a racing process must
    /// never grant ownership. Existing backends start it themselves on success.
    fn start_with_ownership(
        &mut self,
        service_name: &str,
    ) -> Result<DriverServiceOwnership, String> {
        self.try_start_service(service_name)?;
        Ok(DriverServiceOwnership::PreySenseOwned)
    }
    fn try_stop_service(&mut self, service_name: &str) -> Result<(), String>;
    fn try_delete_service(&mut self, service_name: &str) -> Result<(), String>;
    fn query_service_binary_path(&self, service_name: &str) -> Option<String>;
}

/// Managed driver service lifecycle contract.
pub trait DriverService: Send + Sync + fmt::Debug {
    fn service_name(&self) -> &str;
    fn device_path(&self) -> &str;
    fn service_ownership(&self) -> DriverServiceOwnership;
    fn is_running(&self) -> bool;
    fn ensure_service_running(&self) -> Result<(), String>;
    fn stop_service_if_owned(&self) -> Result<(), String>;
    fn shutdown(&self) -> Result<(), String>;
}

/// Byte-level physical memory access shared across ERAM, ERM4, EUBC, and ACTP modules.
pub trait PhysicalMemoryByteAccess: Send {
    fn read_physical_byte(&self, physical_address: u64) -> Option<u8>;
    fn write_physical_byte(&self, physical_address: u64, value: u8) -> bool;
}

/// Hardware abstraction for low-level CPU MSR and MMIO access.
pub trait CpuDriverBackend: Send {
    fn is_initialized(&self) -> bool;
    fn read_msr(&self, msr: u32) -> Option<u64>;
    fn write_msr(&self, msr: u32, value: u64) -> bool;
    fn read_physical_dword(&self, physical_address: u64) -> Option<u32>;
    fn write_physical_dword(&self, physical_address: u64, value: u32) -> bool;
    fn try_read_mchbar(&self) -> Option<u64>;
}

/// Acer performance-mode controller used by live factory calibration.
pub trait AcerPowerModeController: Send {
    fn try_get_acer_power_mode(&mut self) -> Option<u8>;
    fn set_acer_power_mode(&mut self, mode: u8) -> bool;
    fn supports_acer_power_mode(&self, _mode: u8) -> bool {
        true
    }
    fn can_select_acer_power_mode(&self, mode: u8) -> bool {
        self.supports_acer_power_mode(mode)
    }
}

/// Normalizes a service name or `\\.\Name` device path into `(service_name, device_path)`.
/// Rejects empty names, embedded NULs, path traversal, and invalid separators.
pub fn normalize_service_and_device_name(raw: &str) -> Result<(String, String), DriverError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DriverError::InvalidArgument(
            "Service or device name cannot be empty.".to_string(),
        ));
    }
    if trimmed.contains('\0') {
        return Err(DriverError::InvalidArgument(
            "Service or device name must not contain NUL bytes.".to_string(),
        ));
    }

    let service_name = if let Some(rest) = trimmed.strip_prefix(r"\\.\") {
        rest.to_string()
    } else {
        trimmed.to_string()
    };

    if service_name.is_empty()
        || service_name.contains('\\')
        || service_name.contains('/')
        || service_name.contains("..")
    {
        return Err(DriverError::InvalidArgument(format!(
            "Invalid driver service name: '{raw}'."
        )));
    }

    let device_path = format!(r"\\.\{service_name}");
    Ok((service_name, device_path))
}

fn validate_device_path(device_path: &str) -> Result<(), DriverError> {
    let (_, expected) = normalize_service_and_device_name(device_path)?;
    if !device_path.starts_with(r"\\.\") || device_path != expected {
        return Err(DriverError::InvalidArgument(format!(
            "Refusing to open non-local device path: '{device_path}'."
        )));
    }
    Ok(())
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn try_driver_lock<T: ?Sized>(
    mutex: &Mutex<T>,
) -> Result<MutexGuard<'_, T>, &'static str> {
    try_lock_unpoisoned(mutex).ok_or("Driver operation already in flight.")
}

/// RAII wrapper around a Win32 `SC_HANDLE`.
struct ScHandle(SC_HANDLE);

impl ScHandle {
    fn new(handle: SC_HANDLE) -> Option<Self> {
        (!handle.is_invalid()).then_some(Self(handle))
    }

    fn raw(&self) -> SC_HANDLE {
        self.0
    }
}

impl Drop for ScHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` is a valid non-null handle returned by OpenSCManagerW/OpenServiceW/CreateServiceW.
            let _ = unsafe { CloseServiceHandle(self.0) };
        }
    }
}

/// Audited Win32 and SCM implementation of [`DriverDeviceOps`].
pub struct Win32DriverDeviceOps {
    device_handle: Option<OverlappedDevice>,
}

impl fmt::Debug for Win32DriverDeviceOps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Win32DriverDeviceOps")
            .field("is_open", &self.is_open())
            .finish()
    }
}

impl Default for Win32DriverDeviceOps {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn expand_env_strings(raw: &str) -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ExpandEnvironmentStringsW(src: PCWSTR, dst: *mut u16, size: u32) -> u32;
    }
    let src = to_wide_null(raw);
    // SAFETY: Queries required buffer length for expanding `src`.
    let needed = unsafe { ExpandEnvironmentStringsW(PCWSTR(src.as_ptr()), std::ptr::null_mut(), 0) };
    if needed == 0 || needed > 32_768 {
        return None;
    }
    let mut dst = vec![0u16; needed as usize];
    // SAFETY: `dst` holds `needed` UTF-16 code units matching the query above.
    let written = unsafe { ExpandEnvironmentStringsW(PCWSTR(src.as_ptr()), dst.as_mut_ptr(), needed) };
    if written == 0 || written as usize > dst.len() {
        return None;
    }
    let end = dst.iter().position(|&w| w == 0).unwrap_or(dst.len());
    Some(String::from_utf16_lossy(&dst[..end]))
}

impl Win32DriverDeviceOps {
    pub fn new() -> Self {
        Self {
            device_handle: None,
        }
    }

    fn format_win32_error(operation: &str, error_code: u32) -> String {
        match error_code {
            x if x == ERROR_ACCESS_DENIED.0 => {
                format!(
                    "{operation} failed with Win32 Error 5 (ERROR_ACCESS_DENIED). Run PreySense as Administrator."
                )
            }
            x if x == ERROR_FILE_NOT_FOUND.0 => {
                format!(
                    "{operation} failed with Win32 Error 2 (ERROR_FILE_NOT_FOUND). The driver file was not found. PreySense will try to re-extract PreySenseDriver.sys under %ProgramData%\\PreySense\\Drivers and recreate the service; run as Administrator if that fails."
                )
            }
            x if x == ERROR_GEN_FAILURE.0 => {
                format!(
                    "{operation} failed with Win32 Error 31 (ERROR_GEN_FAILURE). Windows or an active security/kernel filter rejected driver initialization. PreySense will use EC/WMI telemetry fallbacks where supported."
                )
            }
            x if x == ERROR_SERVICE_DOES_NOT_EXIST.0 => {
                format!("{operation} failed with Win32 Error 1060 (ERROR_SERVICE_DOES_NOT_EXIST).")
            }
            x if x == ERROR_DRIVER_BLOCKED.0 => {
                format!(
                    "{operation} failed with Win32 Error 1275 (ERROR_DRIVER_BLOCKED). Windows blocked the driver."
                )
            }
            x if x == ERROR_INVALID_IMAGE_HASH.0 => {
                format!(
                    "{operation} failed with Win32 Error 577 (ERROR_INVALID_IMAGE_HASH). Windows signature verification failed for this driver."
                )
            }
            other => format!("{operation} failed with Win32 Error {other}."),
        }
    }

    fn open_scm(desired_access: u32) -> Result<ScHandle, u32> {
        // SAFETY: Null machine/database selects the local active SCM database.
        match unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), desired_access) } {
            Ok(h) => ScHandle::new(h).ok_or_else(|| unsafe {
                // SAFETY: Reading thread-local Win32 last error is always safe.
                GetLastError().0
            }),
            Err(e) => Err(e.code().0 as u32 & 0xFFFF),
        }
    }

    fn open_service(scm: &ScHandle, service_name: &str, access: u32) -> Result<ScHandle, u32> {
        let wide_name = to_wide_null(service_name);
        // SAFETY: `scm.raw()` is valid and `wide_name` is NUL-terminated for the call duration.
        match unsafe { OpenServiceW(scm.raw(), PCWSTR(wide_name.as_ptr()), access) } {
            Ok(h) => ScHandle::new(h).ok_or_else(|| unsafe {
                // SAFETY: Reading thread-local Win32 last error is always safe.
                GetLastError().0
            }),
            Err(e) => Err(e.code().0 as u32 & 0xFFFF),
        }
    }
}

impl Drop for Win32DriverDeviceOps {
    fn drop(&mut self) {
        self.close_device();
    }
}

impl DriverDeviceOps for Win32DriverDeviceOps {
    fn is_open(&self) -> bool {
        self.device_handle.is_some()
    }

    fn open_device(&mut self, device_path: &str) -> Result<(), DriverError> {
        validate_device_path(device_path)?;
        self.close_device();

        let wide = to_wide_null(device_path);
        // SAFETY: `wide` is NUL-terminated, opening an existing local kernel device with exclusive handle.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
                None,
            )
        };

        let handle = match handle {
            Ok(h) if !h.is_invalid() && h != INVALID_HANDLE_VALUE => h,
            Ok(_) => {
                // SAFETY: Reading thread-local Win32 last error is always safe.
                let err = unsafe { GetLastError().0 };
                return Err(map_open_error(device_path, err));
            }
            Err(e) => {
                let err = e.code().0 as u32 & 0xFFFF;
                return Err(map_open_error(device_path, err));
            }
        };

        let file = OwnedHandle::new(handle)
            .ok_or_else(|| DriverError::Io("Invalid driver handle.".into()))?;
        self.device_handle =
            Some(OverlappedDevice::new(file).map_err(|e| DriverError::Io(e.to_string()))?);
        Ok(())
    }

    fn close_device(&mut self) {
        self.device_handle = None;
    }

    fn device_io_control(
        &mut self,
        ioctl_code: u32,
        in_buffer: &[u8],
        out_buffer: &mut [u8],
    ) -> Result<u32, DriverError> {
        let device = self
            .device_handle
            .as_mut()
            .ok_or_else(|| DriverError::Io("Driver device is not open.".into()))?;
        device
            .ioctl(ioctl_code, in_buffer, out_buffer)
            .map_err(|e| DriverError::Io(format!("DeviceIoControl 0x{ioctl_code:08X} failed: {e}")))
    }

    fn service_exists(&self, service_name: &str) -> bool {
        let Ok(scm) = Self::open_scm(SC_MANAGER_CONNECT) else {
            return false;
        };
        Self::open_service(&scm, service_name, SERVICE_QUERY_STATUS).is_ok()
    }

    fn is_service_running(&self, service_name: &str) -> (bool, Option<String>) {
        let scm = match Self::open_scm(SC_MANAGER_CONNECT) {
            Ok(h) => h,
            Err(err) => return (false, Some(Self::format_win32_error("OpenSCManager", err))),
        };
        let svc = match Self::open_service(&scm, service_name, SERVICE_QUERY_STATUS) {
            Ok(h) => h,
            Err(err) => {
                return (
                    false,
                    Some(Self::format_win32_error(
                        &format!("OpenService('{service_name}')"),
                        err,
                    )),
                );
            }
        };

        let mut status = SERVICE_STATUS::default();
        // SAFETY: `svc.raw()` is valid and `status` is properly aligned writable stack storage.
        if let Err(e) = unsafe { QueryServiceStatus(svc.raw(), &mut status) } {
            return (false, Some(format!("QueryServiceStatus failed: {e}")));
        }

        if status.dwCurrentState == SERVICE_RUNNING {
            (true, Some("Service is RUNNING".to_string()))
        } else {
            (
                false,
                Some(format!(
                    "Service state is {} (expected RUNNING=4)",
                    status.dwCurrentState.0
                )),
            )
        }
    }

    fn try_create_service(
        &mut self,
        service_name: &str,
        display_name: &str,
        binary_path: &str,
    ) -> Result<(), String> {
        let scm = Self::open_scm(SC_MANAGER_CREATE_SERVICE | SC_MANAGER_CONNECT)
            .map_err(|err| Self::format_win32_error("OpenSCManager", err))?;

        let wide_name = to_wide_null(service_name);
        let wide_display = to_wide_null(display_name);
        let wide_bin = to_wide_null(binary_path);

        // SAFETY: All wide strings are NUL-terminated and live throughout the call; `scm.raw()` is valid.
        match unsafe {
            CreateServiceW(
                scm.raw(),
                PCWSTR(wide_name.as_ptr()),
                PCWSTR(wide_display.as_ptr()),
                SERVICE_START | SERVICE_STOP | DELETE.0 | SERVICE_QUERY_STATUS,
                SERVICE_KERNEL_DRIVER,
                SERVICE_DEMAND_START,
                SERVICE_ERROR_NORMAL,
                PCWSTR(wide_bin.as_ptr()),
                PCWSTR::null(),
                None,
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
            )
        } {
            Ok(h) => {
                let _owned = ScHandle::new(h);
                Ok(())
            }
            Err(e) => {
                let err = e.code().0 as u32 & 0xFFFF;
                if err == ERROR_SERVICE_EXISTS.0 {
                    Ok(())
                } else {
                    Err(Self::format_win32_error(
                        &format!("CreateService('{service_name}')"),
                        err,
                    ))
                }
            }
        }
    }

    fn try_change_service_binary_path(
        &mut self,
        service_name: &str,
        binary_path: &str,
    ) -> Result<(), String> {
        let scm = Self::open_scm(SC_MANAGER_CONNECT)
            .map_err(|err| Self::format_win32_error("OpenSCManager", err))?;
        let svc = Self::open_service(&scm, service_name, SERVICE_CHANGE_CONFIG)
            .map_err(|err| Self::format_win32_error("OpenService", err))?;

        let wide_bin = to_wide_null(binary_path);
        const SERVICE_NO_CHANGE: u32 = u32::MAX;

        // SAFETY: `svc.raw()` is valid and `wide_bin` is NUL-terminated; SERVICE_NO_CHANGE preserves other fields.
        unsafe {
            ChangeServiceConfigW(
                svc.raw(),
                ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
                SERVICE_START_TYPE(SERVICE_NO_CHANGE),
                SERVICE_ERROR(SERVICE_NO_CHANGE),
                PCWSTR(wide_bin.as_ptr()),
                PCWSTR::null(),
                None,
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
            )
        }
        .map_err(|e| {
            let err = e.code().0 as u32 & 0xFFFF;
            Self::format_win32_error("ChangeServiceConfig", err)
        })
    }

    fn try_start_service(&mut self, service_name: &str) -> Result<(), String> {
        self.start_with_ownership(service_name).map(|_| ())
    }

    fn start_with_ownership(
        &mut self,
        service_name: &str,
    ) -> Result<DriverServiceOwnership, String> {
        let scm = Self::open_scm(SC_MANAGER_CONNECT)
            .map_err(|err| Self::format_win32_error("OpenSCManager", err))?;
        let svc = Self::open_service(&scm, service_name, SERVICE_START | SERVICE_QUERY_STATUS)
            .map_err(|err| {
                Self::format_win32_error(&format!("OpenService('{service_name}')"), err)
            })?;

        // SAFETY: `svc.raw()` is valid; no service args passed.
        match unsafe { StartServiceW(svc.raw(), None) } {
            Ok(()) => Ok(DriverServiceOwnership::PreySenseOwned),
            Err(e) => {
                let err = e.code().0 as u32 & 0xFFFF;
                if err == ERROR_SERVICE_ALREADY_RUNNING.0 {
                    Ok(DriverServiceOwnership::ExternalAttached)
                } else {
                    Err(Self::format_win32_error(
                        &format!("StartService('{service_name}')"),
                        err,
                    ))
                }
            }
        }
    }

    fn try_stop_service(&mut self, service_name: &str) -> Result<(), String> {
        let scm = Self::open_scm(SC_MANAGER_CONNECT)
            .map_err(|err| Self::format_win32_error("OpenSCManager", err))?;
        let svc = Self::open_service(&scm, service_name, SERVICE_STOP | SERVICE_QUERY_STATUS)
            .map_err(|err| {
                Self::format_win32_error(&format!("OpenService('{service_name}')"), err)
            })?;

        let mut status = SERVICE_STATUS::default();
        // SAFETY: `svc.raw()` is valid and `status` is writable stack memory.
        match unsafe { ControlService(svc.raw(), SERVICE_CONTROL_STOP, &mut status) } {
            Ok(()) => Ok(()),
            Err(e) => {
                let err = e.code().0 as u32 & 0xFFFF;
                if err == ERROR_SERVICE_NOT_ACTIVE.0 {
                    Ok(())
                } else {
                    Err(Self::format_win32_error(
                        &format!("ControlService('{service_name}', STOP)"),
                        err,
                    ))
                }
            }
        }
    }

    fn try_delete_service(&mut self, service_name: &str) -> Result<(), String> {
        let scm = Self::open_scm(SC_MANAGER_CONNECT)
            .map_err(|err| Self::format_win32_error("OpenSCManager", err))?;
        let svc = match Self::open_service(&scm, service_name, DELETE.0) {
            Ok(h) => h,
            Err(err) if err == ERROR_SERVICE_DOES_NOT_EXIST.0 => return Ok(()),
            Err(err) => {
                return Err(Self::format_win32_error(
                    &format!("OpenService('{service_name}', DELETE)"),
                    err,
                ));
            }
        };

        // SAFETY: `svc.raw()` is valid with DELETE access.
        match unsafe { DeleteService(svc.raw()) } {
            Ok(()) => Ok(()),
            Err(e) => {
                let err = e.code().0 as u32 & 0xFFFF;
                if err == ERROR_SERVICE_MARKED_FOR_DELETE.0 {
                    Ok(())
                } else {
                    Err(Self::format_win32_error(
                        &format!("DeleteService('{service_name}')"),
                        err,
                    ))
                }
            }
        }
    }

    fn query_service_binary_path(&self, service_name: &str) -> Option<String> {
        let subkey = format!(r"SYSTEM\CurrentControlSet\Services\{service_name}");
        let wide_subkey = to_wide_null(&subkey);
        let wide_val = to_wide_null("ImagePath");
        let mut hkey = HKEY::default();

        // SAFETY: Reading a standard HKLM service subkey with KEY_READ.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(wide_subkey.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
        };
        if status.is_err() {
            return None;
        }

        let result = (|| {
            let mut val_type = REG_VALUE_TYPE::default();
            let mut byte_len = 0u32;
            // SAFETY: Querying required buffer size for ImagePath.
            let q1 = unsafe {
                RegQueryValueExW(
                    hkey,
                    PCWSTR(wide_val.as_ptr()),
                    None,
                    Some(&mut val_type),
                    None,
                    Some(&mut byte_len),
                )
            };
            if q1.is_err()
                || byte_len == 0
                || (val_type != REG_SZ && val_type != REG_EXPAND_SZ)
                || byte_len > 65536
            {
                return None;
            }

            let mut buf = vec![0u8; byte_len as usize];
            // SAFETY: `buf` is allocated with `byte_len` bytes and owned exclusively here.
            let q2 = unsafe {
                RegQueryValueExW(
                    hkey,
                    PCWSTR(wide_val.as_ptr()),
                    None,
                    Some(&mut val_type),
                    Some(buf.as_mut_ptr()),
                    Some(&mut byte_len),
                )
            };
            if q2.is_err() || (byte_len as usize) > buf.len() {
                return None;
            }

            let words: Vec<u16> = buf[..(byte_len as usize)]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&w| w != 0)
                .collect();
            let s = String::from_utf16_lossy(&words);
            let s = if val_type == REG_EXPAND_SZ {
                expand_env_strings(s.trim()).unwrap_or_else(|| s.trim().to_string())
            } else {
                s.trim().to_string()
            };
            if s.is_empty() {
                return None;
            }
            let s = s.strip_prefix(r"\??\").unwrap_or(&s);
            let s = s.trim_matches('"');
            (!s.is_empty()).then(|| s.to_string())
        })();

        // SAFETY: `hkey` was opened successfully by RegOpenKeyExW above.
        let _ = unsafe { RegCloseKey(hkey) };
        result
    }
}

fn map_open_error(device_path: &str, err: u32) -> DriverError {
    match err {
        x if x == ERROR_FILE_NOT_FOUND.0 => DriverError::DeviceNotFound(format!(
            "Device node '{device_path}' was not found. Win32 Error 2 (ERROR_FILE_NOT_FOUND). Ensure the driver service is running."
        )),
        x if x == ERROR_ACCESS_DENIED.0 => DriverError::AccessDenied(format!(
            "Access denied opening device '{device_path}'. Win32 Error 5 (ERROR_ACCESS_DENIED). Run as Administrator."
        )),
        other => DriverError::Io(format!(
            "Failed to open driver device '{device_path}'. Win32 Error: {other}."
        )),
    }
}

/// Keeps `PWSTR` re-export reachable if callers need low-level formatting helpers.
#[allow(dead_code)]
fn _assert_pwstr_available(_: PWSTR) {}

/// Recorded IOCTL invocation captured by [`FakeDriverDeviceOps`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedIoctl {
    pub code: u32,
    pub in_data: Vec<u8>,
}

/// Deterministic in-memory fake [`DriverDeviceOps`] for unit tests and simulation.
/// Never touches real Win32 handles, SCM, or physical hardware.
#[derive(Debug, Default)]
pub struct FakeDriverDeviceOps {
    pub is_open: bool,
    pub opened_path: Option<String>,
    pub close_device_call_count: usize,
    pub service_exists: bool,
    pub service_exists_call_count: usize,
    pub service_is_running: bool,
    pub service_status_detail: Option<String>,
    pub service_binary_path: Option<String>,
    pub open_device_error: Option<String>,
    pub open_device_access_denied: bool,
    pub create_service_error: Option<String>,
    pub change_service_error: Option<String>,
    pub start_service_error: Option<String>,
    pub stop_service_error: Option<String>,
    pub delete_service_error: Option<String>,
    pub fail_first_start_with_file_not_found: bool,
    pub external_start_race: bool,
    pub create_service_call_count: usize,
    pub change_service_call_count: usize,
    pub start_service_call_count: usize,
    pub stop_service_call_count: usize,
    pub delete_service_call_count: usize,
    pub created_binary_path: Option<String>,
    pub fail_ioctls: bool,
    pub msr_registers: HashMap<u32, u64>,
    pub physical_dwords: HashMap<u64, u32>,
    pub physical_bytes: HashMap<u64, u8>,
    pub pci_registers: HashMap<u64, u32>,
    pub recorded_ioctls: Vec<RecordedIoctl>,
    // Optional ITE Super I/O EC2I state machine (0x2E/0x2F or 0x4E/0x4F).
    pub super_io_enabled: bool,
    pub super_io_use_4e: bool,
    pub ite_chip_id: u16,
    pub port_2e_regs: HashMap<u8, u8>,
    pub port_4e_regs: HashMap<u8, u8>,
    pub ec_xram: HashMap<u16, u8>,
    super_io_index: u8,
    super_io_d2adr: u8,
    super_io_addr_hi: u8,
    super_io_addr_lo: u8,
}

impl FakeDriverDeviceOps {
    pub fn new_running() -> Self {
        Self {
            service_exists: true,
            service_is_running: true,
            service_status_detail: Some("Service is RUNNING".to_string()),
            ..Self::default()
        }
    }

    pub fn new_stopped() -> Self {
        Self {
            service_exists: false,
            service_is_running: false,
            service_status_detail: Some("Service state is 1 (STOPPED)".to_string()),
            ..Self::default()
        }
    }

    /// Configures simulated ITE Super I/O EC2I chip registers (`0x20`/`0x21`) and XRAM window.
    pub fn enable_ite_super_io(&mut self, chip_id: u16, use_4e_pair: bool) {
        self.super_io_enabled = true;
        self.super_io_use_4e = use_4e_pair;
        self.ite_chip_id = chip_id;
    }

    /// Seeds contiguous bytes into `physical_bytes` starting at `start_addr`.
    pub fn seed_physical_bytes(&mut self, start_addr: u64, bytes: &[u8]) {
        for (i, &b) in bytes.iter().enumerate() {
            self.physical_bytes.insert(start_addr + i as u64, b);
        }
    }

    fn handle_super_io_write(&mut self, port: u16, data: u8) -> bool {
        let (idx_port, dat_port) = if self.super_io_use_4e {
            (0x4E, 0x4F)
        } else {
            (0x2E, 0x2F)
        };
        if port == idx_port {
            self.super_io_index = data;
            return true;
        }
        if port == dat_port {
            if self.super_io_index == 0x2E {
                self.super_io_d2adr = data;
            } else if self.super_io_index == 0x2F {
                match self.super_io_d2adr {
                    0x11 => self.super_io_addr_hi = data,
                    0x10 => self.super_io_addr_lo = data,
                    0x12 => {
                        let addr =
                            ((self.super_io_addr_hi as u16) << 8) | (self.super_io_addr_lo as u16);
                        self.ec_xram.insert(addr, data);
                    }
                    _ => {}
                }
            }
            return true;
        }
        // Writes to the inactive Super I/O port pair are accepted as no-ops.
        matches!(port, 0x2E | 0x2F | 0x4E | 0x4F)
    }

    fn handle_super_io_read(&self, port: u16) -> u8 {
        let (idx_port, dat_port) = if self.super_io_use_4e {
            (0x4E, 0x4F)
        } else {
            (0x2E, 0x2F)
        };
        if port == 0x2F && !self.port_2e_regs.is_empty() && !self.super_io_enabled {
            return self
                .port_2e_regs
                .get(&self.super_io_index)
                .copied()
                .unwrap_or(0xFF);
        }
        if port == 0x4F && !self.port_4e_regs.is_empty() && !self.super_io_enabled {
            return self
                .port_4e_regs
                .get(&self.super_io_index)
                .copied()
                .unwrap_or(0xFF);
        }
        if port == dat_port {
            if let Some(val) = if self.super_io_use_4e {
                self.port_4e_regs.get(&self.super_io_index).copied()
            } else {
                self.port_2e_regs.get(&self.super_io_index).copied()
            } {
                return val;
            }
            return match self.super_io_index {
                0x20 => (self.ite_chip_id >> 8) as u8,
                0x21 => (self.ite_chip_id & 0xFF) as u8,
                0x2F if self.super_io_d2adr == 0x12 => {
                    let addr =
                        ((self.super_io_addr_hi as u16) << 8) | (self.super_io_addr_lo as u16);
                    self.ec_xram.get(&addr).copied().unwrap_or(0)
                }
                _ => 0xFF,
            };
        }
        let _ = idx_port;
        0xFF
    }
}

impl DriverDeviceOps for FakeDriverDeviceOps {
    fn is_open(&self) -> bool {
        self.is_open
    }

    fn open_device(&mut self, device_path: &str) -> Result<(), DriverError> {
        validate_device_path(device_path)?;
        if let Some(msg) = &self.open_device_error {
            return if self.open_device_access_denied {
                Err(DriverError::AccessDenied(msg.clone()))
            } else {
                Err(DriverError::DeviceNotFound(msg.clone()))
            };
        }
        self.opened_path = Some(device_path.to_string());
        self.is_open = true;
        Ok(())
    }

    fn close_device(&mut self) {
        self.close_device_call_count += 1;
        self.is_open = false;
    }

    fn device_io_control(
        &mut self,
        ioctl_code: u32,
        in_buffer: &[u8],
        out_buffer: &mut [u8],
    ) -> Result<u32, DriverError> {
        if !self.is_open {
            return Err(DriverError::Io("Fake device is not open.".to_string()));
        }
        if self.fail_ioctls {
            return Err(DriverError::Io("Simulated IOCTL failure.".to_string()));
        }

        self.recorded_ioctls.push(RecordedIoctl {
            code: ioctl_code,
            in_data: in_buffer.to_vec(),
        });

        match ioctl_code {
            IOCTL_PCI_CONFIG_READ => {
                if in_buffer.len() == 8 && out_buffer.len() == 4 {
                    let key = u64::from_le_bytes(in_buffer.try_into().unwrap());
                    if let Some(&val) = self.pci_registers.get(&key) {
                        out_buffer.copy_from_slice(&val.to_le_bytes());
                        return Ok(4);
                    }
                }
                Err(DriverError::Io("PCI register not seeded.".to_string()))
            }
            IOCTL_MSR_READ => {
                if in_buffer.len() == 4 && out_buffer.len() >= 8 {
                    let msr = u32::from_le_bytes(in_buffer.try_into().unwrap());
                    if let Some(&val) = self.msr_registers.get(&msr) {
                        out_buffer[..8].copy_from_slice(&val.to_le_bytes());
                        return Ok(8);
                    }
                }
                Err(DriverError::Io("MSR not seeded.".to_string()))
            }
            IOCTL_MSR_WRITE => {
                if in_buffer.len() == 12 {
                    let msr = u32::from_le_bytes(in_buffer[..4].try_into().unwrap());
                    let val = u64::from_le_bytes(in_buffer[4..12].try_into().unwrap());
                    self.msr_registers.insert(msr, val);
                    return Ok(0);
                }
                Err(DriverError::InvalidArgument(
                    "Invalid MSR write payload.".to_string(),
                ))
            }
            IOCTL_PHYS_READ => {
                if in_buffer.len() == 8 && out_buffer.len() == 4 {
                    let addr = u64::from_le_bytes(in_buffer.try_into().unwrap());
                    if let Some(&dw) = self.physical_dwords.get(&addr) {
                        out_buffer.copy_from_slice(&dw.to_le_bytes());
                        return Ok(4);
                    }
                } else if in_buffer.len() == 8 && out_buffer.len() == 1 {
                    let addr = u64::from_le_bytes(in_buffer.try_into().unwrap());
                    if let Some(&b) = self.physical_bytes.get(&addr) {
                        out_buffer[0] = b;
                        return Ok(1);
                    }
                }
                Err(DriverError::Io("Physical address not seeded.".to_string()))
            }
            IOCTL_PHYS_WRITE => {
                if in_buffer.len() == 12 {
                    let addr = u64::from_le_bytes(in_buffer[..8].try_into().unwrap());
                    let dw = u32::from_le_bytes(in_buffer[8..12].try_into().unwrap());
                    self.physical_dwords.insert(addr, dw);
                    return Ok(0);
                } else if in_buffer.len() == 9 {
                    let addr = u64::from_le_bytes(in_buffer[..8].try_into().unwrap());
                    self.physical_bytes.insert(addr, in_buffer[8]);
                    return Ok(0);
                }
                Err(DriverError::InvalidArgument(
                    "Invalid physical write payload.".to_string(),
                ))
            }
            IOCTL_PORT_WRITE => {
                if in_buffer.len() == 5 {
                    let port = u16::from_le_bytes(in_buffer[..2].try_into().unwrap());
                    let data = in_buffer[4];
                    if self.super_io_enabled
                        || !self.port_2e_regs.is_empty()
                        || !self.port_4e_regs.is_empty()
                    {
                        if self.handle_super_io_write(port, data) {
                            return Ok(0);
                        }
                    } else {
                        return Ok(0);
                    }
                }
                Err(DriverError::Io("Port write failed.".to_string()))
            }
            IOCTL_PORT_READ => {
                if in_buffer.len() == 2 && out_buffer.len() == 1 {
                    let port = u16::from_le_bytes(in_buffer.try_into().unwrap());
                    out_buffer[0] = self.handle_super_io_read(port);
                    return Ok(1);
                }
                Err(DriverError::Io("Port read failed.".to_string()))
            }
            other => Err(DriverError::InvalidArgument(format!(
                "Unknown IOCTL 0x{other:08X}."
            ))),
        }
    }

    fn service_exists(&self, _service_name: &str) -> bool {
        self.service_exists
    }

    fn is_service_running(&self, _service_name: &str) -> (bool, Option<String>) {
        (self.service_is_running, self.service_status_detail.clone())
    }

    fn try_create_service(
        &mut self,
        _service_name: &str,
        _display_name: &str,
        binary_path: &str,
    ) -> Result<(), String> {
        self.create_service_call_count += 1;
        self.created_binary_path = Some(binary_path.to_string());
        if let Some(err) = &self.create_service_error {
            return Err(err.clone());
        }
        self.service_exists = true;
        self.service_binary_path = Some(binary_path.to_string());
        Ok(())
    }

    fn try_change_service_binary_path(
        &mut self,
        _service_name: &str,
        binary_path: &str,
    ) -> Result<(), String> {
        self.change_service_call_count += 1;
        if let Some(err) = &self.change_service_error {
            return Err(err.clone());
        }
        self.service_binary_path = Some(binary_path.to_string());
        Ok(())
    }

    fn start_with_ownership(
        &mut self,
        service_name: &str,
    ) -> Result<DriverServiceOwnership, String> {
        self.try_start_service(service_name)?;
        Ok(if self.external_start_race {
            DriverServiceOwnership::ExternalAttached
        } else {
            DriverServiceOwnership::PreySenseOwned
        })
    }

    fn try_start_service(&mut self, service_name: &str) -> Result<(), String> {
        self.start_service_call_count += 1;
        if self.fail_first_start_with_file_not_found && self.start_service_call_count == 1 {
            return Err(format!(
                "StartService('{service_name}') failed with Win32 Error 2 (ERROR_FILE_NOT_FOUND). The driver file was not found."
            ));
        }
        if let Some(err) = &self.start_service_error {
            return Err(err.clone());
        }
        self.service_is_running = true;
        self.open_device_error = None;
        self.open_device_access_denied = false;
        Ok(())
    }

    fn try_stop_service(&mut self, _service_name: &str) -> Result<(), String> {
        self.stop_service_call_count += 1;
        if let Some(err) = &self.stop_service_error {
            return Err(err.clone());
        }
        self.service_is_running = false;
        Ok(())
    }

    fn try_delete_service(&mut self, _service_name: &str) -> Result<(), String> {
        self.delete_service_call_count += 1;
        if let Some(err) = &self.delete_service_error {
            return Err(err.clone());
        }
        self.service_exists = false;
        Ok(())
    }

    fn query_service_binary_path(&self, _service_name: &str) -> Option<String> {
        self.service_binary_path.clone()
    }
}

/// Shared mutex-guarded device operations handle so `DriverService` and `DriverBackend`
/// safely coordinate over the same transport (real Win32 or fake).
pub type SharedDeviceOps = Arc<Mutex<dyn DriverDeviceOps>>;

/// Detected ITE Super I/O EC2I chip identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IteChipInfo {
    pub chip_id: u16,
    pub index_port: u16,
    pub data_port: u16,
}

#[derive(Debug)]
struct BackendState {
    ownership: DriverServiceOwnership,
    initialized: bool,
    disposed: bool,
    shutdown_complete: bool,
    cached_mchbar: Option<u64>,
    cached_ite: Option<IteChipInfo>,
}

type DeviceGuards<'a> = (
    MutexGuard<'a, BackendState>,
    MutexGuard<'a, dyn DriverDeviceOps + 'static>,
);

/// Safe Rust port of `PreySenseDriverBackend`.
///
/// Serializes all device IOCTLs, PCI config reads, MCHBAR discovery, and Super I/O EC2I
/// sequences behind an internal mutex. Enforces restricted MSR write guardrails, strict
/// `ExternalAttached` vs `PreySenseOwned` cleanup, and explicit `shutdown()` backed by `Drop`.
pub struct DriverBackend {
    service_name: String,
    device_path: String,
    ops: SharedDeviceOps,
    service: Option<Arc<dyn DriverService>>,
    state: Mutex<BackendState>,
}

impl fmt::Debug for DriverBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = try_driver_lock(&self.state).ok();
        f.debug_struct("DriverBackend")
            .field("service_name", &self.service_name)
            .field("device_path", &self.device_path)
            .field("ownership", &state.as_ref().map(|s| s.ownership))
            .field("initialized", &state.as_ref().map(|s| s.initialized))
            .field("disposed", &state.as_ref().map(|s| s.disposed))
            .finish()
    }
}

impl DriverBackend {
    /// Creates a backend using the provided shared device operations and optional service manager.
    pub fn new(
        service_or_device_name: &str,
        ops: SharedDeviceOps,
        service: Option<Arc<dyn DriverService>>,
    ) -> Result<Self, DriverError> {
        let (service_name, device_path) =
            normalize_service_and_device_name(service_or_device_name)?;
        Ok(Self {
            service_name,
            device_path,
            ops,
            service,
            state: Mutex::new(BackendState {
                ownership: DriverServiceOwnership::Unknown,
                initialized: false,
                disposed: false,
                shutdown_complete: false,
                cached_mchbar: None,
                cached_ite: None,
            }),
        })
    }

    pub fn service_name(&self) -> &str {
        &self.service_name
    }

    pub fn device_path(&self) -> &str {
        &self.device_path
    }

    pub fn service_ownership(&self) -> DriverServiceOwnership {
        try_driver_lock(&self.state)
            .map(|st| st.ownership)
            .unwrap_or_default()
    }

    /// Initializes the backend, verifying service status, optionally starting via the service
    /// manager, tracking ownership (`ExternalAttached` vs `PreySenseOwned`), and opening the device.
    pub fn initialize(&self, attempt_start_service: bool) -> Result<(), String> {
        let mut st = try_driver_lock(&self.state)?;
        if st.disposed {
            return Err("Driver backend has been shut down.".to_string());
        }
        if st.initialized && try_driver_lock(&self.ops)?.is_open() {
            return Ok(());
        }

        let (was_running, status_detail) =
            try_driver_lock(&self.ops)?.is_service_running(&self.service_name);

        if was_running {
            let mut ops = try_driver_lock(&self.ops)?;
            ops.open_device(&self.device_path).map_err(|e| {
                format!(
                    "Driver service '{}' is running but opening '{}' failed: {e}",
                    self.service_name, self.device_path
                )
            })?;
            if ops.is_open() {
                if st.ownership == DriverServiceOwnership::Unknown {
                    st.ownership = DriverServiceOwnership::ExternalAttached;
                }
                st.initialized = true;
                return Ok(());
            }
            return Err(format!(
                "Driver service '{}' is running but device '{}' did not stay open.",
                self.service_name, self.device_path
            ));
        }

        if !attempt_start_service {
            return Err(format!(
                "Driver service '{}' is not running ({}). Service start was not requested.",
                self.service_name,
                status_detail.as_deref().unwrap_or("unknown state")
            ));
        }

        if let Some(svc) = &self.service {
            svc.ensure_service_running().map_err(|err| {
                format!(
                    "Driver service '{}' could not be started: {err}",
                    self.service_name
                )
            })?;
            st.ownership = svc.service_ownership();
        } else {
            let mut ops = try_driver_lock(&self.ops)?;
            st.ownership = ops
                .start_with_ownership(&self.service_name)
                .map_err(|err| {
                    format!(
                        "Driver service '{}' is not running ({}) and could not be started: {err}",
                        self.service_name,
                        status_detail.as_deref().unwrap_or("unknown state")
                    )
                })?;
        }

        let mut ops = try_driver_lock(&self.ops)?;
        ops.open_device(&self.device_path).map_err(|e| {
            format!(
                "Started service '{}' but failed to open device '{}': {e}",
                self.service_name, self.device_path
            )
        })?;
        st.initialized = ops.is_open();
        if st.initialized {
            Ok(())
        } else {
            Err(format!("Failed to open device '{}'.", self.device_path))
        }
    }

    // Keep both guards for the whole IOCTL / EC2I transaction. All paths take
    // state before ops, fail fast on contention, and never start a service here.
    fn open_device_guards(&self) -> Result<DeviceGuards<'_>, &'static str> {
        let st = try_driver_lock(&self.state)?;
        if st.disposed || !st.initialized {
            return Err("Driver not initialized.");
        }
        let ops = try_driver_lock(&self.ops)?;
        if !ops.is_open() {
            return Err("Driver device is not open.");
        }
        Ok((st, ops))
    }

    // CPU access may lazily attach to a service that is already running.
    fn cpu_device_guards(&self) -> Option<DeviceGuards<'_>> {
        let mut st = try_driver_lock(&self.state).ok()?;
        if st.disposed {
            return None;
        }
        let mut ops = try_driver_lock(&self.ops).ok()?;
        if !st.initialized || !ops.is_open() {
            if !ops.is_service_running(&self.service_name).0 {
                return None;
            }
            ops.open_device(&self.device_path).ok()?;
            if !ops.is_open() {
                return None;
            }
            if st.ownership == DriverServiceOwnership::Unknown {
                st.ownership = DriverServiceOwnership::ExternalAttached;
            }
            st.initialized = true;
        }
        Some((st, ops))
    }

    /// Reads 1 byte from an x86 I/O port (`IOCTL_PORT_READ = 0x80006430`).
    pub fn read_io_port_byte(&self, port: u16) -> Option<u8> {
        let (_st, mut ops) = self.open_device_guards().ok()?;
        read_io_port_byte_locked(&mut *ops, port)
    }

    /// Writes 1 byte to an x86 I/O port (`IOCTL_PORT_WRITE = 0x80006434`).
    pub fn write_io_port_byte(&self, port: u16, value: u8) -> bool {
        let Ok((_st, mut ops)) = self.open_device_guards() else {
            return false;
        };
        write_io_port_byte_locked(&mut *ops, port, value)
    }

    /// Reads PCI config dword on host bridge (bus 0, dev 0, fn 0) for offsets `0x00`, `0x48`, or `0x4C`.
    pub fn try_read_host_bridge_config(&self, offset: u8) -> Option<u32> {
        if !matches!(offset, 0x00 | 0x48 | 0x4C) {
            return None;
        }
        let (_st, mut ops) = self.open_device_guards().ok()?;
        // HalGetBusDataByOffset: low byte = bus (0), bits 8/16 = dev/fn (0/0), high dword = offset.
        let packed = (offset as u64) << 32;
        let mut out = [0u8; 4];
        match ops.device_io_control(IOCTL_PCI_CONFIG_READ, &packed.to_le_bytes(), &mut out) {
            Ok(4) => Some(u32::from_le_bytes(out)),
            _ => None,
        }
    }

    /// Detects a supported ITE Super I/O EC2I chip at `0x2E/0x2F` or `0x4E/0x4F`.
    pub fn try_read_ite_ec_chip_id(&self) -> Option<IteChipInfo> {
        let (mut st, mut ops) = self.open_device_guards().ok()?;
        detect_ite_chip_locked(&mut *ops, &mut st)
    }

    /// Reads a single byte from ITE EC internal XRAM via indirect Super I/O `D2ADR`/`D2DAT`
    /// (`0x2E/0x2F` or `0x4E/0x4F`, registers `0x10`/`0x11`/`0x12`).
    pub fn try_read_ite_ec_xram_byte(&self, xram_address: u16) -> Result<u8, String> {
        let mut single = [0u8; 1];
        self.try_read_ite_ec_xram_bytes(xram_address, &mut single)?;
        Ok(single[0])
    }

    /// Reads a single byte from ITE EC internal XRAM without formatting diagnostics.
    pub fn try_read_ite_ec_xram_byte_fast(&self, xram_address: u16) -> Option<u8> {
        let (mut st, mut ops) = self.open_device_guards().ok()?;
        let chip = get_or_detect_ite_chip_locked(&mut *ops, &mut st)?;
        read_ite_xram_byte_fast_locked(&mut *ops, chip, xram_address)
    }

    /// Reads contiguous bytes from ITE EC internal XRAM under a single lock acquisition.
    /// If `required_chip_id` is `Some(id)`, fails cleanly when the detected chip does not match.
    pub fn try_read_ite_ec_xram_bytes_verified(
        &self,
        start_address: u16,
        buffer: &mut [u8],
        required_chip_id: Option<u16>,
    ) -> Result<IteChipInfo, String> {
        if buffer.is_empty() {
            return Err("Buffer must be non-empty.".to_string());
        }
        buffer.fill(0);
        let (mut st, mut ops) = self.open_device_guards()?;
        let chip = get_or_detect_ite_chip_locked(&mut *ops, &mut st).ok_or_else(|| {
            "No supported ITE EC2I Super I/O chip detected at 0x2E/0x2F or 0x4E/0x4F.".to_string()
        })?;
        if let Some(expected) = required_chip_id
            && chip.chip_id != expected
        {
            return Err(format!(
                "ITE chip mismatch before XRAM read (expected 0x{expected:04X}, got 0x{:04X}).",
                chip.chip_id
            ));
        }

        let mut last_hi: i32 = -1;
        for (i, slot) in buffer.iter_mut().enumerate() {
            let addr = start_address.wrapping_add(i as u16);
            let hi = (addr >> 8) as u8;
            let lo = (addr & 0xFF) as u8;

            if hi as i32 != last_hi {
                if !write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2E, 0x11)
                    || !write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2F, hi)
                {
                    return Err(format!(
                        "ITE EC2I XRAM high-byte write failed at 0x{addr:04X} (ChipID=0x{:04X}).",
                        chip.chip_id
                    ));
                }
                last_hi = hi as i32;
            }

            if !write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2E, 0x10)
                || !write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2F, lo)
                || !write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2E, 0x12)
            {
                return Err(format!(
                    "ITE EC2I XRAM read failed at 0x{addr:04X} (ChipID=0x{:04X}).",
                    chip.chip_id
                ));
            }

            match try_read_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2F) {
                Some(v) => *slot = v,
                None => {
                    return Err(format!(
                        "ITE EC2I XRAM read failed at 0x{addr:04X} (ChipID=0x{:04X}).",
                        chip.chip_id
                    ));
                }
            }
        }

        Ok(chip)
    }

    /// Reads contiguous bytes from ITE EC internal XRAM under a single lock acquisition.
    pub fn try_read_ite_ec_xram_bytes(
        &self,
        start_address: u16,
        buffer: &mut [u8],
    ) -> Result<String, String> {
        let chip = self.try_read_ite_ec_xram_bytes_verified(start_address, buffer, None)?;
        Ok(format!(
            "ITE EC2I D2ADR/D2DAT 0x{:02X}/0x{:02X} (ChipID=0x{:04X})",
            chip.index_port, chip.data_port, chip.chip_id
        ))
    }

    /// Writes contiguous bytes to ITE EC internal XRAM with optional required chip ID verification.
    pub fn try_write_ite_ec_xram_bytes(
        &self,
        start_address: u16,
        data: &[u8],
        required_chip_id: Option<u16>,
    ) -> Result<String, String> {
        if data.is_empty() {
            return Err("Data must be non-empty.".to_string());
        }
        let (mut st, mut ops) = self.open_device_guards()?;
        let chip = detect_ite_chip_locked(&mut *ops, &mut st).ok_or_else(|| {
            "No supported ITE EC2I Super I/O chip detected at 0x2E/0x2F or 0x4E/0x4F.".to_string()
        })?;
        if let Some(expected) = required_chip_id
            && chip.chip_id != expected
        {
            return Err(format!(
                "ITE chip mismatch before write (expected 0x{expected:04X}, got 0x{:04X}).",
                chip.chip_id
            ));
        }

        let mut last_hi: i32 = -1;
        for (i, &byte) in data.iter().enumerate() {
            let addr = start_address.wrapping_add(i as u16);
            let hi = (addr >> 8) as u8;
            let lo = (addr & 0xFF) as u8;

            if hi as i32 != last_hi {
                if !write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2E, 0x11)
                    || !write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2F, hi)
                {
                    return Err(format!(
                        "ITE EC2I XRAM high-byte write failed at 0x{addr:04X} (ChipID=0x{:04X}).",
                        chip.chip_id
                    ));
                }
                last_hi = hi as i32;
            }

            if !write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2E, 0x10)
                || !write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2F, lo)
                || !write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2E, 0x12)
                || !write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2F, byte)
            {
                return Err(format!(
                    "ITE EC2I XRAM write failed at 0x{addr:04X} (ChipID=0x{:04X}).",
                    chip.chip_id
                ));
            }
        }

        Ok(format!(
            "ITE EC2I 0x{:02X}/0x{:02X} ChipID=0x{:04X}",
            chip.index_port, chip.data_port, chip.chip_id
        ))
    }

    /// Compare-and-write single XRAM byte verifying guard callback, expected chip ID,
    /// prior value, and immediate post-write readback.
    pub fn try_compare_write_ite_ec_xram_byte<F>(
        &self,
        address: u16,
        before: u8,
        after: u8,
        chip_id: u16,
        guard: F,
    ) -> bool
    where
        F: FnOnce(&mut dyn DriverDeviceOps, IteChipInfo) -> bool,
    {
        let Ok((mut st, mut ops)) = self.open_device_guards() else {
            return false;
        };
        let Some(chip) = get_or_detect_ite_chip_locked(&mut *ops, &mut st) else {
            return false;
        };
        if chip.chip_id != chip_id {
            return false;
        }
        if !guard(&mut *ops, chip) {
            return false;
        }
        let Some(observed) = read_ite_xram_byte_fast_locked(&mut *ops, chip, address) else {
            return false;
        };
        if observed != before {
            return false;
        }

        // The preceding byte read selected the address and left EC2I on its data register.
        write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2F, after)
            && try_read_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2F)
                == Some(after)
    }

    /// Writes a single XRAM byte under one driver lock after freshly verifying the expected
    /// chip ID and running a caller-provided guard callback (e.g. selector/FANM/slot checks).
    pub fn try_write_ite_ec_xram_byte_guarded<F>(
        &self,
        address: u16,
        value: u8,
        chip_id: u16,
        guard: F,
    ) -> bool
    where
        F: FnOnce(&mut dyn DriverDeviceOps, IteChipInfo) -> bool,
    {
        let Ok((mut st, mut ops)) = self.open_device_guards() else {
            return false;
        };
        let Some(chip) = detect_ite_chip_locked(&mut *ops, &mut st) else {
            return false;
        };
        if chip.chip_id != chip_id {
            return false;
        }
        if !guard(&mut *ops, chip) {
            return false;
        }
        let hi = (address >> 8) as u8;
        let lo = (address & 0xFF) as u8;
        write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2E, 0x11)
            && write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2F, hi)
            && write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2E, 0x10)
            && write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2F, lo)
            && write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2E, 0x12)
            && write_super_io_byte(&mut *ops, chip.index_port, chip.data_port, 0x2F, value)
    }

    /// Explicit shutdown closing the device handle first and stopping the service
    /// **only** if `DriverServiceOwnership::PreySenseOwned`.
    pub fn shutdown(&self) -> Result<(), String> {
        let mut st = try_driver_lock(&self.state)?;
        if st.shutdown_complete {
            return Ok(());
        }
        if !st.disposed {
            let mut ops = try_driver_lock(&self.ops)?;
            st.initialized = false;
            st.cached_mchbar = None;
            st.cached_ite = None;
            // Close before stopping the driver. A failed stop remains retryable,
            // but a subsequent read must not reopen the device.
            ops.close_device();
            st.disposed = true;
        }

        if let Some(svc) = &self.service {
            svc.shutdown()?;
        } else if st.ownership == DriverServiceOwnership::PreySenseOwned {
            try_driver_lock(&self.ops)?.try_stop_service(&self.service_name)?;
        }
        st.shutdown_complete = true;
        Ok(())
    }
}

impl Drop for DriverBackend {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

impl PhysicalMemoryByteAccess for DriverBackend {
    fn read_physical_byte(&self, physical_address: u64) -> Option<u8> {
        let (_st, mut ops) = self.open_device_guards().ok()?;
        let mut out = [0u8; 1];
        match ops.device_io_control(IOCTL_PHYS_READ, &physical_address.to_le_bytes(), &mut out) {
            Ok(1) => Some(out[0]),
            _ => None,
        }
    }

    fn write_physical_byte(&self, physical_address: u64, value: u8) -> bool {
        let Ok((_st, mut ops)) = self.open_device_guards() else {
            return false;
        };
        let mut in_buf = [0u8; 9];
        in_buf[..8].copy_from_slice(&physical_address.to_le_bytes());
        in_buf[8] = value;
        ops.device_io_control(IOCTL_PHYS_WRITE, &in_buf, &mut [])
            .is_ok()
    }
}

impl CpuDriverBackend for DriverBackend {
    fn is_initialized(&self) -> bool {
        self.open_device_guards().is_ok()
    }

    fn read_msr(&self, msr: u32) -> Option<u64> {
        let (_st, mut ops) = self.cpu_device_guards()?;
        let mut out = [0u8; 8];
        match ops.device_io_control(IOCTL_MSR_READ, &msr.to_le_bytes(), &mut out) {
            Ok(8) => Some(u64::from_le_bytes(out)),
            _ => None,
        }
    }

    fn write_msr(&self, msr: u32, value: u64) -> bool {
        if is_msr_restricted(msr) {
            return false;
        }
        let Some((_st, mut ops)) = self.cpu_device_guards() else {
            return false;
        };
        let mut in_buf = [0u8; 12];
        in_buf[..4].copy_from_slice(&msr.to_le_bytes());
        in_buf[4..12].copy_from_slice(&value.to_le_bytes());
        ops.device_io_control(IOCTL_MSR_WRITE, &in_buf, &mut [])
            .is_ok()
    }

    fn read_physical_dword(&self, physical_address: u64) -> Option<u32> {
        let (_st, mut ops) = self.cpu_device_guards()?;
        let mut out = [0u8; 4];
        match ops.device_io_control(IOCTL_PHYS_READ, &physical_address.to_le_bytes(), &mut out) {
            Ok(4) => Some(u32::from_le_bytes(out)),
            _ => None,
        }
    }

    fn write_physical_dword(&self, physical_address: u64, value: u32) -> bool {
        let Some((_st, mut ops)) = self.cpu_device_guards() else {
            return false;
        };
        let mut in_buf = [0u8; 12];
        in_buf[..8].copy_from_slice(&physical_address.to_le_bytes());
        in_buf[8..12].copy_from_slice(&value.to_le_bytes());
        ops.device_io_control(IOCTL_PHYS_WRITE, &in_buf, &mut [])
            .is_ok()
    }

    fn try_read_mchbar(&self) -> Option<u64> {
        let mut st = try_driver_lock(&self.state).ok()?;
        if st.disposed || !st.initialized {
            return None;
        }
        if let Some(cached) = st.cached_mchbar
            && cached != 0
        {
            return Some(cached);
        }
        let mut ops = try_driver_lock(&self.ops).ok()?;
        if !ops.is_open() {
            return None;
        }
        let id = read_pci_config_locked(&mut *ops, 0x00)?;
        let low = read_pci_config_locked(&mut *ops, 0x48)?;
        let high = read_pci_config_locked(&mut *ops, 0x4C)?;
        let address = mchbar::try_decode_base(id, low, high)?;
        st.cached_mchbar = Some(address);
        Some(address)
    }
}

fn read_pci_config_locked(ops: &mut dyn DriverDeviceOps, offset: u8) -> Option<u32> {
    let packed = (offset as u64) << 32;
    let mut out = [0u8; 4];
    match ops.device_io_control(IOCTL_PCI_CONFIG_READ, &packed.to_le_bytes(), &mut out) {
        Ok(4) => Some(u32::from_le_bytes(out)),
        _ => None,
    }
}

fn read_io_port_byte_locked(ops: &mut dyn DriverDeviceOps, port: u16) -> Option<u8> {
    let mut out = [0u8; 1];
    match ops.device_io_control(IOCTL_PORT_READ, &port.to_le_bytes(), &mut out) {
        Ok(1) => Some(out[0]),
        _ => None,
    }
}

fn write_io_port_byte_locked(ops: &mut dyn DriverDeviceOps, port: u16, value: u8) -> bool {
    let mut in_buf = [0u8; 5];
    in_buf[..2].copy_from_slice(&port.to_le_bytes());
    in_buf[4] = value;
    ops.device_io_control(IOCTL_PORT_WRITE, &in_buf, &mut [])
        .is_ok()
}

fn try_read_super_io_byte(
    ops: &mut dyn DriverDeviceOps,
    index_port: u16,
    data_port: u16,
    index: u8,
) -> Option<u8> {
    if !write_io_port_byte_locked(ops, index_port, index) {
        return None;
    }
    read_io_port_byte_locked(ops, data_port)
}

fn write_super_io_byte(
    ops: &mut dyn DriverDeviceOps,
    index_port: u16,
    data_port: u16,
    index: u8,
    value: u8,
) -> bool {
    write_io_port_byte_locked(ops, index_port, index)
        && write_io_port_byte_locked(ops, data_port, value)
}

fn probe_ite_pair(ops: &mut dyn DriverDeviceOps, index_port: u16, data_port: u16) -> Option<u16> {
    let id_high = try_read_super_io_byte(ops, index_port, data_port, 0x20)?;
    let id_low = try_read_super_io_byte(ops, index_port, data_port, 0x21)?;
    let id = ((id_high as u16) << 8) | (id_low as u16);
    if id != 0x0000 && id != 0xFFFF && matches!(id_high, 0x55 | 0x85 | 0x89 | 0x82) {
        Some(id)
    } else {
        None
    }
}

fn detect_ite_chip_locked(
    ops: &mut dyn DriverDeviceOps,
    st: &mut BackendState,
) -> Option<IteChipInfo> {
    if let Some(chip_id) = probe_ite_pair(ops, 0x2E, 0x2F) {
        let info = IteChipInfo {
            chip_id,
            index_port: 0x2E,
            data_port: 0x2F,
        };
        st.cached_ite = Some(info);
        return Some(info);
    }
    if let Some(chip_id) = probe_ite_pair(ops, 0x4E, 0x4F) {
        let info = IteChipInfo {
            chip_id,
            index_port: 0x4E,
            data_port: 0x4F,
        };
        st.cached_ite = Some(info);
        return Some(info);
    }
    None
}

fn get_or_detect_ite_chip_locked(
    ops: &mut dyn DriverDeviceOps,
    st: &mut BackendState,
) -> Option<IteChipInfo> {
    if let Some(info) = st.cached_ite {
        return Some(info);
    }
    detect_ite_chip_locked(ops, st)
}

pub(crate) fn read_ite_xram_byte_fast_locked(
    ops: &mut dyn DriverDeviceOps,
    chip: IteChipInfo,
    xram_address: u16,
) -> Option<u8> {
    let hi = (xram_address >> 8) as u8;
    let lo = (xram_address & 0xFF) as u8;
    if write_super_io_byte(ops, chip.index_port, chip.data_port, 0x2E, 0x11)
        && write_super_io_byte(ops, chip.index_port, chip.data_port, 0x2F, hi)
        && write_super_io_byte(ops, chip.index_port, chip.data_port, 0x2E, 0x10)
        && write_super_io_byte(ops, chip.index_port, chip.data_port, 0x2F, lo)
        && write_super_io_byte(ops, chip.index_port, chip.data_port, 0x2E, 0x12)
    {
        try_read_super_io_byte(ops, chip.index_port, chip.data_port, 0x2F)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_ops(ops: FakeDriverDeviceOps) -> Arc<Mutex<FakeDriverDeviceOps>> {
        Arc::new(Mutex::new(ops))
    }

    #[test]
    fn ioctl_constants_match_verified_driver_abi() {
        assert_eq!(IOCTL_PORT_READ, 0x8000_6430);
        assert_eq!(IOCTL_PORT_WRITE, 0x8000_6434);
        assert_eq!(IOCTL_MSR_READ, 0x8000_6448);
        assert_eq!(IOCTL_MSR_WRITE, 0x8000_644C);
        assert_eq!(IOCTL_PHYS_READ, 0x8000_6498);
        assert_eq!(IOCTL_PHYS_WRITE, 0x8000_649C);
        assert_eq!(IOCTL_PCI_CONFIG_READ, 0x8000_64A0);
    }

    #[test]
    fn normalizes_service_and_device_names_and_rejects_invalid() {
        assert_eq!(
            normalize_service_and_device_name("PreySenseDriver").unwrap(),
            ("PreySenseDriver".into(), r"\\.\PreySenseDriver".into())
        );
        assert_eq!(
            normalize_service_and_device_name(r"\\.\CustomDriver").unwrap(),
            ("CustomDriver".into(), r"\\.\CustomDriver".into())
        );
        assert!(normalize_service_and_device_name("   ").is_err());
        assert!(normalize_service_and_device_name(r"..\Evil").is_err());
        assert!(normalize_service_and_device_name(r"\\.\Bad\Name").is_err());
    }

    #[test]
    fn mchbar_discovery_places_offset_in_high_dword_and_rejects_unknown_bridges() {
        let mut fake = FakeDriverDeviceOps::new_running();
        fake.pci_registers.insert(0, 0x7D1C_8086);
        fake.pci_registers.insert(0x48u64 << 32, 0xFEDC_0001);
        fake.pci_registers.insert(0x4Cu64 << 32, 0);
        let ops = make_ops(fake);
        let backend = DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap();
        backend.initialize(false).unwrap();
        assert_eq!(backend.try_read_mchbar(), Some(0xFEDC_0000));

        let recorded = ops.lock().unwrap().recorded_ioctls.clone();
        assert_eq!(recorded.len(), 3);
        assert_eq!(recorded[0].code, IOCTL_PCI_CONFIG_READ);
        assert_eq!(
            u64::from_le_bytes(recorded[1].in_data.as_slice().try_into().unwrap()),
            0x48u64 << 32
        );
        assert_eq!(
            u64::from_le_bytes(recorded[2].in_data.as_slice().try_into().unwrap()),
            0x4Cu64 << 32
        );

        let mut unknown = FakeDriverDeviceOps::new_running();
        unknown.pci_registers.insert(0, 0x1234_8086);
        unknown.pci_registers.insert(0x48u64 << 32, 0xFEDC_0001);
        unknown.pci_registers.insert(0x4Cu64 << 32, 0);
        let u_backend = DriverBackend::new(DEFAULT_SERVICE_NAME, make_ops(unknown), None).unwrap();
        u_backend.initialize(false).unwrap();
        assert_eq!(u_backend.try_read_mchbar(), None);
    }

    #[test]
    fn msr_and_phys_wire_encoding_and_restricted_msr_guardrails() {
        let mut fake = FakeDriverDeviceOps::new_running();
        fake.msr_registers.insert(0x610, 0x0042_8460_00DF_82A8);
        fake.physical_dwords.insert(0xFE80_04BC, 0xFF2D_280F);
        let ops = make_ops(fake);
        let backend = DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap();

        assert_eq!(backend.read_msr(0x610), Some(0x0042_8460_00DF_82A8));
        assert!(backend.write_msr(0x610, 0x1122_3344_5566_7788));
        assert_eq!(
            ops.lock().unwrap().msr_registers.get(&0x610).copied(),
            Some(0x1122_3344_5566_7788)
        );

        let before_count = ops.lock().unwrap().recorded_ioctls.len();
        for blocked in [0x174, 0x175, 0x176, 0xC000_0080, 0xC000_0082, 0xC000_0084] {
            assert!(is_msr_restricted(blocked));
            assert!(!backend.write_msr(blocked, 0xDEAD_BEEF));
        }
        assert_eq!(ops.lock().unwrap().recorded_ioctls.len(), before_count);

        assert_eq!(backend.read_physical_dword(0xFE80_04BC), Some(0xFF2D_280F));
        assert!(backend.write_physical_dword(0xFE80_04BC, 0x0011_2233));
        assert_eq!(
            ops.lock()
                .unwrap()
                .physical_dwords
                .get(&0xFE80_04BC)
                .copied(),
            Some(0x0011_2233)
        );
    }

    #[test]
    fn external_attached_service_is_never_stopped_on_shutdown_or_drop() {
        let ops = make_ops(FakeDriverDeviceOps::new_running());
        {
            let backend = DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap();
            backend.initialize(false).unwrap();
            assert_eq!(
                backend.service_ownership(),
                DriverServiceOwnership::ExternalAttached
            );
        }
        let guard = ops.lock().unwrap();
        assert_eq!(guard.stop_service_call_count, 0);
        assert_eq!(guard.delete_service_call_count, 0);
        assert_eq!(guard.close_device_call_count, 1);
    }

    #[test]
    fn super_io_ec2i_reads_it5570_and_rejects_non_ite_chip() {
        let mut fake = FakeDriverDeviceOps::new_running();
        fake.enable_ite_super_io(0x5570, false);
        fake.ec_xram.insert(0x054E, 0x21);
        fake.ec_xram.insert(0x0811, 0x00);
        let backend = DriverBackend::new(DEFAULT_SERVICE_NAME, make_ops(fake), None).unwrap();
        backend.initialize(false).unwrap();

        assert_eq!(backend.try_read_ite_ec_xram_byte(0x054E).unwrap(), 0x21);
        assert!(
            backend.try_compare_write_ite_ec_xram_byte(0x0811, 0, 9, 0x5570, |_, c| {
                c.chip_id == 0x5570
            })
        );
        assert_eq!(backend.try_read_ite_ec_xram_byte(0x0811).unwrap(), 9);
        // Wrong chip ID rejected.
        assert!(!backend.try_compare_write_ite_ec_xram_byte(0x0811, 9, 4, 0x5571, |_, _| true));

        let mut non_ite = FakeDriverDeviceOps::new_running();
        non_ite.port_2e_regs.insert(0x20, 0x13);
        non_ite.port_2e_regs.insert(0x21, 0x67);
        non_ite.port_4e_regs.insert(0x20, 0xFF);
        non_ite.port_4e_regs.insert(0x21, 0xFF);
        let n_backend = DriverBackend::new(DEFAULT_SERVICE_NAME, make_ops(non_ite), None).unwrap();
        n_backend.initialize(false).unwrap();
        assert!(n_backend.try_read_ite_ec_chip_id().is_none());
        let mut buf = [0u8; 4];
        assert!(
            n_backend
                .try_read_ite_ec_xram_bytes(0x0800, &mut buf)
                .is_err()
        );
    }

    #[test]
    fn driver_contention_rejects_reads_writes_and_shutdown_then_recovers() {
        let mut fake = FakeDriverDeviceOps::new_running();
        fake.msr_registers.insert(0x610, 42);
        let ops = make_ops(fake);
        let backend = DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap();
        backend.initialize(false).unwrap();
        let busy = ops.lock().unwrap();
        assert_eq!(backend.read_msr(0x610), None);
        assert!(!backend.write_msr(0x610, 0));
        assert!(backend.shutdown().is_err());
        assert!(busy.recorded_ioctls.is_empty());
        drop(busy);

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _state = backend.state.lock().unwrap();
            let _ops = ops.lock().unwrap();
            panic!("simulated driver panic");
        }));
        assert_eq!(backend.read_msr(0x610), Some(42));
        backend.shutdown().unwrap();
        assert_eq!(try_driver_lock(&ops).unwrap().close_device_call_count, 1);
    }

    #[test]
    fn reentrant_ec_guard_cannot_compete_with_its_own_transaction() {
        let mut fake = FakeDriverDeviceOps::new_running();
        fake.enable_ite_super_io(0x5570, false);
        let ops = make_ops(fake);
        let backend = DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap();
        backend.initialize(false).unwrap();
        assert!(
            !backend.try_compare_write_ite_ec_xram_byte(0x811, 0, 9, 0x5570, |_, _| {
                assert!(backend.try_read_ite_ec_xram_byte(0x811).is_err());
                assert!(!backend.write_msr(0x610, 1));
                false
            })
        );
        assert!(ops.lock().unwrap().ec_xram.is_empty());
    }

    #[test]
    fn startup_race_never_grants_ownership_and_failed_shutdown_retries_only_stop() {
        let mut fake = FakeDriverDeviceOps::new_stopped();
        fake.external_start_race = true;
        let ops = make_ops(fake);
        let backend = DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap();
        backend.initialize(true).unwrap();
        assert_eq!(
            backend.service_ownership(),
            DriverServiceOwnership::ExternalAttached
        );
        drop(backend);
        assert_eq!(ops.lock().unwrap().stop_service_call_count, 0);

        let ops = make_ops(FakeDriverDeviceOps::new_stopped());
        let backend = DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap();
        backend.initialize(true).unwrap();
        ops.lock().unwrap().stop_service_error = Some("SCM error".into());
        assert!(backend.shutdown().is_err());
        assert!(!backend.write_msr(0x610, 1));
        ops.lock().unwrap().stop_service_error = None;
        backend.shutdown().unwrap();
        drop(backend);
        let state = ops.lock().unwrap();
        assert_eq!(state.close_device_call_count, 1);
        assert_eq!(state.stop_service_call_count, 2);
    }

    #[test]
    fn shutdown_closes_device_and_blocks_subsequent_calls() {
        let ops = make_ops(FakeDriverDeviceOps::new_running());
        let backend = DriverBackend::new(DEFAULT_SERVICE_NAME, ops.clone(), None).unwrap();
        backend.initialize(false).unwrap();
        assert!(backend.is_initialized());
        backend.shutdown().unwrap();
        assert!(!backend.is_initialized());
        assert_eq!(ops.lock().unwrap().close_device_call_count, 1);
        assert_eq!(backend.read_msr(0x610), None);
        assert!(!backend.write_msr(0x610, 1));
        assert_eq!(backend.read_physical_dword(0xFE80_04BC), None);
        assert!(!backend.write_physical_dword(0xFE80_04BC, 1));
    }
}
