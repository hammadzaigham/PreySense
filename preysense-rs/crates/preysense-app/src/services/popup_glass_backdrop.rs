//! Desktop Acrylic for transient popup HWNDs. Read `allows_transparency` before
//! creating each window, then forward opened, layout and closed notifications.
//! The host owns the HWND and must report closure before destroying or reusing it.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use preysense_platform::windows::Win32::Foundation::HWND;
use preysense_ui::theme::ThemeTokens;
use preysense_ui::window::{BackdropApplyReport, BackdropMode, apply_dwm_attributes};

thread_local! {
    // A theme refresh can only touch popups on the calling UI thread.
    static POPUPS: RefCell<Vec<Weak<PopupState>>> = const { RefCell::new(Vec::new()) };
}

#[derive(Debug, Default)]
struct PopupState {
    enabled: Cell<bool>,
    glass: Cell<bool>,
    light: Cell<bool>,
    layered: Cell<bool>,
    hwnd: Cell<Option<HWND>>,
    pending_layout: Cell<bool>,
}

impl PopupState {
    fn configure(&self, theme: &ThemeTokens) {
        // ThemeTokens::resolve already gates Glass on is_glass_backdrop_supported.
        self.glass.set(theme.is_glass_active);
        self.light.set(theme.is_light);
        if self.hwnd.get().is_none() {
            self.layered.set(!self.glass.get());
        }
    }

    fn acrylic_hwnd(&self) -> Option<HWND> {
        self.hwnd
            .get()
            .filter(|_| self.enabled.get() && self.glass.get() && !self.layered.get())
    }
}

/// Refresh even closed popups so their first opening uses the correct style.
pub fn refresh_theme(theme: &ThemeTokens) {
    refresh_with(theme, apply_dwm_attributes);
}

fn refresh_with(
    theme: &ThemeTokens,
    mut apply: impl FnMut(HWND, BackdropMode, bool) -> BackdropApplyReport,
) {
    // Release the registry borrow before calling DWM, which may reenter the UI.
    let popups = POPUPS.with(|list| list.borrow().clone());
    for popup in popups.iter().filter_map(Weak::upgrade) {
        if !popup.enabled.get() {
            continue;
        }
        popup.configure(theme);
        popup.pending_layout.set(false);
        if let Some(hwnd) = popup.acrylic_hwnd() {
            apply(hwnd, BackdropMode::GlassAcrylic, theme.is_light);
        }
    }
}

/// Per-popup registration. The original host shadow stays owned here while
/// Glass suppresses it, including when the child arrives after registration.
#[derive(Debug)]
pub struct PopupGlassBackdrop<S> {
    state: Rc<PopupState>,
    shadow: Option<S>,
}

impl<S> PopupGlassBackdrop<S> {
    pub fn new(theme: &ThemeTokens, shadow: Option<S>) -> Self {
        let popup = Self {
            state: Rc::default(),
            shadow,
        };
        popup.set_enabled(true, theme);
        popup
    }

    pub fn set_enabled(&self, enabled: bool, theme: &ThemeTokens) {
        if self.state.enabled.replace(enabled) == enabled {
            return;
        }
        self.state.pending_layout.set(false);
        if enabled {
            self.state.configure(theme);
            POPUPS.with(|list| list.borrow_mut().push(Rc::downgrade(&self.state)));
        } else {
            self.unregister();
        }
    }

    fn unregister(&self) {
        let _ = POPUPS.try_with(|list| {
            list.borrow_mut()
                .retain(|entry| entry.as_ptr() != Rc::as_ptr(&self.state));
        });
    }

    pub fn allows_transparency(&self) -> bool {
        self.state.layered.get()
    }

    pub fn set_host_shadow(&mut self, shadow: Option<S>) {
        // A later layout pass can report the already-suppressed effect. Keep
        // the first saved shadow until the host can display it again.
        if !self.state.glass.get() || self.shadow.is_none() {
            self.shadow = shadow;
        }
    }

    pub fn host_shadow(&self) -> Option<&S> {
        self.shadow.as_ref().filter(|_| !self.state.glass.get())
    }

    /// Returns whether the host should schedule a single post-layout apply.
    pub fn opened(&self, hwnd: HWND) -> bool {
        if hwnd.is_invalid() {
            self.closed();
            return false;
        }
        self.state.hwnd.set(Some(hwnd));
        let pending = self.state.acrylic_hwnd().is_some();
        self.state.pending_layout.set(pending);
        pending
    }

    pub fn on_layout(&self, hwnd: HWND) -> Option<BackdropApplyReport> {
        self.layout_with(hwnd, apply_dwm_attributes)
    }

    fn layout_with(
        &self,
        hwnd: HWND,
        apply: impl FnOnce(HWND, BackdropMode, bool) -> BackdropApplyReport,
    ) -> Option<BackdropApplyReport> {
        if self.state.acrylic_hwnd() != Some(hwnd) || !self.state.pending_layout.replace(false) {
            return None;
        }
        Some(apply(
            hwnd,
            BackdropMode::GlassAcrylic,
            self.state.light.get(),
        ))
    }

    pub fn closed(&self) {
        self.state.hwnd.set(None);
        self.state.pending_layout.set(false);
        if self.state.enabled.get() {
            self.state.layered.set(!self.state.glass.get());
        }
    }
}

impl<S> Drop for PopupGlassBackdrop<S> {
    fn drop(&mut self) {
        // Unregister only. Never destroy or call DWM on a borrowed popup HWND.
        self.unregister();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_contracts::domain::ApplicationTheme;

    fn theme(theme: ApplicationTheme) -> ThemeTokens {
        ThemeTokens::resolve(theme, None, None, true)
    }

    // Synthetic handles are passed only to injected backends.
    fn hwnd(id: usize) -> HWND {
        HWND(std::ptr::without_provenance_mut(id))
    }

    const APPLIED: BackdropApplyReport = BackdropApplyReport {
        rounded_corners: true,
        dark_mode: true,
        material_applied: true,
        fell_back_to_solid: false,
    };

    fn unexpected(_: HWND, _: BackdropMode, _: bool) -> BackdropApplyReport {
        panic!("DWM should not be called")
    }

    #[test]
    fn closed_popup_tracks_theme_before_first_open_and_preserves_shadow_identity() {
        let dark = theme(ApplicationTheme::Dark);
        let glass = theme(ApplicationTheme::Glass);
        let shadow = Rc::new(());
        let popup = PopupGlassBackdrop::new(&dark, Some(shadow.clone()));
        assert!(popup.allows_transparency());
        assert!(Rc::ptr_eq(popup.host_shadow().unwrap(), &shadow));
        refresh_theme(&glass);
        assert!(!popup.allows_transparency());
        assert!(popup.host_shadow().is_none());
        refresh_theme(&dark);
        assert!(popup.allows_transparency());
        assert!(Rc::ptr_eq(popup.host_shadow().unwrap(), &shadow));
        popup.set_enabled(false, &dark);
        refresh_theme(&glass);
        assert!(popup.allows_transparency());
        assert!(Rc::ptr_eq(popup.host_shadow().unwrap(), &shadow));
    }

    #[test]
    fn layered_window_keeps_its_style_until_recreation_and_late_shadow_is_restored() {
        let dark = theme(ApplicationTheme::Dark);
        let glass = theme(ApplicationTheme::Glass);
        let mut popup = PopupGlassBackdrop::new(&dark, None);
        assert!(!popup.opened(hwnd(1)));
        refresh_with(&glass, unexpected);
        assert!(popup.allows_transparency());
        popup.set_host_shadow(Some("shadow"));
        assert!(popup.host_shadow().is_none());
        popup.set_host_shadow(None);
        popup.set_host_shadow(Some("replacement"));
        assert_eq!(popup.layout_with(hwnd(1), unexpected), None);
        popup.closed();
        assert!(!popup.allows_transparency());
        assert!(popup.opened(hwnd(2)));
        refresh_with(&dark, unexpected);
        assert_eq!(popup.host_shadow(), Some(&"shadow"));
        assert!(!popup.allows_transparency());
        assert_eq!(popup.layout_with(hwnd(2), unexpected), None);
        popup.closed();
        assert!(popup.allows_transparency());
    }

    #[test]
    fn queued_layout_is_one_shot_and_cannot_apply_to_stale_windows() {
        let glass = theme(ApplicationTheme::Glass);
        let popup = PopupGlassBackdrop::new(&glass, Some(()));
        assert!(popup.opened(hwnd(1)));
        popup.closed();
        assert_eq!(popup.layout_with(hwnd(1), unexpected), None);
        assert!(popup.opened(hwnd(2)));
        assert_eq!(popup.layout_with(hwnd(1), unexpected), None);
        let fallback = BackdropApplyReport {
            material_applied: false,
            fell_back_to_solid: true,
            ..APPLIED
        };
        let report = popup.layout_with(hwnd(2), |window, mode, light| {
            assert_eq!(
                (window, mode, light),
                (hwnd(2), BackdropMode::GlassAcrylic, false)
            );
            fallback
        });
        assert_eq!(report, Some(fallback));
        assert_eq!(popup.layout_with(hwnd(2), unexpected), None);
        refresh_with(&glass, |window, mode, light| {
            assert_eq!(
                (window, mode, light),
                (hwnd(2), BackdropMode::GlassAcrylic, false)
            );
            APPLIED
        });
    }

    #[test]
    fn unsupported_glass_and_missing_hwnd_never_request_acrylic() {
        let unsupported = ThemeTokens::resolve(ApplicationTheme::Glass, None, None, false);
        let popup = PopupGlassBackdrop::new(&unsupported, Some(()));
        assert!(popup.allows_transparency());
        assert!(popup.host_shadow().is_some());
        assert!(!popup.opened(hwnd(1)));
        refresh_with(&unsupported, unexpected);
        popup.closed();
        let glass = theme(ApplicationTheme::Glass);
        refresh_with(&glass, unexpected);
        assert!(!popup.opened(HWND::default()));
        assert_eq!(popup.on_layout(HWND::default()), None);
        refresh_with(&glass, unexpected);
    }

    #[test]
    fn disable_cancels_layout_and_reenable_registers_exactly_once() {
        let glass = theme(ApplicationTheme::Glass);
        let popup = PopupGlassBackdrop::new(&glass, Some(()));
        assert!(popup.opened(hwnd(1)));
        popup.set_enabled(false, &glass);
        assert_eq!(popup.layout_with(hwnd(1), unexpected), None);
        refresh_with(&glass, unexpected);
        popup.set_enabled(true, &glass);
        popup.set_enabled(true, &glass);
        let mut calls = Vec::new();
        refresh_with(&glass, |window, mode, light| {
            calls.push((window, mode, light));
            APPLIED
        });
        assert_eq!(calls, [(hwnd(1), BackdropMode::GlassAcrylic, false)]);
        drop(popup);
        POPUPS.with(|list| assert!(list.borrow().is_empty()));
        refresh_with(&glass, unexpected);
    }

    #[test]
    fn refresh_is_thread_local_and_allows_reentrant_teardown() {
        let glass = theme(ApplicationTheme::Glass);
        let first = PopupGlassBackdrop::new(&glass, Some(()));
        let mut second = Some(PopupGlassBackdrop::new(&glass, Some(())));
        assert!(first.opened(hwnd(1)));
        assert!(second.as_ref().unwrap().opened(hwnd(2)));
        std::thread::spawn(|| refresh_with(&theme(ApplicationTheme::Dark), unexpected))
            .join()
            .unwrap();
        assert!(first.host_shadow().is_none());
        let mut calls = Vec::new();
        refresh_with(&glass, |window, _, _| {
            calls.push(window);
            drop(second.take());
            APPLIED
        });
        assert_eq!(calls, [hwnd(1)]);
        assert_eq!(first.layout_with(hwnd(1), unexpected), None);
    }
}
