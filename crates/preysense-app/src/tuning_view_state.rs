//! Tuning slider & PROCHOT thermal-limit state machine matching `DESIGN.md`,
//! `CpuPowerLimitSliderRow.cs`, and `ModeSettingsWindow.CpuThermalLimit.cs`:
//! - User PL1/PL2 are independently configurable 5–250 W (NO PL2 >= PL1 UI clamp).
//! - Drag snaps to 5 W; keyboard/stepper/manual entry allows 1 W precision.
//! - PROCHOT Save button is accented/enabled only while edits are pending.
//! - Toggling off a saved PROCHOT override restores factory limit and collapses rows.

pub const USER_PL_MIN_WATTS: i32 = preysense_defs::USER_POWER_LIMIT_MIN_WATTS as i32;
pub const USER_PL_MAX_WATTS: i32 = preysense_defs::USER_POWER_LIMIT_MAX_WATTS as i32;
pub const USER_PL_DRAG_SNAP_WATTS: i32 = 5;
pub const PROCHOT_MIN_CELSIUS: i32 = 70;
pub const PROCHOT_FALLBACK_MAX_CELSIUS: i32 = 105;
/// Neutral display seed used before VBIOS/NVPCF discovery returns the real GPU cap.
pub const DEFAULT_GPU_POWER_CAP_WATTS: u32 = 115;
/// Fallback GPU slider ceiling used only while VBIOS/NVPCF range has not been probed yet.
/// Real hardware writes are always validated and clamped by the driver against VBIOS bounds.
pub const DEFAULT_UNPROBED_GPU_MAX_WATTS: u32 = USER_PL_MAX_WATTS as u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsPowerModeChoice {
    BestPowerEfficiency,
    Balanced,
    BestPerformance,
}

pub fn clamp_user_power_limit(watts: i32) -> i32 {
    watts.clamp(USER_PL_MIN_WATTS, USER_PL_MAX_WATTS)
}

pub fn snap_user_power_limit_drag(watts: f64) -> i32 {
    if watts.is_nan() {
        return USER_PL_MIN_WATTS;
    }
    let snapped =
        ((watts / USER_PL_DRAG_SNAP_WATTS as f64).round() * USER_PL_DRAG_SNAP_WATTS as f64) as i32;
    clamp_user_power_limit(snapped)
}

pub fn format_nullable_watts(watts: Option<i32>) -> String {
    match watts {
        Some(w) => format!("{w} W"),
        None => "—".to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuThermalLimitStatus {
    pub can_write: bool,
    pub enabled: bool,
    pub tj_max_celsius: Option<i32>,
    pub factory_celsius: Option<i32>,
    pub target_celsius: Option<i32>,
    pub minimum_celsius: i32,
    pub requires_reset: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThermalLimitUiState {
    pub toggle_checked: bool,
    pub draft_target_c: i32,
    pub save_enabled: bool,
    pub reset_enabled: bool,
    pub details_expanded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuThermalLimitEditor {
    status: CpuThermalLimitStatus,
    toggle_checked: bool,
    initial_target_c: i32,
    draft_target_c: i32,
    busy: bool,
}

impl CpuThermalLimitEditor {
    pub fn new(status: CpuThermalLimitStatus) -> Self {
        let max_c = status
            .tj_max_celsius
            .unwrap_or(PROCHOT_FALLBACK_MAX_CELSIUS)
            .max(status.minimum_celsius);
        let initial_target = status
            .target_celsius
            .or(status.factory_celsius)
            .unwrap_or(PROCHOT_MIN_CELSIUS)
            .clamp(status.minimum_celsius, max_c);
        Self {
            status,
            toggle_checked: status.enabled,
            initial_target_c: initial_target,
            draft_target_c: initial_target,
            busy: false,
        }
    }

    pub fn can_set(&self) -> bool {
        self.status.can_write
            && self
                .status
                .tj_max_celsius
                .is_some_and(|tj| tj >= self.status.minimum_celsius)
    }

    pub fn has_draft(&self) -> bool {
        self.toggle_checked != self.status.enabled
            || (self.toggle_checked && self.draft_target_c != self.initial_target_c)
    }

    pub fn set_target_draft(&mut self, celsius: i32) {
        let max_c = self
            .status
            .tj_max_celsius
            .unwrap_or(PROCHOT_FALLBACK_MAX_CELSIUS)
            .max(self.status.minimum_celsius);
        self.draft_target_c = celsius.clamp(self.status.minimum_celsius, max_c);
    }

    /// Returns `true` when turning off a saved override should immediately commit factory restore.
    pub fn set_toggle(&mut self, checked: bool) -> bool {
        self.toggle_checked = checked;
        !checked && self.status.enabled && self.can_set() && !self.busy
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    pub fn apply_status(&mut self, status: CpuThermalLimitStatus) {
        *self = Self::new(status);
    }

    /// Refreshes backend status without wiping an active unsaved draft when a
    /// background probe arrives before the user saves or resets.
    pub fn apply_status_preserving_draft(
        &mut self,
        status: CpuThermalLimitStatus,
        is_dragging: bool,
    ) {
        let max_c = status
            .tj_max_celsius
            .unwrap_or(PROCHOT_FALLBACK_MAX_CELSIUS)
            .max(status.minimum_celsius);
        let incoming_target = status
            .target_celsius
            .or(status.factory_celsius)
            .unwrap_or(PROCHOT_MIN_CELSIUS)
            .clamp(status.minimum_celsius, max_c);
        let has_edit = is_dragging || self.has_draft();
        let confirmed_draft = self.toggle_checked == status.enabled
            && self.draft_target_c == incoming_target;
        if !has_edit || confirmed_draft || !status.can_write {
            *self = Self::new(status);
            return;
        }
        self.status = status;
        self.initial_target_c = incoming_target;
        self.draft_target_c = self.draft_target_c.clamp(status.minimum_celsius, max_c);
    }

    pub fn revert_failed_disable(&mut self) {
        if self.status.enabled {
            self.toggle_checked = true;
        }
    }

    pub fn ui_state(&self) -> ThermalLimitUiState {
        let can_set = self.can_set() && !self.busy;
        let has_draft = self.has_draft();
        ThermalLimitUiState {
            toggle_checked: self.toggle_checked,
            draft_target_c: self.draft_target_c,
            save_enabled: can_set && self.toggle_checked && has_draft,
            reset_enabled: self.status.can_write
                && !self.busy
                && (has_draft || self.status.requires_reset),
            details_expanded: self.toggle_checked,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_independent_pl_bounds_and_prochot_save_semantics() {
        assert_eq!(clamp_user_power_limit(3), 5);
        assert_eq!(clamp_user_power_limit(300), 250);
        assert_eq!(snap_user_power_limit_drag(47.4), 45);
        assert_eq!(snap_user_power_limit_drag(47.6), 50);
        assert_eq!(snap_user_power_limit_drag(f64::NAN), USER_PL_MIN_WATTS);
        assert_eq!(snap_user_power_limit_drag(f64::INFINITY), USER_PL_MAX_WATTS);
        assert_eq!(format_nullable_watts(None), "—");

        let status = CpuThermalLimitStatus {
            can_write: true,
            enabled: true,
            tj_max_celsius: Some(105),
            factory_celsius: Some(100),
            target_celsius: Some(95),
            minimum_celsius: 70,
            requires_reset: false,
        };
        let mut editor = CpuThermalLimitEditor::new(status);
        assert!(!editor.ui_state().save_enabled);
        editor.set_target_draft(90);
        assert!(editor.ui_state().save_enabled);
        assert!(editor.ui_state().details_expanded);

        // Turning off a saved override triggers immediate restore and collapses details.
        assert!(editor.set_toggle(false));
        assert!(!editor.ui_state().details_expanded);
        editor.revert_failed_disable();
        assert!(editor.ui_state().toggle_checked);

        // Background probe reporting factory 90 C must not wipe an unsaved 97 C draft.
        let stock_90 = CpuThermalLimitStatus {
            can_write: true,
            enabled: false,
            tj_max_celsius: Some(105),
            factory_celsius: Some(90),
            target_celsius: Some(90),
            minimum_celsius: 70,
            requires_reset: false,
        };
        let mut draft_editor = CpuThermalLimitEditor::new(stock_90);
        draft_editor.set_target_draft(97);
        draft_editor.set_toggle(true);
        assert!(draft_editor.ui_state().save_enabled);
        draft_editor.apply_status_preserving_draft(stock_90, false);
        assert_eq!(draft_editor.ui_state().draft_target_c, 97);
        assert!(draft_editor.ui_state().save_enabled);

        // Once the saved 97 C readback arrives, the draft clears and Save disables.
        let applied_97 = CpuThermalLimitStatus {
            enabled: true,
            target_celsius: Some(97),
            requires_reset: true,
            ..stock_90
        };
        draft_editor.apply_status_preserving_draft(applied_97, false);
        assert_eq!(draft_editor.ui_state().draft_target_c, 97);
        assert!(!draft_editor.ui_state().save_enabled);
        assert!(draft_editor.ui_state().reset_enabled);
    }

    #[test]
    fn tuning_view_state_boundary_conditions() {
        assert_eq!(
            snap_user_power_limit_drag(f64::NEG_INFINITY),
            USER_PL_MIN_WATTS
        );
        assert_eq!(snap_user_power_limit_drag(-25.0), USER_PL_MIN_WATTS);
        assert_eq!(format_nullable_watts(Some(65)), "65 W");

        // Missing or sub-minimum TjMax disables writes and toggle-off restore.
        let mut no_tjmax = CpuThermalLimitEditor::new(CpuThermalLimitStatus {
            can_write: true,
            enabled: true,
            tj_max_celsius: None,
            factory_celsius: Some(95),
            target_celsius: Some(90),
            minimum_celsius: 70,
            requires_reset: false,
        });
        assert!(!no_tjmax.can_set());
        assert!(!no_tjmax.ui_state().save_enabled);
        assert!(!no_tjmax.set_toggle(false));

        let below_min = CpuThermalLimitEditor::new(CpuThermalLimitStatus {
            can_write: true,
            enabled: false,
            tj_max_celsius: Some(69),
            factory_celsius: None,
            target_celsius: None,
            minimum_celsius: 70,
            requires_reset: false,
        });
        assert!(!below_min.can_set());

        // Edits are detected even when both target_celsius and factory_celsius are None.
        let mut no_baseline = CpuThermalLimitEditor::new(CpuThermalLimitStatus {
            can_write: true,
            enabled: true,
            tj_max_celsius: Some(105),
            factory_celsius: None,
            target_celsius: None,
            minimum_celsius: 70,
            requires_reset: false,
        });
        assert!(!no_baseline.has_draft());
        no_baseline.set_target_draft(90);
        assert!(no_baseline.has_draft());
        assert!(no_baseline.ui_state().save_enabled);

        // Busy state blocks save, reset, and immediate toggle-off restore.
        no_baseline.set_busy(true);
        let busy_ui = no_baseline.ui_state();
        assert!(!busy_ui.save_enabled);
        assert!(!busy_ui.reset_enabled);
        assert!(!no_baseline.set_toggle(false));

        // requires_reset enables reset even without draft edits, and apply_status clears busy.
        no_baseline.apply_status(CpuThermalLimitStatus {
            can_write: true,
            enabled: false,
            tj_max_celsius: Some(105),
            factory_celsius: Some(100),
            target_celsius: None,
            minimum_celsius: 70,
            requires_reset: true,
        });
        let reset_ui = no_baseline.ui_state();
        assert!(!reset_ui.save_enabled);
        assert!(reset_ui.reset_enabled);
        assert!(!no_baseline.set_toggle(false));
        no_baseline.revert_failed_disable();
        assert!(!no_baseline.ui_state().toggle_checked);
    }
}
