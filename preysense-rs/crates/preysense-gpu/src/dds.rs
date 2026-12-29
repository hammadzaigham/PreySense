//! Scoped per-operation NVIDIA Advanced Optimus (DDS / NvCplApi) sessions,
//! GPU display-policy serialization gate, and pure BIOS MUX + DDS capability evaluator.
//!
//! Ported from `PreySense.Core/Gpu/NvidiaDdsService.cs`, `GpuModeCapabilities.cs`,
//! and `PreySense.Core/Services/GpuDisplayPolicyGate.cs`.

use std::ffi::c_void;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use preysense_contracts::{RuntimeCapabilityDescriptor, RuntimeCapabilityState};

use crate::power_gate::{SafeLibrary, guard_ffi_call, native_nvidia_awake};

const INFO_TYPE_DDS_STATUS: u32 = 0x17;
const SETTING_ID_DDS_STATE: u32 = 0x332;
const SETTING_ID_BLOCKING_APPS: u32 = 0x333;
const COMMAND_COMMIT: u32 = 0x10000;

/// User-selectable NVIDIA Advanced Optimus display modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DdsDisplayMode {
    Optimus = 0,
    Automatic = 1,
    NvidiaGpuOnly = 2,
}

/// Active display routing MUX reported by `NvCplApiGetInfo(0x17)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum DdsActiveMux {
    #[default]
    Unknown = 0,
    Optimus = 1,
    Dgpu = 2,
}

/// Status snapshot returned by NVIDIA Advanced Optimus (`NvCplApiGetInfo(0x17)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DdsStatus {
    pub is_supported: bool,
    pub is_automatic: bool,
    pub active_mux: DdsActiveMux,
    pub kmd_response: u32,
    pub sr_type: u32,
}

impl DdsStatus {
    pub const fn has_known_selection(&self) -> bool {
        self.is_supported
            && (self.is_automatic
                || matches!(self.active_mux, DdsActiveMux::Optimus | DdsActiveMux::Dgpu))
    }

    pub const fn selects(&self, mode: DdsDisplayMode) -> bool {
        if !self.is_supported {
            return false;
        }
        match mode {
            DdsDisplayMode::Automatic => self.is_automatic,
            DdsDisplayMode::Optimus => {
                !self.is_automatic && matches!(self.active_mux, DdsActiveMux::Optimus)
            }
            DdsDisplayMode::NvidiaGpuOnly => {
                !self.is_automatic && matches!(self.active_mux, DdsActiveMux::Dgpu)
            }
        }
    }

    pub const fn matches(&self, mode: DdsDisplayMode) -> bool {
        self.kmd_response == 0
            && !matches!(self.active_mux, DdsActiveMux::Unknown)
            && self.selects(mode)
    }
}

/// Availability state for a user-facing GPU mode control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum GpuModeAvailability {
    Pending = 0,
    Supported = 1,
    Unavailable = 2,
    Unsupported = 3,
}

/// Per-mode availability and tooltip explanation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuModeState {
    pub availability: GpuModeAvailability,
    pub reason: Option<String>,
}

impl GpuModeState {
    pub fn supported() -> Self {
        Self {
            availability: GpuModeAvailability::Supported,
            reason: None,
        }
    }

    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            availability: GpuModeAvailability::Unavailable,
            reason: Some(reason.into()),
        }
    }

    pub fn unsupported(reason: impl Into<String>) -> Self {
        Self {
            availability: GpuModeAvailability::Unsupported,
            reason: Some(reason.into()),
        }
    }

    pub fn pending(reason: impl Into<String>) -> Self {
        Self {
            availability: GpuModeAvailability::Pending,
            reason: Some(reason.into()),
        }
    }

    pub const fn is_visible(&self) -> bool {
        true
    }

    pub const fn is_enabled(&self) -> bool {
        matches!(self.availability, GpuModeAvailability::Supported)
    }

    pub const fn runtime_state(&self) -> RuntimeCapabilityState {
        match self.availability {
            GpuModeAvailability::Supported => RuntimeCapabilityState::Available,
            GpuModeAvailability::Pending | GpuModeAvailability::Unavailable => {
                RuntimeCapabilityState::TemporarilyInaccessible
            }
            GpuModeAvailability::Unsupported => RuntimeCapabilityState::Unavailable,
        }
    }

    pub fn to_descriptor(&self, is_write_qualified: bool) -> RuntimeCapabilityDescriptor {
        match self.availability {
            GpuModeAvailability::Supported => {
                RuntimeCapabilityDescriptor::available(is_write_qualified, self.reason.clone())
            }
            GpuModeAvailability::Pending => RuntimeCapabilityDescriptor::temporarily_inaccessible(
                false,
                false,
                self.reason.clone(),
                true,
            ),
            GpuModeAvailability::Unavailable => {
                RuntimeCapabilityDescriptor::temporarily_inaccessible(
                    true,
                    is_write_qualified,
                    self.reason.clone(),
                    false,
                )
            }
            GpuModeAvailability::Unsupported => {
                RuntimeCapabilityDescriptor::unavailable(false, false, self.reason.clone())
            }
        }
    }

    pub fn from_runtime_descriptor(desc: &RuntimeCapabilityDescriptor) -> GpuModeAvailability {
        if desc.is_detecting {
            return GpuModeAvailability::Pending;
        }
        match desc.state {
            RuntimeCapabilityState::Available => GpuModeAvailability::Supported,
            RuntimeCapabilityState::TemporarilyInaccessible => GpuModeAvailability::Unavailable,
            RuntimeCapabilityState::Unavailable => GpuModeAvailability::Unsupported,
        }
    }
}

/// Aggregated capability snapshot separating BIOS MUX, DDS, and Windows device disabling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuModeCapabilities {
    pub is_pending: bool,
    pub is_bios_discrete_active: bool,
    pub is_bios_mux_supported: Option<bool>,
    pub is_dds_supported: Option<bool>,
    pub nvidia_display_disabled: Option<bool>,
    pub is_switch_in_progress: bool,
    pub dds_kmd_response: Option<u32>,
    pub auto: GpuModeState,
    pub igpu_only: GpuModeState,
    pub optimus: GpuModeState,
    pub advanced_optimus: GpuModeState,
    pub dgpu_only: GpuModeState,
}

impl GpuModeCapabilities {
    pub fn has_any_supported_mode(&self) -> bool {
        [
            &self.auto,
            &self.igpu_only,
            &self.optimus,
            &self.advanced_optimus,
            &self.dgpu_only,
        ]
        .iter()
        .any(|s| s.availability != GpuModeAvailability::Unsupported)
    }

    pub fn diagnostics_summary(&self) -> &'static str {
        if self.is_pending {
            return "Detecting GPU capabilities";
        }
        if self.is_bios_discrete_active {
            return "BIOS MUX (dGPU Only)";
        }
        if self.nvidia_display_disabled == Some(true) {
            return "iGPU Only (NVIDIA display adapter disabled)";
        }
        if self.is_dds_supported == Some(true) && self.is_bios_mux_supported == Some(true) {
            return "NVIDIA DDS + BIOS MUX";
        }
        if self.is_dds_supported == Some(true) {
            return "NVIDIA DDS (no BIOS MUX)";
        }
        if self.is_bios_mux_supported == Some(true) {
            return if self.is_dds_supported == Some(false) {
                "BIOS MUX only (no DDS)"
            } else {
                "BIOS MUX; DDS support unconfirmed"
            };
        }
        if self.is_dds_supported.is_none() || self.is_bios_mux_supported.is_none() {
            return "GPU MUX/DDS support unconfirmed";
        }
        "No switchable display MUX"
    }
}

/// Inputs for [`GpuModeCapabilityEvaluator::evaluate`].
#[derive(Debug, Clone, Copy, Default)]
pub struct GpuModeEvalInput {
    pub is_pending: bool,
    pub is_switch_in_progress: bool,
    pub is_bios_discrete_active: bool,
    pub is_bios_mux_supported: Option<bool>,
    pub is_dds_available: Option<bool>,
    pub dds_status: Option<DdsStatus>,
    pub was_dds_supported: Option<bool>,
    pub nvidia_display_disabled: Option<bool>,
    pub has_dds_blockers: bool,
    pub nvidia_adapter_present: bool,
    pub dds_initialization_may_recover: bool,
}

/// Pure evaluator mapping hardware/firmware signals to per-mode availability without waking dGPU.
#[derive(Debug, Default)]
pub struct GpuModeCapabilityEvaluator;

impl GpuModeCapabilityEvaluator {
    pub fn evaluate(input: GpuModeEvalInput) -> GpuModeCapabilities {
        let effective_dds = input.dds_status.map(|s| s.is_supported).or_else(|| {
            if input.is_dds_available == Some(false) {
                Some(false)
            } else {
                input.was_dds_supported
            }
        });
        let kmd_response = input.dds_status.map(|s| s.kmd_response);

        if input.is_pending {
            let p = GpuModeState::pending("Detecting GPU mode capabilities...");
            return GpuModeCapabilities {
                is_pending: true,
                is_bios_discrete_active: input.is_bios_discrete_active,
                is_bios_mux_supported: input.is_bios_mux_supported,
                is_dds_supported: effective_dds,
                nvidia_display_disabled: input.nvidia_display_disabled,
                is_switch_in_progress: input.is_switch_in_progress,
                dds_kmd_response: kmd_response,
                auto: p.clone(),
                igpu_only: if input.nvidia_display_disabled.is_some() {
                    p.clone()
                } else {
                    GpuModeState::unsupported(
                        "NVIDIA display adapter was not detected on this system.",
                    )
                },
                optimus: p.clone(),
                advanced_optimus: p.clone(),
                dgpu_only: p,
            };
        }

        if input.is_bios_discrete_active {
            let auto = if input.is_switch_in_progress {
                GpuModeState::unavailable("GPU mode switch in progress.")
            } else {
                GpuModeState::supported()
            };
            let mux_unavail = GpuModeState::unavailable(
                "Unavailable while dGPU Only (BIOS MUX) is active. Switch to Auto first.",
            );
            return GpuModeCapabilities {
                is_pending: false,
                is_bios_discrete_active: true,
                is_bios_mux_supported: Some(true),
                is_dds_supported: effective_dds,
                nvidia_display_disabled: input.nvidia_display_disabled,
                is_switch_in_progress: input.is_switch_in_progress,
                dds_kmd_response: kmd_response,
                auto,
                igpu_only: mux_unavail.clone(),
                optimus: mux_unavail.clone(),
                advanced_optimus: mux_unavail,
                dgpu_only: GpuModeState::supported(),
            };
        }

        if input.nvidia_display_disabled == Some(true) {
            let auto = if input.is_switch_in_progress {
                GpuModeState::unavailable("GPU mode switch in progress.")
            } else {
                GpuModeState::supported()
            };
            let igpu_unavail = GpuModeState::unavailable(
                "Unavailable while iGPU Only is active. Switch to Auto first.",
            );
            return GpuModeCapabilities {
                is_pending: false,
                is_bios_discrete_active: false,
                is_bios_mux_supported: input.is_bios_mux_supported,
                is_dds_supported: effective_dds,
                nvidia_display_disabled: Some(true),
                is_switch_in_progress: input.is_switch_in_progress,
                dds_kmd_response: kmd_response,
                auto: auto.clone(),
                igpu_only: auto,
                optimus: igpu_unavail.clone(),
                advanced_optimus: igpu_unavail.clone(),
                dgpu_only: if input.is_bios_mux_supported == Some(false) {
                    GpuModeState::unsupported(
                        "BIOS discrete GPU MUX is not supported on this hardware.",
                    )
                } else {
                    igpu_unavail
                },
            };
        }

        let dds_unavail_reason = if input.is_switch_in_progress {
            Some("GPU mode switch in progress.".to_string())
        } else if let Some(s) = input.dds_status
            && s.is_supported
            && !s.has_known_selection()
            && s.kmd_response != 0
        {
            Some(format!(
                "NVIDIA Advanced Optimus is temporarily unavailable (driver status {}).",
                s.kmd_response
            ))
        } else if input.dds_status.is_none() && input.was_dds_supported == Some(true) {
            Some("NVIDIA Advanced Optimus status is temporarily unavailable.".to_string())
        } else if input.has_dds_blockers {
            Some("Close apps using the GPU display before switching.".to_string())
        } else {
            None
        };

        let (optimus, advanced_optimus) = if effective_dds == Some(false) {
            let unsup = GpuModeState::unsupported(
                "NVIDIA Advanced Optimus (DDS) is not supported on this hardware.",
            );
            (unsup.clone(), unsup)
        } else if let Some(reason) = &dds_unavail_reason {
            let u = GpuModeState::unavailable(reason.clone());
            (u.clone(), u)
        } else {
            (GpuModeState::supported(), GpuModeState::supported())
        };

        let igpu_only = if input.is_switch_in_progress {
            GpuModeState::unavailable("GPU mode switch in progress.")
        } else if input.nvidia_display_disabled.is_none() && !input.nvidia_adapter_present {
            GpuModeState::unsupported("Windows did not confirm a single NVIDIA display adapter.")
        } else if input.was_dds_supported != Some(true)
            && (input
                .dds_status
                .is_some_and(|s| !s.is_supported && s.kmd_response == 0)
                || (input.dds_status.is_none()
                    && input.is_dds_available == Some(false)
                    && !input.dds_initialization_may_recover))
        {
            GpuModeState::unsupported(
                "iGPU Only switching requires NVIDIA Advanced Optimus (DDS) support.",
            )
        } else if input
            .dds_status
            .is_some_and(|s| s.selects(DdsDisplayMode::NvidiaGpuOnly))
        {
            GpuModeState::unavailable(
                "Unavailable while dGPU mode is active. Switch to Auto or Optimus first.",
            )
        } else {
            GpuModeState::supported()
        };

        let dgpu_only = if input.is_bios_mux_supported == Some(false) {
            GpuModeState::unsupported("BIOS discrete GPU MUX is not supported on this hardware.")
        } else if input.is_switch_in_progress {
            GpuModeState::unavailable("GPU mode switch in progress.")
        } else {
            GpuModeState::supported()
        };

        let auto = if effective_dds == Some(false) && input.is_bios_mux_supported == Some(false) {
            GpuModeState::unsupported("Switchable GPU modes are not supported on this hardware.")
        } else if input.is_switch_in_progress {
            GpuModeState::unavailable("GPU mode switch in progress.")
        } else if effective_dds == Some(true)
            && input.is_bios_mux_supported != Some(true)
            && let Some(reason) = dds_unavail_reason
        {
            GpuModeState::unavailable(reason)
        } else {
            GpuModeState::supported()
        };

        GpuModeCapabilities {
            is_pending: false,
            is_bios_discrete_active: false,
            is_bios_mux_supported: input.is_bios_mux_supported,
            is_dds_supported: effective_dds,
            nvidia_display_disabled: input.nvidia_display_disabled,
            is_switch_in_progress: input.is_switch_in_progress,
            dds_kmd_response: kmd_response,
            auto,
            igpu_only,
            optimus,
            advanced_optimus,
            dgpu_only,
        }
    }
}

/// Serializes read-only DDS display-policy discovery and actual display-mode switches.
/// Lock order when combined with hardware operation gates: `GpuDisplayPolicyGate` (outer).
#[derive(Debug, Default)]
pub struct GpuDisplayPolicyGate {
    gate: Mutex<()>,
}

impl GpuDisplayPolicyGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enter(&self) -> Option<MutexGuard<'_, ()>> {
        preysense_platform::try_lock_unpoisoned(&self.gate)
    }
}

/// Describes `NvCplApiGetInfo(0x17)` status read failure codes (8.17.15.5527 mapping).
pub const fn describe_status_read_failure(result: i32) -> &'static str {
    match result {
        1 => "general NVIDIA API failure",
        3 => "NVIDIA API not initialized",
        7 => "not implemented in NVIDIA API",
        8 => "invalid argument in NVIDIA API",
        9 => "access denied in NVIDIA API",
        _ => "unclassified NVIDIA API failure",
    }
}

/// Resolves the installed `nvcpl.dll` path across NVIDIA App, Control Panel, and System32.
pub fn resolve_nvcpl_path() -> Option<PathBuf> {
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let sys = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32"));
    let mut candidates = Vec::with_capacity(3);
    if let Some(p) = pf {
        candidates.push(
            p.join("NVIDIA Corporation")
                .join("NVIDIA App")
                .join("NvCpl")
                .join("nvcpl.dll"),
        );
        candidates.push(
            p.join("NVIDIA Corporation")
                .join("Control Panel Client")
                .join("nvcpl.dll"),
        );
    }
    if let Some(s) = sys {
        candidates.push(s.join("nvcpl.dll"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Outcome returned by [`NvidiaDdsService::switch_mode`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DdsSwitchResult {
    pub success: bool,
    pub message: String,
    pub status: Option<DdsStatus>,
    pub blocked: bool,
}

/// Scoped per-operation NvCplApi session backend.
pub trait NvCplSession: Send {
    fn get_status(&mut self) -> Result<DdsStatus, i32>;
    fn has_blocking_apps(&mut self) -> bool;
    fn try_has_blocking_apps(&mut self) -> Result<bool, (i32, u32)> {
        Ok(self.has_blocking_apps())
    }
    fn set_mode(&mut self, mode: DdsDisplayMode) -> Result<(), (i32, u32)>;
    fn commit(&mut self) -> Result<(), i32>;
    fn close(&mut self);
}

/// Factory opening a fresh scoped NvCplApi session per operation (closed immediately after).
pub trait NvCplBackend: Send + Sync + fmt::Debug {
    /// Passive session: refuses to open unless the dGPU is already in D0.
    fn open_session(&self) -> Result<Box<dyn NvCplSession>, String>;
    /// User-initiated display switch session, which may wake the dGPU like
    /// `NvidiaDdsService.cs` (no D0 precondition).
    fn open_session_for_switch(&self) -> Result<Box<dyn NvCplSession>, String> {
        self.open_session()
    }
}

/// Production Windows `nvcpl.dll` session backend with hardened absolute path loading.
#[derive(Debug, Default)]
pub struct Win32NvCplBackend;

struct Win32NvCplSession {
    _lib: SafeLibrary,
    closed: bool,
    allow_wake: bool,
    fn_close: unsafe extern "C" fn() -> i32,
    fn_get_info: unsafe extern "C" fn(u32, u32, *mut u8, *mut u64) -> i32,
    fn_get_setting: unsafe extern "C" fn(u32, *mut u32, u32, *mut u8, u64) -> i32,
    fn_set_setting: unsafe extern "C" fn(u32, *mut u32, u32, *const u8, u64) -> i32,
    fn_execute: unsafe extern "C" fn(u32, u32, i32) -> i32,
}

impl Win32NvCplSession {
    fn usable(&self) -> bool {
        !self.closed && (self.allow_wake || native_nvidia_awake())
    }
}

impl NvCplSession for Win32NvCplSession {
    fn get_status(&mut self) -> Result<DdsStatus, i32> {
        if !self.usable() {
            return Err(-1);
        }
        let mut buf = [0u8; 16];
        let mut size = buf.len() as u64;
        // SAFETY: Valid NvCplApiGetInfo export, zeroed 16-byte NativeDdsStatusInfo buffer.
        let ret = guard_ffi_call(-1, || unsafe {
            (self.fn_get_info)(INFO_TYPE_DDS_STATUS, 0, buf.as_mut_ptr(), &mut size)
        });
        if ret != 0 {
            return Err(ret);
        }
        if size != buf.len() as u64 {
            return Err(-1);
        }
        let is_supported = buf[0] != 0;
        let is_automatic = buf[1] != 0;
        let mux_raw = u32::from_le_bytes(buf[4..8].try_into().unwrap());
        let kmd_response = u32::from_le_bytes(buf[8..12].try_into().unwrap());
        let sr_type = u32::from_le_bytes(buf[12..16].try_into().unwrap());
        let active_mux = match mux_raw {
            1 => DdsActiveMux::Optimus,
            2 => DdsActiveMux::Dgpu,
            _ => DdsActiveMux::Unknown,
        };
        Ok(DdsStatus {
            is_supported,
            is_automatic,
            active_mux,
            kmd_response,
            sr_type,
        })
    }

    fn has_blocking_apps(&mut self) -> bool {
        self.try_has_blocking_apps().unwrap_or(false)
    }

    fn try_has_blocking_apps(&mut self) -> Result<bool, (i32, u32)> {
        if !self.usable() {
            return Err((-1, u32::MAX));
        }
        let mut buf = [0u8; 4];
        let mut status = 0u32;
        // SAFETY: Valid NvCplApiGetSetting export and 4-byte writable buffer.
        let ret = guard_ffi_call(-1, || unsafe {
            (self.fn_get_setting)(
                1,
                &mut status,
                SETTING_ID_BLOCKING_APPS,
                buf.as_mut_ptr(),
                1,
            )
        });
        if ret != 0 || status != 0 {
            return Err((ret, status));
        }
        Ok(buf[0] != 0)
    }

    fn set_mode(&mut self, mode: DdsDisplayMode) -> Result<(), (i32, u32)> {
        if !self.usable() {
            return Err((-1, u32::MAX));
        }
        let is_auto = matches!(mode, DdsDisplayMode::Automatic);
        let mux_state: i32 = match mode {
            DdsDisplayMode::NvidiaGpuOnly => 2,
            DdsDisplayMode::Optimus | DdsDisplayMode::Automatic => 1,
        };
        let mut buf = [0u8; 16];
        buf[0] = 1; // Version / Enabled
        buf[1] = u8::from(is_auto);
        buf[4..8].copy_from_slice(&mux_state.to_le_bytes());

        let mut status = 0u32;
        // SAFETY: Valid NvCplApiSetSetting export and 16-byte initialized DDS state buffer.
        let ret = guard_ffi_call(-1, || unsafe {
            (self.fn_set_setting)(
                1,
                &mut status,
                SETTING_ID_DDS_STATE,
                buf.as_ptr(),
                buf.len() as u64,
            )
        });
        if ret == 0 && status == 0 {
            Ok(())
        } else {
            Err((ret, status))
        }
    }

    fn commit(&mut self) -> Result<(), i32> {
        if !self.usable() {
            return Err(-1);
        }
        // SAFETY: Valid NvCplApiExecute export invoking NVCPL_COMMAND_COMMIT.
        let ret = guard_ffi_call(-1, || unsafe { (self.fn_execute)(COMMAND_COMMIT, 0, -1) });
        if ret == 0 { Ok(()) } else { Err(ret) }
    }

    fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            // SAFETY: Valid NvCplApiClose export called at most once before FreeLibrary.
            let _ = guard_ffi_call(-1, || unsafe { (self.fn_close)() });
        }
    }
}

impl Drop for Win32NvCplSession {
    fn drop(&mut self) {
        self.close();
    }
}

impl NvCplBackend for Win32NvCplBackend {
    fn open_session(&self) -> Result<Box<dyn NvCplSession>, String> {
        Self::open(false)
    }

    fn open_session_for_switch(&self) -> Result<Box<dyn NvCplSession>, String> {
        Self::open(true)
    }
}

impl Win32NvCplBackend {
    fn open(allow_wake: bool) -> Result<Box<dyn NvCplSession>, String> {
        let awake = || allow_wake || native_nvidia_awake();
        let dll_path =
            resolve_nvcpl_path().ok_or_else(|| "nvcpl.dll could not be found.".to_string())?;
        let path_str = dll_path.to_string_lossy();
        if !awake() {
            return Err("NVIDIA D0 state unconfirmed.".into());
        }
        let lib = SafeLibrary::load_absolute_validated(&path_str, true)?;

        let p_init = lib
            .get_proc_address("NvCplApiInit")
            .ok_or_else(|| "NvCplApiInit export missing.".to_string())?;
        let p_close = lib
            .get_proc_address("NvCplApiClose")
            .ok_or_else(|| "NvCplApiClose export missing.".to_string())?;
        let p_get_info = lib
            .get_proc_address("NvCplApiGetInfo")
            .ok_or_else(|| "NvCplApiGetInfo export missing.".to_string())?;
        let p_get_setting = lib
            .get_proc_address("NvCplApiGetSetting")
            .ok_or_else(|| "NvCplApiGetSetting export missing.".to_string())?;
        let p_set_setting = lib
            .get_proc_address("NvCplApiSetSetting")
            .ok_or_else(|| "NvCplApiSetSetting export missing.".to_string())?;
        let p_execute = lib
            .get_proc_address("NvCplApiExecute")
            .ok_or_else(|| "NvCplApiExecute export missing.".to_string())?;

        // SAFETY: Validated C exports from NVIDIA's installed `nvcpl.dll`.
        let (fn_init, fn_close, fn_get_info, fn_get_setting, fn_set_setting, fn_execute) = unsafe {
            (
                std::mem::transmute::<*const c_void, unsafe extern "C" fn() -> i32>(p_init),
                std::mem::transmute::<*const c_void, unsafe extern "C" fn() -> i32>(p_close),
                std::mem::transmute::<
                    *const c_void,
                    unsafe extern "C" fn(u32, u32, *mut u8, *mut u64) -> i32,
                >(p_get_info),
                std::mem::transmute::<
                    *const c_void,
                    unsafe extern "C" fn(u32, *mut u32, u32, *mut u8, u64) -> i32,
                >(p_get_setting),
                std::mem::transmute::<
                    *const c_void,
                    unsafe extern "C" fn(u32, *mut u32, u32, *const u8, u64) -> i32,
                >(p_set_setting),
                std::mem::transmute::<*const c_void, unsafe extern "C" fn(u32, u32, i32) -> i32>(
                    p_execute,
                ),
            )
        };

        if !awake() {
            return Err("NVIDIA D0 state unconfirmed.".into());
        }
        let init_rc = guard_ffi_call(-1, || {
            // SAFETY: Valid `NvCplApiInit` export resolved from validated `nvcpl.dll`.
            unsafe { fn_init() }
        });
        if init_rc != 0 {
            // Match NvidiaDdsService.cs: never call NvCplApiClose when NvCplApiInit failed.
            return Err(format!("NvCplApiInit returned {init_rc}."));
        }

        Ok(Box::new(Win32NvCplSession {
            _lib: lib,
            closed: false,
            allow_wake,
            fn_close,
            fn_get_info,
            fn_get_setting,
            fn_set_setting,
            fn_execute,
        }))
    }
}

/// Scoped per-operation DDS service: never leaves an `nvcpl.dll` session open between calls.
pub struct NvidiaDdsService<B: NvCplBackend = Win32NvCplBackend> {
    backend: B,
    policy_gate: GpuDisplayPolicyGate,
}

impl<B: NvCplBackend> fmt::Debug for NvidiaDdsService<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NvidiaDdsService")
            .field("backend", &self.backend)
            .finish()
    }
}

impl<B: NvCplBackend> NvidiaDdsService<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            policy_gate: GpuDisplayPolicyGate::new(),
        }
    }

    pub fn is_available(&self) -> bool {
        let Some(_guard) = self.policy_gate.enter() else {
            return false;
        };
        match self.backend.open_session() {
            Ok(mut session) => {
                session.close();
                true
            }
            Err(_) => false,
        }
    }

    pub fn get_status(&self) -> (bool, Option<DdsStatus>) {
        let Some(_guard) = self.policy_gate.enter() else {
            return (false, None);
        };
        let Ok(mut session) = self.backend.open_session() else {
            return (false, None);
        };
        let status = session.get_status().ok();
        session.close();
        (status.is_some(), status)
    }

    /// Reads DDS status for a user-initiated switch, which may wake the dGPU.
    pub fn get_status_for_switch(&self) -> Option<DdsStatus> {
        let _guard = self.policy_gate.enter()?;
        let mut session = self.backend.open_session_for_switch().ok()?;
        let status = session.get_status().ok();
        session.close();
        status
    }

    /// Advisory only (`NvidiaDdsService.HasBlockingApps`): an unanswered query is not a blocker.
    pub fn has_blocking_apps(&self) -> bool {
        let Some(_guard) = self.policy_gate.enter() else {
            return false;
        };
        let Ok(mut session) = self.backend.open_session() else {
            return false;
        };
        let blocked = session.has_blocking_apps();
        session.close();
        blocked
    }

    /// Performs blocker check, state staging, commit, and confirmation in ONE serialized session,
    /// closing and unloading `nvcpl.dll` immediately afterward (even on errors).
    pub fn switch_mode(
        &self,
        mode: DdsDisplayMode,
        confirmation_attempts: usize,
        delay: Duration,
    ) -> DdsSwitchResult {
        let Some(_guard) = self.policy_gate.enter() else {
            return DdsSwitchResult {
                success: false,
                message: "NVIDIA display operation already in flight.".into(),
                status: None,
                blocked: true,
            };
        };
        let mut session = match self.backend.open_session_for_switch() {
            Ok(s) => s,
            Err(e) => {
                return DdsSwitchResult {
                    success: false,
                    message: format!("NVIDIA DDS Service is unavailable: {e}"),
                    status: None,
                    blocked: false,
                };
            }
        };

        let result = (|| {
            // Advisory, as in `SetModeLocked`: a failed query never prevents the switch.
            let blocked_before = session.try_has_blocking_apps().unwrap_or(false);
            if let Err((set_ret, status_code)) = session.set_mode(mode) {
                let status = session.get_status().ok();
                return DdsSwitchResult {
                    success: false,
                    message: format!(
                        "Setting DDS state failed (Code {set_ret}, driver status 0x{status_code:X})."
                    ),
                    status,
                    blocked: blocked_before,
                };
            }
            if let Err(exec_ret) = session.commit() {
                let status = session.get_status().ok();
                return DdsSwitchResult {
                    success: false,
                    message: format!("Commit display mode failed (Code {exec_ret})."),
                    status,
                    blocked: blocked_before,
                };
            }
            if confirmation_attempts == 0 {
                return DdsSwitchResult {
                    success: true,
                    message: "NVIDIA accepted the display switch request.".to_string(),
                    status: None,
                    blocked: blocked_before,
                };
            }
            // Every attempt runs up to a bounded wall-clock ceiling so stalled post-commit reads
            // cannot hold `policy_gate` indefinitely.
            const MAX_CONFIRM_DURATION: std::time::Duration = std::time::Duration::from_secs(30);
            let confirm_start = std::time::Instant::now();
            let mut last_status = None;
            for attempt in 0..confirmation_attempts {
                last_status = session.get_status().ok();
                if last_status.is_some_and(|s| s.matches(mode)) {
                    return DdsSwitchResult {
                        success: true,
                        message: format!("GPU Display Mode set to {mode:?}."),
                        status: last_status,
                        blocked: false,
                    };
                }
                if confirm_start.elapsed() >= MAX_CONFIRM_DURATION {
                    break;
                }
                if attempt + 1 < confirmation_attempts && !delay.is_zero() {
                    std::thread::sleep(delay);
                }
            }
            let blocked_after = session.has_blocking_apps();
            DdsSwitchResult {
                success: false,
                message: "GPU mode change was not confirmed.".to_string(),
                status: last_status,
                blocked: blocked_after,
            }
        })();

        session.close();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[derive(Debug, Default)]
    struct FakeNvCplState {
        open_count: usize,
        close_count: usize,
        active_sessions: usize,
        max_concurrent_sessions: usize,
        events: Vec<String>,
        status: Option<DdsStatus>,
        blocking_apps: bool,
        fail_blocker_check: bool,
        fail_set: Option<(i32, u32)>,
        fail_commit: Option<i32>,
        /// Confirmation reads that still report "no status" after a commit.
        stale_reads: usize,
    }

    #[derive(Debug)]
    struct FakeNvCplBackend(Arc<Mutex<FakeNvCplState>>);

    struct FakeNvCplSession {
        state: Arc<Mutex<FakeNvCplState>>,
        closed: bool,
    }

    impl NvCplSession for FakeNvCplSession {
        fn get_status(&mut self) -> Result<DdsStatus, i32> {
            let mut st = self.state.lock().unwrap();
            st.events.push("get_status".into());
            if st.stale_reads > 0 {
                st.stale_reads -= 1;
                return Err(1);
            }
            st.status.ok_or(1)
        }
        fn has_blocking_apps(&mut self) -> bool {
            let mut st = self.state.lock().unwrap();
            st.events.push("blockers".into());
            st.blocking_apps
        }
        fn try_has_blocking_apps(&mut self) -> Result<bool, (i32, u32)> {
            if self.state.lock().unwrap().fail_blocker_check {
                return Err((-1, 1));
            }
            Ok(self.has_blocking_apps())
        }
        fn set_mode(&mut self, mode: DdsDisplayMode) -> Result<(), (i32, u32)> {
            let mut st = self.state.lock().unwrap();
            st.events.push(format!("set_mode({mode:?})"));
            if let Some(err) = st.fail_set {
                return Err(err);
            }
            st.status = Some(DdsStatus {
                is_supported: true,
                is_automatic: matches!(mode, DdsDisplayMode::Automatic),
                active_mux: match mode {
                    DdsDisplayMode::NvidiaGpuOnly => DdsActiveMux::Dgpu,
                    DdsDisplayMode::Optimus | DdsDisplayMode::Automatic => DdsActiveMux::Optimus,
                },
                kmd_response: 0,
                sr_type: 0,
            });
            Ok(())
        }
        fn commit(&mut self) -> Result<(), i32> {
            let mut st = self.state.lock().unwrap();
            st.events.push("commit".into());
            if let Some(rc) = st.fail_commit {
                return Err(rc);
            }
            Ok(())
        }
        fn close(&mut self) {
            if !self.closed {
                self.closed = true;
                let mut st = self.state.lock().unwrap();
                st.active_sessions = st.active_sessions.saturating_sub(1);
                st.close_count += 1;
                st.events.push("close".into());
            }
        }
    }

    impl Drop for FakeNvCplSession {
        fn drop(&mut self) {
            self.close();
        }
    }

    impl NvCplBackend for FakeNvCplBackend {
        fn open_session(&self) -> Result<Box<dyn NvCplSession>, String> {
            let mut st = self.0.lock().unwrap();
            st.open_count += 1;
            st.active_sessions += 1;
            st.max_concurrent_sessions = st.max_concurrent_sessions.max(st.active_sessions);
            st.events.push("open".into());
            Ok(Box::new(FakeNvCplSession {
                state: self.0.clone(),
                closed: false,
            }))
        }
    }

    #[test]
    fn failed_blocker_check_is_advisory_and_the_switch_proceeds() {
        let state = Arc::new(Mutex::new(FakeNvCplState {
            fail_blocker_check: true,
            ..Default::default()
        }));
        let svc = NvidiaDdsService::new(FakeNvCplBackend(state.clone()));
        let res = svc.switch_mode(DdsDisplayMode::Optimus, 1, Duration::ZERO);
        assert!(res.success);
        assert!(!res.blocked);
        assert_eq!(
            state.lock().unwrap().events,
            ["open", "set_mode(Optimus)", "commit", "get_status", "close"]
        );
    }

    #[test]
    fn confirmation_runs_every_attempt_until_the_driver_reports_the_target() {
        let state = Arc::new(Mutex::new(FakeNvCplState {
            stale_reads: 19,
            ..Default::default()
        }));
        let svc = NvidiaDdsService::new(FakeNvCplBackend(state.clone()));
        let res = svc.switch_mode(DdsDisplayMode::Optimus, 20, Duration::from_millis(1));
        assert!(res.success);
        let reads = state
            .lock()
            .unwrap()
            .events
            .iter()
            .filter(|e| *e == "get_status")
            .count();
        assert_eq!(reads, 20);
    }

    #[test]
    fn stalled_dds_session_prevents_competing_sessions() {
        let state = Arc::new(Mutex::new(FakeNvCplState::default()));
        let svc = NvidiaDdsService::new(FakeNvCplBackend(state.clone()));
        let guard = svc.policy_gate.enter().unwrap();
        assert!(!svc.is_available());
        assert_eq!(svc.get_status(), (false, None));
        assert!(
            !svc.switch_mode(DdsDisplayMode::Optimus, 1, Duration::ZERO)
                .success
        );
        assert_eq!(state.lock().unwrap().open_count, 0);
        drop(guard);
        assert!(svc.is_available());
    }

    #[test]
    fn dds_switch_mode_keeps_one_scoped_session_and_closes_immediately() {
        let state = Arc::new(Mutex::new(FakeNvCplState {
            status: Some(DdsStatus {
                is_supported: true,
                is_automatic: true,
                active_mux: DdsActiveMux::Optimus,
                kmd_response: 0,
                sr_type: 0,
            }),
            ..Default::default()
        }));
        let svc = NvidiaDdsService::new(FakeNvCplBackend(state.clone()));

        let res = svc.switch_mode(DdsDisplayMode::NvidiaGpuOnly, 3, Duration::ZERO);
        assert!(res.success);
        assert_eq!(res.status.unwrap().active_mux, DdsActiveMux::Dgpu);

        let st = state.lock().unwrap();
        assert_eq!(st.open_count, 1);
        assert_eq!(st.close_count, 1);
        assert_eq!(st.active_sessions, 0);
        assert_eq!(st.max_concurrent_sessions, 1);
        assert_eq!(
            st.events,
            vec![
                "open",
                "blockers",
                "set_mode(NvidiaGpuOnly)",
                "commit",
                "get_status",
                "close"
            ]
        );
    }

    #[test]
    fn dds_switch_mode_closes_session_on_set_and_commit_failure() {
        let state = Arc::new(Mutex::new(FakeNvCplState {
            fail_set: Some((9, 0x1234)),
            blocking_apps: true,
            ..Default::default()
        }));
        let svc = NvidiaDdsService::new(FakeNvCplBackend(state.clone()));
        let res = svc.switch_mode(DdsDisplayMode::Optimus, 2, Duration::ZERO);
        assert!(!res.success);
        assert!(res.blocked);
        let st = state.lock().unwrap();
        assert_eq!(st.open_count, 1);
        assert_eq!(st.close_count, 1);
        assert_eq!(st.active_sessions, 0);
    }

    #[test]
    fn dds_selection_vs_match_rejects_driver_error_or_unknown_mux() {
        let failed = DdsStatus {
            is_supported: true,
            is_automatic: false,
            active_mux: DdsActiveMux::Optimus,
            kmd_response: 9,
            sr_type: 0,
        };
        assert!(failed.selects(DdsDisplayMode::Optimus));
        assert!(!failed.matches(DdsDisplayMode::Optimus));

        let auto_unknown = DdsStatus {
            is_supported: true,
            is_automatic: true,
            active_mux: DdsActiveMux::Unknown,
            kmd_response: 0,
            sr_type: 0,
        };
        assert!(auto_unknown.selects(DdsDisplayMode::Automatic));
        assert!(!auto_unknown.matches(DdsDisplayMode::Automatic));
    }

    #[test]
    fn gpu_mode_capability_evaluator_covers_hybrid_mux_only_and_kmd_error() {
        let hybrid = GpuModeCapabilityEvaluator::evaluate(GpuModeEvalInput {
            is_bios_mux_supported: Some(true),
            is_dds_available: Some(true),
            dds_status: Some(DdsStatus {
                is_supported: true,
                is_automatic: true,
                active_mux: DdsActiveMux::Optimus,
                kmd_response: 0,
                sr_type: 0,
            }),
            was_dds_supported: Some(true),
            nvidia_display_disabled: Some(false),
            ..Default::default()
        });
        assert_eq!(hybrid.diagnostics_summary(), "NVIDIA DDS + BIOS MUX");
        assert_eq!(hybrid.auto.availability, GpuModeAvailability::Supported);
        assert_eq!(
            hybrid.dgpu_only.availability,
            GpuModeAvailability::Supported
        );

        let mux_only = GpuModeCapabilityEvaluator::evaluate(GpuModeEvalInput {
            is_bios_mux_supported: Some(true),
            is_dds_available: Some(true),
            dds_status: Some(DdsStatus {
                is_supported: false,
                is_automatic: false,
                active_mux: DdsActiveMux::Unknown,
                kmd_response: 0,
                sr_type: 0,
            }),
            nvidia_display_disabled: Some(false),
            ..Default::default()
        });
        assert_eq!(mux_only.diagnostics_summary(), "BIOS MUX only (no DDS)");
        assert_eq!(
            mux_only.optimus.availability,
            GpuModeAvailability::Unsupported
        );
        assert_eq!(
            mux_only.dgpu_only.availability,
            GpuModeAvailability::Supported
        );

        let kmd_err = GpuModeCapabilityEvaluator::evaluate(GpuModeEvalInput {
            is_bios_mux_supported: Some(true),
            is_dds_available: Some(true),
            dds_status: Some(DdsStatus {
                is_supported: true,
                is_automatic: false,
                active_mux: DdsActiveMux::Unknown,
                kmd_response: 9,
                sr_type: 0,
            }),
            was_dds_supported: Some(true),
            nvidia_display_disabled: Some(false),
            ..Default::default()
        });
        assert_eq!(
            kmd_err.optimus.availability,
            GpuModeAvailability::Unavailable
        );
        assert!(kmd_err.optimus.reason.unwrap().contains("driver status 9"));
    }

    #[test]
    fn igpu_only_is_unavailable_only_while_dds_selects_dgpu() {
        let eval = |is_automatic, active_mux| {
            GpuModeCapabilityEvaluator::evaluate(GpuModeEvalInput {
                is_bios_mux_supported: Some(true),
                is_dds_available: Some(true),
                dds_status: Some(DdsStatus {
                    is_supported: true,
                    is_automatic,
                    active_mux,
                    kmd_response: 0,
                    sr_type: 0,
                }),
                was_dds_supported: Some(true),
                nvidia_display_disabled: Some(false),
                nvidia_adapter_present: true,
                ..Default::default()
            })
        };
        let dgpu = eval(false, DdsActiveMux::Dgpu);
        assert_eq!(
            dgpu.igpu_only.availability,
            GpuModeAvailability::Unavailable
        );
        assert!(dgpu.igpu_only.reason.unwrap().contains("dGPU mode"));
        assert!(dgpu.optimus.is_enabled() && dgpu.auto.is_enabled());
        for (automatic, mux) in [
            (false, DdsActiveMux::Optimus),
            (true, DdsActiveMux::Dgpu),
            (true, DdsActiveMux::Optimus),
        ] {
            assert!(eval(automatic, mux).igpu_only.is_enabled());
        }
    }
}
