//! ZPC (PH16-73) and ZPD (PH18-73) share the 11x11 loader and independent
//! stage handlers. Identity, factory images, mode qualification and AC policy
//! remain family specific.

use super::controllers::ZpcFanTableCompiler;
use super::quanta::QuantaFanSlotMapping;
use super::references::{ZpcFanReference, ZpcFanTable, ZpdFanReference};
use super::types::{FactoryFanTable, FanReferenceIdentity};
use crate::diagnostics::zpc_validation::{
    ZPC_CPU_RPM_HI_OFFSET, ZPC_EXPECTED_CHIP_ID, ZPC_RECORD_SIZE, ZPC_SNAPSHOT_SIZE_BYTES,
    ZPC_TABLE_BASE_ADDRESS, ZPC_WRITABLE_STAGE_BYTES, ZpcByteWriteStep, ZpcProbeSnapshot,
};

/// The diagnostics snapshot has no family flag. Derive it from the qualified
/// identity on each read and include it in every ownership comparison.
#[derive(Debug, Clone)]
pub struct ZpcSnapshot {
    pub probe: ZpcProbeSnapshot,
    pub is_zpd: bool,
}

pub trait ZpcEcTransport {
    fn identity(&self) -> Option<&FanReferenceIdentity>;
    fn chip_id(&mut self) -> Option<u16>;
    /// Only return a capture after two matching 132-byte reads with stable
    /// mode, FANM and variant.
    fn read_snapshot(&mut self) -> Option<ZpcProbeSnapshot>;
    /// Serialize with the snapshot reader and require the qualified chip ID.
    fn write_byte(&mut self, address: u16, value: u8) -> bool;
    fn both_fans_auto(&mut self) -> bool;
    fn is_ac_powered(&mut self) -> bool {
        false
    }

    /// Verify FANM, variant, both EC Auto flags and zero lead-in rise.
    /// None requests a full coherent ownership check.
    fn check_software_ownership(&mut self, _expected: &ZpcSnapshot) -> Option<bool> {
        None
    }

    /// Under the same ownership checks and required chip ID, compare the
    /// original byte, write and verify. None means no write was attempted.
    fn write_software_target(
        &mut self,
        _step: &ZpcByteWriteStep,
        _expected: &ZpcSnapshot,
    ) -> Option<bool> {
        None
    }
}

impl ZpcSnapshot {
    fn read(ec: &mut impl ZpcEcTransport) -> Option<Self> {
        let is_zpd = ZpdFanReference::matches(ec.identity());
        if (!is_zpd && !ZpcFanReference::matches(ec.identity()))
            || ec.chip_id() != Some(ZPC_EXPECTED_CHIP_ID)
        {
            return None;
        }
        let probe = ec.read_snapshot()?;
        (probe.snapshot_132.len() == ZPC_SNAPSHOT_SIZE_BYTES).then_some(Self { probe, is_zpd })
    }

    fn same_selectors(&self, other: &Self) -> bool {
        self.is_zpd == other.is_zpd
            && self.probe.wmi_mode == other.probe.wmi_mode
            && self.probe.fanm == other.probe.fanm
            && self.probe.variant_bit == other.probe.variant_bit
    }

    fn factory(&self) -> Option<ZpcFanTable> {
        let s = &self.probe;
        let standard_slot = QuantaFanSlotMapping::standard().slot_for_mode(s.wmi_mode)?;
        let table = if self.is_zpd {
            if s.fanm != standard_slot {
                return None;
            }
            ZpdFanReference::get_factory_table(s.fanm, s.variant_bit)?
        } else {
            // Only Turbo has a pinned FANM on ZPC. Other known WMI modes
            // require a complete match to the observed loader slot.
            if ZpcFanReference::try_get_verified_fanm_for_wmi_mode(s.wmi_mode)
                .is_some_and(|slot| slot != s.fanm)
            {
                return None;
            }
            ZpcFanReference::get_factory_table(s.fanm, s.variant_bit)?
        };
        (s.snapshot_132 == ZpcFanTableCompiler::encode_table(&table, true)).then_some(table)
    }
}

// The diagnostics probe plan describes a single CPU word. Firmware edits
// span records and channels, but use the same per-byte readback evidence.
#[derive(Debug)]
struct FirmwarePlan {
    start: ZpcSnapshot,
    steps: Vec<ZpcByteWriteStep>,
}

impl FirmwarePlan {
    fn build(start: ZpcSnapshot, target: &[u8], reference: &ZpcFanTable) -> Result<Self, String> {
        let original = &start.probe.snapshot_132;
        let last = ZPC_WRITABLE_STAGE_BYTES - ZPC_RECORD_SIZE;
        if target.len() != ZPC_SNAPSHOT_SIZE_BYTES
            || target[6..10] != original[6..10]
            || target[last + 2] != original[last + 2]
            || target[last + 4] != original[last + 4]
            || target[ZPC_WRITABLE_STAGE_BYTES..] != original[ZPC_WRITABLE_STAGE_BYTES..]
        {
            return Err(
                "ZPC edit changes protected lead-in, terminal transition, record or padding."
                    .into(),
            );
        }
        ZpcFanTableCompiler::validate_compiled(target, reference)?;

        // Pick the first remaining change that leaves a valid table. Each
        // accepted prefix also gives a safe reverse path for partial writes.
        let mut running = original.clone();
        let mut pending: Vec<_> = (0..ZPC_WRITABLE_STAGE_BYTES)
            .filter(|&offset| original[offset] != target[offset])
            .collect();
        let mut steps = Vec::with_capacity(pending.len());
        while !pending.is_empty() {
            let index = pending
                .iter()
                .position(|&offset| {
                    running[offset] = target[offset];
                    let field = offset % ZPC_RECORD_SIZE;
                    let word = offset - field % 2;
                    let stops_running_fan = (6..=9).contains(&field)
                        && running[word..word + 2] == [0, 0]
                        && original[word..word + 2] != [0, 0]
                        && target[word..word + 2] != [0, 0];
                    if stops_running_fan
                        || ZpcFanTableCompiler::validate_compiled(&running, reference).is_err()
                    {
                        running[offset] = original[offset];
                        return false;
                    }
                    true
                })
                .ok_or("No valid intermediate state for remaining ZPC edits.")?;
            let offset = pending.remove(index);
            let cpu = offset - offset % ZPC_RECORD_SIZE + ZPC_CPU_RPM_HI_OFFSET;
            steps.push(ZpcByteWriteStep {
                step_index: steps.len(),
                address: ZPC_TABLE_BASE_ADDRESS + offset as u16,
                table_offset: offset,
                original_byte: original[offset],
                proposed_byte: target[offset],
                resulting_cpu_rpm: i32::from(u16::from_be_bytes([running[cpu], running[cpu + 1]])),
                expected_after_132: running.clone(),
            });
        }
        Ok(Self { start, steps })
    }

    fn image(&self, state: usize) -> &[u8] {
        if state == 0 {
            &self.start.probe.snapshot_132
        } else {
            &self.steps[state - 1].expected_after_132
        }
    }

    fn matches(&self, current: &ZpcSnapshot, state: usize) -> bool {
        self.start.same_selectors(current) && current.probe.snapshot_132 == self.image(state)
    }

    fn owned_state(&self, current: &ZpcSnapshot, attempted: usize) -> Option<usize> {
        if !self.start.same_selectors(current) {
            return None;
        }
        (0..=attempted).find(|&n| current.probe.snapshot_132 == self.image(n))
    }

    fn verify(&self, ec: &mut impl ZpcEcTransport, state: usize) -> bool {
        ZpcSnapshot::read(ec).is_some_and(|s| self.matches(&s, state))
    }

    fn apply(&self, ec: &mut impl ZpcEcTransport, attempted: &mut usize) -> bool {
        if !self.verify(ec, 0) {
            return false;
        }
        for (index, step) in self.steps.iter().enumerate() {
            if !ec.both_fans_auto() || !self.verify(ec, index) {
                return false;
            }
            *attempted = index + 1;
            if !ec.write_byte(step.address, step.proposed_byte) || !self.verify(ec, index + 1) {
                return false;
            }
        }
        true
    }

    fn replace(
        &self,
        ec: &mut impl ZpcEcTransport,
        attempted: &mut usize,
        factory: &ZpcSnapshot,
    ) -> bool {
        if factory.probe.snapshot_132[2] == 0
            || self.start.probe.snapshot_132[2] != 0
            || !self.steps.iter().all(|s| {
                s.table_offset >= ZPC_RECORD_SIZE
                    && (6..=9).contains(&(s.table_offset % ZPC_RECORD_SIZE))
            })
        {
            return self.apply(ec, attempted);
        }
        // Only the guarded compare/write hook may skip full per-byte snapshots.
        for (index, step) in self.steps.iter().enumerate() {
            *attempted = index + 1;
            match ec.write_software_target(step, &self.start) {
                Some(true) => {}
                None => {
                    *attempted = index;
                    return index == 0 && self.apply(ec, attempted);
                }
                Some(false) => return false,
            }
        }
        ec.both_fans_auto() && self.verify(ec, self.steps.len())
    }

    fn restore(&self, ec: &mut impl ZpcEcTransport, attempted: usize) -> bool {
        let Some(state) = ZpcSnapshot::read(ec).and_then(|s| self.owned_state(&s, attempted))
        else {
            return false;
        };
        for index in (0..state).rev() {
            if !ec.both_fans_auto() || !self.verify(ec, index + 1) {
                return false;
            }
            let step = &self.steps[index];
            // Transport failure may still mean the byte committed.
            ec.write_byte(step.address, step.original_byte);
            if !self.verify(ec, index) {
                return false;
            }
        }
        true
    }
}

#[derive(Debug)]
struct OwnedTable {
    plan: FirmwarePlan,
    attempted_steps: usize,
    pending_replacement: Option<FirmwarePlan>,
    attempted_replacement_steps: usize,
}

#[derive(Debug)]
pub struct ZpcFirmwareFanController<T> {
    transport: T,
    owned: Option<OwnedTable>,
}

impl<T: ZpcEcTransport> ZpcFirmwareFanController<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            owned: None,
        }
    }

    pub fn has_owned_table(&self) -> bool {
        self.owned.is_some()
    }

    pub fn check_software_table_ownership(&mut self) -> bool {
        let Some(o) = &self.owned else {
            return false;
        };
        if o.pending_replacement.is_some() || o.attempted_steps != o.plan.steps.len() {
            return false;
        }
        if o.plan.start.probe.snapshot_132[2] > 0
            && let Some(owned) = self.transport.check_software_ownership(&o.plan.start)
        {
            return owned;
        }
        o.plan.verify(&mut self.transport, o.plan.steps.len())
    }

    fn factory_baseline(&mut self, mode: u8) -> Option<(ZpcSnapshot, ZpcFanTable)> {
        let current = ZpcSnapshot::read(&mut self.transport)?;
        let baseline = if let Some(o) = &self.owned
            && o.plan.owned_state(&current, o.attempted_steps).is_some()
        {
            o.plan.start.clone()
        } else {
            current
        };
        if baseline.probe.wmi_mode != mode {
            return None;
        }
        let table = baseline.factory()?;
        Some((baseline, table))
    }

    pub fn try_read_factory_baseline(&mut self, mode: u8) -> Option<ZpcSnapshot> {
        self.factory_baseline(mode).map(|(snapshot, _)| snapshot)
    }

    pub fn read_live_factory(&mut self, mode: u8, for_editing: bool) -> Option<FactoryFanTable> {
        let s = ZpcSnapshot::read(&mut self.transport)?;
        if s.probe.wmi_mode != mode || (for_editing && s.is_zpd && !self.transport.is_ac_powered())
        {
            return None;
        }
        Some(
            s.factory()?
                .to_factory_fan_table(mode, s.probe.variant_bit, s.probe.fanm),
        )
    }

    /// Factory table for Software control, including while a Software table is owned.
    pub fn read_software_factory(&mut self, mode: u8) -> Option<FactoryFanTable> {
        let (s, table) = self.factory_baseline(mode)?;
        if s.is_zpd && !self.transport.is_ac_powered() {
            return None;
        }
        Some(table.to_factory_fan_table(mode, s.probe.variant_bit, s.probe.fanm))
    }

    pub fn try_apply(&mut self, mode: u8, candidate: &[u8]) -> Result<(), String> {
        if !self.transport.both_fans_auto() {
            return Err("ZPC fan edits require both fans in OEM Auto.".into());
        }
        if self
            .owned
            .as_ref()
            .is_some_and(|o| o.pending_replacement.is_some())
        {
            self.try_restore()?;
        }
        let (baseline, reference) = self
            .factory_baseline(mode)
            .ok_or("No coherent factory-matched ZPC baseline for this mode.")?;
        if baseline.probe.snapshot_132 == candidate {
            return self.try_restore();
        }
        if baseline.is_zpd && !self.transport.is_ac_powered() {
            return Err("ZPD fan edits require AC power.".into());
        }

        // First prove a complete factory-to-candidate path without disturbing
        // a working table. Retain that path for eventual factory restoration.
        let plan = FirmwarePlan::build(baseline, candidate, &reference)?;
        let current = ZpcSnapshot::read(&mut self.transport);
        if let (Some(o), Some(current)) = (&mut self.owned, current)
            && o.attempted_steps == o.plan.steps.len()
            && o.plan.matches(&current, o.attempted_steps)
        {
            if !plan.start.same_selectors(&current) {
                return Err("ZPC selectors changed during replacement.".into());
            }
            if plan.matches(&current, plan.steps.len()) {
                return Ok(());
            }
            let replacement = FirmwarePlan::build(current, candidate, &reference)?;
            o.attempted_replacement_steps = 0;
            let replacement = o.pending_replacement.insert(replacement);
            if replacement.replace(
                &mut self.transport,
                &mut o.attempted_replacement_steps,
                &plan.start,
            ) {
                o.attempted_steps = plan.steps.len();
                o.plan = plan;
                o.pending_replacement = None;
                o.attempted_replacement_steps = 0;
                return Ok(());
            }
        } else {
            self.try_restore()?;
            let o = self.owned.insert(OwnedTable {
                plan,
                attempted_steps: 0,
                pending_replacement: None,
                attempted_replacement_steps: 0,
            });
            if o.plan.apply(&mut self.transport, &mut o.attempted_steps) {
                return Ok(());
            }
        }
        if self.try_restore().is_ok() {
            Err("ZPC fan apply failed. No pending table mutation remains.".into())
        } else {
            Err("ZPC fan apply failed. Ownership retained for recovery.".into())
        }
    }

    pub fn try_restore(&mut self) -> Result<(), String> {
        let Some(o) = &mut self.owned else {
            return Ok(());
        };
        if o.attempted_steps == 0
            || ZpcSnapshot::read(&mut self.transport).is_some_and(|s| s.factory().is_some())
        {
            self.owned = None;
            return Ok(());
        }
        if let Some(replacement) = &o.pending_replacement {
            if !replacement.restore(&mut self.transport, o.attempted_replacement_steps) {
                return Err("ZPC replacement rollback could not verify ownership.".into());
            }
            o.pending_replacement = None;
            o.attempted_replacement_steps = 0;
        }
        if !o.plan.restore(&mut self.transport, o.attempted_steps) {
            return Err("ZPC factory restoration could not be verified.".into());
        }
        self.owned = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeEc {
        identity: FanReferenceIdentity,
        chip: u16,
        live: ZpcProbeSnapshot,
        auto: bool,
        ac: bool,
        writes: Vec<(usize, u8)>,
        fail_after_commit: Option<usize>,
        unreadable_after: Option<usize>,
        fast: bool,
        fast_writes: usize,
        snapshots: usize,
    }

    impl FakeEc {
        fn new(zpd: bool, fanm: u8, variant: i32) -> Self {
            let (identity, table) = if zpd {
                (
                    FanReferenceIdentity::new(
                        "PH18-73",
                        Some("V1.54"),
                        Some("1.09"),
                        Some("Vantage_ARX"),
                    ),
                    ZpdFanReference::get_factory_table(fanm, variant),
                )
            } else {
                (
                    FanReferenceIdentity::new(
                        "PH16-73",
                        Some("V1.53"),
                        Some("1.05"),
                        Some("Emira_ARX"),
                    ),
                    ZpcFanReference::get_factory_table(fanm, variant),
                )
            };
            Self {
                identity,
                chip: ZPC_EXPECTED_CHIP_ID,
                live: ZpcProbeSnapshot {
                    wmi_mode: QuantaFanSlotMapping::standard()
                        .wmi_mode_for_slot(fanm)
                        .unwrap(),
                    fanm,
                    variant_bit: variant,
                    active_stage: 2,
                    snapshot_132: ZpcFanTableCompiler::encode_table(&table.unwrap(), true),
                },
                auto: true,
                ac: true,
                writes: vec![],
                fail_after_commit: None,
                unreadable_after: None,
                fast: false,
                fast_writes: 0,
                snapshots: 0,
            }
        }

        fn candidate(&self) -> Vec<u8> {
            let mut target = self.live.snapshot_132.clone();
            for offset in [18, 20, 29] {
                target[offset] ^= 1;
            }
            target
        }

        fn software_matches(&self, expected: &ZpcSnapshot) -> bool {
            self.auto
                && self.live.fanm == expected.probe.fanm
                && self.live.variant_bit == expected.probe.variant_bit
                && self.live.snapshot_132[2] == 0
        }
    }

    impl ZpcEcTransport for FakeEc {
        fn identity(&self) -> Option<&FanReferenceIdentity> {
            Some(&self.identity)
        }
        fn chip_id(&mut self) -> Option<u16> {
            Some(self.chip)
        }
        fn read_snapshot(&mut self) -> Option<ZpcProbeSnapshot> {
            self.snapshots += 1;
            self.unreadable_after
                .is_none_or(|n| self.writes.len() < n)
                .then(|| self.live.clone())
        }
        fn write_byte(&mut self, address: u16, value: u8) -> bool {
            assert!(self.auto);
            let offset = usize::from(address - ZPC_TABLE_BASE_ADDRESS);
            assert!(offset < ZPC_WRITABLE_STAGE_BYTES);
            self.live.snapshot_132[offset] = value;
            self.writes.push((offset, value));
            self.fail_after_commit != Some(self.writes.len())
        }
        fn both_fans_auto(&mut self) -> bool {
            self.auto
        }
        fn is_ac_powered(&mut self) -> bool {
            self.ac
        }
        fn check_software_ownership(&mut self, expected: &ZpcSnapshot) -> Option<bool> {
            self.fast.then(|| self.software_matches(expected))
        }
        fn write_software_target(
            &mut self,
            step: &ZpcByteWriteStep,
            expected: &ZpcSnapshot,
        ) -> Option<bool> {
            if !self.fast {
                return None;
            }
            self.fast_writes += 1;
            Some(
                self.software_matches(expected)
                    && self.live.snapshot_132[step.table_offset] == step.original_byte
                    && self.write_byte(step.address, step.proposed_byte),
            )
        }
    }

    #[test]
    fn applies_and_restores_both_variants_of_every_family_slot() {
        for zpd in [false, true] {
            for fanm in 0..=4 {
                for variant in 0..=1 {
                    let ec = FakeEc::new(zpd, fanm, variant);
                    let mode = ec.live.wmi_mode;
                    let factory = ec.live.snapshot_132.clone();
                    let target = ec.candidate();
                    let mut c = ZpcFirmwareFanController::new(ec);
                    c.try_apply(mode, &target).unwrap();
                    assert_eq!(c.transport.live.snapshot_132, target);
                    assert!(c.has_owned_table());
                    assert!(c.check_software_table_ownership());
                    assert_eq!(
                        c.try_read_factory_baseline(mode)
                            .unwrap()
                            .probe
                            .snapshot_132,
                        factory
                    );
                    c.try_apply(mode, &target).unwrap();
                    assert_eq!(c.transport.writes.len(), 3);
                    c.try_restore().unwrap();
                    assert_eq!(c.transport.live.snapshot_132, factory);
                    assert!(!c.has_owned_table());
                }
            }
        }
    }

    #[test]
    fn factory_candidate_releases_ownership_even_after_unplugging() {
        let mut c = ZpcFirmwareFanController::new(FakeEc::new(true, 0, 0));
        let factory = c.transport.live.snapshot_132.clone();
        c.try_apply(5, &factory).unwrap();
        assert!(c.transport.writes.is_empty());
        c.try_apply(5, &c.transport.candidate()).unwrap();
        c.transport.ac = false;
        c.try_apply(5, &factory).unwrap();
        assert!(!c.has_owned_table());
        assert_eq!(c.transport.live.snapshot_132, factory);
    }

    #[test]
    fn zpd_requires_ac_for_edits_and_its_own_mode_and_rom() {
        let mut c = ZpcFirmwareFanController::new(FakeEc::new(true, 0, 0));
        c.transport.ac = false;
        assert!(c.read_live_factory(5, false).is_some());
        assert!(c.read_live_factory(5, true).is_none());
        assert!(c.try_apply(5, &c.transport.candidate()).is_err());
        c.transport.ac = true;
        c.transport.live = FakeEc::new(false, 0, 0).live;
        assert!(c.try_apply(5, &c.transport.candidate()).is_err());
        c.transport.live = FakeEc::new(true, 2, 0).live;
        c.transport.live.wmi_mode = 4;
        assert!(c.try_apply(4, &c.transport.candidate()).is_err());
        assert!(c.transport.writes.is_empty());
    }

    #[test]
    fn factory_reload_in_another_mode_needs_no_writes() {
        let mut c = ZpcFirmwareFanController::new(FakeEc::new(true, 0, 0));
        c.try_apply(5, &c.transport.candidate()).unwrap();
        c.transport.live = FakeEc::new(true, 1, 0).live;
        c.try_restore().unwrap();
        assert_eq!(c.transport.writes.len(), 3);
        assert!(!c.has_owned_table());
    }

    #[test]
    fn non_auto_and_foreign_state_block_mutation() {
        let mut c = ZpcFirmwareFanController::new(FakeEc::new(false, 1, 0));
        let target = c.transport.candidate();
        c.transport.auto = false;
        assert!(c.try_apply(4, &target).is_err());
        c.transport.auto = true;
        c.transport.live.snapshot_132[29] ^= 1;
        assert!(c.try_apply(4, &target).is_err());
        c.transport.live.snapshot_132[29] ^= 1;
        c.transport.chip ^= 1;
        assert!(c.try_apply(4, &target).is_err());
        c.transport.chip ^= 1;
        assert!(c.transport.writes.is_empty());
        c.try_apply(4, &target).unwrap();
        c.transport.auto = false;
        assert!(c.try_restore().is_err());
        c.transport.auto = true;
        c.transport.live.variant_bit ^= 1;
        assert!(!c.check_software_table_ownership());
        assert!(c.try_restore().is_err());
        c.transport.live.variant_bit ^= 1;
        c.transport.live.snapshot_132[131] = 1;
        assert!(c.try_restore().is_err());
        assert!(c.has_owned_table());
        assert_eq!(c.transport.writes.len(), 3);
    }

    #[test]
    fn bad_replacement_preserves_working_table() {
        let mut c = ZpcFirmwareFanController::new(FakeEc::new(false, 1, 0));
        let target = c.transport.candidate();
        c.try_apply(4, &target).unwrap();
        for offset in [7, 11, 21, 101, 103, 117, 131] {
            let mut bad = target.clone();
            bad[offset] ^= 2;
            assert!(c.try_apply(4, &bad).is_err());
        }
        assert!(c.try_apply(4, &target[..121]).is_err());
        assert_eq!(c.transport.writes.len(), 3);
        assert_eq!(c.transport.live.snapshot_132, target);
        assert!(c.check_software_table_ownership());
    }

    #[test]
    fn failed_write_and_failed_restore_ack_use_exact_readback() {
        let mut c = ZpcFirmwareFanController::new(FakeEc::new(false, 1, 0));
        let factory = c.transport.live.snapshot_132.clone();
        let target = c.transport.candidate();
        c.transport.fail_after_commit = Some(2);
        assert!(c.try_apply(4, &target).is_err());
        assert_eq!(c.transport.live.snapshot_132, factory);
        assert!(!c.has_owned_table());
        c.try_apply(4, &target).unwrap();
        c.transport.fail_after_commit = Some(c.transport.writes.len() + 1);
        c.try_restore().unwrap();
        assert_eq!(c.transport.live.snapshot_132, factory);
    }

    #[test]
    fn refuses_unattempted_prefix_and_retains_unverified_restore() {
        let mut c = ZpcFirmwareFanController::new(FakeEc::new(false, 1, 0));
        let target = c.transport.candidate();
        c.transport.unreadable_after = Some(1);
        assert!(c.try_apply(4, &target).is_err());
        assert!(c.has_owned_table());
        let partial = c.transport.live.snapshot_132.clone();
        c.transport.unreadable_after = None;
        c.transport.live.snapshot_132 = target;
        assert!(c.try_restore().is_err());
        assert_eq!(c.transport.writes.len(), 1);
        c.transport.live.snapshot_132 = partial;
        c.transport.unreadable_after = Some(2);
        assert!(c.try_restore().is_err());
        assert!(c.has_owned_table());
        c.transport.unreadable_after = None;
        c.try_restore().unwrap();
        assert!(!c.has_owned_table());
    }

    #[test]
    fn pending_replacement_unwinds_to_previous_then_factory_before_reapply() {
        let mut c = ZpcFirmwareFanController::new(FakeEc::new(false, 1, 0));
        let factory = c.transport.live.snapshot_132.clone();
        let first = c.transport.candidate();
        c.try_apply(4, &first).unwrap();
        let mut next = first.clone();
        for offset in [18, 20, 29] {
            next[offset] ^= 2;
        }
        c.transport.fail_after_commit = Some(5);
        c.transport.unreadable_after = Some(5);
        assert!(c.try_apply(4, &next).is_err());
        assert!(!c.check_software_table_ownership());
        assert!(c.try_apply(4, &next).is_err());
        assert_eq!(c.transport.writes.len(), 5);
        c.transport.unreadable_after = None;
        let partial = c.transport.live.snapshot_132.clone();
        c.transport.live.snapshot_132 = next.clone();
        assert!(c.try_restore().is_err());
        assert_eq!(c.transport.writes.len(), 5);
        c.transport.live.snapshot_132 = partial;
        c.try_apply(4, &next).unwrap();
        assert_eq!(
            &c.transport.writes[5..10],
            &[
                (20, first[20]),
                (18, first[18]),
                (29, factory[29]),
                (20, factory[20]),
                (18, factory[18]),
            ]
        );
        assert_eq!(c.transport.live.snapshot_132, next);
        c.try_restore().unwrap();
        assert_eq!(c.transport.live.snapshot_132, factory);
    }

    #[test]
    fn software_replacement_uses_guarded_hook_or_full_readbacks() {
        for fast in [false, true] {
            let mut ec = FakeEc::new(false, 1, 0);
            ec.fast = fast;
            let factory = ec.live.snapshot_132.clone();
            let mut first = factory.clone();
            first[2] = 0;
            first[ZPC_RECORD_SIZE + 3] = 0;
            let mut c = ZpcFirmwareFanController::new(ec);
            c.try_apply(4, &first).unwrap();
            // The next fall must move before the lead-in rise can reach zero.
            assert_eq!(c.transport.writes, [(14, 0), (2, 0)]);
            let next = c.transport.candidate();
            let reads = c.transport.snapshots;
            c.try_apply(4, &next).unwrap();
            assert_eq!(c.transport.fast_writes, if fast { 3 } else { 0 });
            if fast {
                assert_eq!(c.transport.snapshots - reads, 3);
            }
            assert!(c.check_software_table_ownership());
            c.transport.live.snapshot_132[2] = factory[2];
            assert!(!c.check_software_table_ownership());
            c.transport.live.snapshot_132 = next;
            c.try_restore().unwrap();
            assert_eq!(c.transport.live.snapshot_132, factory);
        }
    }

    #[test]
    fn guarded_replacement_failure_reverses_committed_bytes_before_factory_restore() {
        let mut ec = FakeEc::new(false, 1, 0);
        ec.fast = true;
        let factory = ec.live.snapshot_132.clone();
        let mut first = factory.clone();
        first[2] = 0;
        first[ZPC_RECORD_SIZE + 3] = 0;
        let mut c = ZpcFirmwareFanController::new(ec);
        c.try_apply(4, &first).unwrap();
        c.transport.fail_after_commit = Some(4);
        assert!(c.try_apply(4, &c.transport.candidate()).is_err());
        assert_eq!(c.transport.fast_writes, 2);
        assert_eq!(
            &c.transport.writes[4..6],
            &[(20, first[20]), (18, first[18])]
        );
        assert_eq!(c.transport.live.snapshot_132, factory);
        assert!(!c.has_owned_table());
    }

    #[test]
    fn orders_rpm_bytes_to_avoid_transient_fan_stop() {
        let mut c = ZpcFirmwareFanController::new(FakeEc::new(false, 1, 0));
        let mut target = c.transport.live.snapshot_132.clone();
        target[17..19].copy_from_slice(&256u16.to_be_bytes());
        c.try_apply(4, &target).unwrap();
        let writes = c.transport.writes.len();
        target[17..19].copy_from_slice(&200u16.to_be_bytes());
        c.try_apply(4, &target).unwrap();
        assert_eq!(c.transport.writes[writes..], [(18, 200), (17, 0)]);
        c.try_restore().unwrap();
    }
}
