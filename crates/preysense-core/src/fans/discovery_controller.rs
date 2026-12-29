//! PH16-71 Discovery / PH18-71 EQS, ZGRB-E EC 1.06. Only the twelve
//! ten-byte records are writable. The rest of the capture is an ownership witness.

use super::controllers::CompassFanTableCompiler;
use super::quanta::{
    EXPECTED_ITE_CHIP_ID, QUANTA_TABLE_BASE, QuantaFanSlotMapping, SNAPSHOT_SIZE_BYTES,
};
use super::references::DiscoveryFanReference;
use super::types::{FactoryFanTable, FanReferenceIdentity};

impl DiscoveryFanReference {
    pub const EXPECTED_CHIP_ID: u16 = EXPECTED_ITE_CHIP_ID;
}

const TABLE_LEN: usize = DiscoveryFanReference::TABLE_SIZE_BYTES;
type Image = [u8; SNAPSHOT_SIZE_BYTES];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscoverySnapshot {
    pub mode: u8,
    pub fanm: u8,
    pub slot: u8,
    pub stage: u8,
    pub variant_selector: u8,
    pub bytes: Image,
}

impl DiscoverySnapshot {
    fn same_slot(&self, other: &Self) -> bool {
        self.mode == other.mode && self.fanm == other.fanm && self.slot == other.slot
    }

    fn is_factory(&self) -> bool {
        DiscoveryFanReference::matches_factory(self.mode, self.fanm, self.slot, &self.bytes)
    }
}

/// The transport serializes access to the qualified device. Snapshot reads
/// require two identical captures with stable selectors.
pub trait DiscoveryEcTransport {
    fn identity(&self) -> Option<&FanReferenceIdentity>;
    fn chip_id(&mut self) -> Option<u16>;
    fn read_snapshot(&mut self) -> Option<DiscoverySnapshot>;
    fn both_fans_auto(&mut self) -> bool;
    /// Recheck identity, required chip ID, cooling group, FANM and loaded slot
    /// under the write guard. A failed write may still have committed.
    fn write_byte(&mut self, address: u16, value: u8, expected: &DiscoverySnapshot) -> bool;
}

#[derive(Debug)]
struct OwnedTable {
    baseline: DiscoverySnapshot,
    expected: Image,
    uncertain: Option<Image>,
}

#[derive(Debug)]
pub struct DiscoveryFirmwareFanController<T> {
    transport: T,
    owned: Option<OwnedTable>,
}

impl<T: DiscoveryEcTransport> DiscoveryFirmwareFanController<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            owned: None,
        }
    }

    pub fn has_owned_table(&self) -> bool {
        self.owned.is_some()
    }

    fn read(&mut self) -> Option<DiscoverySnapshot> {
        if !DiscoveryFanReference::matches(self.transport.identity())
            || self.transport.chip_id() != Some(DiscoveryFanReference::EXPECTED_CHIP_ID)
        {
            return None;
        }
        let s = self.transport.read_snapshot()?;
        if s.variant_selector & 0x03 != s.slot / 5
            || s.slot % 5 != s.fanm
            || QuantaFanSlotMapping::balanced_first().slot_for_mode(s.mode) != Some(s.fanm)
            || usize::from(s.stage) >= DiscoveryFanReference::STAGE_COUNT
        {
            return None;
        }
        // Even a factory prefix cannot attest to restoration of a changed tail.
        if let Some(owned) = &self.owned
            && s.same_slot(&owned.baseline)
            && s.bytes[TABLE_LEN..] != owned.baseline.bytes[TABLE_LEN..]
        {
            return None;
        }
        Some(s)
    }

    fn is_owned(&self, s: &DiscoverySnapshot) -> bool {
        self.owned.as_ref().is_some_and(|o| {
            s.same_slot(&o.baseline) && (s.bytes == o.expected || Some(s.bytes) == o.uncertain)
        })
    }

    pub fn try_get_factory(&mut self, mode: u8) -> Option<FactoryFanTable> {
        let current = self.read()?;
        if current.mode != mode || !(current.is_factory() || self.is_owned(&current)) {
            return None;
        }
        DiscoveryFanReference::get_factory_table(mode, i32::from(current.slot / 5))
    }

    pub fn check_ownership(&mut self) -> bool {
        self.read().is_some_and(|s| self.is_owned(&s))
    }

    pub fn try_apply(&mut self, mode: u8, candidate: &[u8]) -> Result<(), &'static str> {
        if !DiscoveryFanReference::is_valid_candidate(candidate) || !self.transport.both_fans_auto()
        {
            return Err("Discovery requires a valid candidate and both fans in OEM Auto.");
        }
        let current = self
            .read()
            .filter(|s| s.mode == mode)
            .ok_or("No coherent Discovery snapshot for this mode.")?;
        if current.is_factory() {
            self.owned = Some(OwnedTable {
                baseline: current,
                expected: current.bytes,
                uncertain: None,
            });
        } else if !self.is_owned(&current) {
            return Err("Discovery table does not match factory or owned bytes.");
        }
        let mut target = current.bytes;
        target[..TABLE_LEN].copy_from_slice(candidate);
        if self.transition(&current, &target) {
            Ok(())
        } else if self.try_restore().is_ok() {
            Err("Discovery write failed. Factory restored.")
        } else {
            Err("Discovery write failed. Restoration is unverified.")
        }
    }

    pub fn try_restore(&mut self) -> Result<(), &'static str> {
        let Some(target) = self.owned.as_ref().map(|o| o.baseline.bytes) else {
            return Ok(());
        };
        if !self.transport.both_fans_auto() {
            return Err("Discovery restoration requires both fans in OEM Auto.");
        }
        let current = self
            .read()
            .ok_or("No coherent Discovery snapshot for restoration.")?;
        if !current.is_factory() && !(self.is_owned(&current) && self.transition(&current, &target))
        {
            return Err("Discovery restoration could not be verified.");
        }
        self.owned = None;
        Ok(())
    }

    fn transition(&mut self, current: &DiscoverySnapshot, target: &Image) -> bool {
        if target[TABLE_LEN..] != current.bytes[TABLE_LEN..] {
            return false;
        }
        let Ok(writes) = CompassFanTableCompiler::build_safe_write_order(
            &current.bytes[..TABLE_LEN],
            &target[..TABLE_LEN],
            DiscoveryFanReference::STAGE_COUNT,
            Some(usize::from(current.stage)),
        ) else {
            return false;
        };
        let Some(owned) = &mut self.owned else {
            return false;
        };
        owned.expected = current.bytes;
        owned.uncertain = None;
        for (address, value) in writes {
            let mut next = owned.expected;
            next[usize::from(address - QUANTA_TABLE_BASE)] = value;
            owned.uncertain = Some(next);
            if !self.transport.write_byte(address, value, current) {
                return false;
            }
            owned.expected = next;
            owned.uncertain = None;
        }
        self.transport.both_fans_auto()
            && self
                .read()
                .is_some_and(|s| s.same_slot(current) && s.bytes == *target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeEc {
        identity: FanReferenceIdentity,
        chip: u16,
        live: DiscoverySnapshot,
        auto: bool,
        writes: Vec<usize>,
        fail: Option<usize>,
        ignore: Option<usize>,
        commit_on_failure: bool,
        block_reads_after: Option<usize>,
    }

    impl FakeEc {
        fn new() -> Self {
            let mut bytes = [0xa5; SNAPSHOT_SIZE_BYTES];
            bytes[..TABLE_LEN].copy_from_slice(&DiscoveryFanReference::get_raw_slot(3).unwrap());
            Self {
                identity: FanReferenceIdentity::new(
                    "PH16-71",
                    None,
                    Some("1.06"),
                    Some("Discovery_RTX"),
                ),
                chip: EXPECTED_ITE_CHIP_ID,
                live: DiscoverySnapshot {
                    mode: 5,
                    fanm: 3,
                    slot: 3,
                    stage: 1,
                    variant_selector: 0x30,
                    bytes,
                },
                auto: true,
                writes: vec![],
                fail: None,
                ignore: None,
                commit_on_failure: false,
                block_reads_after: None,
            }
        }

        fn candidate(&self) -> Vec<u8> {
            let mut c = self.live.bytes[..TABLE_LEN].to_vec();
            for offset in [17, 27, 37] {
                c[offset] ^= 1;
            }
            c
        }
    }

    impl DiscoveryEcTransport for FakeEc {
        fn identity(&self) -> Option<&FanReferenceIdentity> {
            Some(&self.identity)
        }
        fn chip_id(&mut self) -> Option<u16> {
            Some(self.chip)
        }
        fn read_snapshot(&mut self) -> Option<DiscoverySnapshot> {
            self.block_reads_after
                .is_none_or(|n| self.writes.len() < n)
                .then_some(self.live)
        }
        fn both_fans_auto(&mut self) -> bool {
            self.auto
        }
        fn write_byte(&mut self, address: u16, value: u8, expected: &DiscoverySnapshot) -> bool {
            assert!(self.live.same_slot(expected));
            assert_eq!(self.live.variant_selector & 3, expected.slot / 5);
            assert_eq!(self.chip, EXPECTED_ITE_CHIP_ID);
            let offset = usize::from(address - QUANTA_TABLE_BASE);
            assert!(offset < TABLE_LEN);
            self.writes.push(offset);
            if self.ignore == Some(self.writes.len()) {
                return true;
            }
            let ok = Some(self.writes.len()) != self.fail;
            if ok || self.commit_on_failure {
                self.live.bytes[offset] = value;
            }
            ok
        }
    }

    #[test]
    fn applies_active_stage_last_then_restores_all_bytes() {
        let ec = FakeEc::new();
        let factory = ec.live.bytes;
        let candidate = ec.candidate();
        let mut c = DiscoveryFirmwareFanController::new(ec);
        assert!(c.try_get_factory(5).is_some());
        c.try_apply(5, &candidate).unwrap();
        assert_eq!(c.transport.writes, [27, 37, 17]);
        assert_eq!(c.transport.live.bytes[..TABLE_LEN], candidate);
        assert_eq!(c.transport.live.bytes[TABLE_LEN..], factory[TABLE_LEN..]);
        c.transport.live.stage = 3;
        assert!(c.check_ownership());
        assert!(c.try_get_factory(5).is_some());
        c.try_apply(5, &candidate).unwrap();
        assert_eq!(c.transport.writes.len(), 3);
        c.try_restore().unwrap();
        assert_eq!(c.transport.live.bytes, factory);
        assert!(!c.has_owned_table());
    }

    #[test]
    fn eqs_uses_the_loaded_cooling_group() {
        let mut ec = FakeEc::new();
        ec.identity = FanReferenceIdentity::new("PH18-71", None, Some("1.06"), Some("EQS_RTX"));
        ec.live.slot = 12;
        ec.live.variant_selector = 0x32;
        ec.live.mode = 4;
        ec.live.fanm = 2;
        ec.live.bytes[..TABLE_LEN]
            .copy_from_slice(&DiscoveryFanReference::get_raw_slot(12).unwrap());
        let mut c = DiscoveryFirmwareFanController::new(ec);
        assert_eq!(c.try_get_factory(4).unwrap().variant_bit, 2);
        c.try_apply(4, &c.transport.candidate()).unwrap();
        c.try_restore().unwrap();
    }

    #[test]
    fn rejects_non_auto_and_invalid_candidates() {
        let mut c = DiscoveryFirmwareFanController::new(FakeEc::new());
        let candidate = c.transport.candidate();
        c.transport.auto = false;
        assert!(c.try_apply(5, &candidate).is_err());
        c.transport.auto = true;
        assert!(c.try_apply(5, &candidate[..119]).is_err());
        assert!(c.try_apply(4, &candidate).is_err());
        assert!(c.transport.writes.is_empty());
    }

    #[test]
    fn rejects_unqualified_or_incoherent_snapshots() {
        let cases: &[fn(&mut FakeEc)] = &[
            |e| e.identity.board_product = None,
            |e| e.chip ^= 1,
            |e| e.live.slot = 8,
            |e| e.live.fanm = 2,
            |e| e.live.mode = 4,
            |e| e.live.variant_selector ^= 1,
            |e| e.live.stage = 12,
            |e| e.live.bytes[6] ^= 1,
        ];
        for change in cases {
            let mut ec = FakeEc::new();
            let candidate = ec.candidate();
            change(&mut ec);
            let mut c = DiscoveryFirmwareFanController::new(ec);
            assert!(c.try_get_factory(5).is_none());
            assert!(c.try_apply(5, &candidate).is_err());
            assert!(c.transport.writes.is_empty());
        }
    }

    #[test]
    fn acknowledged_write_without_matching_readback_never_claims_success() {
        let mut ec = FakeEc::new();
        ec.ignore = Some(2);
        let mut c = DiscoveryFirmwareFanController::new(ec);
        let candidate = c.transport.candidate();
        assert!(
            c.try_apply(5, &candidate)
                .unwrap_err()
                .contains("unverified")
        );
        assert!(c.has_owned_table());
        assert!(!c.check_ownership());
        assert!(c.try_restore().is_err());
        assert_eq!(c.transport.writes.len(), 3);
    }

    #[test]
    fn failed_byte_rolls_back_whether_committed_or_not() {
        for commit in [false, true] {
            let mut ec = FakeEc::new();
            let factory = ec.live.bytes;
            ec.fail = Some(2);
            ec.commit_on_failure = commit;
            let mut c = DiscoveryFirmwareFanController::new(ec);
            assert!(c.try_apply(5, &c.transport.candidate()).is_err());
            assert_eq!(c.transport.live.bytes, factory);
            assert!(!c.has_owned_table());
        }
    }

    #[test]
    fn uncertain_write_keeps_both_possible_images_until_recovery() {
        for commit in [false, true] {
            let mut ec = FakeEc::new();
            let factory = ec.live.bytes;
            ec.fail = Some(2);
            ec.commit_on_failure = commit;
            ec.block_reads_after = Some(2);
            let mut c = DiscoveryFirmwareFanController::new(ec);
            assert!(
                c.try_apply(5, &c.transport.candidate())
                    .unwrap_err()
                    .contains("unverified")
            );
            assert!(c.has_owned_table());
            c.transport.block_reads_after = None;
            assert!(c.check_ownership());
            c.transport.live.bytes[131] ^= 1;
            assert!(!c.check_ownership());
            assert!(c.try_restore().is_err());
            assert_eq!(c.transport.writes.len(), 2);
            c.transport.live.bytes[131] ^= 1;
            c.try_restore().unwrap();
            assert_eq!(c.transport.live.bytes, factory);
        }
    }

    #[test]
    fn failed_final_rollback_read_retains_ownership() {
        let mut ec = FakeEc::new();
        ec.fail = Some(2);
        ec.block_reads_after = Some(3);
        let factory = ec.live.bytes;
        let mut c = DiscoveryFirmwareFanController::new(ec);
        assert!(
            c.try_apply(5, &c.transport.candidate())
                .unwrap_err()
                .contains("unverified")
        );
        assert_eq!(c.transport.live.bytes, factory);
        assert!(c.has_owned_table());
        c.transport.block_reads_after = None;
        c.transport.live.bytes[TABLE_LEN] ^= 1;
        assert!(c.try_restore().is_err());
        c.transport.live.bytes[TABLE_LEN] ^= 1;
        c.try_restore().unwrap();
        assert!(!c.has_owned_table());
    }
}
