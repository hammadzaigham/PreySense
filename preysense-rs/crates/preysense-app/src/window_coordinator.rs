//! Enforces `DESIGN.md` window lifecycle rules:
//! - At most one primary feature subwindow open alongside Dashboard at a time.
//! - Opening a different feature subwindow closes the previous one (respecting `Closing` cancellation).
//! - Hiding/minimizing Dashboard hides the active subwindow + owned children; restoring Dashboard restores them.
//! - Closing a subwindow independently never closes Dashboard.
//! - Group A (Dashboard + feature windows) and Group B (QuickGaming) are mutually exclusive.

use crate::visibility::FlyoutGroupCoordinator;
use crate::window_specs::{WindowSurfaceId, spec_for};

#[derive(Debug, Default)]
pub struct WindowCoordinator {
    pub groups: FlyoutGroupCoordinator,
    dashboard_visible: bool,
    active_primary: Option<WindowSurfaceId>,
    hidden_primary_with_dashboard: Option<WindowSurfaceId>,
    hidden_children_with_dashboard: Vec<WindowSurfaceId>,
    quick_gaming_visible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenPrimaryOutcome {
    /// Open or focus `target`, dismissing QuickGaming and optionally closing `closed_previous`.
    Opened {
        target: WindowSurfaceId,
        dismissed_quick_gaming: bool,
        closed_previous: Option<WindowSurfaceId>,
        focused_existing: bool,
    },
    /// The previously open primary window vetoed closing (e.g., unsaved edits).
    CancelledByPrevious { keeper: WindowSurfaceId },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DashboardHideActions {
    pub hide_primary: Option<WindowSurfaceId>,
    pub hide_children: Vec<WindowSurfaceId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DashboardRestoreActions {
    pub restore_primary: Option<WindowSurfaceId>,
    pub restore_children: Vec<WindowSurfaceId>,
}

impl WindowCoordinator {
    pub const fn new() -> Self {
        Self {
            groups: FlyoutGroupCoordinator::new(),
            dashboard_visible: false,
            active_primary: None,
            hidden_primary_with_dashboard: None,
            hidden_children_with_dashboard: Vec::new(),
            quick_gaming_visible: false,
        }
    }

    pub const fn dashboard_visible(&self) -> bool {
        self.dashboard_visible
    }

    pub const fn active_primary(&self) -> Option<WindowSurfaceId> {
        self.active_primary
    }

    pub const fn quick_gaming_visible(&self) -> bool {
        self.quick_gaming_visible
    }

    fn dismiss_quick_gaming_if_needed(&mut self) -> bool {
        let mut should_dismiss = false;
        self.groups.prepare_show_group_a(|| {
            should_dismiss = true;
        });
        if should_dismiss {
            let dismissed = self.quick_gaming_visible;
            self.quick_gaming_visible = false;
            let _ = self.groups.quick_gaming.begin_hide();
            dismissed
        } else {
            false
        }
    }

    pub fn show_dashboard(&mut self) -> (bool, DashboardRestoreActions) {
        let dismissed_quick = self.dismiss_quick_gaming_if_needed();
        let _ = self.groups.dashboard.begin_show();
        self.dashboard_visible = true;

        let restore = DashboardRestoreActions {
            restore_primary: self.hidden_primary_with_dashboard.take(),
            restore_children: std::mem::take(&mut self.hidden_children_with_dashboard),
        };
        (dismissed_quick, restore)
    }

    pub fn hide_dashboard(
        &mut self,
        open_owned_children: &[WindowSurfaceId],
    ) -> DashboardHideActions {
        let was_visible = self.dashboard_visible;
        let _ = self.groups.dashboard.begin_hide();
        self.dashboard_visible = false;
        if let Some(primary) = self.active_primary {
            self.hidden_primary_with_dashboard = Some(primary);
            if !open_owned_children.is_empty() || was_visible {
                self.hidden_children_with_dashboard = open_owned_children.to_vec();
            }
            DashboardHideActions {
                hide_primary: Some(primary),
                hide_children: self.hidden_children_with_dashboard.clone(),
            }
        } else {
            self.hidden_primary_with_dashboard = None;
            self.hidden_children_with_dashboard.clear();
            DashboardHideActions::default()
        }
    }

    pub fn show_quick_gaming(&mut self) -> DashboardHideActions {
        let actions = if self.dashboard_visible {
            self.hide_dashboard(&[])
        } else {
            DashboardHideActions::default()
        };
        let _ = self.groups.quick_gaming.begin_show();
        self.quick_gaming_visible = true;
        actions
    }

    pub fn hide_quick_gaming(&mut self) {
        let _ = self.groups.quick_gaming.begin_hide();
        self.quick_gaming_visible = false;
    }

    pub fn open_primary_subwindow<F>(
        &mut self,
        target: WindowSurfaceId,
        mut can_close_previous: F,
    ) -> OpenPrimaryOutcome
    where
        F: FnMut(WindowSurfaceId) -> bool,
    {
        debug_assert!(
            spec_for(target).is_primary_subwindow,
            "{target:?} is not marked as a primary feature subwindow"
        );
        if self.active_primary == Some(target) {
            let dismissed_quick_gaming = self.dismiss_quick_gaming_if_needed();
            self.hidden_primary_with_dashboard = None;
            self.hidden_children_with_dashboard.clear();
            return OpenPrimaryOutcome::Opened {
                target,
                dismissed_quick_gaming,
                closed_previous: None,
                focused_existing: true,
            };
        }

        let mut closed_previous = None;
        if let Some(prev) = self.active_primary {
            if !can_close_previous(prev) {
                return OpenPrimaryOutcome::CancelledByPrevious { keeper: prev };
            }
            closed_previous = Some(prev);
        }

        let dismissed_quick_gaming = self.dismiss_quick_gaming_if_needed();

        self.hidden_primary_with_dashboard = None;
        self.hidden_children_with_dashboard.clear();
        self.active_primary = Some(target);
        OpenPrimaryOutcome::Opened {
            target,
            dismissed_quick_gaming,
            closed_previous,
            focused_existing: false,
        }
    }

    /// Closing a primary subwindow independently never closes the Dashboard.
    pub fn notify_primary_closed(&mut self, id: WindowSurfaceId) {
        if self.active_primary == Some(id) {
            self.active_primary = None;
        }
        if self.hidden_primary_with_dashboard == Some(id) {
            self.hidden_primary_with_dashboard = None;
            self.hidden_children_with_dashboard.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_single_primary_subwindow_and_cancel_veto() {
        let mut c = WindowCoordinator::new();
        let _ = c.show_dashboard();

        let o1 = c.open_primary_subwindow(WindowSurfaceId::FanCurve, |_| true);
        assert_eq!(
            o1,
            OpenPrimaryOutcome::Opened {
                target: WindowSurfaceId::FanCurve,
                dismissed_quick_gaming: false,
                closed_previous: None,
                focused_existing: false
            }
        );

        // Veto closing FanCurve with unsaved edits.
        let o2 = c.open_primary_subwindow(WindowSurfaceId::Settings, |_| false);
        assert_eq!(
            o2,
            OpenPrimaryOutcome::CancelledByPrevious {
                keeper: WindowSurfaceId::FanCurve
            }
        );
        assert_eq!(c.active_primary(), Some(WindowSurfaceId::FanCurve));

        // Allow closing FanCurve when switching to Settings.
        let o3 = c.open_primary_subwindow(WindowSurfaceId::Settings, |_| true);
        assert_eq!(
            o3,
            OpenPrimaryOutcome::Opened {
                target: WindowSurfaceId::Settings,
                dismissed_quick_gaming: false,
                closed_previous: Some(WindowSurfaceId::FanCurve),
                focused_existing: false
            }
        );
        assert_eq!(c.active_primary(), Some(WindowSurfaceId::Settings));

        // Closing Settings never hides Dashboard.
        c.notify_primary_closed(WindowSurfaceId::Settings);
        assert!(c.dashboard_visible());
        assert_eq!(c.active_primary(), None);
    }

    #[test]
    fn syncs_primary_and_owned_children_visibility_with_dashboard_and_group_b() {
        let mut c = WindowCoordinator::new();
        let _ = c.show_dashboard();
        let _ = c.open_primary_subwindow(WindowSurfaceId::Games, |_| true);

        let hidden = c.hide_dashboard(&[WindowSurfaceId::GameConfig]);
        assert_eq!(hidden.hide_primary, Some(WindowSurfaceId::Games));
        assert_eq!(hidden.hide_children, vec![WindowSurfaceId::GameConfig]);

        let (dismissed_q, restored) = c.show_dashboard();
        assert!(!dismissed_q);
        assert_eq!(restored.restore_primary, Some(WindowSurfaceId::Games));
        assert_eq!(restored.restore_children, vec![WindowSurfaceId::GameConfig]);

        let hid_for_quick = c.show_quick_gaming();
        assert_eq!(hid_for_quick.hide_primary, Some(WindowSurfaceId::Games));
        assert!(c.quick_gaming_visible());

        let (dismissed_q2, _) = c.show_dashboard();
        assert!(dismissed_q2);
        assert!(!c.quick_gaming_visible());
    }

    #[test]
    fn dismissing_quick_gaming_advances_session_and_veto_preserves_it() {
        let mut c = WindowCoordinator::new();
        let _ = c.show_dashboard();
        let _ = c.open_primary_subwindow(WindowSurfaceId::FanCurve, |_| true);
        let _ = c.show_quick_gaming();
        let quick_rev = c.groups.quick_gaming.revision();
        assert!(!c.groups.quick_gaming.is_hidden());

        // Vetoing switch must not tear down QuickGaming.
        let veto = c.open_primary_subwindow(WindowSurfaceId::Settings, |_| false);
        assert_eq!(
            veto,
            OpenPrimaryOutcome::CancelledByPrevious {
                keeper: WindowSurfaceId::FanCurve
            }
        );
        assert!(c.quick_gaming_visible());
        assert_eq!(c.groups.quick_gaming.revision(), quick_rev);

        // Showing Dashboard dismisses QuickGaming and invalidates its old revision.
        let (dismissed, _) = c.show_dashboard();
        assert!(dismissed);
        assert!(c.groups.quick_gaming.is_hidden());
        assert_ne!(c.groups.quick_gaming.revision(), quick_rev);
        assert!(!c.groups.quick_gaming.can_auto_hide(quick_rev));
    }

    #[test]
    fn repeated_hide_while_hidden_does_not_drop_saved_children() {
        let mut c = WindowCoordinator::new();
        let _ = c.show_dashboard();
        let _ = c.open_primary_subwindow(WindowSurfaceId::Games, |_| true);
        let _ = c.hide_dashboard(&[WindowSurfaceId::GameConfig]);
        let second = c.hide_dashboard(&[]);
        assert_eq!(second.hide_children, vec![WindowSurfaceId::GameConfig]);
        let (_, restored) = c.show_dashboard();
        assert_eq!(restored.restore_children, vec![WindowSurfaceId::GameConfig]);
    }
}
