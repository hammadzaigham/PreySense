//! The owner validates source and mode. A sleeping request uses the cached SET
//! path once, then waits for a natural D0 before reading back the cap.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct PendingCap {
    generation: u64,
    watts: Option<u32>,
    mode: PowerMode,
    game: Option<u64>,
    due: Instant,
    wait_for_wake: bool,
    attempts: u32,
}

const RETRY: Duration = Duration::from_secs(3);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(60);
const MAX_AUTO_RETRIES: u32 = 5;

fn retry_delay(attempts: u32) -> Duration {
    let shift = attempts.min(5);
    RETRY.saturating_mul(1u32 << shift).min(MAX_RETRY_DELAY)
}

impl PendingCap {
    pub(super) fn retry_on_wake(&mut self, now: Instant) {
        if self.wait_for_wake {
            self.attempts = 0;
            self.due = now;
        }
    }
}

fn attempt(rt: &mut HardwareRuntime, target: PendingCap, request_id: RequestId) -> CommandOutcome {
    let backend = rt.coordinator_mut().backend_mut();
    if backend.should_defer_background_nvidia_access()
        || (target.wait_for_wake && !backend.subsystems().power_gate.can_query_nvidia(false).0)
    {
        return CommandOutcome::TemporarilyUnavailable;
    }
    if target.watts.is_some() {
        if backend.power_source() != PowerSourceKind::Ac {
            return CommandOutcome::Rejected;
        }
        match backend.read_power_mode() {
            Err(_) => return CommandOutcome::TemporarilyUnavailable,
            Ok(mode) if mode != target.mode => return CommandOutcome::Rejected,
            Ok(_) => {}
        }
    }
    rt.handle_command(CommandEnvelope {
        request_id,
        expected_generation: Some(rt.coordinator().state().generation),
        supersede_key: Some("gpu_power_cap".to_owned()),
        command: HardwareCommand::SetGpuPowerCapWatts(target.watts),
    })
    .outcome
}

impl AppRuntimeCore {
    fn cap_game(&self) -> Option<u64> {
        self.game_session
            .is_active()
            .then(|| self.game_session.generation())
    }

    /// Success means accepted for reconciliation. Only a confirmed write changes ownership.
    pub(super) fn request_gpu_cap(&mut self, watts: Option<u32>) -> bool {
        if self.shut_down
            || self.suspended
            || (watts.is_some() && self.live_mode_power_source() != PowerSourceKind::Ac)
        {
            return false;
        }
        self.gpu_cap_gen = self.gpu_cap_gen.wrapping_add(1);
        let target = PendingCap {
            generation: self.gpu_cap_gen,
            watts,
            mode: self.state.active_mode,
            game: self.cap_game(),
            due: Instant::now(),
            wait_for_wake: false,
            attempts: 0,
        };
        self.pending_gpu_cap = Some(target);
        if self.simulate_mode {
            return self.run_simulated_cap(target);
        }
        true
    }

    fn run_simulated_cap(&mut self, target: PendingCap) -> bool {
        if self.display_return_guard.is_engaged() {
            return true;
        }
        let result = self.send_command(
            HardwareCommand::SetGpuPowerCapWatts(target.watts),
            Some("gpu_power_cap"),
        );
        self.finish_gpu_cap(
            target.generation,
            result.unwrap_or(CommandOutcome::Failed),
            false,
        );
        matches!(
            result,
            Some(
                CommandOutcome::Applied
                    | CommandOutcome::NoOp
                    | CommandOutcome::TemporarilyUnavailable
            )
        )
    }

    pub(super) fn finish_gpu_cap(
        &mut self,
        generation: u64,
        result: CommandOutcome,
        pending: bool,
    ) {
        if self.pending_gpu_cap.is_none_or(|t| t.generation != generation) {
            return;
        }
        let Some(mut target) = self.pending_gpu_cap.take() else {
            return;
        };
        match result {
            CommandOutcome::Applied | CommandOutcome::NoOp => {
                self.mode_gpu_cap_applied = target.watts.is_some();
                if pending {
                    let delay = retry_delay(target.attempts);
                    target.attempts = target.attempts.saturating_add(1);
                    target.wait_for_wake = true;
                    target.due = Instant::now() + delay;
                    self.pending_gpu_cap = Some(target);
                }
            }
            CommandOutcome::TemporarilyUnavailable => {
                let delay = retry_delay(target.attempts);
                target.attempts = target.attempts.saturating_add(1);
                target.wait_for_wake = true;
                target.due = Instant::now() + delay;
                self.pending_gpu_cap = Some(target);
            }
            _ => self.log.logger().warn(&format!(
                "GPU power cap could not be confirmed ({result:?}). The previous ownership was retained."
            )),
        }
    }

    pub(super) fn gpu_cap_deadline(&self) -> Option<Instant> {
        if self.suspended
            || self.shut_down
            || self.gpu_job.is_some()
            || self.gpu_cap_rx.is_some()
            || self.display_return_guard.is_engaged()
            || self.state.active_gpu_tile == Some(GpuModeTile::IgpuOnly)
        {
            return None;
        }
        self.pending_gpu_cap
            .filter(|p| !p.wait_for_wake || p.attempts < MAX_AUTO_RETRIES)
            .map(|p| p.due)
    }

    pub(super) fn poll_gpu_cap(&mut self, now: Instant) {
        if !self.gpu_cap_deadline().is_some_and(|due| due <= now) {
            return;
        }
        let Some(target) = self.pending_gpu_cap else {
            return;
        };
        if target.mode != self.state.active_mode
            || target.game != self.cap_game()
            || (target.watts.is_some() && self.live_mode_power_source() != PowerSourceKind::Ac)
        {
            self.pending_gpu_cap = None;
            return;
        }
        if self.simulate_mode {
            self.run_simulated_cap(target);
            return;
        }
        self.ensure_backend_identity();
        if let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend {
            optimus_guard::install_display_return_guard(runtime, &self.display_return_guard);
            let id = RequestId(self.next_request_id);
            self.next_request_id = self.next_request_id.wrapping_add(1);
            self.gpu_cap_rx = Some(runtime.transaction(move |rt| {
                let outcome = attempt(rt, target, id);
                (
                    target.generation,
                    outcome,
                    rt.coordinator().backend().gpu_cap_verification_pending(),
                )
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_delay_backs_off_and_caps_at_60s() {
        assert_eq!(retry_delay(0), Duration::from_secs(3));
        assert_eq!(retry_delay(1), Duration::from_secs(6));
        assert_eq!(retry_delay(2), Duration::from_secs(12));
        assert_eq!(retry_delay(5), Duration::from_secs(60));
        assert_eq!(retry_delay(20), Duration::from_secs(60));

        let now = Instant::now();
        let mut cap = PendingCap {
            generation: 1,
            watts: Some(80),
            mode: PowerMode::Performance,
            game: None,
            due: now + MAX_RETRY_DELAY,
            wait_for_wake: true,
            attempts: MAX_AUTO_RETRIES,
        };
        cap.retry_on_wake(now);
        assert_eq!(cap.attempts, 0);
        assert_eq!(cap.due, now);
    }
}
