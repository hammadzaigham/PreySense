//! Flyout visibility session, Group A/B mutual exclusion, and nestable
//! auto-hide suppression matching `WindowVisibilitySession.cs` and `AutoHideScope.cs`.

use std::sync::atomic::{AtomicIsize, Ordering};

#[derive(Debug)]
pub struct WindowVisibilitySession {
    revision: u64,
    is_hidden: bool,
    is_opening: bool,
    is_closing: bool,
    has_had_foreground: bool,
}

impl Default for WindowVisibilitySession {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowVisibilitySession {
    pub const fn new() -> Self {
        Self {
            revision: 0,
            is_hidden: true,
            is_opening: false,
            is_closing: false,
            has_had_foreground: false,
        }
    }

    pub const fn revision(&self) -> u64 {
        self.revision
    }

    pub const fn is_hidden(&self) -> bool {
        self.is_hidden
    }

    pub const fn is_opening(&self) -> bool {
        self.is_opening
    }

    pub const fn is_closing(&self) -> bool {
        self.is_closing
    }

    pub fn begin_hide(&mut self) -> bool {
        if self.is_hidden && !self.is_opening {
            return false;
        }
        self.is_hidden = true;
        self.is_opening = false;
        self.is_closing = true;
        self.has_had_foreground = false;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn complete_hide(&mut self, revision: u64) {
        if revision == self.revision {
            self.is_closing = false;
        }
    }

    pub fn begin_show(&mut self) -> u64 {
        self.is_hidden = false;
        self.is_closing = false;
        self.is_opening = true;
        self.has_had_foreground = false;
        self.revision = self.revision.wrapping_add(1);
        self.revision
    }

    pub fn complete_show(&mut self, revision: u64) {
        if revision == self.revision {
            self.is_opening = false;
        }
    }

    pub fn record_foreground(&mut self, application_foreground: Option<bool>) {
        if !self.is_hidden && application_foreground == Some(true) {
            self.has_had_foreground = true;
        }
    }

    pub fn can_auto_hide(&self, revision: u64) -> bool {
        revision == self.revision && !self.is_hidden && !self.is_opening && !self.is_closing
    }

    pub fn should_auto_hide(
        &mut self,
        revision: u64,
        application_foreground: Option<bool>,
        require_prior_foreground: bool,
    ) -> bool {
        if revision != self.revision {
            return false;
        }
        self.record_foreground(application_foreground);
        self.can_auto_hide(revision)
            && (!require_prior_foreground || self.has_had_foreground)
            && application_foreground == Some(false)
    }
}

/// Coordinates mutually exclusive Group A (Dashboard and primary feature subwindow)
/// and Group B (Game Launcher / Game Tuning flyouts).
#[derive(Debug, Default)]
pub struct FlyoutGroupCoordinator {
    pub dashboard: WindowVisibilitySession,
    pub quick_gaming: WindowVisibilitySession,
}

impl FlyoutGroupCoordinator {
    pub const fn new() -> Self {
        Self {
            dashboard: WindowVisibilitySession::new(),
            quick_gaming: WindowVisibilitySession::new(),
        }
    }

    pub fn prepare_show_group_a<F: FnOnce()>(&self, dismiss_quick_gaming: F) {
        if !self.quick_gaming.is_hidden() || self.quick_gaming.is_closing() {
            dismiss_quick_gaming();
        }
    }

    pub fn prepare_show_group_b<F: FnOnce()>(&self, hide_group_a: F) {
        hide_group_a();
    }
}

/// Per-coordinator nestable auto-hide suppression (avoids global static test interference
/// while preserving `AutoHideScope` semantics).
#[derive(Debug, Default)]
pub struct AutoHideScope {
    depth: AtomicIsize,
}

impl AutoHideScope {
    pub const fn new() -> Self {
        Self {
            depth: AtomicIsize::new(0),
        }
    }

    pub fn is_suppressed(&self) -> bool {
        self.depth.load(Ordering::Acquire) > 0
    }

    pub fn enter(&self) -> AutoHideGuard<'_> {
        self.depth.fetch_add(1, Ordering::AcqRel);
        AutoHideGuard { scope: self }
    }

    pub fn enter_with_exit_check<F: FnOnce()>(&self, on_exit: F) -> AutoHideCallbackGuard<'_, F> {
        self.depth.fetch_add(1, Ordering::AcqRel);
        AutoHideCallbackGuard {
            scope: self,
            on_exit: Some(on_exit),
        }
    }
}

#[derive(Debug)]
pub struct AutoHideGuard<'a> {
    scope: &'a AutoHideScope,
}

impl Drop for AutoHideGuard<'_> {
    fn drop(&mut self) {
        self.scope.depth.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Debug)]
pub struct AutoHideCallbackGuard<'a, F: FnOnce()> {
    scope: &'a AutoHideScope,
    on_exit: Option<F>,
}

impl<F: FnOnce()> Drop for AutoHideCallbackGuard<'_, F> {
    fn drop(&mut self) {
        let prev = self.scope.depth.fetch_sub(1, Ordering::AcqRel);
        if prev == 1
            && let Some(cb) = self.on_exit.take()
        {
            cb();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_session_suppresses_stale_revisions_and_requires_foreground() {
        let mut session = WindowVisibilitySession::new();
        assert!(session.is_hidden());
        assert!(!session.begin_hide());

        let r1 = session.begin_show();
        assert!(session.is_opening());
        assert!(!session.should_auto_hide(r1, Some(false), true));

        session.complete_show(r1);
        assert!(!session.is_opening());
        // Must not hide before receiving foreground when require_prior_foreground is true.
        assert!(!session.should_auto_hide(r1, Some(false), true));
        session.record_foreground(Some(true));
        assert!(session.should_auto_hide(r1, Some(false), true));

        // Stale revision is ignored after hide/show cycle.
        assert!(session.begin_hide());
        let r2 = session.begin_show();
        session.complete_show(r2);
        assert!(!session.should_auto_hide(r1, Some(false), false));
    }

    #[test]
    fn nested_auto_hide_scope_fires_callback_only_on_outermost_drop() {
        let scope = AutoHideScope::new();
        let exited = std::cell::Cell::new(0u32);
        {
            let _g1 = scope.enter_with_exit_check(|| exited.set(exited.get() + 1));
            assert!(scope.is_suppressed());
            {
                let _g2 = scope.enter();
                assert!(scope.is_suppressed());
            }
            assert!(scope.is_suppressed());
            assert_eq!(exited.get(), 0);
        }
        assert!(!scope.is_suppressed());
        assert_eq!(exited.get(), 1);
    }
}
