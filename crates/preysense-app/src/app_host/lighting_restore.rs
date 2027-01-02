//! Saved lighting restoration at launch and after resume, plus the shared apply
//! path for custom animations, keyboard overlays and mode brightness.
use super::*;
use crate::lighting_device_state::{
    KeyboardEffectKind, average_zone_hex_color, build_synced_device_settings,
    normalize_hardware_effect_key,
};
use crate::services::lighting_host::{ContinuousAnimFrame, resolve_target_device_id};
use crate::views_hw::common::AnimationCommitFrame;
use crate::views_hw::keyboard::{AnimationDocumentEntry, KeyboardLightingView};
use preysense_config::lighting_doc::{LightingAnimation, LightingDocument, LightingDocumentStore};
use preysense_config::schema::{DeviceLightingConfig, KeyboardLightingConfig, LightingSection};
use preysense_lighting::effects::{
    AnimationFrame, EffectRegistry, KeyAnimation, MusicReaction, Rgb, rgb_format_hex, rgb_parse_hex,
};
use preysense_lighting::layouts::{FRAME_CELL_COUNT, KeyMap, ZoneLayout};
use preysense_lighting::transports::{LightingDeviceInfo, LightingModeInfo};

const ANIMATION_EFFECT: &str = "animation";
const LEGACY_ANIMATION_EFFECT: &str = "custom_animation";
const DISCOVERY_RETRY: Duration = Duration::from_secs(2);
const DISCOVERY_LIMIT: Duration = Duration::from_secs(15);
const BUSY_RECHECK: Duration = Duration::from_millis(250);
const LOAD_RECHECK: Duration = Duration::from_millis(50);
const VERIFY_DELAY: Duration = Duration::from_millis(500);
const TIMEOUT_UNACKNOWLEDGED: &str = "Keyboard backlight timeout was not acknowledged";
const RESUME_DELAYS: [Duration; 3] = [
    ModeKeyLighting::EC_MODE_TRANSITION_DELAY,
    Duration::from_millis(1500),
    Duration::from_millis(2500),
];
const RESUME_CONFIRMATIONS: usize = 2;
const TARGETS: [LightingTargetDevice; 4] = [
    LightingTargetDevice::Keyboard,
    LightingTargetDevice::TurboKey,
    LightingTargetDevice::CoverLogo,
    LightingTargetDevice::LightBar,
];

/// Lifecycle bookkeeping owned by `AppRuntimeCore`.
#[derive(Debug, Default)]
pub(super) struct LightingRestoreState {
    startup_ran: bool,
    pub(super) restored_once: bool,
    phase: Phase,
    animation: AnimationCache,
    replay_after_load: bool,
    host_error: Option<String>,
    user_edits: u64,
    view_mode_brightness: [Option<bool>; 4],
    /// Frame held on the keyboard while the editor is paused; never persisted.
    pinned_frame: Option<usize>,
    /// Lighting saved at suspend, so an edit made before resume restore wins.
    suspended_lighting: Option<(u64, Box<LightingSection>)>,
    /// Startup's delayed mode repaint and the edit revision it was scheduled at.
    startup_repaint: Option<(Instant, u64)>,
    /// User lighting edit revision captured when startup lighting restore began.
    startup_edits: Option<u64>,
    adopted_legacy: bool,
    deferred: Vec<LightingTargetDevice>,
    deferred_since: Option<Instant>,
    /// Deferred `WTS_SESSION_UNLOCK` replay captured while startup restore was in flight.
    unlock_restore_pending: bool,
}

impl LightingRestoreState {
    // A command can finish between polling for errors and observing an idle worker.
    fn take_restore_error(&mut self, host: &LightingHost) -> Option<String> {
        host.take_error()
            .filter(|error| !error.starts_with(TIMEOUT_UNACKNOWLEDGED))
            .or(self.host_error.take())
    }
}

#[derive(Debug, Default)]
enum Phase {
    #[default]
    Idle,
    Discovering {
        resume: bool,
        started: Instant,
        retry_at: Instant,
        revision: u64,
        edits: u64,
    },
    CheckingStartup {
        due: Instant,
        until: Instant,
        edits: u64,
    },
    Recovering {
        attempt: usize,
        due: Instant,
        busy_since: Option<Instant>,
        edits: u64,
        saved: Box<LightingSection>,
        mode: PowerMode,
        continuous: bool,
    },
}

#[derive(Debug, Default)]
enum AnimationCache {
    #[default]
    Empty,
    Loading {
        requested: Option<String>,
        rx: Receiver<Option<LoadedAnimation>>,
    },
    Ready {
        requested: Option<String>,
        animation: Option<LoadedAnimation>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LoadedAnimation {
    name: String,
    frames: Vec<ContinuousAnimFrame>,
    music_sync: u8,
}

enum AnimationLookup<'a> {
    Pending,
    Found(&'a LoadedAnimation, Option<usize>),
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestoreScope {
    All,
    /// Follow-mode devices plus the hotkey and synced profiles firmware may overwrite.
    ModeTransition,
    /// The delayed repaint can also restore four-zone EC hardware profiles.
    ModeSettled,
    /// Only devices that show the shared mode palette and brightness.
    ModePalette,
}

impl AppRuntimeCore {
    /// Starts the one-time launch restoration. Discovery and writes run on `LightingHost`.
    pub(super) fn begin_startup_lighting_restore(&mut self, now: Instant) {
        if self.lighting_restore.startup_ran || self.shut_down || self.suspended {
            return;
        }
        self.lighting_restore.startup_ran = true;
        self.lighting_restore.startup_edits = Some(self.lighting_restore.user_edits);
        self.begin_lighting_restore(false, now);
    }

    /// Reconciles startup mode-linked and Turbo/Mode key lighting after WMI session restore
    /// finishes. Ensures a repaint occurs after the EC finishes its transition flash even when
    /// lighting discovery won the startup race or WMI rewrote the same mode byte as config.
    pub(super) fn sync_startup_mode_lighting(
        &mut self,
        mode: Option<PowerMode>,
        mode_written: bool,
        now: Instant,
    ) {
        if self.shut_down || self.suspended {
            return;
        }
        if !self.lighting_restore.restored_once {
            // Discovery may finish during the EC flash. Keep the post-write deadline
            // even when the initial restore has not yet submitted its first frame.
            self.mode_lighting_seen = mode;
        }
        if self.lighting_restore.startup_edits != Some(self.lighting_restore.user_edits) {
            return;
        }
        let mode_changed = mode.is_some() && mode != self.mode_lighting_seen;
        if mode_changed || mode_written || self.lighting_restore.startup_repaint.is_some() {
            if let Some(m) = mode {
                self.mode_lighting_seen = Some(m);
            }
            if mode_changed {
                self.repaint_mode_lighting(RestoreScope::ModeTransition);
            }
            let at = now + ModeKeyLighting::EC_MODE_TRANSITION_DELAY;
            self.mode_lighting_restore_at = Some(at);
            self.lighting_restore.startup_repaint = Some((at, self.lighting_restore.user_edits));
        }
    }

    /// Clears software idle dimming and resets keyboard activity so lighting wakes
    /// cleanly after session unlock or display power-on.
    pub(super) fn clear_software_idle_dim_and_reset_activity(&mut self) {
        self.keyboard_activity.reset_on_wake();
        self.built_in_wake_pending.store(false, Ordering::Release);
        self.software_idle_dimmed = false;
        self.built_in_dimmed_flag.store(false, Ordering::Release);
        if let Some(host) = &self.lighting_host {
            let _ = host.submit(LightingHostCommand::SetSoftwareIdleDimmed(false));
        }
    }

    /// Re-applies saved lighting after `WTS_SESSION_UNLOCK`. If startup discovery or
    /// settlement is still in flight, defers the replay instead of dropping it.
    pub(super) fn begin_unlock_lighting_restore(&mut self, now: Instant) {
        if self.shut_down || self.suspended {
            return;
        }
        if !self.lighting_restore.restored_once
            || matches!(
                self.lighting_restore.phase,
                Phase::Discovering { .. } | Phase::CheckingStartup { .. }
            )
        {
            self.lighting_restore.unlock_restore_pending = true;
            return;
        }
        if !matches!(self.lighting_restore.phase, Phase::Idle) {
            return;
        }
        let devices = self.discovered_lighting();
        if devices.is_empty() {
            self.lighting_restore.unlock_restore_pending = true;
            return;
        }
        self.lighting_restore.unlock_restore_pending = false;
        let continuous = self.restore_lighting_devices(&devices, RestoreScope::All);
        if !continuous && matches!(devices.as_slice(), [kb] if four_zone_ec_keyboard(kb)) {
            self.lighting_restore.phase = Phase::CheckingStartup {
                due: now + ModeKeyLighting::EC_MODE_TRANSITION_DELAY,
                until: now + DISCOVERY_LIMIT,
                edits: self.lighting_restore.user_edits,
            };
        }
    }

    /// Restores every saved lighting device after resume and schedules verified retries.
    pub(super) fn begin_resume_lighting_restore(&mut self, now: Instant) {
        if self.shut_down || self.suspended {
            return;
        }
        self.lighting_restore.startup_ran = true;
        self.lighting_restore.startup_repaint = None;
        self.mode_lighting_restore_at = None;
        if let Some((edits, saved)) = self.lighting_restore.suspended_lighting.take()
            && (edits != self.lighting_restore.user_edits
                || self.store.read(|cfg| cfg.lighting != *saved))
        {
            self.log_resume_cancelled();
            return;
        }
        self.lighting_restore.pinned_frame = None;
        self.begin_lighting_restore(true, now);
    }

    /// Drops pending restoration work on suspend or shutdown.
    pub(super) fn cancel_lighting_restore(&mut self) {
        let state = &mut self.lighting_restore;
        state.phase = Phase::Idle;
        state.replay_after_load = false;
        state.host_error = None;
        state.deferred.clear();
        state.deferred_since = None;
        state.startup_repaint = None;
        state.unlock_restore_pending = false;
        self.mode_lighting_restore_at = None;
        if !self.shut_down && !self.suspended {
            let saved = self.store.read(|cfg| Box::new(cfg.lighting.clone()));
            self.lighting_restore.suspended_lighting =
                Some((self.lighting_restore.user_edits, saved));
        }
    }

    /// Retries a pending discovery promptly when a HID device arrives.
    pub(super) fn notify_lighting_device_arrived(&mut self, now: Instant) {
        if let Phase::Discovering { retry_at, .. } = &mut self.lighting_restore.phase {
            *retry_at = now;
        }
    }

    pub(super) fn log_lighting_host_error(&self, error: &str) {
        if error.starts_with(TIMEOUT_UNACKNOWLEDGED) {
            if self.log.logger().is_debug_enabled() {
                self.log.logger().debug(&format!("Lighting host: {error}"));
            }
            return;
        }
        self.log
            .logger()
            .warn(&format!("Lighting host error: {error}"));
    }

    /// Records a `LightingHost` error so startup or resume verification can retry.
    pub(super) fn observe_lighting_host_error(&mut self, error: &str) {
        if matches!(self.lighting_restore.phase, Phase::Idle) {
            return;
        }
        // Many models have no EC backlight report; that alone is not a failed restore.
        if error.starts_with(TIMEOUT_UNACKNOWLEDGED) {
            return;
        }
        self.lighting_restore.host_error = Some(error.to_owned());
    }

    /// Marks a user lighting change so a pending resume retry cannot overwrite it.
    pub(super) fn note_user_lighting_edit(&mut self) {
        self.lighting_restore.user_edits = self.lighting_restore.user_edits.wrapping_add(1);
        self.lighting_restore.unlock_restore_pending = false;
    }

    pub(super) fn lighting_restore_deadline(&self, now: Instant) -> Option<Instant> {
        if self.suspended || self.shut_down {
            return None;
        }
        let load = (self.tray_hwnd_raw == 0
            && matches!(
                self.lighting_restore.animation,
                AnimationCache::Loading { .. }
            ))
        .then(|| now + LOAD_RECHECK);
        let phase = match &self.lighting_restore.phase {
            Phase::Idle => None,
            Phase::Discovering { retry_at, .. } => Some(*retry_at),
            Phase::CheckingStartup { due, .. } | Phase::Recovering { due, .. } => Some(*due),
        };
        let deferred = self.lighting_restore.deferred_since.map(|since| {
            if self.tray_hwnd_raw == 0 {
                now + LOAD_RECHECK
            } else {
                since + DISCOVERY_LIMIT
            }
        });
        load.into_iter().chain(phase).chain(deferred).min()
    }

    /// Advances discovery, animation loading and resume retries without blocking.
    pub(super) fn poll_lighting_restore(&mut self, now: Instant) {
        if self.shut_down || self.suspended {
            return;
        }
        if let Some(error) = self
            .lighting_host
            .as_ref()
            .filter(|_| !matches!(self.lighting_restore.phase, Phase::Idle))
            .and_then(LightingHost::take_error)
        {
            self.log_lighting_host_error(&error);
            self.observe_lighting_host_error(&error);
        }
        self.finish_animation_load();
        self.adopt_discovered_lighting();
        self.flush_deferred_lighting(now);
        if let Some((at, edits)) = self.lighting_restore.startup_repaint {
            if self.mode_lighting_restore_at != Some(at) {
                self.lighting_restore.startup_repaint = None;
            } else if edits != self.lighting_restore.user_edits {
                self.lighting_restore.startup_repaint = None;
                self.mode_lighting_restore_at = None;
            }
        }
        match std::mem::take(&mut self.lighting_restore.phase) {
            Phase::Idle => {}
            Phase::Discovering {
                resume,
                started,
                retry_at,
                revision,
                edits,
            } => {
                if resume && edits != self.lighting_restore.user_edits {
                    self.log_resume_cancelled();
                    return;
                }
                let Some(host) = self.lighting_host.as_ref() else {
                    return;
                };
                let current = host.discovered_revision();
                let discovered = (current != revision)
                    .then(|| host.discovered_devices())
                    .flatten();
                let Some(devices) =
                    discovered.filter(|d| !d.is_empty() || now >= started + DISCOVERY_LIMIT)
                else {
                    if now >= started + DISCOVERY_LIMIT {
                        self.log
                            .logger()
                            .warn("Saved lighting was not restored: device discovery timed out.");
                        return;
                    }
                    let mut retry_at = retry_at;
                    if now >= retry_at {
                        if host.in_flight_elapsed_ms(0).is_none() {
                            let _ = host.request_discovery();
                        }
                        retry_at = (now + DISCOVERY_RETRY).min(started + DISCOVERY_LIMIT);
                    }
                    self.lighting_restore.phase = Phase::Discovering {
                        resume,
                        started,
                        retry_at,
                        revision,
                        edits,
                    };
                    return;
                };
                if self.keyboard_animation_pending() && now < started + DISCOVERY_LIMIT {
                    self.lighting_restore.phase = Phase::Discovering {
                        resume,
                        started,
                        retry_at: now + LOAD_RECHECK,
                        revision,
                        edits,
                    };
                    return;
                }
                self.run_lighting_restore(resume, &devices, now);
            }
            Phase::CheckingStartup { due, until, edits } => {
                // Any delayed mode repaint already includes this keyboard.
                if self.mode_lighting_restore_at.is_some()
                    || edits != self.lighting_restore.user_edits
                {
                    self.lighting_restore.unlock_restore_pending = false;
                    return;
                }
                if now < due {
                    self.lighting_restore.phase = Phase::CheckingStartup { due, until, edits };
                    return;
                }
                let Some(host) = self.lighting_host.as_ref() else {
                    return;
                };
                if host.restore_work_pending() {
                    if now < until {
                        self.lighting_restore.phase = Phase::CheckingStartup {
                            due: now + BUSY_RECHECK,
                            until,
                            edits,
                        };
                    }
                    return;
                }
                let force_unlock_replay =
                    std::mem::take(&mut self.lighting_restore.unlock_restore_pending);
                if (force_unlock_replay || self.lighting_restore.take_restore_error(host).is_some())
                    && let Some(devices) = host.discovered_devices()
                    && !devices.is_empty()
                {
                    if force_unlock_replay {
                        self.restore_lighting_devices(&devices, RestoreScope::All);
                    } else if matches!(devices.as_slice(), [kb] if four_zone_ec_keyboard(kb)) {
                        self.restore_lighting_devices(&devices, RestoreScope::ModeSettled);
                    }
                }
            }
            Phase::Recovering {
                attempt,
                due,
                busy_since,
                edits,
                saved,
                mode,
                continuous,
            } => {
                let superseded = edits != self.lighting_restore.user_edits
                    || self.store.read(|cfg| cfg.lighting != *saved);
                if superseded {
                    self.log_resume_cancelled();
                    return;
                }
                // The recovery attempts repaint followers with the newest mode.
                self.mode_lighting_seen = Some(self.state.active_mode);
                self.mode_lighting_restore_at = None;
                let active = self.state.active_mode;
                if now < due {
                    self.lighting_restore.phase = Phase::Recovering {
                        attempt,
                        due,
                        busy_since,
                        edits,
                        saved,
                        mode,
                        continuous,
                    };
                    return;
                }
                let Some(host) = self.lighting_host.as_ref() else {
                    return;
                };
                if host.restore_work_pending() {
                    let since = busy_since.unwrap_or(now);
                    if now < since + DISCOVERY_LIMIT {
                        self.lighting_restore.phase = Phase::Recovering {
                            attempt,
                            due: now + BUSY_RECHECK,
                            busy_since: Some(since),
                            edits,
                            saved,
                            mode,
                            continuous,
                        };
                        return;
                    }
                    self.log.logger().warn(
                        "Resume lighting recovery stopped: the lighting worker is still busy.",
                    );
                    return;
                }
                let mut error = self.lighting_restore.take_restore_error(host);
                if error.is_none() && continuous && !host.is_continuous_effect_active() {
                    error = Some("software lighting effect is not running".to_owned());
                }
                let total = RESUME_DELAYS.len();
                if attempt > 0 {
                    match &error {
                        None if attempt >= total
                            || (attempt >= RESUME_CONFIRMATIONS && mode == active) => {
                            self.log.logger().info(&format!(
                                "Resume lighting recovery succeeded (attempt={attempt}/{total})."
                            ));
                            if mode != active {
                                self.mode_lighting_restore_at =
                                    Some(now + ModeKeyLighting::EC_MODE_TRANSITION_DELAY);
                            }
                            return;
                        }
                        Some(err) if attempt >= total => {
                            self.log.logger().warn(&format!(
                                "Resume lighting recovery exhausted after {total} attempts ({err})."
                            ));
                            return;
                        }
                        Some(err) => self.log.logger().warn(&format!(
                            "Resume lighting recovery attempt {attempt}/{total} incomplete ({err}); retrying."
                        )),
                        None => {}
                    }
                } else if let Some(err) = &error {
                    self.log
                        .logger()
                        .warn(&format!("Resume lighting restore reported: {err}"));
                }
                let Some(devices) = host.discovered_devices() else {
                    return;
                };
                let _ = host.submit(LightingHostCommand::ReassertResume);
                let scope =
                    if uses_mode_brightness(&saved, LightingTargetDevice::Keyboard, &devices) {
                        RestoreScope::ModeTransition
                    } else {
                        RestoreScope::All
                    };
                let continuous = self.restore_lighting_devices(&devices, scope);
                let next = attempt + 1;
                let wait = RESUME_DELAYS.get(next).copied().unwrap_or(VERIFY_DELAY);
                self.lighting_restore.phase = Phase::Recovering {
                    attempt: next,
                    due: now + wait,
                    busy_since: None,
                    edits,
                    saved,
                    mode: active,
                    continuous,
                };
            }
        }
    }

    fn begin_lighting_restore(&mut self, resume: bool, now: Instant) {
        let edits = self.lighting_restore.user_edits;
        if !resume {
            // Reset idle tracking at startup so time spent on the lock screen before
            // sign-in does not immediately trigger software idle dimming.
            self.keyboard_activity.reset_on_wake();
        }
        let Some(host) = self.restore_host() else {
            return;
        };
        if resume {
            let _ = host.submit(LightingHostCommand::ReassertResume);
            let _ = host.submit(LightingHostCommand::SetSoftwareIdleDimmed(false));
        } else {
            let _ = host.submit(LightingHostCommand::SetSoftwareIdleDimmed(false));
        }
        let revision = host.discovered_revision();
        let known = host.discovered_devices().is_some_and(|d| !d.is_empty());
        if !known && !host.request_discovery() {
            return;
        }
        self.lighting_restore.host_error = None;
        self.lighting_restore.phase = Phase::Discovering {
            resume,
            started: now,
            retry_at: now + DISCOVERY_RETRY,
            // An already discovered host is ready on the next poll.
            revision: if known {
                revision.wrapping_sub(1)
            } else {
                revision
            },
            edits,
        };
        if !resume && self.log.logger().is_debug_enabled() {
            self.log
                .logger()
                .debug("ApplyStartupLighting: applying lighting from JSON once.");
        }
        let _ = self.keyboard_animation_pending();
        if known {
            self.poll_lighting_restore(now);
        }
    }

    fn run_lighting_restore(&mut self, resume: bool, devices: &[LightingDeviceInfo], now: Instant) {
        if devices.is_empty() {
            self.log
                .logger()
                .info("Saved lighting was not restored: no lighting devices were found.");
            return;
        }
        self.lighting_restore.restored_once = true;
        self.lighting_restore.host_error = None;
        self.lighting_restore.replay_after_load = false;
        self.lighting_restore.deferred.clear();
        self.lighting_restore.deferred_since = None;
        // If discovery took longer than the flash, this full restore is the repaint.
        if self.mode_lighting_restore_at.is_some_and(|at| now >= at) {
            self.mode_lighting_restore_at = None;
            self.lighting_restore.startup_repaint = None;
        }
        let continuous = self.restore_lighting_devices(devices, RestoreScope::All);
        let unlock_pending = std::mem::take(&mut self.lighting_restore.unlock_restore_pending);
        let mode = self.state.active_mode;
        self.mode_lighting_seen = Some(mode);
        if resume {
            let saved = self.store.read(|cfg| Box::new(cfg.lighting.clone()));
            self.lighting_restore.phase = Phase::Recovering {
                attempt: 0,
                due: now + RESUME_DELAYS[0],
                busy_since: None,
                edits: self.lighting_restore.user_edits,
                saved,
                mode,
                continuous,
            };
        } else {
            // With only the WMI keyboard present a write error is attributable to
            // that keyboard. Check once, without replaying a successful profile.
            // If an unlock arrived while startup discovery was in flight, schedule
            // one settled replay even for software effects or error-free EC writes.
            if unlock_pending
                || (!continuous && matches!(devices, [kb] if four_zone_ec_keyboard(kb)))
            {
                if unlock_pending {
                    self.lighting_restore.unlock_restore_pending = true;
                }
                self.lighting_restore.phase = Phase::CheckingStartup {
                    due: now + ModeKeyLighting::EC_MODE_TRANSITION_DELAY,
                    until: now + DISCOVERY_LIMIT,
                    edits: self.lighting_restore.user_edits,
                };
            }
            if self.log.logger().is_debug_enabled() {
                self.log
                    .logger()
                    .debug("ApplyStartupLighting: submitted saved profiles.");
            }
        }
    }

    fn log_resume_cancelled(&self) {
        self.log
            .logger()
            .info("Resume lighting recovery cancelled (superseded by user lighting selection).");
    }

    /// Returns whether the keyboard was handed to a continuous software effect.
    fn restore_lighting_devices(
        &mut self,
        devices: &[LightingDeviceInfo],
        scope: RestoreScope,
    ) -> bool {
        if self.shut_down || self.suspended {
            return false;
        }
        let cfg = self.store.shared_snapshot();
        let lighting = &cfg.lighting;
        let mode = self.state.active_mode.to_wmi_byte();
        let animation = self.cached_animation(lighting);
        let plan = plan_restore(lighting, devices, mode, scope, animation);
        let Some(host) = self.lighting_host.as_ref() else {
            return false;
        };
        host.configure_backlight_timeout(backlight_timeout(lighting));
        for command in plan.commands {
            let _ = host.submit(command);
        }
        plan.continuous
    }

    fn restore_host(&mut self) -> Option<&LightingHost> {
        if self.shut_down || self.suspended {
            return None;
        }
        if self.simulate_mode {
            // Only tests inject a fake host into a simulated core.
            return if cfg!(test) {
                self.lighting_host.as_ref()
            } else {
                None
            };
        }
        self.ensure_lighting_host()
    }

    fn discovered_lighting(&self) -> Vec<LightingDeviceInfo> {
        self.lighting_host
            .as_ref()
            .and_then(LightingHost::discovered_devices)
            .unwrap_or_default()
    }

    /// Applies one device's saved lighting, replaying custom animations and overlays.
    pub(super) fn apply_saved_lighting_device(&mut self, device: LightingTargetDevice) {
        self.refresh_brightness_source(device);
        let Some(host) = self.restore_host() else {
            return;
        };
        let Some(devices) = host.discovered_devices() else {
            if device == LightingTargetDevice::Keyboard {
                let _ = self.keyboard_animation_pending();
            }
            self.defer_lighting_device(device);
            return;
        };
        let cfg = self.store.shared_snapshot();
        let lighting = &cfg.lighting;
        let Some(info) = device_info(device, &devices) else {
            return;
        };
        let Some(saved) = saved_profile(lighting, device, Some(info), &devices) else {
            return;
        };
        if device == LightingTargetDevice::Keyboard {
            if !profile_is_animation(&saved) {
                self.lighting_restore.pinned_frame = None;
            }
            if self.keyboard_animation_pending() {
                self.lighting_restore.replay_after_load = true;
                return;
            }
        }
        let mode = self.state.active_mode.to_wmi_byte();
        let commands = if device == LightingTargetDevice::Keyboard {
            let mut keyboard = plan_keyboard(
                lighting,
                info,
                &saved,
                mode,
                self.cached_animation(lighting),
            );
            let continuous = keyboard.iter().any(is_continuous_start);
            let synced = synced_secondaries(lighting, &devices, mode);
            if continuous {
                let mut commands = synced;
                commands.append(&mut keyboard);
                commands
            } else {
                keyboard.extend(synced);
                keyboard
            }
        } else {
            vec![plan_secondary(lighting, info, &saved, mode, &devices)]
        };
        if let Some(host) = self.lighting_host.as_ref() {
            for command in commands {
                let _ = host.submit(command);
            }
        }
    }

    fn defer_lighting_device(&mut self, device: LightingTargetDevice) {
        let state = &mut self.lighting_restore;
        if !state.deferred.contains(&device) {
            state.deferred.push(device);
        }
        if state.deferred_since.is_some() {
            return;
        }
        let discovering = matches!(state.phase, Phase::Discovering { .. });
        state.deferred_since = Some(Instant::now());
        if !discovering && let Some(host) = self.lighting_host.as_ref() {
            let _ = host.request_discovery();
        }
    }

    fn flush_deferred_lighting(&mut self, now: Instant) {
        let Some(since) = self.lighting_restore.deferred_since else {
            return;
        };
        let ready = self
            .lighting_host
            .as_ref()
            .is_some_and(|h| h.discovered_devices().is_some());
        if !ready {
            if now >= since + DISCOVERY_LIMIT {
                self.lighting_restore.deferred.clear();
                self.lighting_restore.deferred_since = None;
            }
            return;
        }
        // A pending full restore applies the same saved state.
        let full = matches!(
            self.lighting_restore.phase,
            Phase::Discovering { resume, edits, .. }
                if !resume || edits == self.lighting_restore.user_edits
        );
        let devices = std::mem::take(&mut self.lighting_restore.deferred);
        self.lighting_restore.deferred_since = None;
        if !full {
            for device in devices {
                self.apply_saved_lighting_device(device);
            }
        }
    }

    fn adopt_discovered_lighting(&mut self) {
        if self.lighting_restore.adopted_legacy {
            return;
        }
        let Some(host) = self.lighting_host.as_ref() else {
            return;
        };
        if host.discovered_revision() == 0 {
            return;
        }
        let devices = host.discovered_devices().unwrap_or_default();
        if devices.is_empty() && matches!(self.lighting_restore.phase, Phase::Discovering { .. }) {
            return;
        }
        self.lighting_restore.adopted_legacy = true;
        self.adopt_legacy_lighting(&devices);
    }

    /// Repaints follow-mode lighting after a mode transition or palette edit.
    pub(super) fn reapply_saved_mode_lighting(&mut self, transition: bool) {
        self.repaint_mode_lighting(if transition {
            RestoreScope::ModeSettled
        } else {
            RestoreScope::ModePalette
        });
    }

    fn repaint_mode_lighting(&mut self, scope: RestoreScope) {
        let transition = scope != RestoreScope::ModePalette;
        if transition {
            if let Some((_, edits)) = self.lighting_restore.startup_repaint.take()
                && edits != self.lighting_restore.user_edits
            {
                return;
            }
            match self.lighting_restore.phase {
                Phase::CheckingStartup { .. } => self.lighting_restore.phase = Phase::Idle,
                Phase::Idle => {}
                _ => return,
            }
        } else {
            self.note_user_lighting_edit();
        }
        if let Some(win) = self.windows.keyboard.as_ref() {
            let mode_wmi = self.state.active_mode.to_wmi_byte();
            let mode_key = format!("{mode_wmi:02X}");
            let mode_hex = self.store.read(|cfg| {
                cfg.lighting
                    .power_mode_colors
                    .iter()
                    .find(|(k, v)| k.eq_ignore_ascii_case(&mode_key) && !v.trim().is_empty())
                    .map(|(_, v)| v.clone())
                    .or_else(|| {
                        preysense_config::themes::default_power_mode_color(mode_wmi)
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| "#00AEC7".to_owned())
            });
            let mode_rgb = preysense_ui::theme::Rgba::from_hex(&mode_hex)
                .map(|c| preysense_contracts::LightingRgb::new(c.r, c.g, c.b));
            win.with_view_mut(|v| v.set_mode_preview_color(mode_rgb));
            win.invalidate();
        }
        let devices = self.discovered_lighting();
        if !devices.is_empty() && (self.lighting_restore.restored_once || !transition) {
            let _ = self.restore_lighting_devices(&devices, scope);
            return;
        }
        let targets = self.store.read(|cfg| {
            let mut targets = follow_mode_lighting_targets(&cfg.lighting);
            if cfg.lighting.mode_brightness != 100 || !transition {
                for device in TARGETS {
                    if !targets.contains(&device)
                        && (device == LightingTargetDevice::Keyboard
                            || resolve_target_device_id(device_lighting_key(device), &devices)
                                .is_some())
                        && shows_mode_palette(&cfg.lighting, device, &devices)
                    {
                        targets.push(device);
                    }
                }
            }
            targets
        });
        for device in targets {
            self.apply_saved_lighting_device(device);
        }
    }

    // ---- Custom animations ----

    /// Persists a committed animation and selects it. A paused commit holds the editor's
    /// selected frame on the keyboard; the saved selection still replays in full later.
    pub(super) fn commit_saved_animation(
        &mut self,
        name: String,
        frames: Vec<AnimationCommitFrame>,
        play: bool,
    ) {
        self.note_user_lighting_edit();
        let doc_store = LightingDocumentStore::beside_config(self.store.path());
        let view = self.windows.keyboard.as_ref().map(|w| {
            w.with_view(|v| {
                (
                    v.anim_music_sync_index.min(3) as u8,
                    v.editor.selected_frame,
                )
            })
        });
        let view_music = view.map(|(music, _)| music);
        let selected_frame = view.map_or(0, |(_, frame)| frame);
        let music_sync = view_music
            .or_else(|| match &self.lighting_restore.animation {
                AnimationCache::Ready {
                    animation: Some(a), ..
                } if a.name.eq_ignore_ascii_case(&name) => Some(a.music_sync),
                _ => None,
            })
            .unwrap_or(0);
        let name = match name.trim() {
            "" => "Custom Animation".to_owned(),
            trimmed => trimmed.to_owned(),
        };
        let devices = self.discovered_lighting();
        self.lighting_restore.replay_after_load = false;
        if frames.is_empty() {
            let was_animation = self
                .store
                .read(|cfg| keyboard_is_animation(&cfg.lighting, &devices));
            self.lighting_restore.animation = AnimationCache::Empty;
            self.lighting_restore.pinned_frame = None;
            if was_animation {
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    let lighting = &mut cfg.lighting;
                    let entry = keyboard_entry(lighting, &devices);
                    entry.software_effect_id = None;
                    entry.mode = -1;
                    lighting.keyboard.effect_tag = "static".to_owned();
                    lighting.keyboard.preset_theme = "Custom".to_owned();
                    lighting.keyboard.animation_name = None;
                });
                self.apply_saved_lighting_device(LightingTargetDevice::Keyboard);
            }
            return;
        }
        let frames: Vec<ContinuousAnimFrame> = frames
            .into_iter()
            .take(KeyAnimation::MAX_FRAMES)
            .map(|f| ContinuousAnimFrame {
                hold_ms: f.hold_ms,
                fade_ms: f.fade_ms,
                cells: f.cells,
            })
            .collect();
        if doc_store
            .save_animation(&animation_doc(&name, &frames, music_sync))
            .is_err()
        {
            self.log
                .logger()
                .warn("Failed to save the custom lighting animation.");
        }
        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
            let lighting = &mut cfg.lighting;
            let entry = keyboard_entry(lighting, &devices);
            entry.software_effect_id = Some(ANIMATION_EFFECT.to_owned());
            entry.mode = -1;
            lighting.keyboard.effect_tag = ANIMATION_EFFECT.to_owned();
            lighting.keyboard.animation_name = Some(name.clone());
        });
        self.lighting_restore.pinned_frame = (!play).then(|| selected_frame.min(frames.len() - 1));
        self.lighting_restore.animation = AnimationCache::Ready {
            requested: Some(name.clone()),
            animation: Some(LoadedAnimation {
                name,
                frames,
                music_sync,
            }),
        };
        if let Some(win) = self.windows.keyboard.as_ref() {
            win.with_view_mut(show_animation_effect);
            win.invalidate();
        }
        self.apply_saved_lighting_device(LightingTargetDevice::Keyboard);
    }

    /// Records the editor's current animation when the gallery's animation effect is chosen.
    pub(super) fn select_gallery_animation(&mut self, effect_id: &str) {
        self.lighting_restore.pinned_frame = None;
        if !is_animation_effect(effect_id) {
            return;
        }
        let chosen = self.windows.keyboard.as_ref().and_then(|w| {
            w.with_view(|v| {
                (!v.animation_documents.is_empty() && !v.editor.frames.is_empty()).then(|| {
                    LoadedAnimation {
                        name: v.active_animation_name().to_owned(),
                        frames: v
                            .editor
                            .frames
                            .iter()
                            .take(KeyAnimation::MAX_FRAMES)
                            .map(|f| ContinuousAnimFrame {
                                hold_ms: f.hold_ms,
                                fade_ms: f.fade_ms,
                                cells: f.cells.clone(),
                            })
                            .collect(),
                        music_sync: v.anim_music_sync_index.min(3) as u8,
                    }
                })
            })
        });
        if let Some(animation) = chosen {
            let name = animation.name.clone();
            let doc_store = LightingDocumentStore::beside_config(self.store.path());
            let stored = doc_store
                .load()
                .ok()
                .flatten()
                .and_then(|doc| find_animation(&doc, Some(&name)));
            if stored.is_none() {
                let doc = animation_doc(&name, &animation.frames, animation.music_sync);
                if doc_store.save_animation(&doc).is_err() {
                    self.log
                        .logger()
                        .warn("Failed to save the custom lighting animation.");
                }
            }
            let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                cfg.lighting.keyboard.animation_name = Some(name.clone());
            });
            self.lighting_restore.animation = AnimationCache::Ready {
                requested: Some(name),
                animation: Some(animation),
            };
        }
    }

    /// Starts loading the selected animation off the UI thread when it is not cached.
    fn keyboard_animation_pending(&mut self) -> bool {
        let devices = self.discovered_lighting();
        let cfg = self.store.shared_snapshot();
        let lighting = &cfg.lighting;
        let profile = profile_for(lighting, LightingTargetDevice::Keyboard, &devices);
        if !profile.enabled || !profile_is_animation(&profile) {
            return false;
        }
        let requested = saved_animation_name(&lighting.keyboard);
        match &self.lighting_restore.animation {
            AnimationCache::Ready { requested: r, .. } if same_name(r, &requested) => {
                return false;
            }
            AnimationCache::Loading { requested: r, .. } if same_name(r, &requested) => {
                return true;
            }
            _ => {}
        }
        let store = LightingDocumentStore::beside_config(self.store.path());
        let wake = self.tray_hwnd_raw;
        let (tx, rx) = mpsc::channel();
        let wanted = requested.clone();
        let spawned = std::thread::Builder::new()
            .name("preysense-anim-load".into())
            .spawn(move || {
                let loaded = store
                    .load()
                    .ok()
                    .flatten()
                    .and_then(|doc| find_animation(&doc, wanted.as_deref()));
                let _ = tx.send(loaded);
                crate::tray_host::post_tray_wake(wake);
            });
        if spawned.is_err() {
            self.lighting_restore.animation = AnimationCache::Ready {
                requested,
                animation: None,
            };
            return false;
        }
        self.lighting_restore.animation = AnimationCache::Loading { requested, rx };
        true
    }

    fn finish_animation_load(&mut self) {
        let AnimationCache::Loading { requested, rx } = &self.lighting_restore.animation else {
            return;
        };
        let animation = match rx.try_recv() {
            Ok(animation) => animation,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        let mut requested = requested.clone();
        match &animation {
            Some(found)
                if requested.is_none()
                    && self
                        .store
                        .read(|cfg| saved_animation_name(&cfg.lighting.keyboard).is_none()) =>
            {
                // Older builds never saved the selection; pin the one now playing.
                let name = found.name.trim().to_owned();
                let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                    cfg.lighting.keyboard.animation_name = Some(name.clone());
                });
                requested = Some(name);
            }
            Some(_) => {}
            None => self
                .log
                .logger()
                .warn("The saved custom lighting animation could not be loaded."),
        }
        self.lighting_restore.animation = AnimationCache::Ready {
            requested,
            animation,
        };
        if std::mem::take(&mut self.lighting_restore.replay_after_load)
            && !matches!(self.lighting_restore.phase, Phase::Discovering { .. })
        {
            self.apply_saved_lighting_device(LightingTargetDevice::Keyboard);
        }
    }

    fn cached_animation(&self, lighting: &LightingSection) -> AnimationLookup<'_> {
        let wanted = saved_animation_name(&lighting.keyboard);
        match &self.lighting_restore.animation {
            AnimationCache::Ready {
                requested,
                animation,
            } if same_name(requested, &wanted) => {
                animation.as_ref().map_or(AnimationLookup::Missing, |a| {
                    AnimationLookup::Found(a, self.lighting_restore.pinned_frame)
                })
            }
            AnimationCache::Loading { requested, .. } if same_name(requested, &wanted) => {
                AnimationLookup::Pending
            }
            _ => AnimationLookup::Missing,
        }
    }

    // ---- Keyboard overlays ----

    /// Persists the keyboard typing overlay and applies it to the running effect.
    pub(super) fn set_saved_typing_overlay(&mut self, raw: &str) {
        self.note_user_lighting_edit();
        let next = normalize_overlay(raw);
        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
            cfg.lighting.keyboard.overlay_effect_id = next.clone();
        });
        if let Some(win) = self.windows.keyboard.as_ref() {
            win.with_view_mut(|v| show_overlay(v, next.as_deref()));
            win.invalidate();
        }
        let devices = self.discovered_lighting();
        let (continuous, applies) = self.store.read(|cfg| {
            let profile = profile_for(&cfg.lighting, LightingTargetDevice::Keyboard, &devices);
            let software = software_effect(&profile).is_some();
            let applies = profile.enabled
                && (software
                    || (!is_follower(&profile)
                        && is_static_keyboard(
                            &cfg.lighting,
                            &profile,
                            device_info(LightingTargetDevice::Keyboard, &devices),
                        )));
            (software, applies)
        });
        if !applies {
            return;
        }
        let running = self
            .lighting_host
            .as_ref()
            .is_some_and(LightingHost::is_continuous_effect_active);
        if continuous
            && running
            && matches!(self.lighting_restore.phase, Phase::Idle)
            && let Some(host) = self.restore_host()
        {
            let _ = host.submit(LightingHostCommand::SetTypingOverlay(next));
            return;
        }
        self.apply_saved_lighting_device(LightingTargetDevice::Keyboard);
    }

    // ---- Mode brightness ----

    /// Brightness currently shown by the keyboard, honoring the shared mode brightness.
    pub(super) fn effective_keyboard_brightness(&self) -> u8 {
        let devices = self.discovered_lighting();
        self.store.read(|cfg| {
            effective_brightness(&cfg.lighting, LightingTargetDevice::Keyboard, &devices)
        })
    }

    /// Saves a slider brightness to the shared mode value or to the device itself.
    pub(super) fn set_saved_lighting_brightness(
        &mut self,
        device: LightingTargetDevice,
        percent: u8,
    ) {
        self.note_user_lighting_edit();
        let value = percent.min(100);
        let devices = self.discovered_lighting();
        if self
            .store
            .read(|cfg| uses_mode_brightness(&cfg.lighting, device, &devices))
        {
            self.set_mode_brightness(value);
            return;
        }
        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
            store_device_brightness(&mut cfg.lighting, device, &devices, value);
        });
        self.apply_device_brightness(device, value);
    }

    fn set_mode_brightness(&mut self, value: u8) {
        let value = value.min(100);
        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
            cfg.lighting.mode_brightness = u32::from(value);
        });
        self.apply_mode_brightness();
    }

    fn apply_mode_brightness(&mut self) {
        let devices = self.discovered_lighting();
        if devices.is_empty() {
            let targets: Vec<LightingTargetDevice> = self.store.read(|cfg| {
                TARGETS
                    .into_iter()
                    .filter(|&device| shows_mode_palette(&cfg.lighting, device, &devices))
                    .collect()
            });
            for device in targets {
                self.apply_saved_lighting_device(device);
            }
        } else {
            let _ = self.restore_lighting_devices(&devices, RestoreScope::ModePalette);
        }
        self.sync_lighting_brightness_view();
    }

    fn apply_device_brightness(&mut self, device: LightingTargetDevice, value: u8) {
        if device == LightingTargetDevice::Keyboard
            && let Some(host) = self.lighting_host.as_ref()
            && host.is_continuous_effect_active()
            && matches!(self.lighting_restore.phase, Phase::Idle)
        {
            let devices = self.discovered_lighting();
            let live = self.store.read(|cfg| {
                let profile = profile_for(&cfg.lighting, device, &devices);
                profile.enabled
                    && keyboard_runs_continuously(
                        &cfg.lighting,
                        &profile,
                        device_info(device, &devices),
                    )
            });
            if live {
                let _ = host.submit(LightingHostCommand::SetContinuousBrightness(value));
                return;
            }
        }
        self.apply_saved_lighting_device(device);
    }

    /// Steps lighting brightness for hotkeys and Fn-linked devices.
    pub(super) fn step_saved_lighting_brightness(
        &mut self,
        target: LightingBrightnessTarget,
        delta: i8,
        use_fn_ladder: bool,
    ) {
        if delta == 0 {
            return;
        }
        let targets: Vec<LightingTargetDevice> = match target {
            LightingBrightnessTarget::Linked => {
                let hotkeys = self.store.read(|cfg| cfg.hotkeys.lighting.clone());
                self.available_lighting_brightness_targets()
                    .into_iter()
                    // The native Fn handler already stepped the keyboard.
                    .filter(|&t| {
                        (!use_fn_ladder || t != LightingBrightnessTarget::Keyboard)
                            && hotkeys.zone_follows_fn(t.config_key())
                    })
                    .filter_map(Self::lighting_target_to_device)
                    .collect()
            }
            single => Self::lighting_target_to_device(single)
                .into_iter()
                .collect(),
        };
        if targets.is_empty() {
            return;
        }
        self.note_user_lighting_edit();
        let devices = self.discovered_lighting();
        let step = |current: u8| {
            if use_fn_ladder {
                step_fn_brightness(i32::from(current), i32::from(delta.signum())) as u8
            } else {
                step_software_brightness(i32::from(current), delta)
            }
        };
        // The native Fn path has already stepped the shared value for a mode keyboard.
        let mut shared_done = use_fn_ladder
            && self.store.read(|cfg| {
                uses_mode_brightness(&cfg.lighting, LightingTargetDevice::Keyboard, &devices)
            });
        for device in targets {
            let (shared, current) = self.store.read(|cfg| {
                (
                    uses_mode_brightness(&cfg.lighting, device, &devices),
                    effective_brightness(&cfg.lighting, device, &devices),
                )
            });
            let next = step(current);
            if shared {
                if !shared_done && next != current {
                    self.set_mode_brightness(next);
                }
                shared_done = true;
                continue;
            }
            if next == current {
                continue;
            }
            let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
                store_device_brightness(&mut cfg.lighting, device, &devices, next);
            });
            self.apply_device_brightness(device, next);
            self.sync_lighting_brightness_view();
        }
    }

    /// Fn+F11 must never turn an explicitly disabled keyboard on. Fn+F12 can
    /// re-enable it even when the saved brightness is already at the top rung.
    pub(super) fn step_fn_keyboard_brightness(&mut self, delta: i8) {
        if delta == 0 {
            return;
        }
        let devices = self.discovered_lighting();
        let (shared, was_enabled, current) = self.store.read(|cfg| {
            let profile = profile_for(&cfg.lighting, LightingTargetDevice::Keyboard, &devices);
            let shared = is_follower(&profile);
            let current = if shared {
                cfg.lighting.mode_brightness
            } else {
                profile.brightness
            };
            (shared, profile.enabled, current.min(100) as u8)
        });
        if !was_enabled && delta < 0 {
            return;
        }
        let next = step_fn_brightness(i32::from(current), i32::from(delta.signum())) as u8;
        // A zero shared level must keep the keyboard following future mode changes.
        let enabled = shared || next > 0;
        if current == next && enabled == was_enabled {
            return;
        }
        self.note_user_lighting_edit();
        let saved = self.store.mark_dirty_update(Instant::now(), |cfg| {
            let lighting = &mut cfg.lighting;
            if shared {
                lighting.mode_brightness = u32::from(next);
            } else {
                store_device_brightness(lighting, LightingTargetDevice::Keyboard, &devices, next);
            }
            if enabled != was_enabled {
                keyboard_entry(lighting, &devices).enabled = enabled;
                lighting.keyboard.enabled = enabled;
            }
        });
        if saved.is_err() {
            return;
        }
        if enabled != was_enabled
            && let Some(win) = self.windows.keyboard.as_ref()
        {
            win.with_view_mut(|v| v.keyboard_off = !enabled);
        }
        if shared && current != next {
            self.apply_mode_brightness();
            return;
        }
        if enabled != was_enabled {
            self.apply_saved_lighting_device(LightingTargetDevice::Keyboard);
        } else {
            self.apply_device_brightness(LightingTargetDevice::Keyboard, next);
        }
        if let Some(win) = self.windows.keyboard.as_ref() {
            win.with_view_mut(|v| v.apply_hardware_brightness_readback(next));
            win.invalidate();
        }
    }

    // ---- View hydration ----

    /// Shows the saved overlay, animation and effective brightness without emitting edits.
    pub(super) fn hydrate_saved_lighting_view(&mut self) {
        let cfg = self.store.shared_snapshot();
        let devices = self.discovered_lighting();
        for (slot, device) in self
            .lighting_restore
            .view_mode_brightness
            .iter_mut()
            .zip(TARGETS)
        {
            *slot = Some(uses_mode_brightness(&cfg.lighting, device, &devices));
        }
        if let Some(win) = self.windows.keyboard.as_ref() {
            win.with_view_mut(|v| hydrate_view(v, &cfg.lighting, &devices));
            win.invalidate();
        }
    }

    fn refresh_brightness_source(&mut self, device: LightingTargetDevice) {
        if self.windows.keyboard.is_none() {
            return;
        }
        let devices = self.discovered_lighting();
        let shared = self
            .store
            .read(|cfg| uses_mode_brightness(&cfg.lighting, device, &devices));
        let index = TARGETS.iter().position(|&t| t == device).unwrap_or(0);
        if self.lighting_restore.view_mode_brightness[index].replace(shared) != Some(shared) {
            self.sync_lighting_brightness_view();
        }
    }

    /// Shows each device's effective brightness in the Lighting editor.
    pub(super) fn sync_lighting_brightness_view(&self) {
        let Some(win) = self.windows.keyboard.as_ref() else {
            return;
        };
        let cfg = self.store.shared_snapshot();
        let devices = self.discovered_lighting();
        win.with_view_mut(|v| show_brightness(v, &cfg.lighting, &devices));
        win.invalidate();
    }

    /// Copies migrated C# lighting into the logical device keys the editor writes.
    fn adopt_legacy_lighting(&mut self, devices: &[LightingDeviceInfo]) {
        let cfg = self.store.shared_snapshot();
        let adopted = legacy_adoptions(&cfg.lighting, devices);
        let old_animation = cfg
            .lighting
            .keyboard
            .effect_tag
            .trim()
            .eq_ignore_ascii_case(LEGACY_ANIMATION_EFFECT);
        if adopted.is_empty() && !old_animation {
            return;
        }
        let _ = self.store.mark_dirty_update(Instant::now(), |cfg| {
            if old_animation {
                cfg.lighting.keyboard.effect_tag = ANIMATION_EFFECT.to_owned();
                if let Some(entry) = cfg.lighting.devices.get_mut("keyboard")
                    && profile_is_animation(entry)
                {
                    entry.software_effect_id = Some(ANIMATION_EFFECT.to_owned());
                }
            }
            for (device, profile) in adopted {
                if device == LightingTargetDevice::Keyboard {
                    cfg.lighting.keyboard.effect_tag = rust_effect_tag(&profile);
                }
                cfg.lighting
                    .devices
                    .insert(device_lighting_key(device).to_owned(), profile);
            }
        });
        if self.windows.keyboard.is_some() {
            self.sync_lighting_devices_to_view();
        }
    }
}

/// Restores each saved animation's music reaction in the editor's document list.
pub(super) fn restore_animation_entries(
    doc: &LightingDocument,
    entries: &mut [AnimationDocumentEntry],
) {
    for entry in entries {
        if let Some(saved) = doc
            .animations
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(&entry.name))
        {
            entry.music_sync_index = usize::from(music_index(saved.music.as_deref()));
        }
    }
}

fn hydrate_view(
    v: &mut KeyboardLightingView,
    lighting: &LightingSection,
    devices: &[LightingDeviceInfo],
) {
    show_overlay(v, saved_overlay(&lighting.keyboard).as_deref());
    if v.selected_effect_id
        .eq_ignore_ascii_case(LEGACY_ANIMATION_EFFECT)
    {
        show_animation_effect(v);
    }
    if let Some(name) = saved_animation_name(&lighting.keyboard)
        && let Some(pos) = v
            .animation_documents
            .iter()
            .position(|d| d.name.trim().eq_ignore_ascii_case(&name))
    {
        let untouched = v.editor.frames.is_empty()
            || v.animation_documents
                .get(v.selected_animation_index)
                .is_some_and(|d| d.frames == v.editor.frames);
        if untouched && !v.editor.playing {
            let doc = v.animation_documents[pos].clone();
            if pos != v.selected_animation_index || v.editor.frames.is_empty() {
                v.selected_animation_index = pos;
                v.editor.frames = doc.frames;
                v.editor.selected_frame = 0;
            }
            v.anim_music_sync_index = doc.music_sync_index;
        }
    }
    show_brightness(v, lighting, devices);
}

fn show_overlay(v: &mut KeyboardLightingView, overlay: Option<&str>) {
    let index = overlay
        .and_then(|id| {
            v.typing_overlay_choices()
                .iter()
                .position(|(choice, _)| choice.eq_ignore_ascii_case(id))
        })
        .unwrap_or(0);
    v.selected_typing_overlay_index = index;
    v.anim_typing_overlay_index = index;
    for doc in &mut v.animation_documents {
        doc.typing_overlay_index = index;
    }
}

fn show_animation_effect(v: &mut KeyboardLightingView) {
    v.selected_effect_id = ANIMATION_EFFECT.to_owned();
    v.active_effect = KeyboardEffectKind::StandardAnimated {
        manual_color_count: 0,
    };
}

fn show_brightness(
    v: &mut KeyboardLightingView,
    lighting: &LightingSection,
    devices: &[LightingDeviceInfo],
) {
    let shared = lighting.mode_brightness.min(100) as u8;
    v.mode_brightness_internal = shared;
    v.mode_brightness_slider
        .set_value_from_code(f64::from(shared));
    v.apply_hardware_brightness_readback(effective_brightness(
        lighting,
        LightingTargetDevice::Keyboard,
        devices,
    ));
    // Each secondary tab keeps its own stored level; write the active one last.
    let active = v.editor.device_tab;
    for tab in [
        LightingDeviceTab::TurboKey,
        LightingDeviceTab::CoverLogo,
        LightingDeviceTab::LightBar,
    ] {
        if tab != active {
            v.editor.device_tab = tab;
            v.apply_secondary_hardware_brightness_readback(effective_brightness(
                lighting,
                tab_target(tab),
                devices,
            ));
        }
    }
    v.editor.device_tab = active;
    if active != LightingDeviceTab::Keyboard {
        v.apply_secondary_hardware_brightness_readback(effective_brightness(
            lighting,
            tab_target(active),
            devices,
        ));
    }
}

fn tab_target(tab: LightingDeviceTab) -> LightingTargetDevice {
    match tab {
        LightingDeviceTab::Keyboard => LightingTargetDevice::Keyboard,
        LightingDeviceTab::TurboKey => LightingTargetDevice::TurboKey,
        LightingDeviceTab::CoverLogo => LightingTargetDevice::CoverLogo,
        LightingDeviceTab::LightBar => LightingTargetDevice::LightBar,
    }
}

// ---- Planning ----

struct RestorePlan {
    commands: Vec<LightingHostCommand>,
    continuous: bool,
}

fn four_zone_ec_keyboard(info: &LightingDeviceInfo) -> bool {
    info.id == "acer-ec-keyboard" && info.leds.len() == 4
}

fn plan_restore(
    lighting: &LightingSection,
    devices: &[LightingDeviceInfo],
    mode: u8,
    scope: RestoreScope,
    animation: AnimationLookup<'_>,
) -> RestorePlan {
    let keyboard_id = resolve_target_device_id("keyboard", devices);
    let keyboard_info = keyboard_id.and_then(|id| devices.iter().find(|d| d.id == id));
    let keyboard = keyboard_info.and_then(|info| {
        saved_profile(
            lighting,
            LightingTargetDevice::Keyboard,
            Some(info),
            devices,
        )
    });
    let keyboard_mode = keyboard.as_ref().is_some_and(is_follower);
    let keyboard_continuous = keyboard
        .as_ref()
        .is_some_and(|p| p.enabled && keyboard_runs_continuously(lighting, p, keyboard_info));
    // The mode flash can replace a saved EC keyboard effect even when it doesn't
    // follow the mode palette. A running software effect already owns its frames.
    let repaint_ec = scope == RestoreScope::ModeSettled
        && !keyboard_continuous
        && keyboard_info.is_some_and(four_zone_ec_keyboard);

    let mut keyboard_commands = Vec::new();
    if let (Some(info), Some(profile)) = (keyboard_info, keyboard.as_ref())
        && (scope == RestoreScope::All || (profile.enabled && (keyboard_mode || repaint_ec)))
        && (keyboard_continuous || restore_supported(info, profile))
    {
        keyboard_commands = plan_keyboard(lighting, info, profile, mode, animation);
    }
    let continuous = keyboard_commands.iter().any(is_continuous_start);
    let wrote_keyboard = !keyboard_commands.is_empty();

    let mut secondary = Vec::new();
    for info in devices {
        if Some(info.id.as_str()) == keyboard_id {
            continue;
        }
        // Writing another keyboard would stop the primary keyboard's software effect.
        if keyboard_continuous && info.kind.eq_ignore_ascii_case("Keyboard") {
            continue;
        }
        let Some(profile) = secondary_profile(lighting, info, devices) else {
            continue;
        };
        let synced = profile.enabled && profile.sync_with_keyboard;
        let follows = profile.enabled && (is_follower(&profile) || (synced && keyboard_mode));
        let include = match scope {
            RestoreScope::All => true,
            RestoreScope::ModePalette => follows,
            RestoreScope::ModeTransition | RestoreScope::ModeSettled => {
                follows || synced || info.is_mode_key()
            }
        };
        if !include || !restore_supported(info, &profile) {
            continue;
        }
        // A synced sink joins the keyboard's continuous effect only when it starts.
        if synced && keyboard_continuous && !continuous {
            continue;
        }
        secondary.push(plan_secondary(lighting, info, &profile, mode, devices));
    }
    let wrote_secondary = !secondary.is_empty();

    // Synced secondaries must be registered before a continuous effect starts.
    let mut commands = if continuous {
        secondary.extend(keyboard_commands);
        secondary
    } else {
        keyboard_commands.extend(secondary);
        keyboard_commands
    };
    if (wrote_keyboard || wrote_secondary)
        && !keyboard_continuous
        && let Some(profile) = keyboard.as_ref().filter(|p| p.enabled)
    {
        commands.push(LightingHostCommand::SetBacklightTimeout {
            brightness: if keyboard_mode {
                lighting.mode_brightness.min(100) as u8
            } else {
                profile.brightness.min(100) as u8
            },
            timeout_seconds: backlight_timeout(lighting),
        });
    }
    RestorePlan {
        commands,
        continuous,
    }
}

fn is_continuous_start(command: &LightingHostCommand) -> bool {
    matches!(
        command,
        LightingHostCommand::StartSoftwareEffect { .. }
            | LightingHostCommand::StartCustomAnimation { .. }
    )
}

fn restore_supported(info: &LightingDeviceInfo, profile: &DeviceLightingConfig) -> bool {
    !profile.enabled
        || profile.sync_with_keyboard
        || software_effect(profile).is_some()
        || advertised_mode(info, profile.mode).is_some()
}

/// Finds the advertised mode for a saved value, mapping a missing direct mode to static.
fn advertised_mode(info: &LightingDeviceInfo, value: i32) -> Option<&LightingModeInfo> {
    info.modes.iter().find(|m| m.value == value).or_else(|| {
        (value == -1)
            .then(|| static_mode(Some(info)))
            .flatten()
            .and_then(|v| info.modes.iter().find(|m| m.value == v))
    })
}

/// Drops options the device's advertised mode would reject.
fn fit_to_device(
    info: &LightingDeviceInfo,
    mut settings: DeviceLightingConfig,
) -> DeviceLightingConfig {
    if software_effect(&settings).is_some() {
        return settings;
    }
    if let Some(mode) = advertised_mode(info, settings.mode) {
        settings.mode = mode.value;
        settings.random_colors &= mode.supports_random_colors;
        settings.direction = settings.direction.filter(|d| {
            LightingModeInfo::directions_for_flags(mode.direction_flags)
                .iter()
                .any(|&(v, _)| v == *d)
        });
    }
    settings.brightness = settings.brightness.min(100);
    settings.speed = settings.speed.min(100);
    settings
}

fn secondary_profile(
    lighting: &LightingSection,
    info: &LightingDeviceInfo,
    devices: &[LightingDeviceInfo],
) -> Option<DeviceLightingConfig> {
    let target = TARGETS[1..]
        .iter()
        .copied()
        .find(|&t| resolve_target_device_id(device_lighting_key(t), devices) == Some(&info.id));
    match target {
        Some(t) => saved_profile(lighting, t, Some(info), devices),
        None if info.kind.eq_ignore_ascii_case("Keyboard") => {
            lighting.devices.get(&info.id).cloned()
        }
        None => Some(lighting.devices.get(&info.id).cloned().unwrap_or_default()),
    }
}

fn synced_secondaries(
    lighting: &LightingSection,
    devices: &[LightingDeviceInfo],
    mode: u8,
) -> Vec<LightingHostCommand> {
    devices
        .iter()
        .filter(|d| d.is_mode_key() || d.is_cover_logo() || d.is_base_logo() || d.is_light_bar())
        .filter_map(|info| {
            let profile = secondary_profile(lighting, info, devices)?;
            (profile.enabled && profile.sync_with_keyboard)
                .then(|| plan_secondary(lighting, info, &profile, mode, devices))
        })
        .collect()
}

fn resolved(
    lighting: &LightingSection,
    saved: &DeviceLightingConfig,
    mode: u8,
) -> DeviceLightingConfig {
    let mut base = saved.clone();
    if software_effect(&base).is_none() {
        base.software_effect_id = None;
    }
    let mut settings =
        preysense_lighting::resolve_follow_mode_for_apply(&base, mode, &lighting.power_mode_colors);
    if settings.enabled && is_follower(saved) {
        settings.brightness = lighting.mode_brightness.min(100);
    }
    settings
}

fn plan_secondary(
    lighting: &LightingSection,
    info: &LightingDeviceInfo,
    saved: &DeviceLightingConfig,
    mode: u8,
    devices: &[LightingDeviceInfo],
) -> LightingHostCommand {
    let off = || LightingHostCommand::ApplyOff {
        device_id: info.id.clone(),
    };
    if !saved.enabled {
        return off();
    }
    let settings = if saved.sync_with_keyboard {
        let keyboard = profile_for(lighting, LightingTargetDevice::Keyboard, devices);
        if !keyboard.enabled {
            return off();
        }
        let keyboard_info = device_info(LightingTargetDevice::Keyboard, devices);
        let synced = synced_settings(lighting, info, &keyboard, keyboard_info);
        let mut settings = resolved(lighting, &synced, mode);
        if ModeKeyLighting::is_follow_mode(synced.mode) {
            settings.brightness = lighting.mode_brightness.min(100);
        }
        settings
    } else {
        resolved(lighting, saved, mode)
    };
    LightingHostCommand::ApplyDevice {
        device_id: info.id.clone(),
        settings: Box::new(fit_to_device(info, settings)),
    }
}

/// Mirrors the saved keyboard profile onto a synced device's advertised modes.
fn synced_settings(
    lighting: &LightingSection,
    info: &LightingDeviceInfo,
    keyboard: &DeviceLightingConfig,
    keyboard_info: Option<&LightingDeviceInfo>,
) -> DeviceLightingConfig {
    let mut source = lighting.keyboard.clone();
    source.enabled = keyboard.enabled;
    source.brightness = keyboard.brightness;
    source.speed = keyboard.speed;
    source.direction = keyboard.direction;
    source.selected_color_hex.clone_from(&keyboard.color_hex);
    source.effect_tag = if is_static_keyboard(lighting, keyboard, keyboard_info)
        && software_effect(keyboard).is_none()
        && !is_follower(keyboard)
    {
        "static".to_owned()
    } else {
        rust_effect_tag(keyboard)
    };
    // Rust stores the discovered mode value in `hw:<n>` for every keyboard.
    let modes = keyboard_info.map(|k| k.modes.as_slice());
    let mut synced = build_synced_device_settings(info, &source, modes);
    if keyboard.individual_colors && !keyboard.led_colors.is_empty() {
        let colors: Vec<&str> = keyboard.led_colors.values().map(String::as_str).collect();
        synced.color_hex = average_zone_hex_color(&colors);
    } else if lighting.devices.contains_key("keyboard") {
        synced.color_hex.clone_from(&keyboard.color_hex);
    }
    synced
}
fn plan_keyboard(
    lighting: &LightingSection,
    info: &LightingDeviceInfo,
    saved: &DeviceLightingConfig,
    mode: u8,
    animation: AnimationLookup<'_>,
) -> Vec<LightingHostCommand> {
    let id = info.id.as_str();
    let mut commands = vec![LightingHostCommand::SetTypingOverlayStyle {
        color_hex: lighting.keyboard.overlay_color_hex.clone(),
        secondary_color_hex: lighting.keyboard.overlay_secondary_color_hex.clone(),
        third_color_hex: lighting.keyboard.overlay_third_color_hex.clone(),
        fourth_color_hex: lighting.keyboard.overlay_fourth_color_hex.clone(),
        auto_color: lighting.keyboard.overlay_auto_color,
    }];
    if !saved.enabled {
        commands.push(LightingHostCommand::ApplyOff {
            device_id: id.to_owned(),
        });
        return commands;
    }
    let mut settings = resolved(lighting, saved, mode);
    let overlay = keyboard_overlay(lighting, saved, Some(info));
    if let Some(effect) = software_effect(saved) {
        if is_animation_effect(effect) {
            match animation {
                AnimationLookup::Found(anim, pinned) => {
                    let frames = match pinned.and_then(|i| anim.frames.get(i)) {
                        Some(frame) => vec![ContinuousAnimFrame {
                            hold_ms: frame.hold_ms.max(100),
                            fade_ms: 0,
                            cells: frame.cells.clone(),
                        }],
                        None => anim.frames.clone(),
                    };
                    commands.push(LightingHostCommand::StartCustomAnimation {
                        name: anim.name.clone(),
                        frames,
                        brightness: settings.brightness.min(100) as u8,
                        music_sync: anim.music_sync,
                        overlay_effect_id: overlay,
                    });
                    return commands;
                }
                AnimationLookup::Pending => return commands,
                AnimationLookup::Missing => {
                    settings.software_effect_id = None;
                    settings.mode = -1;
                }
            }
        } else {
            commands.push(LightingHostCommand::StartSoftwareEffect {
                effect_id: effect.to_owned(),
                settings: Box::new(settings),
                overlay_effect_id: overlay,
            });
            return commands;
        }
    }
    if overlay.is_some() && settings.individual_colors && !settings.led_colors.is_empty() {
        // The static software effect is single-colored; hold the painted frame instead.
        commands.push(LightingHostCommand::StartCustomAnimation {
            name: "static".to_owned(),
            frames: vec![static_frame(lighting, &settings, info.leds.len())],
            brightness: settings.brightness.min(100) as u8,
            music_sync: 0,
            overlay_effect_id: overlay,
        });
    } else if overlay.is_some() {
        commands.push(LightingHostCommand::StartSoftwareEffect {
            effect_id: "static".to_owned(),
            settings: Box::new(settings),
            overlay_effect_id: overlay,
        });
    } else {
        commands.push(LightingHostCommand::ApplyDevice {
            device_id: id.to_owned(),
            settings: Box::new(fit_to_device(info, settings)),
        });
    }
    commands
}

fn static_frame(
    lighting: &LightingSection,
    settings: &DeviceLightingConfig,
    leds: usize,
) -> ContinuousAnimFrame {
    let base = rgb_parse_hex(&settings.color_hex).unwrap_or(Rgb::new(0, 0, 0));
    let mut cells = [base; FRAME_CELL_COUNT];
    if matches!(leds, 3 | 4) {
        let kb = &lighting.keyboard;
        let fallback = [
            &kb.zone1_color_hex,
            &kb.zone2_color_hex,
            &kb.zone3_color_hex,
            &kb.zone4_color_hex,
        ];
        let mut zones = [base; 4];
        for (i, zone) in zones.iter_mut().enumerate().take(leds) {
            let hex = settings.led_colors.get(&(i as i32)).unwrap_or(fallback[i]);
            *zone = rgb_parse_hex(hex).unwrap_or(base);
        }
        ZoneLayout::spread(&zones[..leds], &mut cells, leds);
    } else {
        for (&cell, hex) in &settings.led_colors {
            if let (Some(slot), Some(color)) = (
                usize::try_from(cell).ok().and_then(|c| cells.get_mut(c)),
                rgb_parse_hex(hex),
            ) {
                *slot = color;
            }
        }
    }
    ContinuousAnimFrame {
        hold_ms: 1000,
        fade_ms: 0,
        cells: cells.iter().map(|c| [c.r, c.g, c.b]).collect(),
    }
}

/// The overlay that applies to this keyboard profile. Mode and native hardware effects
/// keep their firmware output; the saved selection returns with the next software effect.
/// Static color keeps the overlay the Lighting editor offers there.
fn keyboard_overlay(
    lighting: &LightingSection,
    saved: &DeviceLightingConfig,
    info: Option<&LightingDeviceInfo>,
) -> Option<String> {
    let overlay = saved_overlay(&lighting.keyboard)?;
    (software_effect(saved).is_some()
        || (!is_follower(saved) && is_static_keyboard(lighting, saved, info)))
    .then_some(overlay)
}

fn keyboard_runs_continuously(
    lighting: &LightingSection,
    saved: &DeviceLightingConfig,
    info: Option<&LightingDeviceInfo>,
) -> bool {
    software_effect(saved).is_some() || keyboard_overlay(lighting, saved, info).is_some()
}

fn is_static_keyboard(
    lighting: &LightingSection,
    saved: &DeviceLightingConfig,
    info: Option<&LightingDeviceInfo>,
) -> bool {
    if saved.mode == -1 {
        return true;
    }
    if let Some(mode) = info.and_then(|i| i.modes.iter().find(|m| m.value == saved.mode)) {
        let key = normalize_hardware_effect_key(&mode.name);
        return matches!(key.as_str(), "static" | "static color" | "direct");
    }
    let tag = lighting.keyboard.effect_tag.trim();
    [
        "static",
        "custom",
        "hw:0",
        "hw:-1",
        "rs:static",
        "rs:custom",
    ]
    .iter()
    .any(|s| tag.eq_ignore_ascii_case(s))
}

// ---- Profiles ----

fn software_effect(profile: &DeviceLightingConfig) -> Option<&str> {
    profile
        .software_effect_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty() && !id.eq_ignore_ascii_case("static"))
}

fn is_animation_effect(id: &str) -> bool {
    let id = id.trim();
    id.eq_ignore_ascii_case(ANIMATION_EFFECT) || id.eq_ignore_ascii_case(LEGACY_ANIMATION_EFFECT)
}

fn profile_is_animation(profile: &DeviceLightingConfig) -> bool {
    software_effect(profile).is_some_and(is_animation_effect)
}

fn keyboard_is_animation(lighting: &LightingSection, devices: &[LightingDeviceInfo]) -> bool {
    profile_is_animation(&profile_for(
        lighting,
        LightingTargetDevice::Keyboard,
        devices,
    ))
}

fn is_follower(profile: &DeviceLightingConfig) -> bool {
    !profile.sync_with_keyboard
        && software_effect(profile).is_none()
        && ModeKeyLighting::is_follow_mode(profile.mode)
}

fn uses_mode_brightness(
    lighting: &LightingSection,
    device: LightingTargetDevice,
    devices: &[LightingDeviceInfo],
) -> bool {
    is_follower(&profile_for(lighting, device, devices))
}

fn shows_mode_palette(
    lighting: &LightingSection,
    device: LightingTargetDevice,
    devices: &[LightingDeviceInfo],
) -> bool {
    let profile = profile_for(lighting, device, devices);
    profile.enabled
        && (is_follower(&profile)
            || (profile.sync_with_keyboard
                && device != LightingTargetDevice::Keyboard
                && uses_mode_brightness(lighting, LightingTargetDevice::Keyboard, devices)))
}

fn effective_brightness(
    lighting: &LightingSection,
    device: LightingTargetDevice,
    devices: &[LightingDeviceInfo],
) -> u8 {
    let profile = profile_for(lighting, device, devices);
    let value = if is_follower(&profile) {
        lighting.mode_brightness
    } else {
        profile.brightness
    };
    value.min(100) as u8
}

fn backlight_timeout(lighting: &LightingSection) -> u16 {
    lighting
        .keyboard
        .backlight_timeout_seconds
        .min(u32::from(u16::MAX)) as u16
}

fn device_info(
    device: LightingTargetDevice,
    devices: &[LightingDeviceInfo],
) -> Option<&LightingDeviceInfo> {
    let id = resolve_target_device_id(device_lighting_key(device), devices)?;
    devices.iter().find(|d| d.id == id)
}

fn profile_for(
    lighting: &LightingSection,
    device: LightingTargetDevice,
    devices: &[LightingDeviceInfo],
) -> DeviceLightingConfig {
    saved_profile(lighting, device, device_info(device, devices), devices).unwrap_or_default()
}

fn keyboard_entry<'a>(
    lighting: &'a mut LightingSection,
    devices: &[LightingDeviceInfo],
) -> &'a mut DeviceLightingConfig {
    device_entry(lighting, LightingTargetDevice::Keyboard, devices)
}

fn device_entry<'a>(
    lighting: &'a mut LightingSection,
    device: LightingTargetDevice,
    devices: &[LightingDeviceInfo],
) -> &'a mut DeviceLightingConfig {
    let key = device_lighting_key(device);
    if !lighting.devices.contains_key(key) {
        let seed = profile_for(lighting, device, devices);
        lighting.devices.insert(key.to_owned(), seed);
    }
    lighting.devices.entry(key.to_owned()).or_default()
}

fn store_device_brightness(
    lighting: &mut LightingSection,
    device: LightingTargetDevice,
    devices: &[LightingDeviceInfo],
    value: u8,
) {
    let value = u32::from(value.min(100));
    device_entry(lighting, device, devices).brightness = value;
    match device {
        LightingTargetDevice::Keyboard => lighting.keyboard.brightness = value,
        LightingTargetDevice::CoverLogo => lighting.cover.brightness = value,
        _ => {}
    }
}

/// Resolves the saved profile for a logical device, including migrated C# layouts.
/// `None` means a legacy selection that this device cannot represent.
fn saved_profile(
    lighting: &LightingSection,
    device: LightingTargetDevice,
    info: Option<&LightingDeviceInfo>,
    devices: &[LightingDeviceInfo],
) -> Option<DeviceLightingConfig> {
    if let Some(saved) = lighting.devices.get(device_lighting_key(device)) {
        return Some(saved.clone());
    }
    let legacy = info.and_then(|i| lighting.devices.get(&i.id));
    match device {
        LightingTargetDevice::Keyboard => legacy_keyboard(&lighting.keyboard, info, legacy),
        LightingTargetDevice::CoverLogo => {
            let per_key = device_info(LightingTargetDevice::Keyboard, devices)
                .is_some_and(LightingDeviceInfo::has_named_keys);
            let cover = &lighting.cover;
            let legacy_editor = !cover.is_default()
                && (!per_key
                    || (cover.sync_with_keyboard
                        && info.is_some_and(|i| {
                            i.id.starts_with("acer-hid-") && i.id.ends_with("-83")
                        })));
            if legacy_editor && (legacy.is_none() || !per_key || cover.sync_with_keyboard) {
                legacy_cover(lighting, info)
            } else {
                Some(legacy.cloned().unwrap_or_default())
            }
        }
        _ => Some(legacy.cloned().unwrap_or_default()),
    }
}

fn legacy_adoptions(
    lighting: &LightingSection,
    devices: &[LightingDeviceInfo],
) -> Vec<(LightingTargetDevice, DeviceLightingConfig)> {
    TARGETS
        .into_iter()
        .filter(|d| !lighting.devices.contains_key(device_lighting_key(*d)))
        .filter_map(|device| {
            let info = device_info(device, devices)?;
            let profile = saved_profile(lighting, device, Some(info), devices)?;
            let migrated = lighting.devices.contains_key(&info.id)
                || match device {
                    LightingTargetDevice::Keyboard => {
                        let tag = lighting.keyboard.effect_tag.trim();
                        (!tag.is_empty() && !is_mode_tag(tag))
                            || !lighting.keyboard.enabled
                            || lighting.keyboard.brightness != 100
                    }
                    LightingTargetDevice::CoverLogo => !lighting.cover.is_default(),
                    _ => false,
                };
            migrated.then_some((device, profile))
        })
        .collect()
}

fn is_mode_tag(tag: &str) -> bool {
    let tag = tag.trim();
    tag.is_empty() || tag.eq_ignore_ascii_case("MODE") || tag.eq_ignore_ascii_case("HW:Mode")
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

fn legacy_dyn_effect(name: &str, zone: bool) -> &'static str {
    let (z, k) = match name {
        "PoliceStrobe" | "GlitchStorm" => ("nitro-siren", "sci-glitch"),
        "FireEmber" => ("nitro-embers", "fire"),
        "MatrixCascade" => ("nitro-forest", "matrix"),
        "CylonScanner" => ("nitro-scanner", "radar"),
        "AuroraDrift" => ("nitro-aurora", "aurora"),
        "Heartbeat" => ("nitro-breathe-wave", "heartbeat"),
        "LightningStorm" => ("nitro-party", "lightning"),
        "Starlight" => ("nitro-stars", "stars"),
        "NeonPulse" => ("nitro-comet", "neon"),
        "PlasmaOrb" => ("nitro-lava", "pat-plasma"),
        "BioHazard" => ("nitro-forest", "sci-dna"),
        "SolarFlare" => ("nitro-embers", "spc-solar"),
        _ => ("nitro-drift", "rainbow"),
    };
    if zone { z } else { k }
}

fn hex_or(value: &str, fallback: &str) -> String {
    rgb_parse_hex(value)
        .map(|c| format!("#{}", rgb_format_hex(c)))
        .unwrap_or_else(|| fallback.to_owned())
}

fn named_mode<'a>(info: &'a LightingDeviceInfo, name: &str) -> Option<&'a LightingModeInfo> {
    info.modes
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case(name))
        .or_else(|| {
            let name = name.to_ascii_lowercase();
            info.modes
                .iter()
                .find(|m| m.name.to_ascii_lowercase().starts_with(&name))
        })
}

fn static_mode(info: Option<&LightingDeviceInfo>) -> Option<i32> {
    let Some(info) = info else {
        return Some(-1);
    };
    if info.modes.iter().any(|m| m.value == -1) {
        return Some(-1);
    }
    named_mode(info, "Static")
        .or_else(|| named_mode(info, "Direct"))
        .map(|m| m.value)
}

fn legacy_keyboard(
    kb: &KeyboardLightingConfig,
    info: Option<&LightingDeviceInfo>,
    legacy: Option<&DeviceLightingConfig>,
) -> Option<DeviceLightingConfig> {
    let tag = kb.effect_tag.trim();
    let per_key = info.is_some_and(LightingDeviceInfo::has_named_keys);
    let zones = info.map_or(0, |i| i.leds.len());
    let zone_keyboard = matches!(zones, 3 | 4);
    let defaults = DeviceLightingConfig::default();
    let mut profile = DeviceLightingConfig {
        enabled: kb.enabled,
        brightness: kb.brightness.min(100),
        speed: kb.speed.min(100),
        color_hex: hex_or(&kb.selected_color_hex, &defaults.color_hex),
        secondary_color_hex: hex_or(&kb.secondary_color_hex, &defaults.secondary_color_hex),
        third_color_hex: hex_or(&kb.third_color_hex, &defaults.third_color_hex),
        fourth_color_hex: hex_or(&kb.fourth_color_hex, &defaults.fourth_color_hex),
        auto_color: kb.auto_color,
        ..defaults
    };
    let software = strip_prefix_ci(tag, "RS:")
        .or_else(|| strip_prefix_ci(tag, "DYN:").map(|n| legacy_dyn_effect(n, zone_keyboard)))
        .or_else(|| {
            (!is_mode_tag(tag)
                && strip_prefix_ci(tag, "HW:").is_none()
                && !tag.eq_ignore_ascii_case("static")
                && !tag.eq_ignore_ascii_case("custom"))
            .then_some(tag)
        });
    if let Some(effect) = software {
        if is_animation_effect(effect) {
            profile.mode = -1;
            profile.software_effect_id = Some(ANIMATION_EFFECT.to_owned());
            return Some(profile);
        }
        if !effect.eq_ignore_ascii_case("static") && !effect.eq_ignore_ascii_case("custom") {
            let fx = EffectRegistry::create(effect)?;
            profile.mode = -1;
            profile.software_effect_id = Some(fx.id().to_owned());
            return Some(profile);
        }
    }
    if per_key && let Some(saved) = legacy {
        let mut saved = saved.clone();
        saved.enabled = kb.enabled;
        saved.brightness = kb.brightness.min(100);
        return Some(saved);
    }
    if is_mode_tag(tag) {
        return Some(profile);
    }
    let hardware = (!per_key)
        .then(|| strip_prefix_ci(tag, "HW:").and_then(|n| n.parse::<i32>().ok()))
        .flatten();
    if let Some(n) = hardware.filter(|&n| n > 0) {
        let info = info?;
        let found = crate::lighting_device_state::zone_hardware_mode_names(n)?
            .iter()
            .find_map(|name| named_mode(info, name))?;
        profile.mode = found.value;
        profile.direction = kb.direction.filter(|d| {
            LightingModeInfo::directions_for_flags(found.direction_flags)
                .iter()
                .any(|&(v, _)| v == *d)
        });
        return Some(profile);
    }
    profile.mode = static_mode(info)?;
    if zone_keyboard {
        let colors = [
            &kb.zone1_color_hex,
            &kb.zone2_color_hex,
            &kb.zone3_color_hex,
            &kb.zone4_color_hex,
        ];
        profile.individual_colors = true;
        for (i, color) in colors.into_iter().take(zones).enumerate() {
            let color = hex_or(color, &profile.color_hex);
            profile.led_colors.insert(i as i32, color);
        }
    } else if per_key
        && software.is_some_and(|e| e.eq_ignore_ascii_case("custom"))
        && let Some(painted) = kb.painted_keys.as_ref().filter(|p| !p.is_empty())
    {
        profile.individual_colors = true;
        profile.color_hex = "#000000".to_owned();
        for (label, color) in painted {
            let cell = KeyMap::find(label).map(|k| k.cell).or_else(|| {
                label
                    .parse::<usize>()
                    .ok()
                    .filter(|&c| c < FRAME_CELL_COUNT)
            });
            if let (Some(cell), Some(rgb)) = (cell, rgb_parse_hex(color)) {
                profile
                    .led_colors
                    .insert(cell as i32, format!("#{}", rgb_format_hex(rgb)));
            }
        }
    }
    Some(profile)
}

fn legacy_cover(
    lighting: &LightingSection,
    info: Option<&LightingDeviceInfo>,
) -> Option<DeviceLightingConfig> {
    let cover = &lighting.cover;
    let defaults = DeviceLightingConfig::default();
    let mut profile = DeviceLightingConfig {
        enabled: cover.enabled && cover.mode != 0,
        brightness: cover.brightness.min(100),
        speed: cover.speed.min(100),
        color_hex: hex_or(&cover.color_hex, &defaults.color_hex),
        ..defaults
    };
    if cover.sync_with_keyboard {
        profile.enabled = true;
        profile.sync_with_keyboard = true;
        profile.mode = crate::lighting_device_state::SECONDARY_MODE_SYNC_WITH_KEYBOARD_VALUE;
        return Some(profile);
    }
    profile.mode = match cover.mode {
        0 | 4 => ModeKeyLighting::FOLLOW_OPERATING_MODE,
        1 => static_mode(info)?,
        2 => named_mode(info?, "Breathing")?.value,
        3 => named_mode(info?, "Neon")?.value,
        _ => return None,
    };
    if profile.enabled && !ModeKeyLighting::is_follow_mode(profile.mode) && profile.brightness == 0
    {
        profile.enabled = false;
    }
    Some(profile)
}

fn rust_effect_tag(profile: &DeviceLightingConfig) -> String {
    if let Some(effect) = software_effect(profile) {
        return effect.to_owned();
    }
    if ModeKeyLighting::is_follow_mode(profile.mode) {
        "MODE".to_owned()
    } else if profile.mode <= 0 {
        "static".to_owned()
    } else {
        format!("hw:{}", profile.mode)
    }
}

// ---- Overlay and animation helpers ----

fn normalize_overlay(raw: &str) -> Option<String> {
    let id = raw.trim();
    if id.is_empty() || id.eq_ignore_ascii_case("none") || id.eq_ignore_ascii_case("off") {
        return None;
    }
    let fx = EffectRegistry::create(id)?;
    fx.works_as_overlay().then(|| fx.id().to_owned())
}

fn saved_overlay(kb: &KeyboardLightingConfig) -> Option<String> {
    kb.overlay_effect_id.as_deref().and_then(normalize_overlay)
}

fn saved_animation_name(kb: &KeyboardLightingConfig) -> Option<String> {
    kb.animation_name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
}

fn same_name(a: &Option<String>, b: &Option<String>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.trim().eq_ignore_ascii_case(b.trim()),
        (None, None) => true,
        _ => false,
    }
}

fn music_index(text: Option<&str>) -> u8 {
    match MusicReaction::parse(text) {
        MusicReaction::None => 0,
        MusicReaction::Beat => 1,
        MusicReaction::Speed => 2,
        MusicReaction::Pulse => 3,
    }
}

fn music_from_index(index: u8) -> MusicReaction {
    match index {
        1 => MusicReaction::Beat,
        2 => MusicReaction::Speed,
        3 => MusicReaction::Pulse,
        _ => MusicReaction::None,
    }
}

fn animation_doc(name: &str, frames: &[ContinuousAnimFrame], music_sync: u8) -> LightingAnimation {
    let frames = frames
        .iter()
        .map(|f| {
            let mut cells = [Rgb::new(0, 0, 0); FRAME_CELL_COUNT];
            for (dst, rgb) in cells.iter_mut().zip(&f.cells) {
                *dst = Rgb::new(rgb[0], rgb[1], rgb[2]);
            }
            AnimationFrame::from_cells(
                &cells,
                f64::from(f.hold_ms) / 1000.0,
                f64::from(f.fade_ms) / 1000.0,
            )
        })
        .collect();
    preysense_lighting::animation_to_doc(&KeyAnimation {
        name: name.to_owned(),
        frames,
        music: music_from_index(music_sync).to_text().map(str::to_owned),
    })
}

fn find_animation(doc: &LightingDocument, name: Option<&str>) -> Option<LoadedAnimation> {
    let playable = |a: &&LightingAnimation| !a.frames.is_empty();
    let saved = match name {
        Some(name) => doc
            .animations
            .iter()
            .filter(playable)
            .find(|a| a.name.trim().eq_ignore_ascii_case(name.trim()))?,
        None => doc.animations.iter().find(playable)?,
    };
    let anim = preysense_lighting::animation_from_doc(saved);
    Some(LoadedAnimation {
        name: anim.name,
        music_sync: music_index(anim.music.as_deref()),
        frames: anim
            .frames
            .iter()
            .map(|f| ContinuousAnimFrame {
                hold_ms: (f.hold * 1000.0).round().clamp(0.0, 60_000.0) as u32,
                fade_ms: (f.fade * 1000.0).round().clamp(0.0, 30_000.0) as u32,
                cells: f.to_cells().iter().map(|c| [c.r, c.g, c.b]).collect(),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::latest_background_worker::CancellationToken;
    use crate::services::lighting_host::{EcBacklightBackend, LightingBackend};
    use crate::views_hw::common::HwViewSurface;
    use preysense_lighting::devices::EcBacklightStatus;
    use preysense_lighting::transports::LightingLedInfo;
    use std::sync::atomic::AtomicUsize;

    fn mode_info(value: i32, name: &str) -> LightingModeInfo {
        LightingModeInfo {
            value,
            name: name.into(),
            supports_speed: true,
            supports_color: true,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 9,
            direction_flags: 0,
            default_direction: 0,
        }
    }

    fn device(id: &str, kind: &str, name: &str, leds: usize) -> LightingDeviceInfo {
        LightingDeviceInfo {
            id: id.into(),
            name: name.into(),
            kind: kind.into(),
            leds: (0..leds)
                .map(|i| LightingLedInfo {
                    index: i as i32,
                    name: format!("Zone {}", i + 1),
                })
                .collect(),
            modes: vec![
                mode_info(ModeKeyLighting::FOLLOW_OPERATING_MODE, "Mode"),
                mode_info(-1, "Custom colors"),
                mode_info(4, "Breathing"),
                mode_info(5, "Neon"),
            ],
            details: String::new(),
        }
    }

    fn devices() -> Vec<LightingDeviceInfo> {
        vec![
            device("kb", "Keyboard", "Keyboard", 4),
            device("logo", "Logo", "Cover Logo", 1),
            device("bar", "LightBar", "Light Bar", 4),
            device("hotkey", "Hotkey", "Mode Key", 1),
        ]
    }

    #[derive(Default)]
    struct Recorder {
        writes: Mutex<Vec<String>>,
        fail: AtomicBool,
        status_reads: AtomicUsize,
        discover_calls: AtomicUsize,
        discover_empty_remaining: AtomicUsize,
        ec_keyboard_only: AtomicBool,
    }

    impl LightingBackend for Recorder {
        fn execute(
            &self,
            command: &LightingHostCommand,
            _: &CancellationToken,
        ) -> Result<Option<u8>, String> {
            let entry = match command {
                LightingHostCommand::ApplyDevice {
                    device_id,
                    settings,
                } => format!("{device_id}:{}", settings.brightness),
                LightingHostCommand::ApplyOff { device_id } => format!("{device_id}:off"),
                LightingHostCommand::ReassertResume => "reassert".into(),
                _ => return Ok(None),
            };
            self.writes.lock().unwrap().push(entry);
            if self.fail.load(Ordering::Acquire)
                && matches!(command, LightingHostCommand::ApplyDevice { .. })
            {
                return Err("write failed".into());
            }
            Ok(None)
        }

        fn discover_devices(
            &self,
            _: &CancellationToken,
        ) -> Result<Vec<LightingDeviceInfo>, String> {
            self.discover_calls.fetch_add(1, Ordering::AcqRel);
            let remaining = self.discover_empty_remaining.load(Ordering::Acquire);
            if remaining > 0 {
                self.discover_empty_remaining
                    .store(remaining - 1, Ordering::Release);
                return Ok(Vec::new());
            }
            if self.ec_keyboard_only.load(Ordering::Acquire) {
                let mut kb = device("acer-ec-keyboard", "Keyboard", "Keyboard (4 zones)", 4);
                kb.modes = preysense_lighting::transports::build_ec_modes(true, 4);
                return Ok(vec![kb]);
            }
            Ok(devices())
        }
    }

    impl EcBacklightBackend for Recorder {
        fn try_set(&self, brightness: u8, _: u16) -> bool {
            self.writes
                .lock()
                .unwrap()
                .push(format!("timeout:{brightness}"));
            // The PHN16-71 report has RGB over WMI but no EC HID timeout report.
            !self.ec_keyboard_only.load(Ordering::Acquire)
        }
        fn try_get(&self) -> Option<EcBacklightStatus> {
            self.status_reads.fetch_add(1, Ordering::AcqRel);
            None
        }
    }

    struct Fixture {
        core: AppRuntimeCore,
        rec: Arc<Recorder>,
        dir: PathBuf,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "preysense_lighting_restore_{tag}_{}_{}",
                std::process::id(),
                now_ns()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let mut core = AppRuntimeCore::open(&AppHostOptions {
                start_minimized: true,
                simulate: Some(SimulatorScenario::Phn16s71),
                config_path: dir.join("preysense.json"),
                log_dir: Some(dir.clone()),
            })
            .unwrap();
            let rec = Arc::new(Recorder::default());
            core.lighting_host = Some(LightingHost::with_backlight_backend(
                rec.clone(),
                rec.clone(),
            ));
            Self { core, rec, dir }
        }

        fn edit(&self, f: impl FnOnce(&mut LightingSection)) {
            self.core.store.update(|cfg| f(&mut cfg.lighting)).unwrap();
        }

        fn lighting(&self) -> LightingSection {
            self.core.store.read(|cfg| cfg.lighting.clone())
        }

        /// Waits until every command submitted so far has run. The status readback
        /// sorts last in a batch, so it completes after earlier queued writes.
        fn settle(&self) -> Vec<String> {
            let host = self.core.lighting_host.as_ref().unwrap();
            let target = self.rec.status_reads.load(Ordering::Acquire) + 1;
            assert!(host.submit(LightingHostCommand::RefreshBacklightStatus));
            let deadline = Instant::now() + Duration::from_secs(5);
            while self.rec.status_reads.load(Ordering::Acquire) < target
                || host.restore_work_pending()
            {
                assert!(Instant::now() < deadline, "lighting host did not drain");
                std::thread::sleep(Duration::from_millis(5));
            }
            std::mem::take(&mut *self.rec.writes.lock().unwrap())
        }

        fn wait_for(&mut self, now: Instant, done: impl Fn(&AppRuntimeCore) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !done(&self.core) {
                assert!(Instant::now() < deadline, "lighting restore did not settle");
                std::thread::sleep(Duration::from_millis(5));
                self.core.poll_lighting_restore(now);
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.core.shutdown();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn applied(commands: &[LightingHostCommand], id: &str) -> Option<DeviceLightingConfig> {
        commands.iter().find_map(|c| match c {
            LightingHostCommand::ApplyDevice {
                device_id,
                settings,
            } if device_id == id => Some((**settings).clone()),
            _ => None,
        })
    }

    fn frame(r: u8) -> AnimationCommitFrame {
        AnimationCommitFrame {
            hold_ms: 250,
            fade_ms: 80,
            cells: vec![[r, 0, 0]; FRAME_CELL_COUNT],
        }
    }

    #[test]
    fn startup_waits_for_discovery_and_restores_every_device_once() {
        let mut f = Fixture::new("startup");
        f.edit(|l| {
            l.mode_brightness = 40;
            l.devices.insert(
                "light_bar".into(),
                DeviceLightingConfig {
                    mode: 4,
                    brightness: 70,
                    ..Default::default()
                },
            );
        });
        let t0 = Instant::now();
        f.core.begin_startup_lighting_restore(t0);
        assert!(matches!(
            f.core.lighting_restore.phase,
            Phase::Discovering { .. }
        ));
        f.wait_for(t0, |c| c.lighting_restore.restored_once);
        let writes = f.settle();
        for expected in ["kb:40", "logo:40", "bar:70", "hotkey:40"] {
            assert!(writes.iter().any(|w| w == expected), "{writes:?}");
        }
        assert_eq!(writes.last().map(String::as_str), Some("timeout:40"));
        assert_eq!(f.core.mode_lighting_restore_at, None);
        f.core.begin_startup_lighting_restore(t0);
        f.core.poll_lighting_restore(t0);
        assert!(f.settle().is_empty());
    }

    #[test]
    fn simulator_without_host_never_restores() {
        let mut f = Fixture::new("sim");
        f.core.lighting_host = None;
        let now = Instant::now();
        f.core.begin_startup_lighting_restore(now);
        f.core.begin_resume_lighting_restore(now);
        assert!(f.core.lighting_host.is_none());
        assert_eq!(f.core.lighting_restore_deadline(now), None);
    }

    #[test]
    fn resume_confirms_twice_and_stops_on_user_edit() {
        let mut f = Fixture::new("resume");
        let t0 = Instant::now();
        f.core.begin_resume_lighting_restore(t0);
        f.wait_for(t0, |c| {
            matches!(c.lighting_restore.phase, Phase::Recovering { .. })
        });
        let writes = f.settle();
        assert_eq!(writes.first().map(String::as_str), Some("reassert"));
        assert!(writes.iter().any(|w| w == "logo:100"));

        let t1 = t0 + RESUME_DELAYS[0];
        f.core.poll_lighting_restore(t1);
        assert!(f.settle().iter().any(|w| w == "kb:100"));
        let t2 = t1 + RESUME_DELAYS[1];
        f.core.poll_lighting_restore(t2);
        assert!(f.settle().iter().any(|w| w == "kb:100"));
        f.core.poll_lighting_restore(t2 + RESUME_DELAYS[2]);
        assert!(matches!(f.core.lighting_restore.phase, Phase::Idle));
        assert!(f.settle().is_empty());

        f.core.begin_resume_lighting_restore(t0);
        let _ = f.settle();
        f.edit(|l| l.mode_brightness = 50);
        f.core.poll_lighting_restore(t1);
        assert!(matches!(f.core.lighting_restore.phase, Phase::Idle));
        assert!(f.settle().is_empty());
    }

    #[test]
    fn edits_wait_for_discovery_and_supersede_a_pending_resume() {
        let mut f = Fixture::new("deferred");
        f.core
            .set_saved_lighting_brightness(LightingTargetDevice::CoverLogo, 45);
        assert!(!f.core.lighting_restore.deferred.is_empty());
        f.wait_for(Instant::now(), |c| c.lighting_restore.deferred.is_empty());
        assert!(f.settle().iter().any(|w| w == "logo:45"));

        f.core.cancel_lighting_restore();
        f.edit(|l| l.mode_brightness = 20);
        f.core.begin_resume_lighting_restore(Instant::now());
        assert!(matches!(f.core.lighting_restore.phase, Phase::Idle));
        assert!(f.settle().is_empty());
    }

    #[test]
    fn resume_retries_failures_and_suspend_cancels() {
        let mut f = Fixture::new("retry");
        f.rec.fail.store(true, Ordering::Release);
        let mut now = Instant::now();
        f.core.begin_resume_lighting_restore(now);
        f.wait_for(now, |c| {
            matches!(c.lighting_restore.phase, Phase::Recovering { .. })
        });
        let _ = f.settle();
        for attempt in 1..=RESUME_DELAYS.len() {
            now = f.core.lighting_restore_deadline(now).unwrap();
            f.core.poll_lighting_restore(now);
            assert!(matches!(
                f.core.lighting_restore.phase,
                Phase::Recovering { attempt: a, .. } if a == attempt
            ));
            assert!(f.settle().iter().any(|w| w == "kb:100"));
        }
        now = f.core.lighting_restore_deadline(now).unwrap();
        f.core.poll_lighting_restore(now);
        assert!(matches!(f.core.lighting_restore.phase, Phase::Idle));

        f.core.begin_resume_lighting_restore(now);
        f.core.cancel_lighting_restore();
        assert_eq!(f.core.lighting_restore_deadline(now), None);
    }

    #[test]
    fn custom_animation_selection_persists_and_replays() {
        let mut f = Fixture::new("anim");
        f.core
            .commit_saved_animation("Pulse".into(), vec![frame(10), frame(200)], true);
        let saved = f.lighting();
        assert_eq!(saved.keyboard.animation_name.as_deref(), Some("Pulse"));
        assert_eq!(
            saved.devices["keyboard"].software_effect_id.as_deref(),
            Some(ANIMATION_EFFECT)
        );

        f.wait_for(Instant::now(), |c| c.lighting_restore.deferred.is_empty());
        // A fresh process reloads the selection from lighting.json.
        f.core.lighting_restore.animation = AnimationCache::Empty;
        f.core
            .apply_saved_lighting_device(LightingTargetDevice::Keyboard);
        assert!(f.core.lighting_restore.replay_after_load);
        f.wait_for(Instant::now(), |c| !c.lighting_restore.replay_after_load);
        let lighting = f.lighting();
        let profile = profile_for(&lighting, LightingTargetDevice::Keyboard, &[]);
        let commands = plan_keyboard(
            &lighting,
            &devices()[0],
            &profile,
            1,
            f.core.cached_animation(&lighting),
        );
        match commands.last() {
            Some(LightingHostCommand::StartCustomAnimation { name, frames, .. }) => {
                assert_eq!(name, "Pulse");
                assert_eq!(frames.len(), 2);
                assert_eq!(frames[1].hold_ms, 250);
            }
            other => panic!("expected replay, got {other:?}"),
        }

        f.core
            .commit_saved_animation("Pulse".into(), Vec::new(), false);
        let stopped = f.lighting();
        assert_eq!(stopped.devices["keyboard"].software_effect_id, None);
        assert_eq!(stopped.keyboard.animation_name, None);
    }

    #[test]
    fn paused_animation_edit_keeps_selection_and_pins_a_frame() {
        let mut f = Fixture::new("paused");
        f.edit(|l| {
            l.devices.insert(
                "keyboard".into(),
                DeviceLightingConfig {
                    mode: -1,
                    software_effect_id: Some("rainbow".into()),
                    ..Default::default()
                },
            );
        });
        f.core
            .commit_saved_animation("Draft".into(), vec![frame(1), frame(2)], false);
        let lighting = f.lighting();
        let profile = &lighting.devices["keyboard"];
        assert_eq!(
            profile.software_effect_id.as_deref(),
            Some(ANIMATION_EFFECT)
        );
        assert_eq!(lighting.keyboard.animation_name.as_deref(), Some("Draft"));
        let commands = plan_keyboard(
            &lighting,
            &devices()[0],
            profile,
            1,
            f.core.cached_animation(&lighting),
        );
        assert!(matches!(
            commands.last(),
            Some(LightingHostCommand::StartCustomAnimation { frames, .. }) if frames.len() == 1
        ));
        f.core.begin_resume_lighting_restore(Instant::now());
        assert!(matches!(
            f.core.cached_animation(&lighting),
            AnimationLookup::Found(_, None)
        ));
    }

    #[test]
    fn overlay_persists_and_follows_software_effects() {
        let mut f = Fixture::new("overlay");
        f.core.set_saved_typing_overlay("nitro-type-flash");
        let mut lighting = f.lighting();
        assert_eq!(
            lighting.keyboard.overlay_effect_id.as_deref(),
            Some("nitro-type-flash")
        );
        let effect = DeviceLightingConfig {
            mode: -1,
            software_effect_id: Some("rainbow".into()),
            ..Default::default()
        };
        let kb = &devices()[0];
        let commands = plan_keyboard(&lighting, kb, &effect, 1, AnimationLookup::Missing);
        assert!(matches!(
            commands.last(),
            Some(LightingHostCommand::StartSoftwareEffect { overlay_effect_id: Some(id), .. })
                if id == "nitro-type-flash"
        ));
        let native = DeviceLightingConfig {
            mode: 4,
            ..Default::default()
        };
        lighting.keyboard.effect_tag = "hw:4".into();
        let commands = plan_keyboard(&lighting, kb, &native, 1, AnimationLookup::Missing);
        assert!(applied(&commands, "kb").is_some());

        let painted = DeviceLightingConfig {
            mode: -1,
            individual_colors: true,
            led_colors: [(0, "#FF0000".to_owned())].into(),
            ..Default::default()
        };
        let commands = plan_keyboard(&lighting, kb, &painted, 1, AnimationLookup::Missing);
        assert!(matches!(
            commands.last(),
            Some(LightingHostCommand::StartCustomAnimation { frames, overlay_effect_id: Some(_), .. })
                if frames[0].cells.contains(&[255, 0, 0])
        ));

        f.core.set_saved_typing_overlay("none");
        assert_eq!(f.lighting().keyboard.overlay_effect_id, None);
    }

    #[test]
    fn mode_brightness_is_shared_and_keeps_device_values() {
        let mut f = Fixture::new("mode");
        f.edit(|l| {
            l.devices.insert(
                "light_bar".into(),
                DeviceLightingConfig {
                    mode: 4,
                    brightness: 80,
                    ..Default::default()
                },
            );
        });
        let t0 = Instant::now();
        f.core.begin_startup_lighting_restore(t0);
        f.wait_for(t0, |c| c.lighting_restore.restored_once);
        let _ = f.settle();

        f.core
            .set_saved_lighting_brightness(LightingTargetDevice::Keyboard, 60);
        let l = f.lighting();
        assert_eq!(l.mode_brightness, 60);
        assert_eq!(l.keyboard.brightness, 100);
        let writes = f.settle();
        assert!(writes.iter().any(|w| w == "kb:60"));
        assert!(writes.iter().any(|w| w == "logo:60"));
        assert!(!writes.iter().any(|w| w.starts_with("bar:")));

        f.core
            .set_saved_lighting_brightness(LightingTargetDevice::LightBar, 30);
        let l = f.lighting();
        assert_eq!(l.mode_brightness, 60);
        assert_eq!(l.devices["light_bar"].brightness, 30);
        let _ = f.settle();

        f.core.step_fn_keyboard_brightness(-1);
        assert_eq!(f.lighting().mode_brightness, 50);
        f.core
            .step_saved_lighting_brightness(LightingBrightnessTarget::CoverLogo, -1, false);
        assert_eq!(f.lighting().mode_brightness, 40);
        assert_eq!(f.core.effective_keyboard_brightness(), 40);
    }

    #[test]
    fn fn_brightness_down_keeps_a_disabled_static_keyboard_off() {
        let mut f = Fixture::new("fn_disabled_static");
        f.edit(|l| {
            l.keyboard.enabled = false;
            l.keyboard.effect_tag = "static".into();
        });
        let now = Instant::now();
        f.core.begin_startup_lighting_restore(now);
        f.wait_for(now, |c| c.lighting_restore.restored_once);
        let _ = f.settle();

        let before = f.lighting();
        f.core.step_fn_keyboard_brightness(-1);
        assert!(!f.lighting().keyboard.enabled);
        assert_eq!(f.lighting(), before);
        assert!(f.settle().is_empty());

        f.core.step_fn_keyboard_brightness(1);
        assert!(f.lighting().keyboard.enabled);
        assert!(f.settle().iter().any(|w| w == "kb:100"));
    }

    #[test]
    fn fn_brightness_up_reenables_a_disabled_mode_keyboard_at_maximum() {
        let mut f = Fixture::new("fn_disabled_mode");
        f.edit(|l| {
            l.keyboard.enabled = false;
            l.devices.insert(
                "keyboard".into(),
                DeviceLightingConfig {
                    enabled: false,
                    brightness: 60,
                    ..Default::default()
                },
            );
        });
        let now = Instant::now();
        f.core.begin_startup_lighting_restore(now);
        f.wait_for(now, |c| c.lighting_restore.restored_once);
        let _ = f.settle();

        f.core.step_fn_keyboard_brightness(1);
        let lighting = f.lighting();
        assert!(lighting.keyboard.enabled && lighting.devices["keyboard"].enabled);
        assert_eq!(lighting.devices["keyboard"].brightness, 60);
        assert_eq!(lighting.mode_brightness, 100);
        assert!(f.settle().iter().any(|w| w == "kb:100"));
        f.core.step_fn_keyboard_brightness(1);
        assert!(f.settle().is_empty());
    }

    #[test]
    fn fn_brightness_steps_persist_and_write_hardware_for_static_and_migrated_keyboard() {
        // Regression test for issue #200: Fn+F11 / Fn+F12 on non-mode-follow keyboards
        // previously updated preysense.json and the slider without writing hardware.
        let mut f = Fixture::new("fn_static");
        f.edit(|l| {
            l.keyboard.effect_tag = "static".into();
            l.keyboard.brightness = 100;
            l.keyboard.enabled = true;
            l.devices.insert(
                "keyboard".into(),
                DeviceLightingConfig {
                    mode: -1,
                    brightness: 100,
                    enabled: true,
                    ..Default::default()
                },
            );
        });
        let t0 = Instant::now();
        f.core.begin_startup_lighting_restore(t0);
        f.wait_for(t0, |c| c.lighting_restore.restored_once);
        let _ = f.settle();

        f.core.step_fn_keyboard_brightness(-1);
        assert_eq!(f.lighting().devices["keyboard"].brightness, 75);
        assert!(f.lighting().devices["keyboard"].enabled);
        let writes = f.settle();
        assert!(
            writes.iter().any(|w| w == "kb:75"),
            "expected hardware write kb:75, got {writes:?}"
        );

        for expected in [50u32, 25, 0] {
            f.core.step_fn_keyboard_brightness(-1);
            assert_eq!(f.lighting().devices["keyboard"].brightness, expected);
        }
        assert!(!f.lighting().devices["keyboard"].enabled);
        let off_writes = f.settle();
        assert!(
            off_writes.iter().any(|w| w == "kb:off"),
            "expected hardware off write at 0%, got {off_writes:?}"
        );

        f.core.step_fn_keyboard_brightness(1);
        assert_eq!(f.lighting().devices["keyboard"].brightness, 25);
        assert!(f.lighting().devices["keyboard"].enabled);
        let on_writes = f.settle();
        assert!(
            on_writes.iter().any(|w| w == "kb:25"),
            "expected hardware write kb:25 when re-enabling, got {on_writes:?}"
        );

        // Pre-adoption migrated v4->v5 config (no `devices["keyboard"]` entry yet)
        // must preserve its `static` mode instead of defaulting to follow-mode (-2).
        f.edit(|l| {
            l.devices.remove("keyboard");
            l.keyboard.effect_tag = "static".into();
            l.keyboard.brightness = 100;
            l.keyboard.enabled = true;
        });
        let _ = f.settle();
        f.core.step_fn_keyboard_brightness(-1);
        let migrated = &f.lighting().devices["keyboard"];
        assert_eq!(migrated.mode, -1);
        assert_eq!(migrated.brightness, 75);
        let migrated_writes = f.settle();
        assert!(
            migrated_writes.iter().any(|w| w == "kb:75"),
            "expected hardware write kb:75 after migration, got {migrated_writes:?}"
        );
        f.core.step_fn_keyboard_brightness(1);
        assert_eq!(f.lighting().devices["keyboard"].brightness, 100);
        assert!(f.settle().iter().any(|w| w == "kb:100"));
    }

    #[test]
    fn restore_plan_orders_synced_devices_and_skips_unsupported_modes() {
        let mut lighting = LightingSection::default();
        lighting.devices.insert(
            "keyboard".into(),
            DeviceLightingConfig {
                mode: -1,
                software_effect_id: Some("rainbow".into()),
                ..Default::default()
            },
        );
        lighting.devices.insert(
            "cover".into(),
            DeviceLightingConfig {
                mode: -3,
                sync_with_keyboard: true,
                ..Default::default()
            },
        );
        lighting.devices.insert(
            "light_bar".into(),
            DeviceLightingConfig {
                mode: 99,
                ..Default::default()
            },
        );
        let plan = plan_restore(
            &lighting,
            &devices(),
            1,
            RestoreScope::All,
            AnimationLookup::Missing,
        );
        assert!(plan.continuous);
        assert!(applied(&plan.commands, "bar").is_none());
        let cover = plan
            .commands
            .iter()
            .position(|c| matches!(c, LightingHostCommand::ApplyDevice { device_id, .. } if device_id == "logo"))
            .unwrap();
        let start = plan.commands.iter().position(is_continuous_start).unwrap();
        assert!(cover < start);
        let synced = applied(&plan.commands, "logo").unwrap();
        assert!(synced.sync_with_keyboard);
        assert_eq!(synced.mode, 5);
        assert!(
            !plan
                .commands
                .iter()
                .any(|c| matches!(c, LightingHostCommand::SetBacklightTimeout { .. }))
        );
    }

    #[test]
    fn migrated_profiles_are_adopted() {
        let mut lighting = LightingSection::default();
        lighting.keyboard.effect_tag = "HW:1".into();
        lighting.keyboard.brightness = 55;
        lighting.devices.insert(
            "bar".into(),
            DeviceLightingConfig {
                mode: 5,
                ..Default::default()
            },
        );
        let adopted = legacy_adoptions(&lighting, &devices());
        let kb = &adopted
            .iter()
            .find(|(d, _)| *d == LightingTargetDevice::Keyboard)
            .unwrap()
            .1;
        assert_eq!((kb.mode, kb.brightness), (4, 55));
        assert!(
            adopted
                .iter()
                .any(|(d, p)| *d == LightingTargetDevice::LightBar && p.mode == 5)
        );

        lighting.keyboard.effect_tag = "RS:animation".into();
        assert!(keyboard_is_animation(&lighting, &devices()));
        lighting.keyboard.effect_tag = "DYN:FireEmber".into();
        let p = profile_for(&lighting, LightingTargetDevice::Keyboard, &devices());
        assert_eq!(p.software_effect_id.as_deref(), Some("nitro-embers"));
        assert!(legacy_adoptions(&LightingSection::default(), &devices()).is_empty());
    }

    #[test]
    fn view_hydration_restores_selection_without_edits() {
        let mut view = KeyboardLightingView::new(0, false);
        let overlay = view.typing_overlay_choices()[1].0.clone();
        let entry = |name: &str, r: u8| AnimationDocumentEntry {
            name: name.into(),
            frames: vec![crate::lighting_editor_state::AnimationFrameState {
                hold_ms: 100,
                fade_ms: 0,
                cells: vec![[r, 0, 0]; FRAME_CELL_COUNT],
            }],
            music_sync_index: 0,
            typing_overlay_index: 0,
        };
        let mut entries = vec![entry("One", 1), entry("Two", 2)];
        let doc = LightingDocument {
            animations: vec![LightingAnimation {
                name: "Two".into(),
                frames: Vec::new(),
                music: Some("pulse".into()),
            }],
            ..Default::default()
        };
        restore_animation_entries(&doc, &mut entries);
        view.set_animation_documents(entries);
        let mut lighting = LightingSection {
            mode_brightness: 35,
            ..Default::default()
        };
        lighting.keyboard.overlay_effect_id = Some(overlay);
        lighting.keyboard.animation_name = Some("Two".into());
        hydrate_view(&mut view, &lighting, &[]);
        assert_eq!(view.selected_typing_overlay_index, 1);
        assert_eq!(view.active_animation_name(), "Two");
        assert_eq!(view.anim_music_sync_index, 3);
        assert_eq!(view.keyboard_brightness_internal, 35);
        assert!(view.drain_actions().is_empty());
    }

    #[test]
    fn legacy_hw_tags_map_to_acer_hid_shifting_meteor_and_twinkling_modes() {
        let mode = |value, name: &str| LightingModeInfo {
            value,
            name: name.into(),
            supports_speed: true,
            supports_color: true,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 9,
            direction_flags: if matches!(value, 7 | 8) { 0x06 } else { 0 },
            default_direction: 0,
        };
        let kb_info = LightingDeviceInfo {
            id: "acer-hid-kb-21".into(),
            name: "Keyboard".into(),
            kind: "Keyboard".into(),
            details: String::new(),
            leds: (0..4)
                .map(|index| preysense_lighting::transports::LightingLedInfo {
                    index,
                    name: format!("Zone {}", index + 1),
                })
                .collect(),
            modes: vec![
                mode(-2, "Mode"),
                mode(-1, "Custom colors"),
                mode(2, "Static"),
                mode(4, "Breathing"),
                mode(5, "Neon"),
                mode(7, "Wave"),
                mode(8, "Shifting"),
                mode(9, "Zoom"),
                mode(10, "Meteor"),
                mode(11, "Twinkling"),
            ],
        };
        for (tag, expected_mode) in [
            ("HW:1", 4),
            ("HW:2", 5),
            ("HW:3", 7),
            ("HW:4", 8),
            ("HW:5", 9),
            ("HW:6", 10),
            ("HW:7", 11),
        ] {
            let kb = KeyboardLightingConfig {
                enabled: true,
                effect_tag: tag.into(),
                ..Default::default()
            };
            let resolved = legacy_keyboard(&kb, Some(&kb_info), None)
                .unwrap_or_else(|| panic!("{tag} must resolve on Acer HID"));
            assert_eq!(resolved.mode, expected_mode, "{tag} -> {expected_mode}");
        }
    }

    #[test]
    fn settled_mode_repaint_respects_keyboard_transport_and_effect_ownership() {
        let mut lighting = LightingSection::default();
        let mut profile = DeviceLightingConfig {
            mode: -1,
            individual_colors: true,
            led_colors: (0..4).map(|i| (i, format!("#11223{i}"))).collect(),
            ..Default::default()
        };
        let plan = |lighting: &LightingSection, id: &str, count, scope| {
            plan_restore(
                lighting,
                &[device(id, "Keyboard", "Keyboard", count)],
                1,
                scope,
                AnimationLookup::Missing,
            )
            .commands
        };
        let ec = "acer-ec-keyboard";
        let settled = RestoreScope::ModeSettled;
        lighting.devices.insert("keyboard".into(), profile.clone());
        let commands = plan(&lighting, ec, 4, settled);
        assert_eq!(
            applied(&commands, ec).unwrap().led_colors,
            profile.led_colors
        );
        assert!(plan(&lighting, ec, 4, RestoreScope::ModePalette).is_empty());
        assert!(plan(&lighting, ec, 4, RestoreScope::ModeTransition).is_empty());
        assert!(plan(&lighting, ec, 3, settled).is_empty());
        assert!(plan(&lighting, "enek-keyboard", 4, settled).is_empty());
        profile.software_effect_id = Some("rainbow".into());
        lighting.devices.insert("keyboard".into(), profile);
        assert!(plan(&lighting, ec, 4, settled).is_empty());
    }

    #[test]
    fn startup_retries_only_failed_rgb_writes_without_a_mode_change() {
        for (failed, edited) in [(true, false), (false, false), (true, true)] {
            let mut f = Fixture::new("startup_ec_retry");
            f.rec.ec_keyboard_only.store(true, Ordering::Release);
            f.rec.fail.store(failed, Ordering::Release);
            let now = Instant::now();
            f.core.begin_startup_lighting_restore(now);
            f.wait_for(now, |c| c.lighting_restore.restored_once);
            assert!(f.settle().iter().any(|w| w == "acer-ec-keyboard:100"));
            f.core
                .sync_startup_mode_lighting(Some(f.core.state.active_mode), false, now);
            if edited {
                f.core.note_user_lighting_edit();
            }
            f.core.poll_lighting_animation_tick(now);
            f.core
                .poll_lighting_restore(now + ModeKeyLighting::EC_MODE_TRANSITION_DELAY);
            let writes = f.settle();
            assert_eq!(
                writes.iter().any(|w| w == "acer-ec-keyboard:100"),
                failed && !edited,
                "failed={failed}, edited={edited}, writes={writes:?}"
            );
            f.core.poll_lighting_restore(now + DISCOVERY_LIMIT);
            assert!(f.settle().is_empty());
        }
    }

    #[test]
    fn startup_repaints_four_zone_hardware_after_mode_write_in_either_order() {
        for session_first in [false, true] {
            let mut f = Fixture::new("startup_ec");
            f.rec.ec_keyboard_only.store(true, Ordering::Release);
            f.edit(|l| {
                l.devices.insert(
                    "keyboard".into(),
                    DeviceLightingConfig {
                        mode: if session_first { -1 } else { 3 },
                        brightness: 75,
                        ..Default::default()
                    },
                );
            });
            let now = Instant::now();
            let mode = f.core.state.active_mode;
            f.core.begin_startup_lighting_restore(now);
            if session_first {
                f.core.sync_startup_mode_lighting(Some(mode), true, now);
            }
            f.wait_for(now, |c| c.lighting_restore.restored_once);
            assert!(f.settle().iter().any(|w| w == "acer-ec-keyboard:75"));
            if !session_first {
                f.core.sync_startup_mode_lighting(Some(mode), true, now);
            }
            let due = now + ModeKeyLighting::EC_MODE_TRANSITION_DELAY;
            f.core
                .poll_mode_lighting_restore(due - Duration::from_millis(1));
            assert!(f.settle().is_empty());
            f.core.poll_mode_lighting_restore(due);
            let writes = f.settle();
            assert_eq!(
                writes
                    .iter()
                    .filter(|w| *w == "acer-ec-keyboard:75")
                    .count(),
                1,
                "session_first={session_first}, writes={writes:?}"
            );
            f.core
                .poll_mode_lighting_restore(due + Duration::from_secs(1));
            assert!(f.settle().is_empty());
        }
    }

    #[test]
    fn startup_session_restore_reschedules_mode_key_repaint_after_ec_write() {
        let mut f = Fixture::new("startup_mode_race");
        f.core.state.active_mode = PowerMode::Turbo;
        let t0 = Instant::now();
        f.core.begin_startup_lighting_restore(t0);
        f.wait_for(t0, |c| c.lighting_restore.restored_once);
        let _ = f.settle();

        // Simulate startup repaint already having fired before slow WMI session restore returned.
        f.core.mode_lighting_restore_at = None;
        f.core.lighting_restore.startup_repaint = None;
        assert_eq!(f.core.mode_lighting_seen, Some(PowerMode::Turbo));

        // Even when WMI rewrote the SAME mode byte as config (e.g. cold boot Balanced -> Turbo),
        // the EC transition flash requires a fresh repaint after EC_MODE_TRANSITION_DELAY.
        let t_restore = t0 + Duration::from_secs(3);
        f.core
            .sync_startup_mode_lighting(Some(PowerMode::Turbo), true, t_restore);
        let expected_at = t_restore + ModeKeyLighting::EC_MODE_TRANSITION_DELAY;
        assert_eq!(f.core.mode_lighting_restore_at, Some(expected_at));
        assert!(f.core.lighting_restore.startup_repaint.is_some());

        f.core.poll_mode_lighting_restore(expected_at);
        let writes = f.settle();
        assert!(
            writes.iter().any(|w| w.starts_with("hotkey:")),
            "expected Turbo/Mode key repaint after delayed WMI mode write, got {writes:?}"
        );

        // If WMI changed the active mode relative to what discovery saw, repaint immediately
        // AND schedule the post-flash repaint.
        f.core.state.active_mode = PowerMode::Performance;
        let t_change = expected_at + Duration::from_secs(1);
        f.core
            .sync_startup_mode_lighting(Some(PowerMode::Performance), true, t_change);
        let writes = f.settle();
        assert!(
            writes.iter().any(|w| w.starts_with("hotkey:")),
            "expected immediate Turbo/Mode key repaint on mode change, got {writes:?}"
        );
        assert_eq!(
            f.core.mode_lighting_restore_at,
            Some(t_change + ModeKeyLighting::EC_MODE_TRANSITION_DELAY)
        );

        // A user lighting edit after startup prevents session restore from overwriting it.
        f.core.mode_lighting_restore_at = None;
        f.core.lighting_restore.startup_repaint = None;
        f.core.note_user_lighting_edit();
        f.core.sync_startup_mode_lighting(
            Some(PowerMode::Balanced),
            true,
            t_change + Duration::from_secs(1),
        );
        assert_eq!(f.core.mode_lighting_restore_at, None);
    }

    #[test]
    fn startup_session_restore_before_discovery_records_seen_mode() {
        let mut f = Fixture::new("startup_mode_first");
        f.core.state.active_mode = PowerMode::Turbo;
        f.core
            .sync_startup_mode_lighting(Some(PowerMode::Turbo), true, Instant::now());
        assert_eq!(f.core.mode_lighting_seen, Some(PowerMode::Turbo));
        assert_eq!(f.core.mode_lighting_restore_at, None);
    }

    #[test]
    fn empty_initial_discovery_retries_until_devices_appear_and_gives_up_at_limit() {
        let mut f = Fixture::new("empty_retry");
        f.rec.discover_empty_remaining.store(1, Ordering::Release);
        let t0 = Instant::now();
        f.core.begin_startup_lighting_restore(t0);
        let wait_discover = |rec: &Recorder, target: usize| {
            let deadline = Instant::now() + Duration::from_secs(3);
            while rec.discover_calls.load(Ordering::Acquire) < target {
                assert!(Instant::now() < deadline, "discovery did not run");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait_discover(&f.rec, 1);
        let _ = f.settle();
        f.core.poll_lighting_restore(t0 + Duration::from_millis(100));
        assert!(
            matches!(f.core.lighting_restore.phase, Phase::Discovering { .. }),
            "empty discovery before DISCOVERY_LIMIT must keep retrying"
        );
        assert!(!f.core.lighting_restore.restored_once);

        let t1 = t0 + DISCOVERY_RETRY;
        f.core.poll_lighting_restore(t1);
        wait_discover(&f.rec, 2);
        f.wait_for(t1, |c| c.lighting_restore.restored_once);
        let writes = f.settle();
        assert!(writes.iter().any(|w| w == "kb:100"), "{writes:?}");

        let mut g = Fixture::new("empty_limit");
        g.rec.discover_empty_remaining.store(100, Ordering::Release);
        let g0 = Instant::now();
        g.core.begin_startup_lighting_restore(g0);
        wait_discover(&g.rec, 1);
        let _ = g.settle();
        g.core.poll_lighting_restore(g0 + Duration::from_millis(100));
        assert!(matches!(
            g.core.lighting_restore.phase,
            Phase::Discovering { .. }
        ));
        g.core.poll_lighting_restore(g0 + DISCOVERY_LIMIT);
        assert!(matches!(g.core.lighting_restore.phase, Phase::Idle));
        assert!(!g.core.lighting_restore.restored_once);
    }

    #[test]
    fn session_unlock_clears_idle_dim_and_reapplies_saved_four_zone_lighting() {
        let mut f = Fixture::new("unlock_ec_restore");
        f.rec.ec_keyboard_only.store(true, Ordering::Release);
        f.edit(|l| {
            l.devices.insert(
                "keyboard".into(),
                DeviceLightingConfig {
                    mode: 1,
                    brightness: 80,
                    ..Default::default()
                },
            );
        });
        let now = Instant::now();
        f.core.begin_startup_lighting_restore(now);
        f.wait_for(now, |c| c.lighting_restore.restored_once);
        f.core.lighting_restore.phase = Phase::Idle;
        assert!(f.settle().iter().any(|w| w == "acer-ec-keyboard:80"));

        f.core.software_idle_dimmed = true;
        f.core.built_in_dimmed_flag.store(true, Ordering::Release);
        let _ = f.core.handle_tray_event(crate::tray_host::TrayEvent::SessionUnlocked);
        let writes = f.settle();
        assert!(!f.core.software_idle_dimmed);
        assert!(!f.core.built_in_dimmed_flag.load(Ordering::Acquire));
        assert!(
            writes.iter().any(|w| w == "acer-ec-keyboard:80"),
            "expected unlock restore to reapply four-zone lighting, got {writes:?}"
        );
    }

    #[test]
    fn display_power_on_clears_software_idle_dim() {
        let mut f = Fixture::new("display_on_undim");
        let _ = f
            .core
            .handle_tray_event(crate::tray_host::TrayEvent::DisplaySessionStatus(0));
        assert!(f.core.display_off);
        f.core.software_idle_dimmed = true;
        f.core.built_in_dimmed_flag.store(true, Ordering::Release);
        let _ = f
            .core
            .handle_tray_event(crate::tray_host::TrayEvent::DisplaySessionStatus(1));
        assert!(!f.core.display_off);
        assert!(!f.core.software_idle_dimmed);
        assert!(!f.core.built_in_dimmed_flag.load(Ordering::Acquire));
    }

    #[test]
    fn session_unlock_during_startup_discovery_defers_and_replays_lighting() {
        let mut f = Fixture::new("unlock_during_discovery");
        f.rec.ec_keyboard_only.store(true, Ordering::Release);
        f.edit(|l| {
            l.devices.insert(
                "keyboard".into(),
                DeviceLightingConfig {
                    mode: 1,
                    brightness: 75,
                    ..Default::default()
                },
            );
        });
        let now = Instant::now();
        f.core.begin_startup_lighting_restore(now);
        assert!(matches!(
            f.core.lighting_restore.phase,
            Phase::Discovering { .. }
        ));
        let _ = f
            .core
            .handle_tray_event(crate::tray_host::TrayEvent::SessionUnlocked);
        assert!(f.core.lighting_restore.unlock_restore_pending);

        // Complete startup discovery; initial write succeeds with zero errors.
        f.wait_for(now, |c| c.lighting_restore.restored_once);
        let first_writes = f.settle();
        assert!(first_writes.iter().any(|w| w == "acer-ec-keyboard:75"));
        assert!(matches!(
            f.core.lighting_restore.phase,
            Phase::CheckingStartup { .. }
        ));

        // After the EC transition delay, the deferred unlock forces a replay even with no error.
        f.core
            .poll_lighting_restore(now + ModeKeyLighting::EC_MODE_TRANSITION_DELAY + Duration::from_millis(50));
        let replay_writes = f.settle();
        assert!(
            replay_writes.iter().any(|w| w == "acer-ec-keyboard:75"),
            "expected deferred unlock replay after startup discovery, got {replay_writes:?}"
        );
        assert!(!f.core.lighting_restore.unlock_restore_pending);
    }

    #[test]
    fn user_lighting_edit_cancels_deferred_unlock_replay() {
        let mut f = Fixture::new("unlock_edit_cancels");
        f.rec.ec_keyboard_only.store(true, Ordering::Release);
        let now = Instant::now();
        f.core.begin_startup_lighting_restore(now);
        let _ = f
            .core
            .handle_tray_event(crate::tray_host::TrayEvent::SessionUnlocked);
        assert!(f.core.lighting_restore.unlock_restore_pending);
        f.core.note_user_lighting_edit();
        assert!(!f.core.lighting_restore.unlock_restore_pending);
    }
}
