//! Read immutable CPU limits once, and refresh Windows policy on each tuning visit.
use super::*;
use crate::views_hw::mode_settings::frequency::{EpoFrequencyReference, FrequencyBaseline};
use preysense_core::cpu::windows_policy::{
    MAX_FREQUENCY_CLASS1_GUID, MAX_FREQUENCY_CLASS2_GUID, MAX_FREQUENCY_GUID,
    OVERLAY_EFFICIENCY_GUID, OVERLAY_PERFORMANCE_GUID, PowerSchemeStore, PowrProfSchemeStore,
};
use preysense_driver::epo::{IntelDttConfigCodec, IntelEpoOverrideService};

#[derive(Clone, Copy)]
pub(super) struct Probe {
    hybrid: bool,
    limits: CpuTurboFrequencyLimits,
    baselines: [FrequencyBaseline; 2],
}

fn read_policy(
    store: &dyn PowerSchemeStore,
    snapshot: Option<&ProcessorPolicySnapshot>,
    hybrid: bool,
    has_class2: bool,
    limits: CpuTurboFrequencyLimits,
    epo: impl FnOnce() -> [Option<EpoFrequencyReference>; 2],
) -> [FrequencyBaseline; 2] {
    let mut rows = [
        FrequencyBaseline {
            hardware_min_mhz: limits.performance_base_mhz,
            hardware_max_mhz: limits.performance_mhz,
            ..Default::default()
        },
        FrequencyBaseline {
            hardware_min_mhz: limits.efficiency_base_mhz,
            hardware_max_mhz: limits.efficiency_mhz,
            ..Default::default()
        },
    ];
    let Some(active) = store.active_scheme().filter(|s| *s != 0) else {
        return rows;
    };
    let overlay = store.effective_overlay_scheme().filter(|&s| {
        s != active && matches!(s, OVERLAY_EFFICIENCY_GUID | OVERLAY_PERFORMANCE_GUID)
    });
    let mut need_epo = [false; 2];
    for (i, row) in rows.iter_mut().enumerate() {
        if i == 1 && !hybrid {
            break;
        }
        let setting = if has_class2 {
            if i == 0 {
                MAX_FREQUENCY_CLASS2_GUID
            } else {
                MAX_FREQUENCY_CLASS1_GUID
            }
        } else if hybrid && i == 0 {
            MAX_FREQUENCY_CLASS1_GUID
        } else {
            MAX_FREQUENCY_GUID
        };
        let read = |s| store.read_ac_dc(s, setting).map(|value| (s, value));
        let current = overlay.and_then(read).or_else(|| read(active));
        need_epo[i] = true;
        if let Some((scheme, (ac, dc))) = current {
            let (owned_ac, owned_dc) = snapshot
                .and_then(|s| s.entries.get(&(scheme, setting)))
                .copied()
                .unwrap_or_default();
            let orig_ac = owned_ac.filter(|v| v.applied == ac || v.prior_applied == Some(ac));
            let orig_dc = owned_dc.filter(|v| v.applied == dc || v.prior_applied == Some(dc));
            row.effective_ac = Some(ac);
            row.windows_baseline_ac = Some(orig_ac.map_or(ac, |v| v.original));
            need_epo[i] = scheme == active && orig_ac.is_none() && orig_dc.is_none();
        }
    }
    if need_epo.contains(&true) && store.is_intel_epo_active() {
        let refs = epo();
        for i in 0..2 {
            if need_epo[i] {
                rows[i].epo = refs[i];
            }
        }
    }
    rows
}

fn epo_refs(
    service: &IntelEpoOverrideService,
    hybrid: bool,
) -> Option<[Option<EpoFrequencyReference>; 2]> {
    let id = IntelDttConfigCodec::get_current_platform_cpu_id()?;
    let data = std::fs::read(service.find_installed_driver_store_epo_config()?).ok()?;
    let (_, refs) = IntelDttConfigCodec::try_read_oem_epo_references(&data, &id)?;
    let lookup = |key: &str| {
        refs.get(key).map(|r| EpoFrequencyReference {
            ac_value: r.ac_value.and_then(|v| u32::try_from(v).ok()),
            dynamic: r.is_dynamic && (r.ac_min != r.ac_max || r.ac_distinct_values.len() > 1),
        })
    };
    let p = lookup("FrequencyCapCore");
    let e = lookup("FrequencyCapAtom");
    Some(if hybrid { [p, e] } else { [e.or(p), None] })
}

fn limits_complete(limits: CpuTurboFrequencyLimits, hybrid: bool) -> bool {
    limits.performance_base_mhz.is_some()
        && limits.performance_mhz.is_some()
        && (!hybrid || (limits.efficiency_base_mhz.is_some() && limits.efficiency_mhz.is_some()))
}

impl AppRuntimeCore {
    pub(super) fn request_frequency_limits(&mut self) {
        if self.frequency_limits_rx.is_some() || self.simulate_mode {
            return;
        }
        self.ensure_backend_identity();
        let service = self.build_intel_epo_override_service();
        let cached = self
            .frequency_limits
            .filter(|probe| limits_complete(probe.limits, probe.hybrid))
            .map(|probe| probe.limits);
        let snapshot = self.session_policy.clone().or_else(|| {
            self.store.read(|cfg| {
                processor_snapshot::snapshot_from_state(
                    cfg.session.processor_policy_snapshot.as_ref(),
                )
            })
        });
        if let HardwareBackendSlot::Production { runtime, .. } = &mut self.backend {
            self.frequency_limits_rx = Some(runtime.query(move |rt| {
                let limits = cached.unwrap_or_else(|| {
                    let driver = rt.ensure_driver_and_acpi().map(|(driver, _)| driver);
                    preysense_core::cpu::windows_policy::cpu_frequency_limits(
                        driver
                            .as_deref()
                            .map(|d| d as &dyn preysense_driver::driver_abi::CpuDriverBackend),
                    )
                });
                let topo = processor_snapshot::cpu_topology();
                let hybrid = topo.is_hybrid();
                let has_class2 = topo.has_class2();
                let baselines = read_policy(
                    &PowrProfSchemeStore::new(),
                    snapshot.as_ref(),
                    hybrid,
                    has_class2,
                    limits,
                    || epo_refs(&service, hybrid).unwrap_or_default(),
                );
                Probe {
                    limits,
                    hybrid,
                    baselines,
                }
            }));
        }
    }

    pub(super) fn sync_frequency_limits(&self) {
        let ([p, e], hybrid) = self
            .frequency_limits
            .map(|data| (data.baselines, data.hybrid))
            .unwrap_or_default();
        if let Some(win) = self.windows.game_config.as_ref().filter(|w| w.is_visible()) {
            let modes = self.store.read(|cfg| {
                PowerMode::ALL.map(|mode| {
                    let key = mode_config_key(mode);
                    let mut ov = Overrides::from_mode(cfg.profiles.mode(key));
                    if let Some(factory) = self.cached_factory_limits.as_ref() {
                        if (ov.pl1.is_none() || ov.pl2.is_none())
                            && let Some(fl) = factory
                                .factory_mode_limits
                                .iter()
                                .find(|e| e.mode.eq_ignore_ascii_case(key))
                        {
                            ov.pl1 = ov.pl1.or(fl.pl1_watts.filter(|&w| w > 0).map(|w| w as u32));
                            ov.pl2 = ov.pl2.or(fl.pl2_watts.filter(|&w| w > 0).map(|w| w as u32));
                        }
                        if ov.tau.is_none()
                            && let Some((_, Some(t))) = factory
                                .factory_mode_tau_seconds
                                .iter()
                                .find(|(m, _)| m.eq_ignore_ascii_case(key))
                                .filter(|(_, t)| t.is_some_and(|v| v > 0))
                        {
                            ov.tau = Some(*t as u32);
                        }
                    }
                    ov
                })
            });
            win.with_view_mut(|v| {
                v.set_cpu_frequency_baselines(
                    p,
                    e,
                    self.frequency_limits.is_none() || hybrid,
                    modes,
                )
            });
            win.sync_height_to_content();
            win.invalidate();
        }
        if self.frequency_limits.is_none() {
            return;
        }
        if let Some(win) = self
            .windows
            .mode_settings
            .as_ref()
            .filter(|w| w.is_visible())
        {
            win.with_view_mut(|v| {
                v.tuning.hybrid_cpu = hybrid;
                v.tuning.set_cpu_frequency_baselines(p, e);
                v.tuning.sync_locale(&HwViewContext {
                    locale: self.locale,
                    ..Default::default()
                });
            });
            win.sync_height_to_content();
            win.invalidate();
        }
        if let Some(win) = self
            .windows
            .quick_gaming
            .as_ref()
            .filter(|w| w.is_visible())
        {
            win.with_view_mut(|v| v.set_cpu_frequency_baselines(p, e, hybrid));
            win.sync_height_to_content();
            win.invalidate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_complete_requires_all_fields_for_topology() {
        let non_hybrid_partial = CpuTurboFrequencyLimits {
            performance_base_mhz: None,
            performance_mhz: Some(5000),
            efficiency_base_mhz: None,
            efficiency_mhz: None,
        };
        assert!(!limits_complete(non_hybrid_partial, false));

        let non_hybrid_full = CpuTurboFrequencyLimits {
            performance_base_mhz: Some(2400),
            performance_mhz: Some(5000),
            efficiency_base_mhz: None,
            efficiency_mhz: None,
        };
        assert!(limits_complete(non_hybrid_full, false));
        assert!(!limits_complete(non_hybrid_full, true));

        let hybrid_missing_e_base = CpuTurboFrequencyLimits {
            performance_base_mhz: Some(2400),
            performance_mhz: Some(5000),
            efficiency_base_mhz: None,
            efficiency_mhz: Some(3800),
        };
        assert!(!limits_complete(hybrid_missing_e_base, true));

        let hybrid_missing_e_max = CpuTurboFrequencyLimits {
            performance_base_mhz: Some(2400),
            performance_mhz: Some(5000),
            efficiency_base_mhz: Some(1800),
            efficiency_mhz: None,
        };
        assert!(!limits_complete(hybrid_missing_e_max, true));

        let hybrid_full = CpuTurboFrequencyLimits {
            performance_base_mhz: Some(2400),
            performance_mhz: Some(5000),
            efficiency_base_mhz: Some(1800),
            efficiency_mhz: Some(3800),
        };
        assert!(limits_complete(hybrid_full, true));
    }
}
