//! `GameConfigWindow` & `QuickGaming` (Game Tuning) state model matching `DESIGN.md`:
//! - `Launch & Detection` collapsed by default.
//! - Additional Executables deduplicated (case-insensitive on Windows).
//! - Launch Target follows Game Executable unless an explicit override exists.
//! - Working Directory resolved separately from Install Directory.
//! - Disabling Game Profile collapses tuning while preserving all configured values.
//! - Save is enabled only when dirty.

use preysense_config::schema::WindowsPowerMode;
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
    pub windows_power_mode_override: Option<WindowsPowerMode>,
    pub cpu_boost_override: Option<u8>,
    pub cpu_pl1_watts: Option<i32>,
    pub cpu_pl2_watts: Option<i32>,
    pub cpu_tau_seconds: Option<i32>,
    pub apply_cpu_thermal_limit: bool,
    pub cpu_thermal_limit_celsius: Option<i32>,
    pub gpu_power_limit_watts: Option<i32>,
    pub fan_mode_override: Option<FanControlMode>,
    /// Caps stay saved while this is off. `None` follows the selected mode, `Some(0)` = Unlimited.
    pub apply_cpu_processor_policy: bool,
    pub p_core_max_mhz: Option<u32>,
    pub e_core_max_mhz: Option<u32>,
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
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(self.draft.game_executable.as_str())
    }

    pub fn effective_working_directory(&self) -> String {
        if let Some(wd) = self
            .draft
            .explicit_working_directory
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return wd.to_string();
        }
        let exe = self.draft.game_executable.trim();
        if let Some(idx) = exe.rfind(['\\', '/']) {
            let bytes = exe.as_bytes();
            if idx == 2 && bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                return exe[..=idx].to_string();
            }
            if idx > 0 {
                return exe[..idx].to_string();
            }
        }
        self.draft.install_directory.clone()
    }

    fn normalize_exe_key(path: &str) -> String {
        let stripped = path.trim().trim_matches('"').trim();
        let is_unc = stripped.starts_with(r"\\") || stripped.starts_with("//");
        let mut out = String::with_capacity(stripped.len());
        let mut prev_sep = false;
        for ch in stripped.chars() {
            let mapped = if ch == '/' { '\\' } else { ch };
            if mapped == '\\' {
                if !prev_sep || (is_unc && out.len() == 1) {
                    out.push('\\');
                }
                prev_sep = true;
            } else {
                prev_sep = false;
                for lower in mapped.to_lowercase() {
                    out.push(lower);
                }
            }
        }
        while out.len() > 3 && out.ends_with('\\') {
            out.pop();
        }
        out
    }

    pub fn add_additional_executable(&mut self, path: &str) -> bool {
        let trimmed = path.trim().trim_matches('"').trim();
        if trimmed.is_empty() {
            return false;
        }
        let candidate_key = Self::normalize_exe_key(trimmed);
        if candidate_key.is_empty() {
            return false;
        }
        if candidate_key == Self::normalize_exe_key(&self.draft.game_executable) {
            return false;
        }
        if self
            .draft
            .additional_executables
            .iter()
            .any(|p| Self::normalize_exe_key(p) == candidate_key)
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
            windows_power_mode_override: None,
            cpu_boost_override: None,
            cpu_pl1_watts: Some(55),
            cpu_pl2_watts: Some(85),
            cpu_tau_seconds: Some(28),
            apply_cpu_thermal_limit: false,
            cpu_thermal_limit_celsius: None,
            gpu_power_limit_watts: Some(115),
            fan_mode_override: Some(FanControlMode::Custom),
            apply_cpu_processor_policy: true,
            p_core_max_mhz: Some(0),
            e_core_max_mhz: None,
        }
    }

    #[test]
    fn frequency_caps_keep_explicit_unlimited_and_survive_disabling() {
        let mut ed = GameConfigEditor::new(sample());
        ed.draft.apply_cpu_processor_policy = false;
        assert!(ed.is_dirty());
        assert_eq!(ed.draft.p_core_max_mhz, Some(0));
        ed.draft.apply_cpu_processor_policy = true;
        assert!(!ed.is_dirty());
        ed.draft.p_core_max_mhz = None;
        assert!(ed.is_dirty());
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
        assert!(!ed.add_additional_executable("D:/Games/Cyberpunk 2077/redprelauncher.exe"));
        assert!(!ed.add_additional_executable(r#""D:\Games\\Cyberpunk 2077\REDprelauncher.exe""#));
        assert!(ed.add_additional_executable(r"D:\Games\Café\Launch.exe"));
        assert!(!ed.add_additional_executable(r"d:\games\café\launch.exe"));

        let mut root_draft = sample();
        root_draft.game_executable = r"C:\Game.exe".into();
        let root_ed = GameConfigEditor::new(root_draft);
        assert_eq!(root_ed.effective_working_directory(), r"C:\");
        assert!(!ed.draft.run_as_admin);

        ed.draft.enable_game_profile = false;
        assert!(!ed.tuning_visible());
        assert_eq!(ed.draft.cpu_pl1_watts, Some(55));
        assert!(ed.save_enabled());
        ed.mark_saved();
        assert!(!ed.save_enabled());
    }
}
