//! Global input-modality focus tracker matching `DashboardNavigationFocus.cs`.
//! Focus rings are shown only for keyboard/controller navigation, never on
//! pointer clicks, programmatic focus, or window activation.

pub const NAVIGATION_GESTURE_WINDOW_MS: i64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavigationKey {
    Tab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F6,
    System,
    CtrlF,
    Other,
}

#[derive(Debug, Default)]
pub struct NavigationFocusTracker {
    active: bool,
    active_until_ms: i64,
}

impl NavigationFocusTracker {
    pub const fn new() -> Self {
        Self {
            active: false,
            active_until_ms: 0,
        }
    }

    pub const fn is_keyboard_navigation_active(&self) -> bool {
        self.active
    }

    pub fn on_pointer_down(&mut self) -> bool {
        self.active_until_ms = 0;
        self.set_active(false)
    }

    pub fn on_window_activation_changed(&mut self) -> bool {
        self.active_until_ms = 0;
        self.set_active(false)
    }

    pub fn on_controller_navigation(&mut self, now_ms: i64) -> bool {
        self.active_until_ms = now_ms.saturating_add(NAVIGATION_GESTURE_WINDOW_MS);
        self.set_active(true)
    }

    pub fn on_key_down(&mut self, key: NavigationKey, in_text_input: bool, now_ms: i64) -> bool {
        if key == NavigationKey::CtrlF {
            self.active_until_ms = now_ms.saturating_add(NAVIGATION_GESTURE_WINDOW_MS);
            return self.set_active(true);
        }
        if in_text_input
            && matches!(
                key,
                NavigationKey::Left
                    | NavigationKey::Right
                    | NavigationKey::Home
                    | NavigationKey::End
            )
        {
            return false;
        }
        if key != NavigationKey::Other {
            self.active_until_ms = now_ms.saturating_add(NAVIGATION_GESTURE_WINDOW_MS);
            return self.set_active(true);
        }
        false
    }

    pub fn on_got_focus(&mut self, any_mouse_button_down: bool, now_ms: i64) -> bool {
        if any_mouse_button_down {
            self.active_until_ms = 0;
            return self.set_active(false);
        }
        if now_ms > self.active_until_ms {
            return self.set_active(false);
        }
        false
    }

    fn set_active(&mut self, next: bool) -> bool {
        if self.active == next {
            false
        } else {
            self.active = next;
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_keyboard_vs_pointer_and_window_activation() {
        let mut t = NavigationFocusTracker::new();
        assert!(!t.is_keyboard_navigation_active());
        assert!(t.on_key_down(NavigationKey::Tab, false, 100));
        assert!(t.is_keyboard_navigation_active());
        assert!(!t.on_got_focus(false, 150));
        assert!(t.is_keyboard_navigation_active());
        assert!(t.on_got_focus(false, 250));
        assert!(!t.is_keyboard_navigation_active());

        assert!(t.on_controller_navigation(300));
        assert!(t.on_window_activation_changed());
        assert!(!t.is_keyboard_navigation_active());

        assert!(!t.on_key_down(NavigationKey::Left, true, 400));
        assert!(t.on_key_down(NavigationKey::CtrlF, true, 410));
        assert!(t.on_pointer_down());
        assert!(!t.is_keyboard_navigation_active());
    }
}
