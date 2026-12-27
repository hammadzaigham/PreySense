//! Reconcile one window's standard shortcuts on its owning thread.

use preysense_config::schema::{HotkeyPreferences, SparseField};

use crate::hotkey_capture::KeyboardShortcut;
use crate::hotkey_codes::HotkeyAction;
use crate::tray_host::GlobalHotkeyRegistry;

pub trait HotkeyBackend {
    /// A rejected change must restore the old target and any displaced owner.
    fn try_set(
        &mut self,
        action: HotkeyAction,
        shortcut: KeyboardShortcut,
        conflict_owner: Option<HotkeyAction>,
    ) -> bool;
    fn unregister_action(&mut self, action: HotkeyAction);
}

impl HotkeyBackend for GlobalHotkeyRegistry {
    fn try_set(
        &mut self,
        action: HotkeyAction,
        shortcut: KeyboardShortcut,
        conflict_owner: Option<HotkeyAction>,
    ) -> bool {
        GlobalHotkeyRegistry::try_set(self, action, Some(shortcut), conflict_owner)
    }
    fn unregister_action(&mut self, action: HotkeyAction) {
        GlobalHotkeyRegistry::unregister_action(self, action);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum HotkeySyncError {
    Invalid(HotkeyAction),
    Duplicate {
        action: HotkeyAction,
        conflict_owner: HotkeyAction,
    },
    Unavailable(HotkeyAction),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct HotkeySyncReport {
    pub registered: Vec<HotkeyAction>,
    pub unregistered: Vec<HotkeyAction>,
    pub errors: Vec<HotkeySyncError>,
}

#[derive(Debug, Default)]
pub struct HotkeyHostSync {
    active: Vec<(HotkeyAction, KeyboardShortcut)>,
}

impl HotkeyHostSync {
    pub fn shortcut_for(&self, action: HotkeyAction) -> Option<KeyboardShortcut> {
        self.active
            .iter()
            .find(|(a, _)| *a == action)
            .map(|&(_, key)| key)
    }

    fn owner(&self, key: KeyboardShortcut) -> Option<HotkeyAction> {
        self.active.iter().find(|(_, k)| *k == key).map(|&(a, _)| a)
    }

    pub fn sync_from_preferences(
        &mut self,
        prefs: &HotkeyPreferences,
        backend: &mut dyn HotkeyBackend,
    ) -> HotkeySyncReport {
        use HotkeyAction::*;
        let mut report = HotkeySyncReport::default();
        let mut pending = Vec::new();
        for (action, field) in [
            (Dashboard, &prefs.dashboard),
            (Games, &prefs.games),
            (Overlay, &prefs.overlay),
            (Eco, &prefs.eco),
            (Quiet, &prefs.quiet),
            (Balanced, &prefs.balanced),
            (Performance, &prefs.performance),
            (Turbo, &prefs.turbo),
            (ModeKey, &prefs.mode_key),
        ] {
            if let SparseField::Value(raw) = field
                && !raw.trim().is_empty()
            {
                if let Some(key) = KeyboardShortcut::parse(raw) {
                    pending.push((action, key));
                    continue;
                }
                report.errors.push(HotkeySyncError::Invalid(action));
            }
            if self.shortcut_for(action).is_some() {
                backend.unregister_action(action);
                self.active.retain(|&(a, _)| a != action);
                report.unregistered.push(action);
            }
        }

        // Reserve unchanged bindings even when a duplicate comes first in the file.
        // Otherwise the first configured action wins. Never evict a duplicate's old key.
        let mut claimed: Vec<_> = pending
            .iter()
            .filter(|&&(action, key)| self.shortcut_for(action) == Some(key))
            .map(|&(action, key)| (key, action))
            .collect();
        pending.retain(|&(action, key)| {
            if let Some(&(_, conflict_owner)) = claimed.iter().find(|&&(k, _)| k == key) {
                if action != conflict_owner {
                    report.errors.push(HotkeySyncError::Duplicate {
                        action,
                        conflict_owner,
                    });
                }
                return false;
            }
            claimed.push((key, action));
            true
        });

        // Move to free keys first so a reassignment chain needs no temporary
        // unregistration. Only a cycle (e.g. a swap) needs an explicit transfer.
        while !pending.is_empty() {
            let index = pending
                .iter()
                .position(|&(_, key)| {
                    self.owner(key)
                        .is_none_or(|owner| !pending.iter().any(|&(a, _)| a == owner))
                })
                .unwrap_or(0);
            let (action, key) = pending.remove(index);
            let owner = self.owner(key);
            if let Some(conflict_owner) = owner
                && !pending.iter().any(|&(a, _)| a == conflict_owner)
            {
                report.errors.push(HotkeySyncError::Duplicate {
                    action,
                    conflict_owner,
                });
            } else if backend.try_set(action, key, owner) {
                self.active
                    .retain(|&(a, _)| a != action && Some(a) != owner);
                self.active.push((action, key));
                report.registered.push(action);
            } else {
                report.errors.push(HotkeySyncError::Unavailable(action));
            }
        }
        report
    }

    pub fn unregister_all(&mut self, backend: &mut dyn HotkeyBackend) {
        for (action, _) in self.active.drain(..) {
            backend.unregister_action(action);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use HotkeyAction::*;

    #[derive(Default)]
    struct Fake {
        calls: Vec<(HotkeyAction, Option<KeyboardShortcut>, Option<HotkeyAction>)>,
        reject: bool,
    }

    impl HotkeyBackend for Fake {
        fn try_set(
            &mut self,
            action: HotkeyAction,
            shortcut: KeyboardShortcut,
            owner: Option<HotkeyAction>,
        ) -> bool {
            self.calls.push((action, Some(shortcut), owner));
            !self.reject
        }
        fn unregister_action(&mut self, action: HotkeyAction) {
            self.calls.push((action, None, None));
        }
    }

    fn key(s: &str) -> SparseField<String> {
        SparseField::Value(s.to_owned())
    }

    #[test]
    fn registers_all_nine_once_and_cleans_up_once() {
        let mut prefs = HotkeyPreferences {
            dashboard: key("Ctrl+D"),
            games: key("Ctrl+G"),
            overlay: key("Ctrl+O"),
            eco: key("Ctrl+E"),
            quiet: key("Ctrl+Q"),
            balanced: key("Ctrl+B"),
            performance: key("Ctrl+P"),
            turbo: key("Ctrl+T"),
            mode_key: key("Ctrl+M"),
            ..Default::default()
        };
        let (mut host, mut os) = (HotkeyHostSync::default(), Fake::default());
        let report = host.sync_from_preferences(&prefs, &mut os);
        assert_eq!(
            report.registered,
            [
                Dashboard,
                Games,
                Overlay,
                Eco,
                Quiet,
                Balanced,
                Performance,
                Turbo,
                ModeKey
            ]
        );
        prefs.overlay = key(" ctrl + o ");
        assert_eq!(
            host.sync_from_preferences(&prefs, &mut os),
            HotkeySyncReport::default()
        );
        assert_eq!(os.calls.len(), 9);
        host.unregister_all(&mut os);
        host.unregister_all(&mut os);
        assert_eq!(os.calls.len(), 18);
        assert!(host.active.is_empty());
    }

    #[test]
    fn clears_empty_null_absent_and_invalid_and_binds_overlay_toggle() {
        let (mut host, mut os) = (HotkeyHostSync::default(), Fake::default());
        let prefs = HotkeyPreferences {
            dashboard: key("Ctrl+D"),
            games: key("Ctrl+G"),
            turbo: key("Ctrl+T"),
            eco: key("Ctrl+E"),
            ..Default::default()
        };
        host.sync_from_preferences(&prefs, &mut os);
        let prefs = HotkeyPreferences {
            dashboard: key(" "),
            games: SparseField::Null,
            turbo: key("Win+G"),
            overlay: key("Alt+Shift+O"),
            ..Default::default()
        };
        let report = host.sync_from_preferences(&prefs, &mut os);
        assert_eq!(report.unregistered, [Dashboard, Games, Eco, Turbo]);
        assert_eq!(report.errors, [HotkeySyncError::Invalid(Turbo)]);
        assert_eq!(
            os.calls.last(),
            Some(&(Overlay, KeyboardShortcut::parse("Shift+Alt+O"), None))
        );
        assert_eq!(host.active.len(), 1);
    }

    #[test]
    fn duplicate_preserves_incumbent_and_rejected_change_is_retried() {
        let (mut host, mut os) = (HotkeyHostSync::default(), Fake::default());
        let mut prefs = HotkeyPreferences {
            dashboard: key("Ctrl+D"),
            overlay: key("Ctrl+O"),
            ..Default::default()
        };
        host.sync_from_preferences(&prefs, &mut os);
        prefs.dashboard = key("CTRL+o");
        prefs.games = key("Ctrl+O");
        let report = host.sync_from_preferences(&prefs, &mut os);
        assert_eq!(
            report.errors,
            [
                HotkeySyncError::Duplicate {
                    action: Dashboard,
                    conflict_owner: Overlay
                },
                HotkeySyncError::Duplicate {
                    action: Games,
                    conflict_owner: Overlay
                }
            ]
        );
        assert_eq!(os.calls.len(), 2);
        prefs.dashboard = key("Ctrl+X");
        prefs.games = SparseField::Absent;
        os.reject = true;
        assert_eq!(
            host.sync_from_preferences(&prefs, &mut os).errors,
            [HotkeySyncError::Unavailable(Dashboard)]
        );
        assert_eq!(
            host.shortcut_for(Dashboard),
            KeyboardShortcut::parse("Ctrl+D")
        );
        os.reject = false;
        assert_eq!(
            host.sync_from_preferences(&prefs, &mut os).registered,
            [Dashboard]
        );
    }

    #[test]
    fn first_claim_wins_then_explicit_swap_transfers_the_owner() {
        let (mut host, mut os) = (HotkeyHostSync::default(), Fake::default());
        let mut prefs = HotkeyPreferences {
            dashboard: key("Ctrl+D"),
            games: key("Ctrl+D"),
            ..Default::default()
        };
        assert_eq!(
            host.sync_from_preferences(&prefs, &mut os).errors,
            [HotkeySyncError::Duplicate {
                action: Games,
                conflict_owner: Dashboard
            }]
        );
        prefs.games = key("Ctrl+G");
        host.sync_from_preferences(&prefs, &mut os);
        std::mem::swap(&mut prefs.games, &mut prefs.dashboard);
        assert!(
            host.sync_from_preferences(&prefs, &mut os)
                .errors
                .is_empty()
        );
        assert_eq!(
            os.calls[2],
            (Dashboard, KeyboardShortcut::parse("Ctrl+G"), Some(Games))
        );
        assert_eq!(host.shortcut_for(Games), KeyboardShortcut::parse("Ctrl+D"));
    }
}
