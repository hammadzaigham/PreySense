//! Raw RM ABI qualification (dynamic PE32+ x64 scanner), packet codec, channel,
//! recovery transitions & acknowledgements, runtime coordinator, and session wrapper.
//!
//! Ported from `PreySense.GpuPower/Runtime/*.cs` and
//! `PreySense.GpuPower/Runtime.Windows/WindowsRawRmSession.cs`.

use std::collections::HashMap;
use std::ffi::c_void;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::power_gate::{SafeLibrary, guard_ffi_call, native_nvidia_awake, sha256_upper_hex_fips};
use preysense_platform::try_lock_unpoisoned;

/// Raw RM packet size in bytes (`0x122D70`).
pub const RAW_RM_PACKET_SIZE: usize = 0x122D70;
/// Raw RM API ID (`0x07000046`).
pub const RAW_RM_API: u32 = 0x0700_0046;
/// Raw RM GET power-limit command (`0x2080A632`).
pub const RAW_RM_GET_COMMAND: u32 = 0x2080_A632;

/// Valid Raw RM power-limit selectors.
pub const SELECTOR_F7: u8 = 0xF7;
pub const SELECTOR_F8: u8 = 0xF8;
pub const SELECTOR_FE: u8 = 0xFE;

/// Dynamically resolved Raw RM ABI contract from `nvapi64_impl.dll`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawRmContract {
    pub transport_rva: u32,
    pub user_sha256: String,
    pub set_abi_qualified: bool,
    pub details: String,
}

/// Pure-Rust PE32+ (AMD64) dynamic scanner locating the unique Raw RM transport call target.
#[derive(Debug, Default)]
pub struct RawRmAbi;

impl RawRmAbi {
    const MOV_R8D_PACKET_SIZE: &[u8] = &[0x41, 0xB8, 0x70, 0x2D, 0x12, 0x00];
    const XOR_R9D: &[u8] = &[0x45, 0x33, 0xC9];
    const MOV_ECX_API_CALL: &[u8] = &[0xB9, 0x46, 0x00, 0x00, 0x07, 0xE8];

    pub fn qualify(file: &[u8]) -> Result<RawRmContract, String> {
        let hash = sha256_upper_hex_fips(file)?;
        let pe = parse_pe64(file)?;
        if pe.machine != 0x8664 {
            return Err("The raw RM ABI requires Windows x64.".to_string());
        }

        // Collect all x64 unwind function start RVAs from the exception directory (.pdata).
        let mut functions = std::collections::HashSet::new();
        if let Some((exc_rva, exc_size)) = pe.exception_dir
            && let Some(exc_bytes) = pe.rva_slice(file, exc_rva, exc_size)
        {
            for chunk in exc_bytes.as_chunks::<12>().0 {
                let start = u32::from_le_bytes(chunk[0..4].try_into().unwrap());
                functions.insert(start);
            }
        }

        let mut common: Option<u32> = None;
        for sec in &pe.sections {
            if (sec.characteristics & IMAGE_SCN_MEM_EXECUTE) == 0 {
                continue;
            }
            let raw_start = sec.pointer_to_raw_data as usize;
            if raw_start >= file.len() {
                continue;
            }
            let raw_len = (sec.size_of_raw_data as usize).min(file.len() - raw_start);
            if raw_len <= 32 {
                continue;
            }
            let code = &file[raw_start..raw_start + raw_len];
            let mut offset = 0usize;
            while offset + Self::MOV_ECX_API_CALL.len() + 4 <= code.len() {
                let Some(hit) = find_subslice(&code[offset..], Self::MOV_ECX_API_CALL) else {
                    break;
                };
                let call_site = offset + hit + 5; // points to 0xE8
                offset = call_site + 5;
                if call_site < 32 || call_site + 5 > code.len() {
                    continue;
                }
                let window = &code[call_site - 32..call_site];
                if find_subslice(window, Self::MOV_R8D_PACKET_SIZE).is_none()
                    || find_subslice(window, Self::XOR_R9D).is_none()
                {
                    continue;
                }
                let site_rva = sec.virtual_address as i64 + call_site as i64;
                let rel32 =
                    i32::from_le_bytes(code[call_site + 1..call_site + 5].try_into().unwrap());
                let target_i64 = site_rva + 5 + rel32 as i64;
                let Ok(target) = u32::try_from(target_i64) else {
                    continue;
                };
                if !functions.contains(&target) {
                    continue;
                }
                if let Some(existing) = common
                    && existing != target
                {
                    return Err("Raw transport is not a unique x64 function entry.".to_string());
                }
                common = Some(target);
            }
        }

        let transport_rva = common.ok_or_else(|| {
            "Could not locate raw RM transport call sites in nvapi64_impl.dll.".to_string()
        })?;
        Ok(RawRmContract {
            transport_rva,
            user_sha256: hash,
            set_abi_qualified: true,
            details: "Raw RM transport ABI resolved dynamically from PE call sites.".to_string(),
        })
    }
}

/// Resolves private PCF gate, acquire, and reference-count RVAs inside `nvapi64_impl.dll`.
pub fn resolve_pcf_entry_points(file: &[u8]) -> Option<(u32, u32, u32)> {
    const PREFIX: &[u8] = &[0x48, 0x83, 0xEC, 0x28, 0x85, 0xC9, 0x74];
    const GATE_PAT: &[Option<u8>] = &[
        Some(0x48),
        Some(0x83),
        Some(0xEC),
        Some(0x28),
        Some(0x85),
        Some(0xC9),
        Some(0x74),
        None,
        Some(0x83),
        Some(0xE9),
        Some(0x01),
        Some(0x74),
        None,
        Some(0x83),
        Some(0xF9),
        Some(0x01),
        Some(0x75),
        None,
        Some(0xF6),
        Some(0x05),
        None,
        None,
        None,
        None,
        Some(0x02),
        Some(0x75),
        None,
        Some(0xB9),
        Some(0x02),
        Some(0x00),
        Some(0x00),
        Some(0x00),
        Some(0xE8),
        None,
        None,
        None,
        None,
        Some(0x83),
        Some(0x3D),
        None,
        None,
        None,
        None,
        Some(0x01),
    ];

    let pe = parse_pe64(file).ok()?;
    let mut matches = 0usize;
    let mut resolved = (0u32, 0u32, 0u32);
    for sec in &pe.sections {
        if (sec.characteristics & IMAGE_SCN_MEM_EXECUTE) == 0 {
            continue;
        }
        let raw_start = sec.pointer_to_raw_data as usize;
        if raw_start >= file.len() {
            continue;
        }
        let raw_len = (sec.size_of_raw_data as usize).min(file.len() - raw_start);
        if raw_len < GATE_PAT.len() {
            continue;
        }
        let code = &file[raw_start..raw_start + raw_len];
        let mut pos = 0usize;
        while pos + GATE_PAT.len() <= code.len() {
            let Some(idx) = find_subslice(&code[pos..], PREFIX) else {
                break;
            };
            let cand = pos + idx;
            pos = cand + 1;
            if cand + GATE_PAT.len() > code.len() {
                break;
            }
            let ok = GATE_PAT
                .iter()
                .enumerate()
                .skip(PREFIX.len())
                .all(|(j, pat)| pat.is_none_or(|b| code[cand + j] == b));
            if !ok {
                continue;
            }
            matches += 1;
            let gate_rva = sec.virtual_address as i64 + cand as i64;
            let acq_rel = i32::from_le_bytes(code[cand + 33..cand + 37].try_into().unwrap()) as i64;
            let ref_rel = i32::from_le_bytes(code[cand + 39..cand + 43].try_into().unwrap()) as i64;
            if let (Ok(g), Ok(a), Ok(r)) = (
                u32::try_from(gate_rva),
                u32::try_from(gate_rva + 37 + acq_rel),
                u32::try_from(gate_rva + 44 + ref_rel),
            ) {
                resolved = (g, a, r);
            } else {
                return None;
            }
        }
    }
    (matches == 1).then_some(resolved)
}

const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;

struct PeSection {
    virtual_address: u32,
    virtual_size: u32,
    pointer_to_raw_data: u32,
    size_of_raw_data: u32,
    characteristics: u32,
}

struct Pe64Image {
    machine: u16,
    exception_dir: Option<(u32, u32)>,
    sections: Vec<PeSection>,
}

impl Pe64Image {
    fn rva_slice<'a>(&self, file: &'a [u8], rva: u32, size: u32) -> Option<&'a [u8]> {
        for sec in &self.sections {
            let span = sec.virtual_size.max(sec.size_of_raw_data);
            if rva >= sec.virtual_address && rva < sec.virtual_address.saturating_add(span) {
                let delta = (rva - sec.virtual_address) as usize;
                let file_off = (sec.pointer_to_raw_data as usize).checked_add(delta)?;
                let end = file_off.checked_add(size as usize)?;
                return file.get(file_off..end);
            }
        }
        None
    }
}

fn parse_pe64(file: &[u8]) -> Result<Pe64Image, String> {
    if file.len() < 0x40 || &file[0..2] != b"MZ" {
        return Err("Invalid MZ header.".to_string());
    }
    let pe_off = u32::from_le_bytes(file[0x3C..0x40].try_into().unwrap()) as usize;
    if pe_off + 24 > file.len() || &file[pe_off..pe_off + 4] != b"PE\0\0" {
        return Err("Invalid PE signature.".to_string());
    }
    let coff = pe_off + 4;
    let machine = u16::from_le_bytes(file[coff..coff + 2].try_into().unwrap());
    let num_sections = u16::from_le_bytes(file[coff + 2..coff + 4].try_into().unwrap()) as usize;
    let opt_size = u16::from_le_bytes(file[coff + 16..coff + 18].try_into().unwrap()) as usize;
    let opt_off = coff + 20;
    if opt_off + opt_size > file.len() || opt_size < 112 {
        return Err("Truncated PE optional header.".to_string());
    }
    let opt_magic = u16::from_le_bytes(file[opt_off..opt_off + 2].try_into().unwrap());
    let exception_dir = if opt_magic == 0x20B && opt_size >= 112 + 3 * 8 {
        let num_dirs = u32::from_le_bytes(file[opt_off + 108..opt_off + 112].try_into().unwrap());
        if num_dirs > 3 {
            let dir_off = opt_off + 112 + 3 * 8;
            let rva = u32::from_le_bytes(file[dir_off..dir_off + 4].try_into().unwrap());
            let size = u32::from_le_bytes(file[dir_off + 4..dir_off + 8].try_into().unwrap());
            (rva != 0 && size != 0).then_some((rva, size))
        } else {
            None
        }
    } else {
        None
    };

    let sec_off = opt_off + opt_size;
    let mut sections = Vec::with_capacity(num_sections);
    for i in 0..num_sections {
        let s = sec_off + i * 40;
        if s + 40 > file.len() {
            return Err("Truncated PE section header.".to_string());
        }
        sections.push(PeSection {
            virtual_size: u32::from_le_bytes(file[s + 8..s + 12].try_into().unwrap()),
            virtual_address: u32::from_le_bytes(file[s + 12..s + 16].try_into().unwrap()),
            size_of_raw_data: u32::from_le_bytes(file[s + 16..s + 20].try_into().unwrap()),
            pointer_to_raw_data: u32::from_le_bytes(file[s + 20..s + 24].try_into().unwrap()),
            characteristics: u32::from_le_bytes(file[s + 36..s + 40].try_into().unwrap()),
        });
    }

    Ok(Pe64Image {
        machine,
        exception_dir,
        sections,
    })
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Raw RM packet encoder/validator matching `RawRmPacket.cs`.
#[derive(Debug, Default)]
pub struct RawRmPacket;

impl RawRmPacket {
    pub fn prepare_get(gpu_handle: u32, selector: u8) -> Result<Vec<u8>, String> {
        if gpu_handle == 0 || !matches!(selector, SELECTOR_F7 | SELECTOR_F8 | SELECTOR_FE) {
            return Err(
                "A qualified nonzero GPU handle and F7/F8/FE selector are required.".to_string(),
            );
        }
        let mut packet = vec![0u8; RAW_RM_PACKET_SIZE];
        packet[0x30..0x34].copy_from_slice(&gpu_handle.to_le_bytes());
        packet[0x34..0x38].copy_from_slice(&RAW_RM_GET_COMMAND.to_le_bytes());
        packet[0x3C..0x40].copy_from_slice(&1u32.to_le_bytes());
        packet[0x68] = selector;
        Ok(packet)
    }

    pub fn validate_request(packet: &[u8], gpu_handle: u32) -> Result<(), String> {
        if packet.len() != RAW_RM_PACKET_SIZE
            || gpu_handle == 0
            || u32::from_le_bytes(packet[0x30..0x34].try_into().unwrap()) != gpu_handle
            || u32::from_le_bytes(packet[0x3C..0x40].try_into().unwrap()) != 1
        {
            return Err("Raw RM envelope identity, extent or count is invalid.".to_string());
        }
        let command = u32::from_le_bytes(packet[0x34..0x38].try_into().unwrap());
        let selector = packet[0x68];
        if command == RAW_RM_GET_COMMAND
            && matches!(selector, SELECTOR_F7 | SELECTOR_F8 | SELECTOR_FE)
        {
            return Ok(());
        }
        Err("Only raw GPU power reads are supported.".to_string())
    }

    pub fn validate_reply(transport_status: i32, packet: &[u8]) -> Result<u32, String> {
        if packet.len() != RAW_RM_PACKET_SIZE {
            return Err("Raw RM reply extent changed.".to_string());
        }
        let completion = u32::from_le_bytes(packet[0x2C..0x30].try_into().unwrap());
        if transport_status != 0 || completion != 1 {
            return Err(format!(
                "RM transport={transport_status}, completion=0x{completion:08X}."
            ));
        }
        Ok(u32::from_le_bytes(packet[0x64..0x68].try_into().unwrap()))
    }
}

/// Low-level 7-argument Raw RM native dispatcher.
pub trait RawRmDispatcher: Send + fmt::Debug {
    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &mut self,
        api: u32,
        packet: &mut [u8],
        bytes: u32,
        arg4: u32,
        arg5: u32,
        arg6: u32,
        arg7: u32,
    ) -> i32;
}

/// Typed Raw RM channel bound to a single non-zero physical GPU handle.
#[derive(Debug)]
pub struct RawRmChannel<D: RawRmDispatcher> {
    dispatcher: D,
    gpu_handle: u32,
}

impl<D: RawRmDispatcher> RawRmChannel<D> {
    pub fn new(dispatcher: D, gpu_handle: u32) -> Result<Self, String> {
        if gpu_handle == 0 {
            return Err("GPU handle must be non-zero.".to_string());
        }
        Ok(Self {
            dispatcher,
            gpu_handle,
        })
    }

    pub fn read(&mut self, selector: u8) -> Result<u32, String> {
        let mut packet = RawRmPacket::prepare_get(self.gpu_handle, selector)?;
        let len = packet.len() as u32;
        let status = self
            .dispatcher
            .dispatch(RAW_RM_API, &mut packet, len, 0, 1, 0, 0);
        RawRmPacket::validate_reply(status, &packet)
    }
}

/// Runtime state machine states matching `PreySense.GpuPower/Runtime/RuntimeControl.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuntimeState {
    Ready,
    Applying,
    Verified,
    StoredLimitDiffers,
    ExternalConstraint,
    RequestChanging,
    UnsupportedDriver,
    TransportUnavailable,
    PendingRecovery,
    RecoveryPossible,
    RecoveryVerifying,
    RecoveredVerified,
    RecoveryFailed,
    ExternalStateChanged,
    ManualIntervention,
    RejectedNoMutation,
    Cancelled,
}

/// Transition allow-list matching `RecoveryTransitions.cs`.
#[derive(Debug, Default)]
pub struct RecoveryTransitions;

impl RecoveryTransitions {
    pub const fn allows(from: RuntimeState, to: RuntimeState) -> bool {
        use RuntimeState::*;
        matches!(
            (from, to),
            (PendingRecovery, Verified)
                | (RecoveryFailed, RejectedNoMutation)
                | (PendingRecovery, PendingRecovery)
                | (PendingRecovery, RecoveryPossible)
                | (PendingRecovery, RecoveryFailed)
                | (RecoveryPossible, RecoveryVerifying)
                | (RecoveryVerifying, RecoveredVerified)
                | (RecoveryVerifying, RecoveryFailed)
                | (RecoveryFailed, RecoveryPossible)
                | (_, ExternalStateChanged)
                | (_, ManualIntervention)
        )
    }
}

/// Historical recovery acknowledgement bound to a single boot session and GPU identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryAcknowledgement {
    pub classification: String,
    pub boot_session: String,
    pub identity: String,
    pub file_sha256: HashMap<String, String>,
}

/// Recovery gate inspection result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryAssessment {
    pub state: RuntimeState,
    pub details: String,
}

impl RecoveryAssessment {
    pub const fn blocks_apply(&self) -> bool {
        !matches!(
            self.state,
            RuntimeState::Ready | RuntimeState::RecoveredVerified
        )
    }
}

/// Qualification descriptor for a single runtime observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeQualification {
    pub can_write: bool,
    pub details: String,
    pub wire_contract_known: bool,
    pub pcf_initialization_status: Option<i32>,
}

/// Full runtime GPU observation returned by [`RuntimeTransport::read`].
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeObservation {
    pub identity: String,
    pub gpu_name: String,
    pub driver: String,
    pub vbios: String,
    pub maximum_watts: Option<f64>,
    pub raw_f7: Option<u32>,
    pub f8: Option<u32>,
    pub fe: Option<u32>,
    pub enforced_watts: Option<f64>,
    pub draw_watts: Option<f64>,
    pub temperature: Option<f64>,
    pub qualification: RuntimeQualification,
    pub details: String,
    pub pcf_runtime_mw: Option<u32>,
    pub minimum_watts: Option<f64>,
    pub unoverridden_baseline_mw: Option<u32>,
    pub bank6_override_mw: Option<u32>,
    pub bank7_override_mw: Option<u32>,
    pub bdf: Option<String>,
    pub driver_binding: Option<String>,
}

/// Context captured in D0 authorizing sleep-safe Bank 5 writes while the dGPU is in D3.
#[derive(Debug, Clone, PartialEq)]
pub struct SleepSafePcfContext {
    pub identity: String,
    pub bdf: String,
    pub driver_binding: String,
    pub driver: String,
    pub vbios: String,
    pub minimum_watts: f64,
    pub maximum_watts: f64,
    pub original_bank5_override_mw: u32,
    pub qualified_at_ns: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SleepSafeWriteResult {
    pub state: RuntimeState,
    pub details: String,
    pub requested_mw: Option<u32>,
    pub applied_in_d3: bool,
    pub adapter_awake: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeResult {
    pub state: RuntimeState,
    pub details: String,
    pub requested_watts: Option<f64>,
    pub observation: Option<RuntimeObservation>,
}

impl RuntimeResult {
    pub const fn success(&self) -> bool {
        matches!(self.state, RuntimeState::Verified)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TelemetryConfidence {
    Unavailable,
    Unverified,
    Observed,
    Verified,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PowerLimitField<T> {
    pub value: Option<T>,
    pub source: String,
    pub confidence: TelemetryConfidence,
    pub details: String,
}

impl<T> PowerLimitField<T> {
    pub fn unavailable(source: impl Into<String>, details: impl Into<String>) -> Self {
        Self {
            value: None,
            source: source.into(),
            confidence: TelemetryConfidence::Unavailable,
            details: details.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NativeGpuPowerLimits {
    pub identity: String,
    pub gpu_name: String,
    pub enforced_limit_watts: PowerLimitField<f64>,
    pub raw_f7_mw: PowerLimitField<u32>,
    pub default_limit_watts: PowerLimitField<f64>,
    pub maximum_limit_watts: PowerLimitField<f64>,
    pub minimum_limit_watts: PowerLimitField<f64>,
    pub pcf_composite_total_mw: PowerLimitField<u32>,
    pub pcf_composite_target_mw: PowerLimitField<u32>,
    pub pcf_bank5_override_mw: PowerLimitField<u32>,
    pub raw_f8_cap_mw: PowerLimitField<u32>,
    pub raw_fe_cap_mw: PowerLimitField<u32>,
    pub oem_mode_ceiling_watts: PowerLimitField<f64>,
    pub current_draw_watts: PowerLimitField<f64>,
}

/// Matching tolerances for runtime readback (`±750 mW` / `±0.75 W`).
#[derive(Debug, Default)]
pub struct RuntimeSampling;

impl RuntimeSampling {
    pub fn matches(value: Option<u32>, target: u32) -> bool {
        value.is_some_and(|v| (v as i64 - target as i64).abs() <= 750)
    }

    pub fn enforced_matches(watts: Option<f64>, target: f64) -> bool {
        watts.is_some_and(|w| (w - target).abs() <= 0.75)
    }
}

/// Runtime write path selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuntimePath {
    RawF7Only,
    PcfFirst,
    PcfUpstream,
}

/// Transport contract consumed by [`RuntimeCoordinator`] and [`RuntimeClient`].
pub trait RuntimeTransport: Send + Sync + fmt::Debug {
    fn read(&self, identity: Option<&str>) -> Result<RuntimeObservation, String>;
    /// Explicit one-time qualification read permitting a sleeping dGPU wake only when
    /// `allow_wake` is `true`; all routine reads must call [`Self::read`] (`allow_wake = false`).
    fn read_with_wake(
        &self,
        identity: Option<&str>,
        allow_wake: bool,
    ) -> Result<RuntimeObservation, String> {
        let _ = allow_wake;
        self.read(identity)
    }
    fn get_native_gpu_power_limits(
        &self,
        identity: Option<&str>,
    ) -> Result<NativeGpuPowerLimits, String> {
        let obs = self.read(identity)?;
        Ok(NativeGpuPowerLimits {
            identity: obs.identity,
            gpu_name: obs.gpu_name,
            enforced_limit_watts: PowerLimitField {
                value: obs.enforced_watts,
                source: "RuntimeObservation.enforced_watts".to_string(),
                confidence: if obs.enforced_watts.is_some() {
                    TelemetryConfidence::Observed
                } else {
                    TelemetryConfidence::Unavailable
                },
                details: String::new(),
            },
            raw_f7_mw: PowerLimitField {
                value: obs.raw_f7,
                source: "Raw RM 0x2080A632 (0xF7)".to_string(),
                confidence: if obs.raw_f7.is_some_and(|v| v > 0 && v < u32::MAX) {
                    TelemetryConfidence::Observed
                } else {
                    TelemetryConfidence::Unavailable
                },
                details: String::new(),
            },
            default_limit_watts: PowerLimitField::unavailable("NVML Default Limit", ""),
            maximum_limit_watts: PowerLimitField {
                value: obs.maximum_watts,
                source: "NVML Constraints Max".to_string(),
                confidence: if obs.maximum_watts.is_some() {
                    TelemetryConfidence::Observed
                } else {
                    TelemetryConfidence::Unavailable
                },
                details: String::new(),
            },
            minimum_limit_watts: PowerLimitField {
                value: obs.minimum_watts,
                source: "NVML Constraints Min".to_string(),
                confidence: if obs.minimum_watts.is_some() {
                    TelemetryConfidence::Observed
                } else {
                    TelemetryConfidence::Unavailable
                },
                details: String::new(),
            },
            pcf_composite_total_mw: PowerLimitField::unavailable("PCF V2 Bank 0 Total", ""),
            pcf_composite_target_mw: PowerLimitField::unavailable("PCF V2 Bank 0 Target", ""),
            pcf_bank5_override_mw: PowerLimitField {
                value: obs.pcf_runtime_mw,
                source: "PCF V2 Bank 5 rec+0x80".to_string(),
                confidence: if obs.pcf_runtime_mw.is_some() {
                    TelemetryConfidence::Observed
                } else {
                    TelemetryConfidence::Unavailable
                },
                details: String::new(),
            },
            raw_f8_cap_mw: PowerLimitField {
                value: obs.f8,
                source: "Raw RM 0x2080A632 (0xF8)".to_string(),
                confidence: if obs.f8.is_some() {
                    TelemetryConfidence::Observed
                } else {
                    TelemetryConfidence::Unavailable
                },
                details: String::new(),
            },
            raw_fe_cap_mw: PowerLimitField {
                value: obs.fe,
                source: "Raw RM 0x2080A632 (0xFE)".to_string(),
                confidence: if obs.fe.is_some() {
                    TelemetryConfidence::Observed
                } else {
                    TelemetryConfidence::Unavailable
                },
                details: String::new(),
            },
            oem_mode_ceiling_watts: PowerLimitField::unavailable(
                "PCF V2 Bank 0 Target + Bank 3 MAGA",
                "",
            ),
            current_draw_watts: PowerLimitField {
                value: obs.draw_watts,
                source: "NVML Power Usage".to_string(),
                confidence: if obs.draw_watts.is_some() {
                    TelemetryConfidence::Observed
                } else {
                    TelemetryConfidence::Unavailable
                },
                details: String::new(),
            },
        })
    }
    fn set_pcf_runtime(&self, identity: &str, target_mw: u32) -> Result<(), String>;
    fn set_raw_f7(&self, identity: &str, target_mw: u32) -> Result<(), String>;
    fn clear_pcf_runtime(&self, _identity: &str) -> Result<(), String> {
        Err("PCF Runtime clear is unavailable on this transport.".to_string())
    }
    fn set_pcf_runtime_sleep_safe(
        &self,
        _context: &SleepSafePcfContext,
        target_mw: u32,
    ) -> SleepSafeWriteResult {
        SleepSafeWriteResult {
            state: RuntimeState::UnsupportedDriver,
            details: "Sleep-safe PCF SET is unavailable on this transport.".to_string(),
            requested_mw: Some(target_mw),
            applied_in_d3: false,
            adapter_awake: false,
        }
    }
    fn clear_pcf_runtime_sleep_safe(&self, _context: &SleepSafePcfContext) -> SleepSafeWriteResult {
        SleepSafeWriteResult {
            state: RuntimeState::UnsupportedDriver,
            details: "Sleep-safe PCF CLEAR is unavailable on this transport.".to_string(),
            requested_mw: None,
            applied_in_d3: false,
            adapter_awake: false,
        }
    }
}

/// Recovery persistence contract.
pub trait RuntimeRecovery: Send + Sync + fmt::Debug {
    fn inspect(&self) -> RecoveryAssessment;
    fn prepare(
        &self,
        identity: &str,
        target_mw: u32,
        original: &RuntimeObservation,
    ) -> Result<(), String>;
    fn record(&self, state: RuntimeState, details: &str) -> Result<(), String>;
}

/// No-op recovery implementation for read-only / unit-test contexts.
#[derive(Debug, Default)]
pub struct FakeRuntimeRecovery;

impl RuntimeRecovery for FakeRuntimeRecovery {
    fn inspect(&self) -> RecoveryAssessment {
        RecoveryAssessment {
            state: RuntimeState::Ready,
            details: "No recovery block.".to_string(),
        }
    }
    fn prepare(
        &self,
        _identity: &str,
        _target_mw: u32,
        _original: &RuntimeObservation,
    ) -> Result<(), String> {
        Ok(())
    }
    fn record(&self, _state: RuntimeState, _details: &str) -> Result<(), String> {
        Ok(())
    }
}

const GPU_BUSY: &str = "GPU power operation already in flight.";

fn busy_sleep_safe() -> SleepSafeWriteResult {
    SleepSafeWriteResult {
        state: RuntimeState::TransportUnavailable,
        details: GPU_BUSY.into(),
        requested_mw: None,
        applied_in_d3: false,
        adapter_awake: false,
    }
}

/// Serialized coordinator enforcing GPU identity binding, range validation, and readback verification.
pub struct RuntimeCoordinator {
    transport: Arc<dyn RuntimeTransport>,
    #[allow(dead_code)]
    recovery: Arc<dyn RuntimeRecovery>,
    path: RuntimePath,
    gate: Mutex<()>,
}

impl fmt::Debug for RuntimeCoordinator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeCoordinator")
            .field("path", &self.path)
            .finish()
    }
}

impl RuntimeCoordinator {
    pub fn new(
        transport: Arc<dyn RuntimeTransport>,
        recovery: Arc<dyn RuntimeRecovery>,
        path: RuntimePath,
    ) -> Self {
        Self {
            transport,
            recovery,
            path,
            gate: Mutex::new(()),
        }
    }

    pub fn apply(&self, identity: &str, watts: f64) -> RuntimeResult {
        let mk = |state, details: String, obs| RuntimeResult {
            state,
            details,
            requested_watts: Some(watts),
            observation: obs,
        };
        let Some(_guard) = try_lock_unpoisoned(&self.gate) else {
            return mk(RuntimeState::TransportUnavailable, GPU_BUSY.into(), None);
        };
        let obs = match self.read_bound(identity, None) {
            Ok(o) => o,
            Err(e) => return mk(RuntimeState::TransportUnavailable, e, None),
        };
        let scaled = watts * 1000.0;
        let valid_whole_mw = watts.is_finite()
            && watts > 0.0
            && (scaled - scaled.round()).abs() < 1e-6
            && scaled <= u32::MAX as f64;
        let (Some(min_w), Some(max_w)) = (obs.minimum_watts, obs.maximum_watts) else {
            return mk(
                RuntimeState::ExternalConstraint,
                "Enter a whole-milliwatt target within independently readable GPU minimum and maximum limits.".to_string(),
                Some(obs),
            );
        };
        if !valid_whole_mw || watts < min_w || watts > max_w {
            return mk(
                RuntimeState::ExternalConstraint,
                "Enter a whole-milliwatt target within independently readable GPU minimum and maximum limits.".to_string(),
                Some(obs),
            );
        }
        if !obs.qualification.can_write {
            let reason = obs.qualification.details.clone();
            return mk(RuntimeState::UnsupportedDriver, reason, Some(obs));
        }

        let target_mw = scaled.round() as u32;
        let write_res = if self.path == RuntimePath::RawF7Only {
            self.transport.set_raw_f7(identity, target_mw)
        } else {
            self.transport.set_pcf_runtime(identity, target_mw)
        };
        if let Err(e) = write_res {
            return mk(RuntimeState::TransportUnavailable, e, Some(obs));
        }

        let after = match self.read_bound(identity, Some(&obs)) {
            Ok(o) => o,
            Err(e) => return mk(RuntimeState::TransportUnavailable, e, Some(obs)),
        };
        if self.path == RuntimePath::RawF7Only {
            if after.raw_f7 != Some(target_mw) {
                return mk(
                    RuntimeState::TransportUnavailable,
                    "Raw F7 readback did not retain the target.".into(),
                    Some(after),
                );
            }
        } else if after.pcf_runtime_mw != Some(target_mw) {
            return mk(
                RuntimeState::TransportUnavailable,
                "PCF Runtime override readback did not retain the target.".to_string(),
                Some(after),
            );
        }
        mk(
            RuntimeState::Verified,
            "Runtime power cap applied.".to_string(),
            Some(after),
        )
    }

    pub fn clear_authorized(&self, identity: &str) -> RuntimeResult {
        let mk = |state, details: String, obs| RuntimeResult {
            state,
            details,
            requested_watts: None,
            observation: obs,
        };
        let Some(_guard) = try_lock_unpoisoned(&self.gate) else {
            return mk(RuntimeState::TransportUnavailable, GPU_BUSY.into(), None);
        };
        let obs = match self.read_bound(identity, None) {
            Ok(o) => o,
            Err(e) => return mk(RuntimeState::TransportUnavailable, e, None),
        };
        if !obs.qualification.can_write {
            let reason = obs.qualification.details.clone();
            return mk(RuntimeState::UnsupportedDriver, reason, Some(obs));
        }
        if let Err(e) = self.transport.clear_pcf_runtime(identity) {
            return mk(RuntimeState::TransportUnavailable, e, Some(obs));
        }
        let after = match self.read_bound(identity, Some(&obs)) {
            Ok(o) => o,
            Err(e) => return mk(RuntimeState::TransportUnavailable, e, Some(obs)),
        };
        if !matches!(after.pcf_runtime_mw, Some(0) | Some(u32::MAX)) {
            return mk(
                RuntimeState::TransportUnavailable,
                "PCF Runtime override readback did not verify the clear.".to_string(),
                Some(after),
            );
        }
        mk(
            RuntimeState::Verified,
            "PCF Bank 5 Runtime override cleared.".to_string(),
            Some(after),
        )
    }

    pub fn apply_sleep_safe(
        &self,
        context: &SleepSafePcfContext,
        watts: f64,
    ) -> SleepSafeWriteResult {
        let Some(_guard) = try_lock_unpoisoned(&self.gate) else {
            return busy_sleep_safe();
        };
        let scaled = watts * 1000.0;
        if !watts.is_finite()
            || watts <= 0.0
            || (scaled - scaled.round()).abs() >= 1e-6
            || watts < context.minimum_watts
            || watts > context.maximum_watts
            || scaled > u32::MAX as f64
        {
            return SleepSafeWriteResult {
                state: RuntimeState::ExternalConstraint,
                details: "Enter a whole-milliwatt target within the qualified GPU minimum and maximum limits.".to_string(),
                requested_mw: None,
                applied_in_d3: false,
                adapter_awake: false,
            };
        }
        self.transport
            .set_pcf_runtime_sleep_safe(context, scaled.round() as u32)
    }

    pub fn clear_sleep_safe(&self, context: &SleepSafePcfContext) -> SleepSafeWriteResult {
        let Some(_guard) = try_lock_unpoisoned(&self.gate) else {
            return busy_sleep_safe();
        };
        self.transport.clear_pcf_runtime_sleep_safe(context)
    }

    fn read_bound(
        &self,
        identity: &str,
        expected: Option<&RuntimeObservation>,
    ) -> Result<RuntimeObservation, String> {
        let obs = self.transport.read(Some(identity))?;
        if identity.trim().is_empty() || obs.identity != identity {
            return Err("Physical GPU identity changed or could not be bound.".to_string());
        }
        if let Some(exp) = expected
            && (obs.driver != exp.driver
                || obs.vbios != exp.vbios
                || obs.maximum_watts != exp.maximum_watts)
        {
            return Err(
                "Driver, firmware or active maximum changed during the Runtime transaction."
                    .to_string(),
            );
        }
        Ok(obs)
    }
}

/// High-level client facade matching `RuntimeClient.cs`.
#[derive(Debug)]
pub struct RuntimeClient {
    transport: Arc<dyn RuntimeTransport>,
    coordinator: RuntimeCoordinator,
}

impl RuntimeClient {
    pub fn new(
        transport: Arc<dyn RuntimeTransport>,
        recovery: Arc<dyn RuntimeRecovery>,
        path: RuntimePath,
    ) -> Self {
        let coordinator = RuntimeCoordinator::new(transport.clone(), recovery, path);
        Self {
            transport,
            coordinator,
        }
    }

    pub fn read(&self, identity: Option<&str>) -> Result<RuntimeObservation, String> {
        let _guard = try_lock_unpoisoned(&self.coordinator.gate).ok_or(GPU_BUSY)?;
        self.transport.read(identity)
    }

    pub fn get_native_gpu_power_limits(
        &self,
        identity: Option<&str>,
    ) -> Result<NativeGpuPowerLimits, String> {
        let _guard = try_lock_unpoisoned(&self.coordinator.gate).ok_or(GPU_BUSY)?;
        self.transport.get_native_gpu_power_limits(identity)
    }

    pub fn apply_authorized(&self, identity: &str, watts: f64) -> RuntimeResult {
        self.coordinator.apply(identity, watts)
    }

    pub fn clear_authorized(&self, identity: &str) -> RuntimeResult {
        self.coordinator.clear_authorized(identity)
    }
}

/// Shared NVAPI library handle kept alive for the process lifetime (never unloaded on drop).
static SHARED_NVAPI: Mutex<Option<SafeLibrary>> = Mutex::new(None);
/// Cached `nvapi_QueryInterface` export pointer resolved once from the pinned `nvapi64.dll`.
static SHARED_NVAPI_QI: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

/// Loads `nvapi64.dll` strictly from System32 once and keeps it pinned (matching C# contract).
pub fn ensure_shared_nvapi_loaded() -> Result<*const c_void, String> {
    if !native_nvidia_awake() {
        return Err("NVIDIA D0 state unconfirmed.".into());
    }
    if let Some(&ptr) = SHARED_NVAPI_QI.get() {
        return Ok(ptr as *const c_void);
    }
    let mut guard = try_lock_unpoisoned(&SHARED_NVAPI).ok_or(GPU_BUSY)?;
    if !native_nvidia_awake() {
        return Err("NVIDIA D0 state unconfirmed.".into());
    }
    if guard.is_none() {
        let lib = SafeLibrary::load_system32("nvapi64.dll", false)?;
        *guard = Some(lib);
    }
    let ptr = guard
        .as_ref()
        .and_then(|l| l.get_proc_address("nvapi_QueryInterface"))
        .ok_or_else(|| "nvapi_QueryInterface export not found in nvapi64.dll.".to_string())?;
    let _ = SHARED_NVAPI_QI.set(ptr as usize);
    Ok(ptr)
}

/// Resolved PCF gate, acquire, and reference-count RVAs inside `nvapi64_impl.dll`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcfEntryPoints {
    pub gate_rva: u32,
    pub acquire_rva: u32,
    pub refs_rva: u32,
}

/// Resolves and qualifies the Raw RM ABI from an on-disk `nvapi64_impl.dll` path (read-only).
pub fn qualify_nvapi_impl_file(
    path: &Path,
) -> Result<(RawRmContract, Option<PcfEntryPoints>), String> {
    let bytes = fs::read(path).map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    let contract = RawRmAbi::qualify(&bytes)?;
    let pcf =
        resolve_pcf_entry_points(&bytes).map(|(gate_rva, acquire_rva, refs_rva)| PcfEntryPoints {
            gate_rva,
            acquire_rva,
            refs_rva,
        });
    Ok((contract, pcf))
}

/// Guarded FFI query wrapper ensuring panics never unwind across `nvapi_QueryInterface`.
pub fn safe_query_nvapi_interface(
    qi: unsafe extern "C" fn(u32) -> *const c_void,
    id: u32,
) -> Option<*const c_void> {
    // A safe caller can supply an arbitrary unsafe function. Only invoke the
    // verified export of the pinned system DLL, after a fresh passive check.
    if qi as *const c_void != ensure_shared_nvapi_loaded().ok()? {
        return None;
    }
    guard_ffi_call(None, || {
        // SAFETY: Validated the address against the process-pinned export above.
        let ptr = unsafe { qi(id) };
        (!ptr.is_null()).then_some(ptr)
    })
}

/// Helper returning default state directory path for recovery records (`%LocalAppData%\PreySense\GpuPower`).
pub fn default_recovery_root() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    local.join("PreySense").join("GpuPower")
}

/// Deterministic fake [`RuntimeTransport`] for unit tests and simulations.
#[derive(Debug)]
pub struct FakeRuntimeTransport {
    inner: Mutex<FakeTransportState>,
}

#[derive(Debug)]
struct FakeTransportState {
    current: RuntimeObservation,
    after_write: Option<RuntimeObservation>,
    throw_on_read: bool,
    read_calls: usize,
    d0_set_calls: usize,
    d0_clear_calls: usize,
    sleep_safe_set_calls: usize,
    sleep_safe_clear_calls: usize,
}

impl FakeRuntimeTransport {
    pub fn new(initial: RuntimeObservation) -> Self {
        Self {
            inner: Mutex::new(FakeTransportState {
                current: initial,
                after_write: None,
                throw_on_read: false,
                read_calls: 0,
                d0_set_calls: 0,
                d0_clear_calls: 0,
                sleep_safe_set_calls: 0,
                sleep_safe_clear_calls: 0,
            }),
        }
    }

    pub fn set_after_write(&self, obs: Option<RuntimeObservation>) {
        self.inner.lock().unwrap().after_write = obs;
    }

    pub fn set_throw_on_read(&self, throw: bool) {
        self.inner.lock().unwrap().throw_on_read = throw;
    }

    pub fn read_calls(&self) -> usize {
        self.inner.lock().unwrap().read_calls
    }

    pub fn sleep_safe_set_calls(&self) -> usize {
        self.inner.lock().unwrap().sleep_safe_set_calls
    }

    pub fn sleep_safe_clear_calls(&self) -> usize {
        self.inner.lock().unwrap().sleep_safe_clear_calls
    }
}

impl RuntimeTransport for FakeRuntimeTransport {
    fn read(&self, _identity: Option<&str>) -> Result<RuntimeObservation, String> {
        let mut s = self.inner.lock().unwrap();
        s.read_calls += 1;
        if s.throw_on_read {
            return Err("Read called while GPU asleep in D3!".to_string());
        }
        Ok(s.current.clone())
    }

    fn set_pcf_runtime(&self, _identity: &str, target_mw: u32) -> Result<(), String> {
        let mut s = self.inner.lock().unwrap();
        s.d0_set_calls += 1;
        if let Some(after) = s.after_write.clone() {
            s.current = after;
        } else {
            s.current.pcf_runtime_mw = Some(target_mw);
        }
        Ok(())
    }

    fn set_raw_f7(&self, _identity: &str, _target_mw: u32) -> Result<(), String> {
        Err("Direct raw Runtime writes are unavailable.".to_string())
    }

    fn clear_pcf_runtime(&self, _identity: &str) -> Result<(), String> {
        let mut s = self.inner.lock().unwrap();
        s.d0_clear_calls += 1;
        if let Some(after) = s.after_write.clone() {
            s.current = after;
        } else {
            s.current.pcf_runtime_mw = Some(0);
        }
        Ok(())
    }

    fn set_pcf_runtime_sleep_safe(
        &self,
        _context: &SleepSafePcfContext,
        target_mw: u32,
    ) -> SleepSafeWriteResult {
        self.inner.lock().unwrap().sleep_safe_set_calls += 1;
        SleepSafeWriteResult {
            state: RuntimeState::Verified,
            details: format!("Sleep-safe SET {target_mw} mW dispatched in D3."),
            requested_mw: Some(target_mw),
            applied_in_d3: true,
            adapter_awake: false,
        }
    }

    fn clear_pcf_runtime_sleep_safe(&self, _context: &SleepSafePcfContext) -> SleepSafeWriteResult {
        self.inner.lock().unwrap().sleep_safe_clear_calls += 1;
        SleepSafeWriteResult {
            state: RuntimeState::Verified,
            details: "Sleep-safe CLEAR dispatched in D3.".to_string(),
            requested_mw: None,
            applied_in_d3: true,
            adapter_awake: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct FakeDispatcher {
        completion: u32,
        value: u32,
        status: i32,
        seen_api: u32,
    }

    impl RawRmDispatcher for FakeDispatcher {
        fn dispatch(
            &mut self,
            api: u32,
            packet: &mut [u8],
            bytes: u32,
            arg4: u32,
            arg5: u32,
            arg6: u32,
            arg7: u32,
        ) -> i32 {
            assert_eq!(bytes as usize, RAW_RM_PACKET_SIZE);
            assert_eq!((arg4, arg5, arg6, arg7), (0, 1, 0, 0));
            self.seen_api = api;
            packet[0x2C..0x30].copy_from_slice(&self.completion.to_le_bytes());
            packet[0x64..0x68].copy_from_slice(&self.value.to_le_bytes());
            self.status
        }
    }

    #[test]
    fn raw_rm_packet_encode_validate_and_channel_roundtrip() {
        let pkt = RawRmPacket::prepare_get(0xABCD_1234, SELECTOR_F7).unwrap();
        assert_eq!(pkt.len(), RAW_RM_PACKET_SIZE);
        RawRmPacket::validate_request(&pkt, 0xABCD_1234).unwrap();
        assert!(RawRmPacket::prepare_get(0, SELECTOR_F7).is_err());
        assert!(RawRmPacket::prepare_get(1, 0x10).is_err());

        let disp = FakeDispatcher {
            completion: 1,
            value: 115_000,
            status: 0,
            seen_api: 0,
        };
        let mut ch = RawRmChannel::new(disp, 0xABCD_1234).unwrap();
        assert_eq!(ch.read(SELECTOR_F7).unwrap(), 115_000);

        let bad_disp = FakeDispatcher {
            completion: 0,
            value: 0,
            status: 0,
            seen_api: 0,
        };
        let mut bad_ch = RawRmChannel::new(bad_disp, 1).unwrap();
        assert!(bad_ch.read(SELECTOR_F8).is_err());
    }

    #[test]
    fn recovery_transitions_enforce_strict_allowlist() {
        use RuntimeState::*;
        assert!(RecoveryTransitions::allows(PendingRecovery, Verified));
        assert!(RecoveryTransitions::allows(
            PendingRecovery,
            RecoveryPossible
        ));
        assert!(RecoveryTransitions::allows(
            RecoveryPossible,
            RecoveryVerifying
        ));
        assert!(RecoveryTransitions::allows(
            RecoveryVerifying,
            RecoveredVerified
        ));
        assert!(RecoveryTransitions::allows(
            RecoveryVerifying,
            RecoveryFailed
        ));
        assert!(RecoveryTransitions::allows(
            RecoveryFailed,
            RejectedNoMutation
        ));
        assert!(RecoveryTransitions::allows(Ready, ExternalStateChanged));
        assert!(RecoveryTransitions::allows(Ready, ManualIntervention));

        assert!(!RecoveryTransitions::allows(Ready, Verified));
        assert!(!RecoveryTransitions::allows(RecoveryFailed, Verified));
        assert!(!RecoveryTransitions::allows(RecoveryPossible, Verified));
        assert!(!RecoveryTransitions::allows(
            PendingRecovery,
            RecoveredVerified
        ));
    }

    #[test]
    fn coordinator_requires_readback_for_apply_and_clear_and_skips_read_in_sleep_safe() {
        let initial = RuntimeObservation {
            identity: "gpu0".into(),
            gpu_name: "RTX Laptop".into(),
            driver: "621.47".into(),
            vbios: "95.00".into(),
            maximum_watts: Some(140.0),
            raw_f7: None,
            f8: None,
            fe: None,
            enforced_watts: Some(81.72),
            draw_watts: None,
            temperature: None,
            qualification: RuntimeQualification {
                can_write: true,
                details: "qualified".into(),
                wire_contract_known: true,
                pcf_initialization_status: None,
            },
            details: "fixture".into(),
            pcf_runtime_mw: Some(0),
            minimum_watts: Some(5.0),
            unoverridden_baseline_mw: None,
            bank6_override_mw: None,
            bank7_override_mw: None,
            bdf: Some("00000000:01:00.0".into()),
            driver_binding: Some("nvlddmkm".into()),
        };

        // Missing readback fails apply.
        let t_missing = Arc::new(FakeRuntimeTransport::new(initial.clone()));
        t_missing.set_after_write(Some(RuntimeObservation {
            pcf_runtime_mw: None,
            ..initial.clone()
        }));
        let c_missing = RuntimeCoordinator::new(
            t_missing,
            Arc::new(FakeRuntimeRecovery),
            RuntimePath::PcfUpstream,
        );
        assert_eq!(
            c_missing.apply("gpu0", 90.0).state,
            RuntimeState::TransportUnavailable
        );

        // Matching readback verifies apply and clear, including whole-milliwatt IEEE-754 edge cases (e.g. 115.055 W).
        let t_ok = Arc::new(FakeRuntimeTransport::new(initial.clone()));
        let c_ok = RuntimeCoordinator::new(
            t_ok.clone(),
            Arc::new(FakeRuntimeRecovery),
            RuntimePath::PcfUpstream,
        );
        let applied = c_ok.apply("gpu0", 90.0);
        assert_eq!(applied.state, RuntimeState::Verified);
        assert_eq!(c_ok.apply("gpu0", 115.055).state, RuntimeState::Verified);
        assert_eq!(
            c_ok.apply("gpu0", 115.0555).state,
            RuntimeState::ExternalConstraint
        );
        let cleared = c_ok.clear_authorized("gpu0");
        assert_eq!(cleared.state, RuntimeState::Verified);

        // Sleep-safe never calls read().
        let t_sleep = Arc::new(FakeRuntimeTransport::new(initial));
        t_sleep.set_throw_on_read(true);
        let c_sleep = RuntimeCoordinator::new(
            t_sleep.clone(),
            Arc::new(FakeRuntimeRecovery),
            RuntimePath::PcfUpstream,
        );
        let ctx = SleepSafePcfContext {
            identity: "gpu0".into(),
            bdf: "00000000:01:00.0".into(),
            driver_binding: "nvlddmkm".into(),
            driver: "621.47".into(),
            vbios: "95.00".into(),
            minimum_watts: 5.0,
            maximum_watts: 140.0,
            original_bank5_override_mw: 0,
            qualified_at_ns: 0,
        };
        {
            let _busy = c_sleep.gate.lock().unwrap();
            assert_eq!(
                c_sleep.apply_sleep_safe(&ctx, 100.0).state,
                RuntimeState::TransportUnavailable
            );
            assert_eq!(
                c_sleep.clear_sleep_safe(&ctx).state,
                RuntimeState::TransportUnavailable
            );
            assert_eq!(t_sleep.sleep_safe_set_calls(), 0);
            assert_eq!(t_sleep.sleep_safe_clear_calls(), 0);
        }
        assert!(c_sleep.apply_sleep_safe(&ctx, 100.0).applied_in_d3);
        assert!(c_sleep.clear_sleep_safe(&ctx).applied_in_d3);
        assert_eq!(t_sleep.read_calls(), 0);
        assert_eq!(
            c_sleep.apply_sleep_safe(&ctx, 200.0).state,
            RuntimeState::ExternalConstraint
        );
    }

    #[test]
    fn raw_rm_abi_qualify_and_pcf_pattern_scanner_parse_synthetic_pe64() {
        // Build a minimal valid PE32+ AMD64 image with .text and .pdata sections.
        let mut pe = vec![0u8; 0x800];
        pe[0..2].copy_from_slice(b"MZ");
        pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        pe[0x80..0x84].copy_from_slice(b"PE\0\0");
        let coff = 0x84;
        pe[coff..coff + 2].copy_from_slice(&0x8664u16.to_le_bytes()); // AMD64
        pe[coff + 2..coff + 4].copy_from_slice(&2u16.to_le_bytes()); // 2 sections
        pe[coff + 16..coff + 18].copy_from_slice(&240u16.to_le_bytes()); // optional header size
        let opt = coff + 20;
        pe[opt..opt + 2].copy_from_slice(&0x20Bu16.to_le_bytes()); // PE32+
        pe[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes
        // Exception directory (index 3) -> .pdata at RVA 0x2000, size 12.
        let exc_dir = opt + 112 + 3 * 8;
        pe[exc_dir..exc_dir + 4].copy_from_slice(&0x2000u32.to_le_bytes());
        pe[exc_dir + 4..exc_dir + 8].copy_from_slice(&12u32.to_le_bytes());

        // Section 0: .text (RVA 0x1000, file 0x400, size 0x200, EXEC)
        let s0 = opt + 240;
        pe[s0..s0 + 5].copy_from_slice(b".text");
        pe[s0 + 8..s0 + 12].copy_from_slice(&0x200u32.to_le_bytes());
        pe[s0 + 12..s0 + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[s0 + 16..s0 + 20].copy_from_slice(&0x200u32.to_le_bytes());
        pe[s0 + 20..s0 + 24].copy_from_slice(&0x400u32.to_le_bytes());
        pe[s0 + 36..s0 + 40].copy_from_slice(&IMAGE_SCN_MEM_EXECUTE.to_le_bytes());

        // Section 1: .pdata (RVA 0x2000, file 0x600, size 0x200)
        let s1 = s0 + 40;
        pe[s1..s1 + 6].copy_from_slice(b".pdata");
        pe[s1 + 8..s1 + 12].copy_from_slice(&0x200u32.to_le_bytes());
        pe[s1 + 12..s1 + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        pe[s1 + 16..s1 + 20].copy_from_slice(&0x200u32.to_le_bytes());
        pe[s1 + 20..s1 + 24].copy_from_slice(&0x600u32.to_le_bytes());

        // Function entry RVA = 0x1100 recorded in .pdata.
        pe[0x600..0x604].copy_from_slice(&0x1100u32.to_le_bytes());

        // Emit call site at .text+0x20 (RVA 0x1020) calling 0x1100 (rel32 = 0x1100 - 0x1025 = 0xDB).
        let text = 0x400;
        pe[text + 0x08..text + 0x0E].copy_from_slice(&[0x41, 0xB8, 0x70, 0x2D, 0x12, 0x00]);
        pe[text + 0x10..text + 0x13].copy_from_slice(&[0x45, 0x33, 0xC9]);
        pe[text + 0x1B..text + 0x21].copy_from_slice(&[0xB9, 0x46, 0x00, 0x00, 0x07, 0xE8]);
        let rel32: i32 = 0x1100 - (0x1020 + 5);
        pe[text + 0x21..text + 0x25].copy_from_slice(&rel32.to_le_bytes());

        // Emit PCF gate pattern at .text+0x80 (RVA 0x1080).
        let g = text + 0x80;
        let gate_bytes: [u8; 44] = [
            0x48, 0x83, 0xEC, 0x28, 0x85, 0xC9, 0x74, 0x10, 0x83, 0xE9, 0x01, 0x74, 0x08, 0x83,
            0xF9, 0x01, 0x75, 0x04, 0xF6, 0x05, 0x00, 0x00, 0x00, 0x00, 0x02, 0x75, 0x02, 0xB9,
            0x02, 0x00, 0x00, 0x00, 0xE8, 0x40, 0x00, 0x00, 0x00, 0x83, 0x3D, 0x80, 0x00, 0x00,
            0x00, 0x01,
        ];
        pe[g..g + 44].copy_from_slice(&gate_bytes);

        let contract = RawRmAbi::qualify(&pe).unwrap();
        assert_eq!(contract.transport_rva, 0x1100);
        assert!(contract.set_abi_qualified);
        assert_eq!(contract.user_sha256.len(), 64);

        let (gate_rva, acquire_rva, refs_rva) = resolve_pcf_entry_points(&pe).unwrap();
        assert_eq!(gate_rva, 0x1080);
        assert_eq!(acquire_rva, 0x1080 + 37 + 0x40);
        assert_eq!(refs_rva, 0x1080 + 44 + 0x80);
    }
}
