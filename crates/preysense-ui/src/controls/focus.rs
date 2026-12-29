//! Global input-modality tracker matching `DashboardNavigationFocus.cs`.
//!
//! Ensures keyboard/controller focus outlines appear only during explicit
//! keyboard or controller navigation gestures, while mouse, touch, stylus,
//! programmatic focus, and window activation clear the ring immediately.

use std::time::{Duration, Instant};

/// Gesture window during which a focus change counts as keyboard/controller-initiated.
pub const NAVIGATION_GESTURE_WINDOW: Duration = Duration::from_millis(100);

/// Win32 virtual-key subset used for navigation modality checks.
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
    CtrlF,
    Alt,
    Other,
}

impl NavigationKey {
    pub fn from_vk(vk: u16, ctrl_down: bool) -> Self {
        if ctrl_down && vk == b'F' as u16 {
            return Self::CtrlF;
        }
        match vk {
            0x09 => Self::Tab,
            0x26 => Self::Up,
            0x28 => Self::Down,
            0x25 => Self::Left,
            0x27 => Self::Right,
            0x24 => Self::Home,
            0x23 => Self::End,
            0x21 => Self::PageUp,
            0x22 => Self::PageDown,
            0x75 => Self::F6,
            0x12 => Self::Alt,
            _ => Self::Other,
        }
    }
}

/// Tracks whether the keyboard/controller focus ring should be displayed.
#[derive(Debug, Default)]
pub struct InputModalityTracker {
    keyboard_navigation_active: bool,
    navigation_active_until: Option<Instant>,
    pointer_button_down: bool,
}

impl InputModalityTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_keyboard_navigation_active(&self) -> bool {
        self.keyboard_navigation_active
    }

    /// Pointer, touch, or stylus press immediately clears keyboard focus modality.
    pub fn on_pointer_down(&mut self) -> bool {
        self.pointer_button_down = true;
        self.navigation_active_until = None;
        self.set_active(false)
    }

    pub fn on_pointer_up(&mut self) {
        self.pointer_button_down = false;
    }

    /// Key press activates keyboard focus ring except text-cursor navigation inside text boxes.
    pub fn on_key_down(
        &mut self,
        key: NavigationKey,
        is_text_input_focused: bool,
        now: Instant,
    ) -> bool {
        let is_nav = match key {
            NavigationKey::CtrlF => true,
            NavigationKey::Left
            | NavigationKey::Right
            | NavigationKey::Home
            | NavigationKey::End
                if is_text_input_focused =>
            {
                false
            }
            NavigationKey::Other => false,
            _ => true,
        };
        if !is_nav {
            return false;
        }
        self.navigation_active_until = Some(now + NAVIGATION_GESTURE_WINDOW);
        self.set_active(true)
    }

    /// Explicit controller input sets keyboard focus modality.
    pub fn on_controller_navigation(&mut self, now: Instant) -> bool {
        self.navigation_active_until = Some(now + NAVIGATION_GESTURE_WINDOW);
        self.set_active(true)
    }

    /// Handles focus arrival; programmatic or pointer-initiated focus clears the ring.
    pub fn on_focus_acquired(&mut self, now: Instant) -> bool {
        if self.pointer_button_down {
            self.navigation_active_until = None;
            return self.set_active(false);
        }
        match self.navigation_active_until {
            Some(until) if now <= until => false,
            _ => {
                self.navigation_active_until = None;
                self.set_active(false)
            }
        }
    }

    /// Window activation/deactivation clears stale focus rings.
    pub fn reset_for_window_activation(&mut self) -> bool {
        self.pointer_button_down = false;
        self.navigation_active_until = None;
        self.set_active(false)
    }

    fn set_active(&mut self, active: bool) -> bool {
        let changed = self.keyboard_navigation_active != active;
        self.keyboard_navigation_active = active;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_and_programmatic_focus_clear_keyboard_ring() {
        let mut tracker = InputModalityTracker::new();
        let t0 = Instant::now();
        assert!(!tracker.is_keyboard_navigation_active());

        // Tab activates keyboard navigation ring.
        assert!(tracker.on_key_down(NavigationKey::Tab, false, t0));
        assert!(tracker.is_keyboard_navigation_active());
        tracker.on_focus_acquired(t0 + Duration::from_millis(20));
        assert!(tracker.is_keyboard_navigation_active());

        // Mouse click immediately clears it.
        assert!(tracker.on_pointer_down());
        assert!(!tracker.is_keyboard_navigation_active());
        tracker.on_focus_acquired(t0 + Duration::from_millis(25));
        assert!(!tracker.is_keyboard_navigation_active());
        tracker.on_pointer_up();

        // Programmatic focus after gesture window clears it.
        tracker.on_key_down(NavigationKey::Down, false, t0);
        assert!(tracker.is_keyboard_navigation_active());
        tracker.on_focus_acquired(t0 + Duration::from_millis(250));
        assert!(!tracker.is_keyboard_navigation_active());

        // Window activation resets ring.
        tracker.on_controller_navigation(t0);
        assert!(tracker.is_keyboard_navigation_active());
        tracker.reset_for_window_activation();
        assert!(!tracker.is_keyboard_navigation_active());
    }

    #[test]
    fn arrow_keys_inside_text_input_do_not_trigger_focus_ring() {
        let mut tracker = InputModalityTracker::new();
        let t0 = Instant::now();
        assert!(!tracker.on_key_down(NavigationKey::Left, true, t0));
        assert!(!tracker.on_key_down(NavigationKey::Home, true, t0));
        assert!(!tracker.is_keyboard_navigation_active());
        assert!(tracker.on_key_down(NavigationKey::CtrlF, true, t0));
        assert!(tracker.is_keyboard_navigation_active());
    }
}
