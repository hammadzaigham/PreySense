//! Stage manual changes until game and power events in this batch have been handled.
//! The hardware owner holds display-return protection through firmware readback.
use super::*;

pub(super) struct ModeWork {
    request_id: RequestId,
    mode: PowerMode,
    source: PowerSourceKind,
    physical_source: PowerSourceKind,
    draft: Option<Overrides>,
    previous: Option<PowerMode>,
    scheduled: bool,
    from_hotkey: bool,
}

pub(super) struct ModeReport {
    work: ModeWork,
    outcome: CommandOutcome,
    detail: Option<String>,
}

impl AppRuntimeCore {
    pub(super) fn stage_manual_mode(
        &mut self,
        env: CommandEnvelope,
        mode: PowerMode,
        source: PowerSourceKind,
        now_ms: u64,
        previous: Option<PowerMode>,
    ) {
        self.stage_manual_mode_inner(env, mode, source, now_ms, previous, false);
    }

    pub(super) fn stage_hotkey_mode(
        &mut self,
        env: CommandEnvelope,
        mode: PowerMode,
        source: PowerSourceKind,
        now_ms: u64,
        previous: Option<PowerMode>,
    ) {
        self.stage_manual_mode_inner(env, mode, source, now_ms, previous, true);
    }

    fn stage_manual_mode_inner(
        &mut self,
        mut env: CommandEnvelope,
        mode: PowerMode,
        source: PowerSourceKind,
        now_ms: u64,
        previous: Option<PowerMode>,
        from_hotkey: bool,
    ) {
        env.request_id = RequestId(self.next_request_id);
        self.next_request_id = self.next_request_id.wrapping_add(1);
        let scheduled = self.state.mode_scheduler.in_flight_mode() == Some(mode);
        self.state.mode_request_id = scheduled.then_some(env.request_id);
        let draft = self.pending_tuning.take();
        if self.simulate_mode {
            let outcome = self.dispatch_envelope(env, now_ms);
            self.finish_manual_mode_inner(
                mode,
                source,
                outcome,
                now_ms,
                draft,
                previous,
                from_hotkey,
            );
            return;
        }
        self.staged_mode = Some(ModeWork {
            request_id: env.request_id,
            mode,
            source,
            physical_source: self.raw_power_source(),
            draft,
            previous,
            scheduled,
            from_hotkey,
        });
    }

    pub(super) fn dispatch_staged_mode(&mut self) {
        if self.manual_mode_rx.is_some() {
            // Keep the latest staged mode queued until the in-flight transaction completes.
            return;
        }
        let Some(work) = self.staged_mode.take() else {
            return;
        };
        if (self.game_session.is_active() && !work.from_hotkey)
            || self.suspended
            || self.shut_down
            || (work.scheduled && self.state.mode_scheduler.in_flight_mode() != Some(work.mode))
        {
            self.state.mode_scheduler.cancel();
            self.state.mode_request_id = None;
            return;
        }
        self.ensure_backend_identity();
        self.sync_display_return_context();
        let routing = self.display_return_routing();
        let guard = Arc::clone(&self.display_return_guard);
        let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend else {
            return;
        };
        optimus_guard::install_display_return_guard(runtime, &guard);
        self.manual_mode_rx = Some(runtime.transaction(move |rt| {
            let backend = rt.coordinator_mut().backend_mut();
            if backend.power_source() != work.physical_source
                || (work.mode.requires_ac() && work.source != PowerSourceKind::Ac)
            {
                return ModeReport {
                    work,
                    outcome: CommandOutcome::Rejected,
                    detail: Some("power source or AC requirement changed before apply".to_owned()),
                };
            }
            // A firmware hotkey or a power event may have invalidated a cached no-op.
            if rt.coordinator().state().power_mode.confirmed == Some(work.mode) {
                let live = rt.coordinator_mut().backend_mut().read_power_mode().ok();
                rt.coordinator_mut().sync_power_mode(live);
            }
            let backend = rt.coordinator_mut().backend_mut();
            let transition = backend
                .manual_mode_needs_display_return_protection(routing)
                .then(|| {
                    let transition = guard.begin();
                    backend.release_nvidia_resources_for_display_return();
                    transition
                });
            let result = rt.handle_command(CommandEnvelope {
                request_id: work.request_id,
                expected_generation: Some(rt.coordinator().state().generation),
                supersede_key: Some("power_mode".into()),
                command: HardwareCommand::SetPowerMode(work.mode),
            });
            if let Some(transition) = transition {
                transition.complete();
            }
            ModeReport {
                work,
                outcome: result.outcome,
                detail: result.detail,
            }
        }));
    }

    pub(super) fn finish_owner_mode(&mut self) {
        let Some(ModeReport {
            work,
            outcome,
            detail,
        }) = take_ready(&mut self.manual_mode_rx)
        else {
            return;
        };
        if !matches!(outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
            let reason = detail
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(sanitize_local_text);
            match reason {
                Some(text) => self.log.logger().warn(&format!(
                    "Manual power mode {:?} ({:?}) finished with {outcome:?}: {text}",
                    work.mode, work.source
                )),
                None => self.log.logger().warn(&format!(
                    "Manual power mode {:?} ({:?}) finished with {outcome:?}.",
                    work.mode, work.source
                )),
            }
        }
        if self.suspended
            || (self.game_session.is_active() && !work.from_hotkey)
            || work.source != self.live_mode_power_source()
        {
            self.state.mode_scheduler.cancel();
            self.state.mode_request_id = None;
            return;
        }
        self.finish_manual_mode_inner(
            work.mode,
            work.source,
            Some(outcome),
            now_ns() / 1_000_000,
            work.draft,
            work.previous,
            work.from_hotkey,
        );
    }
}
