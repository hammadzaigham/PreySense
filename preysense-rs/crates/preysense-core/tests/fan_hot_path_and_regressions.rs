//! Deterministic fan hot-path, `CompassFanTransition`, and core bug-fix
//! regression parity tests (`FanHotPathLatencyTests.cs`,
//! `BugFixAndOptimizationRegressionTests.cs`, and `CompassFanTransition.cs`).

use preysense_core::fans::compass_transition::{CompassFanTransition, CoolingState, FanState};
use preysense_core::fans::{
    CompassFanReference, CompassFanStage, FactoryFanTable, FanControlCoordinator, FanCurveFollower,
    FanCurveProfile, FanFamilyId, FanHardwareAdapter, FanStage, SoftwareCoolingPoint,
    SoftwareGpuThermalPolicy,
};
use preysense_driver::eram::{EramPowerReadingStatus, try_decode_eram_power_watts};
use std::sync::atomic::{AtomicUsize, Ordering};

struct CountingFanAdapter {
    read_count: AtomicUsize,
    write_count: AtomicUsize,
    restore_count: AtomicUsize,
    owned: bool,
    last_written: Vec<u8>,
}

impl CountingFanAdapter {
    fn new() -> Self {
        Self {
            read_count: AtomicUsize::new(0),
            write_count: AtomicUsize::new(0),
            restore_count: AtomicUsize::new(0),
            owned: false,
            last_written: Vec::new(),
        }
    }
}

impl FanHardwareAdapter for CountingFanAdapter {
    fn family(&self) -> FanFamilyId {
        FanFamilyId::Neo16S
    }

    fn has_owned_table(&self) -> bool {
        self.owned
    }

    fn requires_resume_ownership_proof(&self) -> bool {
        true
    }

    fn try_read_live_factory_table(
        &mut self,
        _wmi_mode: u8,
        _variant_bit: i32,
    ) -> Result<FactoryFanTable, String> {
        self.read_count.fetch_add(1, Ordering::Relaxed);
        Err("unused in coordinator write-count test".to_owned())
    }

    fn try_verify_factory_table(&mut self, _wmi_mode: u8, _variant_bit: i32) -> Result<(), String> {
        Ok(())
    }

    fn try_apply_table(&mut self, _wmi_mode: u8, table132: &[u8]) -> Result<(), String> {
        self.write_count.fetch_add(1, Ordering::Relaxed);
        self.owned = true;
        self.last_written = table132.to_vec();
        Ok(())
    }

    fn try_restore_factory_table(
        &mut self,
        _wmi_mode: u8,
        _variant_bit: i32,
    ) -> Result<(), String> {
        self.restore_count.fetch_add(1, Ordering::Relaxed);
        self.owned = false;
        self.last_written.clear();
        Ok(())
    }

    fn try_encode_firmware_profile(
        &self,
        _profile: &FanCurveProfile,
        _factory: &FactoryFanTable,
    ) -> Result<Vec<u8>, String> {
        Ok(vec![0x55; 132])
    }

    fn verify_owned_table_after_resume(
        &mut self,
        _wmi_mode: u8,
        _variant_bit: i32,
        expected_owned_table132: &[u8],
    ) -> bool {
        self.last_written == expected_owned_table132
    }
}

#[test]
fn hot_path_coordinator_skips_redundant_native_writes_and_restores_once() {
    let coord = FanControlCoordinator::new();
    let mut adapter = CountingFanAdapter::new();
    let table_a = vec![0x42u8; 132];
    let table_b = vec![0x77u8; 132];

    coord
        .try_apply_native_table(&mut adapter, 0x01, &table_a)
        .expect("initial apply");
    assert_eq!(adapter.write_count.load(Ordering::Relaxed), 1);
    assert!(coord.matches_owned_table(0x01, &table_a));

    // Re-applying identical table for the same mode must be recognized as already owned
    // without touching hardware when checked through coordinator ownership.
    for _ in 0..50 {
        if !coord.matches_owned_table(0x01, &table_a) {
            coord
                .try_apply_native_table(&mut adapter, 0x01, &table_a)
                .expect("apply");
        }
    }
    assert_eq!(adapter.write_count.load(Ordering::Relaxed), 1);

    // Distinct target writes once and updates owned digest.
    coord
        .try_apply_native_table(&mut adapter, 0x01, &table_b)
        .expect("update table");
    assert_eq!(adapter.write_count.load(Ordering::Relaxed), 2);
    assert!(coord.matches_owned_table(0x01, &table_b));

    // Restoring twice invokes hardware restore strictly once.
    coord
        .try_restore_factory_table_if_owned(&mut adapter, 0x01, 0)
        .expect("first restore");
    coord
        .try_restore_factory_table_if_owned(&mut adapter, 0x01, 0)
        .expect("second restore is no-op");
    assert_eq!(adapter.restore_count.load(Ordering::Relaxed), 1);
    assert!(!coord.is_native_ec_table_applied());
}

#[test]
fn software_curve_follower_accepts_zero_rpm_and_couples_cpu_gpu_thermal_stages() {
    let mut follower = FanCurveFollower::new();
    let mut profile = FanCurveProfile::generic_default();
    profile.hysteresis_celsius = 3;
    profile.decrease_delay_seconds = 0;
    profile.software_cooling_points = vec![
        SoftwareCoolingPoint {
            cpu_temp_c: 40,
            gpu_temp_c: 40,
            cooling_percent: 0,
            gpu_cooling_percent: Some(0),
            cpu_target_rpm: None,
            gpu_target_rpm: None,
        },
        SoftwareCoolingPoint {
            cpu_temp_c: 65,
            gpu_temp_c: 65,
            cooling_percent: 45,
            gpu_cooling_percent: Some(50),
            cpu_target_rpm: None,
            gpu_target_rpm: None,
        },
        SoftwareCoolingPoint {
            cpu_temp_c: 90,
            gpu_temp_c: 85,
            cooling_percent: 100,
            gpu_cooling_percent: Some(100),
            cpu_target_rpm: None,
            gpu_target_rpm: None,
        },
    ];

    // Universal 0-RPM acceptance at cool temperatures (no artificial minimum RPM clamp).
    let (cool_cpu, cool_gpu, _) = follower.evaluate_profile(
        35,
        35,
        &profile,
        None,
        1_000,
        true,
        SoftwareGpuThermalPolicy::UseMeasuredTemperature,
    );
    assert_eq!(cool_cpu, 0);
    assert_eq!(cool_gpu, 0);

    // Hot GPU elevates coupled cooling demand cleanly even while CPU stays cool.
    let (hot_gpu_cpu, hot_gpu_gpu, _) = follower.evaluate_profile(
        42,
        85,
        &profile,
        None,
        2_000,
        true,
        SoftwareGpuThermalPolicy::UseMeasuredTemperature,
    );
    assert_eq!(hot_gpu_gpu, 100);
    assert!(
        hot_gpu_cpu > 0,
        "coupled thermal stage must raise CPU fan alongside hot GPU"
    );
}

#[test]
fn compass_zgrj_transition_replays_per_fan_counters_and_resets_on_stage_change() {
    let mut table: Vec<CompassFanStage> = (0..CompassFanReference::STAGE_COUNT)
        .map(|index| CompassFanStage {
            index,
            cpu_rise: 45 + (index as i32) * 5,
            cpu_fall: 40 + (index as i32) * 5,
            gpu_rise: 45 + (index as i32) * 5,
            gpu_fall: 40 + (index as i32) * 5,
            cpu_target_rpm: (index as i32) * 600,
            gpu_target_rpm: (index as i32) * 550,
            transition_counter: 2,
        })
        .collect();
    // Make stage 1 immediate (0xFF) so divergent fans settle independently.
    table[1].transition_counter = 0xFF;

    let start = CoolingState {
        cpu: FanState {
            stage: 0,
            rise_count: 0,
            fall_count: 0,
        },
        gpu: FanState {
            stage: 1,
            rise_count: 0,
            fall_count: 0,
        },
    };

    // Tick 1 at 55 C: CPU at stage 0 accumulates rise_count=1 (needs 2); GPU at stage 1 (0xFF) advances immediately to stage 2.
    let t1 = CompassFanTransition::advance_tick(&table, start, 55, 55).expect("tick 1");
    assert_eq!(t1.state.cpu.stage, 0);
    assert_eq!(t1.state.cpu.rise_count, 1);
    assert_eq!(t1.state.gpu.stage, 2);
    assert_eq!(t1.state.gpu.rise_count, 0);

    // Tick 2 at 55 C: CPU reaches rise_count=2 -> advances to stage 1 and resets counters.
    let t2 = CompassFanTransition::advance_tick(&table, t1.state, 55, 55).expect("tick 2");
    assert_eq!(t2.state.cpu.stage, 1);
    assert_eq!(t2.state.cpu.rise_count, 0);
    assert_eq!(t2.targets.cpu_rpm, 600);
    assert_eq!(t2.targets.gpu_rpm, 1100);
}

#[test]
fn panther_lake_out_of_range_eram_power_values_are_never_treated_as_valid() {
    // Issue #104 regression: Panther Lake FPACE_PTB raw words 0x3002 (1536.25 W),
    // 0x8002 (4096.25 W), and 0x7807 (3840.875 W) at 0.125 W/LSB.
    for raw in [0x3002u16, 0x8002, 0x7807] {
        let (status, watts) = try_decode_eram_power_watts(Some(raw));
        assert_eq!(status, EramPowerReadingStatus::OutOfRange);
        assert_eq!(watts, None);
    }

    // Plausible reading (524 * 0.125 W = 65.5 W) still decodes accurately.
    let (status_ok, watts_ok) = try_decode_eram_power_watts(Some(524));
    assert_eq!(status_ok, EramPowerReadingStatus::Valid);
    assert_eq!(watts_ok, Some(65.5));
}

#[test]
fn stepped_fan_stages_respect_hysteresis_without_chatter() {
    let mut follower = FanCurveFollower::new();
    let stages = vec![
        FanStage {
            cpu_rise_c: 55,
            cpu_fall_c: 50,
            gpu_rise_c: 55,
            gpu_fall_c: 50,
            cpu_boost_percent: 30,
            gpu_boost_percent: 30,
        },
        FanStage {
            cpu_rise_c: 70,
            cpu_fall_c: 64,
            gpu_rise_c: 70,
            gpu_fall_c: 64,
            cpu_boost_percent: 75,
            gpu_boost_percent: 75,
        },
    ];
    let (cpu1, _, s1) = follower.evaluate_stepped(
        60,
        50,
        &stages,
        0,
        1_000,
        3,
        SoftwareGpuThermalPolicy::UseMeasuredTemperature,
    );
    assert_eq!(s1, 1);
    assert_eq!(cpu1, 75);

    // Dropping to 53 C stays inside hysteresis deadband (> 55 - 3 = 52 C) and does not chatter down.
    let (_, _, s2) = follower.evaluate_stepped(
        53,
        50,
        &stages,
        0,
        2_000,
        3,
        SoftwareGpuThermalPolicy::UseMeasuredTemperature,
    );
    assert_eq!(s2, 1);

    // Dropping to <= 52 C steps down cleanly.
    let (cpu3, _, s3) = follower.evaluate_stepped(
        52,
        50,
        &stages,
        0,
        3_000,
        3,
        SoftwareGpuThermalPolicy::UseMeasuredTemperature,
    );
    assert_eq!(s3, 0);
    assert_eq!(cpu3, 30);
}
