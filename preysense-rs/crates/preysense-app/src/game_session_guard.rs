//! Exclusive single-game session watcher state machine matching
//! `PreySense.Frontend/Services/GameLaunchWatcher.cs`:
//! - Unhooks foreground WinEvent while a game session is active.
//! - Supports launcher -> game child PID handoff without tearing down tuning.
//! - Ignores PID 0 and PID 4 (System).
//! - Ends session cleanly if the active profile is disabled or removed mid-session.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveGameSession {
    pub profile_id: String,
    pub process_id: u32,
    pub executable_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatcherTransition {
    None,
    StartSession {
        profile_id: String,
        process_id: u32,
        executable_path: String,
        unhook_foreground: bool,
    },
    Handoff {
        profile_id: String,
        new_process_id: u32,
        new_executable_path: String,
    },
    EndSession {
        profile_id: String,
        rehook_foreground: bool,
    },
}

#[derive(Debug, Default)]
pub struct GameWatcherState {
    enabled: bool,
    has_enabled_profiles: bool,
    hook_registered: bool,
    active: Option<ActiveGameSession>,
}

impl GameWatcherState {
    pub const fn new() -> Self {
        Self {
            enabled: false,
            has_enabled_profiles: false,
            hook_registered: false,
            active: None,
        }
    }

    pub const fn is_session_active(&self) -> bool {
        self.active.is_some()
    }

    pub const fn is_hook_registered(&self) -> bool {
        self.hook_registered
    }

    pub fn active_session(&self) -> Option<&ActiveGameSession> {
        self.active.as_ref()
    }

    pub fn update_profiles(
        &mut self,
        enabled: bool,
        has_enabled_profiles: bool,
        active_profile_still_enabled: bool,
    ) -> WatcherTransition {
        self.enabled = enabled;
        self.has_enabled_profiles = has_enabled_profiles;

        if !enabled {
            self.hook_registered = false;
            if let Some(session) = self.active.take() {
                return WatcherTransition::EndSession {
                    profile_id: session.profile_id,
                    rehook_foreground: false,
                };
            }
            return WatcherTransition::None;
        }

        if self.active.is_some() {
            if !active_profile_still_enabled {
                let session = self.active.take().unwrap();
                self.hook_registered = self.has_enabled_profiles;
                return WatcherTransition::EndSession {
                    profile_id: session.profile_id,
                    rehook_foreground: self.hook_registered,
                };
            }
            return WatcherTransition::None;
        }

        self.hook_registered = self.has_enabled_profiles;
        WatcherTransition::None
    }

    pub fn try_start_session(
        &mut self,
        profile_id: impl Into<String>,
        process_id: u32,
        executable_path: impl Into<String>,
    ) -> WatcherTransition {
        if !self.enabled || process_id == 0 || process_id == 4 || self.active.is_some() {
            return WatcherTransition::None;
        }
        let profile_id = profile_id.into();
        let executable_path = executable_path.into();
        let unhook = self.hook_registered;
        self.hook_registered = false;
        self.active = Some(ActiveGameSession {
            profile_id: profile_id.clone(),
            process_id,
            executable_path: executable_path.clone(),
        });
        WatcherTransition::StartSession {
            profile_id,
            process_id,
            executable_path,
            unhook_foreground: unhook,
        }
    }

    pub fn try_handoff(
        &mut self,
        new_process_id: u32,
        new_executable_path: impl Into<String>,
    ) -> WatcherTransition {
        if new_process_id == 0 || new_process_id == 4 {
            return WatcherTransition::None;
        }
        let Some(session) = self.active.as_mut() else {
            return WatcherTransition::None;
        };
        if new_process_id == session.process_id {
            return WatcherTransition::None;
        }
        let path = new_executable_path.into();
        session.process_id = new_process_id;
        session.executable_path = path.clone();
        WatcherTransition::Handoff {
            profile_id: session.profile_id.clone(),
            new_process_id,
            new_executable_path: path,
        }
    }

    pub fn on_process_exited(&mut self, process_id: u32) -> WatcherTransition {
        if self.active.as_ref().map(|s| s.process_id) != Some(process_id) {
            return WatcherTransition::None;
        }
        let session = self.active.take().unwrap();
        let rehook = self.enabled && self.has_enabled_profiles;
        self.hook_registered = rehook;
        WatcherTransition::EndSession {
            profile_id: session.profile_id,
            rehook_foreground: rehook,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unhooks_during_game_supports_handoff_and_rehooks_on_exit() {
        let mut w = GameWatcherState::new();
        assert_eq!(w.update_profiles(true, true, true), WatcherTransition::None);
        assert!(w.is_hook_registered());

        assert_eq!(
            w.try_start_session("cp77", 0, "idle.exe"),
            WatcherTransition::None
        );
        assert_eq!(
            w.try_start_session("cp77", 4, "System"),
            WatcherTransition::None
        );

        assert!(matches!(
            w.try_start_session("cp77", 1234, "REDprelauncher.exe"),
            WatcherTransition::StartSession {
                unhook_foreground: true,
                ..
            }
        ));
        assert!(!w.is_hook_registered());

        // Stale exit of launcher PID after handoff is ignored.
        assert!(matches!(
            w.try_handoff(5678, "Cyberpunk2077.exe"),
            WatcherTransition::Handoff {
                new_process_id: 5678,
                ..
            }
        ));
        assert_eq!(w.on_process_exited(1234), WatcherTransition::None);
        assert!(w.is_session_active());
        assert_eq!(
            w.try_handoff(5678, "Cyberpunk2077.exe"),
            WatcherTransition::None
        );

        assert!(matches!(
            w.on_process_exited(5678),
            WatcherTransition::EndSession {
                rehook_foreground: true,
                ..
            }
        ));
        assert!(w.is_hook_registered());
    }
}
