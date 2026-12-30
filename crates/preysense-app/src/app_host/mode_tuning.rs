//! Applies a performance mode's saved tuning once the mode switch is confirmed.

use super::*;

impl AppRuntimeCore {
    /// Writes the saved CPU limits, GPU power cap, and processor policy for `mode`.
    /// Values left unset follow the firmware, which reloads its own CPU limits on
    /// every mode transition.
    pub(super) fn apply_saved_mode_tuning(&mut self, mode: PowerMode) {
        if self.game_session.is_active() {
            return;
        }
        let saved = self
            .store
            .read(|cfg| Overrides::from_mode(cfg.profiles.mode(mode_config_key(mode))));
        self.apply_tuning_values(mode, saved);
    }

    pub(super) fn apply_tuning_values(&mut self, mode: PowerMode, saved: Overrides) {
        let mut ok = true;
        if self.simulate_mode
            && let Some(command) = limit_command(saved)
        {
            ok &= self.tuning_command(command, "cpu_power_limits");
        }
        ok &= self.apply_mode_gpu_cap(saved);
        if !self.simulate_mode {
            self.mode_policy = Some((mode, saved, false));
        }
        if !ok {
            self.log.logger().warn(&format!(
                "One or more saved {} tuning settings could not be applied.",
                mode_config_key(mode)
            ));
        }
    }

    pub(super) fn apply_mode_gpu_cap(&mut self, saved: Overrides) -> bool {
        let cap = saved
            .gpu_watts
            .filter(|_| saved.gpu && self.live_mode_power_source() == PowerSourceKind::Ac);
        let verifying = matches!(&self.backend,HardwareBackendSlot::Production {runtime,..}
            if runtime.coordinator().backend().gpu_cap_verification_pending());
        if cap.is_none() && !self.mode_gpu_cap_applied && !verifying {
            self.pending_gpu_cap = None;
            return true;
        }
        self.request_gpu_cap(cap)
    }

    fn tuning_command(&mut self, command: HardwareCommand, key: &str) -> bool {
        matches!(
            self.send_command(command, Some(key)),
            Some(CommandOutcome::Applied | CommandOutcome::NoOp)
        )
    }
}

pub(super) fn limit_command(saved: Overrides) -> Option<HardwareCommand> {
    let tau = saved.tau.filter(|&t| t > 0);
    (saved.limits && (saved.pl1.is_some() || saved.pl2.is_some() || tau.is_some())).then(|| {
        HardwareCommand::SetCpuPowerLimits {
            pl1_watts: saved.pl1.map(|w| {
                w.clamp(
                    preysense_defs::USER_POWER_LIMIT_MIN_WATTS,
                    preysense_defs::USER_POWER_LIMIT_MAX_WATTS,
                )
            }),
            pl2_watts: saved.pl2.map(|w| {
                w.clamp(
                    preysense_defs::USER_POWER_LIMIT_MIN_WATTS,
                    preysense_defs::USER_POWER_LIMIT_MAX_WATTS,
                )
            }),
            tau_seconds: tau,
        }
    })
}
