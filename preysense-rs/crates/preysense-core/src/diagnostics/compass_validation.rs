//! Bounded Compass (`PHN16-71`, `ZGRJ` EC 1.05, ITE `0x5570`) fan validation
//! planner, self-restoring transaction state machine, recovery journal codec,
//! and verdict evaluator matching `CompassFanReference.cs`,
//! `CompassFanTableCompiler.cs`, `CompassFanProbeTransaction.cs`, and
//! `CompassFanValidation.cs`.
//!
//! Strictly behind [`CompassValidationTransport`] with zero live hardware access.

use serde_json::{Value, json};

use super::RpmWindowSummary;
use super::actp_profiles::{
    FanReferenceIdentity, QUANTA_EXPECTED_CHIP_ID, STANDARD_SNAPSHOT_LEN, XRAM_FAN_STAGE,
    XRAM_FAN_TABLE_BASE, XRAM_FANM, decode_hex, encode_hex_upper, matches_compass,
};
use super::ec_telemetry::EcThermalTelemetry;

pub const COMPASS_EC_SHA256: &str =
    "266dca8621ac14f85efab40c01d38165237ae10f641f19df802d1510f9812c95";
pub const COMPASS_CHIP_ID: u16 = QUANTA_EXPECTED_CHIP_ID;
pub const COMPASS_RECORD_SIZE: usize = 10;
pub const COMPASS_STAGE_COUNT: usize = 11;
pub const COMPASS_TABLE_SIZE_BYTES: usize = COMPASS_RECORD_SIZE * COMPASS_STAGE_COUNT; // 110
pub const COMPASS_SNAPSHOT_SIZE_BYTES: usize = STANDARD_SNAPSHOT_LEN; // 132
pub const COMPASS_TABLE_BASE_ADDRESS: u16 = XRAM_FAN_TABLE_BASE;
pub const COMPASS_FANM_ADDRESS: u16 = XRAM_FANM;
pub const COMPASS_STAGE_ADDRESS: u16 = XRAM_FAN_STAGE;
pub const COMPASS_PERFORMANCE_MODE: u8 = 0x04;
pub const COMPASS_PERFORMANCE_SLOT: u8 = 2;
pub const COMPASS_CPU_PROBE_STAGE: usize = 5;
pub const COMPASS_CPU_PROBE_PROPOSED_LOW_BYTE: u8 = 0xC4; // 2450 -> 2500 RPM
pub const COMPASS_RESPONSE_PROBE_STAGE: usize = 9;
pub const COMPASS_RESPONSE_PROBE_ADDRESS: u16 = 0x0860;
pub const COMPASS_RESPONSE_PROBE_TARGET_RPM: i32 = 4350;
pub const COMPASS_MAX_SAFE_TEMP_C: i32 = 75;
pub const COMPASS_MAX_JOURNAL_BYTES: usize = 4096;

/// Display-only reference tables from the hash-verified ZGRJ EC 1.05 image.
const COMPASS_FACTORY_TABLES_HEX: [&str; 5] = [
    "00ff0f003a00000006d6010a37013d3506d606d6020a3c324038076c076c030a4037433b07d00802040a443b463e08ca08ca050a483f494109f609f606057f434c440a8c0abe07057f7f4f470bea0bea08ff7f7f7f4a0d160d4809ff7f7f7f7f0d160d480aff7f7f7f7f0d160d48",
    "00ff0f004000000006d6010a3701443b06d606d6020a3c32483f076c076c030a7f374b4307d00802040a7f7f4e4608ca08ca050a7f7f7f4909f609f606ff7f7f7f7f09f609f607ff7f7f7f7f09f609f608ff7f7f7f7f09f609f609ff7f7f7f7f09f609f60aff7f7f7f7f09f609f6",
    "00ff0f003700000006d6010a2f013a3206d606d6020a332b3d35076c076c030a362f403807d00802040a3933433b08ca08ca050a3c36463e099209c406053f3949410a8c0a8c0705423c4c440bea0bea08ff453f4f470d160d4809ff7f42524a0ed80ed80aff7f7f7f4d11621194",
    "00ff0f003400000006d6010a2e01392f06d606d6020a342b3e3407d00802030a3a2e433909f609f6040a3f34483e0bea0bea050a433a4d430ed80ed80605473f7f4a1162119407057f437f7f17a217d408ff7f7f7f7f17a217d409ff7f7f7f7f17a217d40aff7f7f7f7f17a217d4",
    "00ff0f004000000006d6010a3701443b06d606d6020a3c32483f076c076c030a7f374b4307d00802040a7f7f4e4608ca08ca050a7f7f7f4909f609f606ff7f7f7f7f09f609f607ff7f7f7f7f09f609f608ff7f7f7f7f09f609f609ff7f7f7f7f09f609f60aff7f7f7f7f09f609f6",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompassFanStage {
    pub index: usize,
    pub transition_counter: u8,
    pub cpu_rise: u8,
    pub cpu_fall: u8,
    pub gpu_rise: u8,
    pub gpu_fall: u8,
    pub cpu_target_rpm: u16,
    pub gpu_target_rpm: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompassFanSamplingCompleteness {
    pub baseline_sampling_completed: bool,
    pub modified_sampling_completed: bool,
    pub restored_sampling_completed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompassFanStageConsistency {
    pub baseline_stage_consistent: bool,
    pub modified_stage_consistent: bool,
    pub restored_stage_consistent: bool,
    pub post_restoration_stage_changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompassFanDiagnosticVerdict {
    pub write_outcome: String,
    pub write_accepted: bool,
    pub readback_verified: bool,
    pub mutation_persisted: bool,
    pub rpm_response: String,
    pub sampling_completeness: CompassFanSamplingCompleteness,
    pub stage_consistency: CompassFanStageConsistency,
    pub exact_restoration: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompassRecoveryJournal {
    pub signature: FanReferenceIdentity,
    pub mode: u8,
    pub chip: u16,
    pub address: u16,
    pub original: u8,
    pub proposed: u8,
    pub baseline_hex: String,
    pub response_probe: bool,
}

impl CompassRecoveryJournal {
    pub fn to_json_pretty(&self) -> Result<String, String> {
        let val = json!({
            "signature": {
                "model": self.signature.model,
                "biosVersion": self.signature.bios_version,
                "ecVersion": self.signature.ec_version,
            },
            "mode": self.mode,
            "chip": self.chip,
            "address": self.address,
            "original": self.original,
            "proposed": self.proposed,
            "baseline": self.baseline_hex,
            "responseProbe": self.response_probe,
        });
        let text = serde_json::to_string_pretty(&val).map_err(|e| e.to_string())?;
        if text.len() > COMPASS_MAX_JOURNAL_BYTES {
            return Err("Recovery journal exceeds the expected size.".into());
        }
        Ok(text)
    }

    pub fn parse_and_validate(
        raw: &[u8],
        expected_signature: &FanReferenceIdentity,
    ) -> Result<(Self, Vec<u8>), String> {
        if raw.len() > COMPASS_MAX_JOURNAL_BYTES {
            return Err("Recovery journal exceeds the expected size.".into());
        }
        let val: Value = serde_json::from_slice(raw)
            .map_err(|e| format!("Could not read the recovery journal: {e}"))?;
        let obj = val
            .as_object()
            .ok_or_else(|| "Could not read the recovery journal: expected object.".to_string())?;
        let sig_val = get_ci(obj, "signature")
            .and_then(Value::as_object)
            .ok_or("Recovery journal hardware identity or mode does not match.")?;
        let signature = FanReferenceIdentity {
            model: get_ci_str(sig_val, "model").unwrap_or_default().to_string(),
            bios_version: get_ci_str(sig_val, "biosVersion")
                .unwrap_or_default()
                .to_string(),
            ec_version: get_ci_str(sig_val, "ecVersion")
                .unwrap_or_default()
                .to_string(),
            board_product: get_ci_str(sig_val, "boardProduct").map(str::to_string),
        };
        let mode = get_ci_u64(obj, "mode")
            .and_then(|v| u8::try_from(v).ok())
            .ok_or("Recovery journal hardware identity or mode does not match.")?;
        let chip = get_ci_u64(obj, "chip")
            .and_then(|v| u16::try_from(v).ok())
            .ok_or("Recovery journal hardware identity or mode does not match.")?;
        if !signature.matches_identity(expected_signature)
            || mode != COMPASS_PERFORMANCE_MODE
            || chip != COMPASS_CHIP_ID
        {
            return Err("Recovery journal hardware identity or mode does not match.".into());
        }
        let address = get_ci_u64(obj, "address")
            .and_then(|v| u16::try_from(v).ok())
            .ok_or("Recovery journal missing valid address.")?;
        let original = get_ci_u64(obj, "original")
            .and_then(|v| u8::try_from(v).ok())
            .ok_or("Recovery journal missing valid original byte.")?;
        let proposed = get_ci_u64(obj, "proposed")
            .and_then(|v| u8::try_from(v).ok())
            .ok_or("Recovery journal missing valid proposed byte.")?;
        let baseline_hex = get_ci_str(obj, "baseline")
            .ok_or("Recovery journal missing baseline hex.")?
            .to_string();
        let response_probe = get_ci(obj, "responseProbe")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let baseline = decode_hex(&baseline_hex)
            .ok_or_else(|| "Could not read the recovery journal: invalid hex.".to_string())?;
        if response_probe {
            if !compass_try_plan_response_probe(
                &baseline,
                COMPASS_PERFORMANCE_MODE,
                COMPASS_RESPONSE_PROBE_STAGE,
            ) || address != COMPASS_RESPONSE_PROBE_ADDRESS
                || original != 0x0E
                || proposed != (COMPASS_RESPONSE_PROBE_TARGET_RPM >> 8) as u8
            {
                return Err("Recovery journal does not match the response probe.".into());
            }
        } else {
            let Some((plan_addr, plan_orig, plan_prop)) = compass_try_plan_performance_cpu_probe(
                &baseline,
                COMPASS_PERFORMANCE_MODE,
                COMPASS_CPU_PROBE_STAGE,
            ) else {
                return Err(
                    "Recovery journal does not match the original validation probe.".into(),
                );
            };
            if address != plan_addr || original != plan_orig || proposed != plan_prop {
                return Err(
                    "Recovery journal does not match the original validation probe.".into(),
                );
            }
        }
        Ok((
            Self {
                signature,
                mode,
                chip,
                address,
                original,
                proposed,
                baseline_hex,
                response_probe,
            },
            baseline,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompassProbeSnapshot {
    pub mode: u8,
    pub cpu_stage: usize,
    pub table: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompassProbeResult {
    pub write_verified: bool,
    pub sampling_completed: bool,
    pub restored: bool,
    pub detail: String,
    pub write_accepted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompassSample {
    pub on_ac: bool,
    pub wmi_cpu_temp_c: i32,
    pub wmi_gpu_temp_c: i32,
    pub thermal: EcThermalTelemetry,
}

/// Strictly injected diagnostic transport (zero live hardware access).
pub trait CompassValidationTransport {
    fn identity(&self) -> FanReferenceIdentity;
    fn other_controllers_running(&self) -> bool;
    fn both_fans_read_back_auto(&self) -> bool;
    fn read_power_profile_wmi(&self) -> Option<u8>;
    fn read_chip_id(&self) -> Option<u16>;
    fn read_xram_byte(&self, address: u16) -> Option<u8>;
    fn read_xram_bytes(&self, address: u16, len: usize) -> Option<Vec<u8>>;
    fn sample_telemetry(&mut self) -> CompassSample;
    /// Writes a single byte with `required_chip_id == COMPASS_CHIP_ID`.
    fn write_xram_byte(
        &mut self,
        address: u16,
        value: u8,
        required_chip_id: u16,
    ) -> Result<(), String>;
    fn save_journal(&mut self, journal: &CompassRecoveryJournal) -> Result<(), String>;
    fn delete_journal(&mut self);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompassValidationOutcome {
    pub signature: FanReferenceIdentity,
    pub verdict: CompassFanDiagnosticVerdict,
    pub result: CompassProbeResult,
    pub baseline_rpm: Option<RpmWindowSummary>,
    pub modified_rpm: Option<RpmWindowSummary>,
    pub restored_rpm: Option<RpmWindowSummary>,
    pub failures: Vec<String>,
}

/// Maps WMI mode to the ZGRJ factory table slot (`QuantaFanSlotMapping.BalancedFirst`).
pub const fn compass_factory_slot_for_mode(mode: u8) -> Option<usize> {
    match mode {
        0x01 => Some(0), // Balanced
        0x00 => Some(1), // Quiet
        0x04 => Some(2), // Performance
        0x05 => Some(3), // Turbo
        0x06 => Some(4), // Eco
        _ => None,
    }
}

pub fn compass_factory_table_bytes(slot: usize) -> Option<Vec<u8>> {
    COMPASS_FACTORY_TABLES_HEX
        .get(slot)
        .and_then(|h| decode_hex(h))
}

pub fn compass_decode_table(source: &[u8]) -> Result<Vec<CompassFanStage>, String> {
    if source.len() != COMPASS_TABLE_SIZE_BYTES {
        return Err(format!(
            "Expected {COMPASS_TABLE_SIZE_BYTES} bytes for eleven 10-byte ZGRJ stages, got {}.",
            source.len()
        ));
    }
    let mut stages = Vec::with_capacity(COMPASS_STAGE_COUNT);
    for idx in 0..COMPASS_STAGE_COUNT {
        let row = &source[idx * COMPASS_RECORD_SIZE..(idx + 1) * COMPASS_RECORD_SIZE];
        if row[0] as usize != idx || row[2] > 127 || row[3] > 127 || row[4] > 127 || row[5] > 127 {
            return Err(format!("Invalid ZGRJ stage {idx}."));
        }
        stages.push(CompassFanStage {
            index: idx,
            transition_counter: row[1],
            cpu_rise: row[2],
            cpu_fall: row[3],
            gpu_rise: row[4],
            gpu_fall: row[5],
            cpu_target_rpm: u16::from_be_bytes([row[6], row[7]]),
            gpu_target_rpm: u16::from_be_bytes([row[8], row[9]]),
        });
    }
    Ok(stages)
}

pub fn compass_matches_factory_snapshot(snapshot: &[u8], mode: u8) -> bool {
    if snapshot.len() != COMPASS_SNAPSHOT_SIZE_BYTES {
        return false;
    }
    if snapshot[COMPASS_TABLE_SIZE_BYTES..].iter().any(|&b| b != 0) {
        return false;
    }
    let Some(slot) = compass_factory_slot_for_mode(mode) else {
        return false;
    };
    compass_factory_table_bytes(slot)
        .is_some_and(|expected| snapshot[..COMPASS_TABLE_SIZE_BYTES] == expected[..])
}

pub fn compass_try_plan_performance_cpu_probe(
    baseline: &[u8],
    mode: u8,
    cpu_stage: usize,
) -> Option<(u16, u8, u8)> {
    let low_byte_offset = COMPASS_CPU_PROBE_STAGE * COMPASS_RECORD_SIZE + 7;
    if mode != COMPASS_PERFORMANCE_MODE
        || cpu_stage != COMPASS_CPU_PROBE_STAGE
        || !compass_matches_factory_snapshot(baseline, mode)
    {
        return None;
    }
    let address = COMPASS_TABLE_BASE_ADDRESS + low_byte_offset as u16;
    Some((
        address,
        baseline[low_byte_offset],
        COMPASS_CPU_PROBE_PROPOSED_LOW_BYTE,
    ))
}

pub fn compass_try_plan_response_probe(baseline: &[u8], mode: u8, cpu_stage: usize) -> bool {
    if mode != COMPASS_PERFORMANCE_MODE
        || cpu_stage != COMPASS_RESPONSE_PROBE_STAGE
        || !compass_matches_factory_snapshot(baseline, mode)
    {
        return false;
    }
    let Some(slot) = compass_factory_slot_for_mode(mode) else {
        return false;
    };
    let Some(raw) = compass_factory_table_bytes(slot) else {
        return false;
    };
    let Ok(stages) = compass_decode_table(&raw) else {
        return false;
    };
    let original = i32::from(stages[COMPASS_RESPONSE_PROBE_STAGE].cpu_target_rpm);
    let intermediate = (COMPASS_RESPONSE_PROBE_TARGET_RPM & 0xFF00) | (original & 0xFF);
    let delta = COMPASS_RESPONSE_PROBE_TARGET_RPM - original;
    original == 3800
        && (500..=1000).contains(&delta)
        && original > i32::from(stages[COMPASS_RESPONSE_PROBE_STAGE - 1].cpu_target_rpm)
        && intermediate >= original
        && intermediate <= COMPASS_RESPONSE_PROBE_TARGET_RPM
        && COMPASS_RESPONSE_PROBE_TARGET_RPM
            < i32::from(stages[COMPASS_RESPONSE_PROBE_STAGE + 1].cpu_target_rpm)
}

pub fn compass_response_tables(baseline: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let offset = usize::from(COMPASS_RESPONSE_PROBE_ADDRESS - COMPASS_TABLE_BASE_ADDRESS);
    let mut intermediate = baseline.to_vec();
    intermediate[offset] = (COMPASS_RESPONSE_PROBE_TARGET_RPM >> 8) as u8;
    let mut modified = intermediate.clone();
    modified[offset + 1] = (COMPASS_RESPONSE_PROBE_TARGET_RPM & 0xFF) as u8;
    (intermediate, modified)
}

pub fn compass_select_temperature(wmi: i32, ec: Option<i32>) -> Option<i32> {
    let valid_wmi = (1..=125).contains(&wmi).then_some(wmi);
    let valid_ec = ec.filter(|&v| (1..=125).contains(&v));
    match (valid_wmi, valid_ec) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

pub fn compass_check_sample_safety(sample: &CompassSample, phase: &str) -> Result<i32, String> {
    if !sample.on_ac {
        return Err(format!("{phase}: AC power did not verify."));
    }
    let cpu = compass_select_temperature(sample.wmi_cpu_temp_c, sample.thermal.cpu_temp_c);
    let gpu = compass_select_temperature(sample.wmi_gpu_temp_c, sample.thermal.gpu_temp_c);
    if cpu.is_none_or(|t| t >= COMPASS_MAX_SAFE_TEMP_C)
        || gpu.is_none_or(|t| t >= COMPASS_MAX_SAFE_TEMP_C)
    {
        return Err(format!("{phase}: missing or out-of-range temperature."));
    }
    let cpu_rpm = sample
        .thermal
        .cpu_rpm
        .filter(|&r| r > 0 && r < 10_000)
        .ok_or_else(|| format!("{phase}: missing or out-of-range tachometer reading."))?;
    if sample
        .thermal
        .gpu_rpm
        .is_none_or(|r| !(0..10_000).contains(&r))
    {
        return Err(format!(
            "{phase}: missing or out-of-range tachometer reading."
        ));
    }
    Ok(cpu_rpm)
}

fn matches_table(
    current: Option<&CompassProbeSnapshot>,
    mode: u8,
    table: &[u8],
    require_response_stage: bool,
) -> bool {
    current.is_some_and(|c| {
        c.mode == mode
            && c.table == table
            && (!require_response_stage || c.cpu_stage == COMPASS_RESPONSE_PROBE_STAGE)
    })
}

/// Runs the bounded Stage 5 Performance CPU single-byte probe transaction.
pub fn compass_run_probe<R, W, S>(
    mut read_coherent: R,
    mut write_byte: W,
    mut sample_while_safe: S,
) -> CompassProbeResult
where
    R: FnMut() -> Option<CompassProbeSnapshot>,
    W: FnMut(u16, u8, &[u8]) -> Option<bool>,
    S: FnMut(&[u8]) -> bool,
{
    let Some(initial) = read_coherent() else {
        return CompassProbeResult {
            write_verified: false,
            sampling_completed: false,
            restored: false,
            detail: "A coherent factory baseline in Performance CPU stage 5 is required.".into(),
            write_accepted: false,
        };
    };
    let Some((address, original, proposed)) =
        compass_try_plan_performance_cpu_probe(&initial.table, initial.mode, initial.cpu_stage)
    else {
        return CompassProbeResult {
            write_verified: false,
            sampling_completed: false,
            restored: false,
            detail: "A coherent factory baseline in Performance CPU stage 5 is required.".into(),
            write_accepted: false,
        };
    };

    let baseline = initial.table;
    let mut expected = baseline.clone();
    expected[usize::from(address - COMPASS_TABLE_BASE_ADDRESS)] = proposed;

    let preflight = read_coherent();
    if !matches_table(preflight.as_ref(), initial.mode, &baseline, false)
        || preflight.as_ref().map(|s| s.cpu_stage) != Some(initial.cpu_stage)
    {
        return CompassProbeResult {
            write_verified: false,
            sampling_completed: false,
            restored: false,
            detail: "The mode, stage, or table changed before the write.".into(),
            write_accepted: false,
        };
    }

    let Some(reported_ok) = write_byte(address, proposed, &baseline) else {
        return CompassProbeResult {
            write_verified: false,
            sampling_completed: false,
            restored: false,
            detail: "Final preflight blocked the write.".into(),
            write_accepted: false,
        };
    };
    let write_accepted = reported_ok;
    let verified = matches_table(read_coherent().as_ref(), initial.mode, &expected, false);
    let sampled = verified
        && sample_while_safe(&expected)
        && matches_table(read_coherent().as_ref(), initial.mode, &expected, false);
    let mut detail = if sampled {
        "Write verified and sampling completed.".to_string()
    } else if verified {
        "Sampling aborted.".to_string()
    } else {
        "Write did not verify.".to_string()
    };
    if !reported_ok && verified {
        detail.push_str(" The transport reported failure despite matching readback.");
    }
    let restored = compass_restore(
        &mut read_coherent,
        &mut write_byte,
        &baseline,
        initial.mode,
        address,
        original,
        proposed,
    );
    if !restored {
        detail.push_str(" Exact restoration could not be verified.");
    }
    CompassProbeResult {
        write_verified: verified,
        sampling_completed: sampled,
        restored,
        detail,
        write_accepted,
    }
}

pub fn compass_restore<R, W>(
    read_coherent: &mut R,
    write_byte: &mut W,
    baseline: &[u8],
    mode: u8,
    address: u16,
    original: u8,
    proposed: u8,
) -> bool
where
    R: FnMut() -> Option<CompassProbeSnapshot>,
    W: FnMut(u16, u8, &[u8]) -> Option<bool>,
{
    let Some(current) = read_coherent() else {
        return false;
    };
    if current.mode != mode {
        return false;
    }
    if current.table == baseline {
        return true;
    }
    let mut expected = baseline.to_vec();
    let offset = usize::from(address.saturating_sub(COMPASS_TABLE_BASE_ADDRESS));
    if offset >= expected.len() {
        return false;
    }
    expected[offset] = proposed;
    if current.table != expected {
        return false;
    }
    let _ = write_byte(address, original, &expected);
    read_coherent().is_some_and(|r| r.mode == mode && r.table == baseline)
}

/// Runs the bounded Stage 9 two-byte response probe transaction (+550 RPM: 3800 -> 4350 RPM).
pub fn compass_run_response_probe<R, W, S>(
    mut read_coherent: R,
    mut write_byte: W,
    mut sample_while_safe: S,
) -> CompassProbeResult
where
    R: FnMut() -> Option<CompassProbeSnapshot>,
    W: FnMut(u16, u8, &[u8]) -> Option<bool>,
    S: FnMut(&[u8]) -> bool,
{
    let Some(initial) = read_coherent() else {
        return CompassProbeResult {
            write_verified: false,
            sampling_completed: false,
            restored: false,
            detail: "A coherent factory baseline in Performance CPU stage 9 is required.".into(),
            write_accepted: false,
        };
    };
    if !compass_try_plan_response_probe(&initial.table, initial.mode, initial.cpu_stage) {
        return CompassProbeResult {
            write_verified: false,
            sampling_completed: false,
            restored: false,
            detail: "A coherent factory baseline in Performance CPU stage 9 is required.".into(),
            write_accepted: false,
        };
    }

    let baseline = initial.table;
    let (intermediate, modified) = compass_response_tables(&baseline);
    let offset = usize::from(COMPASS_RESPONSE_PROBE_ADDRESS - COMPASS_TABLE_BASE_ADDRESS);
    let mut write_accepted = false;
    let mut verified = false;
    let Some(first_ok) = write_byte(
        COMPASS_RESPONSE_PROBE_ADDRESS,
        intermediate[offset],
        &baseline,
    ) else {
        return CompassProbeResult {
            write_verified: false,
            sampling_completed: false,
            restored: false,
            detail: "Final preflight blocked the write.".into(),
            write_accepted: false,
        };
    };
    write_accepted |= first_ok;

    if matches_table(read_coherent().as_ref(), initial.mode, &intermediate, true)
        && let Some(second_ok) = write_byte(
            COMPASS_RESPONSE_PROBE_ADDRESS + 1,
            modified[offset + 1],
            &intermediate,
        )
    {
        write_accepted |= second_ok;
        verified = matches_table(read_coherent().as_ref(), initial.mode, &modified, true);
    }

    let sampled = verified
        && sample_while_safe(&modified)
        && matches_table(read_coherent().as_ref(), initial.mode, &modified, true);
    let mut detail = if sampled {
        "Both target bytes verified throughout sampling.".to_string()
    } else if verified {
        "Target readback verified; sampling aborted.".to_string()
    } else {
        "The complete target word did not verify.".to_string()
    };

    let restored = compass_restore_response_probe(
        &mut read_coherent,
        &mut write_byte,
        &baseline,
        initial.mode,
    );
    if !restored {
        detail.push_str(" Exact restoration could not be verified.");
    }

    CompassProbeResult {
        write_verified: verified,
        sampling_completed: sampled,
        restored,
        detail,
        write_accepted,
    }
}

pub fn compass_restore_response_probe<R, W>(
    read_coherent: &mut R,
    write_byte: &mut W,
    baseline: &[u8],
    mode: u8,
) -> bool
where
    R: FnMut() -> Option<CompassProbeSnapshot>,
    W: FnMut(u16, u8, &[u8]) -> Option<bool>,
{
    let offset = usize::from(COMPASS_RESPONSE_PROBE_ADDRESS - COMPASS_TABLE_BASE_ADDRESS);
    let (intermediate, modified) = compass_response_tables(baseline);
    let mut current = read_coherent();
    if matches_table(current.as_ref(), mode, baseline, false) {
        return true;
    }
    if matches_table(current.as_ref(), mode, &modified, false) {
        let _ = write_byte(
            COMPASS_RESPONSE_PROBE_ADDRESS + 1,
            baseline[offset + 1],
            &modified,
        );
        current = read_coherent();
    }
    if !matches_table(current.as_ref(), mode, &intermediate, false) {
        return matches_table(current.as_ref(), mode, baseline, false);
    }
    let _ = write_byte(
        COMPASS_RESPONSE_PROBE_ADDRESS,
        baseline[offset],
        &intermediate,
    );
    matches_table(read_coherent().as_ref(), mode, baseline, false)
}

#[allow(clippy::too_many_arguments)]
pub fn evaluate_compass_verdict(
    is_recovery: bool,
    write_attempted: bool,
    write_accepted: bool,
    readback_verified: bool,
    mutation_persisted: bool,
    baseline_sampling_completed: bool,
    modified_sampling_completed: bool,
    restored_sampling_completed: bool,
    baseline_stage_consistent: bool,
    modified_stage_consistent: bool,
    restored_stage_consistent: bool,
    post_restoration_stage_changed: bool,
    exact_restoration: bool,
    baseline_rpm: Option<i32>,
    modified_cpu_rpms: &[i32],
) -> CompassFanDiagnosticVerdict {
    let mutation_attempted = !is_recovery && write_attempted;
    let write_outcome = if is_recovery {
        "recovery"
    } else if readback_verified {
        "readback-verified"
    } else if mutation_attempted {
        "attempted-unverified"
    } else {
        "not-attempted"
    };
    let rise_observed = readback_verified
        && mutation_persisted
        && modified_sampling_completed
        && baseline_rpm.is_some_and(|base| {
            modified_cpu_rpms.len() >= 2
                && modified_cpu_rpms[modified_cpu_rpms.len() - 1] >= base + 50
                && modified_cpu_rpms[modified_cpu_rpms.len() - 2] >= base + 50
        });
    CompassFanDiagnosticVerdict {
        write_outcome: write_outcome.into(),
        write_accepted,
        readback_verified,
        mutation_persisted,
        rpm_response: if rise_observed {
            "rise-observed"
        } else {
            "inconclusive"
        }
        .into(),
        sampling_completeness: CompassFanSamplingCompleteness {
            baseline_sampling_completed,
            modified_sampling_completed,
            restored_sampling_completed,
        },
        stage_consistency: CompassFanStageConsistency {
            baseline_stage_consistent,
            modified_stage_consistent,
            restored_stage_consistent,
            post_restoration_stage_changed,
        },
        exact_restoration,
    }
}

/// Executes the full bounded Compass Stage 9 response validation (or journal
/// recovery) strictly through [`CompassValidationTransport`].
pub fn execute_compass_validation<T: CompassValidationTransport>(
    transport: &mut T,
    recover_journal_bytes: Option<&[u8]>,
    observation_samples: usize,
) -> CompassValidationOutcome {
    let signature = transport.identity();
    let mut failures = Vec::new();
    let mut write_attempted = false;
    let mut write_accepted = false;
    let mut baseline_rpms = Vec::new();
    let mut modified_rpms = Vec::new();
    let mut restored_rpms = Vec::new();
    let mut baseline_completed = false;
    let mut restored_completed = false;
    let mut post_restore_stage_changed = false;

    let fail_outcome = |sig: FanReferenceIdentity, msg: String, fails: Vec<String>| {
        let is_rec = recover_journal_bytes.is_some();
        CompassValidationOutcome {
            signature: sig,
            verdict: CompassFanDiagnosticVerdict {
                write_outcome: if is_rec { "recovery" } else { "not-attempted" }.into(),
                write_accepted: false,
                readback_verified: false,
                mutation_persisted: false,
                rpm_response: "inconclusive".into(),
                sampling_completeness: CompassFanSamplingCompleteness {
                    baseline_sampling_completed: false,
                    modified_sampling_completed: false,
                    restored_sampling_completed: false,
                },
                stage_consistency: CompassFanStageConsistency {
                    baseline_stage_consistent: false,
                    modified_stage_consistent: false,
                    restored_stage_consistent: false,
                    post_restoration_stage_changed: false,
                },
                exact_restoration: false,
            },
            result: CompassProbeResult {
                write_verified: false,
                sampling_completed: false,
                restored: false,
                detail: msg,
                write_accepted: false,
            },
            baseline_rpm: None,
            modified_rpm: None,
            restored_rpm: None,
            failures: fails,
        }
    };

    if !matches_compass(&signature) {
        return fail_outcome(
            signature,
            "Requires Predator PHN16-71 with verified ZGRJ EC firmware (1.05).".into(),
            failures,
        );
    }
    if transport.other_controllers_running() {
        return fail_outcome(
            signature,
            "Another fan-control application is running.".into(),
            failures,
        );
    }
    if !transport.both_fans_read_back_auto() {
        return fail_outcome(
            signature,
            "Both fans must be in OEM Auto on AC with valid, cool telemetry.".into(),
            failures,
        );
    }
    if recover_journal_bytes.is_none() {
        let pre = transport.sample_telemetry();
        if let Err(err) = compass_check_sample_safety(&pre, "baseline") {
            failures.push(err);
            return fail_outcome(
                signature,
                "Both fans must be in OEM Auto on AC with valid, cool telemetry.".into(),
                failures,
            );
        }
    }

    let read_coherent = |t: &T, fails: &mut Vec<String>| -> Option<CompassProbeSnapshot> {
        let mode = t.read_power_profile_wmi();
        if mode != Some(COMPASS_PERFORMANCE_MODE) {
            fails.push(format!(
                "Performance mode did not verify (read {:?}).",
                mode
            ));
            return None;
        }
        let chip = t.read_chip_id();
        if chip != Some(COMPASS_CHIP_ID) {
            fails.push(format!(
                "Expected ITE 0x{COMPASS_CHIP_ID:04X} (read {chip:?})."
            ));
            return None;
        }
        let slot = t.read_xram_byte(COMPASS_FANM_ADDRESS);
        if slot != Some(COMPASS_PERFORMANCE_SLOT) {
            fails.push(format!(
                "Expected Performance FANM slot {COMPASS_PERFORMANCE_SLOT}, read {slot:?}."
            ));
            return None;
        }
        let stage_before = t.read_xram_byte(COMPASS_STAGE_ADDRESS)?;
        let first = t.read_xram_bytes(COMPASS_TABLE_BASE_ADDRESS, COMPASS_SNAPSHOT_SIZE_BYTES)?;
        let second = t.read_xram_bytes(COMPASS_TABLE_BASE_ADDRESS, COMPASS_SNAPSHOT_SIZE_BYTES)?;
        let stage_after = t.read_xram_byte(COMPASS_STAGE_ADDRESS)?;
        if first.len() != COMPASS_SNAPSHOT_SIZE_BYTES
            || first != second
            || stage_before != stage_after
        {
            fails.push(format!(
                "EC snapshot changed during read (CPU stage {stage_before} to {stage_after})."
            ));
            return None;
        }
        Some(CompassProbeSnapshot {
            mode: COMPASS_PERFORMANCE_MODE,
            cpu_stage: usize::from(stage_before),
            table: first,
        })
    };

    let result = if let Some(journal_raw) = recover_journal_bytes {
        match CompassRecoveryJournal::parse_and_validate(journal_raw, &signature) {
            Ok((journal, baseline)) => {
                let state =
                    std::cell::RefCell::new((&mut *transport, &mut failures, &mut write_attempted));
                let mut read_fn = || {
                    let mut st = state.borrow_mut();
                    let (t, fails, _) = &mut *st;
                    read_coherent(t, fails)
                };
                let mut write_fn = |addr: u16, val: u8, expected: &[u8]| {
                    let mut st = state.borrow_mut();
                    let (t, fails, attempted) = &mut *st;
                    let fresh = read_coherent(t, fails)?;
                    if fresh.table != expected
                        || t.other_controllers_running()
                        || !t.both_fans_read_back_auto()
                    {
                        return None;
                    }
                    **attempted = true;
                    Some(t.write_xram_byte(addr, val, COMPASS_CHIP_ID).is_ok())
                };
                let restored = if journal.response_probe {
                    compass_restore_response_probe(
                        &mut read_fn,
                        &mut write_fn,
                        &baseline,
                        COMPASS_PERFORMANCE_MODE,
                    )
                } else {
                    compass_restore(
                        &mut read_fn,
                        &mut write_fn,
                        &baseline,
                        COMPASS_PERFORMANCE_MODE,
                        journal.address,
                        journal.original,
                        journal.proposed,
                    )
                };
                CompassProbeResult {
                    write_verified: false,
                    sampling_completed: false,
                    restored,
                    detail: if restored {
                        "Factory table verified."
                    } else {
                        "Current table did not qualify for recovery or exact restoration did not verify."
                    }
                    .into(),
                    write_accepted: false,
                }
            }
            Err(err) => CompassProbeResult {
                write_verified: false,
                sampling_completed: false,
                restored: false,
                detail: err,
                write_accepted: false,
            },
        }
    } else {
        let Some(factory) = read_coherent(transport, &mut failures) else {
            return fail_outcome(
                signature,
                "Performance CPU stage 9 with the exact factory table is required.".into(),
                failures,
            );
        };
        if !compass_try_plan_response_probe(&factory.table, factory.mode, factory.cpu_stage) {
            return fail_outcome(
                signature,
                "Performance CPU stage 9 with the exact factory table is required.".into(),
                failures,
            );
        }
        let sample_count = observation_samples.max(RpmWindowSummary::STEADY_SAMPLES);
        let observe = |t: &mut T,
                       phase: &str,
                       expected: &[u8],
                       out_rpms: &mut Vec<i32>,
                       fails: &mut Vec<String>,
                       stage_shift: &mut bool| {
            for _ in 0..sample_count {
                if t.other_controllers_running() {
                    fails.push("Another fan-control application started during sampling.".into());
                    return false;
                }
                let current = read_coherent(t, fails);
                match current {
                    Some(snap)
                        if snap.cpu_stage == COMPASS_RESPONSE_PROBE_STAGE
                            && snap.table == expected => {}
                    Some(snap) => {
                        if phase == "restored" && snap.cpu_stage != COMPASS_RESPONSE_PROBE_STAGE {
                            *stage_shift = true;
                        }
                        fails.push(format!(
                            "{phase}: the expected mode, CPU stage, or table did not persist."
                        ));
                        return false;
                    }
                    None => return false,
                }
                if !t.both_fans_read_back_auto() {
                    fails.push("OEM Auto ownership changed while sampling.".into());
                    return false;
                }
                let sample = t.sample_telemetry();
                match compass_check_sample_safety(&sample, phase) {
                    Ok(rpm) => out_rpms.push(rpm),
                    Err(e) => {
                        fails.push(e);
                        return false;
                    }
                }
            }
            true
        };

        let mut ignored_shift = false;
        baseline_completed = observe(
            transport,
            "baseline",
            &factory.table,
            &mut baseline_rpms,
            &mut failures,
            &mut ignored_shift,
        );
        if !baseline_completed
            || !RpmWindowSummary::summarize(&baseline_rpms).is_some_and(RpmWindowSummary::is_stable)
        {
            return fail_outcome(
                signature,
                "CPU tachometer did not stabilize in the baseline window.".into(),
                failures,
            );
        }

        let high_target = (COMPASS_RESPONSE_PROBE_TARGET_RPM >> 8) as u8;
        let low_target = (COMPASS_RESPONSE_PROBE_TARGET_RPM & 0xFF) as u8;
        let state = std::cell::RefCell::new((
            &mut *transport,
            &mut failures,
            &mut write_attempted,
            &mut write_accepted,
            &mut modified_rpms,
            &mut ignored_shift,
        ));
        let tx = compass_run_response_probe(
            || {
                let mut st = state.borrow_mut();
                let (t, fails, _, _, _, _) = &mut *st;
                read_coherent(t, fails)
            },
            |addr, val, expected| {
                let mut st = state.borrow_mut();
                let (t, fails, attempted, accepted, _, _) = &mut *st;
                let starts_probe = addr == COMPASS_RESPONSE_PROBE_ADDRESS && val == high_target;
                let applying = starts_probe
                    || (addr == COMPASS_RESPONSE_PROBE_ADDRESS + 1 && val == low_target);
                if starts_probe {
                    let journal = CompassRecoveryJournal {
                        signature: signature.clone(),
                        mode: COMPASS_PERFORMANCE_MODE,
                        chip: COMPASS_CHIP_ID,
                        address: addr,
                        original: expected[usize::from(addr - COMPASS_TABLE_BASE_ADDRESS)],
                        proposed: val,
                        baseline_hex: encode_hex_upper(expected),
                        response_probe: true,
                    };
                    if let Err(err) = t.save_journal(&journal) {
                        fails.push(err);
                        return None;
                    }
                }
                let known_write = applying
                    || (addr == COMPASS_RESPONSE_PROBE_ADDRESS && val == 0x0E)
                    || (addr == COMPASS_RESPONSE_PROBE_ADDRESS + 1 && val == 0xD8)
                    || (addr == 0x0839 && val == 0x92);
                if !known_write || t.other_controllers_running() || !t.both_fans_read_back_auto() {
                    return None;
                }
                if applying {
                    let pre = t.sample_telemetry();
                    if let Err(err) = compass_check_sample_safety(&pre, "prewrite") {
                        fails.push(err);
                        return None;
                    }
                    if !t.both_fans_read_back_auto() {
                        return None;
                    }
                }
                let fresh = read_coherent(t, fails)?;
                if (applying && fresh.cpu_stage != COMPASS_RESPONSE_PROBE_STAGE)
                    || fresh.table != expected
                    || t.other_controllers_running()
                {
                    return None;
                }
                **attempted = true;
                let ok = t.write_xram_byte(addr, val, COMPASS_CHIP_ID).is_ok();
                if applying && ok {
                    **accepted = true;
                }
                Some(ok)
            },
            |expected| {
                let mut st = state.borrow_mut();
                let (t, fails, _, _, mod_rpms, shift) = &mut *st;
                observe(t, "modified", expected, mod_rpms, fails, shift)
            },
        );
        if tx.restored {
            restored_completed = observe(
                transport,
                "restored",
                &factory.table,
                &mut restored_rpms,
                &mut failures,
                &mut post_restore_stage_changed,
            );
        }
        tx
    };

    if result.restored || !write_attempted {
        transport.delete_journal();
    }

    let baseline_rpm = RpmWindowSummary::summarize(&baseline_rpms);
    let modified_rpm = RpmWindowSummary::summarize(&modified_rpms);
    let restored_rpm = RpmWindowSummary::summarize(&restored_rpms);
    let is_recovery = recover_journal_bytes.is_some();
    let mutation_attempted = !is_recovery && write_attempted;
    let write_outcome = if is_recovery {
        "recovery"
    } else if result.write_verified {
        "readback-verified"
    } else if mutation_attempted {
        "attempted-unverified"
    } else {
        "not-attempted"
    };
    let rpm_response = if result.sampling_completed
        && restored_completed
        && RpmWindowSummary::has_repeatable_rise(baseline_rpm, modified_rpm, restored_rpm)
    {
        "rise-observed"
    } else {
        "inconclusive"
    };

    CompassValidationOutcome {
        signature,
        verdict: CompassFanDiagnosticVerdict {
            write_outcome: write_outcome.into(),
            write_accepted,
            readback_verified: result.write_verified,
            mutation_persisted: result.sampling_completed,
            rpm_response: rpm_response.into(),
            sampling_completeness: CompassFanSamplingCompleteness {
                baseline_sampling_completed: baseline_completed,
                modified_sampling_completed: result.sampling_completed,
                restored_sampling_completed: restored_completed,
            },
            stage_consistency: CompassFanStageConsistency {
                baseline_stage_consistent: baseline_completed,
                modified_stage_consistent: result.sampling_completed,
                restored_stage_consistent: restored_completed,
                post_restoration_stage_changed: post_restore_stage_changed,
            },
            exact_restoration: result.restored,
        },
        result,
        baseline_rpm,
        modified_rpm,
        restored_rpm,
        failures,
    }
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
