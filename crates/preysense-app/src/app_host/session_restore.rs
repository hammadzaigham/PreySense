//! Ordered recovery after launch or interactive resume. The owner serializes
//! firmware access with sampling. Only the confirmed mode can select a profile.
use super::*;
use preysense_config::schema::PreySenseConfigV5;
use preysense_core::cpu::profile_manager::resolve_fallback_mode;
use preysense_core::hardware_runtime::is_known_cool_boost_stub_model;
use preysense_platform::wmi::{WmiError, WmiSession, WmiValue};

const WMI_APGE_COOL_BOOST_KIND_QUERY: u64 = 0x0007;
const WMI_APGE_COOL_BOOST_STATE_QUERY: u64 = 0x0207;
const WMI_APGE_KIND_COOL_BOOST: u8 = 1;
const MODE_SETTLE: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OverdriveRestore {
    Unsupported,
    Supported(bool),
}

pub(super) struct RestoreReport {
    resume: bool,
    saved: bool,
    source: PowerSourceKind,
    usb_c_pd: Option<(bool, Option<u32>)>,
    mode: Option<PowerMode>,
    mode_written: bool,
    modes: Vec<PowerMode>,
    active_game: bool,
    calibration: Option<bool>,
    overdrive: Option<OverdriveRestore>,
    cool_boost_supported: Option<bool>,
    prochot_restored: bool,
    prochot_clear_pending: bool,
    failures: Vec<String>,
    skipped: Vec<String>,
}

fn exec_apge_get_function(
    session: &mut dyn WmiSession,
    path: &str,
    input: u64,
) -> Result<Option<u64>, WmiError> {
    let out = session.exec_method(path, "GetFunction", &[("uiInput", WmiValue::U64(input))])?;
    Ok(out.get_u64("uiOutput"))
}

fn probe_cool_boost_with(
    product_name: &str,
    apge_path: Option<&str>,
    session: &mut dyn WmiSession,
) -> Option<bool> {
    if is_known_cool_boost_stub_model(product_name) {
        return Some(false);
    }
    let path = apge_path?;
    match exec_apge_get_function(session, path, WMI_APGE_COOL_BOOST_KIND_QUERY) {
        Ok(Some(kind))
            if (kind & 0xFF) == 0 && ((kind >> 16) & 0xFF) as u8 == WMI_APGE_KIND_COOL_BOOST => {}
        Err(WmiError::Stalled { .. } | WmiError::ComInit(_) | WmiError::Connect { .. }) => {
            return None;
        }
        Ok(_) | Err(_) => return Some(false),
    }
    match exec_apge_get_function(session, path, WMI_APGE_COOL_BOOST_STATE_QUERY) {
        Ok(Some(val)) => Some((val & 0xFF) == 0),
        Err(WmiError::Stalled { .. } | WmiError::ComInit(_) | WmiError::Connect { .. }) => None,
        Ok(None) | Err(_) => Some(false),
    }
}

pub(super) fn probe_cool_boost_on(rt: &mut HardwareRuntime) -> Option<bool> {
    if rt.coordinator().backend().config().cool_boost_supported {
        return Some(true);
    }
    let product_name = rt.coordinator().backend().config().product_name.clone();
    if is_known_cool_boost_stub_model(&product_name) {
        return Some(false);
    }
    let Some(apge_path) = rt
        .coordinator()
        .backend()
        .config()
        .wmi_apge_object_path
        .clone()
    else {
        return Some(false);
    };
    let subsystems = rt.coordinator_mut().backend_mut().subsystems_mut();
    if subsystems.wmi_session.is_none() {
        let factory = subsystems.wmi_session_factory.as_mut()?;
        subsystems.wmi_session = Some(factory().ok()?);
    }
    let session = subsystems.wmi_session.as_mut()?;
    probe_cool_boost_with(&product_name, Some(&apge_path), session.as_mut())
}

fn read_overdrive_restore(rt: &mut HardwareRuntime) -> Result<OverdriveRestore, HardwareBackendError> {
    match rt.coordinator_mut().backend_mut().read_lcd_overdrive()? {
        Some(actual) => Ok(OverdriveRestore::Supported(actual)),
        None => Ok(OverdriveRestore::Unsupported),
    }
}

pub(super) fn probe_lcd_overdrive_on(rt: &mut HardwareRuntime) -> Option<OverdriveRestore> {
    read_overdrive_restore(rt).ok()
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

pub(super) fn format_command_issue(outcome: CommandOutcome, detail: Option<&str>) -> String {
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

fn confirmed_adapter_for_runtime(
    cfg: &PreySenseConfigV5,
    rt: &HardwareRuntime,
    source: PowerSourceKind,
) -> Option<u32> {
    confirmed_adapter(cfg, source).or_else(|| {
        let watts = *cfg.profiles.adapter_power_limit_watts.as_option()?;
        let factory_default = preysense_core::diagnostics::actp_profiles::try_get_profile(
            &rt.coordinator().backend().config().product_name,
        )
        .map(|p| p.factory_default_watts.max(0) as u32);
        (source == PowerSourceKind::Ac && factory_default.is_some_and(|d| watts <= d))
            .then_some(watts)
    })
}

fn restore(
    rt: &mut HardwareRuntime,
    cfg: &PreySenseConfigV5,
    saved: bool,
    resume: bool,
    game_mode: Option<PowerMode>,
    probe_cool_boost: bool,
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
    let raw_source = rt.coordinator().backend().power_source();
    let usb_c_pd = if raw_source == PowerSourceKind::Ac {
        rt.read_power_inlet_summary()
    } else {
        None
    };
    let usb_c_pd_active = usb_c_pd.is_some_and(|(active, _)| active);
    let source = effective_mode_power_source(raw_source, usb_c_pd_active);
    let backend = rt.coordinator_mut().backend_mut();
    let mut mode_res = backend.read_power_mode();
    let mut mode = mode_res.as_ref().ok().copied();
    let mut modes = backend.probe_supported_power_modes();
    // A provider still starting at logon can miss the first read. Retry discovery
    // once on the hardware owner before selecting a profile or writing a mode.
    if saved
        && game_mode.is_none()
        && source != PowerSourceKind::Unknown
        && (mode.is_none() || modes.is_empty())
    {
        std::thread::sleep(MODE_SETTLE);
        mode_res = backend.read_power_mode();
        mode = mode_res.as_ref().ok().copied();
        if modes.is_empty() {
            modes = backend.probe_supported_power_modes();
        }
        if mode.is_none() || modes.is_empty() {
            let detail = match &mode_res {
                Err(err) => format!("mode read: {}", compact_log_reason(&err.to_string())),
                Ok(_) => "supported modes empty".to_owned(),
            };
            failures.push(format!(
                "power mode discovery unavailable after retry ({detail})"
            ));
        }
    }
    rt.coordinator_mut().sync_power_mode(mode);
    let active_game = mode.is_some()
        && game_mode.is_some_and(|m| {
            modes.contains(&m) && (!m.requires_ac() || source == PowerSourceKind::Ac)
        });
    let mut mode_written = false;
    if saved
        && game_mode.is_none()
        && mode.is_some()
        && let Some(target) = requested_mode(cfg, source, &modes)
        && mode != Some(target)
        && rt.coordinator().backend().power_source() == raw_source
    {
        mode_written = true;
        let res = command(rt, HardwareCommand::SetPowerMode(target));
        record_command_result(
            "power mode",
            res.outcome,
            res.detail.as_deref(),
            &mut failures,
            &mut skipped,
        );
        // Allow Acer EC firmware to finish its async mode transition before reading back
        // the settled power mode and writing PL1/PL2/Tau.
        std::thread::sleep(MODE_SETTLE);
        let backend = rt.coordinator_mut().backend_mut();
        mode = backend.read_power_mode().ok();
        if mode != Some(target) {
            std::thread::sleep(MODE_SETTLE);
            mode = backend.read_power_mode().ok();
        }
        if mode != Some(target)
            && matches!(res.outcome, CommandOutcome::Applied | CommandOutcome::NoOp)
        {
            failures.push(format!(
                "power mode {target:?} did not settle (readback {mode:?})"
            ));
        }
        rt.coordinator_mut().sync_power_mode(mode);
    }
    let mut prochot_restored = false;
    let mut prochot_clear_pending = false;
    if saved
        && game_mode.is_none()
        && let Some(thermal) = &cfg.profiles.cpu_thermal_limit
    {
        let baseline = thermal.baseline.as_ref().map(|b| {
            preysense_core::hardware_runtime::PersistedProchotBaseline {
                hardware_key: b.hardware_key.clone(),
                tj_max_celsius: b.tj_max_celsius,
                offset_celsius: b.offset_celsius,
            }
        });
        rt.set_persisted_cpu_thermal_limit_baseline(baseline.clone());
        if thermal.enabled
            && let Some(target) = thermal.target_celsius.and_then(|v| u8::try_from(v).ok())
        {
            if thermal.restore_pending {
                // Clear stale v4.0.2 restore_pending flags without reverting an enabled limit.
                prochot_clear_pending = true;
            }
            let next = id.get().wrapping_add(1);
            id.set(next);
            let res = rt.reapply_cpu_thermal_limit_with_baseline(
                RequestId(next),
                rt.coordinator().state().generation,
                target,
                baseline.as_ref(),
            );
            record_command_result(
                "CPU thermal limit",
                res.outcome,
                res.detail.as_deref(),
                &mut failures,
                &mut skipped,
            );
        } else if thermal.restore_pending {
            if let Some(baseline) = baseline.as_ref() {
                let next = id.get().wrapping_add(1);
                id.set(next);
                let res = rt.set_cpu_thermal_limit_with_baseline(
                    RequestId(next),
                    rt.coordinator().state().generation,
                    false,
                    None,
                    Some(baseline),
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
                prochot_clear_pending = true;
            }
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
        if let Some(watts) = confirmed_adapter_for_runtime(cfg, rt, raw_source) {
            let prev_confirmed = rt.set_rated_adapter_confirmed(true);
            let res = command(rt, HardwareCommand::SetAdapterPowerLimitWatts(Some(watts)));
            rt.set_rated_adapter_confirmed(prev_confirmed);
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
        match read_overdrive_restore(rt) {
            Ok(OverdriveRestore::Supported(actual)) => {
                overdrive = Some(OverdriveRestore::Supported(actual));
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
                        overdrive = Some(OverdriveRestore::Supported(!actual));
                    } else if res.outcome == CommandOutcome::Unsupported {
                        overdrive = Some(OverdriveRestore::Unsupported);
                    } else {
                        overdrive = None;
                    }
                }
            }
            Ok(OverdriveRestore::Unsupported) => {
                overdrive = Some(OverdriveRestore::Unsupported);
            }
            Err(err) => {
                record_backend_error("LCD overdrive detection", err, &mut failures, &mut skipped);
            }
        }
    }
    let cool_boost_supported = probe_cool_boost.then(|| probe_cool_boost_on(rt)).flatten();
    RestoreReport {
        resume,
        saved,
        source,
        usb_c_pd,
        mode,
        mode_written,
        active_game,
        modes,
        calibration,
        overdrive,
        cool_boost_supported,
        prochot_restored,
        prochot_clear_pending,
        failures,
        skipped,
    }
}

impl AppRuntimeCore {
    pub(super) fn request_cool_boost_probe(&mut self) {
        if self.simulate_mode
            || self.cool_boost_supported.is_some()
            || self.cool_boost_probe_rx.is_some()
        {
            return;
        }
        self.ensure_backend_identity();
        if let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend {
            self.cool_boost_probe_rx = Some(runtime.query(probe_cool_boost_on));
        }
    }

    pub(super) fn apply_cool_boost_support(&mut self, supported: bool) {
        let changed = self.cool_boost_supported != Some(supported);
        self.cool_boost_supported = Some(supported);
        if changed && self.windows.is_visible(WindowSurfaceId::ModeSettings) {
            self.sync_open_window_snapshots(WindowSurfaceId::FanCurve);
        }
    }

    pub(super) fn request_lcd_overdrive_probe(&mut self) {
        if self.simulate_mode || self.lcd_overdrive_probe_rx.is_some() {
            return;
        }
        self.ensure_backend_identity();
        if let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend {
            self.lcd_overdrive_probe_rx = Some(runtime.query(probe_lcd_overdrive_on));
        }
    }

    pub(super) fn apply_lcd_overdrive_restore(&mut self, state: OverdriveRestore) {
        if self.pending_lcd_overdrive.is_some() {
            return;
        }
        let needs_write = self.store.read(|cfg| match state {
            OverdriveRestore::Supported(enabled) => {
                !matches!(cfg.display.lcd_overdrive_supported, SparseField::Value(true))
                    || cfg.display.lcd_overdrive_enabled != enabled
            }
            OverdriveRestore::Unsupported => {
                !matches!(
                    cfg.display.lcd_overdrive_supported,
                    SparseField::Value(false)
                )
            }
        });
        if needs_write {
            if let Err(err) = self.store.mark_dirty_update(Instant::now(), |cfg| match state {
                OverdriveRestore::Supported(enabled) => {
                    cfg.display.lcd_overdrive_supported = SparseField::Value(true);
                    cfg.display.lcd_overdrive_enabled = enabled;
                }
                OverdriveRestore::Unsupported => {
                    cfg.display.lcd_overdrive_supported = SparseField::Value(false);
                }
            }) {
                self.log.logger().warn(&format!(
                    "Failed to persist LCD overdrive detection: {err}"
                ));
            }
            if self.windows.is_visible(WindowSurfaceId::Settings) {
                self.sync_open_window_snapshots(WindowSurfaceId::Settings);
            }
        }
    }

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
        let probe_cool_boost = self.cool_boost_supported.is_none();
        let id = self.next_request_id;
        // Reserve a generous request-ID stride for the commands issued inside `restore()`.
        self.next_request_id = id.wrapping_add(16);
        self.dashboard_mode_rx = None;
        if let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend {
            self.session_restore_rx = Some(runtime.transaction(move |rt| {
                restore(rt, &cfg, saved, resume, game_mode, probe_cool_boost, id)
            }));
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
        if let Some(active) = report.calibration
            && self.pending_battery_calibration.is_none()
        {
            self.battery_calibration_active = active;
        }
        if (report.prochot_restored || report.prochot_clear_pending)
            && let Err(err) = self.store.mark_dirty_update(Instant::now(), |cfg| {
                if let Some(entry) = cfg.profiles.cpu_thermal_limit.as_mut() {
                    if report.prochot_restored {
                        entry.enabled = false;
                        entry.target_celsius = None;
                    }
                    entry.restore_pending = false;
                }
            })
        {
            self.log.logger().warn(&format!(
                "Failed to clear recovered CPU thermal limit restore flag: {err}"
            ));
        }
        if let Some(state) = report.overdrive {
            self.apply_lcd_overdrive_restore(state);
        }
        if let Some(supported) = report.cool_boost_supported {
            self.apply_cool_boost_support(supported);
        }
        if report.saved && report.source == PowerSourceKind::Unknown {
            self.session_restore_pending_source = true;
        } else if report.source != PowerSourceKind::Unknown {
            self.session_restore_pending_source = false;
        }
        if let Some((active, watts)) = report.usb_c_pd {
            self.ac_inlet = if active {
                AcInletState::UsbCPd { watts }
            } else {
                AcInletState::Barrel
            };
            self.usb_c_pd_active = active;
            self.usb_c_pd_watts = watts;
        } else if report.source == PowerSourceKind::Battery {
            self.ac_inlet = AcInletState::Unknown;
            self.usb_c_pd_active = false;
            self.usb_c_pd_watts = None;
        }
        self.state.power_source = report.source;
        // Keep the last known list if a transient WMI failure returned no modes.
        let has_modes = !report.modes.is_empty();
        if has_modes {
            self.supported_modes = report.modes;
            if self.windows.is_visible(WindowSurfaceId::Battery) {
                self.sync_open_window_snapshots(WindowSurfaceId::Battery);
            }
        }
        let mode_source = self.mode_power_source_for(report.source);
        self.refresh_available_modes(mode_source);
        self.last_power_source_for_mode = mode_source;
        if mode_source == PowerSourceKind::Battery {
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
            } else if report.mode.is_some() && has_modes {
                self.handle_game_process_exit(self.game_session.process_id());
            }
        } else if let Some(mode) = report.mode
            && mode_source != PowerSourceKind::Unknown
            && report.saved
        {
            self.apply_saved_mode_tuning(mode);
            self.apply_active_fan_profile();
        }
        if self.store.read(|cfg| cfg.overlay.enabled) {
            self.overlay.sync_running_state();
        }
        self.recheck_foreground();
        self.sync_telemetry_demand();
        let now = Instant::now();
        if report.resume {
            if !self.lighting_restore.restored_once {
                self.mode_lighting_seen = report.mode;
            }
            if report.saved {
                self.begin_resume_lighting_restore(now);
            }
            if self.windows.is_visible(WindowSurfaceId::ModeSettings) {
                self.request_frequency_limits();
                self.request_tuning_probe();
                self.request_epo_probe();
            }
        } else {
            self.request_display_summary();
            if report.saved && mode_source != PowerSourceKind::Unknown {
                self.auto_refresh_retry_pending = mode_source == PowerSourceKind::Battery
                    && self.store.read(|cfg| cfg.display.auto_refresh_rate);
                self.apply_auto_refresh_rate_for_source(mode_source);
            }
            self.sync_startup_mode_lighting(report.mode, report.mode_written, now);
            self.begin_startup_lighting_restore(now);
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
    use preysense_platform::wmi::WmiObject;

    #[test]
    fn battery_boot_recovers_initial_mode_read_and_confirms_eco_on_owner() {
        struct BootWmi {
            first_read: bool,
            mode: PowerMode,
            eco_reads: usize,
        }
        impl WmiSession for BootWmi {
            fn namespace(&self) -> &str {
                "root\\wmi"
            }
            fn get_object(&mut self, _: &str) -> Result<WmiObject, WmiError> {
                Err(WmiError::NotFound("unused".into()))
            }
            fn exec_query(&mut self, _: &str) -> Result<Vec<WmiObject>, WmiError> {
                Ok(Vec::new())
            }
            fn exec_method(
                &mut self,
                _: &str,
                method: &str,
                inputs: &[(&str, WmiValue)],
            ) -> Result<WmiObject, WmiError> {
                let input = inputs.first().and_then(|(_, v)| v.as_u64());
                let value = match (method, input) {
                    ("GetGamingMiscSetting", Some(0x0b)) if std::mem::take(&mut self.first_read) => {
                        return Err(WmiError::NotFound("provider starting".into()));
                    }
                    ("GetGamingMiscSetting", Some(0x0b)) if self.mode == PowerMode::Eco => {
                        self.eco_reads += 1;
                        // The write was acknowledged, then the first settled read failed.
                        if self.eco_reads == 2 {
                            return Err(WmiError::NotFound("transition".into()));
                        }
                        0x0600
                    }
                    ("GetGamingMiscSetting", Some(0x0b)) => u64::from(self.mode.to_wmi_byte()) << 8,
                    ("GetGamingMiscSetting", Some(0x0a)) => 0x4200, // Balanced and Eco
                    ("SetGamingMiscSetting", Some(0x060b)) => {
                        assert_eq!(self.mode, PowerMode::Balanced);
                        self.mode = PowerMode::Eco;
                        0
                    }
                    ("SetGamingMiscSetting", _) => panic!("unexpected mode write"),
                    _ => return Err(WmiError::NotFound("unsupported".into())),
                };
                let mut out = WmiObject::default();
                out.properties.insert("gmOutput".into(), WmiValue::U64(value));
                Ok(out)
            }
        }

        let config = HardwareRuntimeConfig::new("PHN16S-71", Arc::new(SystemClock::new()));
        let mut subsystems = RuntimeSubsystems::with_providers(
            Arc::clone(&config.clock),
            Arc::new(preysense_gpu::power_gate::FakePowerStateProvider::with_power_state(None)),
            Arc::new(|| PowerSourceKind::Battery),
        );
        subsystems.wmi_session = Some(Box::new(BootWmi {
            first_read: true,
            mode: PowerMode::Balanced,
            eco_reads: 0,
        }));
        let (rt, _events) = HardwareRuntimeFactory::open_with_subsystems(config, subsystems);
        let mut owner = crate::services::hardware_owner::RuntimeSlot::new(Box::new(rt));
        owner.start(Duration::from_secs(1), 0).unwrap();
        let (mut core, dir) = super::super::tests::simulated_test_core("battery_boot_owner");
        let HardwareBackendSlot::Simulator(sim) = &mut core.backend else {
            unreachable!()
        };
        sim.power_source = PowerSourceKind::Battery;
        core.store
            .update(|cfg| {
                cfg.session.battery_power_mode = PowerMode::Eco.to_wmi_byte();
                cfg.display.auto_refresh_rate = true;
            })
            .unwrap();
        let cfg = core.store.shared_snapshot();
        let rx = owner.transaction(move |rt| {
            let report = restore(rt, &cfg, true, false, None, false, 1);
            (report, rt.coordinator().state().power_mode.confirmed)
        });
        owner.park(false);
        let (report, confirmed) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        owner.stop();
        assert_eq!(report.source, PowerSourceKind::Battery);
        assert_eq!(report.mode, Some(PowerMode::Eco));
        assert_eq!(report.mode, confirmed);
        assert!(report.mode_written);
        let (tx, rx) = mpsc::channel();
        tx.send(report).unwrap();
        core.session_restore_rx = Some(rx);
        core.finish_session_restore();
        assert_eq!(core.state.dashboard_model.active_mode, PowerMode::Eco);
        assert!(core.auto_refresh_retry_pending);
        let mode = core.state.active_mode;
        let tuning = core.store.read(|cfg| {
            Overrides::from_mode(cfg.profiles.mode(mode_config_key(mode)))
        });
        assert_eq!(
            tuning.windows.unwrap_or_else(|| windows_power::default_for(mode)),
            WindowsPowerMode::Efficiency
        );
        assert!(mode_tuning::limit_command(tuning).is_none());
        assert!(!game_session_tuning::policy(tuning).apply_enabled);
        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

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
            usb_c_pd: None,
            mode: Some(PowerMode::Balanced),
            mode_written: false,
            modes: PowerMode::ALL.to_vec(),
            active_game: false,
            calibration: None,
            overdrive: None,
            cool_boost_supported: None,
            prochot_restored: false,
            prochot_clear_pending: false,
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

    #[test]
    fn cool_boost_probe_matches_apge_contract() {
        use preysense_platform::wmi::{MockWmiSession, WmiObject};

        struct SeqWmi {
            responses: std::collections::VecDeque<Result<WmiObject, WmiError>>,
            calls: Vec<u64>,
        }
        impl WmiSession for SeqWmi {
            fn namespace(&self) -> &str {
                "root\\wmi"
            }
            fn get_object(&mut self, _: &str) -> Result<WmiObject, WmiError> {
                Err(WmiError::NotFound("unused".into()))
            }
            fn exec_query(&mut self, _: &str) -> Result<Vec<WmiObject>, WmiError> {
                Ok(Vec::new())
            }
            fn exec_method(
                &mut self,
                _: &str,
                _: &str,
                inputs: &[(&str, WmiValue)],
            ) -> Result<WmiObject, WmiError> {
                if let Some((_, WmiValue::U64(v))) = inputs.first() {
                    self.calls.push(*v);
                }
                self.responses
                    .pop_front()
                    .unwrap_or_else(|| Err(WmiError::NotFound("empty".into())))
            }
        }

        let wmi_out = |val: u64| {
            let mut obj = WmiObject::default();
            obj.properties.insert("uiOutput".into(), WmiValue::U64(val));
            Ok(obj)
        };

        let mut mock = MockWmiSession::new("root\\wmi");
        assert_eq!(
            probe_cool_boost_with("PHN16S-71", Some("apgeAction"), &mut mock),
            Some(false)
        );
        assert!(mock.recorded_calls.is_empty());

        let mut seq = SeqWmi {
            responses: std::collections::VecDeque::from([
                wmi_out(u64::from(WMI_APGE_KIND_COOL_BOOST) << 16),
                wmi_out(0x0100),
            ]),
            calls: Vec::new(),
        };
        assert_eq!(
            probe_cool_boost_with("PH16-71", Some("apgeAction"), &mut seq),
            Some(true)
        );
        assert_eq!(
            seq.calls,
            vec![WMI_APGE_COOL_BOOST_KIND_QUERY, WMI_APGE_COOL_BOOST_STATE_QUERY]
        );

        let mut wrong_kind = SeqWmi {
            responses: std::collections::VecDeque::from([wmi_out(2 << 16)]),
            calls: Vec::new(),
        };
        assert_eq!(
            probe_cool_boost_with("PH16-71", Some("apgeAction"), &mut wrong_kind),
            Some(false)
        );
        assert_eq!(wrong_kind.calls, vec![WMI_APGE_COOL_BOOST_KIND_QUERY]);

        let mut stalled = SeqWmi {
            responses: std::collections::VecDeque::from([Err(WmiError::Stalled {
                operation: "ExecMethod",
            })]),
            calls: Vec::new(),
        };
        assert_eq!(
            probe_cool_boost_with("PH16-71", Some("apgeAction"), &mut stalled),
            None
        );

        let mut non_zero_status = SeqWmi {
            responses: std::collections::VecDeque::from([
                wmi_out(u64::from(WMI_APGE_KIND_COOL_BOOST) << 16),
                wmi_out(0x01),
            ]),
            calls: Vec::new(),
        };
        assert_eq!(
            probe_cool_boost_with("PH16-71", Some("apgeAction"), &mut non_zero_status),
            Some(false)
        );
    }

    #[test]
    fn finish_session_restore_tracks_unknown_source_clears_overdrive_and_prochot_pending() {
        let dir = std::env::temp_dir().join(format!("preysense_restore_fixes_{}", now_ns()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let opts = AppHostOptions {
            start_minimized: true,
            simulate: Some(SimulatorScenario::Phn16s71),
            config_path: dir.join("preysense.json"),
            log_dir: Some(dir.clone()),
        };
        let mut core = AppRuntimeCore::open(&opts).expect("open core");
        core.store
            .update(|cfg| {
                cfg.display.lcd_overdrive_supported = SparseField::Value(true);
                cfg.display.lcd_overdrive_enabled = true;
                cfg.profiles.cpu_thermal_limit = Some(
                    preysense_config::schema::CpuThermalLimitSettings {
                        enabled: true,
                        target_celsius: Some(90),
                        restore_pending: true,
                        baseline: None,
                    },
                );
            })
            .expect("seed config");
        core.open_window(WindowSurfaceId::Settings);

        let send_report = |core: &mut AppRuntimeCore, report: RestoreReport| {
            let (tx, rx) = mpsc::channel();
            tx.send(report).expect("send report");
            core.session_restore_rx = Some(rx);
            core.finish_session_restore();
        };

        send_report(
            &mut core,
            RestoreReport {
                resume: false,
                saved: true,
                source: PowerSourceKind::Unknown,
                usb_c_pd: None,
                mode: Some(PowerMode::Balanced),
                mode_written: false,
                modes: PowerMode::ALL.to_vec(),
                active_game: false,
                calibration: None,
                overdrive: Some(OverdriveRestore::Unsupported),
                cool_boost_supported: Some(true),
                prochot_restored: false,
                prochot_clear_pending: true,
                failures: Vec::new(),
                skipped: vec!["CPU thermal limit recovery (no saved factory baseline)".to_owned()],
            },
        );

        assert!(core.session_restore_pending_source);
        assert_eq!(core.cool_boost_supported, Some(true));
        core.store.read(|cfg| {
            assert_eq!(cfg.display.lcd_overdrive_supported, SparseField::Value(false));
            let thermal = cfg.profiles.cpu_thermal_limit.as_ref().expect("thermal");
            assert!(!thermal.restore_pending);
            assert!(thermal.enabled);
            assert_eq!(thermal.target_celsius, Some(90));
        });
        core.windows.settings.as_ref().unwrap().with_view(|v| {
            assert!(!v.snapshot.lcd_overdrive_available);
            assert!(!v.snapshot.can_change_lcd_overdrive);
        });

        send_report(
            &mut core,
            RestoreReport {
                resume: false,
                saved: true,
                source: PowerSourceKind::Ac,
                usb_c_pd: None,
                mode: Some(PowerMode::Balanced),
                mode_written: false,
                modes: PowerMode::ALL.to_vec(),
                active_game: false,
                calibration: None,
                overdrive: None,
                cool_boost_supported: None,
                prochot_restored: false,
                prochot_clear_pending: false,
                failures: Vec::new(),
                skipped: Vec::new(),
            },
        );
        assert!(!core.session_restore_pending_source);
        core.store.read(|cfg| {
            assert_eq!(cfg.display.lcd_overdrive_supported, SparseField::Value(false));
        });

        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_clears_prochot_pending_without_baseline_and_reports_unsupported_overdrive() {
        let config = HardwareRuntimeConfig::new("PH16-71", Arc::new(SystemClock::new()));
        let mut subsystems = RuntimeSubsystems::production_lazy(&config);
        let mut mock_wmi = preysense_platform::wmi::MockWmiSession::new("root\\wmi");
        let mut od_out = preysense_platform::wmi::WmiObject::default();
        od_out.properties.insert(
            "gmOutput".into(),
            preysense_platform::wmi::WmiValue::U64(0xFFu64 << 48),
        );
        mock_wmi.method_responses.insert(
            ("AcerGamingFunction".into(), "GetGamingProfile".into()),
            od_out,
        );
        subsystems.wmi_session = Some(Box::new(mock_wmi));
        subsystems.power_source_reader = Arc::new(|| PowerSourceKind::Ac);
        let (mut rt, _rx) = HardwareRuntimeFactory::open_with_subsystems(config, subsystems);
        let mut cfg = PreySenseConfigV5::default();
        cfg.display.lcd_overdrive_supported = SparseField::Value(true);
        cfg.profiles.cpu_thermal_limit = Some(preysense_config::schema::CpuThermalLimitSettings {
            enabled: false,
            target_celsius: Some(90),
            restore_pending: true,
            baseline: None,
        });

        let report = restore(&mut rt, &cfg, true, false, None, false, 1);
        assert!(report.prochot_clear_pending);
        assert!(!report.prochot_restored);
        assert_eq!(report.overdrive, Some(OverdriveRestore::Unsupported));
        assert!(
            report
                .skipped
                .iter()
                .any(|s| s.contains("no saved factory baseline"))
        );

        // Set-and-forget PROCHOT: enabled + stale restore_pending clears the flag without reverting.
        cfg.profiles.cpu_thermal_limit = Some(preysense_config::schema::CpuThermalLimitSettings {
            enabled: true,
            target_celsius: Some(90),
            restore_pending: true,
            baseline: None,
        });
        let enabled_report = restore(&mut rt, &cfg, true, false, None, false, 5);
        assert!(enabled_report.prochot_clear_pending);
        assert!(!enabled_report.prochot_restored);
        assert!(
            !enabled_report
                .skipped
                .iter()
                .any(|s| s.contains("no saved factory baseline"))
        );

        let err_config = HardwareRuntimeConfig::new("PH16-71", Arc::new(SystemClock::new()));
        let mut err_subsystems = RuntimeSubsystems::production_lazy(&err_config);
        err_subsystems.wmi_session = Some(Box::new(preysense_platform::wmi::MockWmiSession::new(
            "root\\wmi",
        )));
        err_subsystems.power_source_reader = Arc::new(|| PowerSourceKind::Ac);
        let (mut err_rt, _rx) =
            HardwareRuntimeFactory::open_with_subsystems(err_config, err_subsystems);
        let err_report = restore(&mut err_rt, &cfg, true, false, None, false, 10);
        assert_eq!(err_report.overdrive, None);
    }
}
