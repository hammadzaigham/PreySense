//! Offline PHN16-71 ZGRJ normal-branch replay. Both fans see the same effective
//! EC temperatures, but each evaluates its own record and counters. This is
//! distinct from the shared-stage ZBJ-KQ simulator and issues no host commands.

use super::{CompassFanReference, CompassFanStage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FanState {
    pub stage: usize,
    pub rise_count: u8,
    pub fall_count: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CoolingState {
    pub cpu: FanState,
    pub gpu: FanState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoolingTargets {
    pub cpu_stage: usize,
    pub gpu_stage: usize,
    pub cpu_rpm: i32,
    pub gpu_rpm: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickResult {
    pub state: CoolingState,
    pub targets: CoolingTargets,
}

#[derive(Clone, Copy)]
enum Direction {
    Rise,
    Fall,
    Hold,
}

impl Direction {
    fn for_record(row: &CompassFanStage, cpu: u8, gpu: u8) -> Self {
        let (cpu, gpu) = (i32::from(cpu), i32::from(gpu));
        if cpu >= row.cpu_rise || gpu >= row.gpu_rise {
            Self::Rise
        } else if cpu <= row.cpu_fall && gpu <= row.gpu_fall {
            Self::Fall
        } else {
            Self::Hold
        }
    }

    fn next_stage(self, row: &CompassFanStage, rise_count: u8, fall_count: u8) -> usize {
        let ready = |count: u8| {
            row.transition_counter == 0xff || i32::from(count) >= row.transition_counter
        };
        match self {
            Self::Rise if ready(rise_count) => row
                .index
                .saturating_add(1)
                .min(CompassFanReference::STAGE_COUNT - 1),
            Self::Fall if ready(fall_count) => row.index.saturating_sub(1),
            _ => row.index,
        }
    }

    fn advance(self, row: &CompassFanStage, previous: FanState) -> FanState {
        let (rise_count, fall_count) = match self {
            Self::Rise => (previous.rise_count.saturating_add(1), 0),
            Self::Fall => (0, previous.fall_count.saturating_add(1)),
            Self::Hold => (0, 0),
        };
        let stage = self.next_stage(row, rise_count, fall_count);
        if stage != previous.stage {
            FanState {
                stage,
                ..FanState::default()
            }
        } else {
            FanState {
                stage,
                rise_count,
                fall_count,
            }
        }
    }
}

#[derive(Debug)]
pub struct CompassFanTransition;

impl CompassFanTransition {
    /// Evaluate supplied counts as-is, without advancing either counter.
    pub fn evaluate_stage(
        row: &CompassFanStage,
        cpu_temperature: u8,
        gpu_temperature: u8,
        rise_count: u8,
        fall_count: u8,
    ) -> usize {
        Direction::for_record(row, cpu_temperature, gpu_temperature)
            .next_stage(row, rise_count, fall_count)
    }

    pub fn evaluate(
        table: &[CompassFanStage],
        cpu: FanState,
        gpu: FanState,
        cpu_temperature: u8,
        gpu_temperature: u8,
    ) -> Result<CoolingTargets, &'static str> {
        let (cpu_row, gpu_row) = current_rows(table, cpu, gpu)?;
        let evaluate = |row, fan: FanState| {
            Self::evaluate_stage(
                row,
                cpu_temperature,
                gpu_temperature,
                fan.rise_count,
                fan.fall_count,
            )
        };
        Ok(targets(
            table,
            evaluate(cpu_row, cpu),
            evaluate(gpu_row, gpu),
        ))
    }

    /// Replay one external evaluation. Consecutive qualifying ticks are a
    /// simulation convention. Firmware counter lifetime and cadence are unverified.
    pub fn advance_tick(
        table: &[CompassFanStage],
        state: CoolingState,
        cpu_temperature: u8,
        gpu_temperature: u8,
    ) -> Result<TickResult, &'static str> {
        let (cpu_row, gpu_row) = current_rows(table, state.cpu, state.gpu)?;
        let advance = |row, fan| {
            Direction::for_record(row, cpu_temperature, gpu_temperature).advance(row, fan)
        };
        let cpu = advance(cpu_row, state.cpu);
        let gpu = advance(gpu_row, state.gpu);
        Ok(TickResult {
            state: CoolingState { cpu, gpu },
            targets: targets(table, cpu.stage, gpu.stage),
        })
    }
}

fn current_rows(
    table: &[CompassFanStage],
    cpu: FanState,
    gpu: FanState,
) -> Result<(&CompassFanStage, &CompassFanStage), &'static str> {
    if table.len() != CompassFanReference::STAGE_COUNT {
        return Err("Expected eleven ZGRJ stages.");
    }
    // The decoder enforces row identity. Also guard caller-constructed records
    // before using their indices to select the next targets.
    let current = |fan: FanState| table.get(fan.stage).filter(|row| row.index == fan.stage);
    Ok((
        current(cpu).ok_or("Invalid ZGRJ CPU stage.")?,
        current(gpu).ok_or("Invalid ZGRJ GPU stage.")?,
    ))
}

fn targets(table: &[CompassFanStage], cpu_stage: usize, gpu_stage: usize) -> CoolingTargets {
    CoolingTargets {
        cpu_stage,
        gpu_stage,
        cpu_rpm: table[cpu_stage].cpu_target_rpm,
        gpu_rpm: table[gpu_stage].gpu_target_rpm,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn performance() -> Vec<CompassFanStage> {
        let slot = CompassFanReference::factory_slot_for_mode(0x04).unwrap();
        CompassFanReference::load_table(slot).unwrap()
    }

    fn fan(stage: usize, rise_count: u8, fall_count: u8) -> FanState {
        FanState {
            stage,
            rise_count,
            fall_count,
        }
    }

    #[test]
    fn thresholds_and_counts_are_inclusive_and_rise_takes_precedence() {
        let table = CompassFanReference::load_table(0).unwrap();
        for (stage, cpu, gpu, rise, fall, expected) in [
            (0, 15, 20, 0, 0, 1),
            (0, 10, 58, 0, 0, 1),
            (1, 55, 30, 9, 10, 1),
            (1, 55, 30, 10, 0, 2),
            (1, 30, 61, 11, 0, 2),
            (1, 1, 53, 10, 9, 1),
            (1, 1, 53, 0, 10, 0),
            (1, 1, 54, 0, 10, 1),
            (1, 2, 53, 0, 10, 1),
            (10, 127, 20, 0, 0, 10),
            // Both conditions match on this factory record.
            (9, 127, 127, 0, 0, 10),
        ] {
            assert_eq!(
                CompassFanTransition::evaluate_stage(&table[stage], cpu, gpu, rise, fall),
                expected,
                "stage {stage}, temperatures {cpu}/{gpu}, counts {rise}/{fall}"
            );
        }
    }

    #[test]
    fn immediate_performance_terminal_entry_and_retreat() {
        let table = performance();
        for (stage, gpu, expected) in [(9, 82, 10), (10, 78, 10), (10, 77, 9)] {
            assert_eq!(
                CompassFanTransition::evaluate_stage(&table[stage], 65, gpu, 0, 0),
                expected
            );
        }
    }

    #[test]
    fn evaluation_uses_independent_counts_and_matches_each_fans_target() {
        let table = performance();
        for (rise, fall, cpu_stage, gpu_stage, cpu_rpm, gpu_rpm) in [
            (10, 5, 2, 6, 1900, 2700),
            (9, 5, 1, 6, 1750, 2700),
            (10, 4, 2, 7, 1900, 3050),
        ] {
            assert_eq!(
                CompassFanTransition::evaluate(&table, fan(1, rise, 0), fan(7, 0, fall), 55, 64),
                Ok(CoolingTargets {
                    cpu_stage,
                    gpu_stage,
                    cpu_rpm,
                    gpu_rpm
                })
            );
        }
    }

    #[test]
    fn tick_counts_before_testing_and_resets_on_change_or_interruption() {
        let table = performance();
        let tick =
            |state, cpu, gpu| CompassFanTransition::advance_tick(&table, state, cpu, gpu).unwrap();
        let start = CoolingState {
            cpu: fan(1, 8, 3),
            gpu: fan(7, 2, 4),
        };
        let first = tick(start, 55, 64);
        assert_eq!(
            first.state,
            CoolingState {
                cpu: fan(1, 9, 0),
                gpu: fan(6, 0, 0)
            }
        );
        assert_eq!(
            first.targets,
            CoolingTargets {
                cpu_stage: 1,
                gpu_stage: 6,
                cpu_rpm: 1750,
                gpu_rpm: 2700
            }
        );
        assert_eq!(tick(first.state, 55, 64).state.cpu, fan(2, 0, 0));
        let interrupted = tick(first.state, 30, 55);
        assert_eq!(interrupted.state.cpu, fan(1, 0, 0));
        assert_eq!(tick(interrupted.state, 55, 64).state.cpu, fan(1, 1, 0));
        let reversed = tick(first.state, 1, 50);
        assert_eq!(reversed.state.cpu, fan(1, 0, 1));
        assert_eq!(tick(reversed.state, 55, 64).state.cpu, fan(1, 1, 0));
    }

    #[test]
    fn clamped_stages_retain_saturating_counts() {
        let table = performance();
        let start = CoolingState {
            cpu: fan(10, 254, 0),
            gpu: fan(0, 0, 254),
        };
        for (cpu, gpu, expected) in [
            (
                127,
                78,
                CoolingState {
                    cpu: fan(10, 255, 0),
                    gpu: fan(1, 0, 0),
                },
            ),
            (
                0,
                0,
                CoolingState {
                    cpu: fan(9, 0, 0),
                    gpu: fan(0, 0, 255),
                },
            ),
        ] {
            let first = CompassFanTransition::advance_tick(&table, start, cpu, gpu).unwrap();
            assert_eq!(first.state, expected);
            let again = CompassFanTransition::advance_tick(&table, first.state, cpu, gpu).unwrap();
            assert_eq!(again.state.cpu.rise_count, expected.cpu.rise_count);
            assert_eq!(again.state.gpu.fall_count, expected.gpu.fall_count);
        }
    }

    #[test]
    fn both_entry_points_reject_bad_lengths_and_invalid_current_records() {
        let mut table = performance();
        let check = |rows: &[CompassFanStage], cpu, gpu, error| {
            let state = CoolingState {
                cpu: fan(cpu, 0, 0),
                gpu: fan(gpu, 0, 0),
            };
            assert_eq!(
                CompassFanTransition::evaluate(rows, state.cpu, state.gpu, 0, 0),
                Err(error)
            );
            assert_eq!(
                CompassFanTransition::advance_tick(rows, state, 0, 0),
                Err(error)
            );
        };
        check(&table[..10], 0, 0, "Expected eleven ZGRJ stages.");
        check(&table, 11, 0, "Invalid ZGRJ CPU stage.");
        check(&table, 0, usize::MAX, "Invalid ZGRJ GPU stage.");
        table[1].index = usize::MAX;
        check(&table, 1, 0, "Invalid ZGRJ CPU stage.");
        check(&table, 0, 1, "Invalid ZGRJ GPU stage.");
        table.push(table[0].clone());
        check(&table, 0, 0, "Expected eleven ZGRJ stages.");
    }
}
