//! Centralized `FanHardwareProfileRegistry` & `FanReferenceResolver`
//! binding identity matching, layouts, verified capabilities, and reference resolution.
//! Never infers compatibility from EC chip ID or register address alone.

use crate::fans::quanta::{NativeFanTableBinaryCodec, format_wmi_mode_name};
use crate::fans::references::{
    ClubmanFanReference, CompassFanReference, DiscoveryFanReference, EtronFanReference,
    FactoryFanReference, MacanFanReference, Phn1672FanReference, ZpcFanReference, ZpcFanTable,
    ZpdFanReference,
};
use crate::fans::types::{
    FactoryFanTable, FanControlAuthority, FanFamilyId, FanHardwareCapabilities,
    FanReferenceIdentity, NativeFanTableLayout,
};

pub const VARIANT_INFERENCE_TOLERANCE_RPM: i32 = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FanVariantSource {
    None,
    AssumedDefaultVariant0,
    InferredFromMeasuredMaxRpm,
    DirectEcXramSelector,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanRpmEstimate {
    pub minimum_rpm: i32,
    pub maximum_rpm: i32,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactoryFanPreviewCurve {
    pub wmi_mode: u8,
    pub mode_name: &'static str,
    pub is_mode_mapping_verified: bool,
    pub status_label: String,
    pub variant_bit: i32,
    pub cpu_lead_in_rpm: i32,
    pub gpu_lead_in_rpm: i32,
    pub cpu_temperatures: Vec<i32>,
    pub cpu_targets: Vec<i32>,
    pub gpu_temperatures: Vec<i32>,
    pub gpu_targets: Vec<i32>,
    pub terminal_cpu_rpm: Option<i32>,
    pub terminal_gpu_rpm: Option<i32>,
    pub zpc_table: Option<ZpcFanTable>,
    pub fanm: u8,
}

/// Centralized profile descriptor matching `FanHardwareProfile.cs`.
#[derive(Debug, Clone)]
pub struct FanHardwareProfile {
    pub family: FanFamilyId,
    pub profile_id: &'static str,
    pub layout: NativeFanTableLayout,
    pub capabilities: FanHardwareCapabilities,
    pub supports_direct_ec_variant_selector: bool,
}

impl FanHardwareProfile {
    pub fn matches(&self, identity: Option<&FanReferenceIdentity>) -> bool {
        match self.profile_id {
            "Neo16S" => FanReferenceResolver::matches_phn16s71(identity),
            "Macan" => MacanFanReference::matches(identity),
            "Compass" => CompassFanReference::matches(identity),
            "Discovery" => DiscoveryFanReference::matches(identity),
            "Zpc" => ZpcFanReference::matches(identity),
            "Zpd" => ZpdFanReference::matches(identity),
            "Etron" => EtronFanReference::matches(identity),
            _ => false,
        }
    }

    pub fn get_factory_table(&self, wmi_mode: u8, variant_bit: i32) -> Option<FactoryFanTable> {
        match self.profile_id {
            "Neo16S" => FactoryFanReference::get_table(wmi_mode, variant_bit),
            "Macan" => MacanFanReference::get_factory_table(wmi_mode, variant_bit)
                .or_else(|| MacanFanReference::get_factory_table(1, variant_bit.clamp(0, 3))),
            "Compass" => FactoryFanReference::create_compass_table(wmi_mode, None),
            "Discovery" => DiscoveryFanReference::get_factory_table(wmi_mode, variant_bit),
            "Etron" => EtronFanReference::get_factory_table(wmi_mode, variant_bit),
            _ => None,
        }
    }
}

/// Single authoritative registry for every verified/qualified EC fan hardware profile.
#[derive(Debug, Default)]
pub struct FanHardwareProfileRegistry;

impl FanHardwareProfileRegistry {
    pub fn all_profiles() -> Vec<FanHardwareProfile> {
        vec![
            FanHardwareProfile {
                family: FanFamilyId::Neo16S,
                profile_id: "Neo16S",
                layout: NativeFanTableLayout::neo16s(),
                capabilities: FanHardwareCapabilities::phn16s71_ec108(),
                supports_direct_ec_variant_selector: true,
            },
            FanHardwareProfile {
                family: FanFamilyId::Macan,
                profile_id: "Macan",
                layout: NativeFanTableLayout::macan(),
                capabilities: FanHardwareCapabilities::phn1673_ec108(),
                supports_direct_ec_variant_selector: true,
            },
            FanHardwareProfile {
                family: FanFamilyId::Compass,
                profile_id: "Compass",
                layout: NativeFanTableLayout::compass(),
                capabilities: FanHardwareCapabilities::phn1671_ec105(),
                supports_direct_ec_variant_selector: false,
            },
            FanHardwareProfile {
                family: FanFamilyId::Discovery,
                profile_id: "Discovery",
                layout: NativeFanTableLayout::discovery(),
                capabilities: FanHardwareCapabilities::discovery_ec106(),
                supports_direct_ec_variant_selector: true,
            },
            FanHardwareProfile {
                family: FanFamilyId::Zpc,
                profile_id: "Zpc",
                layout: NativeFanTableLayout::emira(),
                capabilities: FanHardwareCapabilities::ph1673_ec105(),
                supports_direct_ec_variant_selector: true,
            },
            FanHardwareProfile {
                family: FanFamilyId::Zpc,
                profile_id: "Zpd",
                layout: NativeFanTableLayout::emira(),
                capabilities: FanHardwareCapabilities::ph1873_ec109(),
                supports_direct_ec_variant_selector: true,
            },
            FanHardwareProfile {
                family: FanFamilyId::Etron,
                profile_id: "Etron",
                layout: NativeFanTableLayout::etron(),
                capabilities: FanHardwareCapabilities::etron_ec105(),
                supports_direct_ec_variant_selector: true,
            },
        ]
    }

    pub fn try_resolve(identity: Option<&FanReferenceIdentity>) -> Option<FanHardwareProfile> {
        let id = identity?;
        Self::all_profiles()
            .into_iter()
            .find(|profile| profile.matches(Some(id)))
    }

    pub fn try_get(family: FanFamilyId) -> Option<FanHardwareProfile> {
        Self::all_profiles()
            .into_iter()
            .find(|p| p.family == family)
    }

    pub fn supports_rom_boost(identity: Option<&FanReferenceIdentity>) -> bool {
        let Some(id) = identity else {
            return false;
        };
        if id
            .board_product
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty)
        {
            return false;
        }
        (Phn1672FanReference::matches(Some(id))
            && id.bios_version.as_deref() == Some(Phn1672FanReference::VERIFIED_BIOS_VERSION))
            || (ClubmanFanReference::matches(Some(id))
                && matches!(
                    id.bios_version.as_deref(),
                    Some(ClubmanFanReference::VERIFIED_BIOS_VERSION)
                        | Some(ClubmanFanReference::LEGACY_BIOS_VERSION)
                ))
    }

    pub fn try_resolve_gated(identity: &FanReferenceIdentity) -> Option<FanReferenceResolution> {
        if Phn1672FanReference::matches_model(identity) {
            return Some(FanReferenceResolver::unsupported(
                Some(identity.clone()),
                Some(Phn1672FanReference::diagnostic_reason(identity)),
            ));
        }
        if ClubmanFanReference::matches_model(identity) {
            return Some(FanReferenceResolver::unsupported(
                Some(identity.clone()),
                Some(ClubmanFanReference::diagnostic_reason(identity)),
            ));
        }
        None
    }
}

/// Hardware-aware resolution result matching `FanReferenceResolution`.
#[derive(Debug, Clone)]
pub struct FanReferenceResolution {
    pub has_verified_reference: bool,
    pub has_read_only_preview: bool,
    pub supports_direct_ec_variant_selector: bool,
    pub requires_ac_for_native_fan_edits: bool,
    pub layout: Option<NativeFanTableLayout>,
    pub reference_source: String,
    pub variant_bit: i32,
    pub variant_source: FanVariantSource,
    pub identity: Option<FanReferenceIdentity>,
    pub variant_detail: Option<String>,
    pub profile: Option<FanHardwareProfile>,
    pub observed_factory_table: Option<FactoryFanTable>,
}

impl FanReferenceResolution {
    pub fn authority(&self) -> FanControlAuthority {
        FanControlAuthority::from_capabilities(self.profile.as_ref().map(|p| &p.capabilities))
    }

    pub fn try_get_table(&self, mode: u8) -> Option<FactoryFanTable> {
        if !self.has_verified_reference {
            return None;
        }
        self.profile
            .as_ref()
            .and_then(|p| p.get_factory_table(mode, self.variant_bit))
    }

    pub fn try_get_read_only_preview(&self, wmi_mode: u8) -> Option<FactoryFanPreviewCurve> {
        if !self.has_read_only_preview {
            return None;
        }
        let profile = self.profile.as_ref()?;
        match profile.profile_id {
            "Macan" => {
                let table = MacanFanReference::get_factory_table(wmi_mode, self.variant_bit)?;
                let (ct, ctgt, cl) =
                    NativeFanTableBinaryCodec::build_rising_curve(&table.stages, false);
                let (gt, gtgt, gl) =
                    NativeFanTableBinaryCodec::build_rising_curve(&table.stages, true);
                Some(FactoryFanPreviewCurve {
                    wmi_mode,
                    mode_name: table.mode_name,
                    is_mode_mapping_verified: true,
                    status_label: String::new(),
                    variant_bit: self.variant_bit,
                    cpu_lead_in_rpm: cl,
                    gpu_lead_in_rpm: gl,
                    cpu_temperatures: ct,
                    cpu_targets: ctgt,
                    gpu_temperatures: gt,
                    gpu_targets: gtgt,
                    terminal_cpu_rpm: Some(table.max_cpu_rpm()),
                    terminal_gpu_rpm: Some(table.max_gpu_rpm()),
                    zpc_table: None,
                    fanm: table.ec_mode_code as u8,
                })
            }
            "Compass" => {
                let slot = CompassFanReference::factory_slot_for_mode(wmi_mode)?;
                let (ct, ctgt, cl) = CompassFanReference::get_rising_curve(slot, false);
                let (gt, gtgt, gl) = CompassFanReference::get_rising_curve(slot, true);
                let term_cpu = ctgt.iter().copied().chain(std::iter::once(cl)).max();
                let term_gpu = gtgt.iter().copied().chain(std::iter::once(gl)).max();
                Some(FactoryFanPreviewCurve {
                    wmi_mode,
                    mode_name: format_wmi_mode_name(wmi_mode),
                    is_mode_mapping_verified: true,
                    status_label: String::new(),
                    variant_bit: 0,
                    cpu_lead_in_rpm: cl,
                    gpu_lead_in_rpm: gl,
                    cpu_temperatures: ct,
                    cpu_targets: ctgt,
                    gpu_temperatures: gt,
                    gpu_targets: gtgt,
                    terminal_cpu_rpm: term_cpu,
                    terminal_gpu_rpm: term_gpu,
                    zpc_table: None,
                    fanm: slot as u8,
                })
            }
            "Zpc" | "Zpd" => {
                let is_zpd = profile.profile_id == "Zpd";
                let mut zpc_table = None;
                let mut fanm = 0u8;
                if !is_zpd
                    && let Some(known_fanm) =
                        ZpcFanReference::try_get_verified_fanm_for_wmi_mode(wmi_mode)
                {
                    fanm = known_fanm;
                    zpc_table = ZpcFanReference::get_factory_table(fanm, self.variant_bit);
                }
                if let Some(obs) = &self.observed_factory_table
                    && obs.wmi_mode == wmi_mode
                    && obs.layout.layout_id == "PH16-73-ZPC"
                {
                    fanm = obs.ec_mode_code as u8;
                    zpc_table = Some(ZpcFanTable {
                        stages: obs.stages.clone(),
                    });
                }
                let mode_name = format_wmi_mode_name(wmi_mode);
                if let Some(table) = zpc_table {
                    let (ct, ctgt, cl) = table.get_rising_curve(false);
                    let (gt, gtgt, gl) = table.get_rising_curve(true);
                    let term_cpu = Some(table.cpu_custom_ceiling_rpm());
                    let term_gpu = Some(table.gpu_custom_ceiling_rpm());
                    Some(FactoryFanPreviewCurve {
                        wmi_mode,
                        mode_name,
                        is_mode_mapping_verified: true,
                        status_label: format!(
                            "Verified {mode_name} factory preview (FANM {fanm}, variant {}).",
                            self.variant_bit
                        ),
                        variant_bit: self.variant_bit,
                        cpu_lead_in_rpm: cl,
                        gpu_lead_in_rpm: gl,
                        cpu_temperatures: ct,
                        cpu_targets: ctgt,
                        gpu_temperatures: gt,
                        gpu_targets: gtgt,
                        terminal_cpu_rpm: term_cpu,
                        terminal_gpu_rpm: term_gpu,
                        zpc_table: Some(table),
                        fanm,
                    })
                } else {
                    let ceiling = if is_zpd {
                        (ZpdFanReference::MAXIMUM_RPM, ZpdFanReference::MAXIMUM_RPM)
                    } else {
                        (
                            ZpcFanReference::VERIFIED_TERMINAL_CPU_RPM,
                            ZpcFanReference::VERIFIED_TERMINAL_GPU_RPM,
                        )
                    };
                    Some(FactoryFanPreviewCurve {
                        wmi_mode,
                        mode_name,
                        is_mode_mapping_verified: false,
                        status_label: format!(
                            "Unverified mode mapping for {mode_name} (0x{wmi_mode:02X})."
                        ),
                        variant_bit: self.variant_bit,
                        cpu_lead_in_rpm: 0,
                        gpu_lead_in_rpm: 0,
                        cpu_temperatures: Vec::new(),
                        cpu_targets: Vec::new(),
                        gpu_temperatures: Vec::new(),
                        gpu_targets: Vec::new(),
                        terminal_cpu_rpm: Some(ceiling.0),
                        terminal_gpu_rpm: Some(ceiling.1),
                        zpc_table: None,
                        fanm: 0,
                    })
                }
            }
            _ => None,
        }
    }

    pub fn try_get_zpc_factory_table(&self, wmi_mode: u8) -> Option<FactoryFanTable> {
        let preview = self.try_get_read_only_preview(wmi_mode)?;
        if !preview.is_mode_mapping_verified {
            return None;
        }
        preview
            .zpc_table
            .map(|t| t.to_factory_fan_table(wmi_mode, preview.variant_bit, preview.fanm))
    }
}

/// Resolves hardware identity to a verified profile, read-only preview, or gated diagnostic.
#[derive(Debug, Default)]
pub struct FanReferenceResolver;

impl FanReferenceResolver {
    pub fn matches_phn16s71(identity: Option<&FanReferenceIdentity>) -> bool {
        let Some(id) = identity else {
            return false;
        };
        let model_ok = id.model.as_deref().map(str::trim).is_some_and(|m| {
            m.eq_ignore_ascii_case("PHN16S-71")
                || m.eq_ignore_ascii_case(FactoryFanReference::MODEL)
        });
        model_ok
            && matches!(
                id.ec_version.as_deref().map(str::trim),
                Some("1.08" | "1.8")
            )
    }

    pub fn unsupported(
        identity: Option<FanReferenceIdentity>,
        reason: Option<String>,
    ) -> FanReferenceResolution {
        FanReferenceResolution {
            has_verified_reference: false,
            has_read_only_preview: false,
            supports_direct_ec_variant_selector: false,
            requires_ac_for_native_fan_edits: false,
            layout: None,
            reference_source: reason
                .unwrap_or_else(|| "Unavailable (percentage boost only)".into()),
            variant_bit: 0,
            variant_source: FanVariantSource::None,
            identity,
            variant_detail: None,
            profile: None,
            observed_factory_table: None,
        }
    }

    pub fn resolve(
        identity: Option<&FanReferenceIdentity>,
        measured_cpu_max_rpm: Option<i32>,
        measured_gpu_max_rpm: Option<i32>,
        direct_ec_variant_bit: Option<i32>,
        direct_ec_detail: Option<&str>,
        observed_factory_table: Option<FactoryFanTable>,
    ) -> FanReferenceResolution {
        let Some(id) = identity else {
            return Self::unsupported(None, None);
        };
        if id.model.as_deref().map(str::trim).is_none_or(str::is_empty) {
            return Self::unsupported(Some(id.clone()), None);
        }

        if let Some(profile) = FanHardwareProfileRegistry::try_resolve(Some(id)) {
            return match profile.profile_id {
                "Neo16S" => {
                    let (variant_bit, variant_source) = match direct_ec_variant_bit {
                        Some(v @ (0 | 1)) => (v, FanVariantSource::DirectEcXramSelector),
                        _ => {
                            Self::infer_phn16s71_variant(measured_cpu_max_rpm, measured_gpu_max_rpm)
                        }
                    };
                    FanReferenceResolution {
                        has_verified_reference: true,
                        has_read_only_preview: false,
                        supports_direct_ec_variant_selector: true,
                        requires_ac_for_native_fan_edits: false,
                        layout: Some(profile.layout),
                        reference_source: "Predator PHN16S-71 (ZBJ-KQ EC 1.08)".into(),
                        variant_bit,
                        variant_source,
                        identity: Some(id.clone()),
                        variant_detail: direct_ec_detail.map(str::to_string),
                        profile: Some(profile),
                        observed_factory_table: None,
                    }
                }
                "Macan" => {
                    let has_group = matches!(direct_ec_variant_bit, Some(0..=3));
                    FanReferenceResolution {
                        has_verified_reference: true,
                        has_read_only_preview: has_group,
                        supports_direct_ec_variant_selector: true,
                        requires_ac_for_native_fan_edits: false,
                        layout: Some(profile.layout),
                        reference_source: "Predator PHN16-73 (Macan_ARX EC 1.08)".into(),
                        variant_bit: if has_group {
                            direct_ec_variant_bit.unwrap_or(0)
                        } else {
                            0
                        },
                        variant_source: if has_group {
                            FanVariantSource::DirectEcXramSelector
                        } else {
                            FanVariantSource::AssumedDefaultVariant0
                        },
                        identity: Some(id.clone()),
                        variant_detail: direct_ec_detail.map(str::to_string),
                        profile: Some(profile),
                        observed_factory_table: None,
                    }
                }
                "Compass" => FanReferenceResolution {
                    has_verified_reference: true,
                    has_read_only_preview: true,
                    supports_direct_ec_variant_selector: false,
                    requires_ac_for_native_fan_edits: false,
                    layout: Some(profile.layout),
                    reference_source: "Predator PHN16-71 (ZGRJ EC 1.05)".into(),
                    variant_bit: 0,
                    variant_source: FanVariantSource::None,
                    identity: Some(id.clone()),
                    variant_detail: None,
                    profile: Some(profile),
                    observed_factory_table: None,
                },
                "Discovery" => {
                    let group_known = matches!(direct_ec_variant_bit, Some(0..=3));
                    FanReferenceResolution {
                        has_verified_reference: group_known,
                        has_read_only_preview: false,
                        supports_direct_ec_variant_selector: true,
                        requires_ac_for_native_fan_edits: false,
                        layout: Some(profile.layout),
                        reference_source: if group_known {
                            format!(
                                "{} ({} ZGRB-E EC 1.06)",
                                id.model.as_deref().unwrap_or(""),
                                id.board_product.as_deref().unwrap_or("")
                            )
                        } else {
                            "ZGRB-E native reference; live factory qualification pending".into()
                        },
                        variant_bit: direct_ec_variant_bit.unwrap_or(0),
                        variant_source: if group_known {
                            FanVariantSource::DirectEcXramSelector
                        } else {
                            FanVariantSource::None
                        },
                        identity: Some(id.clone()),
                        variant_detail: direct_ec_detail.map(str::to_string),
                        profile: Some(profile),
                        observed_factory_table: None,
                    }
                }
                "Zpc" | "Zpd" => {
                    let is_zpd = profile.profile_id == "Zpd";
                    let obs =
                        observed_factory_table.filter(|t| t.layout.layout_id == "PH16-73-ZPC");
                    let eff_variant = obs
                        .as_ref()
                        .map(|t| t.variant_bit)
                        .or(direct_ec_variant_bit);
                    let has_direct = matches!(eff_variant, Some(0 | 1));
                    FanReferenceResolution {
                        has_verified_reference: false,
                        has_read_only_preview: true,
                        supports_direct_ec_variant_selector: true,
                        requires_ac_for_native_fan_edits: is_zpd,
                        layout: Some(profile.layout),
                        reference_source: if is_zpd {
                            "Predator PH18-73 ZPD EC 1.09 (mode-specific factory reference)".into()
                        } else {
                            "Predator PH16-73 ZPC EC 1.05 (mode-specific factory reference)".into()
                        },
                        variant_bit: if has_direct {
                            eff_variant.unwrap_or(0)
                        } else {
                            0
                        },
                        variant_source: if has_direct {
                            FanVariantSource::DirectEcXramSelector
                        } else {
                            FanVariantSource::AssumedDefaultVariant0
                        },
                        identity: Some(id.clone()),
                        variant_detail: direct_ec_detail.map(str::to_string),
                        profile: Some(profile),
                        observed_factory_table: obs,
                    }
                }
                _ => {
                    let has_group = matches!(direct_ec_variant_bit, Some(0..=3));
                    FanReferenceResolution {
                        has_verified_reference: has_group,
                        has_read_only_preview: false,
                        supports_direct_ec_variant_selector: true,
                        requires_ac_for_native_fan_edits: false,
                        layout: Some(profile.layout),
                        reference_source: "PH16-72 ZGWB-E EC 1.05".into(),
                        variant_bit: direct_ec_variant_bit.unwrap_or(0),
                        variant_source: if has_group {
                            FanVariantSource::DirectEcXramSelector
                        } else {
                            FanVariantSource::None
                        },
                        identity: Some(id.clone()),
                        variant_detail: direct_ec_detail.map(str::to_string),
                        profile: Some(profile),
                        observed_factory_table: None,
                    }
                }
            };
        }

        if let Some(gated) = FanHardwareProfileRegistry::try_resolve_gated(id) {
            return gated;
        }

        if id
            .model
            .as_deref()
            .is_some_and(|m| preysense_defs::contains_ignore_ascii_case(m, "PHN16S-71"))
        {
            let ec_label = id.ec_version.as_deref().unwrap_or("unknown").trim();
            return Self::unsupported(
                Some(id.clone()),
                Some(format!(
                    "Unverified EC version '{ec_label}' (percentage boost only)"
                )),
            );
        }

        Self::unsupported(Some(id.clone()), None)
    }

    /// Infers PHN16S-71 cooling variant from measured max RPMs (rejects disagreements).
    pub fn infer_phn16s71_variant(
        measured_cpu_max_rpm: Option<i32>,
        measured_gpu_max_rpm: Option<i32>,
    ) -> (i32, FanVariantSource) {
        let cpu_match = match_single_variant(measured_cpu_max_rpm, 6800, 4850);
        let gpu_match = match_single_variant(measured_gpu_max_rpm, 6400, 4900);
        let has_cpu = measured_cpu_max_rpm.is_some_and(|v| v > 0);
        let has_gpu = measured_gpu_max_rpm.is_some_and(|v| v > 0);

        if (!has_cpu && !has_gpu)
            || (has_cpu && cpu_match.is_none())
            || (has_gpu && gpu_match.is_none())
            || (cpu_match.is_some() && gpu_match.is_some() && cpu_match != gpu_match)
        {
            return (0, FanVariantSource::AssumedDefaultVariant0);
        }
        (
            cpu_match.or(gpu_match).unwrap_or(0),
            FanVariantSource::InferredFromMeasuredMaxRpm,
        )
    }
}

fn match_single_variant(measured: Option<i32>, v0: i32, v1: i32) -> Option<i32> {
    let rpm = measured.filter(|&v| v > 0)?;
    let near_v0 = (rpm - v0).abs() <= VARIANT_INFERENCE_TOLERANCE_RPM;
    let near_v1 = (rpm - v1).abs() <= VARIANT_INFERENCE_TOLERANCE_RPM;
    match (near_v0, near_v1) {
        (true, false) => Some(0),
        (false, true) => Some(1),
        _ => None,
    }
}
