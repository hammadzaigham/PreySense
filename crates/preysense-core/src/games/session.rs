//! Exclusive game session lifecycle, PID-reuse protection, serialized commands,
//! and transactional restoration state machine.

use std::sync::{Arc, Mutex, MutexGuard};

use preysense_contracts::FanControlMode;

use super::profile::{GameModeSession, GameProfile, file_name_any_sep};

/// Explicit state machine phase for an exclusive gaming session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GameSessionPhase {
    #[default]
    Idle,
    Activating,
    Active,
    Restoring,
    RecoveryRequired,
}

/// Snapshot of global tuning captured immediately before an exclusive game session starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalTuningSnapshot {
    pub power_mode: u8,
    pub cpu_pl1_watts: i32,
    pub cpu_pl2_watts: i32,
    pub cpu_tau_seconds: i32,
    pub cpu_boost_mode: i32,
    pub gpu_power_limit_watts: Option<i32>,
    pub fan_mode: FanControlMode,
}

impl Default for GlobalTuningSnapshot {
    fn default() -> Self {
        Self {
            power_mode: 0x01, // Balanced
            cpu_pl1_watts: 0,
            cpu_pl2_watts: 0,
            cpu_tau_seconds: 0,
            cpu_boost_mode: 1,
            gpu_power_limit_watts: None,
            fan_mode: FanControlMode::Auto,
        }
    }
}

struct SessionState {
    phase: GameSessionPhase,
    generation: u64,
    end_requested: bool,
    active_profile: Option<GameProfile>,
    process_id: u32,
    process_start_time_unix_ms: Option<i64>,
    process_name: Option<String>,
    executable_path: Option<String>,
    captured_global_config: Option<GlobalTuningSnapshot>,
    has_temporary_overrides: bool,
    mode: GameModeSession,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            phase: GameSessionPhase::Idle,
            generation: 0,
            end_requested: false,
            active_profile: None,
            process_id: 0,
            process_start_time_unix_ms: None,
            process_name: None,
            executable_path: None,
            captured_global_config: None,
            has_temporary_overrides: false,
            mode: GameModeSession::new(),
        }
    }
}

type ActiveChangedCallback = dyn Fn(bool) + Send + Sync;

/// Thread-safe exclusive game session coordinator with serialized command execution
/// and strict restoration / recovery transitions.
pub struct GameSessionCoordinator {
    state: Mutex<SessionState>,
    command_gate: Mutex<()>,
    on_active_changed: Option<Arc<ActiveChangedCallback>>,
}

impl Default for GameSessionCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for GameSessionCoordinator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = self.lock_state();
        f.debug_struct("GameSessionCoordinator")
            .field("phase", &s.phase)
            .field("generation", &s.generation)
            .field("process_id", &s.process_id)
            .field("is_active", &s.active_profile.is_some())
            .finish()
    }
}

impl GameSessionCoordinator {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(SessionState::default()),
            command_gate: Mutex::new(()),
            on_active_changed: None,
        }
    }

    pub fn with_listener(listener: impl Fn(bool) + Send + Sync + 'static) -> Self {
        Self {
            state: Mutex::new(SessionState::default()),
            command_gate: Mutex::new(()),
            on_active_changed: Some(Arc::new(listener)),
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, SessionState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn phase(&self) -> GameSessionPhase {
        self.lock_state().phase
    }

    pub fn generation(&self) -> u64 {
        self.lock_state().generation
    }

    pub fn is_active(&self) -> bool {
        self.lock_state().active_profile.is_some()
    }

    pub fn active_profile(&self) -> Option<GameProfile> {
        self.lock_state().active_profile.clone()
    }

    pub fn process_id(&self) -> u32 {
        self.lock_state().process_id
    }

    pub fn process_start_time_unix_ms(&self) -> Option<i64> {
        self.lock_state().process_start_time_unix_ms
    }

    pub fn process_name(&self) -> Option<String> {
        self.lock_state().process_name.clone()
    }

    pub fn executable_path(&self) -> Option<String> {
        self.lock_state().executable_path.clone()
    }

    pub fn captured_global_config(&self) -> Option<GlobalTuningSnapshot> {
        self.lock_state().captured_global_config.clone()
    }

    pub fn has_temporary_overrides(&self) -> bool {
        self.lock_state().has_temporary_overrides
    }

    pub fn begin_mode(&self, current_mode: u8, game_mode: u8) -> Result<(), u8> {
        self.lock_state().mode.begin(current_mode, game_mode)
    }

    pub fn restore_mode(&self, current_mode: u8) -> Option<u8> {
        self.lock_state().mode.restore_mode(current_mode)
    }

    pub fn end_mode(&self, current_mode: u8) -> Option<u8> {
        self.lock_state().mode.end(current_mode)
    }

    /// Serializes session start/switch/exit/restore commands against one mutex.
    pub fn execute_serialized<R>(&self, command: impl FnOnce() -> R) -> R {
        let _guard = self
            .command_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        command()
    }

    /// Atomically claims the exclusive session if idle.
    pub fn try_begin(
        &self,
        profile: &GameProfile,
        process_id: u32,
        process_start_time_unix_ms: Option<i64>,
        executable_path: Option<&str>,
        captured_global_config: Option<GlobalTuningSnapshot>,
    ) -> bool {
        let begun = {
            let mut s = self.lock_state();
            if s.active_profile.is_some() {
                return false;
            }
            s.active_profile = Some(profile.clone());
            s.generation = s.generation.wrapping_add(1);
            s.phase = GameSessionPhase::Activating;
            s.end_requested = false;
            s.process_id = process_id;
            s.process_start_time_unix_ms = process_start_time_unix_ms;
            s.executable_path = executable_path.map(str::to_string);
            s.process_name = Some(
                executable_path
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(file_name_any_sep)
                    .filter(|n| !n.is_empty())
                    .or_else(|| {
                        let exe = profile.exe_name();
                        (!exe.is_empty()).then_some(exe)
                    })
                    .unwrap_or(profile.display_name.as_str())
                    .to_string(),
            );
            s.captured_global_config = captured_global_config;
            s.has_temporary_overrides = false;
            s.mode = GameModeSession::new();
            true
        };
        if begun && let Some(cb) = &self.on_active_changed {
            cb(true);
        }
        begun
    }

    pub fn complete_activation(&self) {
        let mut s = self.lock_state();
        if s.active_profile.is_some() && s.phase == GameSessionPhase::Activating {
            s.phase = GameSessionPhase::Active;
        }
    }

    pub fn accepts_commands(&self, generation: u64) -> bool {
        let s = self.lock_state();
        s.generation == generation && s.phase == GameSessionPhase::Active && !s.end_requested
    }

    pub fn request_end(&self) {
        let mut s = self.lock_state();
        if s.active_profile.is_some() {
            s.end_requested = true;
        }
    }

    /// Hands the active session over from a launcher/bootstrap PID to the real game PID.
    pub fn try_handoff(
        &self,
        previous_process_id: u32,
        process_id: u32,
        start_time_unix_ms: Option<i64>,
        executable_path: Option<&str>,
    ) -> bool {
        let mut s = self.lock_state();
        if s.phase != GameSessionPhase::Active
            || s.end_requested
            || s.process_id != previous_process_id
            || matches!(process_id, 0 | 4)
        {
            return false;
        }
        s.process_id = process_id;
        s.process_start_time_unix_ms = start_time_unix_ms;
        s.executable_path = executable_path.map(str::to_string);
        if let Some(path) = executable_path.map(str::trim).filter(|p| !p.is_empty()) {
            let name = file_name_any_sep(path);
            if !name.is_empty() {
                s.process_name = Some(name.to_string());
            }
        }
        true
    }

    pub fn mark_temporary_override(&self) {
        let mut s = self.lock_state();
        if s.active_profile.is_some() {
            s.has_temporary_overrides = true;
        }
    }

    pub fn clear_temporary_overrides(&self) {
        self.lock_state().has_temporary_overrides = false;
    }

    pub fn update_active_profile(&self, updated_profile: &GameProfile) {
        let mut s = self.lock_state();
        if s.active_profile.is_some() {
            s.active_profile = Some(updated_profile.clone());
            s.has_temporary_overrides = false;
        }
    }

    /// Runs `restore` inside the `Restoring` phase.
    /// - If `restore` succeeds and session end was requested, clears the session to `Idle`.
    /// - If `restore` succeeds without end requested (switch/revert), returns to `Active`.
    /// - If `restore` fails, enters `RecoveryRequired` and preserves the captured snapshot!
    pub fn restore_with(&self, end_session: bool, restore: impl FnOnce() -> bool) -> bool {
        let restore_generation = {
            let mut s = self.lock_state();
            if s.active_profile.is_none() {
                return true;
            }
            s.end_requested |= end_session;
            s.phase = GameSessionPhase::Restoring;
            s.generation
        };

        let restored = restore();
        let should_end = {
            let mut s = self.lock_state();
            if s.active_profile.is_none() || s.generation != restore_generation {
                return restored;
            }
            let finish = restored && s.end_requested;
            if !finish {
                s.phase = if restored {
                    GameSessionPhase::Active
                } else {
                    GameSessionPhase::RecoveryRequired
                };
            }
            finish
        };

        if should_end {
            let _ = self.end();
        }
        restored
    }

    /// Ends the active session and returns the captured global config (if any).
    pub fn end(&self) -> Option<GlobalTuningSnapshot> {
        let (captured, was_active) = {
            let mut s = self.lock_state();
            let captured = s.captured_global_config.take();
            let was_active = s.active_profile.is_some();
            if was_active {
                s.generation = s.generation.wrapping_add(1);
            }
            s.phase = GameSessionPhase::Idle;
            s.end_requested = false;
            s.active_profile = None;
            s.process_id = 0;
            s.process_start_time_unix_ms = None;
            s.process_name = None;
            s.executable_path = None;
            s.has_temporary_overrides = false;
            s.mode = GameModeSession::new();
            (captured, was_active)
        };
        if was_active && let Some(cb) = &self.on_active_changed {
            cb(false);
        }
        captured
    }

    /// PID-reuse guard: requires exact PID match and matching start time when both are known.
    pub fn matches_active_process(&self, process_id: u32, start_time_unix_ms: Option<i64>) -> bool {
        let s = self.lock_state();
        if s.active_profile.is_none() || s.process_id != process_id {
            return false;
        }
        match (s.process_start_time_unix_ms, start_time_unix_ms) {
            (Some(expected), Some(actual)) => expected == actual,
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn session_lifecycle_handoff_restore_failure_and_mode_guard() {
        let events = Arc::new(AtomicUsize::new(0));
        let events_cb = Arc::clone(&events);
        let coord = GameSessionCoordinator::with_listener(move |_| {
            events_cb.fetch_add(1, Ordering::SeqCst);
        });

        let profile = GameProfile {
            display_name: "Cyberpunk 2077".into(),
            executable_path: r"D:\Games\CP2077\bin\x64\Cyberpunk2077.exe".into(),
            power_mode: 0x05,
            ..GameProfile::default()
        };
        let snap = GlobalTuningSnapshot {
            power_mode: 0x01,
            cpu_pl1_watts: 45,
            cpu_pl2_watts: 90,
            ..GlobalTuningSnapshot::default()
        };

        assert!(coord.try_begin(
            &profile,
            100,
            Some(1000),
            Some(&profile.executable_path),
            Some(snap.clone())
        ));
        assert_eq!(coord.phase(), GameSessionPhase::Activating);
        assert!(!coord.try_begin(&profile, 200, Some(2000), None, None));

        let generation = coord.generation();
        assert!(!coord.accepts_commands(generation));
        coord.complete_activation();
        assert!(coord.accepts_commands(generation));
        assert!(!coord.try_handoff(100, 0, Some(1500), None));
        assert!(!coord.try_handoff(100, 4, Some(1500), None));
        assert!(coord.try_handoff(100, 101, Some(1500), Some(r"D:\Games\CP2077\game.exe")));
        assert!(!coord.matches_active_process(101, Some(9999))); // PID reuse rejected
        assert!(coord.matches_active_process(101, Some(1500)));

        // Failed restore keeps snapshot and moves to RecoveryRequired.
        assert!(!coord.restore_with(true, || false));
        assert_eq!(coord.phase(), GameSessionPhase::RecoveryRequired);
        assert_eq!(coord.captured_global_config(), Some(snap));
        assert!(coord.is_active());

        // Subsequent successful restore ends the session cleanly.
        assert!(coord.restore_with(true, || true));
        assert_eq!(coord.phase(), GameSessionPhase::Idle);
        assert!(!coord.is_active());
        assert_eq!(events.load(Ordering::SeqCst), 2);

        // Mode session preserves pre-game mode only if user did not change mode mid-game.
        assert!(coord.begin_mode(0x01, 0x05).is_ok());
        assert_eq!(coord.restore_mode(0x05), Some(0x01));
        assert_eq!(coord.restore_mode(0x00), None);
        assert_eq!(coord.end_mode(0x05), Some(0x01));

        // Concurrent end() during restore_with failure must not leave Idle session in RecoveryRequired.
        assert!(coord.try_begin(
            &profile,
            300,
            Some(3000),
            Some(&profile.executable_path),
            None
        ));
        coord.complete_activation();
        assert!(!coord.restore_with(true, || {
            let _ = coord.end();
            false
        }));
        assert_eq!(coord.phase(), GameSessionPhase::Idle);
        assert!(!coord.is_active());

        // Concurrent end() + new try_begin() during restore_with must not corrupt the new session.
        assert!(coord.try_begin(
            &profile,
            400,
            Some(4000),
            Some(&profile.executable_path),
            None
        ));
        coord.complete_activation();
        assert!(!coord.restore_with(true, || {
            let _ = coord.end();
            assert!(coord.try_begin(
                &profile,
                500,
                Some(5000),
                Some(&profile.executable_path),
                None
            ));
            coord.complete_activation();
            false
        }));
        assert_eq!(coord.phase(), GameSessionPhase::Active);
        assert_eq!(coord.process_id(), 500);

        // Handoff must be rejected once end has been requested.
        coord.request_end();
        assert!(!coord.try_handoff(500, 501, Some(5100), None));

        // Stale mode state from a session that ended without end_mode must not leak into the next session or while idle.
        assert!(coord.begin_mode(0x01, 0x05).is_ok());
        let _ = coord.end();
        assert_eq!(coord.restore_mode(0x05), None);
        assert!(coord.try_begin(
            &profile,
            600,
            Some(6000),
            Some(&profile.executable_path),
            None
        ));
        assert!(coord.begin_mode(0x04, 0x05).is_ok());
        assert_eq!(coord.restore_mode(0x05), Some(0x04));
        let _ = coord.end();
    }
}
