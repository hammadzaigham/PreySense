//! Port of `AdapterPowerLimitService.cs` — per-family ACTP / ProjectHook validation,
//! inlet independence rules, charger staging verification, and ZPC downshift recovery journal.

use crate::fans::references::{
    CompassFanReference, DiscoveryFanReference, EtronFanReference, MacanFanReference,
    ZpcFanReference, ZpdFanReference,
};
use crate::fans::registry::FanReferenceResolver;
use crate::fans::types::FanReferenceIdentity;

/// ACPI DSDT ERAM SystemMemory address for Predator PHN16S-71 ACTP (`0xFE800500 + 0x6D`).
pub const ACTP_PHYSICAL_ADDRESS: u64 = 0xFE80_056D;
/// Quanta 8051 EC MMIO address for Nitro / ZGRJ / Discovery ACTP (`0xFE708500 + 0x6D`).
pub const QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS: u64 = 0xFE70_856D;
/// Compal EC MMIO address for Nitro ProjectHook (`0xFC7E0800 + 0x04`).
pub const COMPAL_PROJECT_HOOK_PHYSICAL_ADDRESS: u64 = 0xFC7E_0804;

pub const PRESET_135W_QUANTA_CODE: u8 = 0x02;
pub const PRESET_135W_COMPAL_CODE: u8 = 0x06;
pub const PRESET_180W_CODE: u8 = 0x07;
pub const PRESET_230W_CODE: u8 = 0x08;
pub const PRESET_230W_COMPAL_CODE: u8 = 0x0A;
pub const PRESET_330W_CODE: u8 = 0x09;
pub const ZPD_FACTORY_ACTP_CODE: u8 = 0x0B;

/// Power inlet kind reported passively by EC diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PowerInletKind {
    #[default]
    Unknown,
    Battery,
    Barrel,
    UsbCPd,
}

/// Passive inlet telemetry consumed by barrel preset applicability checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EcPowerInletTelemetry {
    pub supported: bool,
    pub inlet: PowerInletKind,
    pub source_mirror_matches: bool,
    pub negotiated_watts: Option<u32>,
}

/// Single ACTP or ProjectHook preset mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterPowerPreset {
    pub code: u8,
    pub watts: u32,
    pub is_experimental: bool,
}

/// Per-model ACTP / ProjectHook qualification profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterPowerLimitProfile {
    pub model_id: &'static str,
    pub platform_name: &'static str,
    pub register_name: &'static str,
    pub physical_address: u64,
    pub factory_default_watts: u32,
    pub factory_adapter_spec_summary: &'static str,
    pub uses_charger_staging: bool,
    pub requires_verified_barrel: bool,
    pub presets: &'static [AdapterPowerPreset],
}

impl AdapterPowerLimitProfile {
    pub fn is_predator_actp(&self) -> bool {
        self.uses_charger_staging || self.model_id == "PHN16S-71"
    }

    pub fn is_quanta_actp(&self) -> bool {
        self.platform_name.contains("Quanta ACTP")
    }

    pub fn encode_watts(&self, watts: u32) -> Option<u8> {
        self.presets
            .iter()
            .find(|p| p.watts == watts)
            .map(|p| p.code)
    }

    pub fn decode_code(&self, code: u8) -> Option<u32> {
        if let Some(preset) = self.presets.iter().find(|p| p.code == code) {
            return Some(preset.watts);
        }
        if self.is_quanta_actp() {
            return decode_phn16s71_actp_watts(code);
        }
        None
    }
}

/// Read-only diagnostic ACTP profile (writes strictly disabled).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyActpDiagnosticProfile {
    pub model_id: &'static str,
    pub platform_name: &'static str,
    pub eram_base_address: u64,
    pub actp_physical_address: u64,
    pub boot_policy_wattage_xram: u16,
    pub charger_input_current_xram: u16,
    pub nominal_presets: &'static [AdapterPowerPreset],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyActpDiagnosticSnapshot {
    pub model_id: String,
    pub actp_physical_address: u64,
    pub raw_actp_code: u8,
    pub boot_policy_adapter_watts: u32,
    pub charger_input_current_register: u16,
    pub power_inlet: EcPowerInletTelemetry,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarrelAdapterPresetApplicability {
    pub can_apply: bool,
    pub inlet: PowerInletKind,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterPowerLimitReadResult {
    pub success: bool,
    pub raw_code: Option<u8>,
    pub watts: Option<u32>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterPowerLimitApplyResult {
    pub success: bool,
    pub requested_watts: u32,
    pub requested_code: Option<u8>,
    pub readback_watts: Option<u32>,
    pub readback_code: Option<u8>,
    pub requires_rated_adapter_confirmation: bool,
    pub status: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZpcActpJournal {
    pub baseline_code: u8,
    pub requested_code: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZpcActpProbeResult {
    pub applied: bool,
    pub restored: bool,
    pub write_attempted: bool,
    pub status: String,
}

/// Mockable physical-byte + EC XRAM access trait for ACTP testing.
pub trait PhysicalMemoryByteAccess {
    fn read_physical_byte(&self, address: u64) -> Option<u8>;
    fn write_physical_byte(&mut self, address: u64, value: u8) -> bool;
    fn read_ite_chip_id(&self) -> Option<u16>;
    fn read_ite_xram_byte(&self, xram_addr: u16) -> Option<u8>;
    fn read_ite_xram_u16_le(&self, xram_addr: u16) -> Option<u16> {
        let lo = self.read_ite_xram_byte(xram_addr)?;
        let hi = self.read_ite_xram_byte(xram_addr.checked_add(1)?)?;
        Some(u16::from_le_bytes([lo, hi]))
    }
}

/// Canonical PHN16S-71 (ZBJ-KQ EC 1.08 B1:F8C7..F958) ACTP code-to-wattage decoder.
pub const fn decode_phn16s71_actp_watts(actp: u8) -> Option<u32> {
    match actp {
        0x00 | 0x03 | 0x0C => Some(65),
        0x01 => Some(90),
        0x02 => Some(135),
        0x04 => Some(45),
        0x05 => Some(280),
        0x06 => Some(100),
        0x07 => Some(180),
        0x08 => Some(230),
        0x09 => Some(330),
        0x0A => Some(140),
        0x0B => Some(400),
        _ => None,
    }
}

const PHN16S71_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_180W_CODE,
        watts: 180,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: 230,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_330W_CODE,
        watts: 330,
        is_experimental: true,
    },
];
const MACAN_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: 230,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_330W_CODE,
        watts: 330,
        is_experimental: false,
    },
];
const ZPC_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_180W_CODE,
        watts: 180,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: 230,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_330W_CODE,
        watts: 330,
        is_experimental: false,
    },
];
// ZPD 0x09 sends 8064 to charger InputCurrent above the 0x0B/5760 factory value — intentionally gated!
const ZPD_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_180W_CODE,
        watts: 180,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: 230,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: ZPD_FACTORY_ACTP_CODE,
        watts: 400,
        is_experimental: false,
    },
];
const ZGRJ_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: 230,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_330W_CODE,
        watts: 330,
        is_experimental: true,
    },
];
const DISCOVERY_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_180W_CODE,
        watts: 180,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: 230,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_330W_CODE,
        watts: 330,
        is_experimental: false,
    },
];
const QUANTA_NITRO_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_135W_QUANTA_CODE,
        watts: 135,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_180W_CODE,
        watts: 180,
        is_experimental: true,
    },
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: 230,
        is_experimental: true,
    },
];
const COMPAL_PROJECT_HOOK_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_135W_COMPAL_CODE,
        watts: 135,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_230W_COMPAL_CODE,
        watts: 230,
        is_experimental: true,
    },
];

/// Complete catalog of ACTP/ProjectHook profiles matching `AdapterPowerLimitService.cs`
/// and `docs/hardware/compatibility-inventory.json`.
pub const ALL_PROFILES: &[AdapterPowerLimitProfile] = &[
    AdapterPowerLimitProfile {
        model_id: "PHN16S-71",
        platform_name: "Predator Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 230,
        factory_adapter_spec_summary: "230 W (19.5 V, 11.8 A)",
        uses_charger_staging: false,
        requires_verified_barrel: false,
        presets: PHN16S71_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "PHN16-73",
        platform_name: "Predator Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 330,
        factory_adapter_spec_summary: "330 W",
        uses_charger_staging: true,
        requires_verified_barrel: false,
        presets: MACAN_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "PH16-73",
        platform_name: "Predator ZPC ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 330,
        factory_adapter_spec_summary: "330 W",
        uses_charger_staging: true,
        requires_verified_barrel: false,
        presets: ZPC_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "PH18-73",
        platform_name: "Predator ZPD ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 400,
        factory_adapter_spec_summary: "400 W",
        uses_charger_staging: true,
        requires_verified_barrel: true,
        presets: ZPD_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "PHN16-71",
        platform_name: "Predator ZGRJ ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 230,
        factory_adapter_spec_summary: "230 W",
        uses_charger_staging: true,
        requires_verified_barrel: false,
        presets: ZGRJ_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "PH16-72",
        platform_name: "Predator Etron ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 330,
        factory_adapter_spec_summary: "330 W",
        uses_charger_staging: true,
        requires_verified_barrel: false,
        presets: DISCOVERY_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "PH16-71",
        platform_name: "Predator Discovery ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 330,
        factory_adapter_spec_summary: "330 W",
        uses_charger_staging: true,
        requires_verified_barrel: false,
        presets: DISCOVERY_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "PH18-71",
        platform_name: "Predator EQS ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 330,
        factory_adapter_spec_summary: "330 W",
        uses_charger_staging: true,
        requires_verified_barrel: false,
        presets: DISCOVERY_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV15-41",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 135,
        factory_adapter_spec_summary: "135 W",
        uses_charger_staging: false,
        requires_verified_barrel: false,
        presets: QUANTA_NITRO_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV15-51",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 135,
        factory_adapter_spec_summary: "135 W",
        uses_charger_staging: false,
        requires_verified_barrel: false,
        presets: QUANTA_NITRO_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV15-52",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 135,
        factory_adapter_spec_summary: "135 W",
        uses_charger_staging: false,
        requires_verified_barrel: false,
        presets: QUANTA_NITRO_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV15-42",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 135,
        factory_adapter_spec_summary: "135 W",
        uses_charger_staging: false,
        requires_verified_barrel: false,
        presets: QUANTA_NITRO_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV15-A31",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 135,
        factory_adapter_spec_summary: "135 W",
        uses_charger_staging: false,
        requires_verified_barrel: false,
        presets: QUANTA_NITRO_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV16S-41",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 135,
        factory_adapter_spec_summary: "135 W",
        uses_charger_staging: false,
        requires_verified_barrel: false,
        presets: QUANTA_NITRO_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV16S-61",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 135,
        factory_adapter_spec_summary: "135 W",
        uses_charger_staging: false,
        requires_verified_barrel: false,
        presets: QUANTA_NITRO_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV16-72",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: 135,
        factory_adapter_spec_summary: "135 W",
        uses_charger_staging: false,
        requires_verified_barrel: false,
        presets: QUANTA_NITRO_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV16-41",
        platform_name: "Nitro Compal ProjectHook",
        register_name: "ProjectHook (0x04)",
        physical_address: COMPAL_PROJECT_HOOK_PHYSICAL_ADDRESS,
        factory_default_watts: 135,
        factory_adapter_spec_summary: "135 W",
        uses_charger_staging: false,
        requires_verified_barrel: false,
        presets: COMPAL_PROJECT_HOOK_PRESETS,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV16-61",
        platform_name: "Nitro Compal ProjectHook",
        register_name: "ProjectHook (0x04)",
        physical_address: COMPAL_PROJECT_HOOK_PHYSICAL_ADDRESS,
        factory_default_watts: 135,
        factory_adapter_spec_summary: "135 W",
        uses_charger_staging: false,
        requires_verified_barrel: false,
        presets: COMPAL_PROJECT_HOOK_PRESETS,
    },
];

/// Exact word-boundary token matcher (`PHN16-71` does NOT match `PHN16-71S`).
pub fn matches_model_token(product_name: &str, model_id: &str) -> bool {
    let hay = product_name.to_ascii_uppercase();
    let needle = model_id.to_ascii_uppercase();
    let bytes = hay.as_bytes();
    let mut start = 0;
    while let Some(rel) = hay[start..].find(&needle) {
        let idx = start + rel;
        let after = idx + needle.len();
        let left_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let right_ok = after == bytes.len() || !bytes[after].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

/// Qualified charger `InputCurrent` staging word (XRAM `0x05DE`) for each ACTP family/code.
/// Explicitly returns `None` for gated ZPD `0x09` (8064 above 0x0B/5760 stock).
pub const fn qualified_charger_staging(model_id: &str, code: u8) -> Option<u16> {
    let bytes = model_id.as_bytes();
    if eq_bytes(bytes, b"PH18-73") {
        return match code {
            ZPD_FACTORY_ACTP_CODE => Some(5760),
            PRESET_180W_CODE => Some(4480),
            PRESET_230W_CODE => Some(5632),
            _ => None, // 0x09 strictly gated!
        };
    }
    if eq_bytes(bytes, b"PHN16-71") && code == PRESET_230W_CODE {
        return Some(5760);
    }
    if eq_bytes(bytes, b"PHN16S-71") && matches!(code, 0x09 | 0x0A) {
        return Some(8064);
    }
    match code {
        PRESET_180W_CODE => Some(4480),
        PRESET_230W_CODE => Some(5632),
        PRESET_330W_CODE => Some(8064),
        _ => None,
    }
}

const fn eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Evaluates whether the barrel ACTP/ProjectHook preset may be written right now.
/// Predator ACTP is inlet-independent (except ZPD requires verified barrel);
/// non-Predator ProjectHook strictly refuses writes while USB-C PD is active.
pub fn evaluate_barrel_preset_applicability(
    profile: Option<&AdapterPowerLimitProfile>,
    telemetry: Option<EcPowerInletTelemetry>,
) -> BarrelAdapterPresetApplicability {
    let inlet_kind = telemetry
        .filter(|t| t.supported)
        .map_or(PowerInletKind::Unknown, |t| t.inlet);
    let Some(profile) = profile else {
        return BarrelAdapterPresetApplicability {
            can_apply: false,
            inlet: inlet_kind,
            reason: "No verified writable ACTP / ProjectHook profile for this model.".into(),
        };
    };

    if profile.requires_verified_barrel {
        let verified_ac = matches!(inlet_kind, PowerInletKind::Barrel | PowerInletKind::UsbCPd)
            && telemetry.is_some_and(|t| t.source_mirror_matches);
        return BarrelAdapterPresetApplicability {
            can_apply: verified_ac,
            inlet: inlet_kind,
            reason: if verified_ac {
                "Verify the current ZPD ACTP code and charger staging.".into()
            } else {
                "This adapter preset requires a verified external power connection.".into()
            },
        };
    }

    if profile.is_predator_actp() {
        let Some(t) = telemetry.filter(|t| t.supported && t.source_mirror_matches) else {
            return BarrelAdapterPresetApplicability {
                can_apply: true,
                inlet: PowerInletKind::Unknown,
                reason: "Verified inlet unavailable. Verify the ACTP register directly.".into(),
            };
        };
        return BarrelAdapterPresetApplicability {
            can_apply: true,
            inlet: t.inlet,
            reason: if t.inlet == PowerInletKind::Barrel {
                "Verify the ACTP register and applicable barrel charger staging.".into()
            } else {
                "Verify the ACTP register. The barrel charger path is inactive.".into()
            },
        };
    }

    let Some(inlet) = telemetry.filter(|t| t.supported) else {
        return BarrelAdapterPresetApplicability {
            can_apply: true,
            inlet: PowerInletKind::Unknown,
            reason: "EC USB-C inlet telemetry unavailable; following existing capability checks."
                .into(),
        };
    };

    if inlet.inlet == PowerInletKind::UsbCPd {
        let contract = inlet
            .negotiated_watts
            .map_or_else(|| "USB-C active".into(), |w| format!("{w} W contract"));
        return BarrelAdapterPresetApplicability {
            can_apply: true,
            inlet: inlet.inlet,
            reason: format!(
                "Barrel adapter preset (ACTP) allowed while USB-C PD is active ({contract})."
            ),
        };
    }

    BarrelAdapterPresetApplicability {
        can_apply: true,
        inlet: inlet.inlet,
        reason: "Barrel adapter preset may be applied.".into(),
    }
}

/// Service handling ACTP / ProjectHook validation, staging checks, and safe rollback.
#[derive(Debug)]
pub struct AdapterPowerLimitService {
    product_name: String,
    profile: Option<&'static AdapterPowerLimitProfile>,
}

impl AdapterPowerLimitService {
    /// Resolves by model token alone (matches `AdapterPowerLimitService.TryGetProfile`).
    /// For live hardware writes, prefer [`Self::for_identity`] so board/BIOS/EC gating is enforced.
    pub fn for_product(product_name: impl Into<String>) -> Self {
        let name = product_name.into();
        let profile = ALL_PROFILES
            .iter()
            .find(|p| matches_model_token(&name, p.model_id));
        Self {
            product_name: name,
            profile,
        }
    }

    /// Resolves with full board/BIOS/EC identity gating matching C# `CurrentProfile`.
    /// Predator families (`PHN16S-71`, `PHN16-73`, `PH16-73`, `PH18-73`, `PHN16-71`,
    /// `PH16-71`, `PH18-71`) fail closed when `identity` does not match their qualified
    /// firmware-reference identity.
    pub fn for_identity(
        product_name: impl Into<String>,
        identity: Option<&FanReferenceIdentity>,
    ) -> Self {
        let name = product_name.into();
        let profile = ALL_PROFILES
            .iter()
            .find(|p| matches_model_token(&name, p.model_id))
            .filter(|p| matches_identity_gate(p.model_id, identity));
        Self {
            product_name: name,
            profile,
        }
    }

    /// True when `product_name` matches any known ACTP/ProjectHook family token,
    /// even if fan-reference identity has not yet qualified [`Self::for_identity`].
    pub fn is_known_actp_model_candidate(product_name: &str) -> bool {
        if product_name.trim().is_empty() {
            return false;
        }
        ALL_PROFILES
            .iter()
            .any(|p| matches_model_token(product_name, p.model_id))
    }

    pub fn product_name(&self) -> &str {
        &self.product_name
    }

    pub fn profile(&self) -> Option<&'static AdapterPowerLimitProfile> {
        self.profile
    }

    pub fn read_preset(
        &self,
        memory: &dyn PhysicalMemoryByteAccess,
    ) -> AdapterPowerLimitReadResult {
        let Some(profile) = self.profile else {
            return AdapterPowerLimitReadResult {
                success: false,
                raw_code: None,
                watts: None,
                status: format!("Unsupported hardware model '{}'.", self.product_name),
            };
        };
        let Some(code) = memory.read_physical_byte(profile.physical_address) else {
            return AdapterPowerLimitReadResult {
                success: false,
                raw_code: None,
                watts: None,
                status: format!(
                    "Could not read {} at 0x{:08X}.",
                    profile.register_name, profile.physical_address
                ),
            };
        };
        match profile.decode_code(code) {
            Some(watts) => AdapterPowerLimitReadResult {
                success: true,
                raw_code: Some(code),
                watts: Some(watts),
                status: format!(
                    "Read {watts} W (0x{code:02X}) at 0x{:08X}.",
                    profile.physical_address
                ),
            },
            None => AdapterPowerLimitReadResult {
                success: false,
                raw_code: Some(code),
                watts: None,
                status: format!(
                    "Unrecognized {} preset code 0x{code:02X}.",
                    profile.register_name
                ),
            },
        }
    }

    /// Applies an adapter preset with identity, inlet, rated-adapter confirmation,
    /// charger-staging verification (XRAM `0x05DE`), and automatic rollback on failure.
    pub fn apply_preset(
        &self,
        memory: &mut dyn PhysicalMemoryByteAccess,
        inlet: Option<EcPowerInletTelemetry>,
        watts: u32,
        rated_adapter_confirmed: bool,
    ) -> AdapterPowerLimitApplyResult {
        let Some(profile) = self.profile else {
            return AdapterPowerLimitApplyResult {
                success: false,
                requested_watts: watts,
                requested_code: None,
                readback_watts: None,
                readback_code: None,
                requires_rated_adapter_confirmation: false,
                status: "No verified writable ACTP / ProjectHook profile.".into(),
            };
        };

        let applicability = evaluate_barrel_preset_applicability(Some(profile), inlet);
        if !applicability.can_apply {
            return AdapterPowerLimitApplyResult {
                success: false,
                requested_watts: watts,
                requested_code: profile.encode_watts(watts),
                readback_watts: None,
                readback_code: None,
                requires_rated_adapter_confirmation: false,
                status: applicability.reason,
            };
        }

        let Some(requested_code) = profile.encode_watts(watts) else {
            return AdapterPowerLimitApplyResult {
                success: false,
                requested_watts: watts,
                requested_code: None,
                readback_watts: None,
                readback_code: None,
                requires_rated_adapter_confirmation: false,
                status: format!("Unsupported preset {watts} W for {}.", profile.model_id),
            };
        };

        let Some(before_code) = memory.read_physical_byte(profile.physical_address) else {
            return AdapterPowerLimitApplyResult {
                success: false,
                requested_watts: watts,
                requested_code: Some(requested_code),
                readback_watts: None,
                readback_code: None,
                requires_rated_adapter_confirmation: false,
                status: "Could not read baseline ACTP byte.".into(),
            };
        };

        let Some(before_watts) = profile.decode_code(before_code) else {
            return AdapterPowerLimitApplyResult {
                success: false,
                requested_watts: watts,
                requested_code: Some(requested_code),
                readback_watts: None,
                readback_code: Some(before_code),
                requires_rated_adapter_confirmation: false,
                status: format!("Safety abort: unexpected ACTP byte 0x{before_code:02X}."),
            };
        };

        if before_code == requested_code && !profile.requires_verified_barrel {
            return AdapterPowerLimitApplyResult {
                success: true,
                requested_watts: watts,
                requested_code: Some(requested_code),
                readback_watts: Some(before_watts),
                readback_code: Some(before_code),
                requires_rated_adapter_confirmation: false,
                status: format!("EC already reports the configured {watts} W preset."),
            };
        }

        if !rated_adapter_confirmed
            && (watts > before_watts || watts > profile.factory_default_watts)
            && profile.is_predator_actp()
        {
            return AdapterPowerLimitApplyResult {
                success: false,
                requested_watts: watts,
                requested_code: Some(requested_code),
                readback_watts: Some(before_watts),
                readback_code: Some(before_code),
                requires_rated_adapter_confirmation: true,
                status: "Confirm connected adapter rating before raising ACTP preset.".into(),
            };
        }

        if profile.is_predator_actp() && memory.read_ite_chip_id() != Some(0x5570) {
            return AdapterPowerLimitApplyResult {
                success: false,
                requested_watts: watts,
                requested_code: Some(requested_code),
                readback_watts: Some(before_watts),
                readback_code: Some(before_code),
                requires_rated_adapter_confirmation: false,
                status: "ACTP requires the qualified ITE IT5570 controller.".into(),
            };
        }

        let mut verify_staging = false;
        if profile.is_predator_actp() {
            let barrel_active = applicability.inlet == PowerInletKind::Barrel;
            if barrel_active && matches!(profile.model_id, "PHN16-71" | "PH16-71" | "PH18-71") {
                let (Some(g1), Some(g2)) = (
                    memory.read_ite_xram_byte(0x1604),
                    memory.read_ite_xram_byte(0x0540),
                ) else {
                    return AdapterPowerLimitApplyResult {
                        success: false,
                        requested_watts: watts,
                        requested_code: Some(requested_code),
                        readback_watts: Some(before_watts),
                        readback_code: Some(before_code),
                        requires_rated_adapter_confirmation: false,
                        status: "ACTP baseline or active charger policy could not be verified."
                            .into(),
                    };
                };
                verify_staging = (g1 & g2 & 1) != 0;
            } else {
                verify_staging = barrel_active;
            }
        }

        let had_supported_inlet = inlet.is_some_and(|i| i.supported);
        let read_live_inlet = |mem: &dyn PhysicalMemoryByteAccess| -> Option<(PowerInletKind, bool)> {
            struct MemBridge<'a>(&'a dyn PhysicalMemoryByteAccess);
            impl crate::diagnostics::ec_telemetry::PhysicalMemoryByteAccess for MemBridge<'_> {
                fn read_physical_byte(&self, address: u64) -> Option<u8> {
                    self.0.read_physical_byte(address)
                }
            }
            let live = crate::diagnostics::ec_telemetry::try_read_power_inlet_telemetry(
                &MemBridge(mem),
                profile.model_id,
            )
            .ok()?;
            let mapped = match live.inlet {
                crate::diagnostics::ec_telemetry::PowerInletKind::Unknown => {
                    PowerInletKind::Unknown
                }
                crate::diagnostics::ec_telemetry::PowerInletKind::Battery => {
                    PowerInletKind::Battery
                }
                crate::diagnostics::ec_telemetry::PowerInletKind::Barrel => PowerInletKind::Barrel,
                crate::diagnostics::ec_telemetry::PowerInletKind::UsbCPd => PowerInletKind::UsbCPd,
            };
            Some((mapped, live.source_mirror_matches))
        };
        let initial_eubc_readable =
            profile.is_predator_actp() && had_supported_inlet && read_live_inlet(memory).is_some();
        let live_inlet_matches = |mem: &dyn PhysicalMemoryByteAccess| -> bool {
            if !initial_eubc_readable {
                return true;
            }
            matches!(
                read_live_inlet(mem),
                Some((kind, mirror_ok)) if kind == applicability.inlet && mirror_ok
            )
        };
        enum LivePolicyCheck {
            Match,
            InletChanged,
            Pending,
        }
        let check_live_policy =
            |mem: &dyn PhysicalMemoryByteAccess, code: u8| -> LivePolicyCheck {
                if !live_inlet_matches(mem) {
                    return LivePolicyCheck::InletChanged;
                }
                if mem.read_physical_byte(profile.physical_address) != Some(code) {
                    return LivePolicyCheck::Pending;
                }
                if !verify_staging {
                    return LivePolicyCheck::Match;
                }
                let expected = qualified_charger_staging(profile.model_id, code);
                let actual = mem.read_ite_xram_u16_le(0x05DE);
                if expected.is_some()
                    && actual == expected
                    && mem.read_physical_byte(profile.physical_address) == Some(code)
                {
                    LivePolicyCheck::Match
                } else {
                    LivePolicyCheck::Pending
                }
            };

        let required_matches: u8 = if profile.requires_verified_barrel {
            2
        } else {
            1
        };
        let wait_for_policy = |mem: &dyn PhysicalMemoryByteAccess, code: u8| -> bool {
            let mut consecutive = 0u8;
            for attempt in 0..8 {
                match check_live_policy(mem, code) {
                    LivePolicyCheck::Match => {
                        consecutive += 1;
                        if consecutive >= required_matches {
                            return true;
                        }
                    }
                    LivePolicyCheck::InletChanged => return false,
                    LivePolicyCheck::Pending => {
                        consecutive = 0;
                    }
                }
                if attempt + 1 < 8 {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
            false
        };

        if profile.requires_verified_barrel {
            if !matches!(
                check_live_policy(memory, before_code),
                LivePolicyCheck::Match
            ) {
                return AdapterPowerLimitApplyResult {
                    success: false,
                    requested_watts: watts,
                    requested_code: Some(requested_code),
                    readback_watts: None,
                    readback_code: Some(before_code),
                    requires_rated_adapter_confirmation: false,
                    status: "ACTP baseline or active charger policy could not be verified.".into(),
                };
            }
            if before_code == requested_code {
                return AdapterPowerLimitApplyResult {
                    success: true,
                    requested_watts: watts,
                    requested_code: Some(requested_code),
                    readback_watts: Some(watts),
                    readback_code: Some(requested_code),
                    requires_rated_adapter_confirmation: false,
                    status: "The ZPD barrel ACTP code and charger staging already match.".into(),
                };
            }
        }

        let wrote = memory.write_physical_byte(profile.physical_address, requested_code);
        if wrote && wait_for_policy(memory, requested_code) {
            return AdapterPowerLimitApplyResult {
                success: true,
                requested_watts: watts,
                requested_code: Some(requested_code),
                readback_watts: Some(watts),
                readback_code: Some(requested_code),
                requires_rated_adapter_confirmation: false,
                status: if verify_staging {
                    "EC accepted preset and verified barrel charger staging.".into()
                } else {
                    "EC accepted preset (readback verified).".into()
                },
            };
        }

        // Verify baseline policy or roll back (even if the transport reported a write error,
        // because a failed call may still have mutated the ACTP register). Never roll back if
        // the live inlet changed away from the baseline inlet snapshot.
        let same_inlet_for_rollback = live_inlet_matches(memory);
        let restored_code = if matches!(
            check_live_policy(memory, before_code),
            LivePolicyCheck::Match
        )
            || (same_inlet_for_rollback
                && memory.read_physical_byte(profile.physical_address) == Some(requested_code)
                && memory.write_physical_byte(profile.physical_address, before_code)
                && wait_for_policy(memory, before_code))
        {
            Some(before_code)
        } else {
            None
        };

        AdapterPowerLimitApplyResult {
            success: false,
            requested_watts: watts,
            requested_code: Some(requested_code),
            readback_watts: restored_code.and_then(|c| profile.decode_code(c)),
            readback_code: restored_code,
            requires_rated_adapter_confirmation: false,
            status: if restored_code.is_some() {
                "ACTP verification failed; restored and verified original preset.".into()
            } else {
                "ACTP verification failed and original preset could not be verified.".into()
            },
        }
    }
}

/// Validates and executes ZPC downshift recovery (`0x09/8064 -> 0x08/5632 or 0x07/4480 -> restore 0x09`).
pub fn recover_zpc_actp<R>(
    memory: &mut dyn PhysicalMemoryByteAccess,
    journal: ZpcActpJournal,
    model_id: &str,
    mut read_snapshot: R,
) -> ZpcActpProbeResult
where
    R: FnMut(&dyn PhysicalMemoryByteAccess) -> Option<ReadOnlyActpDiagnosticSnapshot>,
{
    if journal.baseline_code != PRESET_330W_CODE
        || !matches!(journal.requested_code, PRESET_180W_CODE | PRESET_230W_CODE)
    {
        return ZpcActpProbeResult {
            applied: false,
            restored: false,
            write_attempted: false,
            status: "Invalid ZPC ACTP recovery values.".into(),
        };
    }

    let Some(current) = read_snapshot(memory) else {
        return ZpcActpProbeResult {
            applied: false,
            restored: false,
            write_attempted: false,
            status: "Could not read diagnostic snapshot.".into(),
        };
    };

    if current.model_id != model_id
        || current.actp_physical_address != ACTP_PHYSICAL_ADDRESS
        || current.boot_policy_adapter_watts != 330
        || !current.power_inlet.supported
        || current.power_inlet.inlet != PowerInletKind::Barrel
        || !current.power_inlet.source_mirror_matches
    {
        return ZpcActpProbeResult {
            applied: false,
            restored: false,
            write_attempted: false,
            status: "Restoration requires matching barrel-inlet indicators.".into(),
        };
    }

    let mut write_attempted = false;
    if current.raw_actp_code == journal.requested_code {
        write_attempted = true;
        if memory.read_physical_byte(ACTP_PHYSICAL_ADDRESS) == Some(journal.requested_code) {
            let _ = memory.write_physical_byte(ACTP_PHYSICAL_ADDRESS, journal.baseline_code);
        }
    } else if current.raw_actp_code != journal.baseline_code {
        return ZpcActpProbeResult {
            applied: false,
            restored: false,
            write_attempted: false,
            status: "Live ACTP differs from both journal values. Possible ownership conflict."
                .into(),
        };
    }

    let mut consecutive = 0u8;
    for attempt in 0..30 {
        if let Some(obs) = read_snapshot(memory)
            && obs.raw_actp_code == journal.baseline_code
            && obs.power_inlet.inlet == PowerInletKind::Barrel
            && obs.power_inlet.source_mirror_matches
        {
            if obs.charger_input_current_register == 8064 {
                consecutive += 1;
                if consecutive >= 2 {
                    return ZpcActpProbeResult {
                        applied: false,
                        restored: true,
                        write_attempted,
                        status: "Baseline ACTP code and charger staging restored.".into(),
                    };
                }
            } else {
                consecutive = 0;
            }
        } else {
            break;
        }
        if attempt + 1 < 30 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    ZpcActpProbeResult {
        applied: false,
        restored: false,
        write_attempted,
        status: "Baseline ACTP code and charger staging did not verify.".into(),
    }
}

fn matches_identity_gate(model_id: &str, identity: Option<&FanReferenceIdentity>) -> bool {
    match model_id {
        "PHN16S-71" => FanReferenceResolver::matches_phn16s71(identity),
        "PHN16-73" => MacanFanReference::matches(identity),
        "PH16-73" => ZpcFanReference::matches(identity),
        "PH18-73" => ZpdFanReference::matches(identity),
        "PHN16-71" => CompassFanReference::matches(identity),
        "PH16-72" => EtronFanReference::matches(identity),
        "PH16-71" => {
            DiscoveryFanReference::matches(identity)
                && identity
                    .and_then(|id| id.model.as_deref())
                    .is_some_and(|m| matches_model_token(m, "PH16-71"))
        }
        "PH18-71" => {
            DiscoveryFanReference::matches(identity)
                && identity
                    .and_then(|id| id.model.as_deref())
                    .is_some_and(|m| matches_model_token(m, "PH18-71"))
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct FakeMem {
        phys: HashMap<u64, u8>,
        xram: HashMap<u16, u8>,
        chip_id: Option<u16>,
    }

    impl PhysicalMemoryByteAccess for FakeMem {
        fn read_physical_byte(&self, address: u64) -> Option<u8> {
            self.phys.get(&address).copied()
        }
        fn write_physical_byte(&mut self, address: u64, value: u8) -> bool {
            self.phys.insert(address, value);
            true
        }
        fn read_ite_chip_id(&self) -> Option<u16> {
            self.chip_id
        }
        fn read_ite_xram_byte(&self, xram_addr: u16) -> Option<u8> {
            self.xram.get(&xram_addr).copied()
        }
    }

    #[test]
    fn model_token_matching_and_zpd_gate() {
        assert!(matches_model_token("Predator PHN16-71", "PHN16-71"));
        assert!(!matches_model_token("Predator PHN16-71S", "PHN16-71"));
        assert_eq!(decode_phn16s71_actp_watts(0x07), Some(180));
        assert_eq!(decode_phn16s71_actp_watts(0x08), Some(230));
        assert_eq!(decode_phn16s71_actp_watts(0x09), Some(330));
        assert_eq!(decode_phn16s71_actp_watts(0x0B), Some(400));

        assert_eq!(
            qualified_charger_staging("PH18-73", ZPD_FACTORY_ACTP_CODE),
            Some(5760)
        );
        assert_eq!(qualified_charger_staging("PH18-73", PRESET_330W_CODE), None);
        assert_eq!(
            qualified_charger_staging("PHN16-71", PRESET_230W_CODE),
            Some(5760)
        );
        assert_eq!(
            qualified_charger_staging("PH16-73", PRESET_230W_CODE),
            Some(5632)
        );
        assert_eq!(
            qualified_charger_staging("PH16-73", PRESET_330W_CODE),
            Some(8064)
        );
    }

    #[test]
    fn inlet_independence_rules_and_charger_staging_rollback() {
        let svc_nitro = AdapterPowerLimitService::for_product("Nitro ANV16-41");
        let usb_c = EcPowerInletTelemetry {
            supported: true,
            inlet: PowerInletKind::UsbCPd,
            source_mirror_matches: true,
            negotiated_watts: Some(100),
        };
        assert!(evaluate_barrel_preset_applicability(svc_nitro.profile(), Some(usb_c)).can_apply);

        let svc_zpd = AdapterPowerLimitService::for_product("Predator PH18-73");
        assert!(evaluate_barrel_preset_applicability(svc_zpd.profile(), Some(usb_c)).can_apply);
        let barrel = EcPowerInletTelemetry {
            supported: true,
            inlet: PowerInletKind::Barrel,
            source_mirror_matches: true,
            negotiated_watts: None,
        };
        assert!(evaluate_barrel_preset_applicability(svc_zpd.profile(), Some(barrel)).can_apply);

        // Predator PHN16S-71 requires rated-adapter confirmation when raising above factory 230 W.
        let svc_neo = AdapterPowerLimitService::for_product("Predator PHN16S-71");
        let mut mem = FakeMem {
            phys: HashMap::from([(ACTP_PHYSICAL_ADDRESS, PRESET_230W_CODE)]),
            xram: HashMap::new(),
            chip_id: Some(0x5570),
        };
        let need_confirm = svc_neo.apply_preset(&mut mem, Some(usb_c), 330, false);
        assert!(!need_confirm.success);
        assert!(need_confirm.requires_rated_adapter_confirmation);

        // PH16-73 staging mismatch with wrong baseline staging must report unverified rollback
        // while still restoring the ACTP register byte; staging stuck at 8064 verifies rollback.
        let svc_zpc = AdapterPowerLimitService::for_product("Predator PH16-73");
        let mut mem2 = FakeMem {
            phys: HashMap::from([(ACTP_PHYSICAL_ADDRESS, PRESET_330W_CODE)]),
            xram: HashMap::from([(0x05DE, 0x00), (0x05DF, 0x00)]), // wrong staging!
            chip_id: Some(0x5570),
        };
        let failed = svc_zpc.apply_preset(&mut mem2, Some(barrel), 230, true);
        assert!(!failed.success);
        assert_eq!(failed.readback_code, None);
        assert_eq!(
            mem2.read_physical_byte(ACTP_PHYSICAL_ADDRESS),
            Some(PRESET_330W_CODE)
        );

        let mut mem3 = FakeMem {
            phys: HashMap::from([(ACTP_PHYSICAL_ADDRESS, PRESET_330W_CODE)]),
            xram: HashMap::from([(0x05DE, 0x80), (0x05DF, 0x1F)]), // 8064 LE for 330 W baseline
            chip_id: Some(0x5570),
        };
        let rolled_back = svc_zpc.apply_preset(&mut mem3, Some(barrel), 230, true);
        assert!(!rolled_back.success);
        assert_eq!(rolled_back.readback_code, Some(PRESET_330W_CODE));
        assert_eq!(
            mem3.read_physical_byte(ACTP_PHYSICAL_ADDRESS),
            Some(PRESET_330W_CODE)
        );
    }

    #[test]
    fn etron_ph16_72_actp_matches_identity_verifies_staging_and_rolls_back() {
        let wrong_id = FanReferenceIdentity::new("Predator PH16-72", Some("V1.10"), Some("1.05"), Some("eTron_RTX"));
        assert!(AdapterPowerLimitService::for_identity("Predator PH16-72", Some(&wrong_id)).profile().is_none());

        let id = FanReferenceIdentity::new("Predator PH16-72", Some("V1.11"), Some("1.05"), Some("eTron_RTX"));
        let svc = AdapterPowerLimitService::for_identity("Predator PH16-72", Some(&id));
        let prof = svc.profile().expect("PH16-72 ACTP profile");
        assert_eq!(prof.physical_address, QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS);
        assert_eq!(prof.factory_default_watts, 330);
        assert!(prof.uses_charger_staging);
        assert_eq!(qualified_charger_staging("PH16-72", PRESET_180W_CODE), Some(4480));
        assert_eq!(qualified_charger_staging("PH16-72", PRESET_230W_CODE), Some(5632));
        assert_eq!(qualified_charger_staging("PH16-72", PRESET_330W_CODE), Some(8064));

        // Wrong staging must fail and restore original ACTP byte.
        let barrel = EcPowerInletTelemetry {
            supported: true,
            inlet: PowerInletKind::Barrel,
            source_mirror_matches: true,
            negotiated_watts: None,
        };
        let mut mem = FakeMem {
            phys: HashMap::from([(QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS, PRESET_330W_CODE)]),
            xram: HashMap::from([(0x05DE, 0x80), (0x05DF, 0x1F)]), // 8064 LE stock
            chip_id: Some(0x5570),
        };
        let failed = svc.apply_preset(&mut mem, Some(barrel), 230, true);
        assert!(!failed.success);
        assert_eq!(failed.readback_code, Some(PRESET_330W_CODE));
        assert_eq!(
            mem.read_physical_byte(QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS),
            Some(PRESET_330W_CODE)
        );
    }

    #[test]
    fn zpd_rejects_gated_code_verifies_baseline_staging_and_discovery_fails_closed() {
        let svc_zpd = AdapterPowerLimitService::for_product("Predator PH18-73");
        assert_eq!(
            svc_zpd.profile().unwrap().decode_code(PRESET_330W_CODE),
            None
        );

        let barrel = EcPowerInletTelemetry {
            supported: true,
            inlet: PowerInletKind::Barrel,
            source_mirror_matches: true,
            negotiated_watts: None,
        };
        let mut zpd_bad_baseline = FakeMem {
            phys: HashMap::from([(ACTP_PHYSICAL_ADDRESS, ZPD_FACTORY_ACTP_CODE)]),
            xram: HashMap::from([(0x05DE, 0x00), (0x05DF, 0x00)]),
            chip_id: Some(0x5570),
        };
        assert!(
            !svc_zpd
                .apply_preset(&mut zpd_bad_baseline, Some(barrel), 400, true)
                .success
        );

        let mut zpd_ok = FakeMem {
            phys: HashMap::from([(ACTP_PHYSICAL_ADDRESS, ZPD_FACTORY_ACTP_CODE)]),
            xram: HashMap::from([(0x05DE, 0x80), (0x05DF, 0x16)]), // 5760 LE
            chip_id: Some(0x5570),
        };
        assert!(
            svc_zpd
                .apply_preset(&mut zpd_ok, Some(barrel), 400, true)
                .success
        );

        // Discovery must fail closed when staging gate bytes 0x1604 / 0x0540 are unreadable.
        let svc_disc = AdapterPowerLimitService::for_product("Predator PH16-71");
        let mut disc_unreadable = FakeMem {
            phys: HashMap::from([(QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS, PRESET_330W_CODE)]),
            xram: HashMap::new(), // missing 0x1604 and 0x0540!
            chip_id: Some(0x5570),
        };
        let disc_res = svc_disc.apply_preset(&mut disc_unreadable, Some(barrel), 230, true);
        assert!(!disc_res.success);
        assert_eq!(
            disc_unreadable.read_physical_byte(QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS),
            Some(PRESET_330W_CODE)
        );

        // PHN16S-71 requires IT5570 chip ID just like other Predator ACTP profiles.
        let svc_neo = AdapterPowerLimitService::for_product("Predator PHN16S-71");
        let mut neo_wrong_chip = FakeMem {
            phys: HashMap::from([(ACTP_PHYSICAL_ADDRESS, PRESET_230W_CODE)]),
            xram: HashMap::new(),
            chip_id: Some(0x1234),
        };
        assert!(
            !svc_neo
                .apply_preset(&mut neo_wrong_chip, Some(barrel), 180, true)
                .success
        );
        assert_eq!(
            neo_wrong_chip.read_physical_byte(ACTP_PHYSICAL_ADDRESS),
            Some(PRESET_230W_CODE)
        );

        // Unsupported inlet flag must not leak t.inlet on Predator ACTP.
        let unsupported_inlet = EcPowerInletTelemetry {
            supported: false,
            inlet: PowerInletKind::Barrel,
            source_mirror_matches: true,
            negotiated_watts: None,
        };
        assert_eq!(
            evaluate_barrel_preset_applicability(svc_neo.profile(), Some(unsupported_inlet)).inlet,
            PowerInletKind::Unknown
        );
    }

    #[test]
    fn zpc_recovery_journal_restores_baseline() {
        let mut mem = FakeMem {
            phys: HashMap::from([(ACTP_PHYSICAL_ADDRESS, PRESET_230W_CODE)]),
            xram: HashMap::new(),
            chip_id: Some(0x5570),
        };
        let journal = ZpcActpJournal {
            baseline_code: PRESET_330W_CODE,
            requested_code: PRESET_230W_CODE,
        };
        let res = recover_zpc_actp(&mut mem, journal, "PH16-73", |m| {
            let code = m.read_physical_byte(ACTP_PHYSICAL_ADDRESS)?;
            Some(ReadOnlyActpDiagnosticSnapshot {
                model_id: "PH16-73".into(),
                actp_physical_address: ACTP_PHYSICAL_ADDRESS,
                raw_actp_code: code,
                boot_policy_adapter_watts: 330,
                charger_input_current_register: if code == PRESET_330W_CODE { 8064 } else { 5632 },
                power_inlet: EcPowerInletTelemetry {
                    supported: true,
                    inlet: PowerInletKind::Barrel,
                    source_mirror_matches: true,
                    negotiated_watts: None,
                },
            })
        });
        assert!(res.restored);
        assert!(res.write_attempted);
        assert_eq!(
            mem.read_physical_byte(ACTP_PHYSICAL_ADDRESS),
            Some(PRESET_330W_CODE)
        );
    }

    #[test]
    fn for_identity_gates_all_predator_actp_families_and_allows_nitro_tokens() {
        for model in [
            "Predator PHN16S-71",
            "Predator PHN16-73",
            "Predator PH16-73",
            "Predator PH18-73",
            "Predator PHN16-71",
            "Predator PH16-71",
            "Predator PH18-71",
        ] {
            assert!(AdapterPowerLimitService::is_known_actp_model_candidate(
                model
            ));
            assert!(
                AdapterPowerLimitService::for_identity(model, None)
                    .profile()
                    .is_none(),
                "{model} must fail closed when identity is missing"
            );
            let wrong = FanReferenceIdentity::new(model, Some("9.99"), Some("9.99"), Some("WRONG"));
            assert!(
                AdapterPowerLimitService::for_identity(model, Some(&wrong))
                    .profile()
                    .is_none(),
                "{model} must fail closed when board/BIOS/EC do not match"
            );
        }

        // PHN16S-71 verified identity passes.
        let phn16s71 = FanReferenceIdentity::new(
            "Predator PHN16S-71",
            Some("V1.08"),
            Some("1.08"),
            Some("FTYPE_ARX"),
        );
        assert!(
            AdapterPowerLimitService::for_identity("Predator PHN16S-71", Some(&phn16s71))
                .profile()
                .is_some()
        );

        // Non-Predator Nitro Quanta ACTP matches by model token without fan-ref identity.
        assert!(
            AdapterPowerLimitService::for_identity("Nitro ANV15-51", None)
                .profile()
                .is_some()
        );
        assert!(
            AdapterPowerLimitService::for_identity("Unsupported Laptop", None)
                .profile()
                .is_none()
        );
        assert!(!AdapterPowerLimitService::is_known_actp_model_candidate(
            "   "
        ));
    }
}
