//! Native EC fan table compilers, 1 Hz `NativeEcSimulator`, Direct EC Boost
//! controller, Compal PECM `FactoryBoostWriter`, and `ZgrjSoftwareFanController`.

use crate::cpu::adapter_power_limit::PhysicalMemoryByteAccess;
use crate::fans::quanta::{
    EXPECTED_ITE_CHIP_ID, NativeFanTableBinaryCodec, QUANTA_TABLE_BASE, QuantaFanSlotMapping,
    SNAPSHOT_SIZE_BYTES,
};
use crate::fans::references::{
    ClubmanFanReference, CompassFanReference, CompassFanStage, DiscoveryFanReference,
    FactoryFanReference, MacanFanReference, ZpcFanReference, ZpcFanTable,
};
use crate::fans::types::{
    DISABLED_TRIP_CELSIUS, FactoryFanTable, FanCurveProfile, FanReferenceIdentity,
    NativeEcStageConfig, round_away_from_zero,
};

/// Offline 1 Hz simulator of the verified ZBJ-KQ EC 1.08 `FanTempCtrl` (B1:91D5..9381)
/// state machine: 5-sample moving average, rise-before-fall precedence, coupled
/// CPU/GPU thresholds, and shared transition counter (`0xFF` = immediate).
#[derive(Debug, Clone)]
pub struct NativeEcSimulator {
    table132: [u8; SNAPSHOT_SIZE_BYTES],
    cpu_samples: [i32; 5],
    gpu_samples: [i32; 5],
    sample_count: usize,
    sample_index: usize,
    stage: usize,
    rise_counter: i32,
    fall_counter: i32,
}

impl NativeEcSimulator {
    pub fn new(table132: &[u8]) -> Result<Self, String> {
        if table132.len() != SNAPSHOT_SIZE_BYTES {
            return Err("Expected 132-byte EC fan table.".into());
        }
        let mut arr = [0u8; SNAPSHOT_SIZE_BYTES];
        arr.copy_from_slice(table132);
        Ok(Self {
            table132: arr,
            cpu_samples: [0; 5],
            gpu_samples: [0; 5],
            sample_count: 0,
            sample_index: 0,
            stage: 0,
            rise_counter: 0,
            fall_counter: 0,
        })
    }

    pub const fn stage(&self) -> usize {
        self.stage
    }

    pub fn reset(&mut self, initial_stage: usize) {
        self.stage = initial_stage.min(11);
        self.rise_counter = 0;
        self.fall_counter = 0;
        self.sample_count = 0;
        self.sample_index = 0;
        self.cpu_samples = [0; 5];
        self.gpu_samples = [0; 5];
    }

    /// Advances the EC state machine by one 1 Hz tick.
    pub fn step(&mut self, cpu_temp_c: i32, gpu_temp_c: i32) -> (usize, i32, i32) {
        let off = self.stage * 11;
        let counter = self.table132[off + 1];
        let cpu_rise = self.table132[off + 2] as i32;
        let cpu_fall = self.table132[off + 3] as i32;
        let gpu_rise = self.table132[off + 4] as i32;
        let gpu_fall = self.table132[off + 5] as i32;
        let filter = self.table132[off + 10] == 1;

        let (eval_cpu, eval_gpu) = if filter {
            self.cpu_samples[self.sample_index] = cpu_temp_c;
            self.gpu_samples[self.sample_index] = gpu_temp_c;
            self.sample_index = (self.sample_index + 1) % 5;
            if self.sample_count < 5 {
                self.sample_count += 1;
            }
            let sum_cpu: i32 = self.cpu_samples[..self.sample_count].iter().sum();
            let sum_gpu: i32 = self.gpu_samples[..self.sample_count].iter().sum();
            (
                sum_cpu / self.sample_count as i32,
                sum_gpu / self.sample_count as i32,
            )
        } else {
            self.sample_count = 0;
            self.sample_index = 0;
            self.cpu_samples = [0; 5];
            self.gpu_samples = [0; 5];
            (cpu_temp_c, gpu_temp_c)
        };

        // B1:91D5..9381 evaluates rising BEFORE falling.
        let want_rise = self.stage < 11 && (eval_cpu >= cpu_rise || eval_gpu >= gpu_rise);
        if want_rise {
            self.fall_counter = 0;
            self.rise_counter += 1;
            if counter == 0xFF || self.rise_counter >= counter as i32 {
                self.stage = (self.stage + 1).min(11);
                self.rise_counter = 0;
            }
        } else {
            self.rise_counter = 0;
            let want_fall = self.stage > 0 && eval_cpu <= cpu_fall && eval_gpu <= gpu_fall;
            if want_fall {
                self.fall_counter += 1;
                if counter == 0xFF || self.fall_counter >= counter as i32 {
                    self.stage = self.stage.saturating_sub(1);
                    self.fall_counter = 0;
                }
            } else {
                self.fall_counter = 0;
            }
        }

        let fo = self.stage * 11;
        let cpu_rpm = u16::from_be_bytes([self.table132[fo + 6], self.table132[fo + 7]]) as i32;
        let gpu_rpm = u16::from_be_bytes([self.table132[fo + 8], self.table132[fo + 9]]) as i32;
        (self.stage, cpu_rpm, gpu_rpm)
    }
}

/// Compiler & safety validator for PHN16S-71 / Macan 12x11 coupled tables (`NativeEcFanTableController.cs`).
#[derive(Debug, Default)]
pub struct NativeEcFanTableController;

impl NativeEcFanTableController {
    pub const STAGE_COUNT: usize = 12;
    pub const RECORD_SIZE: usize = 11;
    pub const TABLE_SIZE_BYTES: usize = Self::STAGE_COUNT * Self::RECORD_SIZE;
    pub const WRITABLE_STAGE_COUNT: usize = 11;
    pub const WRITABLE_STAGE_BYTES: usize = Self::WRITABLE_STAGE_COUNT * Self::RECORD_SIZE;
    pub const TERMINAL_RPM_CEILING_OFFSET: usize = (Self::STAGE_COUNT - 1) * Self::RECORD_SIZE + 6;
    pub const MIN_SAFE_CUSTOM_CEILING_RPM: i32 = 0;

    pub fn encode_factory_table(factory: &FactoryFanTable) -> Vec<u8> {
        NativeFanTableBinaryCodec::encode_stages(
            &factory.stages,
            Self::STAGE_COUNT,
            Self::RECORD_SIZE,
            Self::TABLE_SIZE_BYTES,
            true,
        )
    }

    /// Builds a Software-hybrid absolute-RPM baseline (stages 0..10 target 0 RPM; Stage 11 preserved).
    pub fn build_absolute_hybrid_baseline(factory: &FactoryFanTable) -> Vec<u8> {
        let mut table = Self::encode_factory_table(factory);
        for stage in 0..Self::WRITABLE_STAGE_COUNT {
            let off = stage * Self::RECORD_SIZE;
            table[off + 6..off + 10].fill(0);
        }
        table
    }

    pub fn matches_terminal_structure(live: &[u8], reference: &[u8]) -> bool {
        live.len() == Self::TABLE_SIZE_BYTES
            && reference.len() == Self::TABLE_SIZE_BYTES
            && live[Self::WRITABLE_STAGE_BYTES..Self::TERMINAL_RPM_CEILING_OFFSET]
                == reference[Self::WRITABLE_STAGE_BYTES..Self::TERMINAL_RPM_CEILING_OFFSET]
            && live[Self::TABLE_SIZE_BYTES - 1] == reference[Self::TABLE_SIZE_BYTES - 1]
    }

    /// Encodes Stages 0..10 with optional live-validated Stage 11 Custom RPM ceilings (0..factory max).
    pub fn try_encode_native_stages(
        stages: &[NativeEcStageConfig],
        factory: &FactoryFanTable,
        custom_cpu_ceiling_rpm: Option<i32>,
        custom_gpu_ceiling_rpm: Option<i32>,
    ) -> Result<Vec<u8>, String> {
        if stages.is_empty() || stages.len() > Self::WRITABLE_STAGE_COUNT {
            return Err(format!(
                "Firmware fan table must contain between 1 and {} stages.",
                Self::WRITABLE_STAGE_COUNT
            ));
        }
        if factory.stages.len() != Self::STAGE_COUNT {
            return Err("Verified factory fan reference table is unavailable.".into());
        }

        let mut table132 = Self::encode_factory_table(factory);
        let max_cpu = factory.max_cpu_rpm();
        let max_gpu = factory.max_gpu_rpm();

        if let Some(cpu_ceil) = custom_cpu_ceiling_rpm {
            if !(Self::MIN_SAFE_CUSTOM_CEILING_RPM..=max_cpu).contains(&cpu_ceil) {
                return Err(format!(
                    "Custom CPU ceiling ({cpu_ceil} RPM) must be within 0–{max_cpu} RPM."
                ));
            }
            table132[Self::TERMINAL_RPM_CEILING_OFFSET..Self::TERMINAL_RPM_CEILING_OFFSET + 2]
                .copy_from_slice(&(cpu_ceil as u16).to_be_bytes());
        }
        if let Some(gpu_ceil) = custom_gpu_ceiling_rpm {
            if !(Self::MIN_SAFE_CUSTOM_CEILING_RPM..=max_gpu).contains(&gpu_ceil) {
                return Err(format!(
                    "Custom GPU ceiling ({gpu_ceil} RPM) must be within 0–{max_gpu} RPM."
                ));
            }
            table132[Self::TERMINAL_RPM_CEILING_OFFSET + 2..Self::TERMINAL_RPM_CEILING_OFFSET + 4]
                .copy_from_slice(&(gpu_ceil as u16).to_be_bytes());
        }

        let eff_cpu_ceil = custom_cpu_ceiling_rpm.unwrap_or(max_cpu);
        let eff_gpu_ceil = custom_gpu_ceiling_rpm.unwrap_or(max_gpu);
        let mut trailing_disabled = false;
        let (mut last_cpu, mut last_gpu) = (0, 0);

        for stage in 0..Self::WRITABLE_STAGE_COUNT {
            let s = if stage < stages.len() {
                &stages[stage]
            } else {
                &stages[stages.len() - 1]
            };
            if !(0..=DISABLED_TRIP_CELSIUS).contains(&s.cpu_rise_c)
                || !(0..=DISABLED_TRIP_CELSIUS).contains(&s.cpu_fall_c)
                || !(0..=DISABLED_TRIP_CELSIUS).contains(&s.gpu_rise_c)
                || !(0..=DISABLED_TRIP_CELSIUS).contains(&s.gpu_fall_c)
            {
                return Err(format!(
                    "Stage {stage} temperature threshold outside 0–127°C."
                ));
            }
            if !(0..=eff_cpu_ceil).contains(&s.cpu_target_rpm)
                || !(0..=eff_gpu_ceil).contains(&s.gpu_target_rpm)
            {
                return Err(format!(
                    "Stage {stage} RPM target ({}/{}) outside 0–{eff_cpu_ceil}/{eff_gpu_ceil}.",
                    s.cpu_target_rpm, s.gpu_target_rpm
                ));
            }
            if !(1..=0xFF).contains(&s.transition_counter) {
                return Err(format!("Stage {stage} transition counter outside 1–255."));
            }
            let (mut cpu_rise, mut gpu_rise, mut cpu_rpm, mut gpu_rpm) = (
                s.cpu_rise_c,
                s.gpu_rise_c,
                s.cpu_target_rpm,
                s.gpu_target_rpm,
            );
            if trailing_disabled {
                cpu_rise = DISABLED_TRIP_CELSIUS;
                gpu_rise = DISABLED_TRIP_CELSIUS;
                cpu_rpm = cpu_rpm.max(last_cpu).clamp(0, max_cpu);
                gpu_rpm = gpu_rpm.max(last_gpu).clamp(0, max_gpu);
            } else {
                last_cpu = last_cpu.max(cpu_rpm);
                last_gpu = last_gpu.max(gpu_rpm);
                if cpu_rise >= DISABLED_TRIP_CELSIUS && gpu_rise >= DISABLED_TRIP_CELSIUS {
                    trailing_disabled = true;
                }
            }
            let p = stage * Self::RECORD_SIZE;
            table132[p] = stage as u8;
            table132[p + 1] = s.transition_counter as u8;
            table132[p + 2] = cpu_rise as u8;
            table132[p + 3] = s.cpu_fall_c as u8;
            table132[p + 4] = gpu_rise as u8;
            table132[p + 5] = s.gpu_fall_c as u8;
            table132[p + 6..p + 8].copy_from_slice(&(cpu_rpm as u16).to_be_bytes());
            table132[p + 8..p + 10].copy_from_slice(&(gpu_rpm as u16).to_be_bytes());
            table132[p + 10] = u8::from(s.filter_enabled);
        }

        FactoryFanReference::try_decode_live_xram_table(
            &table132,
            factory.wmi_mode,
            factory.variant_bit,
            true,
        )?;
        Ok(table132)
    }

    /// Safe multi-byte write plan: raise ceiling before raising normal targets;
    /// lower normal targets before reducing ceiling.
    pub fn build_ordered_write_plan(
        before: &[u8],
        desired: &[u8],
    ) -> Result<Vec<(u16, u8)>, String> {
        if before.len() != Self::TABLE_SIZE_BYTES || desired.len() != Self::TABLE_SIZE_BYTES {
            return Err("Expected 132-byte tables.".into());
        }
        let mut writes = Vec::new();
        append_ceiling_word(
            &mut writes,
            before,
            desired,
            Self::TERMINAL_RPM_CEILING_OFFSET,
            true,
        );
        append_ceiling_word(
            &mut writes,
            before,
            desired,
            Self::TERMINAL_RPM_CEILING_OFFSET + 2,
            true,
        );
        for i in 0..Self::WRITABLE_STAGE_BYTES {
            if before[i] != desired[i] {
                writes.push((QUANTA_TABLE_BASE + i as u16, desired[i]));
            }
        }
        append_ceiling_word(
            &mut writes,
            before,
            desired,
            Self::TERMINAL_RPM_CEILING_OFFSET,
            false,
        );
        append_ceiling_word(
            &mut writes,
            before,
            desired,
            Self::TERMINAL_RPM_CEILING_OFFSET + 2,
            false,
        );
        Ok(writes)
    }

    /// Macan bounded single-stage +300 RPM probe (`NativeEcFanTableController.Macan.cs`).
    pub fn try_compile_macan_probe(factory: &FactoryFanTable, stage: usize) -> Option<Vec<u8>> {
        if stage < 1 || stage >= factory.last_normal_stage_index() {
            return None;
        }
        let original = factory.stages[stage].cpu_target_rpm;
        let target = (original + 300).min(factory.stages[stage + 1].cpu_target_rpm);
        if original <= 0 || target - original < 150 {
            return None;
        }
        let mut stages = FanCurveProfile::default_native_stages(factory);
        stages[stage].cpu_target_rpm = target;
        Self::try_encode_native_stages(&stages, factory, None, None).ok()
    }
}

fn append_ceiling_word(
    writes: &mut Vec<(u16, u8)>,
    before: &[u8],
    desired: &[u8],
    offset: usize,
    raising: bool,
) {
    let orig = u16::from_be_bytes([before[offset], before[offset + 1]]);
    let target = u16::from_be_bytes([desired[offset], desired[offset + 1]]);
    if orig == target || (target > orig) != raising {
        return;
    }
    let inter_hi_first = u16::from_be_bytes([desired[offset], before[offset + 1]]);
    let (first, second) = if inter_hi_first <= orig.max(target) {
        (offset, offset + 1)
    } else {
        (offset + 1, offset)
    };
    if before[first] != desired[first] {
        writes.push((QUANTA_TABLE_BASE + first as u16, desired[first]));
    }
    if before[second] != desired[second] {
        writes.push((QUANTA_TABLE_BASE + second as u16, desired[second]));
    }
}

/// Compiler & safe write planner for PHN16-71 ZGRJ 11x10 tables (`CompassFanTableCompiler.cs`).
#[derive(Debug, Default)]
pub struct CompassFanTableCompiler;

impl CompassFanTableCompiler {
    pub fn compile(stages: &[CompassFanStage]) -> Result<Vec<u8>, String> {
        if stages.len() != CompassFanReference::STAGE_COUNT {
            return Err("Expected eleven ZGRJ stages.".into());
        }
        let mut out = vec![0u8; CompassFanReference::TABLE_SIZE_BYTES];
        for (i, s) in stages.iter().enumerate() {
            if s.index != i
                || !(0..=255).contains(&s.transition_counter)
                || !(0..=127).contains(&s.cpu_rise)
                || !(0..=127).contains(&s.cpu_fall)
                || !(0..=127).contains(&s.gpu_rise)
                || !(0..=127).contains(&s.gpu_fall)
                || (s.cpu_rise < 127 && s.cpu_fall > s.cpu_rise)
                || (s.gpu_rise < 127 && s.gpu_fall > s.gpu_rise)
                || !(0..=CompassFanReference::MAX_DEFENSIBLE_CPU_RPM).contains(&s.cpu_target_rpm)
                || !(0..=CompassFanReference::MAX_DEFENSIBLE_GPU_RPM).contains(&s.gpu_target_rpm)
            {
                return Err(format!("Invalid ZGRJ stage {i}."));
            }
            let row = &mut out[i * 10..(i + 1) * 10];
            row[0] = s.index as u8;
            row[1] = s.transition_counter as u8;
            row[2] = s.cpu_rise as u8;
            row[3] = s.cpu_fall as u8;
            row[4] = s.gpu_rise as u8;
            row[5] = s.gpu_fall as u8;
            row[6..8].copy_from_slice(&(s.cpu_target_rpm as u16).to_be_bytes());
            row[8..10].copy_from_slice(&(s.gpu_target_rpm as u16).to_be_bytes());
        }
        Ok(out)
    }

    pub fn compile_from_native_stages(stages: &[NativeEcStageConfig]) -> Result<Vec<u8>, String> {
        if stages.len() != CompassFanReference::STAGE_COUNT {
            return Err("ZGRJ firmware fan table requires 11 stages (0..10).".into());
        }
        let mut mapped = Vec::with_capacity(CompassFanReference::STAGE_COUNT);
        for (i, s) in stages.iter().enumerate() {
            if !(1..=255).contains(&s.transition_counter) {
                return Err(format!(
                    "Stage {i} transition delay counter ({}) is outside 1–255.",
                    s.transition_counter
                ));
            }
            mapped.push(CompassFanStage {
                index: i,
                transition_counter: s.transition_counter,
                cpu_rise: s.cpu_rise_c,
                cpu_fall: s.cpu_fall_c,
                gpu_rise: s.gpu_rise_c,
                gpu_fall: s.gpu_fall_c,
                cpu_target_rpm: s.cpu_target_rpm,
                gpu_target_rpm: s.gpu_target_rpm,
            });
        }
        Self::compile(&mapped)
    }

    /// Inactive stages updated before active CPU stage; high-byte-first raising, low-byte-first lowering.
    pub fn build_safe_write_order(
        current: &[u8],
        target: &[u8],
        stage_count: usize,
        active_cpu_stage: Option<usize>,
    ) -> Result<Vec<(u16, u8)>, String> {
        if !matches!(stage_count, 11 | 12)
            || current.len() != stage_count * 10
            || target.len() != current.len()
        {
            return Err("Invalid ten-byte native fan record span.".into());
        }
        let mut writes = Vec::new();
        for stage in 0..stage_count {
            if Some(stage) != active_cpu_stage {
                append_10byte_stage_writes(&mut writes, stage, current, target);
            }
        }
        if let Some(active) = active_cpu_stage
            && active < stage_count
        {
            append_10byte_stage_writes(&mut writes, active, current, target);
        }
        Ok(writes)
    }

    pub fn apply_to_snapshot(baseline132: &[u8], table110: &[u8]) -> Result<Vec<u8>, String> {
        if baseline132.len() != SNAPSHOT_SIZE_BYTES
            || table110.len() != CompassFanReference::TABLE_SIZE_BYTES
        {
            return Err("Expected 132-byte snapshot and 110-byte ZGRJ table.".into());
        }
        let mut out = baseline132.to_vec();
        out[..CompassFanReference::TABLE_SIZE_BYTES].copy_from_slice(table110);
        Ok(out)
    }
}

fn append_10byte_stage_writes(writes: &mut Vec<(u16, u8)>, stage: usize, cur: &[u8], tgt: &[u8]) {
    let off = stage * 10;
    let base = QUANTA_TABLE_BASE + off as u16;
    for field in 0..=5 {
        if cur[off + field] != tgt[off + field] {
            writes.push((base + field as u16, tgt[off + field]));
        }
    }
    for word_off in [6usize, 8usize] {
        let old_w = u16::from_be_bytes([cur[off + word_off], cur[off + word_off + 1]]);
        let new_w = u16::from_be_bytes([tgt[off + word_off], tgt[off + word_off + 1]]);
        if old_w == new_w {
            continue;
        }
        let (first, second) = if new_w >= old_w { (0, 1) } else { (1, 0) };
        if cur[off + word_off + first] != tgt[off + word_off + first] {
            writes.push((
                base + (word_off + first) as u16,
                tgt[off + word_off + first],
            ));
        }
        if cur[off + word_off + second] != tgt[off + word_off + second] {
            writes.push((
                base + (word_off + second) as u16,
                tgt[off + word_off + second],
            ));
        }
    }
}

/// Offline 11x11 compiler for ZPC/ZPD (`ZpcFanTableCompiler.cs`).
/// Preserves Stage 10 terminal ceiling verbatim and shifts nonzero lead-ins into feedback.
#[derive(Debug, Default)]
pub struct ZpcFanTableCompiler;

impl ZpcFanTableCompiler {
    pub const WRITABLE_STAGE_COUNT: usize = ZpcFanReference::STAGE_COUNT - 1;

    pub fn encode_table(table: &ZpcFanTable, pad_to_132: bool) -> Vec<u8> {
        let out_len = if pad_to_132 {
            SNAPSHOT_SIZE_BYTES
        } else {
            ZpcFanReference::TABLE_SIZE_BYTES
        };
        NativeFanTableBinaryCodec::encode_stages(
            &table.stages,
            ZpcFanReference::STAGE_COUNT,
            ZpcFanReference::RECORD_SIZE,
            out_len,
            true,
        )
    }

    /// Encodes uniform Software targets (`ZpcFanTableCompiler.BuildSoftwareTargets`).
    /// Stage 0 keeps its factory stop targets and the terminal record stays intact.
    pub fn build_software_targets(
        reference: &ZpcFanTable,
        cpu_rpm: i32,
        gpu_rpm: i32,
    ) -> Result<Vec<u8>, String> {
        if reference.stages.len() != ZpcFanReference::STAGE_COUNT {
            return Err("Baseline ZPC table must contain 11 stages.".into());
        }
        let size = ZpcFanReference::RECORD_SIZE;
        let mut table = Self::encode_table(reference, true);
        table[2] = 0;
        table[4] = 0;
        table[size + 3] = 0;
        table[size + 5] = 0;
        let cpu = (cpu_rpm.clamp(0, reference.cpu_custom_ceiling_rpm().max(0)) as u16)
            .to_be_bytes();
        let gpu = (gpu_rpm.clamp(0, reference.gpu_custom_ceiling_rpm().max(0)) as u16)
            .to_be_bytes();
        for stage in 1..Self::WRITABLE_STAGE_COUNT {
            let off = stage * size;
            table[off + 6..off + 8].copy_from_slice(&cpu);
            table[off + 8..off + 10].copy_from_slice(&gpu);
        }
        Self::validate_compiled(&table, reference)?;
        Ok(table)
    }

    pub fn try_compile_stages(
        stages: &[NativeEcStageConfig],
        baseline: &ZpcFanTable,
        pad_to_132: bool,
    ) -> Result<Vec<u8>, String> {
        if baseline.stages.len() != ZpcFanReference::STAGE_COUNT {
            return Err("Baseline ZPC table must contain 11 stages.".into());
        }
        if stages.is_empty() || stages.len() > Self::WRITABLE_STAGE_COUNT {
            return Err("ZPC table must contain between 1 and 10 editable stages (0..9).".into());
        }
        let mut buf = Self::encode_table(baseline, pad_to_132);
        let max_cpu = baseline.cpu_custom_ceiling_rpm();
        let max_gpu = baseline.gpu_custom_ceiling_rpm();
        for stage in 0..Self::WRITABLE_STAGE_COUNT {
            let s = if stage < stages.len() {
                &stages[stage]
            } else {
                &stages[stages.len() - 1]
            };
            if !(0..=127).contains(&s.cpu_rise_c)
                || !(0..=127).contains(&s.cpu_fall_c)
                || !(0..=127).contains(&s.gpu_rise_c)
                || !(0..=127).contains(&s.gpu_fall_c)
            {
                return Err(format!("Stage {stage} temp outside 0..127°C."));
            }
            if !(0..=max_cpu).contains(&s.cpu_target_rpm)
                || !(0..=max_gpu).contains(&s.gpu_target_rpm)
            {
                return Err(format!(
                    "Stage {stage} RPM exceeds ceiling {max_cpu}/{max_gpu}."
                ));
            }
            if !(1..=255).contains(&s.transition_counter) {
                return Err(format!("Stage {stage} counter outside 1..255."));
            }
            let p = stage * 11;
            buf[p] = stage as u8;
            buf[p + 1] = s.transition_counter as u8;
            buf[p + 2] = s.cpu_rise_c as u8;
            buf[p + 3] = s.cpu_fall_c as u8;
            buf[p + 4] = s.gpu_rise_c as u8;
            buf[p + 5] = s.gpu_fall_c as u8;
            buf[p + 6..p + 8].copy_from_slice(&(s.cpu_target_rpm as u16).to_be_bytes());
            buf[p + 8..p + 10].copy_from_slice(&(s.gpu_target_rpm as u16).to_be_bytes());
            buf[p + 10] = u8::from(s.filter_enabled);
        }

        Self::validate_compiled(&buf, baseline)?;
        Self::move_lead_ins_into_feedback(&mut buf)?;
        Self::validate_compiled(&buf, baseline)?;
        Ok(buf)
    }

    fn move_lead_ins_into_feedback(table: &mut [u8]) -> Result<(), String> {
        let cpu_moves = u16::from_be_bytes([table[6], table[7]]) != 0;
        let gpu_moves = u16::from_be_bytes([table[8], table[9]]) != 0;
        if !cpu_moves && !gpu_moves {
            return Ok(());
        }
        if cpu_moves {
            shift_lead_in_channel(table, 2, 6, "CPU")?;
        }
        if gpu_moves {
            shift_lead_in_channel(table, 4, 8, "GPU")?;
        }
        if cpu_moves && gpu_moves {
            for stage in (1..Self::WRITABLE_STAGE_COUNT).rev() {
                let to = stage * 11;
                let from = to - 11;
                table[to + 1] = table[from + 1];
                table[to + 10] = table[from + 10];
            }
        }
        Ok(())
    }

    pub fn validate_compiled(table_bytes: &[u8], baseline: &ZpcFanTable) -> Result<(), String> {
        let decoded = ZpcFanReference::decode_table(table_bytes)?;
        if decoded.stages[Self::WRITABLE_STAGE_COUNT] != baseline.stages[Self::WRITABLE_STAGE_COUNT]
        {
            return Err("Terminal Stage 10 Custom boost ceiling record was modified.".into());
        }
        let max_cpu = baseline.cpu_custom_ceiling_rpm();
        let max_gpu = baseline.gpu_custom_ceiling_rpm();
        let (mut prev_cpu_rise, mut prev_gpu_rise) = (0, 0);
        for (i, s) in decoded
            .stages
            .iter()
            .enumerate()
            .take(Self::WRITABLE_STAGE_COUNT)
        {
            if !(1..=255).contains(&s.transition_counter_raw) {
                return Err(format!("Stage {i} transition counter outside 1..255."));
            }
            if s.cpu_target_rpm > max_cpu || s.gpu_target_rpm > max_gpu {
                return Err(format!("Stage {i} RPM exceeds terminal ceiling."));
            }
            if s.cpu_rise_c < prev_cpu_rise || s.gpu_rise_c < prev_gpu_rise {
                return Err(format!(
                    "Stage {i} rising temperature ordering inconsistent."
                ));
            }
            if i > 0 {
                if prev_cpu_rise < 127 && s.cpu_fall_c < 127 && s.cpu_fall_c > prev_cpu_rise {
                    return Err(format!("Stage {i} CPU fall exceeds entering rise."));
                }
                if prev_gpu_rise < 127 && s.gpu_fall_c < 127 && s.gpu_fall_c > prev_gpu_rise {
                    return Err(format!("Stage {i} GPU fall exceeds entering rise."));
                }
            }
            prev_cpu_rise = s.cpu_rise_c;
            prev_gpu_rise = s.gpu_rise_c;
        }
        Ok(())
    }
}

fn shift_lead_in_channel(
    table: &mut [u8],
    threshold: usize,
    rpm: usize,
    fan: &str,
) -> Result<(), String> {
    let last_normal = ZpcFanTableCompiler::WRITABLE_STAGE_COUNT - 1;
    if table[(last_normal - 1) * 11 + threshold] != 127 {
        return Err(format!(
            "{fan} lead-in needs one feedback stage. Disable the final normal transition to make room."
        ));
    }
    for stage in (1..=last_normal).rev() {
        let to = stage * 11;
        let from = to - 11;
        table[to + threshold] = table[from + threshold];
        table[to + threshold + 1] = table[from + threshold + 1];
        table[to + rpm] = table[from + rpm];
        table[to + rpm + 1] = table[from + rpm + 1];
    }
    table[threshold] = 0;
    table[11 + threshold + 1] = 0;
    table[last_normal * 11 + threshold] = 127;
    table[rpm] = 0;
    table[rpm + 1] = 0;
    Ok(())
}

/// Abstract EC XRAM transport for unit-testing native controllers and adapters.
pub trait EcXramTransport {
    fn chip_id(&self) -> Option<u16>;
    fn read_xram_byte(&self, addr: u16) -> Option<u8>;
    fn read_xram_bytes(&self, addr: u16, len: usize) -> Option<Vec<u8>>;
    fn write_xram_byte(&mut self, addr: u16, value: u8) -> bool;
}

/// WMI handoff trait for `DirectEcFanBoostController` (`IDirectEcFanBoostWmiAdapter`).
pub trait DirectEcBoostWmiAdapter {
    fn ensure_custom_fan_behavior(&mut self) -> bool;
    fn last_custom_speeds(&self) -> Option<(u8, u8)>;
    fn note_direct_fan_speeds(&mut self, cpu: u8, gpu: u8);
    fn invalidate_fan_targets(&mut self);
    fn system_identity(&self) -> FanReferenceIdentity;
}

/// Direct EC Boost hot-path controller (`DirectEcFanBoostController.cs`).
#[derive(Debug)]
pub struct DirectEcFanBoostController {
    eram_base: u64,
    uses_cached_custom_registers: bool,
}

impl DirectEcFanBoostController {
    pub const CPU_BOOST_OFFSET: u64 = 0x49;
    pub const GPU_BOOST_OFFSET: u64 = 0x4A;
    pub const CUSTOM_FLAGS_OFFSET: u64 = 0x64;
    pub const CUSTOM_OWNERSHIP_MASK: u8 = 0x30;
    pub const FAN_MODE_MIRROR_OFFSET: u64 = 0x5F0;
    pub const CACHED_CPU_BOOST_OFFSET: u64 = 0x5F1;
    pub const CACHED_GPU_BOOST_OFFSET: u64 = 0x5F2;
    pub const FAN_MODE_MIRROR_AUTO: u8 = 0x05;
    pub const FAN_MODE_MIRROR_CUSTOM: u8 = 0x0F;
    pub const FAN_MODE_MIRROR_MAX: u8 = 0x0A;

    pub const fn new(eram_base: u64, uses_cached_custom_registers: bool) -> Self {
        Self {
            eram_base,
            uses_cached_custom_registers,
        }
    }

    pub fn set_fan_speeds(
        &self,
        memory: &mut dyn PhysicalMemoryByteAccess,
        wmi: &mut dyn DirectEcBoostWmiAdapter,
        cpu_percent: u8,
        gpu_percent: u8,
    ) -> bool {
        let cpu = cpu_percent.min(100);
        let gpu = gpu_percent.min(100);
        let ok = if self.uses_cached_custom_registers {
            self.set_cached_speeds(memory, wmi, cpu, gpu)
        } else {
            self.set_zbj_speeds(memory, wmi, cpu, gpu)
        };
        if !ok {
            wmi.invalidate_fan_targets();
        }
        ok
    }

    fn set_zbj_speeds(
        &self,
        memory: &mut dyn PhysicalMemoryByteAccess,
        wmi: &mut dyn DirectEcBoostWmiAdapter,
        cpu: u8,
        gpu: u8,
    ) -> bool {
        let mut last = wmi.last_custom_speeds();
        let mut entered = last.is_some() || wmi.ensure_custom_fan_behavior();
        let mut flags = memory.read_physical_byte(self.eram_base + Self::CUSTOM_FLAGS_OFFSET);
        if entered
            && flags
                .is_some_and(|f| (f & Self::CUSTOM_OWNERSHIP_MASK) != Self::CUSTOM_OWNERSHIP_MASK)
            && last.is_some()
        {
            wmi.invalidate_fan_targets();
            last = None;
            entered = wmi.ensure_custom_fan_behavior();
            flags = memory.read_physical_byte(self.eram_base + Self::CUSTOM_FLAGS_OFFSET);
        }
        if !entered
            || !flags
                .is_some_and(|f| (f & Self::CUSTOM_OWNERSHIP_MASK) == Self::CUSTOM_OWNERSHIP_MASK)
        {
            return false;
        }
        if last == Some((cpu, gpu)) {
            return true;
        }
        let write_cpu = last.is_none_or(|(lc, _)| lc != cpu);
        let write_gpu = last.is_none_or(|(_, lg)| lg != gpu);
        self.write_and_verify_boost_bytes(memory, wmi, cpu, gpu, write_cpu, write_gpu)
    }

    fn set_cached_speeds(
        &self,
        memory: &mut dyn PhysicalMemoryByteAccess,
        wmi: &mut dyn DirectEcBoostWmiAdapter,
        cpu: u8,
        gpu: u8,
    ) -> bool {
        let Some((last_cpu, last_gpu)) = wmi.last_custom_speeds() else {
            return self.activate_cached_custom(memory, wmi, cpu, gpu, None);
        };
        let Some((is_custom, mirror)) = self.read_custom_ownership(memory) else {
            return false;
        };
        if !is_custom {
            wmi.invalidate_fan_targets();
            return self.activate_cached_custom(memory, wmi, cpu, gpu, Some(mirror));
        }
        if last_cpu == cpu && last_gpu == gpu {
            return true;
        }
        self.write_cached_and_applied(memory, wmi, cpu, gpu, last_cpu != cpu, last_gpu != gpu)
    }

    fn activate_cached_custom(
        &self,
        memory: &mut dyn PhysicalMemoryByteAccess,
        wmi: &mut dyn DirectEcBoostWmiAdapter,
        cpu: u8,
        gpu: u8,
        known_mirror: Option<u8>,
    ) -> bool {
        let Some(mirror) = known_mirror
            .or_else(|| memory.read_physical_byte(self.eram_base + Self::FAN_MODE_MIRROR_OFFSET))
        else {
            return false;
        };
        let staged = mirror == Self::FAN_MODE_MIRROR_AUTO
            && memory.write_physical_byte(self.eram_base + Self::CACHED_CPU_BOOST_OFFSET, cpu)
            && memory.write_physical_byte(self.eram_base + Self::CACHED_GPU_BOOST_OFFSET, gpu);
        if !wmi.ensure_custom_fan_behavior() {
            return false;
        }
        if !matches!(self.read_custom_ownership(memory), Some((true, _))) {
            return false;
        }
        if staged
            && memory.read_physical_byte(self.eram_base + Self::CPU_BOOST_OFFSET) == Some(cpu)
            && memory.read_physical_byte(self.eram_base + Self::GPU_BOOST_OFFSET) == Some(gpu)
        {
            wmi.note_direct_fan_speeds(cpu, gpu);
            return true;
        }
        self.write_cached_and_applied(memory, wmi, cpu, gpu, true, true)
    }

    fn write_cached_and_applied(
        &self,
        memory: &mut dyn PhysicalMemoryByteAccess,
        wmi: &mut dyn DirectEcBoostWmiAdapter,
        cpu: u8,
        gpu: u8,
        write_cpu: bool,
        write_gpu: bool,
    ) -> bool {
        if write_cpu
            && !memory.write_physical_byte(self.eram_base + Self::CACHED_CPU_BOOST_OFFSET, cpu)
        {
            return false;
        }
        if write_gpu
            && !memory.write_physical_byte(self.eram_base + Self::CACHED_GPU_BOOST_OFFSET, gpu)
        {
            return false;
        }
        self.write_and_verify_boost_bytes(memory, wmi, cpu, gpu, write_cpu, write_gpu)
    }

    fn write_and_verify_boost_bytes(
        &self,
        memory: &mut dyn PhysicalMemoryByteAccess,
        wmi: &mut dyn DirectEcBoostWmiAdapter,
        cpu: u8,
        gpu: u8,
        write_cpu: bool,
        write_gpu: bool,
    ) -> bool {
        if !self.has_custom_ownership_flags(memory) {
            return false;
        }
        if write_cpu
            && (!memory.write_physical_byte(self.eram_base + Self::CPU_BOOST_OFFSET, cpu)
                || !self.has_custom_ownership_flags(memory))
        {
            return false;
        }
        if write_gpu
            && (!memory.write_physical_byte(self.eram_base + Self::GPU_BOOST_OFFSET, gpu)
                || !self.has_custom_ownership_flags(memory))
        {
            return false;
        }
        if write_cpu
            && memory.read_physical_byte(self.eram_base + Self::CPU_BOOST_OFFSET) != Some(cpu)
        {
            return false;
        }
        if write_gpu
            && memory.read_physical_byte(self.eram_base + Self::GPU_BOOST_OFFSET) != Some(gpu)
        {
            return false;
        }
        if !self.has_custom_ownership_flags(memory) {
            return false;
        }
        wmi.note_direct_fan_speeds(cpu, gpu);
        true
    }

    fn has_custom_ownership_flags(&self, memory: &dyn PhysicalMemoryByteAccess) -> bool {
        memory
            .read_physical_byte(self.eram_base + Self::CUSTOM_FLAGS_OFFSET)
            .is_some_and(|f| (f & Self::CUSTOM_OWNERSHIP_MASK) == Self::CUSTOM_OWNERSHIP_MASK)
    }

    fn read_custom_ownership(&self, memory: &dyn PhysicalMemoryByteAccess) -> Option<(bool, u8)> {
        let flags = memory.read_physical_byte(self.eram_base + Self::CUSTOM_FLAGS_OFFSET)?;
        let mirror = memory.read_physical_byte(self.eram_base + Self::FAN_MODE_MIRROR_OFFSET)?;
        Some((
            (flags & Self::CUSTOM_OWNERSHIP_MASK) == Self::CUSTOM_OWNERSHIP_MASK
                && mirror == Self::FAN_MODE_MIRROR_CUSTOM,
            mirror,
        ))
    }
}

/// Shared factory-boost writer verifying Custom ownership before and after every byte (`FactoryBoostWriter`).
#[derive(Debug, Default)]
pub struct FactoryBoostWriter;

impl FactoryBoostWriter {
    pub fn try_update<F>(
        memory: &mut dyn PhysicalMemoryByteAccess,
        cpu_addr: u64,
        gpu_addr: u64,
        cpu: u8,
        gpu: u8,
        owns_custom: F,
    ) -> bool
    where
        F: Fn(&dyn PhysicalMemoryByteAccess) -> bool,
    {
        if cpu > 100 || gpu > 100 || !owns_custom(memory) {
            return false;
        }
        let (Some(old_cpu), Some(old_gpu)) = (
            memory.read_physical_byte(cpu_addr),
            memory.read_physical_byte(gpu_addr),
        ) else {
            return false;
        };
        if old_cpu > 100 || old_gpu > 100 {
            return false;
        }
        if old_cpu != cpu && (!owns_custom(memory) || !memory.write_physical_byte(cpu_addr, cpu)) {
            return false;
        }
        if old_gpu != gpu && (!owns_custom(memory) || !memory.write_physical_byte(gpu_addr, gpu)) {
            return false;
        }
        memory.read_physical_byte(cpu_addr) == Some(cpu)
            && memory.read_physical_byte(gpu_addr) == Some(gpu)
            && owns_custom(memory)
    }

    /// Compal PECM Custom headroom boost update verifying PSEE + dual CPU/GPU Custom bits.
    pub fn try_update_compal(memory: &mut dyn PhysicalMemoryByteAccess, cpu: u8, gpu: u8) -> bool {
        const BASE: u64 = ClubmanFanReference::PECM_MMIO_BASE;
        Self::try_update(
            memory,
            BASE + ClubmanFanReference::CPUF_OFFSET as u64,
            BASE + ClubmanFanReference::GPUF_OFFSET as u64,
            cpu,
            gpu,
            |mem| {
                let psee_ok = mem
                    .read_physical_byte(BASE + ClubmanFanReference::PSEE_OFFSET as u64)
                    .is_some_and(|v| v != 0xFF && (v & ClubmanFanReference::PSEE_ENABLE_MASK) != 0);
                let cpu_ok = mem
                    .read_physical_byte(BASE + ClubmanFanReference::FAN_BEHAVIOR_CPU_OFFSET as u64)
                    .is_some_and(|v| {
                        v != 0xFF
                            && (v & ClubmanFanReference::CPU_BEHAVIOR_MASK)
                                == ClubmanFanReference::CPU_BEHAVIOR_CUSTOM_BOOST
                    });
                let gpu_ok = mem
                    .read_physical_byte(BASE + ClubmanFanReference::FAN_BEHAVIOR_GPU_OFFSET as u64)
                    .is_some_and(|v| {
                        v != 0xFF
                            && (v & ClubmanFanReference::GPU_BEHAVIOR_MASK)
                                == ClubmanFanReference::GPU_BEHAVIOR_CUSTOM_BOOST
                    });
                psee_ok && cpu_ok && gpu_ok
            },
        )
    }
}

/// Transport abstraction for `ZgrjSoftwareFanController`.
pub trait ZgrjFanTableTransport {
    fn ensure_auto_fan_mode(&mut self) -> bool;
    fn try_apply_stage_targets(
        &mut self,
        wmi_mode: u8,
        stages: &[CompassFanStage],
    ) -> Result<(), String>;
    fn try_restore_factory_table(&mut self, wmi_mode: u8) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZgrjSoftwareApplyResult {
    pub succeeded: bool,
    pub wrote_hardware: bool,
    pub cpu_target_rpm: i32,
    pub gpu_target_rpm: i32,
    pub stage: usize,
    pub detail: String,
}

/// Closed-loop ZGRJ Software Custom controller operating via uniform target RPMs in Auto mode.
#[derive(Debug)]
pub struct ZgrjSoftwareFanController<T: ZgrjFanTableTransport> {
    transport: T,
    table_owned: bool,
    owned_mode: Option<u8>,
    last_cpu_rpm: Option<i32>,
    last_gpu_rpm: Option<i32>,
}

impl<T: ZgrjFanTableTransport> ZgrjSoftwareFanController<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            table_owned: false,
            owned_mode: None,
            last_cpu_rpm: None,
            last_gpu_rpm: None,
        }
    }

    pub const fn is_table_owned(&self) -> bool {
        self.table_owned
    }

    pub const fn owned_mode(&self) -> Option<u8> {
        if self.table_owned {
            self.owned_mode
        } else {
            None
        }
    }

    pub fn build_uniform_target_stages(
        wmi_mode: u8,
        cpu_target_rpm: i32,
        gpu_target_rpm: i32,
        min_cpu_rpm: i32,
        max_cpu_rpm: i32,
        min_gpu_rpm: i32,
        max_gpu_rpm: i32,
    ) -> Option<Vec<CompassFanStage>> {
        let slot = CompassFanReference::factory_slot_for_mode(wmi_mode)?;
        let baseline = CompassFanReference::load_table(slot).ok()?;
        let clamped_cpu =
            cpu_target_rpm.clamp(min_cpu_rpm.max(0), max_cpu_rpm.max(min_cpu_rpm.max(0)));
        let clamped_gpu =
            gpu_target_rpm.clamp(min_gpu_rpm.max(0), max_gpu_rpm.max(min_gpu_rpm.max(0)));
        Some(
            baseline
                .into_iter()
                .map(|mut s| {
                    s.cpu_target_rpm = clamped_cpu;
                    s.gpu_target_rpm = clamped_gpu;
                    s
                })
                .collect(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_targets(
        &mut self,
        wmi_mode: u8,
        cpu_rpm: i32,
        gpu_rpm: i32,
        stage: usize,
        max_cpu_rpm: i32,
        max_gpu_rpm: i32,
        preserve_cooling_demand: bool,
    ) -> ZgrjSoftwareApplyResult {
        let mut cpu_rpm = cpu_rpm.clamp(0, max_cpu_rpm.max(0));
        let mut gpu_rpm = gpu_rpm.clamp(0, max_gpu_rpm.max(0));
        if self.table_owned && self.owned_mode == Some(wmi_mode) {
            if preserve_cooling_demand {
                if let Some(prev) = self.last_cpu_rpm {
                    cpu_rpm = cpu_rpm.max(prev);
                }
                if let Some(prev) = self.last_gpu_rpm {
                    gpu_rpm = gpu_rpm.max(prev);
                }
            }
            if self.last_cpu_rpm == Some(cpu_rpm) && self.last_gpu_rpm == Some(gpu_rpm) {
                return ZgrjSoftwareApplyResult {
                    succeeded: true,
                    wrote_hardware: false,
                    cpu_target_rpm: cpu_rpm,
                    gpu_target_rpm: gpu_rpm,
                    stage,
                    detail: "Target RPM unchanged; skipped EC write.".into(),
                };
            }
        }
        if !self.transport.ensure_auto_fan_mode() {
            self.invalidate();
            return ZgrjSoftwareApplyResult {
                succeeded: false,
                wrote_hardware: false,
                cpu_target_rpm: cpu_rpm,
                gpu_target_rpm: gpu_rpm,
                stage,
                detail: "Could not ensure Auto fan mode for ZGRJ closed-loop regulation.".into(),
            };
        }
        let Some(stages) = Self::build_uniform_target_stages(
            wmi_mode,
            cpu_rpm,
            gpu_rpm,
            0,
            max_cpu_rpm,
            0,
            max_gpu_rpm,
        ) else {
            self.invalidate();
            return ZgrjSoftwareApplyResult {
                succeeded: false,
                wrote_hardware: false,
                cpu_target_rpm: cpu_rpm,
                gpu_target_rpm: gpu_rpm,
                stage,
                detail: format!("Unsupported ZGRJ mode 0x{wmi_mode:02X}."),
            };
        };
        match self.transport.try_apply_stage_targets(wmi_mode, &stages) {
            Ok(()) => {
                self.table_owned = true;
                self.owned_mode = Some(wmi_mode);
                self.last_cpu_rpm = Some(cpu_rpm);
                self.last_gpu_rpm = Some(gpu_rpm);
                ZgrjSoftwareApplyResult {
                    succeeded: true,
                    wrote_hardware: true,
                    cpu_target_rpm: cpu_rpm,
                    gpu_target_rpm: gpu_rpm,
                    stage,
                    detail: "ZGRJ Software targets applied.".into(),
                }
            }
            Err(detail) => {
                self.invalidate();
                ZgrjSoftwareApplyResult {
                    succeeded: false,
                    wrote_hardware: false,
                    cpu_target_rpm: cpu_rpm,
                    gpu_target_rpm: gpu_rpm,
                    stage,
                    detail,
                }
            }
        }
    }

    pub fn try_release_to_auto_or_max(&mut self, current_mode: u8) -> Result<(), String> {
        if !self.table_owned {
            return Ok(());
        }
        if self.owned_mode != Some(current_mode) {
            self.invalidate();
            return Ok(());
        }
        let _ = self.transport.ensure_auto_fan_mode();
        self.transport.try_restore_factory_table(current_mode)?;
        self.invalidate();
        Ok(())
    }

    pub fn on_mode_changed(&mut self, new_mode: u8) {
        if self.table_owned && self.owned_mode != Some(new_mode) {
            self.invalidate();
        }
    }

    pub fn invalidate(&mut self) {
        self.table_owned = false;
        self.owned_mode = None;
        self.last_cpu_rpm = None;
        self.last_gpu_rpm = None;
    }
}

/// Helper matching `MacanFanReference` / `DiscoveryFanReference` chip ID validation.
pub fn is_qualified_ite_chip(transport: &dyn EcXramTransport) -> bool {
    transport.chip_id() == Some(EXPECTED_ITE_CHIP_ID)
}

/// Helper checking Discovery factory table round-trip.
pub fn discovery_slot_matches_factory(mode: u8, fanm: u8, slot: u8, snapshot: &[u8]) -> bool {
    DiscoveryFanReference::matches_factory(mode, fanm, slot, snapshot)
}

/// Helper scaling percentage of max RPM away from zero.
pub fn scale_rpm_percent(max_rpm: i32, percent: i32) -> i32 {
    round_away_from_zero(max_rpm as f64 * percent.clamp(0, 100) as f64 / 100.0)
}

/// Verifies `MacanFanReference` slot decode helper is exported and sound.
pub fn macan_expected_slot(selector: u8, wmi_mode: u8) -> Option<u8> {
    let group = MacanFanReference::decode_cooling_group(selector) as u8;
    let fanm = QuantaFanSlotMapping::standard().slot_for_mode(wmi_mode)?;
    Some(group * 5 + fanm)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashMap;

    const TEST_ERAM: u64 = 0xFE80_0500;

    struct OwnershipDropMem {
        bytes: HashMap<u64, u8>,
        drop_on_write_addr: Option<u64>,
        drop_on_read_addr: Option<u64>,
        drop_after_reads: usize,
        read_hits: Cell<usize>,
        writes: Vec<(u64, u8)>,
    }

    impl OwnershipDropMem {
        fn new() -> Self {
            Self {
                bytes: HashMap::from([
                    (
                        TEST_ERAM + DirectEcFanBoostController::CUSTOM_FLAGS_OFFSET,
                        DirectEcFanBoostController::CUSTOM_OWNERSHIP_MASK,
                    ),
                    (TEST_ERAM + DirectEcFanBoostController::CPU_BOOST_OFFSET, 0),
                    (TEST_ERAM + DirectEcFanBoostController::GPU_BOOST_OFFSET, 0),
                ]),
                drop_on_write_addr: None,
                drop_on_read_addr: None,
                drop_after_reads: 0,
                read_hits: Cell::new(0),
                writes: Vec::new(),
            }
        }
    }

    impl crate::diagnostics::ec_telemetry::PhysicalMemoryByteAccess for OwnershipDropMem {
        fn read_physical_byte(&self, address: u64) -> Option<u8> {
            let val = self.bytes.get(&address).copied();
            if self.drop_on_read_addr == Some(address) {
                let hits = self.read_hits.get() + 1;
                self.read_hits.set(hits);
                if hits == self.drop_after_reads {
                    return Some(0x00);
                }
            }
            val
        }
    }

    impl PhysicalMemoryByteAccess for OwnershipDropMem {
        fn write_physical_byte(&mut self, address: u64, value: u8) -> bool {
            self.writes.push((address, value));
            self.bytes.insert(address, value);
            if self.drop_on_write_addr == Some(address) {
                self.bytes.insert(
                    TEST_ERAM + DirectEcFanBoostController::CUSTOM_FLAGS_OFFSET,
                    0x00,
                );
            }
            true
        }

        fn read_ite_chip_id(&self) -> Option<u16> {
            Some(0x5570)
        }

        fn read_ite_xram_byte(&self, _xram_addr: u16) -> Option<u8> {
            None
        }
    }

    struct RecordingBoostWmi {
        last: Option<(u8, u8)>,
        noted: bool,
        invalidated: bool,
    }

    impl DirectEcBoostWmiAdapter for RecordingBoostWmi {
        fn ensure_custom_fan_behavior(&mut self) -> bool {
            true
        }
        fn last_custom_speeds(&self) -> Option<(u8, u8)> {
            self.last
        }
        fn note_direct_fan_speeds(&mut self, cpu: u8, gpu: u8) {
            self.noted = true;
            self.last = Some((cpu, gpu));
        }
        fn invalidate_fan_targets(&mut self) {
            self.invalidated = true;
            self.last = None;
        }
        fn system_identity(&self) -> FanReferenceIdentity {
            FanReferenceIdentity::new("Predator PHN16S-71", None, Some("1.08"), None)
        }
    }

    #[test]
    fn direct_ec_boost_aborts_if_ownership_lost_mid_write() {
        let ctrl = DirectEcFanBoostController::new(TEST_ERAM, false);

        // Losing CUSTOM_OWNERSHIP_MASK during the CPU byte write aborts before GPU write.
        let mut mem_cpu = OwnershipDropMem::new();
        mem_cpu.drop_on_write_addr = Some(TEST_ERAM + DirectEcFanBoostController::CPU_BOOST_OFFSET);
        let mut wmi_cpu = RecordingBoostWmi {
            last: None,
            noted: false,
            invalidated: false,
        };
        assert!(!ctrl.set_fan_speeds(&mut mem_cpu, &mut wmi_cpu, 40, 60));
        assert_eq!(
            mem_cpu.writes,
            vec![(TEST_ERAM + DirectEcFanBoostController::CPU_BOOST_OFFSET, 40)]
        );
        assert!(!wmi_cpu.noted);
        assert!(wmi_cpu.invalidated);
        assert_eq!(wmi_cpu.last, None);

        // Losing CUSTOM_OWNERSHIP_MASK during the GPU byte write fails cleanly without noting targets.
        let mut mem_gpu = OwnershipDropMem::new();
        mem_gpu.drop_on_write_addr = Some(TEST_ERAM + DirectEcFanBoostController::GPU_BOOST_OFFSET);
        let mut wmi_gpu = RecordingBoostWmi {
            last: None,
            noted: false,
            invalidated: false,
        };
        assert!(!ctrl.set_fan_speeds(&mut mem_gpu, &mut wmi_gpu, 40, 60));
        assert!(!wmi_gpu.noted);
        assert!(wmi_gpu.invalidated);
        assert_eq!(wmi_gpu.last, None);

        // Losing CUSTOM_OWNERSHIP_MASK after readback (final ownership check) also fails cleanly.
        let mut mem_tail = OwnershipDropMem::new();
        mem_tail.drop_on_read_addr =
            Some(TEST_ERAM + DirectEcFanBoostController::CUSTOM_FLAGS_OFFSET);
        // Reads: (1) set_zbj_speeds, (2) pre-write, (3) post-CPU, (4) post-GPU, (5) final check.
        mem_tail.drop_after_reads = 5;
        let mut wmi_tail = RecordingBoostWmi {
            last: None,
            noted: false,
            invalidated: false,
        };
        assert!(!ctrl.set_fan_speeds(&mut mem_tail, &mut wmi_tail, 40, 60));
        assert!(!wmi_tail.noted);
        assert!(wmi_tail.invalidated);
    }
}
