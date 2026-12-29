//! Strictly demand-driven 65 ms XInput controller polling helper for `QuickGaming`.
//!
//! Zero background threads and zero timers when QuickGaming is closed/inactive.
//! Reuses `crate::controller_input::{ControllerNavState, ControllerNavAction}`
//! for priming-frame suppression and rising-edge detection.

use std::time::{Duration, Instant};

use preysense_platform::windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};

use crate::controller_input::{
    CONTROLLER_POLL_INTERVAL_MS, ControllerNavAction, ControllerNavState, RawControllerSample,
};

/// Polling seam allowing deterministic unit tests without physical XInput hardware.
pub trait XInputReader {
    fn read_slots(&mut self) -> [Option<RawControllerSample>; 4];
}

/// Production Win32 XInput reader polling slots 0..4 synchronously on demand.
#[derive(Debug, Default)]
pub struct Win32XInputReader;

impl XInputReader for Win32XInputReader {
    fn read_slots(&mut self) -> [Option<RawControllerSample>; 4] {
        let mut samples = [None; 4];
        for (slot, dst) in samples.iter_mut().enumerate() {
            let mut state = XINPUT_STATE::default();
            // SAFETY: `state` is a valid zeroed stack `XINPUT_STATE` and `slot` is in `0..4`.
            let err = unsafe { XInputGetState(slot as u32, &mut state) };
            if err == 0 {
                *dst = Some(RawControllerSample {
                    buttons: state.Gamepad.wButtons.0,
                    left_x: state.Gamepad.sThumbLX,
                    left_y: state.Gamepad.sThumbLY,
                });
            }
        }
        samples
    }
}

/// Demand-gated 65 ms XInput poller driven by `WindowHost`'s message-loop timer.
#[derive(Debug)]
pub struct DemandControllerPoller {
    active: bool,
    nav: ControllerNavState,
    next_due: Option<Instant>,
    poll_count: u64,
    interval: Duration,
}

impl Default for DemandControllerPoller {
    fn default() -> Self {
        Self::new()
    }
}

impl DemandControllerPoller {
    pub fn new() -> Self {
        Self {
            active: false,
            nav: ControllerNavState::new(),
            next_due: None,
            poll_count: 0,
            interval: Duration::from_millis(CONTROLLER_POLL_INTERVAL_MS),
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn poll_count(&self) -> u64 {
        self.poll_count
    }

    /// Returns the next timer deadline, or `None` when closed (zero idle wakeups).
    pub fn next_deadline(&self) -> Option<Instant> {
        if self.active { self.next_due } else { None }
    }

    /// Timer interval in ms for `WindowHost::arm_motion_timer` when active.
    pub const fn interval_ms(&self) -> u32 {
        CONTROLLER_POLL_INTERVAL_MS as u32
    }

    /// Enables or disables polling. Activation arms a priming frame so buttons
    /// held while invoking Predator+G never fire accidentally.
    pub fn set_active(&mut self, active: bool, now: Instant) {
        if self.active == active {
            return;
        }
        self.active = active;
        if active {
            self.nav.on_activated();
            self.next_due = Some(now);
        } else {
            self.next_due = None;
        }
    }

    /// Polls XInput ONLY if active and the 65 ms deadline has elapsed.
    pub fn poll_if_due<R: XInputReader>(
        &mut self,
        now: Instant,
        reader: &mut R,
    ) -> Option<ControllerNavAction> {
        if !self.active {
            return None;
        }
        let due = self.next_due?;
        if now < due {
            return None;
        }
        self.next_due = Some(now + self.interval);
        self.poll_count += 1;
        let samples = reader.read_slots();
        let action = self.nav.poll(samples);
        (action != ControllerNavAction::None).then_some(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller_input::{XINPUT_CONFIRM_A, XINPUT_DOWN};

    struct MockReader {
        calls: u32,
        next: [Option<RawControllerSample>; 4],
    }

    impl XInputReader for MockReader {
        fn read_slots(&mut self) -> [Option<RawControllerSample>; 4] {
            self.calls += 1;
            self.next
        }
    }

    #[test]
    fn inactive_poller_has_no_deadline_and_never_reads_xinput() {
        let mut poller = DemandControllerPoller::new();
        let mut reader = MockReader {
            calls: 0,
            next: [None; 4],
        };
        let t0 = Instant::now();
        assert!(!poller.is_active());
        assert_eq!(poller.next_deadline(), None);
        assert_eq!(poller.poll_if_due(t0, &mut reader), None);
        assert_eq!(reader.calls, 0);
        assert_eq!(poller.poll_count(), 0);
    }

    #[test]
    fn active_poller_paces_at_65ms_primes_and_stops_on_close() {
        let mut poller = DemandControllerPoller::new();
        let mut reader = MockReader {
            calls: 0,
            next: [
                Some(RawControllerSample {
                    buttons: XINPUT_CONFIRM_A,
                    left_x: 0,
                    left_y: 0,
                }),
                None,
                None,
                None,
            ],
        };
        let t0 = Instant::now();
        poller.set_active(true, t0);
        assert!(poller.next_deadline().is_some());

        // Priming frame swallows held A.
        assert_eq!(poller.poll_if_due(t0, &mut reader), None);
        assert_eq!(reader.calls, 1);

        // Before 65ms elapses, no poll occurs.
        assert_eq!(
            poller.poll_if_due(t0 + Duration::from_millis(64), &mut reader),
            None
        );
        assert_eq!(reader.calls, 1);

        // At 65ms, rising edge on D-pad Down fires Move(+1, 0).
        reader.next[0] = Some(RawControllerSample {
            buttons: XINPUT_DOWN,
            left_x: 0,
            left_y: 0,
        });
        assert_eq!(
            poller.poll_if_due(t0 + Duration::from_millis(65), &mut reader),
            Some(ControllerNavAction::Move {
                row_delta: 1,
                col_delta: 0
            })
        );
        assert_eq!(reader.calls, 2);

        // Closing immediately clears deadline and prevents further reads.
        poller.set_active(false, t0 + Duration::from_millis(70));
        assert_eq!(poller.next_deadline(), None);
        assert_eq!(
            poller.poll_if_due(t0 + Duration::from_secs(5), &mut reader),
            None
        );
        assert_eq!(reader.calls, 2);
    }
}
