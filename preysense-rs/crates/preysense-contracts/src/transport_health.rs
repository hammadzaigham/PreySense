//! Architectural stall containment and failure isolation across hardware transports
//! (designed in response to PreySense #188).
//!
//! Core invariants:
//! - Each hardware transport domain (`Wmi`, `Hid`, `Ec`, `Driver`, `Gpu`) is isolated in its
//!   own lane so a stalled call on one transport never blocks unrelated domains or the UI thread.
//! - When an in-flight call exceeds `stall_threshold_ms`, the domain transitions to
//!   [`TransportHealthState::Stalled`] and its capability state degrades to
//!   `RuntimeCapabilityState::TemporarilyInaccessible`.
//! - **No competing operations:** while `in_flight` is `true`, new operations on that same
//!   domain are rejected immediately rather than spawning replacement threads or issuing
//!   competing reads/writes against a wedged native call.
//! - Only when the original call actually unwinds/returns and releases its permit does the
//!   lane clear `in_flight` and recover cleanly to `Healthy` (or `Unavailable` on permanent error).

use std::sync::{Arc, Mutex};

use crate::capability::RuntimeCapabilityState;
use crate::telemetry::TelemetryFreshness;

/// Independent hardware transport domains that fail and stall in isolation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransportDomain {
    Wmi = 0,
    Hid = 1,
    Ec = 2,
    Driver = 3,
    Gpu = 4,
}

impl TransportDomain {
    pub const ALL: [Self; 5] = [Self::Wmi, Self::Hid, Self::Ec, Self::Driver, Self::Gpu];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Wmi => "WMI",
            Self::Hid => "HID",
            Self::Ec => "EC",
            Self::Driver => "Driver",
            Self::Gpu => "GPU",
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

/// Health state of a single hardware transport lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransportHealthState {
    #[default]
    Healthy,
    Slow,
    Stalled,
    Unavailable,
}

/// Snapshot of a single transport lane for diagnostics and UI degradation badges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransportLaneSnapshot {
    pub domain: TransportDomain,
    pub state: TransportHealthState,
    pub in_flight: bool,
    pub in_flight_elapsed_ms: u64,
    pub consecutive_failures: u32,
    pub stalled_count: u64,
    pub rejected_while_in_flight: u64,
    pub last_completed_ms: Option<u64>,
}

impl TransportLaneSnapshot {
    pub const fn capability_state(&self) -> RuntimeCapabilityState {
        match self.state {
            TransportHealthState::Healthy | TransportHealthState::Slow => {
                RuntimeCapabilityState::Available
            }
            TransportHealthState::Stalled => RuntimeCapabilityState::TemporarilyInaccessible,
            TransportHealthState::Unavailable => RuntimeCapabilityState::Unavailable,
        }
    }

    /// Maps transport health to honest telemetry freshness: never fabricate `Current`
    /// while a domain is stalled or unavailable.
    pub const fn telemetry_freshness(&self, had_previous_sample: bool) -> TelemetryFreshness {
        match self.state {
            TransportHealthState::Healthy | TransportHealthState::Slow => TelemetryFreshness::Fresh,
            TransportHealthState::Stalled => {
                if had_previous_sample {
                    TelemetryFreshness::Stale
                } else {
                    TelemetryFreshness::Unavailable
                }
            }
            TransportHealthState::Unavailable => TelemetryFreshness::Unavailable,
        }
    }
}

/// Default per-lane timing thresholds (milliseconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransportHealthThresholds {
    pub slow_after_ms: u64,
    pub stall_after_ms: u64,
}

impl Default for TransportHealthThresholds {
    fn default() -> Self {
        Self {
            slow_after_ms: 1_000,
            stall_after_ms: 5_000,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct LaneState {
    in_flight: bool,
    active_token: u64,
    started_ms: u64,
    last_completed_ms: Option<u64>,
    consecutive_failures: u32,
    stalled_count: u64,
    rejected_while_in_flight: u64,
    unavailable: bool,
    was_marked_stalled_for_active: bool,
}

/// Reason a transport operation could not begin immediately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportAcquireError {
    /// An earlier native call is still executing on this domain (possibly stalled).
    /// Callers MUST NOT spawn a competing thread or retry against the same transport.
    BusyInFlight { elapsed_ms: u64, stalled: bool },
    /// Domain is permanently unavailable on this platform or after fatal teardown.
    Unavailable,
}

/// Fixed-size, allocation-free, per-domain health tracker shared across coordinator and UI.
#[derive(Debug, Clone)]
pub struct TransportHealthTracker {
    thresholds: TransportHealthThresholds,
    inner: Arc<Mutex<[LaneState; 5]>>,
}

impl Default for TransportHealthTracker {
    fn default() -> Self {
        Self::new(TransportHealthThresholds::default())
    }
}

impl TransportHealthTracker {
    pub fn new(thresholds: TransportHealthThresholds) -> Self {
        Self {
            thresholds,
            inner: Arc::new(Mutex::new([LaneState::default(); 5])),
        }
    }

    pub const fn thresholds(&self) -> TransportHealthThresholds {
        self.thresholds
    }

    /// Attempts to acquire exclusive execution on `domain` without blocking.
    ///
    /// Returns `Err(BusyInFlight { .. })` when an earlier operation is still executing,
    /// guaranteeing zero competing hardware operations against a wedged native call.
    pub fn try_acquire(
        &self,
        domain: TransportDomain,
        now_ms: u64,
    ) -> Result<TransportPermit, TransportAcquireError> {
        let mut lanes = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lane = &mut lanes[domain.index()];
        if lane.unavailable {
            return Err(TransportAcquireError::Unavailable);
        }
        if lane.in_flight {
            let elapsed_ms = now_ms.saturating_sub(lane.started_ms);
            let stalled = elapsed_ms >= self.thresholds.stall_after_ms;
            if stalled && !lane.was_marked_stalled_for_active {
                lane.was_marked_stalled_for_active = true;
                lane.stalled_count = lane.stalled_count.saturating_add(1);
            }
            lane.rejected_while_in_flight = lane.rejected_while_in_flight.saturating_add(1);
            return Err(TransportAcquireError::BusyInFlight {
                elapsed_ms,
                stalled,
            });
        }
        lane.in_flight = true;
        lane.active_token = lane.active_token.wrapping_add(1).max(1);
        lane.started_ms = now_ms;
        lane.was_marked_stalled_for_active = false;
        Ok(TransportPermit {
            tracker: self.clone(),
            domain,
            token: lane.active_token,
            completed: false,
        })
    }

    /// Marks `domain` as permanently unavailable (e.g., unsupported hardware interface).
    pub fn mark_unavailable(&self, domain: TransportDomain) {
        let mut lanes = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        lanes[domain.index()].unavailable = true;
    }

    /// Clears a permanent `Unavailable` flag when a device arrives (e.g., HID hot-plug).
    pub fn clear_unavailable(&self, domain: TransportDomain) {
        let mut lanes = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        lanes[domain.index()].unavailable = false;
    }

    /// Non-blocking snapshot of one lane; detects newly stalled in-flight calls immediately.
    pub fn snapshot(&self, domain: TransportDomain, now_ms: u64) -> TransportLaneSnapshot {
        let mut lanes = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lane = &mut lanes[domain.index()];
        let elapsed_ms = if lane.in_flight {
            now_ms.saturating_sub(lane.started_ms)
        } else {
            0
        };
        let state = if lane.unavailable {
            TransportHealthState::Unavailable
        } else if lane.in_flight && elapsed_ms >= self.thresholds.stall_after_ms {
            if !lane.was_marked_stalled_for_active {
                lane.was_marked_stalled_for_active = true;
                lane.stalled_count = lane.stalled_count.saturating_add(1);
            }
            TransportHealthState::Stalled
        } else if lane.in_flight && elapsed_ms >= self.thresholds.slow_after_ms {
            TransportHealthState::Slow
        } else {
            TransportHealthState::Healthy
        };
        TransportLaneSnapshot {
            domain,
            state,
            in_flight: lane.in_flight,
            in_flight_elapsed_ms: elapsed_ms,
            consecutive_failures: lane.consecutive_failures,
            stalled_count: lane.stalled_count,
            rejected_while_in_flight: lane.rejected_while_in_flight,
            last_completed_ms: lane.last_completed_ms,
        }
    }

    /// Non-blocking snapshot of all 5 hardware transport domains.
    pub fn snapshot_all(&self, now_ms: u64) -> [TransportLaneSnapshot; 5] {
        [
            self.snapshot(TransportDomain::Wmi, now_ms),
            self.snapshot(TransportDomain::Hid, now_ms),
            self.snapshot(TransportDomain::Ec, now_ms),
            self.snapshot(TransportDomain::Driver, now_ms),
            self.snapshot(TransportDomain::Gpu, now_ms),
        ]
    }

    fn finish(&self, domain: TransportDomain, token: u64, now_ms: u64, succeeded: bool) {
        let mut lanes = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lane = &mut lanes[domain.index()];
        if lane.active_token != token {
            return;
        }
        lane.in_flight = false;
        lane.was_marked_stalled_for_active = false;
        lane.last_completed_ms = Some(now_ms);
        if succeeded {
            lane.consecutive_failures = 0;
        } else {
            lane.consecutive_failures = lane.consecutive_failures.saturating_add(1);
        }
    }
}

/// RAII execution permit ensuring even panicking hardware calls release their lane cleanly.
#[derive(Debug)]
pub struct TransportPermit {
    tracker: TransportHealthTracker,
    domain: TransportDomain,
    token: u64,
    completed: bool,
}

impl TransportPermit {
    pub fn complete_ok(mut self, now_ms: u64) {
        self.completed = true;
        self.tracker.finish(self.domain, self.token, now_ms, true);
    }

    pub fn complete_err(mut self, now_ms: u64) {
        self.completed = true;
        self.tracker.finish(self.domain, self.token, now_ms, false);
    }
}

impl Drop for TransportPermit {
    fn drop(&mut self) {
        if !self.completed {
            // If dropped without explicit completion (e.g., panic unwind), treat as failure.
            self.tracker.finish(self.domain, self.token, 0, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_hid_lane_isolates_failure_blocks_competing_calls_and_recovers() {
        let tracker = TransportHealthTracker::new(TransportHealthThresholds {
            slow_after_ms: 500,
            stall_after_ms: 2_000,
        });

        // Simulate a HID call that starts at t=100 and never returns.
        let wedged_hid = tracker.try_acquire(TransportDomain::Hid, 100).expect("hid");

        // At t=1_000, HID is Slow but other lanes stay Healthy.
        assert_eq!(
            tracker.snapshot(TransportDomain::Hid, 1_000).state,
            TransportHealthState::Slow
        );
        let wmi = tracker
            .try_acquire(TransportDomain::Wmi, 1_000)
            .expect("wmi");
        wmi.complete_ok(1_050);
        assert_eq!(
            tracker.snapshot(TransportDomain::Wmi, 1_050).state,
            TransportHealthState::Healthy
        );

        // At t=2_500, HID is Stalled -> TemporarilyInaccessible, Stale if prior reading existed.
        let snap = tracker.snapshot(TransportDomain::Hid, 2_500);
        assert_eq!(snap.state, TransportHealthState::Stalled);
        assert_eq!(
            snap.capability_state(),
            RuntimeCapabilityState::TemporarilyInaccessible
        );
        assert_eq!(snap.telemetry_freshness(true), TelemetryFreshness::Stale);
        assert_eq!(
            snap.telemetry_freshness(false),
            TelemetryFreshness::Unavailable
        );

        // Competing calls on the stalled lane are rejected without spawning replacements.
        let err = tracker
            .try_acquire(TransportDomain::Hid, 2_600)
            .expect_err("must reject competing call");
        assert_eq!(
            err,
            TransportAcquireError::BusyInFlight {
                elapsed_ms: 2_500,
                stalled: true
            }
        );
        assert_eq!(
            tracker
                .snapshot(TransportDomain::Hid, 2_600)
                .rejected_while_in_flight,
            1
        );
        assert_eq!(
            tracker.snapshot(TransportDomain::Hid, 2_600).stalled_count,
            1
        );

        // Once the original wedged call finally returns, the lane recovers cleanly.
        wedged_hid.complete_err(3_000);
        let recovered = tracker.snapshot(TransportDomain::Hid, 3_001);
        assert_eq!(recovered.state, TransportHealthState::Healthy);
        assert!(!recovered.in_flight);
        assert_eq!(recovered.consecutive_failures, 1);

        let retry = tracker
            .try_acquire(TransportDomain::Hid, 3_010)
            .expect("retry");
        retry.complete_ok(3_020);
        assert_eq!(
            tracker
                .snapshot(TransportDomain::Hid, 3_020)
                .consecutive_failures,
            0
        );
    }

    #[test]
    fn dropped_permit_releases_lane_after_unwind_without_deadlock() {
        let tracker = TransportHealthTracker::default();
        {
            let _permit = tracker.try_acquire(TransportDomain::Ec, 10).expect("ec");
            // Simulate panic unwind dropping permit without explicit complete_ok/complete_err.
        }
        let snap = tracker.snapshot(TransportDomain::Ec, 20);
        assert!(!snap.in_flight);
        assert_eq!(snap.consecutive_failures, 1);
    }
}
