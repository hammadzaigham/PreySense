//! Pure ERAM/XRAM decoding and thermal/power-inlet selection rules matching
//! `EcDiagnosticsReader.cs`, `EcPowerInletTelemetry.cs`, and
//! `EcThermalTelemetrySelection.cs`. Zero live hardware access.

use preysense_contracts::PowerSourceKind;

use super::actp_profiles::{
    ACTP_OFFSET, ERAM_CANDIDATE_BASES, FanReferenceIdentity, MACAN_ACTP_PROFILE,
    PHN16S71_ERAM_BASE, ReadOnlyActpDiagnosticProfile, decode_phn16s71_actp_watts,
    has_verified_quanta_actp_decode, matches_macan, try_get_read_only_diagnostic_profile,
};

// ERAM/XRAM register constants (shared with `preysense_defs`).
pub const XRAM_ADAPTER_WATTAGE: u16 = 0x012E;
pub const XRAM_HYBRID_THROTTLE: u16 = 0x013C;
pub const XRAM_CHARGER_INPUT_CURRENT: u16 = preysense_defs::registers::xram::CHARGER_STAGING;
pub const XRAM_PLATFORM_PECI_08C2: u16 = 0x08C2;
pub const XRAM_PLATFORM_PECI_08C4: u16 = 0x08C4;
pub const XRAM_PLATFORM_PECI_08C6: u16 = 0x08C6;
pub const XRAM_BACKLIGHT_STEP: u16 = 0x032F;
pub const XRAM_BACKLIGHT_COUNTDOWN: u16 = 0x0A0A;
pub const XRAM_BACKLIGHT_PWM: u16 = 0x0F44;

pub const ERAM_PL1_OFFSET: u64 = preysense_defs::registers::eram::PL1_OFFSET as u64;
pub const ERAM_PL2_OFFSET: u64 = preysense_defs::registers::eram::PL2_OFFSET as u64;
pub const ERAM_CELL1_OFFSET: u64 = 0x22;
pub const ERAM_BACKLIGHT_FLAGS_OFFSET: u64 = 0x48;
pub const ERAM_FLAGS_OFFSET: u64 = preysense_defs::registers::eram::FLAGS_OFFSET as u64;
pub const ERAM_FAN_STAGE_OFFSET: u64 = preysense_defs::registers::eram::FAN_STAGE_OFFSET as u64;
pub const ERAM_CPU_TEMP_OFFSET: u64 = preysense_defs::registers::eram::CPU_TEMP_OFFSET as u64;
pub const ERAM_GPU_TEMP_OFFSET: u64 = preysense_defs::registers::eram::GPU_TEMP_OFFSET as u64;
pub const ERAM_CPU_FAN_RPM_OFFSET: u64 = preysense_defs::registers::eram::CPU_FAN_RPM_OFFSET as u64;
pub const ERAM_WAKE_FLAGS_OFFSET: u64 = 0x61;
pub const ERAM_GPU_FAN_RPM_OFFSET: u64 = preysense_defs::registers::eram::GPU_FAN_RPM_OFFSET as u64;
pub const ERAM_BATTERY_TEMP_OFFSET: u64 = 0x7A;
pub const ERAM_BATTERY_CURRENT_OFFSET: u64 = 0x7E;
pub const ERAM_BATTERY_VOLTAGE_OFFSET: u64 = 0x82;
pub const ERAM_HYBRID_PECI_LIMIT_OFFSET: u64 = 0xA4;
pub const ERAM_BACKLIGHT_TIMEOUT_OFFSET: u64 = 0xF2;

pub const HYBRID_THROTTLE_BIT: u8 = 0x20;
pub const VGAF_BIT: u8 = 0x10;
pub const UMAS_BIT: u8 = 0x40;

pub const MIN_PLAUSIBLE_ERAM_POWER_WATTS: f64 = 5.0;
pub const MAX_PLAUSIBLE_ERAM_POWER_WATTS: f64 = 500.0;

pub const EUBC_OFFSET_FROM_ERAM: u64 =
    preysense_defs::registers::eram::EUBC_OFFSET_FROM_ERAM as u64;
const EUBC_PD0_STATUS: u64 = 0x16;
const EUBC_PD1_STATUS: u64 = 0x27;
const EUBC_PORT0_CURRENT: u64 = 0x40;
const EUBC_PORT1_CURRENT: u64 = 0x42;
const EUBC_PORT0_VOLTAGE: u64 = 0x44;
const EUBC_PORT1_VOLTAGE: u64 = 0x46;
const EUBC_TCP0: u64 = 0x48;
const EUBC_TCP1: u64 = 0x49;
const EUBC_SOURCE_MIRROR: u64 = 0x4A;
const EUBC_DECISION_TRACE: u64 = 0x4C;
const EUBC_ACTIVE_SOURCE: u64 = 0x4D;

pub const SOURCE_BATTERY: u8 = 0;
pub const SOURCE_USBC_PORT0: u8 = 1;
pub const SOURCE_USBC_PORT1: u8 = 2;
pub const SOURCE_BARREL: u8 = 3;

pub const USBC_VOLTAGE_LSB_VOLTS: f64 = 0.05;
pub const USBC_CURRENT_LSB_AMPS: f64 = 0.01;
pub const MAX_CONTRACT_WATTS_DELTA: f64 = 1.0;

/// Read-only physical memory access abstraction (`IPhysicalMemoryByteAccess`).
pub trait PhysicalMemoryByteAccess {
    fn read_physical_byte(&self, address: u64) -> Option<u8>;
}

/// Read-only ITE EC2I / XRAM access abstraction.
pub trait EcXramReader {
    fn read_chip_id(&self) -> Option<u16>;
    fn read_xram_byte(&self, address: u16) -> Option<u8>;
    fn read_xram_bytes(&self, address: u16, len: usize) -> Option<Vec<u8>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EramPowerReadingStatus {
    #[default]
    Unavailable = 0,
    Valid = 1,
    OutOfRange = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PowerInletKind {
    #[default]
    Unknown = 0,
    Battery = 1,
    UsbCPd = 2,
    Barrel = 3,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UsbCPdContractTelemetry {
    pub active_port: Option<i32>,
    pub voltage_volts: Option<f64>,
    pub current_amps: Option<f64>,
    pub negotiated_watts: Option<i32>,
    pub is_valid: bool,
    pub invalid_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EcBacklightRegisters {
    pub enabled_flag: bool,
    pub active_flag: bool,
    pub brightness_step: i32,
    pub pwm_brightness_percent: i32,
    pub configured_timeout_seconds: i32,
    pub remaining_countdown_seconds: i32,
    pub wake_reload_flag: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EcThermalTelemetry {
    pub cpu_temp_c: Option<i32>,
    pub gpu_temp_c: Option<i32>,
    pub cpu_rpm: Option<i32>,
    pub gpu_rpm: Option<i32>,
    pub fan_stage: Option<i32>,
    pub dgpu_active: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EcDiagnosticsSnapshot {
    pub vgaf_dgpu_active: Option<bool>,
    pub umas_flag: Option<bool>,
    pub raw_actp_code: Option<u8>,
    pub adapter_wattage_watts: Option<i32>,
    pub firmware_calculated_adapter_watts: Option<i32>,
    pub charger_input_current_register: Option<i32>,
    pub ec_requested_pl1_watts: Option<f64>,
    pub ec_requested_pl2_watts: Option<f64>,
    pub platform_peci_limit_08c2_raw: Option<i32>,
    pub platform_peci_limit_08c4_raw: Option<i32>,
    pub platform_peci_limit_08c6_raw: Option<i32>,
    pub hybrid_peci_limit_05a4_raw: Option<i32>,
    pub hybrid_power_throttled: Option<bool>,
    pub active_fan_stage: Option<i32>,
    pub cpu_temperature_c: Option<i32>,
    pub gpu_temperature_c: Option<i32>,
    pub cpu_fan_rpm: Option<i32>,
    pub gpu_fan_rpm: Option<i32>,
    pub battery_temperature_c: Option<f64>,
    pub battery_voltage_mv: Option<i32>,
    pub battery_current_ma: Option<i32>,
    pub battery_cell_voltages_mv: Vec<i32>,
    pub ec_chip_id: Option<String>,
    pub access_mechanism: Option<String>,
    pub backlight_registers: Option<EcBacklightRegisters>,
    pub power_inlet: Option<EcPowerInletTelemetry>,
    pub ec_requested_pl1_raw: Option<u16>,
    pub ec_requested_pl2_raw: Option<u16>,
    pub ec_requested_pl1_status: EramPowerReadingStatus,
    pub ec_requested_pl2_status: EramPowerReadingStatus,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReadOnlyActpDiagnosticSnapshot {
    pub model_id: String,
    pub platform_name: String,
    pub actp_physical_address: u64,
    pub raw_actp_code: Option<u8>,
    pub boot_policy_adapter_watts: Option<i32>,
    pub charger_input_current_register: Option<i32>,
    pub power_inlet: Option<EcPowerInletTelemetry>,
    pub is_writable: bool,
    pub status: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanRpmSelection {
    pub cpu: Option<i32>,
    pub gpu: Option<i32>,
    pub used_ec: bool,
    pub used_wmi: bool,
}

// --- Pure ERAM power decoding ---

/// Decodes a raw 16-bit big-endian ERAM power word (0.125 W LSB), enforcing
/// `[5.0, 500.0]` W plausibility bounds. Values such as Panther Lake `FPACE_PTB`
/// `0x3002` (1536.2 W) and `0x8002` (4096.2 W) return `OutOfRange` with `None`
/// wattage so callers preserve the raw word without treating it as valid power.
pub fn try_decode_eram_power_watts(raw_word: Option<u16>) -> (EramPowerReadingStatus, Option<f64>) {
    let Some(raw) = raw_word else {
        return (EramPowerReadingStatus::Unavailable, None);
    };
    let decoded = ((f64::from(raw) * 0.125) * 10.0).round_ties_even() / 10.0;
    if !(MIN_PLAUSIBLE_ERAM_POWER_WATTS..=MAX_PLAUSIBLE_ERAM_POWER_WATTS).contains(&decoded) {
        return (EramPowerReadingStatus::OutOfRange, None);
    }
    (EramPowerReadingStatus::Valid, Some(decoded))
}

/// Computes `max(cells) - min(cells)` in millivolts when at least 2 cells exist.
pub fn cell_voltage_difference_mv(cells: &[i32]) -> Option<i32> {
    if cells.len() < 2 {
        return None;
    }
    let min = cells.iter().copied().min()?;
    let max = cells.iter().copied().max()?;
    Some(max - min)
}

// --- Predator ERM4 signature & ERAM discovery ---

pub fn has_predator_erm4_signature<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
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

pub fn has_predator_signature_for_telemetry<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
    eram_base: u64,
) -> bool {
    eram_base >= 0x100 && has_predator_erm4_signature(memory, eram_base - 0x100)
}

/// Resolves a verified Predator ERAM base using a neighboring `ERM4` `"Predator"`
/// signature (a readable address alone is never sufficient).
pub fn try_resolve_verified_predator_eram_base<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
    model: &str,
) -> Option<(u64, String)> {
    for candidate in ERAM_CANDIDATE_BASES {
        if memory.read_physical_byte(candidate + ACTP_OFFSET).is_some()
            && has_predator_erm4_signature(memory, candidate - 0x100)
        {
            return Some((
                candidate,
                format!(
                    "Candidate ERAM probe 0x{candidate:08X}; Predator ERM4 signature verified at 0x{:08X}",
                    candidate - 0x100
                ),
            ));
        }
    }
    if preysense_defs::contains_ignore_ascii_case(model, "PHN16S-71")
        && has_predator_erm4_signature(memory, PHN16S71_ERAM_BASE - 0x100)
    {
        return Some((
            PHN16S71_ERAM_BASE,
            "PHN16S-71 model hint + catalog ERAM 0xFE800500 with Predator signature".into(),
        ));
    }
    if let Some(ro) = try_get_read_only_diagnostic_profile(model)
        && has_predator_erm4_signature(memory, ro.eram_base_address - 0x100)
    {
        return Some((
            ro.eram_base_address,
            format!(
                "{} read-only diagnostic hint + catalog ERAM 0x{:08X} with Predator signature",
                ro.model_id, ro.eram_base_address
            ),
        ));
    }
    None
}

// --- Coherent multi-byte reads ---

pub fn read_eram_u16_be<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
    address: u64,
) -> Option<u16> {
    for _ in 0..3 {
        let hi1 = memory.read_physical_byte(address)?;
        let lo1 = memory.read_physical_byte(address + 1)?;
        let hi2 = memory.read_physical_byte(address)?;
        let lo2 = memory.read_physical_byte(address + 1)?;
        if hi1 == hi2 && lo1 == lo2 {
            return Some(u16::from_be_bytes([hi1, lo1]));
        }
    }
    None
}

pub fn read_eram_u16_le<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
    address: u64,
) -> Option<u16> {
    for _ in 0..3 {
        let lo1 = memory.read_physical_byte(address)?;
        let hi1 = memory.read_physical_byte(address + 1)?;
        let lo2 = memory.read_physical_byte(address)?;
        let hi2 = memory.read_physical_byte(address + 1)?;
        if lo1 == lo2 && hi1 == hi2 {
            return Some(u16::from_le_bytes([lo1, hi1]));
        }
    }
    None
}

// --- EUBC Power-Inlet Telemetry ---

pub const fn to_ac_battery_kind(inlet: PowerInletKind) -> PowerSourceKind {
    match inlet {
        PowerInletKind::Battery => PowerSourceKind::Battery,
        PowerInletKind::Barrel | PowerInletKind::UsbCPd => PowerSourceKind::Ac,
        PowerInletKind::Unknown => PowerSourceKind::Unknown,
    }
}

pub const fn decode_inlet(source_code: u8) -> PowerInletKind {
    match source_code {
        SOURCE_BATTERY => PowerInletKind::Battery,
        SOURCE_USBC_PORT0 | SOURCE_USBC_PORT1 => PowerInletKind::UsbCPd,
        SOURCE_BARREL => PowerInletKind::Barrel,
        _ => PowerInletKind::Unknown,
    }
}

pub const fn decode_active_usbc_port(source_code: u8) -> Option<i32> {
    match source_code {
        SOURCE_USBC_PORT0 => Some(0),
        SOURCE_USBC_PORT1 => Some(1),
        _ => None,
    }
}

pub const fn is_port_attached(pd_status: u8) -> bool {
    (pd_status & 0x01) != 0
}

#[allow(clippy::too_many_arguments)]
pub fn build_usbc_pd_contract(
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
    let Some(port) = decode_active_usbc_port(source_code) else {
        return UsbCPdContractTelemetry {
            active_port: None,
            voltage_volts: None,
            current_amps: None,
            negotiated_watts: None,
            is_valid: false,
            invalid_reason: Some("Active source is not USB-C PD".into()),
        };
    };
    let attached = if port == 0 {
        is_port_attached(pd0_status)
    } else {
        is_port_attached(pd1_status)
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
                "USB-C port attached but negotiated Fixed Supply fields are zero".into(),
            ),
        };
    }
    let volts = f64::from(v_raw) * USBC_VOLTAGE_LSB_VOLTS;
    let amps = f64::from(i_raw) * USBC_CURRENT_LSB_AMPS;
    let calc_watts = volts * amps;
    let negotiated = if tcp == 0 && calc_watts > 0.0 {
        calc_watts.round_ties_even() as i32
    } else {
        i32::from(tcp)
    };
    if tcp > 0 && calc_watts > 0.0 && (f64::from(tcp) - calc_watts).abs() > MAX_CONTRACT_WATTS_DELTA
    {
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
    if negotiated <= 0 || negotiated > 240 {
        return UsbCPdContractTelemetry {
            active_port: Some(port),
            voltage_volts: None,
            current_amps: None,
            negotiated_watts: None,
            is_valid: false,
            invalid_reason: Some("Negotiated wattage out of Fixed Supply display range".into()),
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
pub fn assemble_power_inlet_telemetry(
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
    let port0_attached = is_port_attached(pd0_status);
    let port1_attached = is_port_attached(pd1_status);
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
            port0_attached,
            port1_attached,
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
    let inlet = decode_inlet(source_code);
    let contract = if inlet == PowerInletKind::UsbCPd {
        build_usbc_pd_contract(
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
            invalid_reason: Some("Not a USB-C active source".into()),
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
        port0_attached,
        port1_attached,
        contract,
        detail,
    }
}

pub fn format_inlet_label(inlet: PowerInletKind, contract: &UsbCPdContractTelemetry) -> String {
    match inlet {
        PowerInletKind::Battery => "Battery".into(),
        PowerInletKind::Barrel => "Barrel adapter".into(),
        PowerInletKind::UsbCPd => match contract.active_port {
            Some(p) if contract.is_valid => match contract.negotiated_watts {
                Some(w) => format!("USB-C PD (Port {p}, {w} W contract)"),
                None => format!("USB-C PD (Port {p})"),
            },
            Some(p) => format!("USB-C PD (Port {p})"),
            None => "USB-C PD".into(),
        },
        PowerInletKind::Unknown => "Unknown / unavailable".into(),
    }
}

// --- Pure ERAM/XRAM snapshot readers ---

pub fn read_actp_diagnostic<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
    eram_base: u64,
    model: &str,
) -> (Option<u8>, Option<i32>) {
    let Some(code) = memory.read_physical_byte(eram_base + ACTP_OFFSET) else {
        return (None, None);
    };
    let verified = has_verified_quanta_actp_decode(model);
    (
        Some(code),
        verified.then(|| decode_phn16s71_actp_watts(code)).flatten(),
    )
}

pub fn try_read_power_inlet_telemetry<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
    model: &str,
) -> Result<EcPowerInletTelemetry, EcPowerInletTelemetry> {
    let Some((eram_base, _)) = try_resolve_verified_predator_eram_base(memory, model) else {
        return Err(EcPowerInletTelemetry::unsupported(
            "Predator EUBC power-inlet telemetry unavailable",
        ));
    };
    let eubc = eram_base + EUBC_OFFSET_FROM_ERAM;
    let read_be16_stable = |off: u64| -> Option<u16> {
        for _ in 0..3 {
            let hi1 = memory.read_physical_byte(eubc + off)?;
            let lo1 = memory.read_physical_byte(eubc + off + 1)?;
            let hi2 = memory.read_physical_byte(eubc + off)?;
            let lo2 = memory.read_physical_byte(eubc + off + 1)?;
            if hi1 == hi2 && lo1 == lo2 {
                return Some(u16::from_be_bytes([hi1, lo1]));
            }
        }
        None
    };
    let read_u8_stable = |off: u64| -> Option<u8> {
        for _ in 0..3 {
            let a = memory.read_physical_byte(eubc + off)?;
            let b = memory.read_physical_byte(eubc + off)?;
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
    Ok(assemble_power_inlet_telemetry(
        source, mirror, trace, pd0, pd1, i0, v0, i1, v1, tcp0, tcp1,
    ))
}

pub fn try_read_thermal_telemetry_eram<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
    model: &str,
) -> Option<EcThermalTelemetry> {
    let (eram_base, _) = try_resolve_verified_predator_eram_base(memory, model)?;
    let flags = memory.read_physical_byte(eram_base + ERAM_FLAGS_OFFSET)?;
    let dgpu_active = (flags & VGAF_BIT) != 0;
    let cpu_temp_c = memory
        .read_physical_byte(eram_base + ERAM_CPU_TEMP_OFFSET)
        .filter(|&v| v > 0 && v <= 125)
        .map(i32::from);
    let gpu_temp_c = if dgpu_active {
        memory
            .read_physical_byte(eram_base + ERAM_GPU_TEMP_OFFSET)
            .filter(|&v| v > 0 && v <= 125)
            .map(i32::from)
    } else {
        None
    };
    let fan_stage = memory
        .read_physical_byte(eram_base + ERAM_FAN_STAGE_OFFSET)
        .filter(|&v| v <= 11)
        .map(i32::from);
    let cpu_rpm = read_eram_u16_be(memory, eram_base + ERAM_CPU_FAN_RPM_OFFSET)
        .filter(|&v| v <= 15_000)
        .map(i32::from);
    let gpu_rpm = read_eram_u16_be(memory, eram_base + ERAM_GPU_FAN_RPM_OFFSET)
        .filter(|&v| v <= 15_000)
        .map(i32::from);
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

/// Reads Macan's independently observed GTMP without interpreting VGAF as GPU power state.
pub fn try_read_macan_gpu_temperature<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
    identity: &FanReferenceIdentity,
) -> Option<Option<i32>> {
    if !matches_macan(identity) || !has_predator_signature_for_telemetry(memory, PHN16S71_ERAM_BASE)
    {
        return None;
    }
    let temp = memory
        .read_physical_byte(PHN16S71_ERAM_BASE + ERAM_GPU_TEMP_OFFSET)
        .filter(|&v| v > 0 && v <= 125)
        .map(i32::from);
    Some(temp)
}

pub fn try_read_fan_rpms_eram<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
    model: &str,
) -> Option<(i32, i32)> {
    let thermal = try_read_thermal_telemetry_eram(memory, model)?;
    Some((thermal.cpu_rpm?, thermal.gpu_rpm?))
}

pub fn read_battery_details<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
    model: &str,
) -> (Option<f64>, Option<i32>, Option<i32>, Vec<i32>) {
    let Some((eram_base, _)) = try_resolve_verified_predator_eram_base(memory, model) else {
        return (None, None, None, Vec::new());
    };
    read_battery_block(memory, eram_base)
}

pub fn try_read_battery_temperature_c<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
    model: &str,
) -> Option<f64> {
    let (eram_base, _) = try_resolve_verified_predator_eram_base(memory, model)?;
    read_battery_temp_at(memory, eram_base)
}

fn read_battery_block<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
    eram_base: u64,
) -> (Option<f64>, Option<i32>, Option<i32>, Vec<i32>) {
    let voltage = read_eram_u16_le(memory, eram_base + ERAM_BATTERY_VOLTAGE_OFFSET)
        .filter(|&mv| (1000..=30_000).contains(&mv))
        .map(i32::from);
    let current = if voltage.is_some() {
        read_eram_u16_le(memory, eram_base + ERAM_BATTERY_CURRENT_OFFSET)
            .map(|raw| i32::from(raw as i16))
    } else {
        None
    };
    let mut cells = Vec::with_capacity(4);
    for i in 0..4u64 {
        if let Some(cell) = read_eram_u16_le(memory, eram_base + ERAM_CELL1_OFFSET + i * 2)
            && (1500..=5000).contains(&cell)
        {
            cells.push(i32::from(cell));
        }
    }
    (
        read_battery_temp_at(memory, eram_base),
        voltage,
        current,
        cells,
    )
}

fn read_battery_temp_at<M: PhysicalMemoryByteAccess + ?Sized>(
    memory: &M,
    eram_base: u64,
) -> Option<f64> {
    let raw = read_eram_u16_le(memory, eram_base + ERAM_BATTERY_TEMP_OFFSET)?;
    let temp_c = f64::from(raw) / 10.0 - 273.15;
    ((-20.0..=100.0).contains(&temp_c)).then(|| (temp_c * 10.0).round_ties_even() / 10.0)
}

pub fn try_read_backlight_registers<M, X>(
    memory: &M,
    xram: &X,
    eram_base: u64,
) -> Option<EcBacklightRegisters>
where
    M: PhysicalMemoryByteAccess + ?Sized,
    X: EcXramReader + ?Sized,
{
    let kbd_flags = memory.read_physical_byte(eram_base + ERAM_BACKLIGHT_FLAGS_OFFSET)?;
    let kbd_timeout = memory.read_physical_byte(eram_base + ERAM_BACKLIGHT_TIMEOUT_OFFSET)?;
    let wake_flags = memory.read_physical_byte(eram_base + ERAM_WAKE_FLAGS_OFFSET)?;
    let step = xram.read_xram_byte(XRAM_BACKLIGHT_STEP)?;
    let pwm = xram.read_xram_byte(XRAM_BACKLIGHT_PWM)?;
    let countdown = xram.read_xram_byte(XRAM_BACKLIGHT_COUNTDOWN)?;
    Some(EcBacklightRegisters {
        enabled_flag: (kbd_flags & 0x01) != 0,
        active_flag: (kbd_flags & 0x02) != 0,
        brightness_step: i32::from(step),
        pwm_brightness_percent: i32::from(pwm),
        configured_timeout_seconds: i32::from(kbd_timeout),
        remaining_countdown_seconds: i32::from(countdown),
        wake_reload_flag: (wake_flags & 0x08) != 0,
    })
}

pub fn try_read_zpc_actp_diagnostic<M, X>(
    memory: &M,
    xram: &X,
    model: &str,
    descriptor: Option<&'static ReadOnlyActpDiagnosticProfile>,
) -> Option<ReadOnlyActpDiagnosticSnapshot>
where
    M: PhysicalMemoryByteAccess + ?Sized,
    X: EcXramReader + ?Sized,
{
    let profile = descriptor.or_else(|| try_get_read_only_diagnostic_profile(model))?;
    let (eram_base, _) = try_resolve_verified_predator_eram_base(memory, model)?;
    if std::ptr::eq(profile, &MACAN_ACTP_PROFILE) && eram_base != profile.eram_base_address {
        return None;
    }
    let actp_address = eram_base + ACTP_OFFSET;
    let raw_actp = memory.read_physical_byte(actp_address);
    let boot_policy_watts = xram
        .read_xram_bytes(profile.boot_policy_wattage_xram_address, 2)
        .filter(|b| b.len() == 2)
        .map(|b| i32::from(u16::from_be_bytes([b[0], b[1]])))
        .filter(|&w| w > 0 && w <= 1000);
    let charger_staging = xram
        .read_xram_bytes(profile.charger_input_current_xram_address, 2)
        .filter(|b| b.len() == 2)
        .map(|b| i32::from(u16::from_le_bytes([b[0], b[1]])));
    let power_inlet = try_read_power_inlet_telemetry(memory, model).ok();

    let actp_text = raw_actp
        .map(|c| format!("0x{c:02X} (unverified decode)"))
        .unwrap_or_else(|| "unread".into());
    let boot_text = boot_policy_watts
        .map(|w| format!("{w} W"))
        .unwrap_or_else(|| "unread".into());
    let charger_text = charger_staging
        .map(|c| c.to_string())
        .unwrap_or_else(|| "unread".into());
    let inlet_text = power_inlet
        .as_ref()
        .filter(|i| i.supported)
        .map(|i| format_inlet_label(i.inlet, &i.contract))
        .unwrap_or_else(|| "unavailable".into());

    let status = format!(
        "Read-only ({}): ACTP@0x{actp_address:08X}={actp_text}, boot policy 0x{:04X}={boot_text}, charger 0x{:04X}={charger_text}, inlet={inlet_text}; writes disabled.",
        profile.platform_name,
        profile.boot_policy_wattage_xram_address,
        profile.charger_input_current_xram_address
    );

    Some(ReadOnlyActpDiagnosticSnapshot {
        model_id: profile.model_id.into(),
        platform_name: profile.platform_name.into(),
        actp_physical_address: actp_address,
        raw_actp_code: raw_actp,
        boot_policy_adapter_watts: boot_policy_watts,
        charger_input_current_register: charger_staging,
        power_inlet,
        is_writable: false,
        status,
    })
}

pub fn read_ec_diagnostics_snapshot<M, X>(
    memory: &M,
    xram: &X,
    model: &str,
) -> EcDiagnosticsSnapshot
where
    M: PhysicalMemoryByteAccess + ?Sized,
    X: EcXramReader + ?Sized,
{
    let mut snap = EcDiagnosticsSnapshot::default();
    let mut mechanisms = Vec::with_capacity(2);
    let chip_id = xram.read_chip_id();
    if let Some(id) = chip_id {
        snap.ec_chip_id = Some(format!("ITE IT{id:04X} (0x{id:04X})"));
    }

    if let Some((eram_base, _)) = try_resolve_verified_predator_eram_base(memory, model) {
        mechanisms.push(format!("ERAM MMIO (0x{eram_base:08X})"));
        if let Some(thermal) = try_read_thermal_telemetry_eram(memory, model) {
            snap.vgaf_dgpu_active = Some(thermal.dgpu_active);
            snap.cpu_temperature_c = thermal.cpu_temp_c;
            snap.gpu_temperature_c = thermal.gpu_temp_c;
            snap.active_fan_stage = thermal.fan_stage;
            snap.cpu_fan_rpm = thermal.cpu_rpm;
            snap.gpu_fan_rpm = thermal.gpu_rpm;
        }
        if let Some(flags) = memory.read_physical_byte(eram_base + ERAM_FLAGS_OFFSET) {
            snap.vgaf_dgpu_active.get_or_insert((flags & VGAF_BIT) != 0);
            snap.umas_flag = Some((flags & UMAS_BIT) != 0);
        }

        let (code, watts) = read_actp_diagnostic(memory, eram_base, model);
        snap.raw_actp_code = code;
        snap.adapter_wattage_watts = watts;

        snap.ec_requested_pl1_raw = read_eram_u16_be(memory, eram_base + ERAM_PL1_OFFSET);
        let (s1, w1) = try_decode_eram_power_watts(snap.ec_requested_pl1_raw);
        snap.ec_requested_pl1_status = s1;
        snap.ec_requested_pl1_watts = w1;

        snap.ec_requested_pl2_raw = read_eram_u16_be(memory, eram_base + ERAM_PL2_OFFSET);
        let (s2, w2) = try_decode_eram_power_watts(snap.ec_requested_pl2_raw);
        snap.ec_requested_pl2_status = s2;
        snap.ec_requested_pl2_watts = w2;

        snap.hybrid_peci_limit_05a4_raw =
            read_eram_u16_be(memory, eram_base + ERAM_HYBRID_PECI_LIMIT_OFFSET)
                .filter(|&v| v > 0)
                .map(i32::from);

        let (bt, bv, ba, cells) = read_battery_block(memory, eram_base);
        snap.battery_temperature_c = bt;
        snap.battery_voltage_mv = bv;
        snap.battery_current_ma = ba;
        snap.battery_cell_voltages_mv = cells;

        if chip_id.is_some() {
            mechanisms.push("ITE EC2I".into());
            snap.hybrid_power_throttled = xram
                .read_xram_byte(XRAM_HYBRID_THROTTLE)
                .map(|v| (v & HYBRID_THROTTLE_BIT) != 0);
            snap.firmware_calculated_adapter_watts = xram
                .read_xram_bytes(XRAM_ADAPTER_WATTAGE, 2)
                .filter(|b| b.len() == 2)
                .map(|b| i32::from(u16::from_be_bytes([b[0], b[1]])))
                .filter(|&w| w > 0 && w <= 1000);
            snap.charger_input_current_register = xram
                .read_xram_bytes(XRAM_CHARGER_INPUT_CURRENT, 2)
                .filter(|b| b.len() == 2)
                .map(|b| i32::from(u16::from_le_bytes([b[0], b[1]])));
            snap.platform_peci_limit_08c2_raw = xram
                .read_xram_bytes(XRAM_PLATFORM_PECI_08C2, 2)
                .filter(|b| b.len() == 2)
                .map(|b| i32::from(u16::from_be_bytes([b[0], b[1]])))
                .filter(|&v| v > 0);
            snap.platform_peci_limit_08c4_raw = xram
                .read_xram_bytes(XRAM_PLATFORM_PECI_08C4, 2)
                .filter(|b| b.len() == 2)
                .map(|b| i32::from(u16::from_be_bytes([b[0], b[1]])))
                .filter(|&v| v > 0);
            snap.platform_peci_limit_08c6_raw = xram
                .read_xram_bytes(XRAM_PLATFORM_PECI_08C6, 2)
                .filter(|b| b.len() == 2)
                .map(|b| i32::from(u16::from_be_bytes([b[0], b[1]])))
                .filter(|&v| v > 0);
        }

        snap.backlight_registers = try_read_backlight_registers(memory, xram, eram_base);
    }

    if let Ok(inlet) = try_read_power_inlet_telemetry(memory, model) {
        snap.power_inlet = Some(inlet);
    }

    if !mechanisms.is_empty() {
        snap.access_mechanism = Some(mechanisms.join(" + "));
    }
    snap
}

// --- Pure thermal telemetry selection rules (`EcThermalTelemetrySelection.cs`) ---

/// Prefer MSR Intel CPU package temperature; fall back to verified ERAM CTMP,
/// then WMI telemetry when unavailable.
pub fn prefer_cpu_temperature<F>(
    ec: Option<&EcThermalTelemetry>,
    package_temperature_c: Option<i32>,
    wmi_fallback: Option<F>,
) -> Option<i32>
where
    F: FnOnce() -> Option<i32>,
{
    if let Some(pkg) = package_temperature_c {
        return Some(pkg);
    }
    if let Some(ctmp) = ec.and_then(|t| t.cpu_temp_c) {
        return Some(ctmp);
    }
    if let Some(f) = wmi_fallback
        && let Some(wmi_temp) = f()
        && wmi_temp > 0
        && wmi_temp <= 125
    {
        return Some(wmi_temp);
    }
    None
}

/// Prefer NVIDIA GPU temperature when present; fall back to EC GTMP only when
/// VGAF indicated the dGPU is active (EC zeroes GTMP while asleep).
pub fn prefer_gpu_temperature(
    nvidia_temperature_c: Option<i32>,
    ec: Option<&EcThermalTelemetry>,
) -> Option<i32> {
    if let Some(nv) = nvidia_temperature_c.filter(|&v| v > 0) {
        return Some(nv);
    }
    if let Some(t) = ec
        && t.dgpu_active
        && let Some(gtmp) = t.gpu_temp_c.filter(|&v| v > 0)
    {
        return Some(gtmp);
    }
    None
}

/// Returns `Some(gtmp)` only for firmware-qualified temperature-only GPU
/// requests where VGAF=true and GTMP > 0; never treats VGAF=false as asleep.
pub fn try_select_qualified_ec_gpu_temperature(
    ec_gpu_temp_qualified: bool,
    gpu_temperature_only: bool,
    ec: Option<&EcThermalTelemetry>,
) -> Option<i32> {
    if ec_gpu_temp_qualified
        && gpu_temperature_only
        && let Some(t) = ec
        && t.dgpu_active
    {
        return t.gpu_temp_c.filter(|&v| v > 0);
    }
    None
}

/// Resolves CPU/GPU fan RPMs from a coherent EC snapshot, invoking
/// `wmi_fallback` only for missing channels.
pub fn prefer_fan_rpms<F>(
    ec: Option<&EcThermalTelemetry>,
    want_cpu: bool,
    want_gpu: bool,
    wmi_fallback: F,
) -> FanRpmSelection
where
    F: FnOnce(bool, bool) -> (Option<i32>, Option<i32>),
{
    let mut cpu = None;
    let mut gpu = None;
    let mut used_ec = false;
    if let Some(t) = ec {
        if want_cpu && let Some(rpm) = t.cpu_rpm {
            cpu = Some(rpm);
            used_ec = true;
        }
        if want_gpu && let Some(rpm) = t.gpu_rpm {
            gpu = Some(rpm);
            used_ec = true;
        }
    }
    let need_cpu = want_cpu && cpu.is_none();
    let need_gpu = want_gpu && gpu.is_none();
    let mut used_wmi = false;
    if need_cpu || need_gpu {
        let (wmi_cpu, wmi_gpu) = wmi_fallback(need_cpu, need_gpu);
        if need_cpu {
            cpu = wmi_cpu;
        }
        if need_gpu {
            gpu = wmi_gpu;
        }
        used_wmi = true;
    }
    FanRpmSelection {
        cpu,
        gpu,
        used_ec,
        used_wmi,
    }
}
