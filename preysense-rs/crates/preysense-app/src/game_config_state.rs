//! `GameConfigWindow` & `QuickGaming` (Game Tuning) state model matching `DESIGN.md`:
//! - `Launch & Detection` collapsed by default.
//! - Additional Executables deduplicated (case-insensitive on Windows).
//! - Launch Target follows Game Executable unless an explicit override exists.
//! - Working Directory resolved separately from Install Directory.
//! - Disabling Game Profile collapses tuning while preserving all configured values.
//! - Save is enabled only when dirty.

use preysense_contracts::{FanControlMode, PowerMode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameConfigDraft {
    pub display_name: String,
    pub install_directory: String,
    pub game_executable: String,
    pub additional_executables: Vec<String>,
    pub explicit_launch_target: Option<String>,
    pub launch_arguments: String,
    pub explicit_working_directory: Option<String>,
    pub run_as_admin: bool,
    pub enable_game_profile: bool,
    pub power_mode: PowerMode,
    pub cpu_boost_override: Option<u8>,
    pub cpu_pl1_watts: Option<i32>,
    pub cpu_pl2_watts: Option<i32>,
    pub cpu_tau_seconds: Option<i32>,
    pub gpu_power_limit_watts: Option<i32>,
    pub fan_mode_override: Option<FanControlMode>,
}

#[derive(Debug, Clone)]
pub struct GameConfigEditor {
    baseline: GameConfigDraft,
    pub draft: GameConfigDraft,
    pub launch_detection_expanded: bool,
}

impl GameConfigEditor {
    pub fn new(initial: GameConfigDraft) -> Self {
        Self {
            baseline: initial.clone(),
            draft: initial,
            launch_detection_expanded: false,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.draft != self.baseline
    }

    pub fn save_enabled(&self) -> bool {
        self.is_dirty() && !self.draft.display_name.trim().is_empty()
    }

    pub fn tuning_visible(&self) -> bool {
        self.draft.enable_game_profile
    }

    pub fn effective_launch_target(&self) -> &str {
        self.draft
            .explicit_launch_target
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(self.draft.game_executable.as_str())
    }

    pub fn effective_working_directory(&self) -> String {
        if let Some(wd) = self
            .draft
            .explicit_working_directory
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            return wd.to_string();
        }
        let exe = self.draft.game_executable.trim();
        if let Some(idx) = exe.rfind(['\\', '/'])
            && idx > 0
        {
            return exe[..idx].to_string();
        }
        self.draft.install_directory.clone()
    }

    pub fn add_additional_executable(&mut self, path: &str) -> bool {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return false;
        }
        if trimmed.eq_ignore_ascii_case(self.draft.game_executable.trim()) {
            return false;
        }
        if self
            .draft
            .additional_executables
            .iter()
            .any(|p| p.eq_ignore_ascii_case(trimmed))
        {
            return false;
        }
        self.draft.additional_executables.push(trimmed.to_string());
        true
    }

    /// Commits draft as the new clean baseline after persistence succeeds.
    pub fn mark_saved(&mut self) {
        self.baseline = self.draft.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> GameConfigDraft {
        GameConfigDraft {
            display_name: "Cyberpunk 2077".into(),
            install_directory: r"D:\Games\Cyberpunk 2077".into(),
            game_executable: r"D:\Games\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe".into(),
            additional_executables: vec![],
            explicit_launch_target: None,
            launch_arguments: String::new(),
            explicit_working_directory: None,
            run_as_admin: false,
            enable_game_profile: true,
            power_mode: PowerMode::Performance,
            cpu_boost_override: None,
            cpu_pl1_watts: Some(55),
            cpu_pl2_watts: Some(85),
            cpu_tau_seconds: Some(28),
            gpu_power_limit_watts: Some(115),
            fan_mode_override: Some(FanControlMode::Custom),
        }
    }

    #[test]
    fn deduplicates_exes_and_preserves_values_when_disabled() {
        let mut ed = GameConfigEditor::new(sample());
        assert!(!ed.launch_detection_expanded);
        assert!(!ed.save_enabled());
        assert_eq!(
            ed.effective_launch_target(),
            r"D:\Games\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe"
        );
        assert_eq!(
            ed.effective_working_directory(),
            r"D:\Games\Cyberpunk 2077\bin\x64"
        );
        assert!(
            !ed.add_additional_executable(r"d:\games\cyberpunk 2077\bin\x64\cyberpunk2077.exe")
        );
        assert!(ed.add_additional_executable(r"D:\Games\Cyberpunk 2077\REDprelauncher.exe"));
        assert!(!ed.add_additional_executable(r"d:\games\cyberpunk 2077\redprelauncher.exe"));

        ed.draft.enable_game_profile = false;
        assert!(!ed.tuning_visible());
        assert_eq!(ed.draft.cpu_pl1_watts, Some(55));
        assert!(ed.save_enabled());
        ed.mark_saved();
        assert!(!ed.save_enabled());
    }
}
