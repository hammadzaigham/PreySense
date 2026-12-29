//! Bounded ZPC (`PH16-73`, `Emira_ARX`, EC 1.05, ITE `0x5570`) two-phase fan
//! validation planner, self-restoring transaction state machine, recovery
//! journal codec, Macan 330 W barrel confirmation gate, and read-only ACTP
//! diagnostic report builder matching `ZpcFanReference.cs`,
//! `ZpcFanTableCompiler.cs`, `ZpcFanProbeTransaction.cs`, and
//! `ZpcFanValidation.cs`.
//!
//! Strictly behind [`ZpcValidationTransport`] with zero live hardware access.

use serde_json::{Value, json};

use super::actp_profiles::{
    FanReferenceIdentity, MACAN_ACTP_PROFILE, QUANTA_EXPECTED_CHIP_ID,
    ReadOnlyActpDiagnosticProfile, STANDARD_SNAPSHOT_LEN, XRAM_FAN_STAGE, XRAM_FAN_TABLE_BASE,
    XRAM_FANM, XRAM_VARIANT_SELECTOR, decode_hex, encode_hex_lower, matches_zpc, try_get_profile,
    try_get_read_only_diagnostic_profile,
};
use super::ec_telemetry::{EcThermalTelemetry, ReadOnlyActpDiagnosticSnapshot, format_inlet_label};
use super::sanitizer::sanitize_default;

pub const ZPC_VALIDATE_FLAG: &str = "--validate-zpc-fan-write";
pub const ZPC_RECOVER_FLAG: &str = "--recover-zpc-fan-write";
pub const ZPC_DIAGNOSE_ACTP_FLAG: &str = "--diagnose-zpc-actp";
pub const ZPC_VALIDATE_ACTP_WRITE_FLAG: &str = "--validate-zpc-actp-write";
pub const ZPC_APPLY_ACTP_DOWNSHIFT_FLAG: &str = "--apply-zpc-actp-downshift";
pub const ZPC_RECOVER_ACTP_WRITE_FLAG: &str = "--recover-zpc-actp-write";
pub const VALIDATE_MACAN_ACTP_FLAG: &str = "--validate-macan-actp-write";
pub const RECOVER_MACAN_ACTP_FLAG: &str = "--recover-macan-actp-write";
pub const CONFIRM_EXPERIMENTAL_WRITE_FLAG: &str = "--confirm-experimental-write";
pub const CONFIRM_MACAN_ADAPTER_FLAG: &str = "--confirm-factory-barrel-330w-or-higher";

pub const ZPC_EXPECTED_CHIP_ID: u16 = QUANTA_EXPECTED_CHIP_ID;
pub const ZPC_MAX_JOURNAL_BYTES: usize = 4096;
pub const ZPC_RECORD_SIZE: usize = 11;
pub const ZPC_STAGE_COUNT: usize = 11;
pub const ZPC_TABLE_SIZE_BYTES: usize = ZPC_RECORD_SIZE * ZPC_STAGE_COUNT; // 121
pub const ZPC_SNAPSHOT_SIZE_BYTES: usize = STANDARD_SNAPSHOT_LEN; // 132
pub const ZPC_WRITABLE_STAGE_COUNT: usize = ZPC_STAGE_COUNT - 1; // 10 (0..=9)
pub const ZPC_WRITABLE_STAGE_BYTES: usize = ZPC_WRITABLE_STAGE_COUNT * ZPC_RECORD_SIZE; // 110
pub const ZPC_TERMINAL_STAGE_INDEX: usize = ZPC_STAGE_COUNT - 1; // 10
pub const ZPC_CPU_RPM_HI_OFFSET: usize = 6;
pub const ZPC_CPU_RPM_LO_OFFSET: usize = 7;

pub const ZPC_TABLE_BASE_ADDRESS: u16 = XRAM_FAN_TABLE_BASE;
pub const ZPC_VARIANT_SELECTOR_ADDRESS: u16 = XRAM_VARIANT_SELECTOR;
pub const ZPC_FANM_ADDRESS: u16 = XRAM_FANM;
pub const ZPC_FAN_STAGE_ADDRESS: u16 = XRAM_FAN_STAGE;

pub const ZPC_TURBO_WMI_MODE: u8 = 0x05;
pub const ZPC_TURBO_FANM_SLOT: u8 = 0;

pub const ZPC_PROBE_DELTA_RPM: i32 = 50;
pub const ZPC_MIN_RESPONSE_DELTA_RPM: i32 = 500;
pub const ZPC_PREFERRED_RESPONSE_DELTA_RPM: i32 = 1000;
pub const ZPC_MAX_SAFE_TEMP_C: i32 = 90;
pub const ZPC_SMALL_PROBE_MEASURABLE_THRESHOLD: i32 = 25;
pub const ZPC_RESPONSE_PROBE_MEASURABLE_THRESHOLD: i32 = 150;
pub const ZPC_DISABLED_TRANSITION_C: u8 = 127;

pub const ZPC_PHASE1_NAME: &str = "phase1-write-verification";
pub const ZPC_PHASE2_NAME: &str = "phase2-rpm-response";

const ZPC_SLOT_TO_DISTINCT_TABLE: [usize; 10] = [0, 1, 2, 3, 3, 0, 4, 2, 3, 3];

// Table bytes extracted from PH16-73 V1.53 capsule offset 0x1F7F78 (EC image offset 0x10148).
const ZPC_DISTINCT_TABLES_HEX: [&str; 5] = [
    "00ff37003700000000000101053c263c26083408340102054136413609c409c40103ff463b463b0c1c0c1c0004ff4b404b400f0a0f0a0005ff50454e45132413240006ff7f4a524a157c157c0007ff7f7f7f4d177017d40008ff7f7f7f7f177017d40009ff7f7f7f7f177017d4000aff7f7f7f7f177017d400",
    "00ff2e0037000000000001010533263a26079e079e010205382d3d36083408340103053b32403908fc08fc0104053e37433c09c409c4010505423a463f0af00af00106ff463d4b420c1c0c1c0007ff4b414e450d7a0d7a0008ff7f457f4a0f0a0f0a0009ff7f7f7f7f0f0a0f0a000aff7f7f7f7f177017d400",
    "00ff2d0035000000000001010534263a26070807080102053f2c3f34079e079e0103054433443908340834010405483e483e08fc08fc0105054b434c4309c409c4010605504756470af00af00007057f4a7f4b0c1c0c1c0008ff7f7f7f7f0c1c0c1c0009ff7f7f7f7f0c1c0c1c000aff7f7f7f7f177017d400",
    "00ff3c0037000000000001010541263c2607080708010205463b4136079e079e0103054b40463b083408340104057f454a3f08fc08fc0105057f7f504409c409c40106057f7f7f490af00af00007ff7f7f7f7f0af00af00008ff7f7f7f7f0af00af00009ff7f7f7f7f0af00af0000aff7f7f7f7f177017d400",
    "00ff2e0037000000000001010533263a26079e079e010205382d3d36083408340103053b32403908fc08fc0104053e37433c09c409c4010505423a463f0af00af00106ff463d4b420c1c0c1c0007ff4b414e450d7a0d7a0008ff7f45554a0f0a0f0a0009ff7f7f7f4d10fe10fe000aff7f7f7f7f177017d400",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZpcFanStage {
    pub index: usize,
    pub transition_counter_raw: u8,
    pub cpu_rise_c: u8,
    pub cpu_fall_c: u8,
    pub gpu_rise_c: u8,
    pub gpu_fall_c: u8,
    pub cpu_target_rpm: u16,
    pub gpu_target_rpm: u16,
    pub filter_flag_raw: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZpcFanTable {
    pub stages: Vec<ZpcFanStage>,
}

impl ZpcFanTable {
    pub fn cpu_custom_ceiling_rpm(&self) -> i32 {
        self.stages
            .last()
            .map_or(0, |s| i32::from(s.cpu_target_rpm))
    }

    pub fn gpu_custom_ceiling_rpm(&self) -> i32 {
        self.stages
            .last()
            .map_or(0, |s| i32::from(s.gpu_target_rpm))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZpcProbeSnapshot {
    pub wmi_mode: u8,
    pub fanm: u8,
    pub variant_bit: i32,
    pub active_stage: usize,
    pub snapshot_132: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZpcByteWriteStep {
    pub step_index: usize,
    pub address: u16,
    pub table_offset: usize,
    pub original_byte: u8,
    pub proposed_byte: u8,
    pub resulting_cpu_rpm: i32,
    pub expected_after_132: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZpcProbePlan {
    pub phase_name: String,
    pub wmi_mode: u8,
    pub fanm: u8,
    pub variant_bit: i32,
    pub stage_index: usize,
    pub address: u16,
    pub table_offset: usize,
    pub original_bytes: Vec<u8>,
    pub proposed_bytes: Vec<u8>,
    pub original_cpu_rpm: i32,
    pub proposed_cpu_rpm: i32,
    pub next_stage_cpu_rpm: i32,
    pub baseline_132: Vec<u8>,
    pub expected_132: Vec<u8>,
    pub steps: Vec<ZpcByteWriteStep>,
}

impl ZpcProbePlan {
    pub fn byte_length(&self) -> usize {
        self.proposed_bytes.len()
    }

    pub fn delta_cpu_rpm(&self) -> i32 {
        self.proposed_cpu_rpm - self.original_cpu_rpm
    }

    pub fn original_byte(&self) -> u8 {
        self.original_bytes.last().copied().unwrap_or(0)
    }

    pub fn proposed_byte(&self) -> u8 {
        self.proposed_bytes.last().copied().unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZpcRpmResponseSummary {
    pub baseline_sample_count: usize,
    pub modified_sample_count: usize,
    pub restored_sample_count: usize,
    pub baseline_median_cpu_rpm: Option<i32>,
    pub modified_median_cpu_rpm: Option<i32>,
    pub restored_median_cpu_rpm: Option<i32>,
    pub baseline_peak_cpu_rpm: Option<i32>,
    pub modified_peak_cpu_rpm: Option<i32>,
    pub restored_peak_cpu_rpm: Option<i32>,
    pub delta_median_cpu_rpm: Option<i32>,
    pub delta_peak_cpu_rpm: Option<i32>,
    pub restored_delta_from_baseline_cpu_rpm: Option<i32>,
    pub measurable_threshold_rpm: i32,
    pub measurable_response: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZpcProbeResult {
    pub write_attempted: bool,
    pub write_verified: bool,
    pub mutation_persisted: bool,
    pub sampling_completed: bool,
    pub measurable_rpm_response: Option<bool>,
    pub restored: bool,
    pub detail: String,
    pub plan: Option<ZpcProbePlan>,
    pub rpm_response: Option<ZpcRpmResponseSummary>,
}

impl ZpcProbeResult {
    pub const fn phase_succeeded(&self) -> bool {
        self.write_verified && self.mutation_persisted && self.sampling_completed && self.restored
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZpcTwoPhaseResult {
    pub phase1_write_verification: ZpcProbeResult,
    pub phase2_attempted: bool,
    pub phase2_skipped_reason: Option<String>,
    pub phase2_rpm_response: Option<ZpcProbeResult>,
    pub all_restored: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZpcRecoveryJournal {
    pub signature: FanReferenceIdentity,
    pub wmi_mode: u8,
    pub fanm: u8,
    pub variant_bit: i32,
    pub stage_index: usize,
    pub chip_id: u16,
    pub address: u16,
    pub original_byte: u8,
    pub proposed_byte: u8,
    pub baseline_hex: String,
    pub created_utc: String,
    pub phase_name: Option<String>,
    pub original_bytes_hex: Option<String>,
    pub proposed_bytes_hex: Option<String>,
}

impl ZpcRecoveryJournal {
    pub fn from_plan(
        signature: FanReferenceIdentity,
        plan: &ZpcProbePlan,
        created_utc: impl Into<String>,
    ) -> Self {
        Self {
            signature,
            wmi_mode: plan.wmi_mode,
            fanm: plan.fanm,
            variant_bit: plan.variant_bit,
            stage_index: plan.stage_index,
            chip_id: ZPC_EXPECTED_CHIP_ID,
            address: plan.address,
            original_byte: plan.original_byte(),
            proposed_byte: plan.proposed_byte(),
            baseline_hex: encode_hex_lower(&plan.baseline_132),
            created_utc: created_utc.into(),
            phase_name: Some(plan.phase_name.clone()),
            original_bytes_hex: Some(encode_hex_lower(&plan.original_bytes)),
            proposed_bytes_hex: Some(encode_hex_lower(&plan.proposed_bytes)),
        }
    }

    pub fn to_json_pretty(&self) -> Result<String, String> {
        let val = json!({
            "signature": {
                "model": self.signature.model,
                "biosVersion": self.signature.bios_version,
                "ecVersion": self.signature.ec_version,
            },
            "wmiMode": self.wmi_mode,
            "fanm": self.fanm,
            "variantBit": self.variant_bit,
            "stageIndex": self.stage_index,
            "chipId": self.chip_id,
            "address": self.address,
            "originalByte": self.original_byte,
            "proposedByte": self.proposed_byte,
            "baselineHex": self.baseline_hex,
            "createdUtc": self.created_utc,
            "phaseName": self.phase_name,
            "originalBytesHex": self.original_bytes_hex,
            "proposedBytesHex": self.proposed_bytes_hex,
        });
        let text = serde_json::to_string_pretty(&val).map_err(|e| e.to_string())?;
        if text.len() > ZPC_MAX_JOURNAL_BYTES {
            return Err(format!(
                "Recovery journal exceeds the maximum allowed size ({ZPC_MAX_JOURNAL_BYTES} bytes)."
            ));
        }
        Ok(text)
    }

    pub fn parse_and_validate(
        raw: &[u8],
        expected_signature: &FanReferenceIdentity,
    ) -> Result<(Self, ZpcProbePlan), String> {
        if raw.len() > ZPC_MAX_JOURNAL_BYTES {
            return Err(format!(
                "Recovery journal exceeds the maximum allowed size ({ZPC_MAX_JOURNAL_BYTES} bytes)."
            ));
        }
        let val: Value = serde_json::from_slice(raw)
            .map_err(|e| format!("Could not read recovery journal: {e}"))?;
        let obj = val
            .as_object()
            .ok_or_else(|| "Recovery journal could not be deserialized.".to_string())?;
        let sig_obj = get_ci(obj, "signature")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                "Recovery journal hardware identity, mode, FANM slot, or chip ID does not match."
                    .to_string()
            })?;
        let signature = FanReferenceIdentity {
            model: get_ci_str(sig_obj, "model").unwrap_or_default().to_string(),
            bios_version: get_ci_str(sig_obj, "biosVersion")
                .unwrap_or_default()
                .to_string(),
            ec_version: get_ci_str(sig_obj, "ecVersion")
                .unwrap_or_default()
                .to_string(),
            board_product: get_ci_str(sig_obj, "boardProduct").map(str::to_string),
        };
        let wmi_mode = get_ci_u64(obj, "wmiMode")
            .and_then(|v| u8::try_from(v).ok())
            .ok_or(
                "Recovery journal hardware identity, mode, FANM slot, or chip ID does not match.",
            )?;
        let fanm = get_ci_u64(obj, "fanm")
            .and_then(|v| u8::try_from(v).ok())
            .ok_or(
                "Recovery journal hardware identity, mode, FANM slot, or chip ID does not match.",
            )?;
        let variant_bit = get_ci_i64(obj, "variantBit")
            .and_then(|v| i32::try_from(v).ok())
            .ok_or("Recovery journal missing variantBit.")?;
        let stage_index = get_ci_u64(obj, "stageIndex")
            .and_then(|v| usize::try_from(v).ok())
            .ok_or("Recovery journal missing stageIndex.")?;
        let chip_id = get_ci_u64(obj, "chipId")
            .and_then(|v| u16::try_from(v).ok())
            .ok_or(
                "Recovery journal hardware identity, mode, FANM slot, or chip ID does not match.",
            )?;
        if !signature.matches_identity(expected_signature)
            || wmi_mode != ZPC_TURBO_WMI_MODE
            || fanm != ZPC_TURBO_FANM_SLOT
            || chip_id != ZPC_EXPECTED_CHIP_ID
        {
            return Err(
                "Recovery journal hardware identity, mode, FANM slot, or chip ID does not match."
                    .into(),
            );
        }
        let address = get_ci_u64(obj, "address")
            .and_then(|v| u16::try_from(v).ok())
            .ok_or("Recovery journal missing address.")?;
        let original_byte = get_ci_u64(obj, "originalByte")
            .and_then(|v| u8::try_from(v).ok())
            .ok_or("Recovery journal missing originalByte.")?;
        let proposed_byte = get_ci_u64(obj, "proposedByte")
            .and_then(|v| u8::try_from(v).ok())
            .ok_or("Recovery journal missing proposedByte.")?;
        let baseline_hex = get_ci_str(obj, "baselineHex")
            .ok_or("Recovery journal missing baselineHex.")?
            .to_string();
        let created_utc = get_ci_str(obj, "createdUtc")
            .unwrap_or_default()
            .to_string();
        let phase_name = get_ci_str(obj, "phaseName").map(str::to_string);
        let original_bytes_hex = get_ci_str(obj, "originalBytesHex").map(str::to_string);
        let proposed_bytes_hex = get_ci_str(obj, "proposedBytesHex").map(str::to_string);

        let baseline = decode_hex(&baseline_hex)
            .ok_or_else(|| "Could not read recovery journal: invalid baselineHex.".to_string())?;
        let is_phase2 = phase_name
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case(ZPC_PHASE2_NAME))
            || proposed_bytes_hex
                .as_deref()
                .is_some_and(|h| !h.trim().is_empty() && h.trim().len() == 4);

        let plan = if is_phase2 {
            zpc_try_plan_turbo_cpu_response_probe(
                &baseline,
                wmi_mode,
                fanm,
                variant_bit,
                stage_index,
            )
        } else {
            zpc_try_plan_turbo_cpu_probe(&baseline, wmi_mode, fanm, variant_bit, stage_index)
        }
        .map_err(|e| format!("Recovery journal baseline did not verify: {e}"))?;

        let journal_orig = match original_bytes_hex
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            Some(hex) => decode_hex(hex).ok_or_else(|| {
                "Could not read recovery journal: invalid originalBytesHex.".to_string()
            })?,
            None => vec![original_byte],
        };
        let journal_prop = match proposed_bytes_hex
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            Some(hex) => decode_hex(hex).ok_or_else(|| {
                "Could not read recovery journal: invalid proposedBytesHex.".to_string()
            })?,
            None => vec![proposed_byte],
        };
        if address != plan.address
            || journal_orig != plan.original_bytes
            || journal_prop != plan.proposed_bytes
        {
            return Err(
                "Recovery journal address or byte values do not match the deterministic PH16-73 factory probe plan."
                    .into(),
            );
        }

        let journal = Self {
            signature,
            wmi_mode,
            fanm,
            variant_bit,
            stage_index,
            chip_id,
            address,
            original_byte,
            proposed_byte,
            baseline_hex,
            created_utc,
            phase_name,
            original_bytes_hex,
            proposed_bytes_hex,
        };
        Ok((journal, plan))
    }
}

/// Macan / ZPC ACTP CLI write command gate matching `ZpcFanValidation.RunActpWriteCommand`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActpWriteCommand {
    pub macan: bool,
    pub recovery: bool,
    pub keep_applied: bool,
    pub watts: i32,
}

pub fn is_actp_write_command(command: &str) -> bool {
    command.eq_ignore_ascii_case(ZPC_VALIDATE_ACTP_WRITE_FLAG)
        || command.eq_ignore_ascii_case(ZPC_APPLY_ACTP_DOWNSHIFT_FLAG)
        || command.eq_ignore_ascii_case(ZPC_RECOVER_ACTP_WRITE_FLAG)
        || command.eq_ignore_ascii_case(VALIDATE_MACAN_ACTP_FLAG)
        || command.eq_ignore_ascii_case(RECOVER_MACAN_ACTP_FLAG)
}

/// Parses and validates ZPC/Macan ACTP write command arguments, enforcing the
/// experimental build gate and Macan's mandatory
/// `--confirm-factory-barrel-330w-or-higher` confirmation flag.
pub fn parse_actp_write_command(
    args: &[&str],
    experimental_build_enabled: bool,
) -> Result<ActpWriteCommand, String> {
    if args.len() < 2
        || !is_actp_write_command(args[0])
        || !args[1].eq_ignore_ascii_case(CONFIRM_EXPERIMENTAL_WRITE_FLAG)
    {
        return Err("Missing command or --confirm-experimental-write confirmation.".into());
    }
    let macan_recovery = args[0].eq_ignore_ascii_case(RECOVER_MACAN_ACTP_FLAG);
    let macan = macan_recovery || args[0].eq_ignore_ascii_case(VALIDATE_MACAN_ACTP_FLAG);
    if macan && !experimental_build_enabled {
        return Err("Macan ACTP write commands require an experimental build.".into());
    }
    if macan && (args.len() < 3 || args[args.len() - 1] != CONFIRM_MACAN_ADAPTER_FLAG) {
        return Err(format!(
            "Macan ACTP validation requires {CONFIRM_MACAN_ADAPTER_FLAG}."
        ));
    }
    let recovery = macan_recovery || args[0].eq_ignore_ascii_case(ZPC_RECOVER_ACTP_WRITE_FLAG);
    let keep_applied = args[0].eq_ignore_ascii_case(ZPC_APPLY_ACTP_DOWNSHIFT_FLAG);
    let count = args.len() - usize::from(macan);
    let watts = if recovery {
        if count != 2 {
            return Err("Recovery command accepts no wattage argument.".into());
        }
        0
    } else {
        if count != 3 {
            return Err("Expected target wattage argument (180 or 230).".into());
        }
        let parsed = args[2]
            .parse::<i32>()
            .map_err(|_| "Invalid target wattage argument.".to_string())?;
        if !matches!(parsed, 180 | 230) || (macan && parsed != 230) {
            return Err(if macan {
                "Macan ACTP validation only allows 230 W downshift from the 330 W factory baseline."
            } else {
                "ZPC ACTP write validation only allows 180 or 230 W downshift."
            }
            .into());
        }
        parsed
    };
    Ok(ActpWriteCommand {
        macan,
        recovery,
        keep_applied,
        watts,
    })
}

/// Strictly read-only JSON report builder matching `ZpcFanValidation.RunReadOnlyActpDiagnostic`.
pub fn build_readonly_actp_diagnostic_report(
    signature: &FanReferenceIdentity,
    snapshot: Option<&ReadOnlyActpDiagnosticSnapshot>,
    timestamp_utc: &str,
) -> Value {
    let model = sanitize_default(&signature.model);
    let ro_profile: Option<&ReadOnlyActpDiagnosticProfile> =
        try_get_read_only_diagnostic_profile(&model).filter(|p| p.model_id == "PH16-73");
    let detail = match (ro_profile, snapshot) {
        (None, _) => format!(
            "Model '{model}' does not match the read-only Predator PH16-73 ZPC ACTP diagnostic profile."
        ),
        (Some(_), Some(s)) => sanitize_default(&s.status),
        (Some(_), None) => {
            "Could not verify Predator ERM4 signature or read ZPC ACTP diagnostic registers.".into()
        }
    };
    let ro_json = ro_profile.map(|p| {
        let presets: Vec<Value> = p
            .nominal_presets
            .iter()
            .map(|pr| {
                json!({
                    "code": format!("0x{:02X}", pr.code),
                    "watts": pr.watts,
                    "isExperimental": pr.is_experimental
                })
            })
            .collect();
        json!({
            "modelId": p.model_id,
            "platformName": p.platform_name,
            "registerName": p.register_name,
            "eramBase": format!("0x{:08X}", p.eram_base_address),
            "liveActpAddress": format!("0x{:08X}", p.actp_physical_address),
            "bootPolicyAddress": format!("0x{:04X}", p.boot_policy_wattage_xram_address),
            "chargerStagingAddress": format!("0x{:04X}", p.charger_input_current_xram_address),
            "allowWrites": p.allow_writes(),
            "nominalPresets": presets,
            "notes": p.notes,
        })
    });
    let snap_json = snapshot.map(|s| {
        let inlet_json = s.power_inlet.as_ref().map(|inlet| {
            json!({
                "supported": inlet.supported,
                "inletKind": format!("{:?}", inlet.inlet),
                "inletLabel": format_inlet_label(inlet.inlet, &inlet.contract),
                "rawSourceCode": inlet.raw_source_code.map(|c| format!("0x{c:02X}")),
                "rawSourceMirror": inlet.raw_source_mirror.map(|c| format!("0x{c:02X}")),
                "sourceMirrorMatches": inlet.source_mirror_matches,
                "port0Attached": inlet.port0_attached,
                "port1Attached": inlet.port1_attached,
                "pdContractWatts": inlet.contract.negotiated_watts,
            })
        });
        json!({
            "modelId": s.model_id,
            "platformName": s.platform_name,
            "liveActpAddress": format!("0x{:08X}", s.actp_physical_address),
            "rawActpCode": s.raw_actp_code.map(|c| format!("0x{c:02X}")),
            "bootPolicyAdapterWatts": s.boot_policy_adapter_watts,
            "chargerInputCurrentRegister": s.charger_input_current_register,
            "powerInlet": inlet_json,
            "isWritable": false,
            "status": sanitize_default(&s.status),
        })
    });
    json!({
        "workflow": "zpc-actp-readonly-diagnostic",
        "timestampUtc": timestamp_utc,
        "signature": {
            "model": sanitize_default(&signature.model),
            "biosVersion": sanitize_default(&signature.bios_version),
            "ecVersion": sanitize_default(&signature.ec_version),
        },
        "isWritable": false,
        "writableProfileMatched": try_get_profile(&model).is_some(),
        "readOnlyProfile": ro_json,
        "probed": snapshot.is_some() && ro_profile.is_some(),
        "detail": detail,
        "snapshot": snap_json,
    })
}

/// Read-only Macan ACTP metadata helper used by callers checking descriptor bounds.
pub const fn macan_actp_descriptor() -> &'static ReadOnlyActpDiagnosticProfile {
    &MACAN_ACTP_PROFILE
}

// --- ZPC Reference & Table Codec ---

pub const fn zpc_try_get_verified_fanm_for_wmi_mode(wmi_mode: u8) -> Option<u8> {
    if wmi_mode == ZPC_TURBO_WMI_MODE {
        Some(ZPC_TURBO_FANM_SLOT)
    } else {
        None
    }
}

pub fn zpc_get_factory_slot(fanm: u8, variant_bit: i32) -> Result<usize, String> {
    if fanm > 4 || !(0..=1).contains(&variant_bit) {
        return Err(format!(
            "Invalid ZPC slot inputs (fanm={fanm}, variant_bit={variant_bit})."
        ));
    }
    Ok(usize::from(fanm) + (variant_bit as usize) * 5)
}

pub fn zpc_get_factory_table(fanm: u8, variant_bit: i32) -> Result<ZpcFanTable, String> {
    let slot = zpc_get_factory_slot(fanm, variant_bit)?;
    let distinct = ZPC_SLOT_TO_DISTINCT_TABLE[slot];
    let bytes = decode_hex(ZPC_DISTINCT_TABLES_HEX[distinct]).ok_or("Invalid embedded ZPC hex.")?;
    zpc_decode_table(&bytes)
}

pub fn zpc_decode_table(source: &[u8]) -> Result<ZpcFanTable, String> {
    if source.len() != ZPC_TABLE_SIZE_BYTES
        && (source.len() != ZPC_SNAPSHOT_SIZE_BYTES
            || source[ZPC_TABLE_SIZE_BYTES..].iter().any(|&b| b != 0))
    {
        return Err("Expected 121 ZPC record bytes, optionally followed by 11 zero bytes.".into());
    }
    let mut stages = Vec::with_capacity(ZPC_STAGE_COUNT);
    for idx in 0..ZPC_STAGE_COUNT {
        let row = &source[idx * ZPC_RECORD_SIZE..(idx + 1) * ZPC_RECORD_SIZE];
        if row[0] as usize != idx || row[2..6].iter().any(|&v| v > 127) || row[10] > 1 {
            return Err(format!("Invalid ZPC stage {idx}."));
        }
        stages.push(ZpcFanStage {
            index: idx,
            transition_counter_raw: row[1],
            cpu_rise_c: row[2],
            cpu_fall_c: row[3],
            gpu_rise_c: row[4],
            gpu_fall_c: row[5],
            cpu_target_rpm: u16::from_be_bytes([row[6], row[7]]),
            gpu_target_rpm: u16::from_be_bytes([row[8], row[9]]),
            filter_flag_raw: row[10],
        });
    }
    Ok(ZpcFanTable { stages })
}

pub fn zpc_encode_table(table: &ZpcFanTable, pad_to_snapshot_132: bool) -> Result<Vec<u8>, String> {
    if table.stages.len() != ZPC_STAGE_COUNT {
        return Err(format!(
            "Expected {ZPC_STAGE_COUNT} ZPC stages, got {}.",
            table.stages.len()
        ));
    }
    let mut bytes = vec![
        0u8;
        if pad_to_snapshot_132 {
            ZPC_SNAPSHOT_SIZE_BYTES
        } else {
            ZPC_TABLE_SIZE_BYTES
        }
    ];
    for (i, s) in table.stages.iter().enumerate() {
        let p = i * ZPC_RECORD_SIZE;
        bytes[p] = i as u8;
        bytes[p + 1] = s.transition_counter_raw;
        bytes[p + 2] = s.cpu_rise_c.min(ZPC_DISABLED_TRANSITION_C);
        bytes[p + 3] = s.cpu_fall_c.min(ZPC_DISABLED_TRANSITION_C);
        bytes[p + 4] = s.gpu_rise_c.min(ZPC_DISABLED_TRANSITION_C);
        bytes[p + 5] = s.gpu_fall_c.min(ZPC_DISABLED_TRANSITION_C);
        let [ch, cl] = s.cpu_target_rpm.to_be_bytes();
        let [gh, gl] = s.gpu_target_rpm.to_be_bytes();
        bytes[p + 6] = ch;
        bytes[p + 7] = cl;
        bytes[p + 8] = gh;
        bytes[p + 9] = gl;
        bytes[p + 10] = u8::from(s.filter_flag_raw != 0);
    }
    Ok(bytes)
}

pub fn zpc_try_validate_compiled_table(
    table_bytes: &[u8],
    baseline: &ZpcFanTable,
) -> Result<(), String> {
    if baseline.stages.len() != ZPC_STAGE_COUNT {
        return Err(format!(
            "Baseline ZPC table must contain {ZPC_STAGE_COUNT} stages."
        ));
    }
    let decoded = zpc_decode_table(table_bytes)?;
    if decoded.stages[ZPC_WRITABLE_STAGE_COUNT] != baseline.stages[ZPC_WRITABLE_STAGE_COUNT] {
        return Err("Terminal Stage 10 Custom boost ceiling record was modified.".into());
    }
    let max_cpu = baseline.cpu_custom_ceiling_rpm();
    let max_gpu = baseline.gpu_custom_ceiling_rpm();
    let mut prev_cpu_rise = 0u8;
    let mut prev_gpu_rise = 0u8;

    for (i, s) in decoded.stages[..ZPC_WRITABLE_STAGE_COUNT]
        .iter()
        .enumerate()
    {
        if s.transition_counter_raw == 0 {
            return Err(format!(
                "Stage {i} transition counter (0) is outside 1..255."
            ));
        }
        if i32::from(s.cpu_target_rpm) > max_cpu || i32::from(s.gpu_target_rpm) > max_gpu {
            return Err(format!(
                "Stage {i} RPM target ({}/{}) exceeds terminal ceiling ({max_cpu}/{max_gpu}).",
                s.cpu_target_rpm, s.gpu_target_rpm
            ));
        }
        if s.cpu_rise_c < prev_cpu_rise || s.gpu_rise_c < prev_gpu_rise {
            return Err(format!(
                "Stage {i} rising temperature ordering inconsistent."
            ));
        }
        if i > 0 {
            if prev_cpu_rise < ZPC_DISABLED_TRANSITION_C
                && s.cpu_fall_c < ZPC_DISABLED_TRANSITION_C
                && s.cpu_fall_c > prev_cpu_rise
            {
                return Err(format!(
                    "Stage {i} CPU fall threshold ({}°C) exceeds entering rise ({prev_cpu_rise}°C).",
                    s.cpu_fall_c
                ));
            }
            if prev_gpu_rise < ZPC_DISABLED_TRANSITION_C
                && s.gpu_fall_c < ZPC_DISABLED_TRANSITION_C
                && s.gpu_fall_c > prev_gpu_rise
            {
                return Err(format!(
                    "Stage {i} GPU fall threshold ({}°C) exceeds entering rise ({prev_gpu_rise}°C).",
                    s.gpu_fall_c
                ));
            }
        }
        prev_cpu_rise = s.cpu_rise_c;
        prev_gpu_rise = s.gpu_rise_c;
    }
    Ok(())
}

// --- ZPC Safety & Planners ---

pub const fn zpc_is_thermal_safe(
    cpu_temp_c: Option<i32>,
    gpu_temp_c: Option<i32>,
    dgpu_active: Option<bool>,
) -> bool {
    let Some(cpu) = cpu_temp_c else {
        return false;
    };
    if cpu <= 0 || cpu >= ZPC_MAX_SAFE_TEMP_C {
        return false;
    }
    match gpu_temp_c {
        None => matches!(dgpu_active, Some(false)),
        Some(gpu) => gpu > 0 && gpu < ZPC_MAX_SAFE_TEMP_C,
    }
}

pub fn zpc_evaluate_rpm_response(
    baseline_cpu_rpms: &[i32],
    modified_cpu_rpms: &[i32],
    sampling_completed: bool,
    restored_cpu_rpms: &[i32],
    measurable_threshold_rpm: i32,
) -> ZpcRpmResponseSummary {
    let baseline_median = compute_median(baseline_cpu_rpms);
    let modified_median = compute_median(modified_cpu_rpms);
    let restored_median = compute_median(restored_cpu_rpms);
    let baseline_peak = baseline_cpu_rpms.iter().copied().max();
    let modified_peak = modified_cpu_rpms.iter().copied().max();
    let restored_peak = restored_cpu_rpms.iter().copied().max();
    let delta_median = baseline_median.zip(modified_median).map(|(b, m)| m - b);
    let delta_peak = baseline_peak.zip(modified_peak).map(|(b, m)| m - b);
    let restored_delta = baseline_median.zip(restored_median).map(|(b, r)| r - b);
    let measurable_response = if sampling_completed {
        delta_median.map(|d| d >= measurable_threshold_rpm)
    } else {
        None
    };
    ZpcRpmResponseSummary {
        baseline_sample_count: baseline_cpu_rpms.len(),
        modified_sample_count: modified_cpu_rpms.len(),
        restored_sample_count: restored_cpu_rpms.len(),
        baseline_median_cpu_rpm: baseline_median,
        modified_median_cpu_rpm: modified_median,
        restored_median_cpu_rpm: restored_median,
        baseline_peak_cpu_rpm: baseline_peak,
        modified_peak_cpu_rpm: modified_peak,
        restored_peak_cpu_rpm: restored_peak,
        delta_median_cpu_rpm: delta_median,
        delta_peak_cpu_rpm: delta_peak,
        restored_delta_from_baseline_cpu_rpm: restored_delta,
        measurable_threshold_rpm,
        measurable_response,
    }
}

fn compute_median(values: &[i32]) -> Option<i32> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len() / 2;
    Some(if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2
    })
}

fn validate_snapshot_and_stage(
    snapshot_bytes: &[u8],
    wmi_mode: u8,
    fanm: u8,
    variant_bit: i32,
    active_stage: usize,
) -> Result<(ZpcFanTable, ZpcFanStage, ZpcFanStage, ZpcFanStage), String> {
    if zpc_try_get_verified_fanm_for_wmi_mode(wmi_mode) != Some(fanm)
        || wmi_mode != ZPC_TURBO_WMI_MODE
    {
        return Err(format!(
            "Requires verified Turbo mode (WMI 0x{ZPC_TURBO_WMI_MODE:02X}, FANM {ZPC_TURBO_FANM_SLOT}); observed WMI 0x{wmi_mode:02X}, FANM {fanm}."
        ));
    }
    if !(0..=1).contains(&variant_bit) {
        return Err(format!(
            "Invalid ZPC variant selector bit {variant_bit} (expected 0 or 1 from XRAM 0x{ZPC_VARIANT_SELECTOR_ADDRESS:04X})."
        ));
    }
    if snapshot_bytes.len() != ZPC_SNAPSHOT_SIZE_BYTES {
        return Err(format!(
            "Expected complete {ZPC_SNAPSHOT_SIZE_BYTES}-byte ZPC snapshot (121-byte table + 11 padding bytes), got {} bytes.",
            snapshot_bytes.len()
        ));
    }
    let factory = zpc_get_factory_table(fanm, variant_bit)?;
    let expected_121 = zpc_encode_table(&factory, false)?;
    if snapshot_bytes[..ZPC_TABLE_SIZE_BYTES] != expected_121[..] {
        return Err(format!(
            "Current 121-byte EC table does not match the exact PH16-73 Turbo factory baseline (variant {variant_bit})."
        ));
    }
    if active_stage == 0 || active_stage >= ZPC_TERMINAL_STAGE_INDEX {
        return Err(format!(
            "Active stage {active_stage} is not a probe-eligible non-terminal cooling stage (requires Stage 1..{}; Stage 0 lead-in and Stage {ZPC_TERMINAL_STAGE_INDEX} ceiling are protected).",
            ZPC_TERMINAL_STAGE_INDEX - 1
        ));
    }
    let prev = factory.stages[active_stage - 1].clone();
    let stage = factory.stages[active_stage].clone();
    let next = factory.stages[active_stage + 1].clone();
    if stage.cpu_target_rpm == 0 {
        return Err(format!(
            "Active stage {active_stage} has non-positive CPU target RPM (0)."
        ));
    }
    Ok((factory, prev, stage, next))
}

/// Phase 1 planner: single-byte low-byte-only (+50 RPM) probe.
pub fn zpc_try_plan_turbo_cpu_probe(
    snapshot_bytes: &[u8],
    wmi_mode: u8,
    fanm: u8,
    variant_bit: i32,
    active_stage: usize,
) -> Result<ZpcProbePlan, String> {
    let (factory, prev, stage, next) =
        validate_snapshot_and_stage(snapshot_bytes, wmi_mode, fanm, variant_bit, active_stage)?;
    let orig_rpm = i32::from(stage.cpu_target_rpm);
    let proposed_rpm = orig_rpm + ZPC_PROBE_DELTA_RPM;
    if proposed_rpm > i32::from(u16::MAX) || (proposed_rpm >> 8) != (orig_rpm >> 8) {
        return Err(format!(
            "Stage {active_stage} (+{ZPC_PROBE_DELTA_RPM} RPM from {orig_rpm} to {proposed_rpm}) would cross a high-byte boundary and cannot be probed with a single byte."
        ));
    }
    let next_rpm = i32::from(next.cpu_target_rpm);
    let ceiling = factory.cpu_custom_ceiling_rpm();
    if proposed_rpm >= next_rpm || proposed_rpm >= ceiling {
        return Err(format!(
            "Stage {active_stage} proposed target ({proposed_rpm} RPM) is not strictly below Stage {} ({next_rpm} RPM) and terminal ceiling ({ceiling} RPM).",
            active_stage + 1
        ));
    }
    let table_offset = active_stage * ZPC_RECORD_SIZE + ZPC_CPU_RPM_LO_OFFSET;
    let orig = snapshot_bytes[table_offset];
    let prop = (proposed_rpm & 0xFF) as u8;
    finalize_plan(
        ZPC_PHASE1_NAME,
        snapshot_bytes.to_vec(),
        &factory,
        wmi_mode,
        fanm,
        variant_bit,
        active_stage,
        table_offset,
        vec![orig],
        vec![prop],
        i32::from(prev.cpu_target_rpm),
        orig_rpm,
        proposed_rpm,
        next_rpm,
        true,
    )
}

/// Phase 2 planner: 2-byte big-endian (+500..+1000 RPM, preferring +1000 RPM)
/// probe with deterministic safe intermediate byte ordering.
pub fn zpc_try_plan_turbo_cpu_response_probe(
    snapshot_bytes: &[u8],
    wmi_mode: u8,
    fanm: u8,
    variant_bit: i32,
    active_stage: usize,
) -> Result<ZpcProbePlan, String> {
    let (factory, prev, stage, next) =
        validate_snapshot_and_stage(snapshot_bytes, wmi_mode, fanm, variant_bit, active_stage)?;
    let orig_rpm = i32::from(stage.cpu_target_rpm);
    let prev_rpm = i32::from(prev.cpu_target_rpm);
    let next_rpm = i32::from(next.cpu_target_rpm);
    let ceiling = factory.cpu_custom_ceiling_rpm();
    let max_allowed = next_rpm.min(ceiling);
    let headroom = max_allowed - orig_rpm;
    if headroom < ZPC_MIN_RESPONSE_DELTA_RPM {
        return Err(format!(
            "Active Stage {active_stage} ({orig_rpm} RPM) has only +{headroom} RPM headroom before Stage {} ({next_rpm} RPM) / ceiling ({ceiling} RPM), below the +{ZPC_MIN_RESPONSE_DELTA_RPM}..+{ZPC_PREFERRED_RESPONSE_DELTA_RPM} RPM response range.",
            active_stage + 1
        ));
    }
    let chosen_delta = headroom.min(ZPC_PREFERRED_RESPONSE_DELTA_RPM);
    let proposed_rpm = orig_rpm + chosen_delta;
    let table_offset = active_stage * ZPC_RECORD_SIZE + ZPC_CPU_RPM_HI_OFFSET;
    let orig_bytes = vec![
        snapshot_bytes[table_offset],
        snapshot_bytes[table_offset + 1],
    ];
    let prop_bytes = (proposed_rpm as u16).to_be_bytes().to_vec();

    let low_first_rpm = i32::from(u16::from_be_bytes([orig_bytes[0], prop_bytes[1]]));
    let high_first_rpm = i32::from(u16::from_be_bytes([prop_bytes[0], orig_bytes[1]]));
    let low_safe = low_first_rpm >= prev_rpm && low_first_rpm <= max_allowed;
    let high_safe = high_first_rpm >= prev_rpm && high_first_rpm <= max_allowed;
    if !low_safe && !high_safe {
        return Err(format!(
            "Stage {active_stage} ({orig_rpm}->{proposed_rpm} RPM) has no safe single-byte intermediate RPM inside [{prev_rpm}..{max_allowed}] (low-first={low_first_rpm}, high-first={high_first_rpm})."
        ));
    }
    let write_low_first =
        low_safe && !(high_safe && low_first_rpm < orig_rpm && high_first_rpm >= orig_rpm);

    finalize_plan(
        ZPC_PHASE2_NAME,
        snapshot_bytes.to_vec(),
        &factory,
        wmi_mode,
        fanm,
        variant_bit,
        active_stage,
        table_offset,
        orig_bytes,
        prop_bytes,
        prev_rpm,
        orig_rpm,
        proposed_rpm,
        next_rpm,
        write_low_first,
    )
}

#[allow(clippy::too_many_arguments)]
fn finalize_plan(
    phase_name: &str,
    baseline_132: Vec<u8>,
    factory: &ZpcFanTable,
    wmi_mode: u8,
    fanm: u8,
    variant_bit: i32,
    active_stage: usize,
    table_offset: usize,
    original_bytes: Vec<u8>,
    proposed_bytes: Vec<u8>,
    prev_stage_cpu_rpm: i32,
    original_cpu_rpm: i32,
    proposed_cpu_rpm: i32,
    next_stage_cpu_rpm: i32,
    write_low_byte_first: bool,
) -> Result<ZpcProbePlan, String> {
    if !(1..=2).contains(&proposed_bytes.len()) || original_bytes.len() != proposed_bytes.len() {
        return Err("Probe mutation must be 1 or 2 bytes.".into());
    }
    if table_offset < ZPC_RECORD_SIZE
        || table_offset + proposed_bytes.len() > ZPC_WRITABLE_STAGE_BYTES
    {
        return Err(format!(
            "Computed probe offset 0x{table_offset:02X} (+{} B) falls outside protected non-terminal writable bounds.",
            proposed_bytes.len()
        ));
    }
    if original_bytes == proposed_bytes {
        return Err("Proposed probe bytes equal the original baseline bytes.".into());
    }
    let order: &[usize] = if proposed_bytes.len() == 1 {
        &[0]
    } else if write_low_byte_first {
        &[1, 0]
    } else {
        &[0, 1]
    };
    let stage10_off = ZPC_TERMINAL_STAGE_INDEX * ZPC_RECORD_SIZE;
    let rpm_off = active_stage * ZPC_RECORD_SIZE + ZPC_CPU_RPM_HI_OFFSET;
    let max_allowed = next_stage_cpu_rpm.min(factory.cpu_custom_ceiling_rpm());

    let mut steps = Vec::with_capacity(proposed_bytes.len());
    let mut running = baseline_132.clone();
    let mut step_num = 0usize;
    for &rel in order {
        let orig = original_bytes[rel];
        let prop = proposed_bytes[rel];
        if orig == prop {
            continue;
        }
        let offset = table_offset + rel;
        running[offset] = prop;
        let resulting_rpm = i32::from(u16::from_be_bytes([running[rpm_off], running[rpm_off + 1]]));
        if resulting_rpm < prev_stage_cpu_rpm || resulting_rpm > max_allowed {
            return Err(format!(
                "Intermediate step {step_num} produces CPU target {resulting_rpm} RPM outside permitted bounds [{prev_stage_cpu_rpm}..{max_allowed}]."
            ));
        }
        if running[stage10_off..ZPC_TABLE_SIZE_BYTES]
            != baseline_132[stage10_off..ZPC_TABLE_SIZE_BYTES]
            || running[ZPC_TABLE_SIZE_BYTES..] != baseline_132[ZPC_TABLE_SIZE_BYTES..]
        {
            return Err(format!(
                "Step {step_num} modified Stage 10 or padding bytes."
            ));
        }
        zpc_try_validate_compiled_table(&running[..ZPC_TABLE_SIZE_BYTES], factory)
            .map_err(|e| format!("Step {step_num} failed ZPC table invariants: {e}"))?;
        steps.push(ZpcByteWriteStep {
            step_index: step_num,
            address: ZPC_TABLE_BASE_ADDRESS + offset as u16,
            table_offset: offset,
            original_byte: orig,
            proposed_byte: prop,
            resulting_cpu_rpm: resulting_rpm,
            expected_after_132: running.clone(),
        });
        step_num += 1;
    }
    if steps.is_empty() {
        return Err("No byte changes were produced for the probe plan.".into());
    }
    let expected_132 = steps
        .last()
        .expect("non-empty steps")
        .expected_after_132
        .clone();
    Ok(ZpcProbePlan {
        phase_name: phase_name.into(),
        wmi_mode,
        fanm,
        variant_bit,
        stage_index: active_stage,
        address: ZPC_TABLE_BASE_ADDRESS + table_offset as u16,
        table_offset,
        original_bytes,
        proposed_bytes,
        original_cpu_rpm,
        proposed_cpu_rpm,
        next_stage_cpu_rpm,
        baseline_132,
        expected_132,
        steps,
    })
}

pub fn zpc_match_plan_state_index(snapshot: Option<&ZpcProbeSnapshot>, plan: &ZpcProbePlan) -> i32 {
    let Some(s) = snapshot else {
        return -1;
    };
    if s.wmi_mode != plan.wmi_mode
        || s.fanm != plan.fanm
        || s.variant_bit != plan.variant_bit
        || s.snapshot_132.len() != ZPC_SNAPSHOT_SIZE_BYTES
    {
        return -1;
    }
    if s.snapshot_132 == plan.baseline_132 {
        return 0;
    }
    for (i, step) in plan.steps.iter().enumerate() {
        if s.snapshot_132 == step.expected_after_132 {
            return (i + 1) as i32;
        }
    }
    -1
}

fn matches_plan_snapshot(
    snapshot: Option<&ZpcProbeSnapshot>,
    plan: &ZpcProbePlan,
    expected_132: &[u8],
) -> bool {
    snapshot.is_some_and(|s| {
        s.wmi_mode == plan.wmi_mode
            && s.fanm == plan.fanm
            && s.variant_bit == plan.variant_bit
            && s.snapshot_132 == expected_132
    })
}

pub fn zpc_restore<R, W>(read_coherent: &mut R, write_step: &mut W, plan: &ZpcProbePlan) -> bool
where
    R: FnMut() -> Option<ZpcProbeSnapshot>,
    W: FnMut(&ZpcProbePlan, &ZpcByteWriteStep, &[u8], bool) -> bool,
{
    let current = read_coherent();
    let state_index = zpc_match_plan_state_index(current.as_ref(), plan);
    if state_index < 0 {
        return false;
    }
    if state_index == 0 {
        return true;
    }
    for step_index in (0..state_index as usize).rev() {
        let step = &plan.steps[step_index];
        let expected_before = &step.expected_after_132;
        let expected_after = if step_index == 0 {
            &plan.baseline_132
        } else {
            &plan.steps[step_index - 1].expected_after_132
        };
        if !write_step(plan, step, expected_before, false) {
            return false;
        }
        let after = read_coherent();
        if !matches_plan_snapshot(after.as_ref(), plan, expected_after) {
            return false;
        }
    }
    true
}

pub fn zpc_run_planned<R, P, W, S, E, A>(
    read_coherent: &mut R,
    planner: P,
    write_step: &mut W,
    sample_while_safe: &mut S,
    evaluate_rpm_response: &mut E,
    sample_after_restore: &mut A,
) -> ZpcProbeResult
where
    R: FnMut() -> Option<ZpcProbeSnapshot>,
    P: Fn(&[u8], u8, u8, i32, usize) -> Result<ZpcProbePlan, String>,
    W: FnMut(&ZpcProbePlan, &ZpcByteWriteStep, &[u8], bool) -> bool,
    S: FnMut(&ZpcProbePlan) -> bool,
    E: FnMut(&ZpcProbePlan, bool) -> Option<ZpcRpmResponseSummary>,
    A: FnMut(&ZpcProbePlan),
{
    let Some(initial) = read_coherent() else {
        return ZpcProbeResult {
            write_attempted: false,
            write_verified: false,
            mutation_persisted: false,
            sampling_completed: false,
            measurable_rpm_response: None,
            restored: false,
            detail: "Could not capture a coherent initial 132-byte EC snapshot.".into(),
            plan: None,
            rpm_response: None,
        };
    };
    let plan = match planner(
        &initial.snapshot_132,
        initial.wmi_mode,
        initial.fanm,
        initial.variant_bit,
        initial.active_stage,
    ) {
        Ok(p) => p,
        Err(err) => {
            return ZpcProbeResult {
                write_attempted: false,
                write_verified: false,
                mutation_persisted: false,
                sampling_completed: false,
                measurable_rpm_response: None,
                restored: false,
                detail: err,
                plan: None,
                rpm_response: None,
            };
        }
    };
    let preflight = read_coherent();
    if !matches_plan_snapshot(preflight.as_ref(), &plan, &plan.baseline_132)
        || preflight.as_ref().map(|s| s.active_stage) != Some(plan.stage_index)
    {
        return ZpcProbeResult {
            write_attempted: false,
            write_verified: false,
            mutation_persisted: false,
            sampling_completed: false,
            measurable_rpm_response: None,
            restored: false,
            detail: "Mode, variant, active stage, or 132-byte snapshot changed before the write."
                .into(),
            plan: Some(plan),
            rpm_response: None,
        };
    }

    let mut all_steps_verified = true;
    let mut failed_step_idx = 0usize;
    let mut failed_step_wrote = false;
    for (i, step) in plan.steps.iter().enumerate() {
        let expected_before = if i == 0 {
            &plan.baseline_132
        } else {
            &plan.steps[i - 1].expected_after_132
        };
        let wrote = write_step(&plan, step, expected_before, true);
        let after = if wrote { read_coherent() } else { None };
        let ok = wrote && matches_plan_snapshot(after.as_ref(), &plan, &step.expected_after_132);
        if !ok {
            all_steps_verified = false;
            failed_step_idx = i;
            failed_step_wrote = wrote;
            break;
        }
    }

    let write_verified = all_steps_verified;
    let mut sampling_completed = false;
    let mut mutation_persisted = false;
    let mut detail = if write_verified {
        sampling_completed = sample_while_safe(&plan);
        let after_sample = if sampling_completed {
            read_coherent()
        } else {
            None
        };
        mutation_persisted = sampling_completed
            && matches_plan_snapshot(after_sample.as_ref(), &plan, &plan.expected_132);
        match (sampling_completed, mutation_persisted) {
            (true, true) => format!(
                "Bounded +{} RPM ({}-step) write verified and mutation persisted across sampling.",
                plan.delta_cpu_rpm(),
                plan.steps.len()
            ),
            (true, false) => format!(
                "Bounded +{} RPM write verified and sampling finished, but the 132-byte mutation did not persist through sampling (EC reverted or modified the table).",
                plan.delta_cpu_rpm()
            ),
            _ => format!(
                "Bounded +{} RPM write verified, but sampling aborted before completion.",
                plan.delta_cpu_rpm()
            ),
        }
    } else if failed_step_wrote {
        format!(
            "Bounded +{} RPM step {}/{} was attempted, but immediate 132-byte readback did not match the expected state.",
            plan.delta_cpu_rpm(),
            failed_step_idx + 1,
            plan.steps.len()
        )
    } else {
        format!(
            "Bounded +{} RPM step {}/{} write attempt failed before readback.",
            plan.delta_cpu_rpm(),
            failed_step_idx + 1,
            plan.steps.len()
        )
    };

    let restored = zpc_restore(read_coherent, write_step, &plan);
    if restored && write_verified {
        sample_after_restore(&plan);
    }

    let rpm_response = if write_verified {
        evaluate_rpm_response(&plan, sampling_completed)
    } else {
        None
    };
    if sampling_completed
        && mutation_persisted
        && let Some(ref summary) = rpm_response
        && let Some(measurable) = summary.measurable_response
    {
        detail = if measurable {
            format!(
                "Bounded +{} RPM write verified, mutation persisted across sampling, and measurable CPU RPM response observed (+{} RPM median).",
                plan.delta_cpu_rpm(),
                summary.delta_median_cpu_rpm.unwrap_or(0)
            )
        } else {
            format!(
                "Bounded +{} RPM write verified and mutation persisted across sampling, but no measurable CPU RPM delta was observed ({} RPM median).",
                plan.delta_cpu_rpm(),
                summary
                    .delta_median_cpu_rpm
                    .map_or_else(|| "n/a".into(), |d| d.to_string())
            )
        };
    }

    if !restored {
        detail.push_str(" Exact 132-byte restoration could not be verified.");
    }

    ZpcProbeResult {
        write_attempted: true,
        write_verified,
        mutation_persisted,
        sampling_completed,
        measurable_rpm_response: rpm_response.as_ref().and_then(|r| r.measurable_response),
        restored,
        detail,
        plan: Some(plan),
        rpm_response,
    }
}

pub fn zpc_run_two_phase<R, W, S, E, A, B>(
    mut read_coherent: R,
    mut write_step: W,
    mut sample_while_safe: S,
    mut evaluate_rpm_response: E,
    mut sample_after_restore: A,
    mut sample_pre_phase2_baseline: B,
) -> ZpcTwoPhaseResult
where
    R: FnMut() -> Option<ZpcProbeSnapshot>,
    W: FnMut(&ZpcProbePlan, &ZpcByteWriteStep, &[u8], bool) -> bool,
    S: FnMut(&ZpcProbePlan) -> bool,
    E: FnMut(&ZpcProbePlan, bool) -> Option<ZpcRpmResponseSummary>,
    A: FnMut(&ZpcProbePlan),
    B: FnMut() -> bool,
{
    let phase1 = zpc_run_planned(
        &mut read_coherent,
        zpc_try_plan_turbo_cpu_probe,
        &mut write_step,
        &mut sample_while_safe,
        &mut evaluate_rpm_response,
        &mut sample_after_restore,
    );
    if !phase1.phase_succeeded() {
        let skip = "Phase 1 write verification or exact 132-byte restoration did not succeed; Phase 2 aborted.".to_string();
        let all_restored = phase1.restored || !phase1.write_attempted;
        let detail = format!("{} {skip}", phase1.detail);
        return ZpcTwoPhaseResult {
            phase1_write_verification: phase1,
            phase2_attempted: false,
            phase2_skipped_reason: Some(skip),
            phase2_rpm_response: None,
            all_restored,
            detail,
        };
    }

    if !sample_pre_phase2_baseline() {
        let skip =
            "Phase 2 baseline telemetry check failed; Phase 2 aborted (Phase 1 already restored)."
                .to_string();
        return ZpcTwoPhaseResult {
            phase1_write_verification: phase1,
            phase2_attempted: false,
            phase2_skipped_reason: Some(skip.clone()),
            phase2_rpm_response: None,
            all_restored: true,
            detail: skip,
        };
    }

    let Some(pre_phase2) = read_coherent() else {
        let skip =
            "Could not capture a coherent 132-byte snapshot before Phase 2; Phase 2 aborted."
                .to_string();
        return ZpcTwoPhaseResult {
            phase1_write_verification: phase1,
            phase2_attempted: false,
            phase2_skipped_reason: Some(skip.clone()),
            phase2_rpm_response: None,
            all_restored: true,
            detail: skip,
        };
    };

    if let Err(err) = zpc_try_plan_turbo_cpu_response_probe(
        &pre_phase2.snapshot_132,
        pre_phase2.wmi_mode,
        pre_phase2.fanm,
        pre_phase2.variant_bit,
        pre_phase2.active_stage,
    ) {
        let detail = format!("Phase 1 passed and restored cleanly; Phase 2 skipped: {err}");
        return ZpcTwoPhaseResult {
            phase1_write_verification: phase1,
            phase2_attempted: false,
            phase2_skipped_reason: Some(err),
            phase2_rpm_response: None,
            all_restored: true,
            detail,
        };
    }

    let phase2 = zpc_run_planned(
        &mut read_coherent,
        zpc_try_plan_turbo_cpu_response_probe,
        &mut write_step,
        &mut sample_while_safe,
        &mut evaluate_rpm_response,
        &mut sample_after_restore,
    );
    let all_restored = phase1.restored && (phase2.restored || !phase2.write_attempted);
    let detail = if phase2.phase_succeeded() {
        format!(
            "Phase 1 (+{} RPM) and Phase 2 (+{} RPM) completed and restored exact 132-byte baseline. {}",
            phase1
                .plan
                .as_ref()
                .map_or(ZPC_PROBE_DELTA_RPM, ZpcProbePlan::delta_cpu_rpm),
            phase2.plan.as_ref().map_or(0, ZpcProbePlan::delta_cpu_rpm),
            phase2.detail
        )
    } else {
        format!(
            "Phase 1 passed; Phase 2 did not complete cleanly: {}",
            phase2.detail
        )
    };

    ZpcTwoPhaseResult {
        phase1_write_verification: phase1,
        phase2_attempted: true,
        phase2_skipped_reason: None,
        phase2_rpm_response: Some(phase2),
        all_restored,
        detail,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZpcSample {
    pub on_ac: bool,
    pub wmi_cpu_temp_c: i32,
    pub wmi_gpu_temp_c: i32,
    pub thermal: EcThermalTelemetry,
}

/// Strictly injected ZPC validation transport (zero live hardware access).
pub trait ZpcValidationTransport {
    fn identity(&self) -> FanReferenceIdentity;
    fn other_controllers_running(&self) -> bool;
    fn both_fans_read_back_auto(&self) -> bool;
    fn read_power_profile_wmi(&self) -> Option<u8>;
    fn read_chip_id(&self) -> Option<u16>;
    fn read_xram_byte(&self, address: u16) -> Option<u8>;
    fn read_xram_bytes(&self, address: u16, len: usize) -> Option<Vec<u8>>;
    fn sample_telemetry(&mut self) -> ZpcSample;
    fn write_xram_byte(
        &mut self,
        address: u16,
        value: u8,
        required_chip_id: u16,
    ) -> Result<(), String>;
    fn save_journal(&mut self, journal: &ZpcRecoveryJournal) -> Result<(), String>;
    fn delete_journal(&mut self);
    fn timestamp_utc(&self) -> String;
}

fn read_zpc_coherent<T: ZpcValidationTransport>(
    t: &T,
    failures: &mut Vec<String>,
) -> Option<ZpcProbeSnapshot> {
    let wmi_mode = t.read_power_profile_wmi();
    if wmi_mode != Some(ZPC_TURBO_WMI_MODE) {
        failures.push(format!(
            "Turbo mode did not verify (expected 0x{ZPC_TURBO_WMI_MODE:02X}, read {wmi_mode:?})."
        ));
        return None;
    }
    let chip_id = t.read_chip_id();
    if chip_id != Some(ZPC_EXPECTED_CHIP_ID) {
        failures.push(format!(
            "Expected ITE EC chip 0x{ZPC_EXPECTED_CHIP_ID:04X} (read {chip_id:?})."
        ));
        return None;
    }
    let fanm = t.read_xram_byte(ZPC_FANM_ADDRESS)?;
    if fanm != ZPC_TURBO_FANM_SLOT {
        failures.push(format!(
            "Expected Turbo FANM slot {ZPC_TURBO_FANM_SLOT}, read {fanm}."
        ));
        return None;
    }
    let variant_before = i32::from(t.read_xram_byte(ZPC_VARIANT_SELECTOR_ADDRESS)? & 0x01);
    let stage_before = t.read_xram_byte(ZPC_FAN_STAGE_ADDRESS)?;
    let first = t.read_xram_bytes(ZPC_TABLE_BASE_ADDRESS, ZPC_SNAPSHOT_SIZE_BYTES)?;
    let second = t.read_xram_bytes(ZPC_TABLE_BASE_ADDRESS, ZPC_SNAPSHOT_SIZE_BYTES)?;
    let variant_after = i32::from(t.read_xram_byte(ZPC_VARIANT_SELECTOR_ADDRESS)? & 0x01);
    let stage_after = t.read_xram_byte(ZPC_FAN_STAGE_ADDRESS)?;
    if first.len() != ZPC_SNAPSHOT_SIZE_BYTES
        || first != second
        || variant_before != variant_after
        || stage_before != stage_after
    {
        failures.push(format!(
            "132-byte EC snapshot changed during dual-read (stage {stage_before}->{stage_after}, variant {variant_before}->{variant_after})."
        ));
        return None;
    }
    Some(ZpcProbeSnapshot {
        wmi_mode: ZPC_TURBO_WMI_MODE,
        fanm,
        variant_bit: variant_before,
        active_stage: usize::from(stage_before),
        snapshot_132: first,
    })
}

fn select_zpc_temp(wmi: i32, ec: Option<i32>) -> Option<i32> {
    let valid_wmi = (1..=125).contains(&wmi).then_some(wmi);
    let valid_ec = ec.filter(|&v| (1..=125).contains(&v));
    match (valid_wmi, valid_ec) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

fn check_zpc_sample(sample: &ZpcSample, phase: &str) -> Result<i32, String> {
    if !sample.on_ac {
        return Err(format!("{phase}: AC power did not verify."));
    }
    let cpu = select_zpc_temp(sample.wmi_cpu_temp_c, sample.thermal.cpu_temp_c);
    let gpu = select_zpc_temp(sample.wmi_gpu_temp_c, sample.thermal.gpu_temp_c);
    if !zpc_is_thermal_safe(cpu, gpu, Some(sample.thermal.dgpu_active)) {
        return Err(format!(
            "{phase}: temperature missing (with dGPU not confirmed asleep) or reached >= {ZPC_MAX_SAFE_TEMP_C} °C safety ceiling."
        ));
    }
    let cpu_rpm = sample
        .thermal
        .cpu_rpm
        .filter(|&r| r > 0 && r < 10_000)
        .ok_or_else(|| format!("{phase}: tachometer reading missing or out of range."))?;
    if sample
        .thermal
        .gpu_rpm
        .is_some_and(|r| !(0..10_000).contains(&r))
    {
        return Err(format!(
            "{phase}: tachometer reading missing or out of range."
        ));
    }
    Ok(cpu_rpm)
}

/// Runs the two-phase ZPC fan validation strictly via [`ZpcValidationTransport`].
pub fn execute_zpc_validation<T: ZpcValidationTransport>(
    transport: &mut T,
    samples_per_window: usize,
) -> (ZpcTwoPhaseResult, Vec<String>) {
    let signature = transport.identity();
    let mut failures = Vec::new();
    if !matches_zpc(&signature) {
        let detail = "Requires Predator PH16-73 with BIOS V1.53 and ZPC EC 1.05.".to_string();
        let denied = ZpcProbeResult {
            write_attempted: false,
            write_verified: false,
            mutation_persisted: false,
            sampling_completed: false,
            measurable_rpm_response: None,
            restored: false,
            detail: detail.clone(),
            plan: None,
            rpm_response: None,
        };
        return (
            ZpcTwoPhaseResult {
                phase1_write_verification: denied,
                phase2_attempted: false,
                phase2_skipped_reason: Some(detail.clone()),
                phase2_rpm_response: None,
                all_restored: true,
                detail,
            },
            failures,
        );
    }
    if transport.other_controllers_running() {
        let detail = "Another fan-control application is running (exit PreySense, PredatorSense, and NitroSense first).".to_string();
        let denied = ZpcProbeResult {
            write_attempted: false,
            write_verified: false,
            mutation_persisted: false,
            sampling_completed: false,
            measurable_rpm_response: None,
            restored: false,
            detail: detail.clone(),
            plan: None,
            rpm_response: None,
        };
        return (
            ZpcTwoPhaseResult {
                phase1_write_verification: denied,
                phase2_attempted: false,
                phase2_skipped_reason: Some(detail.clone()),
                phase2_rpm_response: None,
                all_restored: true,
                detail,
            },
            failures,
        );
    }

    let count = samples_per_window.max(1);
    let mut p1_base = Vec::new();
    let mut p1_mod = Vec::new();
    let mut p1_rest = Vec::new();
    let mut p2_base = Vec::new();
    let mut p2_mod = Vec::new();
    let mut p2_rest = Vec::new();

    if !transport.both_fans_read_back_auto() {
        let detail = "Both fans must be in OEM Auto on AC power with valid telemetry below 90 °C."
            .to_string();
        let pre = ZpcProbeResult {
            write_attempted: false,
            write_verified: false,
            mutation_persisted: false,
            sampling_completed: false,
            measurable_rpm_response: None,
            restored: false,
            detail: detail.clone(),
            plan: None,
            rpm_response: None,
        };
        return (
            ZpcTwoPhaseResult {
                phase1_write_verification: pre,
                phase2_attempted: false,
                phase2_skipped_reason: Some(detail.clone()),
                phase2_rpm_response: None,
                all_restored: true,
                detail,
            },
            failures,
        );
    }
    for _ in 0..count {
        let s = transport.sample_telemetry();
        match check_zpc_sample(&s, "baseline") {
            Ok(rpm) => p1_base.push(rpm),
            Err(err) => {
                failures.push(err);
                let detail =
                    "Both fans must be in OEM Auto on AC power with valid telemetry below 90 °C."
                        .to_string();
                let pre = ZpcProbeResult {
                    write_attempted: false,
                    write_verified: false,
                    mutation_persisted: false,
                    sampling_completed: false,
                    measurable_rpm_response: None,
                    restored: false,
                    detail: detail.clone(),
                    plan: None,
                    rpm_response: None,
                };
                return (
                    ZpcTwoPhaseResult {
                        phase1_write_verification: pre,
                        phase2_attempted: false,
                        phase2_skipped_reason: Some(detail.clone()),
                        phase2_rpm_response: None,
                        all_restored: true,
                        detail,
                    },
                    failures,
                );
            }
        }
    }

    struct ExecState<'a, T> {
        transport: &'a mut T,
        failures: &'a mut Vec<String>,
        p1_base: &'a mut Vec<i32>,
        p1_mod: &'a mut Vec<i32>,
        p1_rest: &'a mut Vec<i32>,
        p2_base: &'a mut Vec<i32>,
        p2_mod: &'a mut Vec<i32>,
        p2_rest: &'a mut Vec<i32>,
    }
    let state = std::cell::RefCell::new(ExecState {
        transport: &mut *transport,
        failures: &mut failures,
        p1_base: &mut p1_base,
        p1_mod: &mut p1_mod,
        p1_rest: &mut p1_rest,
        p2_base: &mut p2_base,
        p2_mod: &mut p2_mod,
        p2_rest: &mut p2_rest,
    });
    let result = zpc_run_two_phase(
        || {
            let mut guard = state.borrow_mut();
            let st = &mut *guard;
            read_zpc_coherent(st.transport, st.failures)
        },
        |plan, step, expected_before, applying| {
            let mut guard = state.borrow_mut();
            let st = &mut *guard;
            if applying && step.step_index == 0 {
                let journal = ZpcRecoveryJournal::from_plan(
                    signature.clone(),
                    plan,
                    st.transport.timestamp_utc(),
                );
                if let Err(err) = st.transport.save_journal(&journal) {
                    st.failures.push(err);
                    return false;
                }
            }
            if step.table_offset < ZPC_RECORD_SIZE || step.table_offset >= ZPC_WRITABLE_STAGE_BYTES
            {
                st.failures
                    .push("Step offset outside writable bounds.".into());
                return false;
            }
            if st.transport.other_controllers_running() || !st.transport.both_fans_read_back_auto()
            {
                return false;
            }
            if applying {
                let pre = st.transport.sample_telemetry();
                match check_zpc_sample(&pre, "prewrite") {
                    Ok(rpm) => {
                        if plan.phase_name == ZPC_PHASE2_NAME {
                            st.p2_base.push(rpm);
                        } else {
                            st.p1_base.push(rpm);
                        }
                    }
                    Err(err) => {
                        st.failures.push(err);
                        return false;
                    }
                }
                if !st.transport.both_fans_read_back_auto() {
                    return false;
                }
            }
            let Some(fresh) = read_zpc_coherent(st.transport, st.failures) else {
                return false;
            };
            if fresh.wmi_mode != plan.wmi_mode
                || fresh.fanm != plan.fanm
                || fresh.variant_bit != plan.variant_bit
                || (applying && fresh.active_stage != plan.stage_index)
                || fresh.snapshot_132 != expected_before
            {
                return false;
            }
            let value = if applying {
                step.proposed_byte
            } else {
                step.original_byte
            };
            match st
                .transport
                .write_xram_byte(step.address, value, ZPC_EXPECTED_CHIP_ID)
            {
                Ok(()) => true,
                Err(err) => {
                    st.failures.push(err);
                    false
                }
            }
        },
        |plan| {
            let mut guard = state.borrow_mut();
            let st = &mut *guard;
            let is_p2 = plan.phase_name == ZPC_PHASE2_NAME;
            for _ in 0..count {
                if st.transport.other_controllers_running()
                    || !st.transport.both_fans_read_back_auto()
                {
                    return false;
                }
                let Some(fresh) = read_zpc_coherent(st.transport, st.failures) else {
                    return false;
                };
                if fresh.wmi_mode != plan.wmi_mode
                    || fresh.fanm != plan.fanm
                    || fresh.variant_bit != plan.variant_bit
                    || fresh.active_stage != plan.stage_index
                {
                    return false;
                }
                let s = st.transport.sample_telemetry();
                match check_zpc_sample(&s, "modified") {
                    Ok(rpm) => {
                        if is_p2 {
                            st.p2_mod.push(rpm);
                        } else {
                            st.p1_mod.push(rpm);
                        }
                    }
                    Err(err) => {
                        st.failures.push(err);
                        return false;
                    }
                }
            }
            true
        },
        |plan, completed| {
            let st = state.borrow();
            if plan.phase_name == ZPC_PHASE2_NAME {
                Some(zpc_evaluate_rpm_response(
                    st.p2_base,
                    st.p2_mod,
                    completed,
                    st.p2_rest,
                    ZPC_RESPONSE_PROBE_MEASURABLE_THRESHOLD,
                ))
            } else {
                Some(zpc_evaluate_rpm_response(
                    st.p1_base,
                    st.p1_mod,
                    completed,
                    st.p1_rest,
                    ZPC_SMALL_PROBE_MEASURABLE_THRESHOLD,
                ))
            }
        },
        |plan| {
            let mut guard = state.borrow_mut();
            let st = &mut *guard;
            let is_p2 = plan.phase_name == ZPC_PHASE2_NAME;
            for _ in 0..count {
                let s = st.transport.sample_telemetry();
                if let Some(rpm) = s.thermal.cpu_rpm.filter(|&r| r > 0 && r < 10_000) {
                    if is_p2 {
                        st.p2_rest.push(rpm);
                    } else {
                        st.p1_rest.push(rpm);
                    }
                }
            }
        },
        || {
            let mut st = state.borrow_mut();
            for _ in 0..count {
                if st.transport.other_controllers_running()
                    || !st.transport.both_fans_read_back_auto()
                {
                    return false;
                }
                let s = st.transport.sample_telemetry();
                match check_zpc_sample(&s, "baseline") {
                    Ok(rpm) => st.p2_base.push(rpm),
                    Err(err) => {
                        st.failures.push(err);
                        return false;
                    }
                }
            }
            true
        },
    );

    if result.all_restored {
        transport.delete_journal();
    }
    (result, failures)
}

/// Recovers an interrupted ZPC validation run strictly via [`ZpcValidationTransport`].
pub fn execute_zpc_recovery<T: ZpcValidationTransport>(
    transport: &mut T,
    journal_raw: &[u8],
) -> (ZpcProbeResult, Vec<String>) {
    let signature = transport.identity();
    let mut failures = Vec::new();
    if !matches_zpc(&signature) {
        return (
            ZpcProbeResult {
                write_attempted: false,
                write_verified: false,
                mutation_persisted: false,
                sampling_completed: false,
                measurable_rpm_response: None,
                restored: false,
                detail: "Requires Predator PH16-73 with BIOS V1.53 and ZPC EC 1.05.".into(),
                plan: None,
                rpm_response: None,
            },
            failures,
        );
    }
    if transport.other_controllers_running() {
        return (
            ZpcProbeResult {
                write_attempted: false,
                write_verified: false,
                mutation_persisted: false,
                sampling_completed: false,
                measurable_rpm_response: None,
                restored: false,
                detail: "Another fan-control application is running (exit PreySense, PredatorSense, and NitroSense first).".into(),
                plan: None,
                rpm_response: None,
            },
            failures,
        );
    }
    let (_, plan) = match ZpcRecoveryJournal::parse_and_validate(journal_raw, &signature) {
        Ok(parsed) => parsed,
        Err(err) => {
            return (
                ZpcProbeResult {
                    write_attempted: false,
                    write_verified: false,
                    mutation_persisted: false,
                    sampling_completed: false,
                    measurable_rpm_response: None,
                    restored: false,
                    detail: err,
                    plan: None,
                    rpm_response: None,
                },
                failures,
            );
        }
    };

    let state = std::cell::RefCell::new((&mut *transport, &mut failures));
    let restored = zpc_restore(
        &mut || {
            let mut st = state.borrow_mut();
            let (t, fails) = &mut *st;
            read_zpc_coherent(&**t, fails)
        },
        &mut |p, step, expected_before, applying| {
            let mut st = state.borrow_mut();
            let (t, fails) = &mut *st;
            if applying
                || step.table_offset < ZPC_RECORD_SIZE
                || step.table_offset >= ZPC_WRITABLE_STAGE_BYTES
                || t.other_controllers_running()
                || !t.both_fans_read_back_auto()
            {
                return false;
            }
            let Some(fresh) = read_zpc_coherent(&**t, fails) else {
                return false;
            };
            if fresh.wmi_mode != p.wmi_mode
                || fresh.fanm != p.fanm
                || fresh.variant_bit != p.variant_bit
                || fresh.snapshot_132 != expected_before
            {
                return false;
            }
            match t.write_xram_byte(step.address, step.original_byte, ZPC_EXPECTED_CHIP_ID) {
                Ok(()) => true,
                Err(err) => {
                    fails.push(err);
                    false
                }
            }
        },
        &plan,
    );

    if restored {
        transport.delete_journal();
    }
    (
        ZpcProbeResult {
            write_attempted: false,
            write_verified: false,
            mutation_persisted: false,
            sampling_completed: false,
            measurable_rpm_response: None,
            restored,
            detail: if restored {
                "Factory 132-byte PH16-73 snapshot (121-byte table + 11 padding bytes) verified."
            } else {
                "Current 132-byte snapshot did not qualify for journal recovery or exact restoration did not verify."
            }
            .into(),
            plan: Some(plan),
            rpm_response: None,
        },
        failures,
    )
}

fn get_ci<'a>(map: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a Value> {
    map.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v)
}

fn get_ci_str<'a>(map: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    get_ci(map, key).and_then(Value::as_str)
}

fn get_ci_u64(map: &serde_json::Map<String, Value>, key: &str) -> Option<u64> {
    get_ci(map, key).and_then(Value::as_u64)
}

fn get_ci_i64(map: &serde_json::Map<String, Value>, key: &str) -> Option<i64> {
    get_ci(map, key).and_then(Value::as_i64)
}
