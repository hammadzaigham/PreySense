//! CPU max-frequency baseline resolution matching `ProcessorPolicyDisplayHelper.cs`.
//! Saved caps use `None` to follow the baseline and `Some(0)` for an explicit Unlimited.

/// Per-core inputs, read off the UI thread like `WindowsProcessorPolicy.ReadBaseline`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrequencyBaseline {
    /// Base frequency: the slider's left end.
    pub hardware_min_mhz: Option<u32>,
    /// One-core turbo frequency. Unlimited sits one 50 MHz stop to its right.
    pub hardware_max_mhz: Option<u32>,
    /// AC value in the editable overlay, else the active scheme (`0` = Unlimited).
    pub effective_ac: Option<u32>,
    /// The original value while PreySense owns the setting, else `effective_ac`.
    pub windows_baseline_ac: Option<u32>,
    /// Set only while the baseline comes from Intel EPO with an OEM reference.
    pub epo: Option<EpoFrequencyReference>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EpoFrequencyReference {
    pub ac_value: Option<u32>,
    /// `IsDynamic && (AcMin != AcMax || AcDistinctValues.Count > 1)`.
    pub dynamic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedFrequency {
    pub display_mhz: u32,
    pub is_overridden: bool,
    /// Committing this value clears the override. `None` for dynamic EPO baselines.
    pub auto_clear_mhz: Option<u32>,
}

fn system_baseline(b: &FrequencyBaseline) -> (u32, bool) {
    match b.epo {
        Some(epo) => (
            b.effective_ac
                .or(b.windows_baseline_ac)
                .or(epo.ac_value)
                .unwrap_or(0),
            epo.dynamic,
        ),
        None => (b.windows_baseline_ac.or(b.effective_ac).unwrap_or(0), false),
    }
}

fn resolve(inherited: u32, dynamic: bool, explicit: Option<u32>) -> ResolvedFrequency {
    ResolvedFrequency {
        display_mhz: explicit.unwrap_or(inherited),
        is_overridden: explicit.is_some(),
        auto_clear_mhz: (!dynamic).then_some(inherited),
    }
}

pub fn resolve_mode(b: &FrequencyBaseline, explicit: Option<u32>) -> ResolvedFrequency {
    let (inherited, dynamic) = system_baseline(b);
    resolve(inherited, dynamic, explicit)
}

/// `mode_mhz` is the selected mode's cap, only when that mode applies its policy.
pub fn resolve_game(
    b: &FrequencyBaseline,
    mode_mhz: Option<u32>,
    game: Option<u32>,
) -> ResolvedFrequency {
    let (inherited, dynamic) = mode_mhz.map_or_else(|| system_baseline(b), |m| (m, false));
    resolve(inherited, dynamic, game)
}

pub fn frequency_override(mhz: u32, auto_clear_mhz: Option<u32>) -> Option<u32> {
    (auto_clear_mhz != Some(mhz)).then_some(mhz)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_follows_windows_baseline_and_clears_when_matched() {
        let unknown = FrequencyBaseline::default();
        let r = resolve_mode(&unknown, None);
        assert_eq!((r.display_mhz, r.is_overridden, r.auto_clear_mhz), (0, false, Some(0)));
        assert_eq!(frequency_override(0, r.auto_clear_mhz), None);
        assert_eq!(frequency_override(4200, r.auto_clear_mhz), Some(4200));

        let capped = FrequencyBaseline {
            effective_ac: Some(3600),
            windows_baseline_ac: Some(3000),
            ..Default::default()
        };
        let r = resolve_mode(&capped, None);
        assert_eq!((r.display_mhz, r.auto_clear_mhz), (3000, Some(3000)));
        // Unlimited is an explicit override while Windows caps the core.
        assert_eq!(frequency_override(0, r.auto_clear_mhz), Some(0));
        let r = resolve_mode(&capped, Some(0));
        assert_eq!((r.display_mhz, r.is_overridden), (0, true));
    }

    #[test]
    fn epo_baseline_prefers_effective_value_and_dynamic_never_auto_clears() {
        let epo = FrequencyBaseline {
            windows_baseline_ac: Some(3000),
            epo: Some(EpoFrequencyReference {
                ac_value: Some(2800),
                dynamic: false,
            }),
            ..Default::default()
        };
        assert_eq!(resolve_mode(&epo, None).display_mhz, 3000);
        let only_oem = FrequencyBaseline {
            epo: epo.epo,
            ..Default::default()
        };
        assert_eq!(resolve_mode(&only_oem, None).display_mhz, 2800);
        let dynamic = FrequencyBaseline {
            effective_ac: Some(3400),
            epo: Some(EpoFrequencyReference {
                ac_value: Some(2800),
                dynamic: true,
            }),
            ..Default::default()
        };
        let r = resolve_mode(&dynamic, None);
        assert_eq!((r.display_mhz, r.auto_clear_mhz), (3400, None));
        assert_eq!(frequency_override(3400, r.auto_clear_mhz), Some(3400));
    }

    #[test]
    fn game_inherits_the_applied_mode_cap_before_the_system_baseline() {
        let capped = FrequencyBaseline {
            windows_baseline_ac: Some(3000),
            ..Default::default()
        };
        let r = resolve_game(&capped, Some(4400), None);
        assert_eq!((r.display_mhz, r.auto_clear_mhz), (4400, Some(4400)));
        assert_eq!(frequency_override(4400, r.auto_clear_mhz), None);
        assert_eq!(frequency_override(0, r.auto_clear_mhz), Some(0));
        let r = resolve_game(&capped, None, Some(3800));
        assert_eq!((r.display_mhz, r.is_overridden, r.auto_clear_mhz), (3800, true, Some(3000)));
    }
}
