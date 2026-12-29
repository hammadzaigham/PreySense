//! Coalesced manual mode switch scheduler matching `ManualModeScheduler.cs`
//! and `AcerOperatingModeTiming.cs` (2000 ms settle window).

use preysense_contracts::PowerMode;

pub const MODE_TRANSITION_SETTLE_MS: u64 = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeSchedulerAction {
    Idle,
    ApplyNow {
        mode: PowerMode,
        overlap_cooldown: bool,
    },
    WaitCooldown {
        until_ms: u64,
    },
}

/// Deterministic state machine: applies the first selection immediately and
/// coalesces later selections during the fixed 2000 ms EC settle window.
#[derive(Debug, Default)]
pub struct ManualModeSchedulerState {
    active: bool,
    stopped: bool,
    pending: Option<PowerMode>,
    in_flight: Option<PowerMode>,
    cooldown_until_ms: Option<u64>,
    first_in_burst: bool,
}

impl ManualModeSchedulerState {
    pub const fn new() -> Self {
        Self {
            active: false,
            stopped: false,
            pending: None,
            in_flight: None,
            cooldown_until_ms: None,
            first_in_burst: true,
        }
    }

    pub const fn is_pending(&self) -> bool {
        self.active
    }

    pub const fn pending_mode(&self) -> Option<PowerMode> {
        self.pending
    }

    pub const fn in_flight_mode(&self) -> Option<PowerMode> {
        self.in_flight
    }

    pub const fn cooldown_deadline_ms(&self) -> Option<u64> {
        if self.active && self.in_flight.is_none() && self.pending.is_some() {
            self.cooldown_until_ms
        } else {
            None
        }
    }

    pub fn stop(&mut self) {
        self.stopped = true;
        self.cancel();
    }

    pub fn cancel(&mut self) {
        self.active = false;
        self.pending = None;
        self.in_flight = None;
        self.cooldown_until_ms = None;
        self.first_in_burst = true;
    }

    pub fn request(&mut self, mode: PowerMode, now_ms: u64) -> ModeSchedulerAction {
        if self.stopped {
            return ModeSchedulerAction::Idle;
        }
        self.pending = Some(mode);
        if self.active {
            if let Some(until) = self.cooldown_until_ms {
                if now_ms < until {
                    return ModeSchedulerAction::WaitCooldown { until_ms: until };
                }
                if self.in_flight.is_none() {
                    self.cooldown_until_ms = None;
                    return self.take_next_action(now_ms);
                }
            } else if self.in_flight.is_none() {
                return self.take_next_action(now_ms);
            }
            return ModeSchedulerAction::Idle;
        }
        self.active = true;
        self.first_in_burst = true;
        self.take_next_action(now_ms)
    }

    pub fn poll(&mut self, now_ms: u64) -> ModeSchedulerAction {
        if !self.active || self.in_flight.is_some() {
            return ModeSchedulerAction::Idle;
        }
        if let Some(until) = self.cooldown_until_ms {
            if now_ms < until {
                return ModeSchedulerAction::WaitCooldown { until_ms: until };
            }
            self.cooldown_until_ms = None;
        }
        self.take_next_action(now_ms)
    }

    /// Event handlers cannot dispatch hardware work inline. Keep an immediate follow-up
    /// available to the host's next poll, including after a failed or no-op first write.
    pub fn complete_for_poll(&mut self, mode: PowerMode, switched: bool, ok: bool, now_ms: u64) {
        if matches!(
            self.complete_apply(mode, switched, ok, now_ms),
            ModeSchedulerAction::ApplyNow { .. }
        ) {
            self.in_flight = None;
            self.cooldown_until_ms = Some(now_ms);
        }
    }

    pub fn complete_apply(
        &mut self,
        mode: PowerMode,
        switched: bool,
        applied_ok: bool,
        now_ms: u64,
    ) -> ModeSchedulerAction {
        if self.in_flight != Some(mode) {
            return ModeSchedulerAction::Idle;
        }
        let was_first = self.first_in_burst;
        self.in_flight = None;
        self.first_in_burst = false;
        if self.pending == Some(mode) {
            self.pending = None;
        }

        if switched {
            if was_first {
                // First window overlaps the write (already started when dispatched).
                if let Some(until) = self.cooldown_until_ms
                    && now_ms < until
                {
                    return ModeSchedulerAction::WaitCooldown { until_ms: until };
                }
            } else if applied_ok {
                let until = now_ms.saturating_add(MODE_TRANSITION_SETTLE_MS);
                self.cooldown_until_ms = Some(until);
                return ModeSchedulerAction::WaitCooldown { until_ms: until };
            }
        }

        if self.pending.is_some() {
            self.cooldown_until_ms = None;
            self.take_next_action(now_ms)
        } else {
            self.cooldown_until_ms = None;
            self.active = false;
            self.first_in_burst = true;
            ModeSchedulerAction::Idle
        }
    }

    fn take_next_action(&mut self, now_ms: u64) -> ModeSchedulerAction {
        let Some(mode) = self.pending else {
            self.active = false;
            self.cooldown_until_ms = None;
            self.first_in_burst = true;
            return ModeSchedulerAction::Idle;
        };
        self.in_flight = Some(mode);
        let overlap = self.first_in_burst;
        if overlap {
            self.cooldown_until_ms = Some(now_ms.saturating_add(MODE_TRANSITION_SETTLE_MS));
        }
        ModeSchedulerAction::ApplyNow {
            mode,
            overlap_cooldown: overlap,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_first_immediately_and_coalesces_during_settle_window() {
        let mut s = ManualModeSchedulerState::new();
        assert_eq!(
            s.request(PowerMode::Balanced, 1000),
            ModeSchedulerAction::ApplyNow {
                mode: PowerMode::Balanced,
                overlap_cooldown: true
            }
        );
        // Rapidly supersede twice while Balanced is in flight.
        assert_eq!(
            s.request(PowerMode::Performance, 1100),
            ModeSchedulerAction::WaitCooldown { until_ms: 3000 }
        );
        assert_eq!(
            s.request(PowerMode::Turbo, 1200),
            ModeSchedulerAction::WaitCooldown { until_ms: 3000 }
        );
        assert_eq!(
            s.complete_apply(PowerMode::Balanced, true, true, 1500),
            ModeSchedulerAction::WaitCooldown { until_ms: 3000 }
        );
        assert_eq!(
            s.poll(2999),
            ModeSchedulerAction::WaitCooldown { until_ms: 3000 }
        );
        assert_eq!(
            s.poll(3000),
            ModeSchedulerAction::ApplyNow {
                mode: PowerMode::Turbo,
                overlap_cooldown: false
            }
        );
        // Trailing apply starts a fresh 2s settle window from confirmation.
        assert_eq!(
            s.complete_apply(PowerMode::Turbo, true, true, 3200),
            ModeSchedulerAction::WaitCooldown { until_ms: 5200 }
        );
        assert_eq!(s.poll(5200), ModeSchedulerAction::Idle);
        assert!(!s.is_pending());
    }

    #[test]
    fn request_after_expired_cooldown_dispatches_and_no_op_clears_stale_cooldown() {
        let mut s = ManualModeSchedulerState::new();
        assert!(matches!(
            s.request(PowerMode::Balanced, 1000),
            ModeSchedulerAction::ApplyNow {
                mode: PowerMode::Balanced,
                overlap_cooldown: true
            }
        ));
        assert_eq!(
            s.complete_apply(PowerMode::Balanced, true, true, 1200),
            ModeSchedulerAction::WaitCooldown { until_ms: 3000 }
        );
        // Caller invokes request after cooldown elapsed without calling poll first.
        assert_eq!(
            s.request(PowerMode::Performance, 3500),
            ModeSchedulerAction::ApplyNow {
                mode: PowerMode::Performance,
                overlap_cooldown: false
            }
        );

        // No-op first apply clears its speculative overlap cooldown before follow-up apply.
        let mut s2 = ManualModeSchedulerState::new();
        let _ = s2.request(PowerMode::Balanced, 1000);
        let _ = s2.request(PowerMode::Performance, 1100);
        assert_eq!(
            s2.complete_apply(PowerMode::Balanced, false, true, 1200),
            ModeSchedulerAction::ApplyNow {
                mode: PowerMode::Performance,
                overlap_cooldown: false
            }
        );
        assert_eq!(
            s2.request(PowerMode::Turbo, 1300),
            ModeSchedulerAction::Idle
        );
    }
}
