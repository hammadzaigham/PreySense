//! Per-source Windows power mode with the legacy overlay fallback used by C#.
use super::*;
use preysense_core::cpu::windows_policy::{
    OVERLAY_EFFICIENCY_GUID, OVERLAY_PERFORMANCE_GUID, PowerSchemeStore, PowrProfSchemeStore,
};

pub(super) fn default_for(mode: PowerMode) -> WindowsPowerMode {
    match mode {
        PowerMode::Eco | PowerMode::Quiet => WindowsPowerMode::Efficiency,
        PowerMode::Balanced => WindowsPowerMode::Balanced,
        PowerMode::Performance | PowerMode::Turbo => WindowsPowerMode::Performance,
    }
}

fn overlay(mode: WindowsPowerMode) -> Option<u128> {
    match mode {
        WindowsPowerMode::Efficiency => Some(OVERLAY_EFFICIENCY_GUID),
        WindowsPowerMode::Balanced => Some(0),
        WindowsPowerMode::Performance => Some(OVERLAY_PERFORMANCE_GUID),
        WindowsPowerMode::Unchanged => None,
    }
}

fn select(
    target: u128,
    read: impl Fn() -> Option<Result<u128, u32>>,
    write: impl FnOnce() -> Option<u32>,
    fallback: impl FnOnce() -> bool,
) -> bool {
    match read() {
        None => return fallback(),
        Some(Ok(value)) if value == target => return true,
        _ => {}
    }
    match write() {
        Some(0) => read() == Some(Ok(target)),
        None | Some(50 | 120) => fallback(),
        _ => false,
    }
}

pub(super) fn apply(
    mode: PowerMode,
    choice: Option<WindowsPowerMode>,
    source: PowerSourceKind,
) -> bool {
    let Some(target) = overlay(choice.unwrap_or_else(|| default_for(mode))) else {
        return true;
    };
    let fallback = || {
        let store = PowrProfSchemeStore::new();
        store.effective_overlay_scheme() == Some(target)
            || (PowrProfSchemeStore::set_active_overlay_scheme(target) == Some(0)
                && store.effective_overlay_scheme() == Some(target))
    };
    if source == PowerSourceKind::Unknown {
        return fallback();
    }
    let ac = source == PowerSourceKind::Ac;
    select(
        target,
        || PowrProfSchemeStore::user_configured_power_mode(ac),
        || PowrProfSchemeStore::set_user_configured_power_mode(ac, target),
        fallback,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_mode_defaults_match_acer_and_unchanged_skips_selection() {
        assert_eq!(
            overlay(default_for(PowerMode::Eco)),
            Some(OVERLAY_EFFICIENCY_GUID)
        );
        assert_eq!(
            overlay(default_for(PowerMode::Quiet)),
            Some(OVERLAY_EFFICIENCY_GUID)
        );
        assert_eq!(overlay(default_for(PowerMode::Balanced)), Some(0));
        assert_eq!(
            overlay(default_for(PowerMode::Performance)),
            Some(OVERLAY_PERFORMANCE_GUID)
        );
        assert_eq!(
            overlay(default_for(PowerMode::Turbo)),
            Some(OVERLAY_PERFORMANCE_GUID)
        );
        assert_eq!(overlay(WindowsPowerMode::Unchanged), None);
    }

    #[test]
    fn no_redundant_set_or_fallback_after_failed_verification() {
        assert!(select(1, || Some(Ok(1)), || panic!(), || panic!()));
        assert!(!select(1, || Some(Ok(2)), || Some(0), || panic!()));
        assert!(!select(1, || Some(Ok(2)), || Some(5), || panic!()));
        assert!(select(1, || None, || panic!(), || true));
        for code in [50, 120] {
            assert!(select(1, || Some(Ok(2)), || Some(code), || true));
        }
        let value = std::cell::Cell::new(2);
        assert!(select(
            1,
            || Some(Ok(value.get())),
            || {
                value.set(1);
                Some(0)
            },
            || panic!()
        ));
    }
}
