//! Slider debounce state machine (`SliderDebounce.cs`, 150 ms) and cross-source
//! Fn brightness duplicate filter (`FnBrightnessEventFilter.cs`, 100 ms).

use std::sync::Mutex;

pub const SLIDER_DEBOUNCE_DELAY_MS: i64 = 150;
pub const FN_BRIGHTNESS_DEDUP_WINDOW_MS: i64 = 100;

/// Coalesces user slider changes while delivering immediate draft feedback.
/// Programmatic refreshes cancel any pending stale draft.
#[derive(Debug, Default)]
pub struct SliderDebounceState {
    dragging: bool,
    pending: Option<(f64, f64)>, // (initial_old, latest_new)
    deadline_ms: Option<i64>,
}

impl SliderDebounceState {
    pub const fn new() -> Self {
        Self {
            dragging: false,
            pending: None,
            deadline_ms: None,
        }
    }

    pub fn set_dragging(&mut self, dragging: bool, now_ms: i64) -> Option<(f64, f64)> {
        let was_dragging = self.dragging;
        self.dragging = dragging;
        if was_dragging && !dragging {
            return self.flush();
        }
        if dragging {
            self.deadline_ms = None;
        } else if self.pending.is_some() {
            self.deadline_ms = Some(now_ms.saturating_add(SLIDER_DEBOUNCE_DELAY_MS));
        }
        None
    }

    /// Records a user-initiated slider change; returns the draft pair immediately.
    pub fn queue_user_change(&mut self, old_value: f64, new_value: f64, now_ms: i64) -> (f64, f64) {
        let first_old = self.pending.map(|(o, _)| o).unwrap_or(old_value);
        self.pending = Some((first_old, new_value));
        self.deadline_ms = if self.dragging {
            None
        } else {
            Some(now_ms.saturating_add(SLIDER_DEBOUNCE_DELAY_MS))
        };
        (old_value, new_value)
    }

    /// Supersedes any pending user draft when a profile/binding refresh arrives.
    pub fn cancel_for_programmatic_update(&mut self) {
        self.pending = None;
        self.deadline_ms = None;
    }

    pub fn poll_commit(&mut self, now_ms: i64) -> Option<(f64, f64)> {
        if self.dragging {
            return None;
        }
        if let Some(deadline) = self.deadline_ms
            && now_ms >= deadline
        {
            return self.flush();
        }
        None
    }

    pub fn flush(&mut self) -> Option<(f64, f64)> {
        self.deadline_ms = None;
        self.pending.take()
    }

    pub const fn next_deadline_ms(&self) -> Option<i64> {
        self.deadline_ms
    }
}

#[derive(Debug, Default)]
struct BrightnessFilterInner {
    last_source: Option<&'static str>,
    last_direction: i32,
    last_at_ms: i64,
}

#[derive(Debug, Default)]
pub struct FnBrightnessEventFilter {
    inner: Mutex<BrightnessFilterInner>,
}

impl FnBrightnessEventFilter {
    pub const fn new() -> Self {
        Self {
            inner: Mutex::new(BrightnessFilterInner {
                last_source: None,
                last_direction: 0,
                last_at_ms: 0,
            }),
        }
    }

    pub fn accept(&self, source: &'static str, direction: i32, now_ms: i64) -> bool {
        if direction == 0 {
            return false;
        }
        let mut s = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(prev) = s.last_source
            && prev != source
            && s.last_direction == direction
            && now_ms
                .checked_sub(s.last_at_ms)
                .is_some_and(|d| (0..FN_BRIGHTNESS_DEDUP_WINDOW_MS).contains(&d))
        {
            return false;
        }
        s.last_source = Some(source);
        s.last_direction = direction;
        s.last_at_ms = now_ms;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_drag_and_commits_on_release_or_timeout() {
        let mut s = SliderDebounceState::new();
        let _ = s.set_dragging(true, 100);
        assert_eq!(s.queue_user_change(45.0, 50.0, 110), (45.0, 50.0));
        assert_eq!(s.queue_user_change(50.0, 65.0, 150), (50.0, 65.0));
        assert_eq!(s.poll_commit(500), None);
        assert_eq!(s.set_dragging(false, 520), Some((45.0, 65.0)));

        let _ = s.queue_user_change(65.0, 70.0, 600);
        assert_eq!(s.poll_commit(749), None);
        assert_eq!(s.poll_commit(750), Some((65.0, 70.0)));

        let _ = s.queue_user_change(70.0, 80.0, 800);
        s.cancel_for_programmatic_update();
        assert_eq!(s.flush(), None);
    }

    #[test]
    fn suppresses_cross_source_brightness_echo_within_100ms() {
        let f = FnBrightnessEventFilter::new();
        assert!(f.accept("HID", 1, 1000));
        assert!(!f.accept("Keyboard", 1, 1050));
        assert!(!f.accept("Noise", 0, 1060));
        assert!(!f.accept("Keyboard", 1, 1070));
        assert!(f.accept("Keyboard", 1, 1100));
        assert!(f.accept("HID", -1, 1120));
        assert!(f.accept("Keyboard", -1, i64::MAX));
        assert!(f.accept("HID", -1, i64::MIN));
    }
}
