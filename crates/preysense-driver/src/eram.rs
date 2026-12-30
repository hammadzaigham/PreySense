//! Acer ERAM/ERM4/EUBC telemetry, ACTP decoding, Panther Lake power-byte guards,
//! and verified ITE IT5570 Super I/O indirect XRAM readers.
//!
//! Ported from `PreySense.Core/Hardware/AcerEramRegion.cs`, `AcerErm4Table.cs`,
//! `EcDiagnosticsReader.cs`, and `EcPowerInletTelemetry.cs`.

use std::fmt;

use preysense_contracts::PowerSourceKind;
use preysense_defs::registers;
use preysense_platform::windows::Win32::System::SystemInformation::{
    FIRMWARE_TABLE_PROVIDER, GetSystemFirmwareTable,
};

use crate::driver_abi::{DriverBackend, IteChipInfo, PhysicalMemoryByteAccess};

/// Verified ITE IT5570 Super I/O chip ID (`0x5570`).
pub const IT5570_CHIP_ID: u16 = 0x5570;

/// PHN16S-71 ERM4 base address.
pub const ERM4_PHN16S_71_BASE: u64 = 0xFE80_0400;
/// PHN16-71 ERM4 base address.
pub const ERM4_PHN16_71_BASE: u64 = 0xFE70_8400;
/// Candidate ERM4 physical base addresses.
pub const ERM4_CANDIDATE_BASES: &[u64] = &[ERM4_PHN16S_71_BASE, ERM4_PHN16_71_BASE];

/// PHN16S-71 ERAM SystemMemory base address.
pub const ERAM_PHN16S_71_BASE: u64 = registers::eram::PHN16S_71_BASE as u64;
/// PHN16-71 ERAM SystemMemory base address.
pub const ERAM_PHN16_71_BASE: u64 = registers::eram::PHN16_71_BASE as u64;
/// Candidate ERAM physical base addresses.
pub const ERAM_CANDIDATE_BASES: &[u64] = &[ERAM_PHN16S_71_BASE, ERAM_PHN16_71_BASE];

/// ERAM offset of ACTP adapter preset byte.
pub const ERAM_ACTP_OFFSET: u8 = registers::eram::ACTP_OFFSET as u8;
/// EUBC SystemMemory offset relative to ERAM (`ERAM - 0x500 + 0xB00`).
pub const EUBC_OFFSET_FROM_ERAM: u64 = registers::eram::EUBC_OFFSET_FROM_ERAM as u64;

/// Minimum plausible decoded ERAM power reading in watts.
pub const MIN_PLAUSIBLE_ERAM_POWER_WATTS: f64 = 5.0;
/// Maximum plausible decoded ERAM power reading in watts.
/// Guards Panther Lake out-of-range raw bytes (e.g., `0x3002` = 1536 W, `0x8002` = 4096 W).
pub const MAX_PLAUSIBLE_ERAM_POWER_WATTS: f64 = 500.0;

// ERAM / XRAM diagnostic offsets.
const XRAM_ADAPTER_WATTAGE: u16 = 0x012E;
const XRAM_HYBRID_THROTTLE: u16 = 0x013C;
const XRAM_CHARGER_INPUT_CURRENT: u16 = 0x05DE;
const XRAM_PLATFORM_PECI_08C2: u16 = 0x08C2;
const XRAM_PLATFORM_PECI_08C4: u16 = 0x08C4;
const XRAM_PLATFORM_PECI_08C6: u16 = 0x08C6;
const XRAM_BACKLIGHT_STEP: u16 = 0x032F;
const XRAM_BACKLIGHT_COUNTDOWN: u16 = 0x0A0A;
const XRAM_BACKLIGHT_PWM: u16 = 0x0F44;

const ERAM_PL1_OFFSET: u8 = registers::eram::PL1_OFFSET as u8;
const ERAM_PL2_OFFSET: u8 = registers::eram::PL2_OFFSET as u8;
const ERAM_CELL1_OFFSET: u8 = 0x22;
const ERAM_BACKLIGHT_FLAGS_OFFSET: u8 = 0x48;
const ERAM_FLAGS_OFFSET: u8 = registers::eram::FLAGS_OFFSET as u8;
const ERAM_FAN_STAGE_OFFSET: u8 = registers::eram::FAN_STAGE_OFFSET as u8;
const ERAM_CPU_TEMP_OFFSET: u8 = registers::eram::CPU_TEMP_OFFSET as u8;
const ERAM_GPU_TEMP_OFFSET: u8 = registers::eram::GPU_TEMP_OFFSET as u8;
const ERAM_CPU_FAN_RPM_OFFSET: u8 = registers::eram::CPU_FAN_RPM_OFFSET as u8;
const ERAM_WAKE_FLAGS_OFFSET: u8 = 0x61;
const ERAM_GPU_FAN_RPM_OFFSET: u8 = registers::eram::GPU_FAN_RPM_OFFSET as u8;
const ERAM_BATTERY_TEMP_OFFSET: u8 = 0x7A;
const ERAM_BATTERY_CURRENT_OFFSET: u8 = 0x7E;
const ERAM_BATTERY_VOLTAGE_OFFSET: u8 = 0x82;
const ERAM_HYBRID_PECI_LIMIT_OFFSET: u8 = 0xA4;
const ERAM_BACKLIGHT_TIMEOUT_OFFSET: u8 = 0xF2;

const HYBRID_THROTTLE_BIT: u8 = 0x20;
const VGAF_BIT: u8 = 0x10;
const UMAS_BIT: u8 = 0x40;

// EUBC register offsets (relative to ERAM + 0x600).
const EUBC_PD0_STATUS: u8 = 0x16;
const EUBC_PD1_STATUS: u8 = 0x27;
const EUBC_PORT0_CURRENT: u8 = 0x40;
const EUBC_PORT1_CURRENT: u8 = 0x42;
const EUBC_PORT0_VOLTAGE: u8 = 0x44;
const EUBC_PORT1_VOLTAGE: u8 = 0x46;
const EUBC_TCP0: u8 = 0x48;
const EUBC_TCP1: u8 = 0x49;
const EUBC_SOURCE_MIRROR: u8 = 0x4A;
const EUBC_DECISION_TRACE: u8 = 0x4C;
const EUBC_ACTIVE_SOURCE: u8 = 0x4D;

const ACPI_FIRMWARE_TABLE_PROVIDER: u32 = 0x4143_5049; // 'ACPI'

/// Reads contiguous XRAM bytes via indirect ITE Super I/O `D2ADR`/`D2DAT`,
/// strictly enforcing chip ID `0x5570` (IT5570) before any XRAM read.
pub fn read_it5570_xram_bytes(
    backend: &DriverBackend,
    start_address: u16,
    buffer: &mut [u8],
) -> Result<IteChipInfo, String> {
    backend.try_read_ite_ec_xram_bytes_verified(start_address, buffer, Some(IT5570_CHIP_ID))
}

/// Reads a single XRAM byte via indirect ITE Super I/O `D2ADR`/`D2DAT`,
/// strictly enforcing chip ID `0x5570` (IT5570).
pub fn read_it5570_xram_byte(backend: &DriverBackend, xram_address: u16) -> Result<u8, String> {
    let mut single = [0u8; 1];
    read_it5570_xram_bytes(backend, xram_address, &mut single)?;
    Ok(single[0])
}

/// Abstraction for reading raw ACPI firmware tables (e.g., `DSDT`).
pub trait AcpiTableProvider: Send + Sync + fmt::Debug {
    fn get_acpi_table(&self, signature: &[u8; 4]) -> Option<Vec<u8>>;
}

/// Production Win32 `GetSystemFirmwareTable('ACPI', ...)` provider.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32AcpiTableProvider;

impl AcpiTableProvider for Win32AcpiTableProvider {
    fn get_acpi_table(&self, signature: &[u8; 4]) -> Option<Vec<u8>> {
        let sig = u32::from_le_bytes(*signature);
        // SAFETY: Querying required buffer length for an ACPI table with null buffer.
        let size = unsafe {
            GetSystemFirmwareTable(
                FIRMWARE_TABLE_PROVIDER(ACPI_FIRMWARE_TABLE_PROVIDER),
                sig,
                None,
            )
        };
        if size == 0 || size > 16 * 1024 * 1024 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        // SAFETY: `buf` is uniquely owned and sized exactly to `size` bytes.
        let written = unsafe {
            GetSystemFirmwareTable(
                FIRMWARE_TABLE_PROVIDER(ACPI_FIRMWARE_TABLE_PROVIDER),
                sig,
                Some(&mut buf),
            )
        };
        if written == 0 || written > size {
            return None;
        }
        buf.truncate(written as usize);
        Some(buf)
    }
}

/// No-op ACPI table provider for deterministic unit tests without host DSDT coupling.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopAcpiTableProvider;

impl AcpiTableProvider for NoopAcpiTableProvider {
    fn get_acpi_table(&self, _signature: &[u8; 4]) -> Option<Vec<u8>> {
        None
    }
}

/// Parses an AML `DefOpRegion` (`0x5B 0x80 <NameSeg>`) in SystemMemory space (`0x00`).
pub fn find_region_base_in_dsdt(dsdt: &[u8], name: &[u8; 4]) -> Option<u64> {
    if dsdt.len() < 16 {
        return None;
    }
    let needle = [0x5Bu8, 0x80, name[0], name[1], name[2], name[3]];
    let end = dsdt.len().checked_sub(needle.len() + 2)?;
    for i in 0..=end {
        if dsdt[i..i + needle.len()] != needle {
            continue;
        }
        let mut p = i + needle.len();
        if p >= dsdt.len() {
            return None;
        }
        let region_space = dsdt[p];
        p += 1;
        if region_space != 0 {
            continue; // SystemMemory only
        }
        if let Some(base) = read_aml_integer(dsdt, &mut p) {
            return Some(base);
        }
    }
    None
}

fn read_aml_integer(data: &[u8], p: &mut usize) -> Option<u64> {
    let op = *data.get(*p)?;
    *p += 1;
    if op <= 0x09 {
        return Some(op as u64);
    }
    let size = match op {
        0x0A => 1,
        0x0B => 2,
        0x0C => 4,
        0x0E => 8,
        _ => return None,
    };
    let slice = data.get(*p..*p + size)?;
    *p += size;
    let mut result = 0u64;
    for (i, &b) in slice.iter().enumerate() {
        result |= (b as u64) << (8 * i);
    }
    Some(result)
}

/// Acer ERM4 profile table (`"Predator"` signature at base, mode DB/CT/CP at `base + 0xA4..0xC4`).
#[derive(Debug, Default)]
pub struct AcerErm4Table {
    resolved_base: Option<u64>,
}

impl AcerErm4Table {
    pub fn new() -> Self {
        Self {
            resolved_base: None,
        }
    }

    pub fn resolved_base(&self) -> Option<u64> {
        self.resolved_base
    }

    pub fn base(&self) -> u64 {
        self.resolved_base.unwrap_or(ERM4_PHN16S_71_BASE)
    }

    pub fn set_base(&mut self, base_address: u64) {
        self.resolved_base = Some(base_address);
    }

    pub fn reset(&mut self) {
        self.resolved_base = None;
    }

    pub fn mode_db_offset(mode: u8) -> Option<u64> {
        match mode {
            0x00 => Some(0xA4),
            0x01 => Some(0xAC),
            0x04 => Some(0xB4),
            0x05 => Some(0xBC),
            0x06 => Some(0xC4),
            _ => None,
        }
    }

    pub fn profile_address(&self, mode: u8) -> Option<u64> {
        Self::mode_db_offset(mode).map(|off| self.base() + off)
    }

    pub fn has_predator_signature(
        memory: &dyn PhysicalMemoryByteAccess,
        base_address: u64,
    ) -> bool {
        const SIG: &[u8] = b"Predator";
        for (i, &expected) in SIG.iter().enumerate() {
            if memory.read_physical_byte(base_address + i as u64) != Some(expected) {
                return false;
            }
        }
        true
    }

    /// Resolves ERM4 via DSDT `OpRegion("ERM4")`, then candidate physical probes.
    pub fn try_resolve(
        &mut self,
        memory: &dyn PhysicalMemoryByteAccess,
        acpi: &dyn AcpiTableProvider,
    ) -> Option<u64> {
        if let Some(cached) = self.resolved_base {
            return Some(cached);
        }
        if let Some(dsdt) = acpi.get_acpi_table(b"DSDT")
            && let Some(from_dsdt) = find_region_base_in_dsdt(&dsdt, b"ERM4")
            && Self::has_predator_signature(memory, from_dsdt)
        {
            self.resolved_base = Some(from_dsdt);
            return Some(from_dsdt);
        }
        for &candidate in ERM4_CANDIDATE_BASES {
            if Self::has_predator_signature(memory, candidate) {
                self.resolved_base = Some(candidate);
                return Some(candidate);
            }
        }
        None
    }
}

/// Canonical PHN16S-71 (ZBJ-KQ EC 1.08 `B1:F8C7..F958`) ACTP code-to-wattage decoder.
pub const fn decode_phn16s71_actp_watts(actp: u8) -> Option<u32> {
    match actp {
        0x00 => Some(65),
        0x01 => Some(90),
        0x02 => Some(135),
        0x03 => Some(65),
        0x04 => Some(45),
        0x05 => Some(280),
        0x06 => Some(100),
        0x07 => Some(180),
        0x08 => Some(230),
        0x09 => Some(330),
        0x0A => Some(140),
        0x0B => Some(400),
        0x0C => Some(65),
        _ => None,
    }
}

/// Returns `true` only for models with a verified Quanta ACTP wattage decode table.
pub fn has_verified_quanta_actp_decode(model: Option<&str>) -> bool {
    let Some(m) = model else {
        return false;
    };
    let upper = m.to_ascii_uppercase();
    upper.contains("PHN16S-71")
}

/// Read-only ACTP diagnostic profile metadata for platforms whose raw code is observed
/// but whose writable apply/restore table is unverified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyActpDiagnosticProfile {
    pub model_id: &'static str,
    pub platform_name: &'static str,
    pub eram_base_address: u64,
    pub boot_policy_wattage_xram_address: u16,
    pub charger_input_current_xram_address: u16,
}

/// Known read-only ACTP diagnostic profiles.
pub const READ_ONLY_DIAGNOSTIC_PROFILES: &[ReadOnlyActpDiagnosticProfile] = &[
    ReadOnlyActpDiagnosticProfile {
        model_id: "PH16-73",
        platform_name: "Predator ZPC EC (Emira_ARX)",
        eram_base_address: ERAM_PHN16S_71_BASE,
        boot_policy_wattage_xram_address: 0x012E,
        charger_input_current_xram_address: 0x05DE,
    },
    ReadOnlyActpDiagnosticProfile {
        model_id: "PH18-73",
        platform_name: "Predator ZPD EC (Vantage_ARX)",
        eram_base_address: ERAM_PHN16S_71_BASE,
        boot_policy_wattage_xram_address: 0x012E,
        charger_input_current_xram_address: 0x05DE,
    },
    ReadOnlyActpDiagnosticProfile {
        model_id: "PHN16-71",
        platform_name: "Predator Compass EC",
        eram_base_address: ERAM_PHN16_71_BASE,
        boot_policy_wattage_xram_address: 0x012E,
        charger_input_current_xram_address: 0x05DE,
    },
];

pub fn find_read_only_diagnostic_profile(
    model: Option<&str>,
) -> Option<&'static ReadOnlyActpDiagnosticProfile> {
    let m = model?.trim();
    if m.is_empty() {
        return None;
    }
    let upper = m.to_ascii_uppercase();
    READ_ONLY_DIAGNOSTIC_PROFILES
        .iter()
        .find(|p| upper.contains(p.model_id))
}

/// Discovered ERAM region result with provenance evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedEramRegion {
    pub base_address: u64,
    pub evidence: String,
}

/// Stateful ERAM window resolver (avoids global mutable cache coupling between tests).
#[derive(Debug, Default)]
pub struct AcerEramRegion {
    resolved_base: Option<u64>,
}

impl AcerEramRegion {
    pub fn new() -> Self {
        Self {
            resolved_base: None,
        }
    }

    pub fn resolved_base(&self) -> Option<u64> {
        self.resolved_base
    }

    pub fn set_base(&mut self, base_address: u64) {
        self.resolved_base = Some(base_address);
    }

    pub fn reset(&mut self) {
        self.resolved_base = None;
    }

    /// Structural plausibility check: ERAM window must accept reads at ACTP and neighbor
    /// a Predator ERM4 signature (or decode a valid PHN16S-71 ACTP code).
    pub fn is_plausible_eram_base(memory: &dyn PhysicalMemoryByteAccess, eram_base: u64) -> bool {
        let Some(actp) = memory.read_physical_byte(eram_base + ERAM_ACTP_OFFSET as u64) else {
            return false;
        };
        if let Some(erm4) = eram_base.checked_sub(0x100)
            && AcerErm4Table::has_predator_signature(memory, erm4)
        {
            return true;
        }
        decode_phn16s71_actp_watts(actp).is_some()
    }

    /// Locate ERAM via DSDT `OpRegion("ERAM")`, then known candidate bases.
    pub fn try_resolve(
        &mut self,
        memory: &dyn PhysicalMemoryByteAccess,
        acpi: &dyn AcpiTableProvider,
    ) -> Option<ResolvedEramRegion> {
        if let Some(cached) = self.resolved_base {
            return Some(ResolvedEramRegion {
                base_address: cached,
                evidence: format!("Cached ERAM 0x{cached:08X}"),
            });
        }
        if let Some(dsdt) = acpi.get_acpi_table(b"DSDT")
            && let Some(from_dsdt) = find_region_base_in_dsdt(&dsdt, b"ERAM")
            && Self::is_plausible_eram_base(memory, from_dsdt)
        {
            self.resolved_base = Some(from_dsdt);
            return Some(ResolvedEramRegion {
                base_address: from_dsdt,
                evidence: format!("DSDT ERAM OpRegion 0x{from_dsdt:08X}"),
            });
        }
        for &candidate in ERAM_CANDIDATE_BASES {
            if Self::is_plausible_eram_base(memory, candidate) {
                self.resolved_base = Some(candidate);
                return Some(ResolvedEramRegion {
                    base_address: candidate,
                    evidence: format!("Candidate ERAM probe 0x{candidate:08X}"),
                });
            }
        }
        None
    }

    /// Resolves `ERAM + ACTP_OFFSET` with evidence string.
    pub fn try_resolve_actp_address(
        &mut self,
        memory: &dyn PhysicalMemoryByteAccess,
        acpi: &dyn AcpiTableProvider,
    ) -> Option<(u64, String)> {
        let resolved = self.try_resolve(memory, acpi)?;
        let actp_addr = resolved.base_address + ERAM_ACTP_OFFSET as u64;
        let evidence = format!(
            "{}; ACTP @ +0x{ERAM_ACTP_OFFSET:02X} = 0x{actp_addr:08X}",
            resolved.evidence
        );
        Some((actp_addr, evidence))
    }

    /// Resolves the ERAM SystemMemory base and requires a neighboring Predator ERM4 signature.
    pub fn try_resolve_verified(
        &mut self,
        memory: &dyn PhysicalMemoryByteAccess,
        acpi: &dyn AcpiTableProvider,
        model: Option<&str>,
    ) -> Option<ResolvedEramRegion> {
        if let Some(resolved) = self.try_resolve(memory, acpi)
            && let Some(erm4) = resolved.base_address.checked_sub(0x100)
            && AcerErm4Table::has_predator_signature(memory, erm4)
        {
            return Some(ResolvedEramRegion {
                base_address: resolved.base_address,
                evidence: format!(
                    "{}; Predator ERM4 signature verified at 0x{erm4:08X}",
                    resolved.evidence
                ),
            });
        }

        if let Some(m) = model
            && m.to_ascii_uppercase().contains("PHN16S-71")
            && AcerErm4Table::has_predator_signature(memory, ERM4_PHN16S_71_BASE)
        {
            return Some(ResolvedEramRegion {
                base_address: ERAM_PHN16S_71_BASE,
                evidence: "PHN16S-71 model hint + catalog ERAM 0xFE800500 with Predator signature"
                    .to_string(),
            });
        }

        if let Some(profile) = find_read_only_diagnostic_profile(model)
            && let Some(erm4) = profile.eram_base_address.checked_sub(0x100)
            && AcerErm4Table::has_predator_signature(memory, erm4)
        {
            return Some(ResolvedEramRegion {
                base_address: profile.eram_base_address,
                evidence: format!(
                    "{} read-only diagnostic hint + catalog ERAM 0x{:08X} with Predator signature",
                    profile.model_id, profile.eram_base_address
                ),
            });
        }

        None
    }
}

/// Physical power inlet reported by verified Predator EUBC arbitration (`0x0B4D`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum PowerInletKind {
    #[default]
    Unknown = 0,
    Battery = 1,
    UsbCPd = 2,
    Barrel = 3,
}

/// Read-only Fixed Supply USB-C PD contract decoded from verified EUBC registers.
#[derive(Debug, Clone, PartialEq)]
pub struct UsbCPdContractTelemetry {
    pub active_port: Option<u8>,
    pub voltage_volts: Option<f64>,
    pub current_amps: Option<f64>,
    pub negotiated_watts: Option<u32>,
    pub is_valid: bool,
    pub invalid_reason: Option<String>,
}

/// Coherent EC power-inlet snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct EcPowerInletTelemetry {
    pub supported: bool,
    pub inlet: PowerInletKind,
    pub raw_source_code: Option<u8>,
    pub raw_source_mirror: Option<u8>,
    pub source_mirror_matches: bool,
    pub decision_trace_code: Option<u8>,
    pub port0_attached: bool,
    pub port1_attached: bool,
    pub contract: UsbCPdContractTelemetry,
    pub detail: Option<String>,
}

impl EcPowerInletTelemetry {
    pub fn unsupported(detail: impl Into<String>) -> Self {
        let msg = detail.into();
        Self {
            supported: false,
            inlet: PowerInletKind::Unknown,
            raw_source_code: None,
            raw_source_mirror: None,
            source_mirror_matches: false,
            decision_trace_code: None,
            port0_attached: false,
            port1_attached: false,
            contract: UsbCPdContractTelemetry {
                active_port: None,
                voltage_volts: None,
                current_amps: None,
                negotiated_watts: None,
                is_valid: false,
                invalid_reason: Some(msg.clone()),
            },
            detail: Some(msg),
        }
    }
}

/// Pure decode and consistency rules for Predator EUBC power-inlet telemetry (`0x0B4D`/`0x0B4A`).
#[derive(Debug, Default)]
pub struct EcPowerInletTelemetrySelection;

impl EcPowerInletTelemetrySelection {
    pub const SOURCE_BATTERY: u8 = 0;
    pub const SOURCE_USB_C_PORT0: u8 = 1;
    pub const SOURCE_USB_C_PORT1: u8 = 2;
    pub const SOURCE_BARREL: u8 = 3;

    pub const VOLTAGE_LSB_VOLTS: f64 = 0.05;
    pub const CURRENT_LSB_AMPS: f64 = 0.01;
    pub const MAX_CONTRACT_WATTS_DELTA: f64 = 1.0;

    pub const fn to_ac_battery_kind(inlet: PowerInletKind) -> PowerSourceKind {
        match inlet {
            PowerInletKind::Battery => PowerSourceKind::Battery,
            PowerInletKind::Barrel | PowerInletKind::UsbCPd => PowerSourceKind::Ac,
            PowerInletKind::Unknown => PowerSourceKind::Unknown,
        }
    }

    pub const fn decode_inlet(source_code: u8) -> PowerInletKind {
        match source_code {
            Self::SOURCE_BATTERY => PowerInletKind::Battery,
            Self::SOURCE_USB_C_PORT0 | Self::SOURCE_USB_C_PORT1 => PowerInletKind::UsbCPd,
            Self::SOURCE_BARREL => PowerInletKind::Barrel,
            _ => PowerInletKind::Unknown,
        }
    }

    pub const fn decode_active_usbc_port(source_code: u8) -> Option<u8> {
        match source_code {
            Self::SOURCE_USB_C_PORT0 => Some(0),
            Self::SOURCE_USB_C_PORT1 => Some(1),
            _ => None,
        }
    }

    pub const fn is_port_attached(pd_status: u8) -> bool {
        (pd_status & 0x01) != 0
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_contract(
        source_code: u8,
        pd0_status: u8,
        pd1_status: u8,
        port0_current_raw: u16,
        port0_voltage_raw: u16,
        port1_current_raw: u16,
        port1_voltage_raw: u16,
        tcp0_watts: u8,
        tcp1_watts: u8,
    ) -> UsbCPdContractTelemetry {
        let Some(port) = Self::decode_active_usbc_port(source_code) else {
            return UsbCPdContractTelemetry {
                active_port: None,
                voltage_volts: None,
                current_amps: None,
                negotiated_watts: None,
                is_valid: false,
                invalid_reason: Some("Active source is not USB-C PD".to_string()),
            };
        };

        let attached = if port == 0 {
            Self::is_port_attached(pd0_status)
        } else {
            Self::is_port_attached(pd1_status)
        };
        if !attached {
            return UsbCPdContractTelemetry {
                active_port: Some(port),
                voltage_volts: None,
                current_amps: None,
                negotiated_watts: None,
                is_valid: false,
                invalid_reason: Some(format!(
                    "USB-C port {port} is active in 0x0B4D but attach bit is clear"
                )),
            };
        }

        let (i_raw, v_raw, tcp) = if port == 0 {
            (port0_current_raw, port0_voltage_raw, tcp0_watts)
        } else {
            (port1_current_raw, port1_voltage_raw, tcp1_watts)
        };

        if i_raw == 0 && v_raw == 0 && tcp == 0 {
            return UsbCPdContractTelemetry {
                active_port: Some(port),
                voltage_volts: None,
                current_amps: None,
                negotiated_watts: None,
                is_valid: false,
                invalid_reason: Some(
                    "USB-C port attached but negotiated Fixed Supply fields are zero".to_string(),
                ),
            };
        }

        let volts = v_raw as f64 * Self::VOLTAGE_LSB_VOLTS;
        let amps = i_raw as f64 * Self::CURRENT_LSB_AMPS;
        let calc_watts = volts * amps;
        let mut negotiated = tcp as u32;

        if tcp == 0 && calc_watts > 0.0 {
            negotiated = calc_watts.round_ties_even() as u32;
        }

        if tcp > 0
            && calc_watts > 0.0
            && (tcp as f64 - calc_watts).abs() > Self::MAX_CONTRACT_WATTS_DELTA
        {
            // Renegotiation / torn snapshot: do not publish partial V/I/W.
            return UsbCPdContractTelemetry {
                active_port: Some(port),
                voltage_volts: None,
                current_amps: None,
                negotiated_watts: None,
                is_valid: false,
                invalid_reason: Some(format!(
                    "TCP watts ({tcp}) disagree with V×I ({calc_watts:.1} W)"
                )),
            };
        }

        if negotiated == 0 || negotiated > 240 {
            return UsbCPdContractTelemetry {
                active_port: Some(port),
                voltage_volts: None,
                current_amps: None,
                negotiated_watts: None,
                is_valid: false,
                invalid_reason: Some(
                    "Negotiated wattage out of Fixed Supply display range".to_string(),
                ),
            };
        }

        UsbCPdContractTelemetry {
            active_port: Some(port),
            voltage_volts: Some(volts),
            current_amps: Some(amps),
            negotiated_watts: Some(negotiated),
            is_valid: true,
            invalid_reason: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn assemble(
        source_code: u8,
        source_mirror: u8,
        decision_trace: u8,
        pd0_status: u8,
        pd1_status: u8,
        port0_current_raw: u16,
        port0_voltage_raw: u16,
        port1_current_raw: u16,
        port1_voltage_raw: u16,
        tcp0_watts: u8,
        tcp1_watts: u8,
    ) -> EcPowerInletTelemetry {
        let mirror_matches = source_code == source_mirror;
        let inlet = Self::decode_inlet(source_code);

        if !mirror_matches {
            let detail =
                format!("0x0B4D (0x{source_code:02X}) != mirror 0x0B4A (0x{source_mirror:02X})");
            return EcPowerInletTelemetry {
                supported: true,
                inlet: PowerInletKind::Unknown,
                raw_source_code: Some(source_code),
                raw_source_mirror: Some(source_mirror),
                source_mirror_matches: false,
                decision_trace_code: Some(decision_trace),
                port0_attached: Self::is_port_attached(pd0_status),
                port1_attached: Self::is_port_attached(pd1_status),
                contract: UsbCPdContractTelemetry {
                    active_port: None,
                    voltage_volts: None,
                    current_amps: None,
                    negotiated_watts: None,
                    is_valid: false,
                    invalid_reason: Some(detail.clone()),
                },
                detail: Some(detail),
            };
        }

        let contract = if inlet == PowerInletKind::UsbCPd {
            Self::build_contract(
                source_code,
                pd0_status,
                pd1_status,
                port0_current_raw,
                port0_voltage_raw,
                port1_current_raw,
                port1_voltage_raw,
                tcp0_watts,
                tcp1_watts,
            )
        } else {
            UsbCPdContractTelemetry {
                active_port: None,
                voltage_volts: None,
                current_amps: None,
                negotiated_watts: None,
                is_valid: false,
                invalid_reason: Some("Not a USB-C active source".to_string()),
            }
        };

        let detail = (inlet == PowerInletKind::Unknown)
            .then(|| format!("Unrecognized power-source code 0x{source_code:02X}"));

        EcPowerInletTelemetry {
            supported: true,
            inlet,
            raw_source_code: Some(source_code),
            raw_source_mirror: Some(source_mirror),
            source_mirror_matches: true,
            decision_trace_code: Some(decision_trace),
            port0_attached: Self::is_port_attached(pd0_status),
            port1_attached: Self::is_port_attached(pd1_status),
            contract,
            detail,
        }
    }

    pub fn format_inlet_label(inlet: PowerInletKind, contract: &UsbCPdContractTelemetry) -> String {
        match inlet {
            PowerInletKind::Battery => "Battery".to_string(),
            PowerInletKind::Barrel => "Barrel adapter".to_string(),
            PowerInletKind::UsbCPd => match contract.active_port {
                Some(p) if contract.is_valid && contract.negotiated_watts.is_some() => {
                    format!(
                        "USB-C PD (Port {p}, {} W contract)",
                        contract.negotiated_watts.unwrap()
                    )
                }
                Some(p) => format!("USB-C PD (Port {p})"),
                None => "USB-C PD".to_string(),
            },
            PowerInletKind::Unknown => "Unknown / unavailable".to_string(),
        }
    }
}

/// Validation status for decoded ERAM 0.125 W power words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum EramPowerReadingStatus {
    #[default]
    Unavailable = 0,
    Valid = 1,
    OutOfRange = 2,
}

/// Decodes a raw big-endian ERAM power staging word (0.125 W LSB) with range guards.
/// Panther Lake raw bytes such as `0x3002` (1536.25 W), `0x8002` (4096.25 W), and `0x7807`
/// (3840.875 W) are classified as [`EramPowerReadingStatus::OutOfRange`] with `None`.
pub fn try_decode_eram_power_watts(raw_word: Option<u16>) -> (EramPowerReadingStatus, Option<f64>) {
    let Some(raw) = raw_word else {
        return (EramPowerReadingStatus::Unavailable, None);
    };
    let decoded = ((raw as f64 * 0.125) * 10.0).round_ties_even() / 10.0;
    if !(MIN_PLAUSIBLE_ERAM_POWER_WATTS..=MAX_PLAUSIBLE_ERAM_POWER_WATTS).contains(&decoded) {
        return (EramPowerReadingStatus::OutOfRange, None);
    }
    (EramPowerReadingStatus::Valid, Some(decoded))
}

/// Coherent Direct EC thermal/fan snapshot from verified Predator ERAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EcThermalTelemetry {
    pub cpu_temp_c: Option<i32>,
    pub gpu_temp_c: Option<i32>,
    pub cpu_rpm: Option<u32>,
    pub gpu_rpm: Option<u32>,
    pub fan_stage: Option<u8>,
    pub dgpu_active: bool,
}

/// Keyboard backlight diagnostic register bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EcBacklightRegisters {
    pub enabled_flag: bool,
    pub active_flag: bool,
    pub brightness_step: u8,
    pub pwm_brightness_percent: u8,
    pub configured_timeout_seconds: u8,
    pub remaining_countdown_seconds: u8,
    pub wake_reload_flag: bool,
}

/// Pack readings from the verified ERAM battery block.
#[derive(Debug, Clone, PartialEq)]
pub struct EcBatterySnapshot {
    pub battery_temperature_c: Option<f64>,
    pub battery_voltage_mv: Option<u16>,
    pub battery_current_ma: Option<i16>,
    pub battery_cell_voltages_mv: Vec<u16>,
}

/// Read-only diagnostics snapshot for verified Acer/ITE EC XRAM/ERAM fields.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EcDiagnosticsSnapshot {
    pub vgaf_dgpu_active: Option<bool>,
    pub umas_flag: Option<bool>,
    pub raw_actp_code: Option<u8>,
    pub adapter_wattage_watts: Option<u32>,
    pub firmware_calculated_adapter_watts: Option<u16>,
    pub charger_input_current_register: Option<u16>,
    pub ec_requested_pl1_watts: Option<f64>,
    pub ec_requested_pl2_watts: Option<f64>,
    pub platform_peci_limit_08c2_raw: Option<u16>,
    pub platform_peci_limit_08c4_raw: Option<u16>,
    pub platform_peci_limit_08c6_raw: Option<u16>,
    pub hybrid_peci_limit_05a4_raw: Option<u16>,
    pub hybrid_power_throttled: Option<bool>,
    pub active_fan_stage: Option<u8>,
    pub cpu_temperature_c: Option<i32>,
    pub gpu_temperature_c: Option<i32>,
    pub cpu_fan_rpm: Option<u32>,
    pub gpu_fan_rpm: Option<u32>,
    pub battery_temperature_c: Option<f64>,
    pub battery_voltage_mv: Option<u16>,
    pub battery_current_ma: Option<i16>,
    pub battery_cell_voltages_mv: Vec<u16>,
    pub ec_chip_id: Option<String>,
    pub access_mechanism: Option<String>,
    pub backlight_registers: Option<EcBacklightRegisters>,
    pub power_inlet: Option<EcPowerInletTelemetry>,
    pub ec_requested_pl1_raw: Option<u16>,
    pub ec_requested_pl2_raw: Option<u16>,
    pub ec_requested_pl1_status: EramPowerReadingStatus,
    pub ec_requested_pl2_status: EramPowerReadingStatus,
}

/// Strictly read-only ZPC ACTP diagnostic snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadOnlyActpDiagnosticSnapshot {
    pub model_id: &'static str,
    pub platform_name: &'static str,
    pub actp_physical_address: u64,
    pub raw_actp_code: Option<u8>,
    pub boot_policy_adapter_watts: Option<u16>,
    pub charger_input_current_register: Option<u16>,
    pub power_inlet: Option<EcPowerInletTelemetry>,
    pub is_writable: bool,
    pub status: String,
}

/// Torn-read-safe big-endian 16-bit ERAM read (up to 3 double-read stability attempts).
pub fn try_read_eram_u16_be(memory: &dyn PhysicalMemoryByteAccess, address: u64) -> Option<u16> {
    for _ in 0..3 {
        let hi1 = memory.read_physical_byte(address)?;
        let lo1 = memory.read_physical_byte(address + 1)?;
        let hi2 = memory.read_physical_byte(address)?;
        let lo2 = memory.read_physical_byte(address + 1)?;
        if hi1 == hi2 && lo1 == lo2 {
            return Some(((hi1 as u16) << 8) | (lo1 as u16));
        }
    }
    None
}

/// Torn-read-safe little-endian 16-bit ERAM read (up to 3 double-read stability attempts).
pub fn try_read_eram_u16_le(memory: &dyn PhysicalMemoryByteAccess, address: u64) -> Option<u16> {
    for _ in 0..3 {
        let lo1 = memory.read_physical_byte(address)?;
        let hi1 = memory.read_physical_byte(address + 1)?;
        let lo2 = memory.read_physical_byte(address)?;
        let hi2 = memory.read_physical_byte(address + 1)?;
        if lo1 == lo2 && hi1 == hi2 {
            return Some((lo1 as u16) | ((hi1 as u16) << 8));
        }
    }
    None
}

/// Read-only diagnostics and telemetry reader for verified Acer/ITE EC XRAM/ERAM fields.
#[derive(Debug, Default)]
pub struct EcDiagnosticsReader;

impl EcDiagnosticsReader {
    pub fn try_read_power_inlet_telemetry(
        memory: &dyn PhysicalMemoryByteAccess,
        acpi: &dyn AcpiTableProvider,
        resolver: &mut AcerEramRegion,
        model: Option<&str>,
    ) -> Result<EcPowerInletTelemetry, EcPowerInletTelemetry> {
        let Some(region) = resolver.try_resolve_verified(memory, acpi, model) else {
            return Err(EcPowerInletTelemetry::unsupported(
                "Predator EUBC power-inlet telemetry unavailable",
            ));
        };
        let eubc = region.base_address + EUBC_OFFSET_FROM_ERAM;
        let read_be16_stable = |off: u8| -> Option<u16> {
            for _ in 0..3 {
                let hi1 = memory.read_physical_byte(eubc + off as u64)?;
                let lo1 = memory.read_physical_byte(eubc + off as u64 + 1)?;
                let hi2 = memory.read_physical_byte(eubc + off as u64)?;
                let lo2 = memory.read_physical_byte(eubc + off as u64 + 1)?;
                if hi1 == hi2 && lo1 == lo2 {
                    return Some(((hi1 as u16) << 8) | (lo1 as u16));
                }
            }
            None
        };
        let read_u8_stable = |off: u8| -> Option<u8> {
            for _ in 0..3 {
                let a = memory.read_physical_byte(eubc + off as u64)?;
                let b = memory.read_physical_byte(eubc + off as u64)?;
                if a == b {
                    return Some(a);
                }
            }
            None
        };

        let (
            Some(source),
            Some(mirror),
            Some(trace),
            Some(pd0),
            Some(pd1),
            Some(tcp0),
            Some(tcp1),
            Some(i0),
            Some(v0),
            Some(i1),
            Some(v1),
        ) = (
            read_u8_stable(EUBC_ACTIVE_SOURCE),
            read_u8_stable(EUBC_SOURCE_MIRROR),
            read_u8_stable(EUBC_DECISION_TRACE),
            read_u8_stable(EUBC_PD0_STATUS),
            read_u8_stable(EUBC_PD1_STATUS),
            read_u8_stable(EUBC_TCP0),
            read_u8_stable(EUBC_TCP1),
            read_be16_stable(EUBC_PORT0_CURRENT),
            read_be16_stable(EUBC_PORT0_VOLTAGE),
            read_be16_stable(EUBC_PORT1_CURRENT),
            read_be16_stable(EUBC_PORT1_VOLTAGE),
        )
        else {
            return Err(EcPowerInletTelemetry::unsupported(
                "EUBC power-inlet registers unread",
            ));
        };

        Ok(EcPowerInletTelemetrySelection::assemble(
            source, mirror, trace, pd0, pd1, i0, v0, i1, v1, tcp0, tcp1,
        ))
    }

    pub fn try_read_thermal_telemetry_eram(
        memory: &dyn PhysicalMemoryByteAccess,
        acpi: &dyn AcpiTableProvider,
        resolver: &mut AcerEramRegion,
        model: Option<&str>,
    ) -> Option<EcThermalTelemetry> {
        let region = resolver.try_resolve_verified(memory, acpi, model)?;
        let base = region.base_address;
        let flags = memory.read_physical_byte(base + ERAM_FLAGS_OFFSET as u64)?;
        Self::read_thermal_at(memory, base, flags)
    }

    fn read_thermal_at(
        memory: &dyn PhysicalMemoryByteAccess,
        base: u64,
        flags: u8,
    ) -> Option<EcThermalTelemetry> {
        let dgpu_active = (flags & VGAF_BIT) != 0;

        let cpu_temp_c = memory
            .read_physical_byte(base + ERAM_CPU_TEMP_OFFSET as u64)
            .filter(|&v| v > 0 && v <= 125)
            .map(|v| v as i32);

        let gpu_temp_c = if dgpu_active {
            memory
                .read_physical_byte(base + ERAM_GPU_TEMP_OFFSET as u64)
                .filter(|&v| v > 0 && v <= 125)
                .map(|v| v as i32)
        } else {
            None
        };

        let fan_stage = memory
            .read_physical_byte(base + ERAM_FAN_STAGE_OFFSET as u64)
            .filter(|&v| v <= 11);

        let cpu_rpm = try_read_eram_u16_be(memory, base + ERAM_CPU_FAN_RPM_OFFSET as u64)
            .filter(|&v| v <= 15_000)
            .map(|v| v as u32);

        let gpu_rpm = try_read_eram_u16_be(memory, base + ERAM_GPU_FAN_RPM_OFFSET as u64)
            .filter(|&v| v <= 15_000)
            .map(|v| v as u32);

        if cpu_temp_c.is_none() && cpu_rpm.is_none() && gpu_rpm.is_none() {
            return None;
        }

        Some(EcThermalTelemetry {
            cpu_temp_c,
            gpu_temp_c,
            cpu_rpm,
            gpu_rpm,
            fan_stage,
            dgpu_active,
        })
    }

    pub fn try_read_fan_rpms_eram(
        memory: &dyn PhysicalMemoryByteAccess,
        acpi: &dyn AcpiTableProvider,
        resolver: &mut AcerEramRegion,
        model: Option<&str>,
    ) -> Option<(u32, u32)> {
        let thermal = Self::try_read_thermal_telemetry_eram(memory, acpi, resolver, model)?;
        Some((thermal.cpu_rpm?, thermal.gpu_rpm?))
    }

    /// Read the pack block at a verified ERAM base.
    pub fn read_battery_details(
        memory: &dyn PhysicalMemoryByteAccess,
        eram_base: u64,
    ) -> EcBatterySnapshot {
        let voltage_mv =
            try_read_eram_u16_le(memory, eram_base + ERAM_BATTERY_VOLTAGE_OFFSET as u64)
                .filter(|&mv| (1_000..=30_000).contains(&mv));
        let current_ma = if voltage_mv.is_some() {
            try_read_eram_u16_le(memory, eram_base + ERAM_BATTERY_CURRENT_OFFSET as u64)
                .map(|raw| raw as i16)
        } else {
            None
        };
        let mut cells = Vec::with_capacity(4);
        for i in 0..4u64 {
            if let Some(cell) =
                try_read_eram_u16_le(memory, eram_base + ERAM_CELL1_OFFSET as u64 + i * 2)
                && (1_500..=5_000).contains(&cell)
            {
                cells.push(cell);
            }
        }
        let temp_c = try_read_eram_u16_le(memory, eram_base + ERAM_BATTERY_TEMP_OFFSET as u64)
            .and_then(|raw| {
                let c = raw as f64 / 10.0 - 273.15;
                (-20.0..=100.0)
                    .contains(&c)
                    .then(|| (c * 10.0).round_ties_even() / 10.0)
            });
        EcBatterySnapshot {
            battery_temperature_c: temp_c,
            battery_voltage_mv: voltage_mv,
            battery_current_ma: current_ma,
            battery_cell_voltages_mv: cells,
        }
    }

    pub fn try_read_zpc_actp_diagnostic(
        memory: &dyn PhysicalMemoryByteAccess,
        acpi: &dyn AcpiTableProvider,
        resolver: &mut AcerEramRegion,
        model: Option<&str>,
        read_xram_be16: Option<&dyn Fn(u16) -> Option<u16>>,
        read_xram_le16: Option<&dyn Fn(u16) -> Option<u16>>,
    ) -> Option<ReadOnlyActpDiagnosticSnapshot> {
        let profile = find_read_only_diagnostic_profile(model)?;
        let region = resolver.try_resolve_verified(memory, acpi, model)?;
        let actp_addr = region.base_address + ERAM_ACTP_OFFSET as u64;
        let raw_actp = memory.read_physical_byte(actp_addr);

        let boot_policy = read_xram_be16
            .and_then(|f| f(profile.boot_policy_wattage_xram_address))
            .filter(|&v| v > 0 && v <= 1000);
        let charger_staging =
            read_xram_le16.and_then(|f| f(profile.charger_input_current_xram_address));

        let inlet = Self::try_read_power_inlet_telemetry(memory, acpi, resolver, model).ok();
        let actp_text = raw_actp
            .map(|c| format!("0x{c:02X} (unverified decode)"))
            .unwrap_or_else(|| "unread".to_string());
        let boot_text = boot_policy
            .map(|w| format!("{w} W"))
            .unwrap_or_else(|| "unread".to_string());
        let charger_text = charger_staging
            .map(|v| v.to_string())
            .unwrap_or_else(|| "unread".to_string());
        let inlet_text = inlet
            .as_ref()
            .filter(|i| i.supported)
            .map(|i| EcPowerInletTelemetrySelection::format_inlet_label(i.inlet, &i.contract))
            .unwrap_or_else(|| "unavailable".to_string());

        Some(ReadOnlyActpDiagnosticSnapshot {
            model_id: profile.model_id,
            platform_name: profile.platform_name,
            actp_physical_address: actp_addr,
            raw_actp_code: raw_actp,
            boot_policy_adapter_watts: boot_policy,
            charger_input_current_register: charger_staging,
            power_inlet: inlet,
            is_writable: false,
            status: format!(
                "Read-only ({}): ACTP@0x{actp_addr:08X}={actp_text}, boot policy 0x{:04X}={boot_text}, charger 0x{:04X}={charger_text}, inlet={inlet_text}; writes disabled.",
                profile.platform_name,
                profile.boot_policy_wattage_xram_address,
                profile.charger_input_current_xram_address
            ),
        })
    }

    pub fn read_snapshot(
        backend: &DriverBackend,
        acpi: &dyn AcpiTableProvider,
        resolver: &mut AcerEramRegion,
        model: Option<&str>,
    ) -> EcDiagnosticsSnapshot {
        use crate::driver_abi::CpuDriverBackend as _;
        if !backend.is_initialized() {
            return EcDiagnosticsSnapshot::default();
        }

        let mut snap = EcDiagnosticsSnapshot::default();
        let mut mechanisms = Vec::with_capacity(2);

        if let Some(chip) = backend.try_read_ite_ec_chip_id() {
            snap.ec_chip_id = Some(format!(
                "ITE IT{:04X} (0x{:04X})",
                chip.chip_id, chip.chip_id
            ));
        }

        let verified_region = resolver.try_resolve_verified(backend, acpi, model);
        if let Some(region) = &verified_region {
            let base = region.base_address;
            mechanisms.push(format!("ERAM MMIO (0x{base:08X})"));

            if let Some(flags) = backend.read_physical_byte(base + ERAM_FLAGS_OFFSET as u64) {
                snap.vgaf_dgpu_active = Some((flags & VGAF_BIT) != 0);
                snap.umas_flag = Some((flags & UMAS_BIT) != 0);
                if let Some(thermal) = Self::read_thermal_at(backend, base, flags) {
                    snap.cpu_temperature_c = thermal.cpu_temp_c;
                    snap.gpu_temperature_c = thermal.gpu_temp_c;
                    snap.active_fan_stage = thermal.fan_stage;
                    snap.cpu_fan_rpm = thermal.cpu_rpm;
                    snap.gpu_fan_rpm = thermal.gpu_rpm;
                }
            }

            if let Some(code) = backend.read_physical_byte(base + ERAM_ACTP_OFFSET as u64) {
                snap.raw_actp_code = Some(code);
                if has_verified_quanta_actp_decode(model) {
                    snap.adapter_wattage_watts = decode_phn16s71_actp_watts(code);
                }
            }

            snap.ec_requested_pl1_raw =
                try_read_eram_u16_be(backend, base + ERAM_PL1_OFFSET as u64);
            let (s1, w1) = try_decode_eram_power_watts(snap.ec_requested_pl1_raw);
            snap.ec_requested_pl1_status = s1;
            snap.ec_requested_pl1_watts = w1;

            snap.ec_requested_pl2_raw =
                try_read_eram_u16_be(backend, base + ERAM_PL2_OFFSET as u64);
            let (s2, w2) = try_decode_eram_power_watts(snap.ec_requested_pl2_raw);
            snap.ec_requested_pl2_status = s2;
            snap.ec_requested_pl2_watts = w2;

            if let Some(raw_05a4) =
                try_read_eram_u16_be(backend, base + ERAM_HYBRID_PECI_LIMIT_OFFSET as u64)
                && raw_05a4 > 0
            {
                snap.hybrid_peci_limit_05a4_raw = Some(raw_05a4);
            }

            let pack = Self::read_battery_details(backend, base);
            snap.battery_temperature_c = pack.battery_temperature_c;
            snap.battery_voltage_mv = pack.battery_voltage_mv;
            snap.battery_current_ma = pack.battery_current_ma;
            snap.battery_cell_voltages_mv = pack.battery_cell_voltages_mv;

            if snap.ec_chip_id.is_some() {
                mechanisms.push("ITE EC2I".to_string());

                if let Ok(xram_13c) = backend.try_read_ite_ec_xram_byte(XRAM_HYBRID_THROTTLE) {
                    snap.hybrid_power_throttled = Some((xram_13c & HYBRID_THROTTLE_BIT) != 0);
                }

                let mut w_bytes = [0u8; 2];
                if backend
                    .try_read_ite_ec_xram_bytes(XRAM_ADAPTER_WATTAGE, &mut w_bytes)
                    .is_ok()
                {
                    let w = ((w_bytes[0] as u16) << 8) | (w_bytes[1] as u16);
                    if w > 0 && w <= 1000 {
                        snap.firmware_calculated_adapter_watts = Some(w);
                    }
                }
                if backend
                    .try_read_ite_ec_xram_bytes(XRAM_CHARGER_INPUT_CURRENT, &mut w_bytes)
                    .is_ok()
                {
                    snap.charger_input_current_register =
                        Some((w_bytes[0] as u16) | ((w_bytes[1] as u16) << 8));
                }
                for (addr, dst) in [
                    (
                        XRAM_PLATFORM_PECI_08C2,
                        &mut snap.platform_peci_limit_08c2_raw,
                    ),
                    (
                        XRAM_PLATFORM_PECI_08C4,
                        &mut snap.platform_peci_limit_08c4_raw,
                    ),
                    (
                        XRAM_PLATFORM_PECI_08C6,
                        &mut snap.platform_peci_limit_08c6_raw,
                    ),
                ] {
                    if backend
                        .try_read_ite_ec_xram_bytes(addr, &mut w_bytes)
                        .is_ok()
                    {
                        let raw = ((w_bytes[0] as u16) << 8) | (w_bytes[1] as u16);
                        if raw > 0 {
                            *dst = Some(raw);
                        }
                    }
                }

                snap.backlight_registers = Self::try_read_backlight_registers(backend, base);
            }
        }

        if let Ok(inlet) = Self::try_read_power_inlet_telemetry(backend, acpi, resolver, model) {
            snap.power_inlet = Some(inlet);
        }

        if !mechanisms.is_empty() {
            snap.access_mechanism = Some(mechanisms.join(" + "));
        }
        snap
    }

    pub fn try_read_backlight_registers(
        backend: &DriverBackend,
        eram_base: u64,
    ) -> Option<EcBacklightRegisters> {
        let kbd_flags =
            backend.read_physical_byte(eram_base + ERAM_BACKLIGHT_FLAGS_OFFSET as u64)?;
        let kbd_timeout =
            backend.read_physical_byte(eram_base + ERAM_BACKLIGHT_TIMEOUT_OFFSET as u64)?;
        let wake_flags = backend.read_physical_byte(eram_base + ERAM_WAKE_FLAGS_OFFSET as u64)?;
        let step = backend
            .try_read_ite_ec_xram_byte(XRAM_BACKLIGHT_STEP)
            .ok()?;
        let pwm = backend.try_read_ite_ec_xram_byte(XRAM_BACKLIGHT_PWM).ok()?;
        let countdown = backend
            .try_read_ite_ec_xram_byte(XRAM_BACKLIGHT_COUNTDOWN)
            .ok()?;

        Some(EcBacklightRegisters {
            enabled_flag: (kbd_flags & 0x01) != 0,
            active_flag: (kbd_flags & 0x02) != 0,
            brightness_step: step,
            pwm_brightness_percent: pwm,
            configured_timeout_seconds: kbd_timeout,
            remaining_countdown_seconds: countdown,
            wake_reload_flag: (wake_flags & 0x08) != 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_abi::{DEFAULT_SERVICE_NAME, FakeDriverDeviceOps};
    use std::sync::{Arc, Mutex};

    fn seed_predator_erm4(ops: &mut FakeDriverDeviceOps, base: u64) {
        ops.seed_physical_bytes(base, b"Predator");
    }

    #[test]
    fn panther_lake_out_of_range_eram_bytes_never_return_bogus_watts() {
        // Observed Panther Lake FPACE_PTB ERAM bytes: 0x3002 (1536.25 W), 0x8002 (4096.25 W), 0x7807 (3840.875 W).
        assert_eq!(
            try_decode_eram_power_watts(Some(0x3002)),
            (EramPowerReadingStatus::OutOfRange, None)
        );
        assert_eq!(
            try_decode_eram_power_watts(Some(0x8002)),
            (EramPowerReadingStatus::OutOfRange, None)
        );
        assert_eq!(
            try_decode_eram_power_watts(Some(0x7807)),
            (EramPowerReadingStatus::OutOfRange, None)
        );
        assert_eq!(
            try_decode_eram_power_watts(Some(0x0000)),
            (EramPowerReadingStatus::OutOfRange, None)
        );
        assert_eq!(
            try_decode_eram_power_watts(None),
            (EramPowerReadingStatus::Unavailable, None)
        );
        // Valid 85 W = 680 * 0.125.
        assert_eq!(
            try_decode_eram_power_watts(Some(680)),
            (EramPowerReadingStatus::Valid, Some(85.0))
        );
    }

    #[test]
    fn eubc_power_inlet_contract_and_mirror_mismatch() {
        // Battery -> USB-C Port 1 (20 V, 5 A, 100 W).
        let usb = EcPowerInletTelemetrySelection::assemble(
            EcPowerInletTelemetrySelection::SOURCE_USB_C_PORT1,
            EcPowerInletTelemetrySelection::SOURCE_USB_C_PORT1,
            0x17,
            0,
            0x89,
            0,
            0,
            500,
            400,
            0,
            100,
        );
        assert!(usb.supported);
        assert_eq!(usb.inlet, PowerInletKind::UsbCPd);
        assert_eq!(
            EcPowerInletTelemetrySelection::to_ac_battery_kind(usb.inlet),
            PowerSourceKind::Ac
        );
        assert!(usb.contract.is_valid);
        assert_eq!(usb.contract.active_port, Some(1));
        assert_eq!(usb.contract.negotiated_watts, Some(100));
        assert_eq!(
            EcPowerInletTelemetrySelection::format_inlet_label(usb.inlet, &usb.contract),
            "USB-C PD (Port 1, 100 W contract)"
        );

        // Mirror mismatch yields Unknown without stale contract.
        let mismatch = EcPowerInletTelemetrySelection::assemble(
            EcPowerInletTelemetrySelection::SOURCE_USB_C_PORT1,
            EcPowerInletTelemetrySelection::SOURCE_BARREL,
            0x17,
            0,
            0x89,
            0,
            0,
            500,
            400,
            0,
            100,
        );
        assert_eq!(mismatch.inlet, PowerInletKind::Unknown);
        assert!(!mismatch.source_mirror_matches);
        assert!(!mismatch.contract.is_valid);
        assert!(mismatch.detail.unwrap().contains("0x0B4D"));

        // Torn renegotiation (TCP=65 vs V*I=100) rejected.
        let torn = EcPowerInletTelemetrySelection::build_contract(
            EcPowerInletTelemetrySelection::SOURCE_USB_C_PORT1,
            0,
            0x89,
            0,
            0,
            500,
            400,
            0,
            65,
        );
        assert!(!torn.is_valid);
        assert_eq!(torn.negotiated_watts, None);
        assert!(torn.invalid_reason.unwrap().contains("disagree"));
    }

    #[test]
    fn dsdt_aml_op_region_parser_finds_system_memory_base() {
        let dsdt: Vec<u8> = vec![
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            // DefOpRegion("ERAM", SystemMemory, 0xFE800500)
            0x5B, 0x80, b'E', b'R', b'A', b'M', 0x00, 0x0C, 0x00, 0x05, 0x80, 0xFE, 0x00, 0x00,
        ];
        assert_eq!(find_region_base_in_dsdt(&dsdt, b"ERAM"), Some(0xFE80_0500));
        assert_eq!(find_region_base_in_dsdt(&dsdt, b"ERM4"), None);
    }

    #[test]
    fn panther_lake_snapshot_guards_power_and_rejects_non_ite_super_io() {
        let mut fake = FakeDriverDeviceOps::new_running();
        fake.port_2e_regs.insert(0x20, 0x13);
        fake.port_2e_regs.insert(0x21, 0x67);
        fake.port_4e_regs.insert(0x20, 0xFF);
        fake.port_4e_regs.insert(0x21, 0xFF);

        seed_predator_erm4(&mut fake, ERM4_PHN16S_71_BASE);
        fake.seed_physical_bytes(ERAM_PHN16S_71_BASE + 0x14, &[0x30, 0x02, 0x80, 0x02]);
        fake.seed_physical_bytes(ERAM_PHN16S_71_BASE + 0xA4, &[0x78, 0x07]);
        fake.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x4E, 0x10);
        fake.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x55, 0x00);
        fake.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x58, 40);
        fake.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x59, 36);
        fake.seed_physical_bytes(ERAM_PHN16S_71_BASE + 0x5C, &[0x00, 0x00]);
        fake.seed_physical_bytes(ERAM_PHN16S_71_BASE + 0x6A, &[0x00, 0x00]);
        fake.physical_bytes.insert(ERAM_PHN16S_71_BASE + 0x6D, 0x08);

        let eubc = ERAM_PHN16S_71_BASE + EUBC_OFFSET_FROM_ERAM;
        fake.physical_bytes.insert(eubc + 0x16, 0);
        fake.physical_bytes.insert(eubc + 0x27, 0);
        fake.seed_physical_bytes(eubc + 0x40, &[0u8; 10]);
        fake.physical_bytes
            .insert(eubc + 0x4A, EcPowerInletTelemetrySelection::SOURCE_BARREL);
        fake.physical_bytes.insert(eubc + 0x4C, 0);
        fake.physical_bytes
            .insert(eubc + 0x4D, EcPowerInletTelemetrySelection::SOURCE_BARREL);

        let backend =
            DriverBackend::new(DEFAULT_SERVICE_NAME, Arc::new(Mutex::new(fake)), None).unwrap();
        backend.initialize(false).unwrap();
        let mut resolver = AcerEramRegion::new();

        let snap = EcDiagnosticsReader::read_snapshot(
            &backend,
            &NoopAcpiTableProvider,
            &mut resolver,
            Some("Predator PHN16S-I51"),
        );
        assert_eq!(snap.ec_chip_id, None);
        assert_eq!(
            snap.access_mechanism.as_deref(),
            Some("ERAM MMIO (0xFE800500)")
        );
        assert_eq!(snap.raw_actp_code, Some(0x08));
        assert_eq!(snap.adapter_wattage_watts, None); // Unverified decode for PHN16S-I51
        assert_eq!(snap.ec_requested_pl1_raw, Some(0x3002));
        assert_eq!(snap.ec_requested_pl2_raw, Some(0x8002));
        assert_eq!(
            snap.ec_requested_pl1_status,
            EramPowerReadingStatus::OutOfRange
        );
        assert_eq!(
            snap.ec_requested_pl2_status,
            EramPowerReadingStatus::OutOfRange
        );
        assert_eq!(snap.ec_requested_pl1_watts, None);
        assert_eq!(snap.ec_requested_pl2_watts, None);
        assert_eq!(snap.hybrid_peci_limit_05a4_raw, Some(0x7807));
        assert_eq!(snap.power_inlet.unwrap().inlet, PowerInletKind::Barrel);
    }

    #[test]
    fn it5570_xram_reader_verifies_chip_id() {
        let mut good = FakeDriverDeviceOps::new_running();
        good.enable_ite_super_io(0x5570, false);
        good.ec_xram.insert(0x0800, 0xAB);
        good.ec_xram.insert(0x0801, 0xCD);
        let b_good =
            DriverBackend::new(DEFAULT_SERVICE_NAME, Arc::new(Mutex::new(good)), None).unwrap();
        b_good.initialize(false).unwrap();
        let mut out = [0u8; 2];
        let chip = read_it5570_xram_bytes(&b_good, 0x0800, &mut out).unwrap();
        assert_eq!(chip.chip_id, IT5570_CHIP_ID);
        assert_eq!(out, [0xAB, 0xCD]);

        let mut wrong = FakeDriverDeviceOps::new_running();
        wrong.enable_ite_super_io(0x8528, false);
        let b_wrong =
            DriverBackend::new(DEFAULT_SERVICE_NAME, Arc::new(Mutex::new(wrong)), None).unwrap();
        b_wrong.initialize(false).unwrap();
        assert!(read_it5570_xram_byte(&b_wrong, 0x0800).is_err());
    }
}
