//! Factory CPU limits for Diagnostics. Never infer factory data from active tuning.

use preysense_config::schema::{
    FACTORY_POWER_LIMIT_MAX_WATTS, FACTORY_POWER_LIMIT_MIN_WATTS, MAX_TAU_SECONDS,
    PreySenseConfigV5,
};
use preysense_core::diagnostics::FactoryModePowerLimit;
use preysense_driver::driver_abi::{CpuDriverBackend, DriverBackend};
use preysense_driver::eram::{AcerErm4Table, AcpiTableProvider};
use preysense_driver::msr::DriverFactoryCalibration;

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
}

impl FactoryLimits {
    fn push(&mut self, mode: &str, pl1: i32, pl2: i32, tau: i32) {
        self.factory_mode_limits.push(FactoryModePowerLimit {
            mode: mode.to_owned(),
            pl1_watts: Some(pl1),
            pl2_watts: Some(pl2),
        });
        self.factory_mode_tau_seconds
            .push((mode.to_owned(), Some(tau)));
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
        limits.push(name, pl1 as i32, pl2 as i32, tau as i32);
    }
    limits.factory_mode_limit_source = calibration
        .erm4_gpu_profiles_supported
        .map(|erm4| if erm4 { "ERM4" } else { "MMIO" }.to_owned());
    Some(limits)
}

/// For the coordinated background worker using an already-open driver.
/// No driver startup, static MSR prerequisite, or live mode capture.
pub fn read_erm4(driver: &DriverBackend, acpi: &dyn AcpiTableProvider) -> Option<FactoryLimits> {
    if !driver.is_initialized() {
        return None;
    }
    let modes = DriverFactoryCalibration::read_erm4_modes(
        driver,
        acpi,
        &mut AcerErm4Table::new(),
        None,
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
        );
    }
    Some(limits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_config::schema::FactoryModeRecord;
    use preysense_driver::driver_abi::{FakeDriverDeviceOps, IOCTL_PHYS_READ};
    use preysense_driver::eram::{ERM4_PHN16S_71_BASE as BASE, NoopAcpiTableProvider};
    use std::sync::{Arc, Mutex};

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
            assert_eq!(
                limits.factory_mode_tau_seconds[index],
                (name.to_owned(), Some(28))
            );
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
}
