//! Ordered recovery after launch or interactive resume. The owner serializes
//! firmware access with sampling. Only the confirmed mode can select a profile.
use super::*;
use preysense_config::schema::PreySenseConfigV5;
use preysense_core::cpu::profile_manager::resolve_fallback_mode;

pub(super) struct RestoreReport {
    resume: bool,
    saved: bool,
    source: PowerSourceKind,
    mode: Option<PowerMode>,
    modes: Vec<PowerMode>,
    active_game: bool,
    calibration: Option<bool>,
    overdrive: Option<bool>,
    prochot_restored: bool,
    failures: Vec<String>,
    skipped: Vec<String>,
}

fn compact_log_reason(raw: &str) -> String {
    let cleaned = sanitize_local_text(raw);
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.len() > 200 {
        let end = collapsed.floor_char_boundary(197);
        format!("{}...", &collapsed[..end])
    } else {
        collapsed
    }
}

fn format_command_issue(outcome: CommandOutcome, detail: Option<&str>) -> String {
    let detail = detail.map(compact_log_reason).filter(|s| !s.is_empty());
    match detail {
        Some(text) => format!("{outcome:?}: {text}"),
        None => format!("{outcome:?}"),
    }
}

fn record_command_result(
    item: &'static str,
    outcome: CommandOutcome,
    detail: Option<&str>,
    failures: &mut Vec<String>,
    skipped: &mut Vec<String>,
) -> bool {
    match outcome {
        CommandOutcome::Applied | CommandOutcome::NoOp => true,
        CommandOutcome::Unsupported => {
            skipped.push(format!("{item} ({})", format_command_issue(outcome, detail)));
            false
        }
        _ => {
            failures.push(format!("{item} ({})", format_command_issue(outcome, detail)));
            false
        }
    }
}

fn record_backend_error(
    item: &'static str,
    err: HardwareBackendError,
    failures: &mut Vec<String>,
    skipped: &mut Vec<String>,
) {
    let entry = format!("{item} ({})", compact_log_reason(&err.to_string()));
    if matches!(err, HardwareBackendError::Unsupported(_)) {
        skipped.push(entry);
    } else {
        failures.push(entry);
    }
}

fn restore_context_label(report: &RestoreReport) -> String {
    let phase = if report.resume { "resume" } else { "startup" };
    let mode = report
        .mode
        .map_or_else(|| "unknown".to_owned(), |m| format!("{m:?}"));
    let saved = if report.saved { "yes" } else { "no" };
    format!(
        "{phase}, source={:?}, mode={mode}, saved={saved}",
        report.source
    )
}

fn format_restore_messages(report: &RestoreReport) -> (Option<String>, Option<String>) {
    let ctx = restore_context_label(report);
    let warn = (!report.failures.is_empty()).then(|| {
        format!(
            "Session restore ({ctx}) failed or could not confirm: {}",
            report.failures.join("; ")
        )
    });
    let info = (!report.skipped.is_empty()).then(|| {
        format!(
            "Session restore ({ctx}) skipped unsupported: {}",
            report.skipped.join("; ")
        )
    });
    (warn, info)
}

fn requested_mode(
    cfg: &PreySenseConfigV5,
    source: PowerSourceKind,
    modes: &[PowerMode],
) -> Option<PowerMode> {
    let requested = match source {
        PowerSourceKind::Battery => battery_mode_from_u8(cfg.session.battery_power_mode),
        PowerSourceKind::Ac => {
            power_mode_from_u8(cfg.session.ac_power_mode).unwrap_or(PowerMode::Balanced)
        }
        PowerSourceKind::Unknown => return None,
    };
    let selected = resolve_fallback_mode(requested, modes, source);
    (modes.contains(&selected) && (!selected.requires_ac() || source == PowerSourceKind::Ac))
        .then_some(selected)
}

pub(super) fn adapter_authorized(cfg: &PreySenseConfigV5, watts: u32) -> bool {
    watts < 330 || cfg.profiles.adapter_power_limit_confirmed_watts == Some(watts)
}

fn confirmed_adapter(cfg: &PreySenseConfigV5, source: PowerSourceKind) -> Option<u32> {
    let watts = *cfg.profiles.adapter_power_limit_watts.as_option()?;
    (source == PowerSourceKind::Ac && adapter_authorized(cfg, watts)).then_some(watts)
}

fn restore(
    rt: &mut HardwareRuntime,
    cfg: &PreySenseConfigV5,
    saved: bool,
    resume: bool,
    game_mode: Option<PowerMode>,
    id: u64,
) -> RestoreReport {
    let mut failures = Vec::new();
    let mut skipped = Vec::new();
    let id = std::cell::Cell::new(id);
    let command = |rt: &mut HardwareRuntime, command| {
        let next = id.get().wrapping_add(1);
        id.set(next);
        rt.handle_command(CommandEnvelope {
            request_id: RequestId(next),
            expected_generation: Some(rt.coordinator().state().generation),
            supersede_key: None,
            command,
        })
    };
    if resume && let Err(err) = rt.notify_resume() {
        failures.push(format!("fan ownership ({})", compact_log_reason(&err)));
    }
    if saved && game_mode.is_none() {
        match cfg.parse_advanced_cpu_tuning() {
            Ok(Some(settings)) => {
                if let Some(cores) = settings.p_cores {
                    let requests: Vec<_> = cores
                        .into_iter()
                        .map(|(k, v)| (k, v.and_then(|e| e.max_ratio)))
                        .collect();
                    if let Err(err) = rt.apply_advanced_cpu_tuning(&requests) {
                        failures.push(format!("advanced CPU tuning ({})", compact_log_reason(&err)));
                    }
                }
            }
            Ok(None) => {}
            Err(err) => {
                failures.push(format!(
                    "advanced CPU tuning (invalid config: {})",
                    compact_log_reason(&err.to_string())
                ));
            }
        }
    }
    let source = rt.coordinator().backend().power_source();
    let mut mode = rt.coordinator_mut().backend_mut().read_power_mode().ok();
    rt.coordinator_mut().sync_power_mode(mode);
    let modes = rt
        .coordinator_mut()
        .backend_mut()
        .probe_supported_power_modes();
    let active_game = mode.is_some()
        && game_mode.is_some_and(|m| {
            modes.contains(&m) && (!m.requires_ac() || source == PowerSourceKind::Ac)
        });
    if saved
        && game_mode.is_none()
        && mode.is_some()
        && let Some(target) = requested_mode(cfg, source, &modes)
        && mode != Some(target)
    {
        let res = command(rt, HardwareCommand::SetPowerMode(target));
        record_command_result(
            "power mode",
            res.outcome,
            res.detail.as_deref(),
            &mut failures,
            &mut skipped,
        );
        mode = rt.coordinator_mut().backend_mut().read_power_mode().ok();
        rt.coordinator_mut().sync_power_mode(mode);
    }
    let mut prochot_restored = false;
    if saved
        && game_mode.is_none()
        && let Some(thermal) = &cfg.profiles.cpu_thermal_limit
    {
        let baseline_offset = thermal.baseline.as_ref().map(|b| b.offset_celsius);
        rt.set_persisted_cpu_thermal_limit_baseline(baseline_offset);
        if thermal.restore_pending {
            if let Some(baseline) = &thermal.baseline {
                let next = id.get().wrapping_add(1);
                id.set(next);
                let res = rt.set_cpu_thermal_limit_with_baseline(
                    RequestId(next),
                    rt.coordinator().state().generation,
                    false,
                    None,
                    Some(baseline.offset_celsius),
                );
                record_command_result(
                    "CPU thermal limit recovery",
                    res.outcome,
                    res.detail.as_deref(),
                    &mut failures,
                    &mut skipped,
                );
                if matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp) {
                    prochot_restored = true;
                }
            } else {
                skipped.push("CPU thermal limit recovery (no saved factory baseline)".to_owned());
            }
        } else if thermal.enabled
            && let Some(target) = thermal.target_celsius.and_then(|v| u8::try_from(v).ok())
        {
            let res = command(
                rt,
                HardwareCommand::SetCpuThermalLimit {
                    enabled: true,
                    target_celsius: Some(target),
                },
            );
            record_command_result(
                "CPU thermal limit",
                res.outcome,
                res.detail.as_deref(),
                &mut failures,
                &mut skipped,
            );
        }
    }
    let calibration = match rt.coordinator().backend().reconcile_battery_settings(
        (saved && game_mode.is_none() && source != PowerSourceKind::Unknown)
            .then_some(cfg.battery.charge_limit_enabled),
    ) {
        Ok(active) => Some(active),
        Err(err) => {
            record_backend_error("battery control", err, &mut failures, &mut skipped);
            None
        }
    };
    let mut overdrive = None;
    if saved && game_mode.is_none() && source != PowerSourceKind::Unknown {
        if let Err(err) = rt.set_usb_power_off_charging_cutoff(
            cfg.battery.usb_power_off_charging_cutoff_percent as u8,
        ) {
            record_backend_error("USB charging", err, &mut failures, &mut skipped);
        }
        if let Some(watts) = confirmed_adapter(cfg, source) {
            let res = command(rt, HardwareCommand::SetAdapterPowerLimitWatts(Some(watts)));
            record_command_result(
                "adapter power",
                res.outcome,
                res.detail.as_deref(),
                &mut failures,
                &mut skipped,
            );
        }
    }
    if game_mode.is_none() {
        match rt.coordinator_mut().backend_mut().read_lcd_overdrive() {
            Ok(Some(actual)) => {
                overdrive = Some(actual);
                if saved
                    && matches!(
                        cfg.display.lcd_overdrive_supported,
                        SparseField::Value(true)
                    )
                    && actual != cfg.display.lcd_overdrive_enabled
                {
                    let res = command(rt, HardwareCommand::SetLcdOverdrive(!actual));
                    if record_command_result(
                        "LCD overdrive",
                        res.outcome,
                        res.detail.as_deref(),
                        &mut failures,
                        &mut skipped,
                    ) {
                        overdrive = Some(!actual);
                    } else {
                        overdrive = None;
                    }
                }
            }
            Ok(None) => (),
            Err(err) => {
                record_backend_error("LCD overdrive detection", err, &mut failures, &mut skipped);
            }
        }
    }
    RestoreReport {
        resume,
        saved,
        source,
        mode,
        active_game,
        modes,
        calibration,
        overdrive,
        prochot_restored,
        failures,
        skipped,
    }
}

impl AppRuntimeCore {
    pub(super) fn begin_session_restore(&mut self, resume: bool) {
        if self.simulate_mode || self.shut_down || self.suspended || self.session_restore_rx.is_some()
        {
            return;
        }
        self.ensure_backend_identity();
        let game_mode = self
            .game_session
            .is_active()
            .then_some(self.state.active_mode);
        let cfg = self.store.shared_snapshot();
        let saved = self.has_saved_session || (resume && self.store.persisted_revision() > 0);
        let id = self.next_request_id;
        self.next_request_id = id.wrapping_add(8);
        if let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend {
            self.session_restore_rx = Some(
                runtime.transaction(move |rt| restore(rt, &cfg, saved, resume, game_mode, id)),
            );
        }
    }

    pub(super) fn finish_session_restore(&mut self) {
        let Some(report) = take_ready(&mut self.session_restore_rx) else {
            return;
        };
        if self.suspended || self.shut_down {
            return;
        }
        let (warn, info) = format_restore_messages(&report);
        if let Some(message) = warn {
            self.log.logger().warn(&message);
        }
        if let Some(message) = info {
            self.log.logger().info(&message);
        }
        if let Some(active) = report.calibration {
            self.battery_calibration_active = active;
        }
        if report.prochot_restored
            && let Err(err) = self.store.mark_dirty_update(Instant::now(), |cfg| {
                if let Some(entry) = cfg.profiles.cpu_thermal_limit.as_mut() {
                    entry.enabled = false;
                    entry.target_celsius = None;
                    entry.restore_pending = false;
                }
            })
        {
            self.log.logger().warn(&format!(
                "Failed to clear recovered CPU thermal limit restore flag: {err}"
            ));
        }
        if let Some(enabled) = report.overdrive {
            if let Err(err) = self.store.mark_dirty_update(Instant::now(), |cfg| {
                cfg.display.lcd_overdrive_supported = SparseField::Value(true);
                cfg.display.lcd_overdrive_enabled = enabled;
            }) {
                self.log.logger().warn(&format!(
                    "Failed to persist LCD overdrive detection: {err}"
                ));
            }
            if self.windows.is_visible(WindowSurfaceId::Settings) {
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
        }
        self.state.power_source = report.source;
        // Keep the last known list if a transient WMI failure returned no modes.
        if !report.modes.is_empty() {
            self.supported_modes = report.modes;
            if let Some(win) = self.windows.settings.as_ref() {
                win.with_view_mut(|view| self.sync_mode_defaults(&mut view.snapshot));
                win.invalidate();
            }
        }
        self.refresh_available_modes(report.source);
        self.last_power_source_for_mode = report.source;
        if report.source == PowerSourceKind::Battery {
            self.mode_key_previous_mode = None;
        }
        if let Some(mode) = report.mode {
            self.state.active_mode = mode;
            self.state.dashboard_model.active_mode = mode;
        }
        if self.game_session.is_active() {
            if report.active_game
                && self.game_session.phase() == preysense_core::games::GameSessionPhase::Active
            {
                if !self.active_game_alive() {
                    self.game_tracking.resume_pending = true;
                    self.seek_game_replacement();
                } else if !self.reapply_game_after_resume() {
                    self.handle_game_process_exit(self.game_session.process_id());
                }
            } else {
                self.handle_game_process_exit(self.game_session.process_id());
            }
        } else if let Some(mode) = report.mode
            && report.source != PowerSourceKind::Unknown
            && report.saved
        {
            self.apply_saved_mode_tuning(mode);
            self.apply_active_fan_profile();
        }
        if report.saved && !self.game_session.is_active() {
            self.apply_auto_refresh_rate_for_source(report.source);
        }
        if self.store.read(|cfg| cfg.overlay.enabled) {
            self.overlay.sync_running_state();
        }
        self.recheck_foreground();
        self.sync_telemetry_demand();
        if !self.lighting_restore.restored_once {
            self.mode_lighting_seen = report.mode;
        }
        if report.resume {
            if report.saved {
                self.begin_resume_lighting_restore(Instant::now());
            }
            if self.windows.is_visible(WindowSurfaceId::ModeSettings) {
                self.request_frequency_limits();
                self.request_tuning_probe();
                self.request_epo_probe();
            }
        } else {
            self.begin_startup_lighting_restore(Instant::now());
        }
        self.sync_open_window_snapshots(WindowSurfaceId::Dashboard);
    }

    pub(super) fn cancel_calibration_for_suspend(&mut self) {
        let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend else {
            return;
        };
        let active = runtime
            .coordinator_mut()
            .backend_mut()
            .battery_calibration_capability()
            .state
            == preysense_contracts::BatteryCalibrationState::Active;
        if active
            && matches!(
                self.send_command(
                    HardwareCommand::SetBatteryCalibration(false),
                    Some("battery_cal")
                ),
                Some(CommandOutcome::Applied | CommandOutcome::NoOp)
            )
        {
            self.battery_calibration_active = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restore_uses_current_source_and_verified_modes() {
        let mut cfg = PreySenseConfigV5::default();
        cfg.session.ac_power_mode = PowerMode::Turbo.to_wmi_byte();
        cfg.session.battery_power_mode = PowerMode::Performance.to_wmi_byte();
        assert_eq!(
            requested_mode(&cfg, PowerSourceKind::Unknown, &PowerMode::ALL),
            None
        );
        assert_eq!(requested_mode(&cfg, PowerSourceKind::Ac, &[]), None);
        assert_eq!(
            requested_mode(&cfg, PowerSourceKind::Battery, &[PowerMode::Turbo]),
            None
        );
        assert_eq!(
            requested_mode(&cfg, PowerSourceKind::Battery, &PowerMode::ALL),
            Some(PowerMode::Eco)
        );
        assert_eq!(
            requested_mode(&cfg, PowerSourceKind::Ac, &PowerMode::ALL),
            Some(PowerMode::Turbo)
        );
        cfg.profiles.adapter_power_limit_watts = SparseField::Value(330);
        assert_eq!(confirmed_adapter(&cfg, PowerSourceKind::Ac), None);
        cfg.profiles.adapter_power_limit_confirmed_watts = Some(330);
        assert_eq!(confirmed_adapter(&cfg, PowerSourceKind::Battery), None);
        assert_eq!(confirmed_adapter(&cfg, PowerSourceKind::Ac), Some(330));
        cfg.profiles.adapter_power_limit_watts = SparseField::Value(400);
        assert_eq!(confirmed_adapter(&cfg, PowerSourceKind::Ac), None);
        cfg.profiles.adapter_power_limit_confirmed_watts = Some(400);
        assert_eq!(confirmed_adapter(&cfg, PowerSourceKind::Ac), Some(400));
        assert!(!adapter_authorized(&cfg, 330));
    }

    #[test]
    fn restore_messages_distinguish_skipped_from_failures_with_context() {
        let mut failures = Vec::new();
        let mut skipped = Vec::new();

        record_backend_error(
            "battery control",
            HardwareBackendError::TemporarilyUnavailable("Battery state unavailable".into()),
            &mut failures,
            &mut skipped,
        );
        record_backend_error(
            "LCD overdrive detection",
            HardwareBackendError::Unsupported("not present".into()),
            &mut failures,
            &mut skipped,
        );
        assert!(!record_command_result(
            "power mode",
            CommandOutcome::Rejected,
            Some("  policy\ncheck failed  "),
            &mut failures,
            &mut skipped
        ));

        let report = RestoreReport {
            resume: false,
            saved: true,
            source: PowerSourceKind::Ac,
            mode: Some(PowerMode::Balanced),
            modes: PowerMode::ALL.to_vec(),
            active_game: false,
            calibration: None,
            overdrive: None,
            prochot_restored: false,
            failures,
            skipped,
        };
        let (warn, info) = format_restore_messages(&report);
        let warn = warn.expect("warning expected");
        assert!(warn.contains("startup, source=Ac, mode=Balanced, saved=yes"));
        assert!(warn.contains("battery control (temporarily unavailable: Battery state unavailable)"));
        assert!(warn.contains("power mode (Rejected: policy check failed)"));
        assert!(!warn.contains('\n'));

        let info = info.expect("info expected");
        assert!(info.contains("skipped unsupported"));
        assert!(info.contains("LCD overdrive detection (unsupported: not present)"));
    }

    #[test]
    fn format_command_issue_omits_empty_detail() {
        assert_eq!(
            format_command_issue(CommandOutcome::TemporarilyUnavailable, None),
            "TemporarilyUnavailable"
        );
        assert_eq!(
            format_command_issue(CommandOutcome::Failed, Some("   ")),
            "Failed"
        );
        assert_eq!(
            format_command_issue(CommandOutcome::Failed, Some("readback mismatch")),
            "Failed: readback mismatch"
        );
    }
}
