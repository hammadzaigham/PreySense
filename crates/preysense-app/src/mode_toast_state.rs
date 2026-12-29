//! Non-activating transient `ModeToastWindow` state machine matching `DESIGN.md`.

pub const MODE_TOAST_DURATION_MS: u64 = 1600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeToastState {
    pub visible: bool,
    pub label: String,
    pub icon_key: &'static str,
    expires_at_ms: Option<u64>,
}

impl Default for ModeToastState {
    fn default() -> Self {
        Self::new()
    }
}

impl ModeToastState {
    pub const fn new() -> Self {
        Self {
            visible: false,
            label: String::new(),
            icon_key: "",
            expires_at_ms: None,
        }
    }

    pub fn show(&mut self, label: impl Into<String>, icon_key: &'static str, now_ms: u64) {
        self.label = label.into();
        self.icon_key = icon_key;
        self.visible = true;
        self.expires_at_ms = Some(now_ms.saturating_add(MODE_TOAST_DURATION_MS));
    }

    pub fn tick(&mut self, now_ms: u64) -> bool {
        if let Some(deadline) = self.expires_at_ms
            && now_ms >= deadline
        {
            self.hide();
            return true;
        }
        false
    }

    pub fn hide(&mut self) {
        self.visible = false;
        self.expires_at_ms = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expires_and_restarts_cleanly() {
        let mut t = ModeToastState::new();
        t.show("Turbo", "flame", 1000);
        assert!(t.visible);
        assert!(!t.tick(2599));
        t.show("Balanced", "gauge", 2000);
        assert!(!t.tick(3000));
        assert!(t.tick(3600));
        assert!(!t.visible);
    }
}
