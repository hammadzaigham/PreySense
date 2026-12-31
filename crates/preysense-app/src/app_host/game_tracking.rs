//! Foreground changes and one process wait drive game detection. A replacement
//! search runs only on exit, never as a periodic scan.
use super::*;

#[derive(Default)]
pub(super) struct Tracking {
    replacement: Option<Receiver<Option<ForegroundActivation>>>,
    pub(super) resume_pending: bool,
    pub(super) retry_at: Option<Instant>,
}

impl AppRuntimeCore {
    pub(super) fn record_game_played(&mut self, id: &str, unix_ms: i64) {
        let Ok(ms) = u64::try_from(unix_ms) else {
            return;
        };
        let stamp = format_utc_timestamp(ms / 1000);
        let stamp = format!("{}T{}.{:03}Z", &stamp[..10], &stamp[11..19], ms % 1000);
        let is_newer = |old: Option<&str>| {
            old.and_then(preysense_core::games::parse_iso_utc_unix_ms)
                .is_none_or(|old_ms| old_ms < unix_ms)
        };
        if !self.store.read(|cfg| {
            cfg.games
                .profiles
                .iter()
                .any(|p| p.id == id && is_newer(p.last_played_utc.as_deref()))
        }) {
            return;
        }
        if self
            .store
            .mark_dirty_update(Instant::now(), |cfg| {
                if let Some(p) = cfg.games.profiles.iter_mut().find(|p| p.id == id)
                    && is_newer(p.last_played_utc.as_deref())
                {
                    p.last_played_utc = Some(stamp);
                }
            })
            .is_ok()
            && self.windows.is_visible(WindowSurfaceId::Games)
        {
            self.sync_open_window_snapshots(WindowSurfaceId::Games);
        }
    }

    pub(super) fn game_launched(&mut self, id: &str, pid: Option<u32>) {
        self.record_game_played(id, (now_ns() / 1_000_000) as i64);
        if self.windows.is_visible(WindowSurfaceId::QuickGaming)
            && self
                .windows
                .quick_gaming
                .as_ref()
                .is_some_and(|w| {
                    w.with_view(|v| v.mode == crate::views_hw::QuickGamingMode::Launcher)
                })
        {
            self.windows
                .close_surface(WindowSurfaceId::QuickGaming, &mut self.state.window_coordinator);
        }
        if self.suspended || self.session_restore_rx.is_some() || self.game_hook.is_none() {
            return;
        }
        self.activate_launch_candidate(
            id,
            pid.and_then(query_process_activation),
            foreground_activation,
        );
    }

    fn activate_launch_candidate(
        &mut self,
        id: &str,
        direct: Option<ForegroundActivation>,
        foreground: impl FnOnce() -> Option<ForegroundActivation>,
    ) {
        let candidate = direct.filter(|event| {
            let path = event.executable_path.to_string_lossy();
            self.game_matcher
                .match_executable(Some(path.as_ref()))
                .is_some_and(|p| p.id == id)
        });
        if let Some(event) = candidate.or_else(foreground) {
            self.handle_foreground_activation(&event);
        }
    }

    pub(super) fn active_game_alive(&self) -> bool {
        query_process_activation(self.game_session.process_id()).is_some_and(|event| {
            self.game_session
                .matches_active_process(event.process_id, Some(event.start_time_unix_ms))
        })
    }

    pub(super) fn recheck_foreground(&mut self) {
        if self.game_hook.is_some()
            && let Some(event) = foreground_activation()
        {
            self.handle_foreground_activation(&event);
        }
    }

    pub(super) fn seek_game_replacement(&mut self) {
        if self.game_tracking.replacement.is_some() {
            return;
        }
        let Some(profile) = self.game_session.active_profile() else {
            return;
        };
        let pid = self.game_session.process_id();
        let matcher = self.game_matcher.clone();
        let wake = self.tray_hwnd_raw;
        let (tx, rx) = mpsc::sync_channel(1);
        self.game_tracking.retry_at = None;
        if std::thread::Builder::new()
            .name("PreySenseGameHandoff".to_owned())
            .spawn(move || {
                let candidate = find_replacement(pid, &matcher, &profile.id);
                if tx.send(candidate).is_ok() {
                    crate::tray_host::post_tray_wake(wake);
                }
            })
            .is_ok()
        {
            // Handing off or ending the session drops the receiver and invalidates stale results.
            self.game_tracking.replacement = Some(rx);
        } else {
            self.handle_game_process_exit(pid);
        }
    }

    fn finish_game_replacement(&mut self, event: Option<ForegroundActivation>) {
        let pid = self.game_session.process_id();
        if let Some(event) = event
            && let Some(matched) = self
                .game_matcher
                .match_executable(Some(event.executable_path.to_string_lossy().as_ref()))
            && self
                .game_session
                .active_profile()
                .is_some_and(|p| p.id == matched.id)
            && event.process_id != pid
        {
            self.handle_foreground_activation(&event);
            if self.game_session.process_id() != pid {
                return;
            }
        }
        self.handle_game_process_exit(pid);
    }

    pub fn poll_game_events(&mut self) {
        if self.suspended || self.session_restore_rx.is_some() {
            return;
        }
        if self
            .game_restore_at
            .is_some_and(|due| due <= Instant::now())
        {
            self.game_restore_at = None;
            self.handle_game_process_exit(self.game_session.process_id());
        }
        let Some(hook) = self.game_hook.as_mut() else {
            return;
        };
        let exited = hook.take_exited_process();
        let events = hook.drain();
        self.process_game_events(events, exited, |event| {
            query_process_activation(event.process_id).as_ref() == Some(event)
        });
        self.arm_game_wait();
    }

    fn process_game_events(
        &mut self,
        events: Vec<ForegroundActivation>,
        exited: Option<(u32, i64)>,
        live: impl Fn(&ForegroundActivation) -> bool,
    ) {
        // Prefer a queued handoff. A stale exit cannot end the new process, even
        // if Windows has already recycled its PID.
        for event in events {
            if self
                .game_matcher
                .match_executable(Some(event.executable_path.to_string_lossy().as_ref()))
                .is_some()
                && live(&event)
            {
                self.handle_foreground_activation(&event);
            }
        }
        if self.game_restore_failures == 0
            && let Some((pid, started)) = exited
            && self.game_session.matches_active_process(pid, Some(started))
        {
            self.seek_game_replacement();
        }
        if let Some(event) = take_ready(&mut self.game_tracking.replacement) {
            self.finish_game_replacement(event.filter(live));
        }
    }

    fn arm_game_wait(&mut self) {
        let Some(hook) = self.game_hook.as_mut() else {
            return;
        };
        if self.game_restore_failures != 0
            || !self.game_session.is_active()
            || self.game_tracking.replacement.is_some()
        {
            hook.watch_process_exit(None);
            return;
        }
        let now = Instant::now();
        if self.game_tracking.retry_at.is_some_and(|due| due > now) {
            return;
        }
        let pid = self.game_session.process_id();
        let watched = self
            .game_session
            .process_start_time_unix_ms()
            .is_some_and(|started| hook.watch_process_exit(Some((pid, started))));
        let alive = !watched && self.active_game_alive();
        self.apply_game_wait_result(watched, alive, now);
    }

    fn apply_game_wait_result(&mut self, watched: bool, alive: bool, now: Instant) {
        if watched {
            self.game_tracking.retry_at = None;
        } else if !alive {
            self.seek_game_replacement();
        } else {
            // Protected/anti-cheat games can deny PROCESS_SYNCHRONIZE while still
            // allowing liveness queries; keep a low-frequency fallback instead of
            // tearing down the active game session while the game is still running.
            if self.game_tracking.retry_at.is_none() {
                self.log.logger().warn(
                    "Game exit wait unavailable; falling back to periodic liveness check.",
                );
            }
            self.game_tracking.retry_at = Some(now + Duration::from_secs(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_host::tests::simulated_test_core;
    use preysense_contracts::FanControlMode;
    use preysense_core::games::GameSessionPhase;

    fn fixture(enabled: bool) -> (AppRuntimeCore, PathBuf, ForegroundActivation) {
        let (mut core, dir) = simulated_test_core("game_tracking");
        core.state.active_mode = PowerMode::Balanced;
        core.store
            .update(|cfg| {
                cfg.games.profiles.push(serde_json::from_value(serde_json::json!({
                "Id": "alpha", "DisplayName": "Alpha", "ExecutablePath": r"C:\Games\Alpha.exe",
                "RuntimeExecutables": [r"C:\Games\Child.exe"],
                "Enabled": enabled, "PowerMode": PowerMode::Turbo.to_wmi_byte(),
                "ApplyCpuLimits": true, "CpuPl1Watts": 100,
                "ApplyFanOverride": true
            })).unwrap());
                cfg.games.profiles[0].fan_mode = FanControlMode::Custom;
            })
            .unwrap();
        core.sync_game_watcher_lifecycle();
        let event = ForegroundActivation {
            process_id: 101,
            start_time_unix_ms: 1_700_000_000_125,
            executable_path: PathBuf::from(r"C:\Games\Alpha.exe"),
        };
        (core, dir, event)
    }

    #[test]
    fn game_mode_toast_follows_activation_edits_and_exit_but_not_same_mode_saves() {
        let (mut core, dir, event) = fixture(true);
        let check_toast = |core: &AppRuntimeCore, mode| {
            assert_eq!(core.state.active_mode, mode);
            let toast = core.windows.mode_toast.as_ref().expect("mode toast");
            toast.with_view(|v| {
                assert!(v.state.visible);
                assert_eq!(
                    v.state.label,
                    mode_toast_label_and_icon(mode, core.locale).0
                );
            });
        };
        core.handle_foreground_activation(&event);
        check_toast(&core, PowerMode::Turbo);
        let mut edit = GameEdit {
            game_id: "alpha".into(),
            generation: core.game_session.generation(),
            tuning: core.current_game_tuning().unwrap(),
        };
        edit.tuning.mode = PowerMode::Performance;
        core.handle_hw_view_action(HwViewAction::ApplyQuickTuningSession(edit.clone()));
        check_toast(&core, PowerMode::Performance);
        core.windows
            .mode_toast
            .as_ref()
            .unwrap()
            .with_view_mut(|v| v.hide());
        core.handle_hw_view_action(HwViewAction::SaveQuickTuningProfile(edit));
        core.windows
            .mode_toast
            .as_ref()
            .unwrap()
            .with_view(|v| assert!(!v.state.visible));
        core.handle_game_process_exit(event.process_id);
        check_toast(&core, PowerMode::Balanced);
        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_custom_activation_restores_mode_and_cpu_without_claiming_fans() {
        let (mut core, dir, event) = fixture(true);
        let pl1 = core.backend.simulator().unwrap().cpu_pl1_watts;
        core.backend.simulator_mut().unwrap().fail_next_ec_write = true;
        core.handle_foreground_activation(&event);
        assert_eq!(core.game_session.phase(), GameSessionPhase::Idle);
        assert!(core.windows.mode_toast.is_none());
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        assert_eq!(core.backend.simulator().unwrap().cpu_pl1_watts, pl1);
        assert_eq!(core.session_applied, Overrides::default());
        assert!(!core.game_fans_pending);
        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejected_cpu_and_failed_mode_fan_recovery_retain_the_original_baseline() {
        let (mut core, dir, event) = fixture(true);
        let sim = core.backend.simulator_mut().unwrap();
        sim.driver_loaded = false;
        sim.fail_next_ec_write = true;
        core.handle_foreground_activation(&event);
        assert_eq!(
            core.game_session.phase(),
            GameSessionPhase::RecoveryRequired
        );
        assert_eq!(
            core.game_session
                .captured_global_config()
                .unwrap()
                .power_mode,
            PowerMode::Balanced.to_wmi_byte()
        );
        assert_eq!(core.session_applied.fans, None);
        assert!(core.game_fans_pending);
        assert!(core.game_restore_at.is_some());
        core.game_restore_at = Some(Instant::now());
        core.poll_game_events();
        assert_eq!(core.game_session.phase(), GameSessionPhase::Idle);
        assert!(!core.game_fans_pending);
        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejected_edits_keep_the_live_game_and_previously_applied_settings() {
        let (mut core, dir, event) = fixture(true);
        core.handle_foreground_activation(&event);
        let generation = core.game_session.generation();
        let mut tuning = core
            .store
            .read(|cfg| GameTuning::read(&cfg.games.profiles[0]));
        tuning.overrides.pl1 = Some(70);
        tuning.overrides.fans = Some(FanControlMode::Max);
        for save in [false, true] {
            core.backend.simulator_mut().unwrap().fail_next_ec_write = true;
            core.edit_game_tuning(
                GameEdit {
                    game_id: "alpha".into(),
                    generation,
                    tuning,
                },
                save,
            );
            assert!(core.game_session.accepts_commands(generation));
            assert!(!core.game_session.has_temporary_overrides());
            assert!(core.session_edit.is_none());
            assert_eq!(core.backend.simulator().unwrap().cpu_pl1_watts, 100);
            assert_eq!(
                core.backend.simulator().unwrap().fan_mode,
                FanControlMode::Custom
            );
            assert_eq!(
                core.store.read(|cfg| cfg.games.profiles[0].cpu_pl1_watts),
                Some(100)
            );
        }
        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn direct_launch_queued_exit_and_background_child_keep_one_baseline() {
        let (mut core, dir, event) = fixture(true);
        core.activate_launch_candidate("alpha", Some(event.clone()), || {
            panic!("unexpected fallback")
        });
        let generation = core.game_session.generation();
        let baseline = core.game_session.captured_global_config();
        let mut child = event.clone();
        child.executable_path = PathBuf::from(r"C:\Games\Child.exe");
        child.start_time_unix_ms += 100;
        core.process_game_events(
            vec![child.clone()],
            Some((event.process_id, event.start_time_unix_ms)),
            |_| true,
        );
        assert!(core.game_tracking.replacement.is_none());
        assert!(
            !core
                .game_session
                .matches_active_process(event.process_id, Some(event.start_time_unix_ms))
        );
        assert!(
            core.game_session
                .matches_active_process(child.process_id, Some(child.start_time_unix_ms))
        );
        child.process_id += 1;
        let (tx, rx) = mpsc::channel();
        core.game_tracking.replacement = Some(rx);
        tx.send(Some(child.clone())).unwrap();
        core.process_game_events(Vec::new(), None, |_| true);
        assert_eq!(core.game_session.process_id(), child.process_id);
        assert_eq!(core.game_session.generation(), generation);
        assert_eq!(core.game_session.captured_global_config(), baseline);
        core.finish_game_replacement(None);
        assert_eq!(core.game_session.phase(), GameSessionPhase::Idle);
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn uri_fallback_and_untuned_detection_record_history_once_without_writes_to_hardware() {
        let (mut core, dir, event) = fixture(false);
        let generation = core.backend.simulator().unwrap().generation;
        core.activate_launch_candidate("alpha", None, || Some(event.clone()));
        let revision = core.store.revision();
        assert_eq!(
            core.store
                .read(|cfg| cfg.games.profiles[0].last_played_utc.clone())
                .as_deref(),
            Some("2023-11-14T22:13:20.125Z")
        );
        core.handle_foreground_activation(&event);
        assert_eq!(core.store.revision(), revision);
        core.game_launched("alpha", None);
        assert!(core.store.revision() > revision);
        assert!(!core.game_session.is_active());
        assert_eq!(core.backend.simulator().unwrap().generation, generation);
        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn record_game_played_compares_parsed_utc_instants_instead_of_strings() {
        let (mut core, dir, _) = fixture(true);
        // C# timestamp without fractional seconds ('Z' > '.' lexicographically) must advance.
        core.store
            .update(|cfg| {
                cfg.games.profiles[0].last_played_utc = Some("2023-11-14T22:13:20Z".into());
            })
            .unwrap();
        let rev0 = core.store.revision();
        core.record_game_played("alpha", 1_700_000_000_125);
        assert!(core.store.revision() > rev0);
        assert_eq!(
            core.store
                .read(|cfg| cfg.games.profiles[0].last_played_utc.clone())
                .as_deref(),
            Some("2023-11-14T22:13:20.125Z")
        );

        // Equivalent 7-digit C# DateTimeOffset timestamp must not dirty config.
        core.store
            .update(|cfg| {
                cfg.games.profiles[0].last_played_utc =
                    Some("2023-11-14T22:13:20.1254567+00:00".into());
            })
            .unwrap();
        let rev1 = core.store.revision();
        core.record_game_played("alpha", 1_700_000_000_125);
        assert_eq!(core.store.revision(), rev1);

        // Negative-offset timestamp representing a later UTC instant must not be overwritten backward.
        core.store
            .update(|cfg| {
                cfg.games.profiles[0].last_played_utc =
                    Some("2023-11-14T16:13:20.500-06:00".into());
            })
            .unwrap();
        let rev2 = core.store.revision();
        core.record_game_played("alpha", 1_700_000_000_125);
        assert_eq!(core.store.revision(), rev2);
        assert_eq!(
            core.store
                .read(|cfg| cfg.games.profiles[0].last_played_utc.clone())
                .as_deref(),
            Some("2023-11-14T16:13:20.500-06:00")
        );

        // Malformed legacy timestamp self-heals.
        core.store
            .update(|cfg| {
                cfg.games.profiles[0].last_played_utc = Some("invalid-date".into());
            })
            .unwrap();
        let rev3 = core.store.revision();
        core.record_game_played("alpha", 1_700_000_000_125);
        assert!(core.store.revision() > rev3);
        assert_eq!(
            core.store
                .read(|cfg| cfg.games.profiles[0].last_played_utc.clone())
                .as_deref(),
            Some("2023-11-14T22:13:20.125Z")
        );

        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_exit_wait_keeps_alive_game_active_and_only_exits_when_gone() {
        let (mut core, dir, event) = fixture(true);
        core.handle_foreground_activation(&event);
        assert_eq!(core.game_session.phase(), GameSessionPhase::Active);

        let t0 = Instant::now();
        // First failure while process is alive: keep active, schedule 1s fallback.
        core.apply_game_wait_result(false, true, t0);
        assert_eq!(core.game_session.phase(), GameSessionPhase::Active);
        assert!(core.game_tracking.replacement.is_none());
        assert_eq!(core.game_tracking.retry_at, Some(t0 + Duration::from_secs(1)));

        // Repeated failure while process is still alive must NOT tear down the session.
        let t1 = t0 + Duration::from_secs(1);
        core.apply_game_wait_result(false, true, t1);
        assert_eq!(core.game_session.phase(), GameSessionPhase::Active);
        assert!(core.game_tracking.replacement.is_none());
        assert_eq!(core.game_tracking.retry_at, Some(t1 + Duration::from_secs(1)));

        // If watch registration later succeeds, clear fallback timer.
        core.apply_game_wait_result(true, true, t1 + Duration::from_secs(1));
        assert_eq!(core.game_tracking.retry_at, None);
        assert_eq!(core.game_session.phase(), GameSessionPhase::Active);

        // Failure while process is no longer alive initiates replacement/exit handling.
        core.apply_game_wait_result(false, true, t1);
        core.apply_game_wait_result(false, false, t1 + Duration::from_secs(1));
        assert_eq!(core.game_tracking.retry_at, None);
        assert!(core.game_tracking.replacement.is_some());

        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn game_exit_closes_quick_gaming_tuning_window() {
        let (mut core, dir, event) = fixture(true);
        core.handle_foreground_activation(&event);
        assert_eq!(core.game_session.phase(), GameSessionPhase::Active);

        core.open_window(WindowSurfaceId::QuickGaming);
        let in_tuning = core
            .windows
            .quick_gaming
            .as_ref()
            .is_some_and(|w| w.with_view(|v| v.mode == crate::views_hw::QuickGamingMode::Tuning));
        assert!(in_tuning, "QuickGaming should open in Tuning mode for an active game");

        core.handle_game_process_exit(event.process_id);
        assert_eq!(core.game_session.phase(), GameSessionPhase::Idle);
        assert!(
            core.windows.quick_gaming.is_none(),
            "QuickGaming tuning window should close when the game exits"
        );
        assert!(!core.windows.is_visible(WindowSurfaceId::QuickGaming));

        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mid_game_hotkey_switch_retains_explicit_game_overrides_and_inherits_new_mode() {
        let (mut core, dir) = simulated_test_core("mid_game_hotkey_overrides");
        core.state.active_mode = PowerMode::Balanced;
        core.last_power_source_for_mode = PowerSourceKind::Ac;
        core.store
            .update(|cfg| {
                // Balanced baseline: PL1 70 W, PROCHOT 90 C.
                let bal = &mut cfg.profiles.mode_mut("Balanced").tuning;
                bal.apply_cpu_limits = true;
                bal.cpu_pl1_watts = SparseOverride::Value(70);
                bal.apply_cpu_thermal_limit = true;
                bal.cpu_thermal_limit_celsius = SparseOverride::Value(90);

                // Quiet mode has PL2 110 W (game leaves PL2 unset so it should inherit Quiet).
                let q = &mut cfg.profiles.mode_mut("Quiet").tuning;
                q.apply_cpu_limits = true;
                q.cpu_pl2_watts = SparseOverride::Value(110);

                // Active game: Performance, explicit PL1 80 W + PROCHOT 88 C, PL2 inherited.
                cfg.games.profiles.push(
                    serde_json::from_value(serde_json::json!({
                        "Id": "alpha",
                        "DisplayName": "Alpha",
                        "ExecutablePath": r"C:\Games\Alpha.exe",
                        "Enabled": true,
                        "PowerMode": PowerMode::Performance.to_wmi_byte(),
                        "ApplyCpuLimits": true,
                        "CpuPl1Watts": 80,
                        "ApplyCpuThermalLimit": true,
                        "CpuThermalLimitCelsius": 88
                    }))
                    .unwrap(),
                );
            })
            .unwrap();
        core.sync_game_watcher_lifecycle();
        let event = ForegroundActivation {
            process_id: 202,
            start_time_unix_ms: 1_700_000_000_200,
            executable_path: PathBuf::from(r"C:\Games\Alpha.exe"),
        };
        core.handle_foreground_activation(&event);
        assert_eq!(core.state.active_mode, PowerMode::Performance);
        assert_eq!(core.backend.simulator().unwrap().cpu_pl1_watts, 80);
        assert_eq!(core.session_applied.thermal_limit_celsius, Some(88));

        // 1. Hotkey switch to Quiet while game stays active:
        // mode becomes Quiet and is persisted on the game profile, explicit PL1 80 W and
        // PROCHOT 88 C remain active, and inherited PL2 picks up Quiet's 110 W.
        core.handle_tray_event(TrayEvent::GlobalHotkey(HotkeyAction::Quiet));
        assert_eq!(core.state.active_mode, PowerMode::Quiet);
        assert_eq!(
            core.store.read(|cfg| cfg.games.profiles[0].power_mode),
            PowerMode::Quiet.to_wmi_byte()
        );
        assert_eq!(core.backend.simulator().unwrap().cpu_pl1_watts, 80);
        assert_eq!(core.backend.simulator().unwrap().cpu_pl2_watts, 110);
        assert_eq!(core.session_applied.thermal_limit_celsius, Some(88));

        // 2. Dashboard mode tile click to Performance during active game uses the exact same
        // contract: mode switches, PowerMode persists on the game profile, explicit overrides
        // stay active, and inherited fields re-resolve against Performance.
        core.store
            .update(|cfg| {
                let perf = &mut cfg.profiles.mode_mut("Performance").tuning;
                perf.apply_cpu_limits = true;
                perf.cpu_pl2_watts = SparseOverride::Value(135);
            })
            .unwrap();
        core.handle_view_action(ViewAction::SetPowerMode(PowerMode::Performance));
        if let Some(deadline_ms) = core.state.mode_scheduler.cooldown_deadline_ms() {
            core.poll_pending_power_mode(deadline_ms);
        }
        assert_eq!(core.state.active_mode, PowerMode::Performance);
        assert_eq!(
            core.store.read(|cfg| cfg.games.profiles[0].power_mode),
            PowerMode::Performance.to_wmi_byte()
        );
        assert_eq!(core.backend.simulator().unwrap().cpu_pl1_watts, 80);
        assert_eq!(core.backend.simulator().unwrap().cpu_pl2_watts, 135);
        assert_eq!(core.session_applied.thermal_limit_celsius, Some(88));

        // 3. Physical chassis Mode/Turbo key event routing during active game uses the same path.
        core.handle_tray_event(TrayEvent::ModeKeyPressed);
        let after_key_mode = core.state.active_mode;
        assert_ne!(after_key_mode, PowerMode::Performance);
        assert_eq!(
            core.store.read(|cfg| cfg.games.profiles[0].power_mode),
            after_key_mode.to_wmi_byte()
        );
        assert_eq!(core.backend.simulator().unwrap().cpu_pl1_watts, 80);
        assert_eq!(core.session_applied.thermal_limit_celsius, Some(88));

        // 4. Quick Game Tuning mode selection persists PowerMode immediately while keeping
        // explicit overrides intact and leaving session_edit clean when only mode changed.
        let mut qg_tuning = core.current_game_tuning().unwrap();
        qg_tuning.mode = PowerMode::Quiet;
        let generation = core.game_session.generation();
        core.edit_game_tuning(
            GameEdit {
                game_id: "alpha".into(),
                generation,
                tuning: qg_tuning,
            },
            false,
        );
        assert_eq!(core.state.active_mode, PowerMode::Quiet);
        assert_eq!(
            core.store.read(|cfg| cfg.games.profiles[0].power_mode),
            PowerMode::Quiet.to_wmi_byte()
        );
        assert!(core.session_edit.is_none());
        assert_eq!(core.backend.simulator().unwrap().cpu_pl1_watts, 80);
        assert_eq!(core.backend.simulator().unwrap().cpu_pl2_watts, 110);
        assert_eq!(core.session_applied.thermal_limit_celsius, Some(88));

        // Saving Quiet mode settings while the game is active must not clobber game overrides.
        core.handle_hw_view_action(HwViewAction::SaveTuningProfile {
            mode: PowerMode::Quiet,
            apply_windows_power_mode: false,
            windows_power_mode: 1,
            apply_cpu_boost: false,
            cpu_boost_mode: None,
            apply_cpu_limits: true,
            pl1_watts: Some(50),
            pl2_watts: Some(120),
            tau_seconds: None,
            apply_cpu_thermal_limit: true,
            cpu_thermal_limit_celsius: Some(95),
            apply_cpu_processor_policy: false,
            p_core_max_mhz: None,
            e_core_max_mhz: None,
            apply_gpu_limits: false,
            gpu_power_cap_watts: None,
        });
        assert_eq!(core.backend.simulator().unwrap().cpu_pl1_watts, 80);
        assert_eq!(core.backend.simulator().unwrap().cpu_pl2_watts, 120);
        assert_eq!(core.session_applied.thermal_limit_celsius, Some(88));

        // Exiting the game restores the pre-game Balanced mode and baseline.
        core.handle_game_process_exit(event.process_id);
        assert_eq!(core.game_session.phase(), GameSessionPhase::Idle);
        assert_eq!(core.state.active_mode, PowerMode::Balanced);
        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }
}
