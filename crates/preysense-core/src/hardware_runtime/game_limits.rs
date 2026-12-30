//! Game-session CPU power-limit baseline. MSR `0x610` and MCHBAR MMIO
//! `+0x59A0`/`+0x59A4` are captured as raw registers and restored independently,
//! because firmware may program different PL1/PL2/Tau values into each.

use super::*;
use preysense_driver::msr::{
    MMIO_ENABLE_BIT, MMIO_PL_LOCK_BIT, MMIO_PL1_OFFSET, MMIO_PL2_OFFSET, MMIO_POWER_MASK,
    MMIO_STEP_MW, MMIO_TIME_MASK, MMIO_TIME_SHIFT, MSR_610_LOCK_BIT, MSR_610_PL1_ENABLE_BIT,
    MSR_610_PL1_POWER_MASK, MSR_610_PL1_TIME_MASK, MSR_610_PL1_TIME_SHIFT, MSR_610_PL2_ENABLE_BIT,
    MSR_610_PL2_POWER_MASK, MSR_610_WRITABLE_MASK, MSR_PKG_POWER_LIMIT,
};

/// CPU limit fields written by a game session. Restoration touches only these; clamp,
/// lock, and reserved bits are never owned by the game writer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct GameCpuLimitFields {
    pub pl1: bool,
    pub pl2: bool,
    pub tau: bool,
}

impl GameCpuLimitFields {
    pub const NONE: Self = Self {
        pl1: false,
        pl2: false,
        tau: false,
    };
    pub const ALL: Self = Self {
        pl1: true,
        pl2: true,
        tau: true,
    };

    #[must_use]
    pub const fn is_empty(self) -> bool {
        !self.pl1 && !self.pl2 && !self.tau
    }

    const fn msr_mask(self) -> u64 {
        let mut mask = 0;
        if self.pl1 {
            mask |= MSR_610_PL1_POWER_MASK | MSR_610_PL1_ENABLE_BIT;
        }
        if self.tau {
            mask |= MSR_610_PL1_TIME_MASK;
        }
        if self.pl2 {
            mask |= MSR_610_PL2_POWER_MASK | MSR_610_PL2_ENABLE_BIT;
        }
        mask
    }

    const fn mmio_masks(self) -> (u32, u32) {
        let mut pl1_reg = 0;
        if self.pl1 {
            pl1_reg |= MMIO_POWER_MASK | MMIO_ENABLE_BIT;
        }
        if self.tau {
            pl1_reg |= MMIO_TIME_MASK;
        }
        let pl2_reg = if self.pl2 {
            MMIO_POWER_MASK | MMIO_ENABLE_BIT
        } else {
            0
        };
        (pl1_reg, pl2_reg)
    }
}

/// Decoded view of one power-limit register set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuLimitReading {
    pub pl1_watts: i32,
    pub pl2_watts: i32,
    pub tau_seconds: f64,
    pub pl1_enabled: bool,
    pub pl2_enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MmioLimitRegs {
    pub(super) mchbar_base: u64,
    pub(super) pl1_reg: u32,
    pub(super) pl2_reg: u32,
}

/// Each field has its own write counter so a lower, MMIO-only game cap cannot
/// acquire an existing global MSR override or an unrelated firmware change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct LimitWrites {
    msr: [u64; 3],
    mmio: [u64; 3],
}

impl LimitWrites {
    pub(super) fn is_empty(self) -> bool {
        self.msr == [0; 3] && self.mmio == [0; 3]
    }

    fn since(
        self,
        then: Self,
        fields: GameCpuLimitFields,
    ) -> (GameCpuLimitFields, GameCpuLimitFields) {
        let changed = |now: [u64; 3], old: [u64; 3]| GameCpuLimitFields {
            pl1: fields.pl1 && now[0] != old[0],
            pl2: fields.pl2 && now[1] != old[1],
            tau: fields.tau && now[2] != old[2],
        };
        (changed(self.msr, then.msr), changed(self.mmio, then.mmio))
    }
}

const LIMIT_FIELDS: [GameCpuLimitFields; 3] = [
    GameCpuLimitFields {
        pl1: true,
        ..GameCpuLimitFields::NONE
    },
    GameCpuLimitFields {
        pl2: true,
        ..GameCpuLimitFields::NONE
    },
    GameCpuLimitFields {
        tau: true,
        ..GameCpuLimitFields::NONE
    },
];

impl SessionBaselines {
    // Capture each field on first mutation, even if another field was already owned.
    pub(super) fn track_limits(&mut self, before: GameCpuLimits, after: GameCpuLimits) {
        let base = self.cpu_limits.get_or_insert(before);
        for (i, field) in LIMIT_FIELDS.into_iter().enumerate() {
            let mask = field.msr_mask();
            if (before.msr_610 ^ after.msr_610) & mask != 0 {
                if self.limit_writes.msr[i] == base.writes.msr[i] {
                    base.msr_610 = splice_u64(base.msr_610, before.msr_610, mask);
                }
                self.limit_writes.msr[i] += 1;
            }
            let (m1, m2) = field.mmio_masks();
            if let (Some(b), Some(a)) = (before.mmio, after.mmio)
                && ((b.pl1_reg ^ a.pl1_reg) & m1 != 0 || (b.pl2_reg ^ a.pl2_reg) & m2 != 0)
            {
                if self.limit_writes.mmio[i] == base.writes.mmio[i] {
                    let regs = base.mmio.get_or_insert(b);
                    regs.pl1_reg = splice_u32(regs.pl1_reg, b.pl1_reg, m1);
                    regs.pl2_reg = splice_u32(regs.pl2_reg, b.pl2_reg, m2);
                }
                self.limit_writes.mmio[i] += 1;
            }
        }
    }

    pub(super) fn restore_limits(
        &mut self,
        driver: &dyn CpuDriverBackend,
        mchbar: Option<u64>,
    ) -> Result<(), GameCpuLimitRestoreError> {
        if let Some(base) = self.cpu_limits {
            let (msr, mmio) = self
                .limit_writes
                .since(base.writes, GameCpuLimitFields::ALL);
            restore_owned_limits(driver, &base, msr, mmio, mchbar)?;
            self.cpu_limits = None;
        }
        Ok(())
    }
}

/// Raw pre-game CPU power-limit registers. Capture strictly before the first game write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameCpuLimits {
    pub(super) units: u64,
    pub(super) msr_610: u64,
    pub(super) mmio: Option<MmioLimitRegs>,
    pub(super) writes: LimitWrites,
}

impl GameCpuLimits {
    /// MMIO is required whenever MCHBAR resolves, since the limit writer then updates it too.
    pub fn read(backend: &dyn CpuDriverBackend, mchbar_base: Option<u64>) -> Result<Self, String> {
        if !backend.is_initialized() {
            return Err("CPU driver is not ready.".into());
        }
        let (Some(units), Some(msr_610)) = (
            backend.read_msr(MSR_RAPL_POWER_UNIT),
            backend.read_msr(MSR_PKG_POWER_LIMIT),
        ) else {
            return Err("Could not read MSR_PKG_POWER_LIMIT (0x610).".into());
        };
        let mmio = match mchbar_base.filter(|b| *b != 0) {
            None => None,
            Some(base) => {
                let (Some(pl1_reg), Some(pl2_reg)) = (
                    backend.read_physical_dword(base + MMIO_PL1_OFFSET),
                    backend.read_physical_dword(base + MMIO_PL2_OFFSET),
                ) else {
                    return Err("Could not read MCHBAR power limits.".into());
                };
                Some(MmioLimitRegs {
                    mchbar_base: base,
                    pl1_reg,
                    pl2_reg,
                })
            }
        };
        Ok(Self {
            writes: LimitWrites::default(),
            units,
            msr_610,
            mmio,
        })
    }

    #[must_use]
    pub fn msr(&self) -> CpuLimitReading {
        let unit = 2.0_f64.powi(-((self.units & 0xF) as i32));
        let raw = self.msr_610;
        CpuLimitReading {
            pl1_watts: ((raw & MSR_610_PL1_POWER_MASK) as f64 * unit).round_ties_even() as i32,
            pl2_watts: (((raw & MSR_610_PL2_POWER_MASK) >> 32) as f64 * unit).round_ties_even()
                as i32,
            tau_seconds: CpuPowerLimitController::decode_tau(
                ((raw & MSR_610_PL1_TIME_MASK) >> MSR_610_PL1_TIME_SHIFT) as u8,
                self.units,
            ),
            pl1_enabled: raw & MSR_610_PL1_ENABLE_BIT != 0,
            pl2_enabled: raw & MSR_610_PL2_ENABLE_BIT != 0,
        }
    }

    #[must_use]
    pub fn mmio(&self) -> Option<CpuLimitReading> {
        let m = self.mmio?;
        let watts = |reg: u32| ((reg & MMIO_POWER_MASK) * MMIO_STEP_MW) as f64 / 1000.0;
        Some(CpuLimitReading {
            pl1_watts: watts(m.pl1_reg).round_ties_even() as i32,
            pl2_watts: watts(m.pl2_reg).round_ties_even() as i32,
            tau_seconds: CpuPowerLimitController::decode_tau(
                ((m.pl1_reg & MMIO_TIME_MASK) >> MMIO_TIME_SHIFT) as u8,
                self.units,
            ),
            pl1_enabled: m.pl1_reg & MMIO_ENABLE_BIT != 0,
            pl2_enabled: m.pl2_reg & MMIO_ENABLE_BIT != 0,
        })
    }

    pub(super) fn planned(mut self, plan: &preysense_driver::msr::MaskedPowerLimitPlan) -> Self {
        self.msr_610 = plan.msr_target().unwrap_or(self.msr_610);
        if let Some(m) = &mut self.mmio {
            let (reg1, reg2) = plan.mmio_targets();
            m.pl1_reg = reg1.unwrap_or(m.pl1_reg);
            m.pl2_reg = reg2.unwrap_or(m.pl2_reg);
        }
        self
    }

    pub(super) fn effective(&self) -> CpuLimitReading {
        let msr = self.msr();
        let Some(mut result) = self.mmio() else {
            return msr;
        };
        if msr.pl1_enabled && (!result.pl1_enabled || msr.pl1_watts < result.pl1_watts) {
            result.pl1_watts = msr.pl1_watts;
            result.pl1_enabled = true;
        }
        if msr.pl2_enabled && (!result.pl2_enabled || msr.pl2_watts < result.pl2_watts) {
            result.pl2_watts = msr.pl2_watts;
            result.pl2_enabled = true;
        }
        result
    }

    pub(super) fn command_readback(
        &self,
        msr_updated: bool,
        mmio_updated: bool,
    ) -> serde_json::Value {
        let effective = self.effective();
        let tau = self.mmio.map_or_else(
            || (self.msr_610 & MSR_610_PL1_TIME_MASK) >> MSR_610_PL1_TIME_SHIFT,
            |m| u64::from((m.pl1_reg & MMIO_TIME_MASK) >> MMIO_TIME_SHIFT),
        );
        serde_json::json!({
            "pl1_watts": effective.pl1_watts, "pl2_watts": effective.pl2_watts,
            "tau_raw": tau, "msr_updated": msr_updated, "mmio_updated": mmio_updated,
        })
    }

    fn readback_json(&self) -> serde_json::Value {
        let entry = |r: CpuLimitReading| {
            serde_json::json!({
                "pl1_watts": r.pl1_watts,
                "pl2_watts": r.pl2_watts,
                "tau_seconds": r.tau_seconds,
                "pl1_enabled": r.pl1_enabled,
                "pl2_enabled": r.pl2_enabled,
            })
        };
        serde_json::json!({
            "msr": entry(self.msr()),
            "mmio": self.mmio().map(entry),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameCpuLimitRestore {
    AlreadyRestored,
    Restored {
        msr_written: bool,
        mmio_written: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameCpuLimitRestoreError {
    /// Nothing was written.
    Unreadable(&'static str),
    /// Nothing was written.
    Locked(&'static str),
    /// Nothing was written; the MCHBAR base differs from capture (including appearing or
    /// disappearing), so MMIO ownership cannot be proven.
    BaselineMismatch,
    /// A write did not verify. `rolled_back` reports whether the pre-restore registers
    /// were rewritten and verified.
    NotApplied { rolled_back: bool },
}

impl GameCpuLimitRestoreError {
    #[must_use]
    pub fn status(&self) -> &'static str {
        match self {
            Self::Unreadable(s) | Self::Locked(s) => s,
            Self::BaselineMismatch => {
                "CPU power registers moved since the game baseline was captured."
            }
            Self::NotApplied { rolled_back: true } => {
                "Game CPU limits could not be restored. Previous values were kept."
            }
            Self::NotApplied { rolled_back: false } => {
                "Game CPU limits could not be restored, and rollback was incomplete."
            }
        }
    }
}

fn splice_u64(current: u64, baseline: u64, mask: u64) -> u64 {
    (current & !mask) | (baseline & mask)
}

fn splice_u32(current: u32, baseline: u32, mask: u32) -> u32 {
    (current & !mask) | (baseline & mask)
}

/// Restores `fields` from `baseline` into MSR and MMIO independently, leaving every other
/// bit at its current value. All lock and identity checks run before the first write; a
/// write that fails readback rolls back every register touched by this call.
pub fn restore_game_cpu_limits_on(
    backend: &dyn CpuDriverBackend,
    baseline: &GameCpuLimits,
    fields: GameCpuLimitFields,
    mchbar_base: Option<u64>,
) -> Result<GameCpuLimitRestore, GameCpuLimitRestoreError> {
    restore_owned_limits(backend, baseline, fields, fields, mchbar_base)
}

fn restore_owned_limits(
    backend: &dyn CpuDriverBackend,
    baseline: &GameCpuLimits,
    msr_fields: GameCpuLimitFields,
    mmio_fields: GameCpuLimitFields,
    mchbar_base: Option<u64>,
) -> Result<GameCpuLimitRestore, GameCpuLimitRestoreError> {
    if msr_fields.is_empty() && mmio_fields.is_empty() {
        return Ok(GameCpuLimitRestore::AlreadyRestored);
    }
    if !backend.is_initialized() {
        return Err(GameCpuLimitRestoreError::Unreadable(
            "CPU driver is not ready.",
        ));
    }
    let Some(msr_now) = backend.read_msr(MSR_PKG_POWER_LIMIT) else {
        return Err(GameCpuLimitRestoreError::Unreadable(
            "Could not read MSR_PKG_POWER_LIMIT (0x610).",
        ));
    };
    let msr_target = splice_u64(msr_now, baseline.msr_610, msr_fields.msr_mask());
    let write_msr = msr_target != msr_now;
    if write_msr && msr_now & MSR_610_LOCK_BIT != 0 {
        return Err(GameCpuLimitRestoreError::Locked(
            "CPU power limits are locked in BIOS.",
        ));
    }

    if baseline.mmio.map(|m| m.mchbar_base) != mchbar_base.filter(|b| *b != 0) {
        return Err(GameCpuLimitRestoreError::BaselineMismatch);
    }
    let mmio = match baseline.mmio {
        None => None,
        Some(m) => {
            let (Some(r1), Some(r2)) = (
                backend.read_physical_dword(m.mchbar_base + MMIO_PL1_OFFSET),
                backend.read_physical_dword(m.mchbar_base + MMIO_PL2_OFFSET),
            ) else {
                return Err(GameCpuLimitRestoreError::Unreadable(
                    "Could not read MCHBAR power limits.",
                ));
            };
            let (mask1, mask2) = mmio_fields.mmio_masks();
            let t1 = splice_u32(r1, m.pl1_reg, mask1);
            let t2 = splice_u32(r2, m.pl2_reg, mask2);
            if (t1 != r1 || t2 != r2) && r2 & MMIO_PL_LOCK_BIT != 0 {
                return Err(GameCpuLimitRestoreError::Locked(
                    "CPU power limits are locked in hardware.",
                ));
            }
            Some((m.mchbar_base, r1, r2, t1, t2))
        }
    };
    let write_mmio = mmio.is_some_and(|(_, r1, r2, t1, t2)| t1 != r1 || t2 != r2);
    if !write_msr && !write_mmio {
        return Ok(GameCpuLimitRestore::AlreadyRestored);
    }

    if write_msr {
        let verified = backend.write_msr(MSR_PKG_POWER_LIMIT, msr_target)
            && backend
                .read_msr(MSR_PKG_POWER_LIMIT)
                .is_some_and(|rb| rb & MSR_610_WRITABLE_MASK == msr_target & MSR_610_WRITABLE_MASK);
        if !verified {
            let rolled_back = CpuPowerLimitController::rollback_msr_verified(backend, msr_now);
            return Err(GameCpuLimitRestoreError::NotApplied { rolled_back });
        }
    }

    if let Some((base, r1, r2, t1, t2)) = mmio.filter(|_| write_mmio) {
        let first_ok = t1 == r1 || backend.write_physical_dword(base + MMIO_PL1_OFFSET, t1);
        let verified = first_ok
            && (t2 == r2 || backend.write_physical_dword(base + MMIO_PL2_OFFSET, t2))
            && (t1 == r1 || backend.read_physical_dword(base + MMIO_PL1_OFFSET) == Some(t1))
            && (t2 == r2 || backend.read_physical_dword(base + MMIO_PL2_OFFSET) == Some(t2));
        if !verified {
            let (reg1_ok, reg2_ok) = CpuPowerLimitController::rollback_mmio_fields(
                backend,
                base,
                (t1 != r1).then_some(r1),
                (first_ok && t2 != r2).then_some(r2),
            );
            let msr_ok =
                !write_msr || CpuPowerLimitController::rollback_msr_verified(backend, msr_now);
            return Err(GameCpuLimitRestoreError::NotApplied {
                rolled_back: reg1_ok && reg2_ok && msr_ok,
            });
        }
    }

    Ok(GameCpuLimitRestore::Restored {
        msr_written: write_msr,
        mmio_written: write_mmio,
    })
}

impl ProductionHardwareBackend {
    /// Reads the pre-game CPU limit registers. Opens the driver if needed; never writes.
    pub fn capture_game_cpu_limits(&mut self) -> Result<GameCpuLimits, HardwareBackendError> {
        let permit = self.acquire_transport(TransportDomain::Driver)?;
        let driver = match self.ensure_driver() {
            Ok(d) => d,
            Err(e) => {
                permit.complete_err(self.monotonic_ms());
                return Err(e);
            }
        };
        let mchbar = self.resolve_mchbar_base(driver.as_ref());
        match GameCpuLimits::read(driver.as_ref(), mchbar) {
            Ok(mut limits) => {
                limits.writes = self.baselines.limit_writes;
                permit.complete_ok(self.monotonic_ms());
                Ok(limits)
            }
            Err(e) => {
                permit.complete_err(self.monotonic_ms());
                Err(HardwareBackendError::TemporarilyUnavailable(e))
            }
        }
    }

    /// Restores the game-owned `fields` from `baseline`. Session shutdown baselines are
    /// left untouched so `ShutdownAndRestore` still returns to the pre-app registers.
    pub fn restore_game_cpu_limits(
        &mut self,
        request_id: RequestId,
        generation: StateGeneration,
        baseline: &GameCpuLimits,
        fields: GameCpuLimitFields,
    ) -> CommandResult<serde_json::Value> {
        if fields.is_empty() {
            return CommandResult::no_op(request_id, generation, None);
        }
        let permit = match self.acquire_transport(TransportDomain::Driver) {
            Ok(p) => p,
            Err(e) => return backend_err_to_result(request_id, generation, e),
        };
        let driver = match self.ensure_driver() {
            Ok(d) => d,
            Err(e) => {
                permit.complete_err(self.monotonic_ms());
                return backend_err_to_result(request_id, generation, e);
            }
        };
        let mchbar = self.resolve_mchbar_base(driver.as_ref());
        let (msr, mmio) = self.baselines.limit_writes.since(baseline.writes, fields);
        let outcome = restore_owned_limits(driver.as_ref(), baseline, msr, mmio, mchbar);
        if outcome.is_ok() {
            // Relinquish restored fields. A later firmware change must survive both
            // a repeated game restore and shutdown. Preserve pre-game ownership.
            let writes = &mut self.baselines.limit_writes;
            for (i, field) in LIMIT_FIELDS.into_iter().enumerate() {
                if field.msr_mask() & fields.msr_mask() != 0 {
                    writes.msr[i] = baseline.writes.msr[i];
                    writes.mmio[i] = baseline.writes.mmio[i];
                }
            }
            if self
                .baselines
                .cpu_limits
                .is_some_and(|base| base.writes == *writes)
            {
                self.baselines.cpu_limits = None;
            }
        }
        let readback = GameCpuLimits::read(driver.as_ref(), mchbar)
            .ok()
            .map(|now| now.readback_json());
        let error = match &outcome {
            Ok(_) => {
                permit.complete_ok(self.monotonic_ms());
                None
            }
            Err(e) => {
                permit.complete_err(self.monotonic_ms());
                Some(e.status().to_string())
            }
        };
        if !matches!(outcome, Ok(GameCpuLimitRestore::AlreadyRestored)) {
            self.record_single_tx(
                request_id,
                generation,
                "game_cpu_power_limits",
                "cpu",
                "Restore game-owned MSR 0x610 + MCHBAR MMIO power-limit fields",
                StepRecoveryKind::RestoreCapturedValue,
                error.is_none(),
                error,
            );
        }
        match outcome {
            Ok(GameCpuLimitRestore::AlreadyRestored) => {
                CommandResult::no_op(request_id, generation, readback)
            }
            Ok(GameCpuLimitRestore::Restored { .. }) => {
                CommandResult::applied(request_id, generation, readback)
            }
            Err(e @ GameCpuLimitRestoreError::Unreadable(_)) => {
                CommandResult::temp_unavailable(request_id, generation, e.status())
            }
            Err(e @ GameCpuLimitRestoreError::Locked(_)) => {
                CommandResult::rejected(request_id, generation, e.status())
            }
            Err(e @ GameCpuLimitRestoreError::BaselineMismatch) => {
                CommandResult::failed(request_id, generation, e.status())
            }
            Err(e @ GameCpuLimitRestoreError::NotApplied { rolled_back: true }) => {
                CommandResult::failed(request_id, generation, e.status())
            }
            Err(e @ GameCpuLimitRestoreError::NotApplied { rolled_back: false }) => {
                CommandResult::partial_failure(request_id, generation, readback, e.status())
            }
        }
    }
}

impl HardwareRuntime {
    /// Captures independent MSR and MMIO CPU limit baselines before a game's first write.
    pub fn capture_game_cpu_limits(&mut self) -> Result<GameCpuLimits, HardwareBackendError> {
        self.coordinator.backend_mut().capture_game_cpu_limits()
    }

    /// Restores only the game-owned CPU limit fields from `baseline`, per register.
    pub fn restore_game_cpu_limits(
        &mut self,
        request_id: RequestId,
        baseline: &GameCpuLimits,
        fields: GameCpuLimitFields,
    ) -> CommandResult<serde_json::Value> {
        let generation = self.coordinator.state().generation;
        let res = self
            .coordinator
            .backend_mut()
            .restore_game_cpu_limits(request_id, generation, baseline, fields);
        self.finish_extended_result(res)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, HashSet};

    const BASE: u64 = 0xFED1_0000;
    // 1/8 W power unit, 1/1024 s time unit.
    const UNITS: u64 = 0x000A_0E03;
    const MSR_UNRELATED: u64 = 1 << 50;
    const MMIO_UNRELATED: u32 = 1 << 30;

    struct FakeCpu {
        msrs: RefCell<HashMap<u32, u64>>,
        dwords: RefCell<HashMap<u64, u32>>,
        stuck_dwords: HashSet<u64>,
        writes: Cell<u32>,
    }

    impl FakeCpu {
        fn phn16s() -> Self {
            let msr = 680 // 85 W
                | MSR_610_PL1_ENABLE_BIT
                | (0x6E << MSR_610_PL1_TIME_SHIFT)
                | (920 << 32) // 115 W
                | MSR_610_PL2_ENABLE_BIT
                | MSR_UNRELATED;
            let reg1 = 520 // 65 W
                | MMIO_ENABLE_BIT
                | (0x50 << MMIO_TIME_SHIFT)
                | MMIO_UNRELATED;
            let reg2 = 920 | MMIO_ENABLE_BIT; // 115 W
            Self {
                msrs: RefCell::new(HashMap::from([
                    (MSR_RAPL_POWER_UNIT, UNITS),
                    (MSR_PKG_POWER_LIMIT, msr),
                ])),
                dwords: RefCell::new(HashMap::from([
                    (BASE + MMIO_PL1_OFFSET, reg1),
                    (BASE + MMIO_PL2_OFFSET, reg2),
                ])),
                stuck_dwords: HashSet::new(),
                writes: Cell::new(0),
            }
        }

        fn msr(&self) -> u64 {
            self.msrs.borrow()[&MSR_PKG_POWER_LIMIT]
        }

        fn reg(&self, offset: u64) -> u32 {
            self.dwords.borrow()[&(BASE + offset)]
        }

        fn game_write(&self, pl1: i32, pl2: i32, tau: f64) {
            let tx = CpuPowerLimitController::execute_combined_transaction(
                self, BASE, pl1, pl2, true, tau, None, None, false,
            );
            assert!(tx.success, "{}", tx.status);
        }
    }

    impl CpuDriverBackend for FakeCpu {
        fn is_initialized(&self) -> bool {
            true
        }
        fn read_msr(&self, msr: u32) -> Option<u64> {
            self.msrs.borrow().get(&msr).copied()
        }
        fn write_msr(&self, msr: u32, value: u64) -> bool {
            self.writes.set(self.writes.get() + 1);
            self.msrs.borrow_mut().insert(msr, value);
            true
        }
        fn read_physical_dword(&self, addr: u64) -> Option<u32> {
            self.dwords.borrow().get(&addr).copied()
        }
        fn write_physical_dword(&self, addr: u64, value: u32) -> bool {
            self.writes.set(self.writes.get() + 1);
            if !self.stuck_dwords.contains(&addr) {
                self.dwords.borrow_mut().insert(addr, value);
            }
            true
        }
        fn try_read_mchbar(&self) -> Option<u64> {
            Some(BASE)
        }
    }

    fn capture(cpu: &FakeCpu) -> GameCpuLimits {
        GameCpuLimits::read(cpu, Some(BASE)).expect("capture")
    }

    #[test]
    fn capture_decodes_msr_and_mmio_independently() {
        let cpu = FakeCpu::phn16s();
        let base = capture(&cpu);
        let msr = base.msr();
        let mmio = base.mmio().expect("mmio");
        assert_eq!((msr.pl1_watts, msr.pl2_watts), (85, 115));
        assert_eq!((mmio.pl1_watts, mmio.pl2_watts), (65, 115));
        assert!(msr.pl1_enabled && msr.pl2_enabled && mmio.pl1_enabled && mmio.pl2_enabled);
        assert_ne!(msr.tau_seconds, mmio.tau_seconds);
    }

    #[test]
    fn capture_requires_mmio_when_mchbar_resolves() {
        let cpu = FakeCpu::phn16s();
        cpu.dwords.borrow_mut().remove(&(BASE + MMIO_PL2_OFFSET));
        assert!(GameCpuLimits::read(&cpu, Some(BASE)).is_err());
        assert!(GameCpuLimits::read(&cpu, None).unwrap().mmio().is_none());
    }

    #[test]
    fn restore_all_returns_each_register_to_its_own_baseline() {
        let cpu = FakeCpu::phn16s();
        let (msr0, r1, r2) = (
            cpu.msr(),
            cpu.reg(MMIO_PL1_OFFSET),
            cpu.reg(MMIO_PL2_OFFSET),
        );
        let base = capture(&cpu);
        cpu.game_write(100, 140, 56.0);
        assert_eq!(capture(&cpu).mmio().unwrap().pl1_watts, 100);

        let out = restore_game_cpu_limits_on(&cpu, &base, GameCpuLimitFields::ALL, Some(BASE));
        assert_eq!(
            out,
            Ok(GameCpuLimitRestore::Restored {
                msr_written: true,
                mmio_written: true
            })
        );
        assert_eq!(cpu.msr(), msr0);
        assert_eq!(cpu.reg(MMIO_PL1_OFFSET), r1);
        assert_eq!(cpu.reg(MMIO_PL2_OFFSET), r2);
        let now = capture(&cpu);
        assert_eq!(now.msr().pl1_watts, 85);
        assert_eq!(now.mmio().unwrap().pl1_watts, 65);
    }

    #[test]
    fn restore_touches_only_owned_fields() {
        let cpu = FakeCpu::phn16s();
        let base = capture(&cpu);
        cpu.game_write(100, 140, 56.0);
        let game = capture(&cpu);

        let pl2_only = GameCpuLimitFields {
            pl2: true,
            ..GameCpuLimitFields::NONE
        };
        restore_game_cpu_limits_on(&cpu, &base, pl2_only, Some(BASE)).unwrap();
        let now = capture(&cpu);
        assert_eq!(now.msr().pl2_watts, 115);
        assert_eq!(now.mmio().unwrap().pl2_watts, 115);
        assert_eq!(now.msr().pl1_watts, 100);
        assert_eq!(now.mmio().unwrap().pl1_watts, 100);
        assert_eq!(now.msr().tau_seconds, game.msr().tau_seconds);
        assert_eq!(
            now.mmio().unwrap().tau_seconds,
            game.mmio().unwrap().tau_seconds
        );
    }

    #[test]
    fn restore_preserves_unowned_bits_changed_during_session() {
        let cpu = FakeCpu::phn16s();
        let base = capture(&cpu);
        cpu.game_write(100, 140, 56.0);
        let msr_mid = cpu.msr() | preysense_driver::msr::MSR_610_PL1_CLAMP_BIT;
        cpu.msrs.borrow_mut().insert(MSR_PKG_POWER_LIMIT, msr_mid);
        let reg1_mid = cpu.reg(MMIO_PL1_OFFSET) & !MMIO_UNRELATED;
        cpu.dwords
            .borrow_mut()
            .insert(BASE + MMIO_PL1_OFFSET, reg1_mid);

        restore_game_cpu_limits_on(&cpu, &base, GameCpuLimitFields::ALL, Some(BASE)).unwrap();
        assert_ne!(cpu.msr() & preysense_driver::msr::MSR_610_PL1_CLAMP_BIT, 0);
        assert_ne!(cpu.msr() & MSR_UNRELATED, 0);
        assert_eq!(cpu.reg(MMIO_PL1_OFFSET) & MMIO_UNRELATED, 0);
        assert_eq!(capture(&cpu).mmio().unwrap().pl1_watts, 65);
    }

    #[test]
    fn restore_skips_redundant_writes() {
        let cpu = FakeCpu::phn16s();
        let base = capture(&cpu);
        cpu.game_write(100, 140, 56.0);
        restore_game_cpu_limits_on(&cpu, &base, GameCpuLimitFields::ALL, Some(BASE)).unwrap();
        let writes = cpu.writes.get();
        let out = restore_game_cpu_limits_on(&cpu, &base, GameCpuLimitFields::ALL, Some(BASE));
        assert_eq!(out, Ok(GameCpuLimitRestore::AlreadyRestored));
        assert_eq!(
            restore_game_cpu_limits_on(&cpu, &base, GameCpuLimitFields::NONE, Some(BASE)),
            Ok(GameCpuLimitRestore::AlreadyRestored)
        );
        assert_eq!(cpu.writes.get(), writes);
    }

    #[test]
    fn failed_pl2_only_restore_does_not_rewrite_pl1() {
        let mut cpu = FakeCpu::phn16s();
        let base = capture(&cpu);
        cpu.game_write(100, 140, 56.0);
        cpu.stuck_dwords.insert(BASE + MMIO_PL2_OFFSET);
        cpu.writes.set(0);
        let pl2 = GameCpuLimitFields {
            pl2: true,
            ..GameCpuLimitFields::NONE
        };
        assert_eq!(
            restore_owned_limits(&cpu, &base, GameCpuLimitFields::NONE, pl2, Some(BASE)),
            Err(GameCpuLimitRestoreError::NotApplied { rolled_back: true })
        );
        assert_eq!(cpu.writes.get(), 2, "PL2 attempt and PL2 rollback only");
    }

    #[test]
    fn mmio_readback_failure_rolls_back_both_registers() {
        let mut cpu = FakeCpu::phn16s();
        let base = capture(&cpu);
        cpu.game_write(100, 140, 56.0);
        let (msr_game, r1_game, r2_game) = (
            cpu.msr(),
            cpu.reg(MMIO_PL1_OFFSET),
            cpu.reg(MMIO_PL2_OFFSET),
        );
        cpu.stuck_dwords.insert(BASE + MMIO_PL1_OFFSET);

        let out = restore_game_cpu_limits_on(&cpu, &base, GameCpuLimitFields::ALL, Some(BASE));
        assert_eq!(
            out,
            Err(GameCpuLimitRestoreError::NotApplied { rolled_back: true })
        );
        assert_eq!(cpu.msr(), msr_game);
        assert_eq!(cpu.reg(MMIO_PL1_OFFSET), r1_game);
        assert_eq!(cpu.reg(MMIO_PL2_OFFSET), r2_game);
    }

    #[test]
    fn locks_and_moved_mchbar_reject_before_any_write() {
        let cpu = FakeCpu::phn16s();
        let base = capture(&cpu);
        cpu.game_write(100, 140, 56.0);
        let writes = cpu.writes.get();

        let moved =
            restore_game_cpu_limits_on(&cpu, &base, GameCpuLimitFields::ALL, Some(BASE + 0x1000));
        assert_eq!(moved, Err(GameCpuLimitRestoreError::BaselineMismatch));

        let reg2 = cpu.reg(MMIO_PL2_OFFSET) | MMIO_PL_LOCK_BIT;
        cpu.dwords.borrow_mut().insert(BASE + MMIO_PL2_OFFSET, reg2);
        let mmio_locked =
            restore_game_cpu_limits_on(&cpu, &base, GameCpuLimitFields::ALL, Some(BASE));
        assert!(matches!(
            mmio_locked,
            Err(GameCpuLimitRestoreError::Locked(_))
        ));
        assert_eq!(cpu.reg(MMIO_PL2_OFFSET), reg2);

        let msr = cpu.msr() | MSR_610_LOCK_BIT;
        cpu.msrs.borrow_mut().insert(MSR_PKG_POWER_LIMIT, msr);
        let msr_locked =
            restore_game_cpu_limits_on(&cpu, &base, GameCpuLimitFields::ALL, Some(BASE));
        assert!(matches!(
            msr_locked,
            Err(GameCpuLimitRestoreError::Locked(_))
        ));
        assert_eq!(cpu.writes.get(), writes);
    }

    #[test]
    fn msr_only_baseline_restores_msr_without_mchbar() {
        let cpu = FakeCpu::phn16s();
        let base = GameCpuLimits::read(&cpu, None).unwrap();
        let tx = CpuPowerLimitController::execute_combined_transaction(
            &cpu, 0, 100, 140, true, 56.0, None, None, false,
        );
        assert!(tx.success && !tx.mmio_updated);
        let writes = cpu.writes.get();
        assert_eq!(
            restore_game_cpu_limits_on(&cpu, &base, GameCpuLimitFields::ALL, Some(BASE)),
            Err(GameCpuLimitRestoreError::BaselineMismatch)
        );
        assert_eq!(cpu.writes.get(), writes);
        restore_game_cpu_limits_on(&cpu, &base, GameCpuLimitFields::ALL, None).unwrap();
        assert_eq!(GameCpuLimits::read(&cpu, None).unwrap().msr().pl1_watts, 85);
        assert_eq!(capture(&cpu).mmio().unwrap().pl1_watts, 65);
    }
}
