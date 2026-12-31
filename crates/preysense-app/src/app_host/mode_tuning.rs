//! Applies a performance mode's saved tuning once the mode switch is confirmed.

use super::*;

impl AppRuntimeCore {
    /// Writes the saved CPU limits, GPU power cap, and processor policy for `mode`.
    /// Values left unset follow the firmware, which reloads its own CPU limits on
    /// every mode transition.
    pub(super) fn apply_saved_mode_tuning(&mut self, mode: PowerMode) {
        self.apply_saved_mode_tuning_inner(mode, false);
    }

    /// Variant used right after a performance mode switch: firmware already reloaded the
    /// new mode's factory CPU power limits, so any baseline from the previous mode must
    /// be discarded instead of written onto the new mode.
    pub(super) fn apply_saved_mode_tuning_after_switch(&mut self, mode: PowerMode) {
        self.apply_saved_mode_tuning_inner(mode, true);
    }

    fn apply_saved_mode_tuning_inner(&mut self, mode: PowerMode, mode_switched: bool) {
        if self.game_session.is_active() {
            return;
        }
        let saved = self
            .store
            .read(|cfg| Overrides::from_mode(cfg.profiles.mode(mode_config_key(mode))));
        self.apply_tuning_values_inner(mode, saved, mode_switched);
    }

    pub(super) fn apply_tuning_values(&mut self, mode: PowerMode, saved: Overrides) {
        self.apply_tuning_values_inner(mode, saved, false);
    }

    pub(super) fn apply_tuning_values_after_switch(&mut self, mode: PowerMode, saved: Overrides) {
        self.apply_tuning_values_inner(mode, saved, true);
    }

    fn apply_tuning_values_inner(&mut self, mode: PowerMode, saved: Overrides, mode_switched: bool) {
        let mut ok = true;
        if self.simulate_mode
            && let Some(command) = limit_command(saved)
        {
            ok &= self.tuning_command(command, "cpu_power_limits");
        }
        ok &= self.apply_mode_gpu_cap(saved);
        if !self.simulate_mode {
            self.mode_policy = Some((mode, saved, false, !mode_switched));
        }
        self.apply_mode_prochot(mode, mode_switched);
        if !ok {
            self.log.logger().warn(&format!(
                "One or more saved {} tuning settings could not be applied.",
                mode_config_key(mode)
            ));
        }
    }

    /// Reapplies the selected mode's per-mode PROCHOT override (or restores that mode's
    /// dedicated factory PROCHOT / pre-override baseline when no override is configured).
    pub(super) fn apply_mode_prochot(&mut self, mode: PowerMode, mode_switched: bool) {
        let cfg = self.store.shared_snapshot();
        if !cfg.general.hardware_tuning_enabled {
            return;
        }
        let mode_key = mode_config_key(mode);
        let t = &cfg.profiles.mode(mode_key).tuning;
        let saved_override = t
            .apply_cpu_thermal_limit
            .then(|| t.cpu_thermal_limit_celsius.as_option().copied())
            .flatten()
            .and_then(|c| u8::try_from(c).ok());
        self.apply_prochot_override(mode, saved_override, mode_switched);
    }

    /// Single shared PROCHOT transition path for both per-mode and per-game tuning.
    /// Precedence is resolved by the caller (`Game > Mode > Factory`).
    /// Never persists runtime writes to a mode profile (`persist: false`).
    pub(super) fn apply_prochot_override(
        &mut self,
        mode: PowerMode,
        saved_override: Option<u8>,
        mode_switched: bool,
    ) {
        let cfg = self.store.shared_snapshot();
        if !cfg.general.hardware_tuning_enabled {
            return;
        }
        if self.simulate_mode {
            let _ = self.tuning_command(
                HardwareCommand::SetCpuThermalLimit {
                    enabled: saved_override.is_some(),
                    target_celsius: saved_override,
                },
                "cpu_thermal_limit",
            );
            return;
        }
        let mode_key = mode_config_key(mode);
        let dedicated_factory = self
            .cached_factory_limits
            .as_ref()
            .zip(self.tuning_probe.thermal)
            .and_then(|(fl, p)| fl.factory_prochot_celsius(mode_key, p.tj_max_celsius))
            .and_then(|fc| u8::try_from(fc).ok());
        let HardwareBackendSlot::Production {
            runtime,
            events,
            identity_loaded,
        } = &mut self.backend
        else {
            return;
        };
        HardwareBackendSlot::ensure_production_identity(
            &self.store,
            runtime,
            events,
            identity_loaded,
        );
        let persisted = cfg
            .profiles
            .cpu_thermal_limit
            .as_ref()
            .and_then(|s| s.baseline.as_ref())
            .map(|b| preysense_core::hardware_runtime::PersistedProchotBaseline {
                hardware_key: b.hardware_key.clone(),
                tj_max_celsius: b.tj_max_celsius,
                offset_celsius: b.offset_celsius,
            });
        let transition_gen = Arc::clone(&self.mode_transition_gen);
        let expected_gen = transition_gen.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        let id = RequestId(self.next_request_id);
        self.next_request_id = self.next_request_id.wrapping_add(1);
        let eff_enabled = saved_override.is_some();
        let target_c_meta = saved_override.or(dedicated_factory).map(i32::from);
        self.battery_write_rx.push(runtime.transaction(move |rt| {
            let is_stale = || transition_gen.load(std::sync::atomic::Ordering::Acquire) != expected_gen;
            if is_stale() {
                return (
                    BatteryWriteKind::CpuThermalLimit {
                        mode,
                        enabled: eff_enabled,
                        target_celsius: target_c_meta,
                        reset: !eff_enabled,
                        persist: false,
                        revision: 0,
                    },
                    Ok(ControlWriteOutcome::Done),
                );
            }
            if mode_switched
                && !rt.settle_after_power_mode_switch_cancellable(mode, is_stale)
            {
                return (
                    BatteryWriteKind::CpuThermalLimit {
                        mode,
                        enabled: eff_enabled,
                        target_celsius: target_c_meta,
                        reset: !eff_enabled,
                        persist: false,
                        revision: 0,
                    },
                    Ok(ControlWriteOutcome::Done),
                );
            }
            if is_stale() {
                return (
                    BatteryWriteKind::CpuThermalLimit {
                        mode,
                        enabled: eff_enabled,
                        target_celsius: target_c_meta,
                        reset: !eff_enabled,
                        persist: false,
                        revision: 0,
                    },
                    Ok(ControlWriteOutcome::Done),
                );
            }
            rt.set_persisted_cpu_thermal_limit_baseline(persisted.clone());
            let outcome = rt
                .apply_prochot_for_mode(
                    id,
                    mode,
                    saved_override,
                    dedicated_factory,
                    persisted.as_ref(),
                )
                .outcome;
            let res = if matches!(outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
                Ok(ControlWriteOutcome::Done)
            } else {
                Err(format!("{outcome:?}"))
            };
            (
                BatteryWriteKind::CpuThermalLimit {
                    mode,
                    enabled: eff_enabled,
                    target_celsius: target_c_meta,
                    reset: !eff_enabled,
                    persist: false,
                    revision: 0,
                },
                res,
            )
        }));
    }

    pub(super) fn apply_mode_gpu_cap(&mut self, saved: Overrides) -> bool {
        let cap = saved.gpu_watts.filter(|_| saved.gpu);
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
