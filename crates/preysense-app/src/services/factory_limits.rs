//! Factory defaults for Tuning and Diagnostics. Never infer defaults from user profiles.

use preysense_config::schema::{
    ConfigurationStore, FACTORY_POWER_LIMIT_MAX_WATTS, FACTORY_POWER_LIMIT_MIN_WATTS,
    FactoryModeRecord, MAX_TAU_SECONDS, PreySenseConfigV5,
};
use preysense_contracts::CalibrationProvenance;
use preysense_core::diagnostics::FactoryModePowerLimit;
use preysense_core::hardware_runtime::HardwareRuntime;
use preysense_driver::driver_abi::{CpuDriverBackend, DriverBackend};
use preysense_driver::eram::{AcerErm4Table, AcpiTableProvider};
use preysense_driver::msr::DriverFactoryCalibration;
use preysense_gpu::power_gate::GpuPowerBaseline;

/// Run on the hardware owner before applying session tuning. Never cycle modes at startup.
pub(crate) fn capture_missing_defaults(
    rt: &mut HardwareRuntime,
    store: &ConfigurationStore,
    measured_at: String,
) -> Result<(), String> {
    let cfg = store.shared_snapshot();
    let identity = rt.coordinator().backend().config();
    let cal = &cfg.calibration;
    let has_static_limits = provenance_matches(cal, identity)
        && cal.factory_static_cpu_pl1_watts.is_some()
        && cal.factory_static_cpu_pl2_watts.is_some();
    if identity.product_name.trim().is_empty()
        || (has_static_limits
            && DriverFactoryCalibration::MODE_LIST
                .iter()
                .all(|&(mode, _)| {
                    cal.factory_defaults.contains_key(mode)
                        || (mode == "Eco" && cal.erm4_gpu_profiles_supported == Some(false))
                }))
    {
        return Ok(());
    }
    let baseline =
        GpuPowerBaseline::verified_saved_watts(rt.cached_gpu_default_power_limit_watts())
            .or_else(|| saved_gpu_baseline_watts(&cfg, identity));
    let (driver, acpi) = rt.ensure_driver_and_acpi().ok_or("driver unavailable")?;
    let mut erm4 = AcerErm4Table::new();
    if erm4.try_resolve(driver.as_ref(), acpi.as_ref()).is_none() {
        return Ok(());
    }
    let capture = DriverFactoryCalibration::capture(
        driver.as_ref(),
        driver.as_ref(),
        acpi.as_ref(),
        &mut erm4,
        baseline,
        None,
        &|| {},
    )?;
    let mut provenance = current_provenance(rt.coordinator().backend().config(), None);
    provenance.measured_at_utc = Some(measured_at);
    store
        .mark_dirty_update(std::time::Instant::now(), |draft| {
            let target = &mut draft.calibration;
            if target.provenance != cal.provenance
                || target.factory_defaults != cal.factory_defaults
                || target.erm4_gpu_profiles_supported != cal.erm4_gpu_profiles_supported
                || target.gpu_base_power_watts != cal.gpu_base_power_watts
                || target.factory_static_cpu_pl1_watts != cal.factory_static_cpu_pl1_watts
                || target.factory_static_cpu_pl2_watts != cal.factory_static_cpu_pl2_watts
            {
                return;
            }
            target.provenance = provenance;
            if !has_static_limits {
                target.factory_static_cpu_pl1_watts = Some(capture.static_cpu_pl1_watts as u32);
                target.factory_static_cpu_pl2_watts = Some(capture.static_cpu_pl2_watts as u32);
            }
            target.erm4_gpu_profiles_supported = Some(capture.captured_gpu_profiles);
            target.gpu_base_power_watts = baseline.map(|w| w as u32);
            target.factory_defaults = capture
                .modes
                .into_iter()
                .map(|m| {
                    (
                        m.mode_name.to_owned(),
                        FactoryModeRecord {
                            cpu_pl1_watts: Some(m.cpu_pl1_watts as u32),
                            cpu_pl2_watts: Some(m.cpu_pl2_watts as u32),
                            tau_seconds: Some(m.tau_seconds as u32),
                            legacy_cpu_boost: m.cpu_boost,
                            gpu_nominal_power_watts: m.gpu_watts.map(|w| w as u32),
                            apply_windows_power_mode: true,
                            ..Default::default()
                        },
                    )
                })
                .collect();
        })
        .map_err(|e| e.to_string())
}

pub(crate) fn provenance_matches(
    calibration: &preysense_config::schema::CalibrationSection,
    runtime: &preysense_core::hardware_runtime::HardwareRuntimeConfig,
) -> bool {
    let p = &calibration.provenance;
    let identity = [
        (p.model.as_deref(), Some(runtime.product_name.as_str())),
        (p.board_product.as_deref(), runtime.board_product.as_deref()),
        (p.bios_version.as_deref(), runtime.bios_version.as_deref()),
        (p.ec_version.as_deref(), runtime.ec_version.as_deref()),
    ];
    identity.into_iter().all(|(saved, live)| {
        saved
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none_or(|s| live.is_some_and(|v| v.trim().eq_ignore_ascii_case(s)))
    })
}

/// The shared static MSR pair is independent of firmware's per-mode MMIO defaults.
pub fn apply_static_floors(
    runtime: &mut preysense_core::hardware_runtime::HardwareRuntimeConfig,
    cfg: &PreySenseConfigV5,
) {
    let c = &cfg.calibration;
    let compatible = provenance_matches(c, runtime);
    let valid = FACTORY_POWER_LIMIT_MIN_WATTS..=FACTORY_POWER_LIMIT_MAX_WATTS;
    let pair = c
        .factory_static_cpu_pl1_watts
        .zip(c.factory_static_cpu_pl2_watts)
        .filter(|(a, b)| compatible && valid.contains(a) && valid.contains(b))
        .map(|(a, b)| (a as i32, b as i32));
    (
        runtime.cpu_static_pl1_floor_watts,
        runtime.cpu_static_pl2_floor_watts,
    ) = pair.unzip();
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FactoryLimits {
    pub factory_mode_limits: Vec<FactoryModePowerLimit>,
    pub factory_mode_tau_seconds: Vec<(String, Option<i32>)>,
    pub factory_mode_limit_source: Option<String>,
    pub apat_diagnostics: Option<preysense_core::diagnostics::DttApatDiagnostics>,
}

/// Returns `true` when `factory_mode_limit_source` is backed by ERM4 (with or
/// without an active Intel DTT `APAT` policy overlay).
pub fn is_erm4_source(source: Option<&str>) -> bool {
    matches!(source, Some("ERM4" | "ERM4 + DTT APAT"))
}

impl FactoryLimits {
    /// The first passive GPU baseline can arrive after the startup CPU capture.
    /// Save only the nominal totals, never user caps or transient DTT policy values.
    pub fn fill_gpu_defaults(&self, cfg: &mut PreySenseConfigV5) {
        if !is_erm4_source(self.factory_mode_limit_source.as_deref())
            || cfg.calibration.erm4_gpu_profiles_supported != Some(true)
        {
            return;
        }
        for row in &self.factory_mode_limits {
            if let Some(record) = cfg.calibration.factory_defaults.get_mut(&row.mode)
                && let Some(watts) = row.gpu_watts.and_then(|w| u32::try_from(w).ok())
            {
                record.gpu_nominal_power_watts = Some(watts);
            }
        }
    }

    pub(crate) fn push(
        &mut self,
        mode: &str,
        pl1: i32,
        pl2: i32,
        tau: i32,
        gpu_watts: Option<i32>,
    ) {
        self.factory_mode_limits.push(FactoryModePowerLimit {
            mode: mode.to_owned(),
            pl1_watts: Some(pl1),
            pl2_watts: Some(pl2),
            gpu_watts,
            tcc_offset_celsius: None,
            prochot_celsius: None,
            raw_pl1_watts: None,
            raw_pl2_watts: None,
            policy_source: None,
        });
        self.factory_mode_tau_seconds
            .push((mode.to_owned(), Some(tau)));
    }

    /// Returns the mode's verified factory PROCHOT activation threshold (`TjMax - TCC offset`),
    /// if the active OEM policy defines a dedicated TCC offset for `mode`.
    pub fn factory_prochot_celsius(&self, mode: &str, tj_max_celsius: i32) -> Option<i32> {
        let row = self
            .factory_mode_limits
            .iter()
            .find(|m| m.mode.eq_ignore_ascii_case(mode))?;
        row.prochot_celsius
            .filter(|&v| v > 0 && v <= tj_max_celsius)
            .or_else(|| {
                row.tcc_offset_celsius
                    .filter(|&off| off >= 0 && off < tj_max_celsius)
                    .map(|off| tj_max_celsius - off)
            })
    }

    /// Fills `prochot_celsius` from `tcc_offset_celsius` once `tj_max_celsius` is known.
    pub fn hydrate_prochot_thresholds(&mut self, tj_max_celsius: i32) {
        for row in &mut self.factory_mode_limits {
            if let Some(off) = row
                .tcc_offset_celsius
                .filter(|&off| off >= 0 && off < tj_max_celsius)
            {
                row.prochot_celsius = Some(tj_max_celsius - off);
            }
        }
    }

    /// Overlays dedicated mode-specific Intel DTT `APAT` policy ceilings onto raw
    /// `ERM4` rows while preserving the raw `ERM4` PL1/PL2 values, TCC offset, and
    /// policy profile name for reports. Modes without a dedicated APAT entry (such
    /// as `Eco`) retain their authoritative `ERM4` limits.
    pub fn apply_dtt_apat(
        &mut self,
        apat: &crate::services::dtt_apat::DttApatTable,
        tj_max_celsius: Option<i32>,
    ) {
        if !is_erm4_source(self.factory_mode_limit_source.as_deref()) {
            return;
        }
        let mut applied_any = false;
        for row in &mut self.factory_mode_limits {
            let Some(profile) = apat.profile_for_mode(&row.mode) else {
                continue;
            };
            let raw_pl1 = row.raw_pl1_watts.or(row.pl1_watts);
            let raw_pl2 = row.raw_pl2_watts.or(row.pl2_watts);
            let next_pl1 = profile.pl1_max_watts.or(raw_pl1);
            let next_pl2 = match (raw_pl2, profile.pl2_watts) {
                (Some(erm4), Some(apat_p2)) => Some(erm4.min(apat_p2)),
                (a, b) => a.or(b),
            };
            row.raw_pl1_watts = raw_pl1;
            row.raw_pl2_watts = raw_pl2;
            row.pl1_watts = next_pl1;
            row.pl2_watts = next_pl2;
            row.tcc_offset_celsius = profile.tcc_offset_celsius;
            row.prochot_celsius = tj_max_celsius
                .zip(profile.tcc_offset_celsius)
                .map(|(tj, off)| tj - off);
            row.policy_source = Some(format!("DTT APAT ({})", profile.profile_name));
            if let Some(tau) = profile.tau_seconds
                && let Some((_, slot)) = self
                    .factory_mode_tau_seconds
                    .iter_mut()
                    .find(|(m, _)| m.eq_ignore_ascii_case(&row.mode))
            {
                *slot = Some(tau);
            }
            applied_any = true;
        }
        if applied_any {
            self.factory_mode_limit_source = Some("ERM4 + DTT APAT".to_owned());
        }
    }
}

/// Returns the persisted NVML baseline TGP if provenance matches and ERM4 GPU
/// profiles are not explicitly marked unsupported. Never touches NVML or wakes the dGPU.
pub fn saved_gpu_baseline_watts(
    cfg: &PreySenseConfigV5,
    runtime: &preysense_core::hardware_runtime::HardwareRuntimeConfig,
) -> Option<i32> {
    let calibration = &cfg.calibration;
    if calibration.erm4_gpu_profiles_supported == Some(false)
        || !provenance_matches(calibration, runtime)
    {
        return None;
    }
    GpuPowerBaseline::verified_saved_watts(
        calibration
            .gpu_base_power_watts
            .and_then(|w| i32::try_from(w).ok()),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuBaselinePersistencePlan {
    /// Persist verified baseline separately from per-mode calculated GPU watts.
    SaveBaseline {
        baseline_watts: u32,
        provenance: CalibrationProvenance,
        clear_stale_calibration: bool,
    },
    /// Clear GPU baseline metadata when calibration confirms ERM4 GPU profiles are absent.
    MarkUnsupported,
}

fn current_provenance(
    runtime: &preysense_core::hardware_runtime::HardwareRuntimeConfig,
    existing: Option<&CalibrationProvenance>,
) -> CalibrationProvenance {
    let norm = |opt: Option<&str>| {
        opt.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    CalibrationProvenance {
        model: norm(Some(runtime.product_name.as_str())),
        board_product: norm(runtime.board_product.as_deref()),
        bios_version: norm(runtime.bios_version.as_deref()),
        ec_version: norm(runtime.ec_version.as_deref()),
        measured_at_utc: existing.and_then(|p| p.measured_at_utc.clone()),
    }
}

/// Computes whether `Calibration.GpuBasePowerWatts` / `Erm4GpuProfilesSupported` should
/// be persisted without mutating `Calibration.FactoryDefaults` per-mode GPU watts.
pub fn plan_gpu_baseline_persistence(
    cfg: &PreySenseConfigV5,
    runtime: &preysense_core::hardware_runtime::HardwareRuntimeConfig,
    observed_baseline: Option<i32>,
    erm4_supported: Option<bool>,
    revalidation_pending: bool,
) -> Option<GpuBaselinePersistencePlan> {
    if runtime.product_name.trim().is_empty() {
        return None;
    }
    let cal = &cfg.calibration;
    if erm4_supported == Some(false) {
        let needs_clear = cal.erm4_gpu_profiles_supported != Some(false)
            || cal.gpu_base_power_watts.is_some();
        return needs_clear.then_some(GpuBaselinePersistencePlan::MarkUnsupported);
    }
    if erm4_supported != Some(true) {
        return None;
    }
    let valid_watts = GpuPowerBaseline::verified_saved_watts(observed_baseline)? as u32;
    let matches = provenance_matches(cal, runtime);
    let has_saved_model = cal
        .provenance
        .model
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let needs_save = !matches
        || !has_saved_model
        || cal.erm4_gpu_profiles_supported != Some(true)
        || cal.gpu_base_power_watts.is_none()
        || (revalidation_pending && cal.gpu_base_power_watts != Some(valid_watts));
    if !needs_save {
        return None;
    }
    Some(GpuBaselinePersistencePlan::SaveBaseline {
        baseline_watts: valid_watts,
        provenance: current_provenance(runtime, matches.then_some(&cal.provenance)),
        clear_stale_calibration: !matches,
    })
}

/// Applies a [`GpuBaselinePersistencePlan`] to `cfg.calibration`.
pub fn apply_gpu_baseline_persistence(
    cfg: &mut PreySenseConfigV5,
    plan: &GpuBaselinePersistencePlan,
) {
    match plan {
        GpuBaselinePersistencePlan::SaveBaseline {
            baseline_watts,
            provenance,
            clear_stale_calibration,
        } => {
            if *clear_stale_calibration {
                cfg.calibration.factory_defaults.clear();
                cfg.calibration.factory_static_cpu_pl1_watts = None;
                cfg.calibration.factory_static_cpu_pl2_watts = None;
            }
            cfg.calibration.provenance = provenance.clone();
            cfg.calibration.erm4_gpu_profiles_supported = Some(true);
            cfg.calibration.gpu_base_power_watts = Some(*baseline_watts);
        }
        GpuBaselinePersistencePlan::MarkUnsupported => {
            cfg.calibration.erm4_gpu_profiles_supported = Some(false);
            cfg.calibration.gpu_base_power_watts = None;
            for record in cfg.calibration.factory_defaults.values_mut() {
                record.gpu_nominal_power_watts = None;
            }
        }
    }
}

/// Match the C# factory calibration contract. Four core modes are required,
/// and platforms without Eco can supply a four-mode MMIO capture.
/// Cached defaults and source metadata are only trusted when provenance matches.
pub fn from_config(
    cfg: &PreySenseConfigV5,
    runtime: &preysense_core::hardware_runtime::HardwareRuntimeConfig,
) -> Option<FactoryLimits> {
    let calibration = &cfg.calibration;
    if !provenance_matches(calibration, runtime) {
        return None;
    }
    let mut limits = FactoryLimits::default();
    let watts = FACTORY_POWER_LIMIT_MIN_WATTS..=FACTORY_POWER_LIMIT_MAX_WATTS;
    let gpu_supported = calibration.erm4_gpu_profiles_supported != Some(false);
    for &(name, _) in DriverFactoryCalibration::MODE_LIST {
        let Some(record) = calibration.factory_defaults.get(name) else {
            if name == "Eco" {
                continue;
            }
            return None;
        };
        let pl1 = record.cpu_pl1_watts.filter(|w| watts.contains(w))?;
        let pl2 = record.cpu_pl2_watts.filter(|w| watts.contains(w))?;
        let tau = record.tau_seconds.filter(|&t| t <= MAX_TAU_SECONDS)?;
        let gpu_watts = if gpu_supported {
            record
                .gpu_power_cap_watts
                .or(record.gpu_nominal_power_watts)
                .and_then(|w| i32::try_from(w).ok())
        } else {
            None
        };
        limits.push(name, pl1 as i32, pl2 as i32, tau as i32, gpu_watts);
    }
    limits.factory_mode_limit_source = calibration
        .erm4_gpu_profiles_supported
        .map(|erm4| if erm4 { "ERM4" } else { "MMIO" }.to_owned());
    Some(limits)
}

/// For the coordinated background worker using an already-open driver.
/// No driver startup, static MSR prerequisite, or live mode capture.
pub fn read_erm4(driver: &DriverBackend, acpi: &dyn AcpiTableProvider) -> Option<FactoryLimits> {
    read_erm4_with_gpu_baseline(driver, acpi, None)
}

/// Same as [`read_erm4`], optionally computing total per-mode GPU watts when a
/// verified GPU baseline TGP is already known (never wakes the dGPU).
pub fn read_erm4_with_gpu_baseline(
    driver: &DriverBackend,
    acpi: &dyn AcpiTableProvider,
    gpu_baseline_watts: Option<i32>,
) -> Option<FactoryLimits> {
    read_erm4_effective(driver, acpi, gpu_baseline_watts, None)
}

/// Reads raw `ERM4` profiles (with optional GPU baseline) and overlays the active
/// Intel DTT `APAT` policy when DTT services are running and unambiguously match
/// `board_product`. Falls back cleanly to raw `ERM4` otherwise.
pub fn read_erm4_effective(
    driver: &DriverBackend,
    acpi: &dyn AcpiTableProvider,
    gpu_baseline_watts: Option<i32>,
    board_product: Option<&str>,
) -> Option<FactoryLimits> {
    if !driver.is_initialized() {
        return None;
    }
    let modes = DriverFactoryCalibration::read_erm4_modes(
        driver,
        acpi,
        &mut AcerErm4Table::new(),
        gpu_baseline_watts,
        None,
    )
    .ok()??;
    let mut limits = FactoryLimits {
        factory_mode_limit_source: Some("ERM4".to_owned()),
        ..Default::default()
    };
    for mode in modes {
        limits.push(
            mode.mode_name,
            mode.cpu_pl1_watts,
            mode.cpu_pl2_watts,
            mode.tau_seconds,
            mode.gpu_watts,
        );
    }
    if let Some(board) = board_product {
        let res = crate::services::dtt_apat::read_active_apat_resolution(Some(board));
        limits.apat_diagnostics = Some(res.diagnostics);
        if let Some(apat) = res.table {
            let tj_max = preysense_driver::msr::CpuProchotReadback::read(driver, None)
                .map(|s| s.tj_max_celsius);
            limits.apply_dtt_apat(&apat, tj_max);
        }
    }
    Some(limits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_driver::driver_abi::{FakeDriverDeviceOps, IOCTL_PHYS_READ};
    use preysense_driver::eram::{ERM4_PHN16S_71_BASE as BASE, NoopAcpiTableProvider};
    use std::sync::{Arc, Mutex};

    #[test]
    fn startup_calibration_repairs_missing_modes_and_survives_restart_without_writes() {
        use preysense_core::hardware_runtime::{HardwareRuntimeFactory, RuntimeSubsystems};
        use preysense_driver::driver_abi::IOCTL_MSR_READ;
        let id = test_runtime();
        let mut sub = RuntimeSubsystems::with_providers(
            Arc::clone(&id.clock),
            Arc::new(preysense_gpu::power_gate::FakePowerStateProvider::with_power_state(None)),
            Arc::new(|| preysense_contracts::PowerSourceKind::Ac),
        );
        let ops = Arc::new(Mutex::new(FakeDriverDeviceOps::new_running()));
        sub.driver = Some(Arc::new(
            DriverBackend::new("PreySenseDriver", ops.clone(), None).unwrap(),
        ));
        let (mut rt, _events) = HardwareRuntimeFactory::open_with_subsystems(id, sub);
        let dir = std::env::temp_dir().join(format!("preysense_factory_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("preysense.json");
        let store = ConfigurationStore::open(&path).unwrap();
        store
            .update(|cfg| {
                cfg.calibration.erm4_gpu_profiles_supported = Some(true);
                cfg.calibration.gpu_base_power_watts = Some(70);
                cfg.profiles.mode_mut("Turbo").tuning.gpu_power_cap_watts =
                    preysense_config::schema::SparseOverride::Value(180);
            })
            .unwrap();
        let original = store.shared_snapshot();
        {
            let mut fake = ops.lock().unwrap();
            fake.msr_registers.insert(0x606, 3);
            fake.msr_registers.insert(0x610, 0x0042846000df82a8);
            fake.seed_physical_bytes(BASE, b"Predator");
            fake.seed_physical_bytes(
                BASE + 0xa0,
                [
                    [25, 45, 56, 140, 0, 0, 25, 255],
                    [35, 65, 56, 140, 15, 0, 35, 255],
                    [35, 75, 56, 140, 15, 15, 35, 255],
                    [35, 85, 56, 140, 15, 30, 35, 255],
                    [25, 45, 56, 50, 0, 0, 25, 255],
                ]
                .as_flattened(),
            );
            fake.seed_physical_bytes(BASE + 0xb8, &[0xff; 7]);
        }
        let time = "2026-12-31T00:00:00Z";
        assert!(capture_missing_defaults(&mut rt, &store, time.into()).is_err());
        assert_eq!(store.shared_snapshot().calibration, original.calibration);
        ops.lock()
            .unwrap()
            .seed_physical_bytes(BASE + 0xb8, &[35, 85, 56, 140, 15, 30, 35, 255]);
        capture_missing_defaults(&mut rt, &store, time.into()).unwrap();
        store.flush().unwrap();
        let reopened = ConfigurationStore::open(&path).unwrap();
        let saved = reopened.shared_snapshot();
        assert_eq!(saved.profiles, original.profiles);
        let cal = &saved.calibration;
        assert_eq!(cal.factory_static_cpu_pl1_watts, Some(85));
        assert_eq!(cal.factory_static_cpu_pl2_watts, Some(140));
        assert_eq!(cal.factory_defaults.len(), 5);
        assert_eq!(cal.factory_defaults["Balanced"].cpu_pl1_watts, Some(65));
        assert_eq!(cal.factory_defaults["Eco"].cpu_pl2_watts, Some(50));
        assert_eq!(
            cal.factory_defaults["Turbo"].gpu_nominal_power_watts,
            Some(115)
        );
        assert_eq!(cal.factory_defaults["Turbo"].gpu_power_cap_watts, None);
        assert!(
            ops.lock()
                .unwrap()
                .recorded_ioctls
                .iter()
                .all(|io| matches!(io.code, IOCTL_PHYS_READ | IOCTL_MSR_READ))
        );
        ops.lock().unwrap().recorded_ioctls.clear();
        capture_missing_defaults(&mut rt, &reopened, time.into()).unwrap();
        assert!(ops.lock().unwrap().recorded_ioctls.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delayed_gpu_baseline_fills_nominal_watts_without_saving_live_cpu_policy() {
        let mut cfg = saved_calibration();
        let id = test_runtime();
        cfg.calibration.erm4_gpu_profiles_supported = Some(true);
        let mut limits = from_config(&cfg, &id).unwrap();
        assert!(
            limits
                .factory_mode_limits
                .iter()
                .all(|row| row.gpu_watts.is_none())
        );
        limits.factory_mode_limit_source = Some("ERM4 + DTT APAT".into());
        for row in &mut limits.factory_mode_limits {
            row.gpu_watts = Some(85);
            row.pl1_watts = Some(55);
        }
        let plan = plan_gpu_baseline_persistence(&cfg, &id, Some(70), Some(true), false).unwrap();
        apply_gpu_baseline_persistence(&mut cfg, &plan);
        limits.fill_gpu_defaults(&mut cfg);
        for row in cfg.calibration.factory_defaults.values() {
            assert_eq!(row.gpu_nominal_power_watts, Some(85));
            assert_eq!(row.gpu_power_cap_watts, None);
            assert_eq!(row.cpu_pl1_watts, Some(310));
        }
    }

    #[test]
    fn static_pair_requires_matching_provenance_and_preserves_factory_values() {
        let mut runtime = preysense_core::hardware_runtime::HardwareRuntimeConfig::new(
            "Predator PHN16S-71",
            std::sync::Arc::new(preysense_contracts::FakeClock::new(0, 0)),
        );
        let mut cfg = saved_calibration();
        cfg.calibration.factory_static_cpu_pl1_watts = Some(85);
        cfg.calibration.factory_static_cpu_pl2_watts = Some(300);
        apply_static_floors(&mut runtime, &cfg);
        assert_eq!(
            (
                runtime.cpu_static_pl1_floor_watts,
                runtime.cpu_static_pl2_floor_watts
            ),
            (Some(85), Some(300))
        );
        cfg.calibration.provenance.bios_version = Some("V1.28".into());
        runtime.bios_version = Some("V1.27".into());
        apply_static_floors(&mut runtime, &cfg);
        assert_eq!(
            (
                runtime.cpu_static_pl1_floor_watts,
                runtime.cpu_static_pl2_floor_watts
            ),
            (None, None)
        );
    }

    fn saved_calibration() -> PreySenseConfigV5 {
        let mut cfg = PreySenseConfigV5::default();
        for (name, tau) in [
            ("Balanced", 28),
            ("Quiet", 0),
            ("Performance", 56),
            ("Turbo", 449),
        ] {
            cfg.calibration.factory_defaults.insert(
                name.to_owned(),
                FactoryModeRecord {
                    cpu_pl1_watts: Some(310),
                    cpu_pl2_watts: Some(290),
                    tau_seconds: Some(tau),
                    ..Default::default()
                },
            );
        }
        cfg
    }

    fn test_runtime() -> preysense_core::hardware_runtime::HardwareRuntimeConfig {
        let mut runtime = preysense_core::hardware_runtime::HardwareRuntimeConfig::new(
            "Predator PHN16S-71",
            std::sync::Arc::new(preysense_contracts::FakeClock::new(0, 0)),
        );
        runtime.board_product = Some("Board-A".into());
        runtime.bios_version = Some("V1.28".into());
        runtime.ec_version = Some("1.08".into());
        runtime
    }

    #[test]
    fn saved_modes_keep_factory_watts_tau_order_and_source() {
        let runtime = test_runtime();
        let mut cfg = saved_calibration();
        let saved = from_config(&cfg, &runtime).unwrap();
        assert_eq!(saved.factory_mode_limit_source, None);
        assert_eq!(saved.factory_mode_limits[0].pl1_watts, Some(310));
        assert_eq!(saved.factory_mode_limits[0].pl2_watts, Some(290));
        assert_eq!(
            saved.factory_mode_tau_seconds,
            [
                ("Quiet".to_owned(), Some(0)),
                ("Balanced".to_owned(), Some(28)),
                ("Performance".to_owned(), Some(56)),
                ("Turbo".to_owned(), Some(449)),
            ]
        );
        cfg.calibration.erm4_gpu_profiles_supported = Some(false);
        assert_eq!(
            from_config(&cfg, &runtime)
                .unwrap()
                .factory_mode_limit_source
                .as_deref(),
            Some("MMIO")
        );
        let eco = cfg.calibration.factory_defaults["Quiet"].clone();
        cfg.calibration.factory_defaults.insert("Eco".into(), eco);
        cfg.calibration.erm4_gpu_profiles_supported = Some(true);
        let saved = from_config(&cfg, &runtime).unwrap();
        assert_eq!(saved.factory_mode_limit_source.as_deref(), Some("ERM4"));
        assert_eq!(saved.factory_mode_limits[0].mode, "Eco");
        assert_eq!(saved.factory_mode_tau_seconds[0].0, "Eco");
    }

    #[test]
    fn from_config_requires_matching_provenance_for_defaults_and_source() {
        let runtime = test_runtime();
        let mut cfg = saved_calibration();
        cfg.calibration.erm4_gpu_profiles_supported = Some(true);
        cfg.calibration.provenance.model = Some("  predator phn16s-71  ".into());
        cfg.calibration.provenance.board_product = Some("board-a".into());
        cfg.calibration.provenance.bios_version = Some("v1.28".into());
        cfg.calibration.provenance.ec_version = Some("1.08".into());

        let matched = from_config(&cfg, &runtime).unwrap();
        assert_eq!(matched.factory_mode_limit_source.as_deref(), Some("ERM4"));
        assert_eq!(matched.factory_mode_limits.len(), 4);

        let mut wrong_model = cfg.clone();
        wrong_model.calibration.provenance.model = Some("Predator PH16-72".into());
        assert!(from_config(&wrong_model, &runtime).is_none());

        let mut wrong_board = cfg.clone();
        wrong_board.calibration.provenance.board_product = Some("Board-B".into());
        assert!(from_config(&wrong_board, &runtime).is_none());

        let mut wrong_bios = cfg.clone();
        wrong_bios.calibration.provenance.bios_version = Some("V1.29".into());
        assert!(from_config(&wrong_bios, &runtime).is_none());

        let mut wrong_ec = cfg.clone();
        wrong_ec.calibration.provenance.ec_version = Some("1.09".into());
        assert!(from_config(&wrong_ec, &runtime).is_none());

        let mut missing_live = test_runtime();
        missing_live.ec_version = None;
        assert!(from_config(&cfg, &missing_live).is_none());
    }

    #[test]
    fn missing_or_invalid_calibration_is_not_reported_as_factory_data() {
        let runtime = test_runtime();
        assert!(from_config(&PreySenseConfigV5::default(), &runtime).is_none());
        let mut cfg = saved_calibration();
        let records = &mut cfg.calibration.factory_defaults;
        let mut turbo = records.remove("Turbo").unwrap();
        assert!(from_config(&cfg, &runtime).is_none());
        for (pl1, pl2, tau) in [(4, 80, 28), (50, 1001, 28), (50, 80, 450)] {
            turbo.cpu_pl1_watts = Some(pl1);
            turbo.cpu_pl2_watts = Some(pl2);
            turbo.tau_seconds = Some(tau);
            cfg.calibration
                .factory_defaults
                .insert("Turbo".into(), turbo.clone());
            assert!(from_config(&cfg, &runtime).is_none());
        }
    }

    #[test]
    fn detached_read_requires_open_driver_signature_and_complete_qualified_table() {
        let ops = Arc::new(Mutex::new(FakeDriverDeviceOps::new_running()));
        let driver = DriverBackend::new("PreySenseDriver", ops.clone(), None).unwrap();
        let read = || read_erm4(&driver, &NoopAcpiTableProvider);
        assert!(read().is_none());
        assert!(!ops.lock().unwrap().is_open);
        driver.initialize(false).unwrap();

        // PHN16S-I51 fixture. No MSR, live ERAM power, or WMI data is provided.
        let records = [
            [25, 40, 28, 80, 0, 0, 25, 255],
            [35, 50, 28, 80, 15, 0, 35, 255],
            [35, 60, 28, 80, 15, 15, 35, 255],
            [35, 70, 28, 80, 15, 30, 35, 255],
            [25, 55, 28, 80, 0, 0, 25, 255],
        ];
        ops.lock()
            .unwrap()
            .seed_physical_bytes(BASE + 0xa0, records.as_flattened());
        assert!(read().is_none());
        ops.lock().unwrap().seed_physical_bytes(BASE, b"Predator");
        let limits = read().unwrap();
        assert_eq!(limits.factory_mode_limit_source.as_deref(), Some("ERM4"));
        assert_eq!(limits.factory_mode_limits.len(), 5);
        for (index, (name, pl1)) in [
            ("Eco", 55),
            ("Quiet", 40),
            ("Balanced", 50),
            ("Performance", 60),
            ("Turbo", 70),
        ]
        .into_iter()
        .enumerate()
        {
            let row = &limits.factory_mode_limits[index];
            assert_eq!(row.mode, name);
            assert_eq!(row.pl1_watts, Some(pl1));
            assert_eq!(row.pl2_watts, Some(80));
            assert_eq!(row.gpu_watts, None);
            assert_eq!(
                limits.factory_mode_tau_seconds[index],
                (name.to_owned(), Some(28))
            );
        }
        let with_gpu = read_erm4_with_gpu_baseline(&driver, &NoopAcpiTableProvider, Some(70)).unwrap();
        for (index, (name, gpu)) in [
            ("Eco", 70),
            ("Quiet", 70),
            ("Balanced", 85),
            ("Performance", 100),
            ("Turbo", 115),
        ]
        .into_iter()
        .enumerate()
        {
            let row = &with_gpu.factory_mode_limits[index];
            assert_eq!(row.mode, name);
            assert_eq!(row.gpu_watts, Some(gpu));
        }
        ops.lock()
            .unwrap()
            .seed_physical_bytes(BASE + 0xb8, &[0xff; 7]);
        assert!(read().is_none());
        assert!(
            ops.lock()
                .unwrap()
                .recorded_ioctls
                .iter()
                .all(|io| io.code == IOCTL_PHYS_READ)
        );
    }

    #[test]
    fn gpu_baseline_persistence_handles_fresh_matching_topology_unsupported_and_provenance() {
        let runtime = test_runtime();
        let mut cfg = PreySenseConfigV5::default();

        // Fresh config saves baseline + provenance separately without touching factory_defaults.
        let plan = plan_gpu_baseline_persistence(&cfg, &runtime, Some(70), Some(true), false)
            .expect("fresh config should persist verified baseline");
        apply_gpu_baseline_persistence(&mut cfg, &plan);
        assert_eq!(cfg.calibration.gpu_base_power_watts, Some(70));
        assert_eq!(cfg.calibration.erm4_gpu_profiles_supported, Some(true));
        assert!(cfg.calibration.factory_defaults.is_empty());
        assert_eq!(saved_gpu_baseline_watts(&cfg, &runtime), Some(70));

        // Subsequent launch with matching baseline does not rewrite config.
        assert_eq!(
            plan_gpu_baseline_persistence(&cfg, &runtime, Some(70), Some(true), false),
            None
        );

        // Invalid baseline values are rejected.
        assert_eq!(
            plan_gpu_baseline_persistence(&cfg, &runtime, Some(0), Some(true), true),
            None
        );
        assert_eq!(
            plan_gpu_baseline_persistence(&cfg, &runtime, Some(1000), Some(true), true),
            None
        );

        // Topology change triggers revalidation update when a new baseline is read.
        let topo_plan = plan_gpu_baseline_persistence(&cfg, &runtime, Some(85), Some(true), true)
            .expect("topology revalidation should update baseline");
        assert!(matches!(
            topo_plan,
            GpuBaselinePersistencePlan::SaveBaseline {
                clear_stale_calibration: false,
                baseline_watts: 85,
                ..
            }
        ));
        apply_gpu_baseline_persistence(&mut cfg, &topo_plan);
        assert_eq!(cfg.calibration.gpu_base_power_watts, Some(85));

        // Provenance mismatch invalidates saved baseline and clears stale factory_defaults.
        let mut bios_updated = test_runtime();
        bios_updated.bios_version = Some("V1.29".into());
        assert_eq!(saved_gpu_baseline_watts(&cfg, &bios_updated), None);
        cfg.calibration.factory_defaults.insert(
            "Quiet".into(),
            FactoryModeRecord {
                cpu_pl1_watts: Some(45),
                cpu_pl2_watts: Some(140),
                tau_seconds: Some(56),
                ..Default::default()
            },
        );
        cfg.calibration.factory_static_cpu_pl1_watts = Some(65);
        cfg.calibration.factory_static_cpu_pl2_watts = Some(140);
        let mismatch_plan =
            plan_gpu_baseline_persistence(&cfg, &bios_updated, Some(70), Some(true), false)
                .expect("provenance mismatch should save fresh baseline and clear stale defaults");
        assert!(matches!(
            mismatch_plan,
            GpuBaselinePersistencePlan::SaveBaseline {
                clear_stale_calibration: true,
                baseline_watts: 70,
                ..
            }
        ));
        apply_gpu_baseline_persistence(&mut cfg, &mismatch_plan);
        assert!(cfg.calibration.factory_defaults.is_empty());
        assert_eq!(cfg.calibration.factory_static_cpu_pl1_watts, None);
        assert_eq!(cfg.calibration.factory_static_cpu_pl2_watts, None);
        assert_eq!(cfg.calibration.gpu_base_power_watts, Some(70));
        assert_eq!(
            cfg.calibration.provenance.bios_version.as_deref(),
            Some("V1.29")
        );

        // Non-ERM4 fallback marks unsupported and clears GPU baseline & nominal GPU watts.
        cfg.calibration.factory_defaults.insert(
            "Quiet".into(),
            FactoryModeRecord {
                cpu_pl1_watts: Some(45),
                cpu_pl2_watts: Some(140),
                tau_seconds: Some(56),
                gpu_nominal_power_watts: Some(70),
                ..Default::default()
            },
        );
        let unsupported =
            plan_gpu_baseline_persistence(&cfg, &bios_updated, Some(70), Some(false), false)
                .expect("MMIO fallback should clear ERM4 GPU baseline metadata");
        apply_gpu_baseline_persistence(&mut cfg, &unsupported);
        assert_eq!(cfg.calibration.erm4_gpu_profiles_supported, Some(false));
        assert_eq!(cfg.calibration.gpu_base_power_watts, None);
        assert_eq!(
            cfg.calibration.factory_defaults["Quiet"].gpu_nominal_power_watts,
            None
        );
        assert_eq!(saved_gpu_baseline_watts(&cfg, &bios_updated), None);
    }

    #[test]
    fn apply_dtt_apat_resolves_effective_quiet_55_eco_65_50_and_preserves_raw_erm4() {
        use crate::services::dtt_apat::{DttApatProfile, DttApatTable};

        let mut limits = FactoryLimits {
            factory_mode_limit_source: Some("ERM4".to_owned()),
            ..Default::default()
        };
        limits.push("Eco", 45, 50, 56, Some(70));
        limits.push("Quiet", 45, 140, 56, Some(70));
        limits.push("Balanced", 65, 140, 56, Some(85));
        limits.push("Performance", 75, 140, 56, Some(100));
        limits.push("Turbo", 85, 140, 56, Some(115));

        let mut mode_profiles = std::collections::BTreeMap::new();
        for (mode, suffix, pl1_max) in [
            ("Quiet", "QIT", 55),
            ("Balanced", "BLC", 65),
            ("Performance", "PFM", 75),
            ("Turbo", "TUB", 85),
        ] {
            mode_profiles.insert(
                mode.to_owned(),
                DttApatProfile {
                    profile_name: format!("FTYPE_ARX_B1_{suffix}"),
                    pl1_min_watts: Some(if mode == "Quiet" { 25 } else { 35 }),
                    pl1_max_watts: Some(pl1_max),
                    pl2_watts: Some(140),
                    tau_seconds: Some(56),
                    tcc_offset_celsius: Some(if mode == "Turbo" || mode == "Performance" {
                        0
                    } else {
                        8
                    }),
                },
            );
        }
        let apat = DttApatTable {
            prefix: "FTYPE_ARX_B1".to_owned(),
            mode_profiles,
            default_profile: Some(DttApatProfile {
                profile_name: "FTYPE_ARX_B1_Default".to_owned(),
                pl1_min_watts: Some(35),
                pl1_max_watts: Some(65),
                pl2_watts: Some(140),
                tau_seconds: Some(56),
                tcc_offset_celsius: Some(8),
            }),
        };

        limits.apply_dtt_apat(&apat, Some(105));
        assert_eq!(
            limits.factory_mode_limit_source.as_deref(),
            Some("ERM4 + DTT APAT")
        );
        assert!(is_erm4_source(limits.factory_mode_limit_source.as_deref()));

        let by_mode = |name: &str| {
            limits
                .factory_mode_limits
                .iter()
                .find(|m| m.mode == name)
                .unwrap()
        };
        // Quiet: effective 55 / 140, raw ERM4 45 / 140, TCC offset 8 -> PROCHOT 97 °C.
        let quiet = by_mode("Quiet");
        assert_eq!(
            (quiet.pl1_watts, quiet.pl2_watts, quiet.gpu_watts),
            (Some(55), Some(140), Some(70))
        );
        assert_eq!(
            (quiet.raw_pl1_watts, quiet.raw_pl2_watts),
            (Some(45), Some(140))
        );
        assert_eq!(
            (quiet.tcc_offset_celsius, quiet.prochot_celsius),
            (Some(8), Some(97))
        );
        assert_eq!(
            quiet.policy_source.as_deref(),
            Some("DTT APAT (FTYPE_ARX_B1_QIT)")
        );

        // Eco: no dedicated APAT entry, so generic Default must NOT overwrite ERM4 45 / 50.
        let eco = by_mode("Eco");
        assert_eq!(
            (eco.pl1_watts, eco.pl2_watts, eco.gpu_watts),
            (Some(45), Some(50), Some(70))
        );
        assert_eq!((eco.raw_pl1_watts, eco.raw_pl2_watts), (None, None));
        assert_eq!(eco.policy_source, None);
        assert_eq!(limits.factory_prochot_celsius("Eco", 105), None);

        // Balanced: TCC offset 8 -> 97 °C; Performance/Turbo: TCC offset 0 -> 105 °C.
        assert_eq!(limits.factory_prochot_celsius("Balanced", 105), Some(97));
        assert_eq!(limits.factory_prochot_celsius("Performance", 105), Some(105));
        let turbo = by_mode("Turbo");
        assert_eq!(
            (
                turbo.pl1_watts,
                turbo.pl2_watts,
                turbo.gpu_watts,
                turbo.prochot_celsius
            ),
            (Some(85), Some(140), Some(115), Some(105))
        );
    }

    #[test]
    fn non_erm4_and_partial_apat_preserve_fallback_values_across_tj_max() {
        use crate::services::dtt_apat::{DttApatProfile, DttApatTable};

        // Non-ERM4 (MMIO fallback) ignores APAT overlays completely.
        let mut mmio = FactoryLimits {
            factory_mode_limit_source: Some("MMIO".to_owned()),
            ..Default::default()
        };
        mmio.push("Balanced", 65, 115, 28, Some(80));
        let mut mode_profiles = std::collections::BTreeMap::new();
        mode_profiles.insert(
            "Balanced".to_owned(),
            DttApatProfile {
                profile_name: "SYN_B1_BLC".to_owned(),
                pl1_max_watts: Some(50),
                tau_seconds: Some(56),
                tcc_offset_celsius: Some(10),
                ..Default::default()
            },
        );
        let apat = DttApatTable {
            prefix: "SYN_B1".to_owned(),
            mode_profiles,
            default_profile: None,
        };
        mmio.apply_dtt_apat(&apat, Some(100));
        assert_eq!(mmio.factory_mode_limit_source.as_deref(), Some("MMIO"));
        assert_eq!(mmio.factory_mode_limits[0].pl1_watts, Some(65));
        assert_eq!(mmio.factory_mode_limits[0].prochot_celsius, None);

        // Partial APAT on ERM4 overlays only supplied fields and derives PROCHOT from live Tj-Max (100 °C).
        let mut erm4 = FactoryLimits {
            factory_mode_limit_source: Some("ERM4".to_owned()),
            ..Default::default()
        };
        erm4.push("Balanced", 65, 115, 28, Some(80));
        erm4.apply_dtt_apat(&apat, Some(100));
        assert_eq!(erm4.factory_mode_limit_source.as_deref(), Some("ERM4 + DTT APAT"));
        assert_eq!(erm4.factory_mode_limits[0].raw_pl1_watts, Some(65));
        assert_eq!(erm4.factory_mode_limits[0].pl1_watts, Some(50));
        assert_eq!(erm4.factory_mode_limits[0].pl2_watts, Some(115));
        assert_eq!(erm4.factory_mode_limits[0].gpu_watts, Some(80));
        assert_eq!(erm4.factory_prochot_celsius("Balanced", 100), Some(90));
        // Invalid TCC offset >= Tj-Max never emits a non-positive activation threshold.
        assert_eq!(erm4.factory_prochot_celsius("Balanced", 5), None);
    }
}
