//! Read-only ACTP/ProjectHook adapter profile metadata, platform/EC identity
//! matchers, and Macan EC 1.08 factory table readback matching
//! `AdapterPowerLimitService.cs`, `FanReferenceResolver.cs`, and
//! `MacanFanReference.cs`. Zero hardware writes exist in this module.

use super::ec_telemetry::{
    EcPowerInletTelemetry, EcXramReader, PowerInletKind, ReadOnlyActpDiagnosticSnapshot,
};

pub const PHN16S71_ERAM_BASE: u64 = preysense_defs::registers::eram::PHN16S_71_BASE as u64;
pub const PHN1671_ERAM_BASE: u64 = preysense_defs::registers::eram::PHN16_71_BASE as u64;
pub const PHN16S71_ERM4_BASE: u64 = PHN16S71_ERAM_BASE - 0x100;
pub const PHN1671_ERM4_BASE: u64 = PHN1671_ERAM_BASE - 0x100;
pub const ERAM_CANDIDATE_BASES: [u64; 2] = [PHN16S71_ERAM_BASE, PHN1671_ERAM_BASE];

pub const ACTP_OFFSET: u64 = preysense_defs::registers::eram::ACTP_OFFSET as u64;
pub const ACTP_PHYSICAL_ADDRESS: u64 = PHN16S71_ERAM_BASE + ACTP_OFFSET; // 0xFE80056D
pub const QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS: u64 = PHN1671_ERAM_BASE + ACTP_OFFSET; // 0xFE70856D
pub const COMPAL_PROJECT_HOOK_PHYSICAL_ADDRESS: u64 = 0xFC7E_0804;

pub const XRAM_BOOT_POLICY_WATTAGE: u16 = 0x012E;
pub const XRAM_CHARGER_INPUT_CURRENT: u16 = preysense_defs::registers::xram::CHARGER_STAGING;
pub const XRAM_LOADED_SLOT: u16 = preysense_defs::registers::xram::LOADED_SLOT;
pub const XRAM_VARIANT_SELECTOR: u16 = preysense_defs::registers::xram::VARIANT_SELECTOR;
pub const XRAM_FANM: u16 = preysense_defs::registers::xram::FANM;
pub const XRAM_FAN_STAGE: u16 = preysense_defs::registers::xram::STAGE;
pub const XRAM_FAN_TABLE_BASE: u16 = preysense_defs::registers::xram::FAN_TABLE_BASE;
pub const QUANTA_EXPECTED_CHIP_ID: u16 = 0x5570;
pub const STANDARD_SNAPSHOT_LEN: usize = 132;

pub const PRESET_135W_QUANTA_CODE: u8 = 0x02;
pub const PRESET_135W_COMPAL_CODE: u8 = 0x06;
pub const PRESET_180W_CODE: u8 = 0x07;
pub const PRESET_230W_CODE: u8 = 0x08;
pub const PRESET_230W_COMPAL_CODE: u8 = 0x0A;
pub const PRESET_330W_CODE: u8 = 0x09;
pub const ZPD_FACTORY_ACTP_CODE: u8 = 0x0B;

pub const PRESET_135W_WATTS: i32 = 135;
pub const PRESET_180W_WATTS: i32 = 180;
pub const FACTORY_DEFAULT_WATTS: i32 = 230;
pub const PRESET_330W_WATTS: i32 = 330;
pub const ZPD_FACTORY_DEFAULT_WATTS: i32 = 400;

pub const ZPC_CHARGER_STAGING_180W: i32 = 4480;
pub const ZPC_CHARGER_STAGING_230W: i32 = 5632;
pub const ZPC_CHARGER_STAGING_330W: i32 = 8064;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FanVariantSource {
    #[default]
    None,
    AssumedDefaultVariant0,
    InferredFromMeasuredMaxRpm,
    DirectEcXramSelector,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FanReferenceIdentity {
    pub model: String,
    pub bios_version: String,
    pub ec_version: String,
    pub board_product: Option<String>,
}

impl FanReferenceIdentity {
    pub fn new(
        model: impl Into<String>,
        bios_version: impl Into<String>,
        ec_version: impl Into<String>,
    ) -> Self {
        Self {
            model: model.into(),
            bios_version: bios_version.into(),
            ec_version: ec_version.into(),
            board_product: None,
        }
    }

    pub fn with_board(mut self, board_product: impl Into<String>) -> Self {
        self.board_product = Some(board_product.into());
        self
    }

    /// Case-insensitive comparison matching C# `FanReferenceIdentity` semantics
    /// for journal/identity verification.
    pub fn matches_identity(&self, other: &Self) -> bool {
        self.model.trim().eq_ignore_ascii_case(other.model.trim())
            && self
                .bios_version
                .trim()
                .eq_ignore_ascii_case(other.bios_version.trim())
            && self
                .ec_version
                .trim()
                .eq_ignore_ascii_case(other.ec_version.trim())
            && self
                .board_product
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .eq_ignore_ascii_case(other.board_product.as_deref().map(str::trim).unwrap_or(""))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterPowerPreset {
    pub code: u8,
    pub watts: i32,
    pub is_experimental: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterPowerLimitProfile {
    pub model_id: &'static str,
    pub platform_name: &'static str,
    pub register_name: &'static str,
    pub physical_address: u64,
    pub factory_default_watts: i32,
    pub factory_adapter_spec_summary: &'static str,
    pub presets: &'static [AdapterPowerPreset],
    pub is_zpd: bool,
    pub is_predator_actp: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyActpDiagnosticProfile {
    pub model_id: &'static str,
    pub platform_name: &'static str,
    pub register_name: &'static str,
    pub eram_base_address: u64,
    pub actp_physical_address: u64,
    pub boot_policy_wattage_xram_address: u16,
    pub charger_input_current_xram_address: u16,
    pub notes: &'static str,
    pub nominal_presets: &'static [AdapterPowerPreset],
}

impl ReadOnlyActpDiagnosticProfile {
    pub const fn allow_writes(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarrelAdapterPresetApplicability {
    pub can_apply: bool,
    pub inlet: PowerInletKind,
    pub reason: String,
}

pub const PREDATOR_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_180W_CODE,
        watts: PRESET_180W_WATTS,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: FACTORY_DEFAULT_WATTS,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_330W_CODE,
        watts: PRESET_330W_WATTS,
        is_experimental: true,
    },
];

pub const MACAN_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: FACTORY_DEFAULT_WATTS,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_330W_CODE,
        watts: PRESET_330W_WATTS,
        is_experimental: false,
    },
];

pub const ZPC_NOMINAL_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_180W_CODE,
        watts: PRESET_180W_WATTS,
        is_experimental: true,
    },
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: FACTORY_DEFAULT_WATTS,
        is_experimental: true,
    },
    AdapterPowerPreset {
        code: PRESET_330W_CODE,
        watts: PRESET_330W_WATTS,
        is_experimental: true,
    },
];

pub const ZPD_NOMINAL_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_180W_CODE,
        watts: PRESET_180W_WATTS,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: FACTORY_DEFAULT_WATTS,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_330W_CODE,
        watts: PRESET_330W_WATTS,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: 0x0A,
        watts: 140,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: ZPD_FACTORY_ACTP_CODE,
        watts: ZPD_FACTORY_DEFAULT_WATTS,
        is_experimental: false,
    },
];

pub const ZPD_WRITABLE_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_180W_CODE,
        watts: PRESET_180W_WATTS,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: FACTORY_DEFAULT_WATTS,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: ZPD_FACTORY_ACTP_CODE,
        watts: ZPD_FACTORY_DEFAULT_WATTS,
        is_experimental: false,
    },
];

pub const ZGRJ_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: FACTORY_DEFAULT_WATTS,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_330W_CODE,
        watts: PRESET_330W_WATTS,
        is_experimental: true,
    },
];

pub const ZGRJ_NOMINAL_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: FACTORY_DEFAULT_WATTS,
        is_experimental: true,
    },
    AdapterPowerPreset {
        code: PRESET_330W_CODE,
        watts: PRESET_330W_WATTS,
        is_experimental: true,
    },
];

pub const QUANTA_NITRO_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_135W_QUANTA_CODE,
        watts: PRESET_135W_WATTS,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_180W_CODE,
        watts: PRESET_180W_WATTS,
        is_experimental: true,
    },
    AdapterPowerPreset {
        code: PRESET_230W_CODE,
        watts: FACTORY_DEFAULT_WATTS,
        is_experimental: true,
    },
];

pub const COMPAL_PROJECT_HOOK_PRESETS: &[AdapterPowerPreset] = &[
    AdapterPowerPreset {
        code: PRESET_135W_COMPAL_CODE,
        watts: PRESET_135W_WATTS,
        is_experimental: false,
    },
    AdapterPowerPreset {
        code: PRESET_230W_COMPAL_CODE,
        watts: FACTORY_DEFAULT_WATTS,
        is_experimental: true,
    },
];

pub const SUPPORTED_ADAPTER_PROFILES: &[AdapterPowerLimitProfile] = &[
    AdapterPowerLimitProfile {
        model_id: "PHN16S-71",
        platform_name: "Predator Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: FACTORY_DEFAULT_WATTS,
        factory_adapter_spec_summary: "230 W (19.5 V, 11.8 A)",
        presets: PREDATOR_PRESETS,
        is_zpd: false,
        is_predator_actp: true,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV15-41",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: PRESET_135W_WATTS,
        factory_adapter_spec_summary: "135 W",
        presets: QUANTA_NITRO_PRESETS,
        is_zpd: false,
        is_predator_actp: false,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV15-51",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: PRESET_135W_WATTS,
        factory_adapter_spec_summary: "135 W",
        presets: QUANTA_NITRO_PRESETS,
        is_zpd: false,
        is_predator_actp: false,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV15-52",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: PRESET_135W_WATTS,
        factory_adapter_spec_summary: "135 W",
        presets: QUANTA_NITRO_PRESETS,
        is_zpd: false,
        is_predator_actp: false,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV15-42",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: PRESET_135W_WATTS,
        factory_adapter_spec_summary: "135 W",
        presets: QUANTA_NITRO_PRESETS,
        is_zpd: false,
        is_predator_actp: false,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV15-A31",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: PRESET_135W_WATTS,
        factory_adapter_spec_summary: "135 W",
        presets: QUANTA_NITRO_PRESETS,
        is_zpd: false,
        is_predator_actp: false,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV16S-41",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: PRESET_135W_WATTS,
        factory_adapter_spec_summary: "135 W",
        presets: QUANTA_NITRO_PRESETS,
        is_zpd: false,
        is_predator_actp: false,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV16S-61",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: PRESET_135W_WATTS,
        factory_adapter_spec_summary: "135 W",
        presets: QUANTA_NITRO_PRESETS,
        is_zpd: false,
        is_predator_actp: false,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV16-72",
        platform_name: "Nitro Quanta ACTP",
        register_name: "ACTP (0x6D)",
        physical_address: QUANTA_NITRO_ACTP_PHYSICAL_ADDRESS,
        factory_default_watts: PRESET_135W_WATTS,
        factory_adapter_spec_summary: "135 W",
        presets: QUANTA_NITRO_PRESETS,
        is_zpd: false,
        is_predator_actp: false,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV16-41",
        platform_name: "Nitro Compal ProjectHook",
        register_name: "ProjectHook (0x04)",
        physical_address: COMPAL_PROJECT_HOOK_PHYSICAL_ADDRESS,
        factory_default_watts: PRESET_135W_WATTS,
        factory_adapter_spec_summary: "135 W",
        presets: COMPAL_PROJECT_HOOK_PRESETS,
        is_zpd: false,
        is_predator_actp: false,
    },
    AdapterPowerLimitProfile {
        model_id: "ANV16-61",
        platform_name: "Nitro Compal ProjectHook",
        register_name: "ProjectHook (0x04)",
        physical_address: COMPAL_PROJECT_HOOK_PHYSICAL_ADDRESS,
        factory_default_watts: PRESET_135W_WATTS,
        factory_adapter_spec_summary: "135 W",
        presets: COMPAL_PROJECT_HOOK_PRESETS,
        is_zpd: false,
        is_predator_actp: false,
    },
];

pub const MACAN_ACTP_PROFILE: ReadOnlyActpDiagnosticProfile = ReadOnlyActpDiagnosticProfile {
    model_id: "PHN16-73",
    platform_name: "Predator Macan_ARX EC 1.08",
    register_name: "ACTP (0x6D)",
    eram_base_address: PHN16S71_ERAM_BASE,
    actp_physical_address: ACTP_PHYSICAL_ADDRESS,
    boot_policy_wattage_xram_address: XRAM_BOOT_POLICY_WATTAGE,
    charger_input_current_xram_address: XRAM_CHARGER_INPUT_CURRENT,
    notes: "330 W factory barrel baseline; experimental 230 W validation only.",
    nominal_presets: MACAN_PRESETS,
};

pub const READ_ONLY_DIAGNOSTIC_PROFILES: &[ReadOnlyActpDiagnosticProfile] = &[
    ReadOnlyActpDiagnosticProfile {
        model_id: "PH16-73",
        platform_name: "Predator ZPC EC (Emira_ARX)",
        register_name: "ACTP (0x6D)",
        eram_base_address: PHN16S71_ERAM_BASE,
        actp_physical_address: ACTP_PHYSICAL_ADDRESS,
        boot_policy_wattage_xram_address: XRAM_BOOT_POLICY_WATTAGE,
        charger_input_current_xram_address: XRAM_CHARGER_INPUT_CURRENT,
        notes: "ACTP nominal labels are decoded from ZPC EC 1.05. Live preset application and restoration remain unverified.",
        nominal_presets: ZPC_NOMINAL_PRESETS,
    },
    ReadOnlyActpDiagnosticProfile {
        model_id: "PH18-73",
        platform_name: "Predator ZPD EC (Vantage_ARX)",
        register_name: "ACTP (0x6D)",
        eram_base_address: PHN16S71_ERAM_BASE,
        actp_physical_address: ACTP_PHYSICAL_ADDRESS,
        boot_policy_wattage_xram_address: XRAM_BOOT_POLICY_WATTAGE,
        charger_input_current_xram_address: XRAM_CHARGER_INPUT_CURRENT,
        notes: "ZPD EC 1.09 boots with code 0x0B. The nominal labels and charger input-current requests are distinct.",
        nominal_presets: ZPD_NOMINAL_PRESETS,
    },
    ReadOnlyActpDiagnosticProfile {
        model_id: "PH16-72",
        platform_name: "Predator ZGWB-E EC (eTron_RTX)",
        register_name: "ACTP (0x6D)",
        eram_base_address: PHN1671_ERAM_BASE,
        actp_physical_address: PHN1671_ERAM_BASE + ACTP_OFFSET,
        boot_policy_wattage_xram_address: XRAM_BOOT_POLICY_WATTAGE,
        charger_input_current_xram_address: XRAM_CHARGER_INPUT_CURRENT,
        notes: "ZGWB-E EC 1.05 decodes 0x07/0x08/0x09 (180/230/330 W) with BE table @ 0x10128 (4480/5632/8064 -> XRAM 0x05DE LE); live 330 W baseline matched on Issue #202.",
        nominal_presets: ZPC_NOMINAL_PRESETS,
    },
    ReadOnlyActpDiagnosticProfile {
        model_id: "PHN16-71",
        platform_name: "Predator ZGRJ EC (Compass_RTX)",
        register_name: "ACTP (0x6D)",
        eram_base_address: PHN1671_ERAM_BASE,
        actp_physical_address: PHN1671_ERAM_BASE + ACTP_OFFSET,
        boot_policy_wattage_xram_address: XRAM_BOOT_POLICY_WATTAGE,
        charger_input_current_xram_address: XRAM_CHARGER_INPUT_CURRENT,
        notes: "ZGRJ EC 1.05 initializes ACTP to 0x08. Live preset application and restoration remain unverified.",
        nominal_presets: ZGRJ_NOMINAL_PRESETS,
    },
];

/// Canonical PHN16S-71 (ZBJ-KQ EC 1.08 B1:F8C7..F958) ACTP code-to-wattage decoder.
pub const fn decode_phn16s71_actp_watts(actp: u8) -> Option<i32> {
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

/// Decodes a Macan read-only ACTP code (`0x07..=0x0B`) per `HardwareDiagnosticsService.cs`.
pub const fn decode_macan_readonly_actp_watts(code: u8) -> Option<i32> {
    if matches!(code, 0x07..=0x0B) {
        decode_phn16s71_actp_watts(code)
    } else {
        None
    }
}

pub fn matches_model_token(product_name: &str, model_id: &str) -> bool {
    let name_bytes = product_name.as_bytes();
    let needle_lower: Vec<u8> = model_id.bytes().map(|b| b.to_ascii_lowercase()).collect();
    let hay_lower: Vec<u8> = product_name
        .bytes()
        .map(|b| b.to_ascii_lowercase())
        .collect();
    if needle_lower.is_empty() || needle_lower.len() > hay_lower.len() {
        return false;
    }
    let mut start = 0;
    while let Some(rel) = hay_lower[start..]
        .windows(needle_lower.len())
        .position(|w| w == needle_lower.as_slice())
    {
        let idx = start + rel;
        let left_ok = idx == 0 || !name_bytes[idx - 1].is_ascii_alphanumeric();
        let after = idx + needle_lower.len();
        let right_ok = after == name_bytes.len() || !name_bytes[after].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

pub fn try_get_profile(product_name: &str) -> Option<&'static AdapterPowerLimitProfile> {
    if product_name.trim().is_empty() {
        return None;
    }
    SUPPORTED_ADAPTER_PROFILES
        .iter()
        .find(|p| matches_model_token(product_name, p.model_id))
}

pub fn try_get_read_only_diagnostic_profile(
    product_name: &str,
) -> Option<&'static ReadOnlyActpDiagnosticProfile> {
    if product_name.trim().is_empty() {
        return None;
    }
    READ_ONLY_DIAGNOSTIC_PROFILES
        .iter()
        .find(|p| matches_model_token(product_name, p.model_id))
}

pub fn has_verified_quanta_actp_decode(product_name: &str) -> bool {
    try_get_profile(product_name)
        .is_some_and(|p| p.platform_name.to_ascii_lowercase().contains("quanta actp"))
}

pub fn try_decode_code(presets: &[AdapterPowerPreset], code: u8) -> Option<i32> {
    presets.iter().find(|p| p.code == code).map(|p| p.watts)
}

pub fn try_encode_watts(presets: &[AdapterPowerPreset], watts: i32) -> Option<u8> {
    presets.iter().find(|p| p.watts == watts).map(|p| p.code)
}

pub fn evaluate_barrel_preset_applicability(
    profile: Option<&AdapterPowerLimitProfile>,
    telemetry: Option<&EcPowerInletTelemetry>,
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

    if profile.is_zpd {
        let verified_barrel = inlet_kind == PowerInletKind::Barrel
            && telemetry.is_some_and(|t| t.source_mirror_matches);
        return BarrelAdapterPresetApplicability {
            can_apply: verified_barrel,
            inlet: inlet_kind,
            reason: if verified_barrel {
                "Verify the current ZPD barrel ACTP code and charger staging.".into()
            } else {
                "This adapter preset requires a verified barrel power connection.".into()
            },
        };
    }

    if profile.is_predator_actp {
        if !telemetry.is_some_and(|t| t.source_mirror_matches) {
            return BarrelAdapterPresetApplicability {
                can_apply: true,
                inlet: PowerInletKind::Unknown,
                reason: "Verified inlet unavailable. Verify the ACTP register directly.".into(),
            };
        }
        return BarrelAdapterPresetApplicability {
            can_apply: true,
            inlet: inlet_kind,
            reason: if inlet_kind == PowerInletKind::Barrel {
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
            reason: "EC USB-C inlet telemetry unavailable; barrel ACTP writes follow existing capability checks only.".into(),
        };
    };

    if inlet.inlet == PowerInletKind::UsbCPd {
        let contract = if inlet.contract.is_valid {
            inlet
                .contract
                .negotiated_watts
                .map_or_else(|| "USB-C active".into(), |w| format!("{w} W contract"))
        } else {
            "USB-C active".into()
        };
        return BarrelAdapterPresetApplicability {
            can_apply: false,
            inlet: inlet.inlet,
            reason: format!(
                "Barrel adapter preset (ACTP) is not applied while USB-C PD is the active power source ({contract}). Configured barrel preference is preserved for when barrel power returns."
            ),
        };
    }

    BarrelAdapterPresetApplicability {
        can_apply: true,
        inlet: inlet.inlet,
        reason: "Barrel adapter preset may be applied.".into(),
    }
}

pub const fn get_zpc_charger_staging(code: u8) -> Option<i32> {
    match code {
        PRESET_180W_CODE => Some(ZPC_CHARGER_STAGING_180W),
        PRESET_230W_CODE => Some(ZPC_CHARGER_STAGING_230W),
        PRESET_330W_CODE => Some(ZPC_CHARGER_STAGING_330W),
        _ => None,
    }
}

pub const fn is_zpc_downshift_code(code: u8) -> bool {
    matches!(code, PRESET_180W_CODE | PRESET_230W_CODE)
}

pub fn has_verified_zpc_barrel_inlet(
    snapshot: Option<&ReadOnlyActpDiagnosticSnapshot>,
    model_id: &str,
) -> bool {
    let Some(snap) = snapshot else {
        return false;
    };
    snap.actp_physical_address == ACTP_PHYSICAL_ADDRESS
        && snap.boot_policy_adapter_watts == Some(PRESET_330W_WATTS)
        && snap.model_id == model_id
        && snap.power_inlet.as_ref().is_some_and(|inlet| {
            inlet.supported && inlet.inlet == PowerInletKind::Barrel && inlet.source_mirror_matches
        })
}

pub fn is_zpc_factory_barrel_baseline(
    snapshot: Option<&ReadOnlyActpDiagnosticSnapshot>,
    model_id: &str,
) -> bool {
    has_verified_zpc_barrel_inlet(snapshot, model_id)
        && snapshot.is_some_and(|s| {
            s.raw_actp_code == Some(PRESET_330W_CODE)
                && s.charger_input_current_register == Some(ZPC_CHARGER_STAGING_330W)
        })
}

// --- Identity matchers ---

pub fn is_exact_model_name(model: &str, model_id: &str) -> bool {
    let trimmed = model.trim();
    let prefixed = format!("Predator {model_id}");
    trimmed.eq_ignore_ascii_case(&prefixed) || trimmed.eq_ignore_ascii_case(model_id)
}

pub fn matches_phn16s71(identity: &FanReferenceIdentity) -> bool {
    is_exact_model_name(&identity.model, "PHN16S-71")
        && matches!(identity.ec_version.trim(), "1.08" | "1.8")
}

pub fn matches_macan(identity: &FanReferenceIdentity) -> bool {
    is_exact_model_name(&identity.model, "PHN16-73")
        && identity
            .board_product
            .as_deref()
            .is_some_and(|b| b.trim().eq_ignore_ascii_case("Macan_ARX"))
        && identity.bios_version.trim().eq_ignore_ascii_case("V1.28")
        && matches!(identity.ec_version.trim(), "1.08" | "1.8")
}

pub fn matches_zpc(identity: &FanReferenceIdentity) -> bool {
    is_exact_model_name(&identity.model, "PH16-73")
        && matches!(identity.ec_version.trim(), "1.05" | "1.5")
}

pub fn matches_zpd(identity: &FanReferenceIdentity) -> bool {
    let bios_clean = identity.bios_version.trim().trim_start_matches(['V', 'v']);
    is_exact_model_name(&identity.model, "PH18-73")
        && identity
            .board_product
            .as_deref()
            .is_some_and(|b| b.trim().eq_ignore_ascii_case("Vantage_ARX"))
        && bios_clean == "1.54"
        && identity.ec_version.trim() == "1.09"
}

pub fn matches_compass(identity: &FanReferenceIdentity) -> bool {
    is_exact_model_name(&identity.model, "PHN16-71")
        && matches!(identity.ec_version.trim(), "1.05" | "1.5")
}

pub fn matches_etron(identity: &FanReferenceIdentity) -> bool {
    is_exact_model_name(&identity.model, "PH16-72")
        && matches!(identity.ec_version.trim(), "1.05" | "1.5")
}

pub fn matches_discovery(identity: &FanReferenceIdentity) -> bool {
    let ec_ok = matches!(identity.ec_version.trim(), "1.06" | "1.6");
    if !ec_ok {
        return false;
    }
    let board = identity
        .board_product
        .as_deref()
        .map(str::trim)
        .unwrap_or("");
    (is_exact_model_name(&identity.model, "PH16-71") && board.eq_ignore_ascii_case("Discovery_RTX"))
        || (is_exact_model_name(&identity.model, "PH18-71")
            && board.eq_ignore_ascii_case("EQS_RTX"))
}

pub fn recognize_platform(model: &str, board: &str) -> Option<&'static str> {
    if matches_model_token(model, preysense_defs::platforms::PHN16S_I51_MODEL_ID)
        && board
            .trim()
            .eq_ignore_ascii_case(preysense_defs::platforms::PHN16S_I51_BOARD_PRODUCT)
    {
        return Some("PHN16S-I51 (Panther Lake FPACE_PTB)");
    }
    if is_exact_model_name(model, "PHN16S-71") && board.trim().eq_ignore_ascii_case("FTYPE_ARX") {
        return Some("PHN16S-71 (FTYPE_ARX / ZBJ-KQ)");
    }
    if is_exact_model_name(model, "PHN16-73") && board.trim().eq_ignore_ascii_case("Macan_ARX") {
        return Some("PHN16-73 (Macan_ARX)");
    }
    if is_exact_model_name(model, "PH16-73") && board.trim().eq_ignore_ascii_case("Emira_ARX") {
        return Some("PH16-73 (Emira_ARX / ZPC)");
    }
    if is_exact_model_name(model, "PH18-73") && board.trim().eq_ignore_ascii_case("Vantage_ARX") {
        return Some("PH18-73 (Vantage_ARX / ZPD)");
    }
    if is_exact_model_name(model, "PHN16-71") && board.trim().eq_ignore_ascii_case("Compass_RTX") {
        return Some("PHN16-71 (Compass_RTX / ZGRJ)");
    }
    if is_exact_model_name(model, "PH16-71") && board.trim().eq_ignore_ascii_case("Discovery_RTX") {
        return Some("PH16-71 (Discovery_RTX / ZGRB-E)");
    }
    if is_exact_model_name(model, "PH18-71") && board.trim().eq_ignore_ascii_case("EQS_RTX") {
        return Some("PH18-71 (EQS_RTX / ZGRB-E)");
    }
    None
}

pub fn resolve_ec_compatibility_profile(
    identity: &FanReferenceIdentity,
    override_profile: Option<&str>,
) -> String {
    if let Some(p) = override_profile.filter(|s| !s.trim().is_empty()) {
        return p.trim().to_string();
    }
    if let Some(board) = identity.board_product.as_deref()
        && let Some(platform) = recognize_platform(&identity.model, board)
    {
        return format!("{platform} (recognized platform)");
    }
    if matches_phn16s71(identity) {
        return "PHN16S-71 ZBJ-KQ EC 1.08".into();
    }
    if matches_macan(identity) {
        return "PHN16-73 Macan_ARX EC 1.08 (read-only preview)".into();
    }
    if matches_zpc(identity) {
        return "PH16-73 ZPC EC 1.05 (read-only preview)".into();
    }
    if matches_zpd(identity) {
        return "PH18-73 ZPD EC 1.09 (read-only preview)".into();
    }
    if matches_compass(identity) {
        return "PHN16-71 ZGRJ EC 1.05 (read-only preview)".into();
    }
    if matches_etron(identity) {
        return "PH16-72 ZGWB-E EC 1.05 (direct EC boost)".into();
    }
    if matches_discovery(identity) {
        return "Discovery/EQS ZGRB-E EC 1.06 (read-only preview)".into();
    }
    "Unverified / Generic".into()
}

// --- Macan V1.28 / ZBJ-ACD EC 1.08 read-only reference ---

pub const fn decode_macan_cooling_group(selector: u8) -> usize {
    match selector & 7 {
        0 => 0,
        1 => 1,
        2 | 4 | 6 => 2,
        _ => 3,
    }
}

/// Twenty 132-byte tables at EC image offset 0x10160 (SHA-256:
/// `e6532bf2204f26ebd3b11ebf00786f6771c0b07b85f6c5f911878e7495203a0d`).
const MACAN_FACTORY_RECORDS_HEX: [&str; 20] = [
    "00ff37003700000000000101053c203c26083408660102054136413609f609f60103ff463b453b0bea0bea0004ff4b4049400ed80ed80005ff50454f4412c012c00006ff7f4a5648157c157c0007ff7f7f7f5218ce18060008ff7f7f7f7f18ce18060009ff7f7f7f7f18ce1806000aff7f7f7f7f18ce1806000bff7f7f7f7f18ce180600",
    "00ff2d0037000000000001010533203a26073a073a010205382c3d36083408660103053b324239092e092e0104053e37443c09f609f6010505423a47410abe0abe0106ff463d4a430bea0bea0007ff4b414c460d480d480008ff7f454e490ed80ed80009ff7f7f7f4b10cc10cc000aff7f7f7f7f10cc10cc000bff7f7f7f7f18ce180600",
    "00ff2d003500000000000101053b203a2607080708010205402c3f34073a073a010305443a443908340866010405483f483e092e092e0105054b434c4309f609f60106054e474f470abe0abe0007057f4a7f4b0bea0bea0008057f7f7f7f0bea0bea0009ff7f7f7f7f0bea0bea000aff7f7f7f7f0bea0bea000bff7f7f7f7f18ce180600",
    "00ff2d003800000000000101053d203d2607080708010205422c4037073a073a010305473c443c083408660104057f41483f092e092e0105057f7f504309f609f60106057f7f7f470abe0abe0007ff7f7f7f7f0abe0abe0008ff7f7f7f7f0abe0abe0009ff7f7f7f7f0abe0abe000aff7f7f7f7f0abe0abe000bff7f7f7f7f18ce180600",
    "00ff2d003800000000000101053d203d2607080708010205422c4037073a073a010305473c443c083408660104057f41483f092e092e0105057f7f504309f609f60106057f7f7f470abe0abe0007ff7f7f7f7f0abe0abe0008ff7f7f7f7f0abe0abe0009ff7f7f7f7f0abe0abe000aff7f7f7f7f0abe0abe000bff7f7f7f7f18ce180600",
    "00ff37003700000000000101053c263c2607d007d001020541364136092e092e0103ff463b463b0b220b540004ff4b404b400e100e100005ff50455245122a122a0006ff7f4a554a151815180007ff7f7f7f4f190018060008ff7f7f7f7f190018060009ff7f7f7f7f19001806000aff7f7f7f7f19001806000bff7f7f7f7f1900180600",
    "00ff2e0037000000000001010533263a26073a073a010205382d3d3607d007d00103053b324039086608980104053e37433c092e092e010505423a463f09f60a280106ff463d4b420b220b540007ff4b414e450c800c800008ff7f45514a0e100e100009ff7f7f7f4d109a109a000aff7f7f7f7f109a109a000bff7f7f7f7f1900180600",
    "00ff36003500000000000101053b263a2606d606d601020540353f34073a073a010305443a443907d007d0010405483f483e086608980105054b434c43092e092e0106054e474f4709f60a280007057f4a524b0b220b540008057f7f7f4e0bb80bb80009ff7f7f7f7f0bb80bb8000aff7f7f7f7f0bb80bb8000bff7f7f7f7f1900180600",
    "00ff3c003c00000000000101054126412606d606d6010205463b463b073a073a0103054b404a4007d007d00104057f454e43086608980105057f7f5146092e092e0106057f7f7f4909f60a280007ff7f7f7f7f09f60a280008ff7f7f7f7f09f60a280009ff7f7f7f7f09f60a28000aff7f7f7f7f09f60a28000bff7f7f7f7f1900180600",
    "00ff3c003c00000000000101054126412606d606d6010205463b463b073a073a0103054b404a4007d007d00104057f454e43086608980105057f7f5146092e092e0106057f7f7f4909f60a280007ff7f7f7f7f09f60a280008ff7f7f7f7f09f60a280009ff7f7f7f7f09f60a28000aff7f7f7f7f09f60a28000bff7f7f7f7f1900180600",
    "00ff32002c00000000000101053c283029073007620102054037342d07e40816010305443d383108b608e801040548413c350ab40af00005ff4c4540390d700da20006ff7f49443d111c114e0007ff7f7f7f4113b013b00008ff7f7f7f7f13b013b00009ff7f7f7f7f13b013b0000aff7f7f7f7f13b013b0000bff7f7f7f7f13ec141e00",
    "00ff32002c00000000000101053c283029067206ae0102054037342d07300762010305443d383107e4081601040548413c3508b608e80105ff4c454039099c09d80106ff5049443d0ab40af00007ff7f4d48410bc20bfe0008ff7f7f56450d700da20009ff7f7f7f510f320f64000aff7f7f7f7f0f320f64000bff7f7f7f7f13ec141e00",
    "00ff32002c00000000000101053c28302905d2060e0102054037342d067206ae010305443d38310730076201040548413c3507e408160105ff4c45403908b608e80106ff7f49443d099c09d80007ff7f7f7f410ab40af00008ff7f7f7f7f0b680b7c0009ff7f7f7f7f0b680b7c000aff7f7f7f7f0b680b7c000bff7f7f7f7f13ec141e00",
    "00ff3c003000000000000101054032342d05d2060e010205443d3831067206ae01030548413c35073007620104057f45443907e408160105ff7f7f7f4108b608e80106ff7f7f7f7f08b608e80007ff7f7f7f7f08b608e80008ff7f7f7f7f08b608e80009ff7f7f7f7f08b608e8000aff7f7f7f7f08b608e8000bff7f7f7f7f13ec141e00",
    "00ff3c003000000000000101054032342d05d2060e010205443d3831067206ae01030548413c35073007620104057f45443907e408160105ff7f7f7f4108b608e80106ff7f7f7f7f08b608e80007ff7f7f7f7f08b608e80008ff7f7f7f7f08b608e80009ff7f7f7f7f08b608e8000aff7f7f7f7f08b608e8000bff7f7f7f7f13ec141e00",
    "00ff32002c00000000000101053c283029071207440102054037342d07da0802010305443d383108a208d401040548413c350abe0af00005ff4c4540390d660da20006ff7f49443d1112114e0007ff7f7f7f411360137e0008ff7f7f7f7f1360137e0009ff7f7f7f7f1360137e000aff7f7f7f7f1360137e000bff7f7f7f7f13ce140000",
    "00ff32002c00000000000101053c283029067206ae0102054037342d07120744010305443d383107da080201040548413c3508a208d40105ff4c45403909a609e20106ff5049443d0abe0af00007ff7f4d48410bea0c1c0008ff7f7f56450d660da20009ff7f7f7f510f280f6e000aff7f7f7f7f0f280f6e000bff7f7f7f7f13ce140000",
    "00ff32002c00000000000101053c28302905f006180102054037342d067206ae010305443d38310712074401040548413c3507da08020105ff4c45403908a208d40106ff7f49443d09a609e20007ff7f7f7f410abe0af00008ff7f7f7f7f0abe0af00009ff7f7f7f7f0abe0af0000aff7f7f7f7f0abe0af0000bff7f7f7f7f13ce140000",
    "00ff3c003000000000000101054032342d05f00618010205443d3831067206ae01030548413c35071207440104057f45443907da08020105ff7f7f484108a208d40106ff7f7f7f4509a609e20007ff7f7f7f7f09a609e20008ff7f7f7f7f09a609e20009ff7f7f7f7f09a609e2000aff7f7f7f7f09a609e2000bff7f7f7f7f13ce140000",
    "00ff3c003000000000000101054032342d05f00618010205443d3831067206ae01030548413c35071207440104057f45443907da08020105ff7f7f484108a208d40106ff7f7f7f4509a609e20007ff7f7f7f7f09a609e20008ff7f7f7f7f09a609e20009ff7f7f7f7f09a609e2000aff7f7f7f7f09a609e2000bff7f7f7f7f13ce140000",
];

pub fn macan_matches_factory_records(loaded_slot: usize, records: &[u8]) -> bool {
    let Some(hex) = MACAN_FACTORY_RECORDS_HEX.get(loaded_slot) else {
        return false;
    };
    decode_hex(hex).is_some_and(|expected| expected.as_slice() == records)
}

/// Read-only Macan live table capture matching `MacanFanReference.ReadLiveTable`.
pub fn read_macan_live_table<R: EcXramReader + ?Sized>(reader: &R) -> String {
    if reader.read_chip_id() != Some(QUANTA_EXPECTED_CHIP_ID) {
        return "Macan fan diagnostics require ITE IT5570.".into();
    }
    let read_selectors = || {
        Some((
            reader.read_xram_byte(XRAM_VARIANT_SELECTOR)?,
            reader.read_xram_byte(XRAM_FANM)?,
            reader.read_xram_byte(XRAM_LOADED_SLOT)?,
        ))
    };
    let (Some(before), Some(first), Some(second), Some(after)) = (
        read_selectors(),
        reader.read_xram_bytes(XRAM_FAN_TABLE_BASE, STANDARD_SNAPSHOT_LEN),
        reader.read_xram_bytes(XRAM_FAN_TABLE_BASE, STANDARD_SNAPSHOT_LEN),
        read_selectors(),
    ) else {
        return "Could not capture a coherent Macan fan table (read failed or changed during capture).".into();
    };
    if before != after || first != second || first.len() != STANDARD_SNAPSHOT_LEN {
        return "Could not capture a coherent Macan fan table (read failed or changed during capture).".into();
    }
    let (sku, mode, slot) = before;
    let group = decode_macan_cooling_group(sku);
    let description =
        format!("FANM {mode}, selector 0x{sku:02X}, cooling group {group}, loaded slot {slot}");
    let expected_slot = group * 5 + if mode < 5 { usize::from(mode) } else { 2 };
    if expected_slot == usize::from(slot) && macan_matches_factory_records(slot.into(), &first) {
        format!("Factory bytes match ({description}).")
    } else {
        format!(
            "Factory bytes differ ({description}). XRAM 0x0800–0x0883 {}",
            encode_hex_upper(&first)
        )
    }
}

pub(crate) fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    let trimmed = hex.trim();
    if !trimmed.len().is_multiple_of(2) {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for &pair in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

pub(crate) fn encode_hex_lower(bytes: &[u8]) -> String {
    crate::updater::sha256::bytes_to_hex_lower(bytes)
}

pub(crate) fn encode_hex_upper(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0F) as usize] as char);
    }
    out
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
