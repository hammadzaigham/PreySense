//! Resolve a managed game's overrides without modifying the selected mode.
use super::*;
use preysense_core::cpu::windows_policy::ProcessorPolicyRequest;

pub(super) fn policy(o: Overrides) -> ProcessorPolicyRequest {
    let mut request = ProcessorPolicyRequest {
        apply_enabled: false,
        p_core_max_frequency_mhz: o.p_core.filter(|_| o.frequency),
        e_core_max_frequency_mhz: o.e_core.filter(|_| o.frequency),
        boost_mode: o.boost_mode.filter(|_| o.boost),
    };
    request.apply_enabled = request.p_core_max_frequency_mhz.is_some()
        || request.e_core_max_frequency_mhz.is_some()
        || request.boost_mode.is_some();
    request
}

#[derive(PartialEq, Eq)]
pub(super) enum FanApply {
    Applied,
    Rejected,
    ModeOnly,
}

#[derive(PartialEq, Eq)]
enum Transition {
    Apply,
    Resume,
    ModeSwitched,
    Restore,
}

#[derive(Clone, Copy)]
pub(super) struct PendingGamePl1Verify {
    generation: u64,
    game_generation: u64,
    mode: PowerMode,
    expected_pl1: u32,
    pl1_watts: Option<u32>,
    pl2_watts: Option<u32>,
    tau_seconds: Option<u32>,
    due: Instant,
}

impl AppRuntimeCore {
    // Notify only after the whole game action succeeds. Intermediate mode writes
    // can be rolled back if a later override fails.
    pub(super) fn show_game_mode_change(&mut self, previous: PowerMode) {
        if self.state.active_mode != previous && !self.suspended && !self.shut_down {
            self.show_mode_toast(self.state.active_mode);
        }
    }

    pub(super) fn edit_game_tuning(&mut self, edit: GameEdit, save: bool) {
        if !self.game_session.accepts_commands(edit.generation)
            || !self
                .game_session
                .active_profile()
                .is_some_and(|g| g.id == edit.game_id)
            || !self
                .store
                .read(|c| c.games.profiles.iter().any(|g| g.id == edit.game_id))
        {
            return;
        }
        let Some(previous) = self.current_game_tuning() else {
            return;
        };
        let previous_mode = self.state.active_mode;
        if !self.apply_session_tuning(edit.tuning, false) {
            self.revert_game_edit(previous);
            return;
        }
        if save {
            if self
                .store
                .mark_dirty_update(Instant::now(), |cfg| {
                    if let Some(g) = cfg.games.profiles.iter_mut().find(|g| g.id == edit.game_id) {
                        edit.tuning.save(g);
                    }
                })
                .is_err()
            {
                self.log
                    .logger()
                    .warn("Game tuning profile could not be saved.");
                self.revert_game_edit(previous);
                return;
            }
            let Some(profile) = self.store.read(|cfg| {
                cfg.games
                    .profiles
                    .iter()
                    .find(|g| g.id == edit.game_id)
                    .cloned()
            }) else {
                return;
            };
            self.game_session
                .update_active_profile(&config_profile_to_core(&profile));
            self.session_edit = None;
            self.sync_game_watcher_lifecycle();
            if let Some(win) = &self.windows.quick_gaming {
                win.with_view_mut(|v| {
                    if let Some(t) = &mut v.tuning {
                        t.game_saved(edit.tuning);
                    }
                });
                win.invalidate();
            }
        } else if previous.mode != edit.tuning.mode && edit.tuning.enabled {
            self.persist_active_game_mode(edit.tuning.mode);
            let saved_matches = self.store.read(|cfg| {
                cfg.games
                    .profiles
                    .iter()
                    .find(|g| g.id == edit.game_id)
                    .is_some_and(|g| GameTuning::read(g) == edit.tuning)
            });
            if saved_matches {
                self.session_edit = None;
            } else {
                self.game_session.mark_temporary_override();
                self.session_edit = Some(edit);
            }
        } else {
            self.game_session.mark_temporary_override();
            self.session_edit = Some(edit);
        }
        self.show_game_mode_change(previous_mode);
        self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
    }

    pub(super) fn revert_current_game(&mut self) {
        if let Some(previous) = self.current_game_tuning() {
            self.revert_game_edit(previous);
        }
    }

    pub(super) fn revert_game_edit(&mut self, previous: GameTuning) {
        if let Some(win) = &self.windows.quick_gaming {
            win.with_view_mut(|v| {
                if let Some(t) = &mut v.tuning {
                    t.revert_game_tuning(previous);
                }
            });
            win.invalidate();
        }
        if !self.apply_session_tuning(previous, false) {
            self.handle_game_process_exit(self.game_session.process_id());
        }
        self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
    }

    pub(super) fn apply_game_profile_settings(&mut self, profile: &CoreGameProfile) -> bool {
        self.apply_session_tuning(GameTuning::read(&core_profile_to_config(profile)), false)
    }

    pub(super) fn current_game_tuning(&self) -> Option<GameTuning> {
        let profile = self.game_session.active_profile()?;
        Some(
            self.session_edit
                .as_ref()
                .map(|edit| edit.tuning)
                .unwrap_or_else(|| GameTuning::read(&core_profile_to_config(&profile))),
        )
    }

    pub(super) fn reapply_game_after_resume(&mut self) -> bool {
        self.current_game_tuning()
            .is_some_and(|tuning| self.apply_session_tuning(tuning, true))
    }

    pub(super) fn apply_session_tuning(&mut self, tuning: GameTuning, resume: bool) -> bool {
        self.apply_session_tuning_with_transition(
            tuning,
            if resume {
                Transition::Resume
            } else {
                Transition::Apply
            },
        )
    }

    pub(super) fn apply_session_tuning_after_mode_switch(&mut self, tuning: GameTuning) -> bool {
        self.apply_session_tuning_with_transition(tuning, Transition::ModeSwitched)
    }

    fn apply_session_tuning_with_transition(
        &mut self,
        tuning: GameTuning,
        transition: Transition,
    ) -> bool {
        let Some(base) = self.game_session.captured_global_config() else {
            return false;
        };
        if !tuning.enabled {
            return self.restore_game_baseline(&base);
        }
        let mode = self
            .store
            .read(|cfg| Overrides::from_mode(cfg.profiles.mode(mode_config_key(tuning.mode))));
        let resolved = tuning.overrides.resolve(mode);
        if !self.transition_game_settings(tuning.mode, resolved, &base, transition) {
            self.log
                .logger()
                .warn("One or more game settings could not be applied.");
            return false;
        }
        true
    }

    pub(super) fn cancel_game_pl1_verify(&mut self) {
        self.pending_game_pl1_verify = None;
        self.game_pl1_verify_rx = None;
        self.game_pl1_verify_gen.fetch_add(1, Ordering::AcqRel);
    }

    pub(super) fn game_pl1_verify_deadline(&self) -> Option<Instant> {
        if self.suspended || self.shut_down || self.game_pl1_verify_rx.is_some() {
            return None;
        }
        self.pending_game_pl1_verify.map(|p| p.due)
    }

    pub(super) fn poll_game_pl1_verify(&mut self, now: Instant) {
        if !self
            .game_pl1_verify_deadline()
            .is_some_and(|due| due <= now)
        {
            return;
        }
        let Some(pending) = self.pending_game_pl1_verify.take() else {
            return;
        };
        if !self.game_session.accepts_commands(pending.game_generation)
            || self.state.active_mode != pending.mode
            || self.game_pl1_verify_gen.load(Ordering::Acquire) != pending.generation
        {
            return;
        }
        let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend else {
            return;
        };
        let verify_gen = Arc::clone(&self.game_pl1_verify_gen);
        let id = RequestId(self.next_request_id);
        self.next_request_id = self.next_request_id.wrapping_add(1);
        self.game_pl1_verify_rx = Some(runtime.transaction(move |rt| {
            if verify_gen.load(Ordering::Acquire) != pending.generation {
                return (pending.generation, None);
            }
            if rt.coordinator_mut().backend_mut().read_power_mode().ok() != Some(pending.mode) {
                return (pending.generation, None);
            }
            let needs_reapply = rt
                .read_mmio_pl1_watts()
                .is_some_and(|live| live != pending.expected_pl1 as i32);
            if !needs_reapply {
                return (pending.generation, Some(CommandOutcome::NoOp));
            }
            if verify_gen.load(Ordering::Acquire) != pending.generation {
                return (pending.generation, None);
            }
            let res = rt.handle_command(CommandEnvelope {
                request_id: id,
                expected_generation: Some(rt.coordinator().state().generation),
                supersede_key: Some("cpu_power_limits".to_owned()),
                command: HardwareCommand::SetCpuPowerLimits {
                    pl1_watts: pending.pl1_watts,
                    pl2_watts: pending.pl2_watts,
                    tau_seconds: pending.tau_seconds,
                },
            });
            (pending.generation, Some(res.outcome))
        }));
    }

    pub(super) fn finish_game_pl1_verify(&mut self) {
        let Some((generation, outcome)) = take_ready(&mut self.game_pl1_verify_rx) else {
            return;
        };
        if self.game_pl1_verify_gen.load(Ordering::Acquire) != generation {
            return;
        }
        if let Some(outcome) = outcome
            && !matches!(outcome, CommandOutcome::Applied | CommandOutcome::NoOp)
        {
            self.log.logger().warn(&format!(
                "Deferred game PL1 verification reapply finished with {outcome:?}."
            ));
        }
    }

    fn game_command_outcome(
        &mut self,
        command: HardwareCommand,
        key: &str,
    ) -> Option<CommandOutcome> {
        self.send_command(command, Some(key))
    }

    fn game_command(&mut self, command: HardwareCommand, key: &str) -> bool {
        matches!(
            self.game_command_outcome(command, key),
            Some(CommandOutcome::Applied | CommandOutcome::NoOp)
        )
    }

    // Track successful writes separately. A handoff or a cleared override must
    // release settings owned by the previous game even if the new one omits them.
    fn transition_game_settings(
        &mut self,
        mode: PowerMode,
        mut next: Overrides,
        base: &GlobalTuningSnapshot,
        transition: Transition,
    ) -> bool {
        let resume = transition == Transition::Resume;
        let mode_swapped = transition == Transition::ModeSwitched;
        if transition == Transition::Restore {
            self.cancel_game_pl1_verify();
        }
        if next.limits
            && (next.pl1.is_some() || next.pl2.is_some() || next.tau.is_some())
            && self.game_cpu_limits.is_none()
            && let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend
        {
            // Capture before a mode change can rewrite either register set.
            match runtime.capture_game_cpu_limits() {
                Ok(captured) => self.game_cpu_limits = Some(captured),
                Err(err) => {
                    self.log.logger().warn(&format!(
                        "Failed to capture baseline CPU power limits for game session: {err}"
                    ));
                }
            }
        }
        let mode_changed = mode != self.state.active_mode;
        if mode_changed && !self.game_command(HardwareCommand::SetPowerMode(mode), "power_mode") {
            return false;
        }
        // Wait for Acer EC / Intel DTT to finish applying the destination mode before
        // writing CPU power limits or PROCHOT overrides so firmware doesn't clobber them.
        // Hotkey mode switches already settle inside `manual_mode`'s hardware worker job.
        if mode_changed
            && !self.simulate_mode
            && let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend
        {
            runtime.settle_after_power_mode_switch(mode);
        }
        // A power mode switch can reset the EC, even if the next operation fails.
        let reapply = mode_changed || resume || mode_swapped;
        self.game_fans_pending |= reapply;
        let changed = reapply;
        let prev = self.session_applied;
        let mut ok = true;
        if !next.limits {
            next.pl1 = None;
            next.pl2 = None;
            next.tau = None;
        } else {
            next.tau = next.tau.filter(|&t| t > 0);
        }
        let dropped = preysense_core::hardware_runtime::game_limits::GameCpuLimitFields {
            pl1: prev.pl1.is_some() && next.pl1.is_none(),
            pl2: prev.pl2.is_some() && next.pl2.is_none(),
            tau: prev.tau.is_some() && next.tau.is_none(),
        };
        let firmware_reloaded_limits =
            (mode_changed || mode_swapped) && transition != Transition::Restore;
        let mut cpu_ok = true;
        if !dropped.is_empty()
            && firmware_reloaded_limits
            && !self.simulate_mode
        {
            // Firmware just loaded the destination mode's factory limits; do not
            // overwrite them with the pre-game baseline captured for another mode.
            if dropped.pl1 {
                self.session_applied.pl1 = None;
            }
            if dropped.pl2 {
                self.session_applied.pl2 = None;
            }
            if dropped.tau {
                self.session_applied.tau = None;
            }
        } else if !dropped.is_empty()
            && let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend
        {
            let id = RequestId(self.next_request_id);
            self.next_request_id = self.next_request_id.wrapping_add(1);
            cpu_ok = self.game_cpu_limits.as_ref().is_some_and(|baseline| {
                matches!(
                    runtime
                        .restore_game_cpu_limits(id, baseline, dropped)
                        .outcome,
                    CommandOutcome::Applied | CommandOutcome::NoOp
                )
            });
            if cpu_ok {
                if dropped.pl1 {
                    self.session_applied.pl1 = None;
                }
                if dropped.pl2 {
                    self.session_applied.pl2 = None;
                }
                if dropped.tau {
                    self.session_applied.tau = None;
                }
            }
        }
        let delta = |old: Option<u32>, value: Option<u32>, original: i32| {
            if old == value && !changed {
                None
            } else if self.simulate_mode && old.is_some() && value.is_none() {
                u32::try_from(original).ok().filter(|x| *x > 0)
            } else {
                value
            }
        };
        let pl1_watts = delta(prev.pl1, next.pl1, base.cpu_pl1_watts);
        let pl2_watts = delta(prev.pl2, next.pl2, base.cpu_pl2_watts);
        let tau_seconds = delta(prev.tau, next.tau, base.cpu_tau_seconds);
        if cpu_ok && (pl1_watts.is_some() || pl2_watts.is_some() || tau_seconds.is_some()) {
            self.cancel_game_pl1_verify();
            let recoverable = if self.simulate_mode {
                (pl1_watts.is_none() || (5..=250).contains(&base.cpu_pl1_watts))
                    && (pl2_watts.is_none() || (5..=250).contains(&base.cpu_pl2_watts))
            } else {
                self.game_cpu_limits.is_some()
            };
            let outcome = if recoverable {
                self.game_command_outcome(
                    HardwareCommand::SetCpuPowerLimits {
                        pl1_watts,
                        pl2_watts,
                        tau_seconds,
                    },
                    "cpu_power_limits",
                )
            } else {
                None
            };
            cpu_ok = matches!(outcome, Some(CommandOutcome::Applied | CommandOutcome::NoOp));
            // Schedule a non-blocking, cancellable post-apply check after a mode switch
            // to catch late DTT init races without sleeping on the UI or worker thread.
            if cpu_ok
                && changed
                && transition != Transition::Restore
                && !self.simulate_mode
                && let Some(expected_pl1) = pl1_watts
            {
                let generation = self.game_pl1_verify_gen.load(Ordering::Acquire);
                self.pending_game_pl1_verify = Some(PendingGamePl1Verify {
                    generation,
                    game_generation: self.game_session.generation(),
                    mode,
                    expected_pl1,
                    pl1_watts,
                    pl2_watts,
                    tau_seconds,
                    due: Instant::now() + Duration::from_millis(120),
                });
            }
            if cpu_ok {
                self.session_applied.pl1 = next.pl1;
                self.session_applied.pl2 = next.pl2;
                self.session_applied.tau = next.tau;
            } else if outcome == Some(CommandOutcome::PartialFailure) {
                // Mark attempted CPU fields so exit/rollback triggers restoration
                // instead of discarding the captured recovery snapshot.
                if pl1_watts.is_some() {
                    self.session_applied.pl1 = next.pl1.or(pl1_watts);
                }
                if pl2_watts.is_some() {
                    self.session_applied.pl2 = next.pl2.or(pl2_watts);
                }
                if tau_seconds.is_some() {
                    self.session_applied.tau = next.tau.or(tau_seconds);
                }
            }
        }
        // Stop acquiring overrides on failure. Restoration still attempts every
        // owned field so an unavailable CPU driver cannot prevent fan recovery.
        if !cpu_ok && transition != Transition::Restore {
            return false;
        }
        ok &= cpu_ok;
        // Apply resolved PROCHOT (`Game > Mode > Factory`) through the shared lifecycle.
        let thermal_target = next
            .thermal_limit_celsius
            .filter(|_| next.thermal_limit)
            .and_then(|c| u8::try_from(c).ok());
        let prev_thermal = prev
            .thermal_limit_celsius
            .filter(|_| prev.thermal_limit)
            .and_then(|c| u8::try_from(c).ok());
        if thermal_target != prev_thermal || changed || transition == Transition::Restore {
            self.apply_prochot_override(mode, thermal_target, false);
            self.session_applied.thermal_limit = thermal_target.is_some();
            self.session_applied.thermal_limit_celsius = thermal_target.map(u32::from);
        }
        let cap = next.gpu_watts.filter(|_| next.gpu);
        if cap != prev.gpu_watts || (changed && cap.is_some()) {
            let target = cap.or_else(|| {
                base.gpu_power_limit_watts
                    .and_then(|w| u32::try_from(w).ok())
            });
            if self.request_gpu_cap(target) {
                self.session_applied.gpu_watts = cap;
            } else {
                ok = false;
            }
        }
        if next.fans != prev.fans || self.game_fans_pending {
            let target = next.fans.unwrap_or(base.fan_mode);
            let result = if target == preysense_contracts::FanControlMode::Custom {
                self.apply_custom_fans(mode)
            } else {
                self.disarm_software_fan_loop();
                if (!self.game_fans_pending && prev.fans.unwrap_or(base.fan_mode) == target)
                    || self.game_command(
                        HardwareCommand::Fan(FanCommand::SetMode(target)),
                        "fan_mode",
                    )
                {
                    FanApply::Applied
                } else {
                    FanApply::Rejected
                }
            };
            self.game_fans_pending = result != FanApply::Applied;
            match result {
                FanApply::Applied => self.session_applied.fans = next.fans,
                FanApply::ModeOnly => self.session_applied.fans = Some(target),
                FanApply::Rejected => {}
            }
            ok &= !self.game_fans_pending;
            let _ = self.sync_telemetry_demand();
        }
        if !ok && transition != Transition::Restore {
            return false;
        }
        if (next.windows != prev.windows || changed || self.game_windows_pending)
            && !self.simulate_mode
            && !self.shut_down
        {
            let mode_applies_windows = self.store.read(|cfg| {
                let t = &cfg.profiles.mode(mode_config_key(mode)).tuning;
                t.apply_windows_power_mode
                    && !matches!(
                        t.windows_power_mode.as_option().copied(),
                        Some(preysense_config::schema::WindowsPowerMode::Unchanged)
                    )
            });
            let skip_restore = transition == Transition::Restore
                && next.windows.is_none()
                && matches!(
                    prev.windows,
                    None | Some(preysense_config::schema::WindowsPowerMode::Unchanged)
                );
            let _ = mode_applies_windows;
            if skip_restore {
                self.game_windows_pending = false;
                self.session_applied.windows = next.windows;
            } else {
                let applied =
                    windows_power::apply(mode, next.windows, self.live_mode_power_source());
                self.game_windows_pending = !applied;
                if applied {
                    self.session_applied.windows = next.windows;
                }
                ok &= applied;
            }
        }
        let request = policy(next);
        if (resume && request.apply_enabled)
            || request != policy(prev)
            || (!request.apply_enabled && self.owns_processor_policy())
        {
            if self.write_processor_policy(&request) {
                self.session_applied.boost = next.boost;
                self.session_applied.boost_mode = next.boost_mode;
                self.session_applied.frequency = next.frequency;
                self.session_applied.p_core = next.p_core;
                self.session_applied.e_core = next.e_core;
            } else {
                ok = false;
            }
        }
        ok
    }

    pub(super) fn session_fan_override(&self) -> Option<preysense_contracts::FanControlMode> {
        self.session_applied
            .fans
            .filter(|_| self.game_session.is_active())
    }

    pub(super) fn apply_effective_fan_profile(&mut self) {
        match self.session_fan_override() {
            None => self.apply_active_fan_profile(),
            Some(preysense_contracts::FanControlMode::Custom) => {
                self.apply_custom_fans(self.state.active_mode);
                let _ = self.sync_telemetry_demand();
            }
            Some(target) => {
                self.disarm_software_fan_loop();
                self.send_command(
                    HardwareCommand::Fan(FanCommand::SetMode(target)),
                    Some("fan_mode"),
                );
                let _ = self.sync_telemetry_demand();
            }
        }
    }

    pub(super) fn sync_effective_software_fan_curve(&mut self) {
        match self.session_fan_override() {
            None => self.sync_software_fan_curve_config(),
            Some(_) if self.has_active_software_fan_curve() => {
                let mode = self.state.active_mode;
                let (_, _, resp, profile, _, _) = self.build_active_fan_profile_spec(mode);
                self.arm_session_software_fans(mode, profile, resp);
                let _ = self.sync_telemetry_demand();
            }
            Some(_) => {
                self.disarm_software_fan_loop();
                let _ = self.sync_telemetry_demand();
            }
        }
    }

    fn arm_session_software_fans(
        &mut self,
        mode: PowerMode,
        mut profile: FanCurveProfile,
        resp: CoreSoftwareFanResponseMode,
    ) -> bool {
        if let HardwareBackendSlot::Production {
            runtime,
            events,
            identity_loaded,
        } = &mut self.backend
        {
            HardwareBackendSlot::ensure_production_identity(
                &self.store,
                runtime,
                events,
                identity_loaded,
            );
            if profile.rom_curve.is_none() && runtime.factory_fan_table(mode).is_none() {
                profile.rom_curve = runtime.rom_fan_curve_or_qualify(mode);
            }
            runtime.configure_software_fan_curve(Some(profile), resp);
            let now_ms = now_ns() / 1_000_000;
            while let Ok(ev) = events.try_recv() {
                self.state.apply_hardware_event(ev, now_ms);
            }
            runtime.is_software_fan_curve_active()
        } else {
            self.game_command(
                HardwareCommand::Fan(FanCommand::SetMode(
                    preysense_contracts::FanControlMode::Custom,
                )),
                "fan_mode",
            )
        }
    }

    pub(super) fn apply_custom_fans(&mut self, mode: PowerMode) -> FanApply {
        use preysense_contracts::{FanControlMethod, FanControlMode};
        let (_, method, resp, profile, cpu_boost, gpu_boost) =
            self.build_active_fan_profile_spec(mode);
        let applied = match method {
            FanControlMethod::Software if !profile.software_cooling_points.is_empty() => {
                self.arm_session_software_fans(mode, profile, resp)
            }
            FanControlMethod::NativeEc
                if profile
                    .native_stages
                    .as_ref()
                    .is_some_and(|s| !s.is_empty()) =>
            {
                self.disarm_software_fan_loop();
                let req_id = RequestId(self.next_request_id);
                self.next_request_id = self.next_request_id.wrapping_add(1);
                if let HardwareBackendSlot::Production {
                    runtime,
                    events,
                    identity_loaded,
                } = &mut self.backend
                {
                    HardwareBackendSlot::ensure_production_identity(
                        &self.store,
                        runtime,
                        events,
                        identity_loaded,
                    );
                    let res =
                        runtime.apply_native_fan_profile(req_id, mode.to_wmi_byte(), &profile);
                    if !matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
                        self.log.logger().warn(&format!(
                            "Native EC fan profile apply finished with {:?}: {}",
                            res.outcome,
                            res.detail.as_deref().unwrap_or("")
                        ));
                    }
                    let now_ms = now_ns() / 1_000_000;
                    while let Ok(ev) = events.try_recv() {
                        self.state.apply_hardware_event(ev, now_ms);
                    }
                    matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp)
                } else {
                    self.game_command(
                        HardwareCommand::Fan(FanCommand::SetMode(FanControlMode::Custom)),
                        "fan_mode",
                    )
                }
            }
            _ => {
                self.disarm_software_fan_loop();
                let is_curve_method =
                    matches!(method, FanControlMethod::Software | FanControlMethod::NativeEc);
                let has_curve_authority = match &self.backend {
                    HardwareBackendSlot::Production { runtime, .. } => {
                        runtime.has_complete_custom_fan_authority()
                    }
                    HardwareBackendSlot::Simulator(_) => false,
                };
                if is_curve_method && has_curve_authority {
                    // Curve-editor models without a saved curve must not fall back to
                    // SetBoostPercent(0, 0) (spams Unsupported or commands 0% fan speed).
                    self.log.logger().warn(&format!(
                        "Custom fan profile for {} rejected: no curve points configured for {method:?}.",
                        mode_config_key(mode)
                    ));
                    return FanApply::Rejected;
                }
                let (Some(cpu_boost), Some(gpu_boost)) = (cpu_boost, gpu_boost) else {
                    if is_curve_method
                        && matches!(self.backend, HardwareBackendSlot::Production { .. })
                    {
                        self.log.logger().warn(&format!(
                            "Custom fan profile for {} rejected: no curve points or boost overrides configured.",
                            mode_config_key(mode)
                        ));
                        return FanApply::Rejected;
                    }
                    return if self.game_command(
                        HardwareCommand::Fan(FanCommand::SetMode(FanControlMode::Custom)),
                        "fan_mode",
                    ) {
                        if matches!(self.backend, HardwareBackendSlot::Simulator(_)) {
                            FanApply::Applied
                        } else {
                            FanApply::ModeOnly
                        }
                    } else {
                        FanApply::Rejected
                    };
                };
                if !self.game_command(
                    HardwareCommand::Fan(FanCommand::SetMode(FanControlMode::Custom)),
                    "fan_mode",
                ) {
                    return FanApply::Rejected;
                }
                if !self.game_command(
                    HardwareCommand::Fan(FanCommand::SetBoostPercent {
                        cpu: cpu_boost,
                        gpu: gpu_boost,
                    }),
                    "fan_boost",
                ) {
                    return FanApply::ModeOnly;
                }
                true
            }
        };
        if applied {
            FanApply::Applied
        } else {
            FanApply::Rejected
        }
    }

    fn restore_game_baseline(&mut self, base: &GlobalTuningSnapshot) -> bool {
        let Some(mode) = power_mode_from_u8(base.power_mode) else {
            return false;
        };
        let mode =
            if mode.requires_ac() && self.live_mode_power_source() == PowerSourceKind::Battery {
                self.store
                    .read(|cfg| battery_mode_from_u8(cfg.session.battery_power_mode))
            } else {
                mode
            };
        self.transition_game_settings(mode, Overrides::default(), base, Transition::Restore)
    }

    pub(super) fn close_quick_gaming_tuning_window(&mut self) {
        if self
            .windows
            .quick_gaming
            .as_ref()
            .is_some_and(|w| w.with_view(|v| v.mode == crate::views_hw::QuickGamingMode::Tuning))
        {
            self.windows
                .close_surface(WindowSurfaceId::QuickGaming, &mut self.state.window_coordinator);
        }
    }

    pub(super) fn restore_active_game_session(&mut self) -> bool {
        let transition = self.begin_game_exit_display_return();
        let session = Arc::clone(&self.game_session);
        let baseline = session.captured_global_config();
        let restored = session.restore_with(true, || {
            baseline
                .as_ref()
                .is_none_or(|base| self.restore_game_baseline(base))
        });
        self.complete_display_return(transition);
        self.sync_display_return_context();
        if restored {
            self.session_edit = None;
            self.session_applied = Overrides::default();
            self.game_cpu_limits = None;
            self.apply_saved_mode_tuning(self.state.active_mode);
            self.close_quick_gaming_tuning_window();
        }
        restored
    }

    /// Restores OS-level game overrides (display refresh, Windows power mode, and processor
    /// policy) during shutdown when the background hardware owner thread holds `runtime`.
    pub(super) fn restore_os_game_overrides_on_shutdown(&mut self) {
        let transition = self.begin_game_exit_display_return();
        let baseline = self.game_session.captured_global_config();
        if let Some(base) = baseline.as_ref()
            && let Some(raw_mode) = power_mode_from_u8(base.power_mode)
        {
            let mode = if raw_mode.requires_ac()
                && self.live_mode_power_source() == PowerSourceKind::Battery
            {
                self.store
                    .read(|cfg| battery_mode_from_u8(cfg.session.battery_power_mode))
            } else {
                raw_mode
            };
            if !self.simulate_mode {
                let saved_windows = self.store.read(|cfg| {
                    let t = &cfg.profiles.mode(mode_config_key(mode)).tuning;
                    t.apply_windows_power_mode
                        .then_some(t.windows_power_mode.as_option().copied())
                        .flatten()
                });
                if let Some(win_mode) = saved_windows {
                    let _ = windows_power::apply(
                        mode,
                        Some(win_mode),
                        self.live_mode_power_source(),
                    );
                } else if self.session_applied.windows.is_some() {
                    let _ = windows_power::apply(mode, None, self.live_mode_power_source());
                }
            }
            let request = policy(Overrides::default());
            if self.owns_processor_policy() {
                let _ = self.write_processor_policy(&request);
            }
        }
        self.complete_display_return(transition);
        self.sync_display_return_context();
    }
}
