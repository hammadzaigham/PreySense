//! Explicit live checks. Never run by default or through a simulated app session.
use super::*;

fn with_device(test: impl FnOnce(&mut HardwareRuntime)) {
    let guard = SingleInstanceGuard::acquire().expect("single-instance guard");
    assert!(guard.is_primary(), "Close PreySense first");
    let id = cached_identity();
    assert!(id.manufacturer.eq_ignore_ascii_case("Acer"));
    assert_eq!(id.product_name.trim(), "Predator PHN16S-71");
    assert_eq!(
        preysense_platform::power::read_system_power_source(),
        PowerSourceKind::Ac
    );
    let dir = std::env::temp_dir().join(format!(
        "preysense-hardware-{}-{}",
        std::process::id(),
        now_ns()
    ));
    std::fs::create_dir(&dir).unwrap();
    let (store, _) = ConfigurationStore::open(dir.join("preysense.json")).unwrap();
    let (mut runtime, _events) = HardwareBackendSlot::open_production_lazy_with_product(
        Arc::new(store),
        id.product_name.clone(),
        non_empty_opt(id.board_product.clone()),
        non_empty_opt(id.bios_version.clone()),
        non_empty_opt(id.ec_version.clone()),
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test(&mut runtime)));
    let restored = runtime.shutdown_and_restore();
    drop(runtime);
    let _ = std::fs::remove_dir_all(dir);
    restored.expect("runtime recovery");
    if let Err(err) = result {
        std::panic::resume_unwind(err);
    }
}

#[test]
#[ignore = "Passive NVIDIA power-state check on PHN16S-71"]
fn live_gpu_cap_discovery_does_not_wake() {
    use preysense_gpu::power_gate::POWER_DEVICE_D3;
    with_device(|rt| {
        let gate = Arc::clone(&rt.coordinator().backend().subsystems().power_gate);
        gate.invalidate_cache();
        let before = gate.can_query_nvidia(false).1;
        eprintln!("Passive NVIDIA state before Tuning {before:?}");
        assert_eq!(
            before,
            Some(POWER_DEVICE_D3),
            "Requires a naturally sleeping adapter"
        );
        assert_eq!(rt.probe_gpu_power_cap_range_watts(), None);
        assert!(
            rt.coordinator()
                .backend()
                .subsystems()
                .gpu_power_cap
                .is_none()
        );
        for _ in 0..3 {
            std::thread::sleep(Duration::from_millis(250));
            gate.invalidate_cache();
            assert_eq!(gate.can_query_nvidia(false).1, before);
        }
    });
}

#[test]
#[ignore = "Live Acer WMI and CPU baseline reads on PHN16S-71"]
fn live_baseline() {
    with_device(|rt| {
        let (driver, _) = rt.ensure_driver_and_acpi().expect("driver");
        let limits =
            preysense_core::cpu::windows_policy::cpu_frequency_limits(Some(driver.as_ref()));
        eprintln!("P/E frequency bounds {limits:?}");
        let mut tuning = crate::views_hw::ModeSettingsView::new();
        use crate::views_hw::mode_settings::frequency::FrequencyBaseline;
        let row = |min, max| FrequencyBaseline {
            hardware_min_mhz: min,
            hardware_max_mhz: max,
            ..Default::default()
        };
        tuning.set_cpu_frequency_baselines(
            row(limits.performance_base_mhz, limits.performance_mhz),
            row(limits.efficiency_base_mhz, limits.efficiency_mhz),
        );
        for (slider, min, max) in [
            (
                &tuning.p_core_max_freq,
                limits.performance_base_mhz,
                limits.performance_mhz,
            ),
            (
                &tuning.e_core_max_freq,
                limits.efficiency_base_mhz,
                limits.efficiency_mhz,
            ),
        ] {
            assert_eq!(slider.slider.min, f64::from(min.expect("base clock")));
            assert_eq!(slider.slider.max, f64::from(max.expect("turbo clock") + 50));
            assert_eq!(slider.slider.draft_value, slider.slider.max);
            assert_eq!(slider.mhz(), 0);
        }
        eprintln!(
            "LCD overdrive {:?}",
            rt.coordinator_mut().backend_mut().read_lcd_overdrive()
        );
        let mode = rt
            .coordinator_mut()
            .backend_mut()
            .read_power_mode()
            .expect("mode");
        let supported = rt
            .coordinator_mut()
            .backend_mut()
            .probe_supported_power_modes();
        eprintln!("Mode {mode:?}, supported {supported:?}");
        assert!(supported.contains(&mode));
        let cutoff = rt
            .read_usb_power_off_charging_cutoff()
            .expect("USB charging read");
        eprintln!(
            "USB cutoff {cutoff}%, calibration capability {:?}",
            rt.battery_calibration_status()
        );
        assert!(matches!(cutoff, 0 | 10 | 20 | 30));
        let base = rt.capture_game_tuning_snapshot(mode, 0, true);
        eprintln!(
            "CPU PL1 {} W, PL2 {} W, Tau {} s",
            base.cpu_pl1_watts, base.cpu_pl2_watts, base.cpu_tau_seconds
        );
        assert!(base.cpu_pl1_watts > 0 && base.cpu_pl2_watts > 0);
    });
}

fn raw_cpu_limits(rt: &mut HardwareRuntime) -> (u64, u32, u32, i32) {
    use preysense_driver::driver_abi::CpuDriverBackend;
    use preysense_driver::msr::CpuPowerLimitController as Limits;
    let (driver, _) = rt.ensure_driver_and_acpi().expect("driver");
    let base = driver.try_read_mchbar().expect("verified MCHBAR");
    let msr = Limits::read_msr_power_limits(driver.as_ref());
    let mmio = Limits::read_mmio_power_limits(driver.as_ref(), base);
    assert!(msr.success && mmio.success);
    eprintln!(
        "MSR {}/{} W, MMIO {}/{} W, locks {}/{}",
        msr.pl1_watts,
        msr.pl2_watts,
        mmio.pl1_watts,
        mmio.pl2_watts,
        msr.msr_locked,
        mmio.mmio_locked
    );
    assert!(!msr.msr_locked && !mmio.mmio_locked && msr.pl1_enabled && mmio.pl1_enabled);
    // Firmware can supply distinct MSR and MMIO ceilings. Keep both originals.
    (
        msr.raw_msr_value,
        mmio.raw_reg1,
        mmio.raw_reg2,
        msr.pl1_watts.min(mmio.pl1_watts),
    )
}

#[test]
#[ignore = "Live verified temporary PL1 reduction on PHN16S-71"]
fn live_cpu_limit_round_trip() {
    assert_eq!(
        std::env::var("PREYSENSE_HARDWARE_WRITE").as_deref(),
        Ok("cpu-pl1")
    );
    let mut before = None;
    with_device(|rt| {
        let initial = raw_cpu_limits(rt);
        let game_base = rt.capture_game_cpu_limits().expect("game baseline");
        assert!((10..=250).contains(&initial.3));
        let target = initial.3 - 1;
        assert_eq!(raw_cpu_limits(rt), initial);
        before = Some(initial);
        let result = rt.handle_command(CommandEnvelope {
            request_id: RequestId(1),
            expected_generation: Some(rt.coordinator().state().generation),
            supersede_key: None,
            command: HardwareCommand::SetCpuPowerLimits {
                pl1_watts: Some(target as u32),
                pl2_watts: None,
                tau_seconds: None,
            },
        });
        assert_eq!(
            result.outcome,
            CommandOutcome::Applied,
            "{:?}",
            result.detail
        );
        let changed = raw_cpu_limits(rt);
        assert_eq!(changed.0, initial.0);
        assert_eq!(changed.2, initial.2);
        assert_eq!(changed.3, target);
        let readback = result.verified_readback.unwrap();
        assert_eq!(readback["msr_updated"], false);
        assert_eq!(readback["mmio_updated"], true);
        assert_eq!(readback["pl1_watts"], target);
        let after = rt.capture_game_tuning_snapshot(PowerMode::Balanced, 0, true);
        assert_eq!(after.cpu_pl1_watts, target);
        let owned = preysense_core::hardware_runtime::game_limits::GameCpuLimitFields {
            pl1: true,
            ..Default::default()
        };
        let result = rt.restore_game_cpu_limits(RequestId(2), &game_base, owned);
        assert_eq!(
            result.outcome,
            CommandOutcome::Applied,
            "{:?}",
            result.detail
        );
        assert_eq!(raw_cpu_limits(rt), initial);
        assert_eq!(
            rt.restore_game_cpu_limits(RequestId(3), &game_base, owned)
                .outcome,
            CommandOutcome::NoOp
        );
    });
    // Reopen the production driver after shutdown and verify both exact registers.
    with_device(|rt| assert_eq!(Some(raw_cpu_limits(rt)), before));
}

#[test]
#[ignore = "Live verified PL2-only reduction with distinct PL1 registers on PHN16S-71"]
fn live_sparse_pl2_round_trip() {
    use preysense_core::hardware_runtime::game_limits::GameCpuLimitFields;
    assert_eq!(
        std::env::var("PREYSENSE_HARDWARE_WRITE").as_deref(),
        Ok("cpu-pl2")
    );
    with_device(|rt| {
        let initial = raw_cpu_limits(rt);
        let base = rt.capture_game_cpu_limits().expect("pre-game values");
        let pl2 = base.msr().pl2_watts;
        assert_eq!(base.mmio().unwrap().pl2_watts, pl2);
        assert!(base.msr().pl2_enabled && base.mmio().unwrap().pl2_enabled);
        assert!((10..=250).contains(&pl2) && pl2 > base.msr().pl1_watts + 1);
        assert_eq!(raw_cpu_limits(rt), initial);
        let result = rt.handle_command(CommandEnvelope {
            request_id: RequestId(1),
            expected_generation: Some(rt.coordinator().state().generation),
            supersede_key: None,
            command: HardwareCommand::SetCpuPowerLimits {
                pl1_watts: None,
                pl2_watts: Some((pl2 - 1) as u32),
                tau_seconds: None,
            },
        });
        assert_eq!(
            result.outcome,
            CommandOutcome::Applied,
            "{:?}",
            result.detail
        );
        let current = raw_cpu_limits(rt);
        assert_eq!(current.0, initial.0);
        assert_eq!(current.1, initial.1);
        assert_eq!(
            rt.capture_game_cpu_limits()
                .unwrap()
                .mmio()
                .unwrap()
                .pl2_watts,
            pl2 - 1
        );
        let readback = result.verified_readback.unwrap();
        assert_eq!(readback["msr_updated"], false);
        assert_eq!(readback["mmio_updated"], true);
        assert_eq!(readback["pl2_watts"], pl2 - 1);
        let restore = rt.restore_game_cpu_limits(
            RequestId(2),
            &base,
            GameCpuLimitFields {
                pl2: true,
                ..Default::default()
            },
        );
        assert_eq!(restore.outcome, CommandOutcome::Applied);
        assert_eq!(raw_cpu_limits(rt), initial);
    });
}

#[test]
#[ignore = "Live reversible Acer USB charging cutoff write on PHN16S-71"]
fn live_usb_cutoff_round_trip() {
    assert_eq!(
        std::env::var("PREYSENSE_HARDWARE_WRITE").as_deref(),
        Ok("usb-cutoff")
    );
    with_device(|rt| {
        let before = rt
            .read_usb_power_off_charging_cutoff()
            .expect("initial USB cutoff");
        let target = match before {
            0 | 10 | 30 => 20,
            20 => 30,
            _ => panic!("unrecognized cutoff"),
        };
        eprintln!("USB cutoff {before}% -> {target}% -> {before}%");
        assert_eq!(rt.read_usb_power_off_charging_cutoff().unwrap(), before);
        let applied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert_eq!(
                rt.set_usb_power_off_charging_cutoff(target).unwrap(),
                target
            );
            assert_eq!(rt.read_usb_power_off_charging_cutoff().unwrap(), target);
        }));
        for _ in 0..3 {
            match rt.read_usb_power_off_charging_cutoff() {
                Ok(current) if current == before => break,
                Ok(current) if current == target => {
                    let _ = rt.set_usb_power_off_charging_cutoff(before);
                }
                Ok(_) => panic!("USB cutoff changed externally, refusing to overwrite"),
                Err(_) => std::thread::sleep(Duration::from_millis(250)),
            }
        }
        assert_eq!(
            rt.read_usb_power_off_charging_cutoff().unwrap(),
            before,
            "USB restore failed"
        );
        if let Err(err) = applied {
            std::panic::resume_unwind(err);
        }
    });
}
