//! Comprehensive deterministic hardware simulator with named scenarios,
//! operation recording, and fault injection for UI and integration tests
//! with zero physical hardware required.

use preysense_contracts::{
    BatteryCalibrationCapability, BatteryCalibrationState, BatteryTelemetry, CpuTelemetry,
    FanControlMode, FanTelemetry, GpuMuxMode, GpuSensorSupply, GpuTelemetry, HardwareBackend,
    HardwareBackendError, PowerMode, PowerSourceKind, RuntimeCapabilityDescriptor, TelemetryDemand,
    TelemetrySample, TelemetrySnapshot,
};

/// Named simulator scenarios covering the PreySense hardware verification matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimulatorScenario {
    /// Predator PHN16S-71 (ZBJ-KQ EC 1.08, 12x11 coupled, DirectEcBoost + NativeEc + ACTP).
    Phn16s71,
    /// Predator PH16-73 (Emira_ARX ZPC EC 1.05, 11x11 independent, Turbo FANM 0).
    Ph1673,
    /// Unrecognized laptop with no Predator/Nitro WMI/EC/MUX/battery calibration.
    UnsupportedLaptop,
    /// Hybrid system with NVIDIA dGPU confirmed asleep in D3/D3cold.
    SleepingNvidiaGpu,
    /// Supported laptop where `PreySenseDriver.sys` failed to load or is absent.
    MissingDriver,
    /// Supported laptop running on battery (Performance/Turbo & GPU power cap blocked).
    BatteryPower,
    /// Mixed availability (missing GPU temp, battery cal temporarily inaccessible, no CoolBoost).
    PartiallyUnavailable,
    /// EC writes return failures / partial failures / mismatching readback.
    FailedEcWrites,
    /// Models suspend -> resume cycle requiring fan ownership proof.
    SleepResume,
    /// Models active Optimus <-> Discrete MUX transition windows.
    GpuModeSwitching,
}

impl SimulatorScenario {
    pub const ALL: [Self; 10] = [
        Self::Phn16s71,
        Self::Ph1673,
        Self::UnsupportedLaptop,
        Self::SleepingNvidiaGpu,
        Self::MissingDriver,
        Self::BatteryPower,
        Self::PartiallyUnavailable,
        Self::FailedEcWrites,
        Self::SleepResume,
        Self::GpuModeSwitching,
    ];
}

/// Hardware identity surfaced by the simulator.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SimulatorIdentity {
    pub model: String,
    pub board_product: Option<String>,
    pub bios_version: Option<String>,
    pub ec_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordedOp {
    ReadPowerMode,
    WritePowerMode(PowerMode),
    SetFanMode(FanControlMode),
    SetFanBoost(u8, u8),
    SetCoolBoost(bool),
    RestoreFactoryFans,
    ReadGpuMux,
    WriteGpuMux(GpuMuxMode),
    SampleTelemetry(TelemetryDemand),
    SetBatteryCalibration(bool),
    ShutdownAndRestore,
    Suspend,
    Resume,
    BeginGpuSwitch(GpuMuxMode),
    CompleteGpuSwitch(GpuMuxMode),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MockFault {
    Unsupported,
    TemporarilyUnavailable,
    Failed(String),
    PartialFailure(String),
}

#[derive(Debug)]
pub struct MockHardwareBackend {
    pub power_source: PowerSourceKind,
    pub supported_modes: Vec<PowerMode>,
    pub current_mode: PowerMode,
    pub fan_mode: FanControlMode,
    pub fan_boost: (u8, u8),
    pub cool_boost_supported: bool,
    pub cool_boost_enabled: bool,
    pub gpu_mux: Option<GpuMuxMode>,
    pub gpu_asleep: bool,
    pub battery_cal_supported: bool,
    pub battery_cal_state: BatteryCalibrationState,
    pub next_write_mode_fault: Option<MockFault>,
    pub next_fan_fault: Option<MockFault>,
    pub recorded: Vec<RecordedOp>,
    pub telemetry_seq: u64,
    pub restored_on_shutdown: bool,
    pub scenario: SimulatorScenario,
    pub identity: SimulatorIdentity,
    pub driver_available: bool,
    pub gpu_temp_missing: bool,
    pub battery_cal_temporarily_inaccessible: bool,
    pub fail_all_ec_writes: bool,
    pub suspended: bool,
    pub resume_requires_fan_proof: bool,
    pub gpu_switch_in_progress: bool,
    pub pending_gpu_mux: Option<GpuMuxMode>,
    pub cpu_max_rpm: u32,
    pub gpu_max_rpm: u32,
    pub actp_code: Option<u8>,
    pub charger_staging_word: Option<u16>,
}

impl Default for MockHardwareBackend {
    fn default() -> Self {
        Self {
            power_source: PowerSourceKind::Ac,
            supported_modes: PowerMode::ALL.to_vec(),
            current_mode: PowerMode::Balanced,
            fan_mode: FanControlMode::Auto,
            fan_boost: (0, 0),
            cool_boost_supported: false,
            cool_boost_enabled: false,
            gpu_mux: Some(GpuMuxMode::Optimus),
            gpu_asleep: true,
            battery_cal_supported: true,
            battery_cal_state: BatteryCalibrationState::Idle,
            next_write_mode_fault: None,
            next_fan_fault: None,
            recorded: Vec::new(),
            telemetry_seq: 0,
            restored_on_shutdown: false,
            scenario: SimulatorScenario::Phn16s71,
            identity: SimulatorIdentity {
                model: "Predator PHN16S-71".into(),
                board_product: Some("FTYPE_ARX".into()),
                bios_version: Some("V1.28".into()),
                ec_version: Some("1.08".into()),
            },
            driver_available: true,
            gpu_temp_missing: false,
            battery_cal_temporarily_inaccessible: false,
            fail_all_ec_writes: false,
            suspended: false,
            resume_requires_fan_proof: false,
            gpu_switch_in_progress: false,
            pending_gpu_mux: None,
            cpu_max_rpm: 6800,
            gpu_max_rpm: 6400,
            actp_code: Some(0x08),
            charger_staging_word: Some(5632),
        }
    }
}

impl MockHardwareBackend {
    /// Builds a deterministic simulator configured for one of the 10 named scenarios.
    pub fn for_scenario(scenario: SimulatorScenario) -> Self {
        match scenario {
            SimulatorScenario::Phn16s71 => Self::default(),
            SimulatorScenario::Ph1673 => Self {
                scenario,
                identity: SimulatorIdentity {
                    model: "Predator PH16-73".into(),
                    board_product: Some("Emira_ARX".into()),
                    bios_version: Some("V1.53".into()),
                    ec_version: Some("1.05".into()),
                },
                current_mode: PowerMode::Turbo,
                gpu_asleep: false,
                cpu_max_rpm: 6000,
                gpu_max_rpm: 6100,
                actp_code: Some(0x09),
                charger_staging_word: Some(8064),
                ..Self::default()
            },
            SimulatorScenario::UnsupportedLaptop => Self {
                scenario,
                identity: SimulatorIdentity {
                    model: "Generic Laptop XYZ".into(),
                    board_product: Some("UNKNOWN".into()),
                    bios_version: Some("1.00".into()),
                    ec_version: Some("0.99".into()),
                },
                supported_modes: Vec::new(),
                gpu_mux: None,
                battery_cal_supported: false,
                driver_available: false,
                actp_code: None,
                charger_staging_word: None,
                cpu_max_rpm: 0,
                gpu_max_rpm: 0,
                ..Self::default()
            },
            SimulatorScenario::SleepingNvidiaGpu => Self {
                scenario,
                gpu_asleep: true,
                gpu_mux: Some(GpuMuxMode::Optimus),
                ..Self::default()
            },
            SimulatorScenario::MissingDriver => Self {
                scenario,
                driver_available: false,
                actp_code: None,
                charger_staging_word: None,
                ..Self::default()
            },
            SimulatorScenario::BatteryPower => Self {
                scenario,
                power_source: PowerSourceKind::Battery,
                current_mode: PowerMode::Eco,
                gpu_asleep: true,
                ..Self::default()
            },
            SimulatorScenario::PartiallyUnavailable => Self {
                scenario,
                gpu_asleep: false,
                gpu_temp_missing: true,
                cool_boost_supported: false,
                battery_cal_supported: true,
                battery_cal_temporarily_inaccessible: true,
                ..Self::default()
            },
            SimulatorScenario::FailedEcWrites => Self {
                scenario,
                fail_all_ec_writes: true,
                next_fan_fault: Some(MockFault::PartialFailure("simulated EC write fault".into())),
                ..Self::default()
            },
            SimulatorScenario::SleepResume => Self {
                scenario,
                fan_mode: FanControlMode::Custom,
                fan_boost: (40, 40),
                resume_requires_fan_proof: true,
                ..Self::default()
            },
            SimulatorScenario::GpuModeSwitching => Self {
                scenario,
                gpu_mux: Some(GpuMuxMode::Automatic),
                gpu_asleep: false,
                ..Self::default()
            },
        }
    }

    pub fn scenario(&self) -> SimulatorScenario {
        self.scenario
    }

    /// Simulates system suspend (marks state suspended and invalidates active GPU telemetry).
    pub fn simulate_suspend(&mut self) {
        self.recorded.push(RecordedOp::Suspend);
        self.suspended = true;
    }

    /// Simulates system resume; flags ownership proof required when custom fans were active.
    pub fn simulate_resume(&mut self) {
        self.recorded.push(RecordedOp::Resume);
        self.suspended = false;
        if self.fan_mode == FanControlMode::Custom {
            self.resume_requires_fan_proof = true;
        }
    }

    /// Transitions power source dynamically (AC <-> Battery).
    pub fn simulate_power_source_change(&mut self, source: PowerSourceKind) {
        self.power_source = source;
        if source == PowerSourceKind::Battery && self.current_mode.requires_ac() {
            self.current_mode = if self.supported_modes.contains(&PowerMode::Eco) {
                PowerMode::Eco
            } else {
                PowerMode::Balanced
            };
        }
    }

    /// Starts an asynchronous GPU MUX switch window (sensor handles must not be kept open).
    pub fn begin_gpu_switch(&mut self, target: GpuMuxMode) -> Result<(), HardwareBackendError> {
        if self.gpu_mux.is_none() {
            return Err(HardwareBackendError::Unsupported("MUX absent".into()));
        }
        self.recorded.push(RecordedOp::BeginGpuSwitch(target));
        self.gpu_switch_in_progress = true;
        self.pending_gpu_mux = Some(target);
        Ok(())
    }

    /// Completes the pending GPU MUX switch window.
    pub fn complete_gpu_switch(&mut self) -> Result<GpuMuxMode, HardwareBackendError> {
        let Some(target) = self.pending_gpu_mux.take() else {
            return Err(HardwareBackendError::Rejected(
                "no GPU switch in progress".into(),
            ));
        };
        self.gpu_switch_in_progress = false;
        self.gpu_mux = Some(target);
        self.gpu_asleep = matches!(target, GpuMuxMode::Optimus);
        self.recorded.push(RecordedOp::CompleteGpuSwitch(target));
        Ok(target)
    }
}

fn fault_to_err(fault: MockFault) -> HardwareBackendError {
    match fault {
        MockFault::Unsupported => HardwareBackendError::Unsupported("mock unsupported".into()),
        MockFault::TemporarilyUnavailable => {
            HardwareBackendError::TemporarilyUnavailable("mock temporarily unavailable".into())
        }
        MockFault::Failed(msg) => HardwareBackendError::Failed(msg),
        MockFault::PartialFailure(msg) => HardwareBackendError::PartialFailure(msg),
    }
}

impl HardwareBackend for MockHardwareBackend {
    fn power_source(&self) -> PowerSourceKind {
        self.power_source
    }

    fn supported_power_modes(&self) -> Vec<PowerMode> {
        self.supported_modes.clone()
    }

    fn read_power_mode(&mut self) -> Result<PowerMode, HardwareBackendError> {
        self.recorded.push(RecordedOp::ReadPowerMode);
        if self.supported_modes.is_empty() {
            return Err(HardwareBackendError::Unsupported(
                "no supported performance modes".into(),
            ));
        }
        Ok(self.current_mode)
    }

    fn write_power_mode(&mut self, mode: PowerMode) -> Result<PowerMode, HardwareBackendError> {
        self.recorded.push(RecordedOp::WritePowerMode(mode));
        if let Some(fault) = self.next_write_mode_fault.take() {
            return Err(fault_to_err(fault));
        }
        if !self.supported_modes.contains(&mode) {
            return Err(HardwareBackendError::Unsupported(format!(
                "mode {mode:?} not supported"
            )));
        }
        if self.power_source == PowerSourceKind::Battery && mode.requires_ac() {
            return Err(HardwareBackendError::TemporarilyUnavailable(format!(
                "mode {mode:?} requires AC power"
            )));
        }
        self.current_mode = mode;
        Ok(self.current_mode)
    }

    fn set_fan_mode(
        &mut self,
        mode: FanControlMode,
    ) -> Result<FanControlMode, HardwareBackendError> {
        self.recorded.push(RecordedOp::SetFanMode(mode));
        if let Some(fault) = self.next_fan_fault.take() {
            return Err(fault_to_err(fault));
        }
        if self.fail_all_ec_writes {
            return Err(HardwareBackendError::Failed("EC write failed".into()));
        }
        if self.supported_modes.is_empty() {
            return Err(HardwareBackendError::Unsupported(
                "fan control unavailable".into(),
            ));
        }
        self.fan_mode = mode;
        if mode == FanControlMode::Auto {
            self.resume_requires_fan_proof = false;
        }
        Ok(self.fan_mode)
    }

    fn set_fan_boost(&mut self, cpu: u8, gpu: u8) -> Result<(u8, u8), HardwareBackendError> {
        self.recorded.push(RecordedOp::SetFanBoost(cpu, gpu));
        if let Some(fault) = self.next_fan_fault.take() {
            return Err(fault_to_err(fault));
        }
        if !self.driver_available {
            return Err(HardwareBackendError::TemporarilyUnavailable(
                "driver unavailable".into(),
            ));
        }
        if self.fail_all_ec_writes {
            return Err(HardwareBackendError::PartialFailure(
                "EC boost write failed mid-transaction".into(),
            ));
        }
        let cpu = cpu.min(100);
        let gpu = gpu.min(100);
        self.fan_boost = (cpu, gpu);
        Ok(self.fan_boost)
    }

    fn set_cool_boost(&mut self, enabled: bool) -> Result<bool, HardwareBackendError> {
        self.recorded.push(RecordedOp::SetCoolBoost(enabled));
        if !self.cool_boost_supported {
            return Err(HardwareBackendError::Unsupported(
                "CoolBoost not supported".into(),
            ));
        }
        self.cool_boost_enabled = enabled;
        Ok(self.cool_boost_enabled)
    }

    fn restore_factory_fans(&mut self) -> Result<(), HardwareBackendError> {
        self.recorded.push(RecordedOp::RestoreFactoryFans);
        if self.fail_all_ec_writes {
            return Err(HardwareBackendError::Failed(
                "EC factory restore failed".into(),
            ));
        }
        self.fan_mode = FanControlMode::Auto;
        self.fan_boost = (0, 0);
        self.resume_requires_fan_proof = false;
        Ok(())
    }

    fn read_gpu_mux(&mut self) -> Result<Option<GpuMuxMode>, HardwareBackendError> {
        self.recorded.push(RecordedOp::ReadGpuMux);
        Ok(self.gpu_mux)
    }

    fn write_gpu_mux(&mut self, mux: GpuMuxMode) -> Result<GpuMuxMode, HardwareBackendError> {
        self.recorded.push(RecordedOp::WriteGpuMux(mux));
        if self.gpu_mux.is_none() {
            return Err(HardwareBackendError::Unsupported("MUX absent".into()));
        }
        if self.gpu_switch_in_progress {
            return Err(HardwareBackendError::TemporarilyUnavailable(
                "GPU switch already in progress".into(),
            ));
        }
        self.gpu_mux = Some(mux);
        Ok(mux)
    }

    fn sample_telemetry(&mut self, demand: TelemetryDemand, now_ns: u64) -> TelemetrySnapshot {
        self.recorded.push(RecordedOp::SampleTelemetry(demand));
        self.telemetry_seq += 1;
        let gpu = if !demand.needs_gpu() {
            GpuTelemetry::default()
        } else if self.gpu_switch_in_progress {
            GpuTelemetry {
                supply: GpuSensorSupply::IdleSuppressed,
                ..GpuTelemetry::default()
            }
        } else if self.gpu_asleep {
            GpuTelemetry {
                supply: GpuSensorSupply::ConfirmedAsleep,
                ..GpuTelemetry::default()
            }
        } else if self.gpu_temp_missing {
            GpuTelemetry {
                supply: GpuSensorSupply::Unavailable,
                temp_celsius: TelemetrySample::unavailable(now_ns),
                power_watts: TelemetrySample::unavailable(now_ns),
                usage_percent: TelemetrySample::fresh(12.0, now_ns),
                core_clock_mhz: TelemetrySample::fresh(1410, now_ns),
                mem_clock_mhz: TelemetrySample::fresh(7000, now_ns),
                ..GpuTelemetry::default()
            }
        } else {
            GpuTelemetry {
                supply: GpuSensorSupply::Available,
                temp_celsius: TelemetrySample::fresh(52, now_ns),
                power_watts: TelemetrySample::fresh(18.5, now_ns),
                usage_percent: TelemetrySample::fresh(12.0, now_ns),
                core_clock_mhz: TelemetrySample::fresh(1410, now_ns),
                mem_clock_mhz: TelemetrySample::fresh(7000, now_ns),
                ..GpuTelemetry::default()
            }
        };
        let battery = if demand.needs_battery() {
            BatteryTelemetry {
                percent: TelemetrySample::fresh(80.0, now_ns),
                power_source: self.power_source,
                power_watts: TelemetrySample::fresh(
                    if self.power_source == PowerSourceKind::Battery {
                        -14.5
                    } else {
                        0.0
                    },
                    now_ns,
                ),
            }
        } else {
            BatteryTelemetry {
                power_source: self.power_source,
                ..BatteryTelemetry::default()
            }
        };
        TelemetrySnapshot {
            sequence: self.telemetry_seq,
            captured_at_ns: now_ns,
            cpu: CpuTelemetry {
                temp_celsius: TelemetrySample::fresh(48, now_ns),
                package_power_watts: if self.driver_available {
                    TelemetrySample::fresh(14.2, now_ns)
                } else {
                    TelemetrySample::unavailable(now_ns)
                },
                tj_max_celsius: TelemetrySample::fresh(100, now_ns),
                effective_thermal_limit_celsius: TelemetrySample::fresh(100, now_ns),
                throttle_reasons: TelemetrySample::fresh(0, now_ns),
                usage_percent: TelemetrySample::fresh(5.5, now_ns),
                ..CpuTelemetry::default()
            },
            gpu,
            fans: FanTelemetry {
                cpu_rpm: TelemetrySample::fresh(2200, now_ns),
                gpu_rpm: TelemetrySample::fresh(2100, now_ns),
                cpu_max_rpm: TelemetrySample::fresh(self.cpu_max_rpm, now_ns),
                gpu_max_rpm: TelemetrySample::fresh(self.gpu_max_rpm, now_ns),
                native_stage: TelemetrySample::unavailable(now_ns),
            },
            battery,
        }
    }

    fn battery_calibration_capability(&mut self) -> BatteryCalibrationCapability {
        if !self.battery_cal_supported {
            return BatteryCalibrationCapability {
                capability: RuntimeCapabilityDescriptor::unavailable(false, false, None),
                state: BatteryCalibrationState::Unsupported,
                requires_ac: true,
            };
        }
        if self.battery_cal_temporarily_inaccessible {
            return BatteryCalibrationCapability {
                capability: RuntimeCapabilityDescriptor::temporarily_inaccessible(
                    true,
                    true,
                    Some("Battery controller temporarily busy".into()),
                    false,
                ),
                state: BatteryCalibrationState::Idle,
                requires_ac: true,
            };
        }
        let ac_ok = self.power_source == PowerSourceKind::Ac;
        BatteryCalibrationCapability {
            capability: if ac_ok {
                RuntimeCapabilityDescriptor::available(true, None)
            } else {
                RuntimeCapabilityDescriptor::temporarily_inaccessible(
                    true,
                    true,
                    Some("AC power required".into()),
                    false,
                )
            },
            state: self.battery_cal_state,
            requires_ac: true,
        }
    }

    fn set_battery_calibration(
        &mut self,
        start: bool,
    ) -> Result<BatteryCalibrationState, HardwareBackendError> {
        self.recorded.push(RecordedOp::SetBatteryCalibration(start));
        if !self.battery_cal_supported {
            return Err(HardwareBackendError::Unsupported(
                "Battery calibration unsupported".into(),
            ));
        }
        if self.battery_cal_temporarily_inaccessible {
            return Err(HardwareBackendError::TemporarilyUnavailable(
                "Battery controller busy".into(),
            ));
        }
        if start && self.power_source != PowerSourceKind::Ac {
            return Err(HardwareBackendError::TemporarilyUnavailable(
                "AC power required".into(),
            ));
        }
        self.battery_cal_state = if start {
            BatteryCalibrationState::Active
        } else {
            BatteryCalibrationState::Idle
        };
        Ok(self.battery_cal_state)
    }

    fn shutdown_and_restore(&mut self) -> Result<(), HardwareBackendError> {
        self.recorded.push(RecordedOp::ShutdownAndRestore);
        if self.fail_all_ec_writes {
            return Err(HardwareBackendError::Failed(
                "failed to restore EC on shutdown".into(),
            ));
        }
        self.fan_mode = FanControlMode::Auto;
        self.fan_boost = (0, 0);
        self.restored_on_shutdown = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_ten_simulator_scenarios_behave_distinctly() {
        assert_eq!(SimulatorScenario::ALL.len(), 10);

        let phn = MockHardwareBackend::for_scenario(SimulatorScenario::Phn16s71);
        assert_eq!(phn.identity.model, "Predator PHN16S-71");
        assert_eq!(phn.actp_code, Some(0x08));

        let ph16 = MockHardwareBackend::for_scenario(SimulatorScenario::Ph1673);
        assert_eq!(ph16.identity.board_product.as_deref(), Some("Emira_ARX"));
        assert_eq!(ph16.current_mode, PowerMode::Turbo);

        let mut unsup = MockHardwareBackend::for_scenario(SimulatorScenario::UnsupportedLaptop);
        assert!(unsup.read_power_mode().is_err());
        assert!(unsup.write_gpu_mux(GpuMuxMode::Discrete).is_err());
        assert!(
            !unsup
                .battery_calibration_capability()
                .capability
                .is_supported_hardware
        );

        let mut asleep = MockHardwareBackend::for_scenario(SimulatorScenario::SleepingNvidiaGpu);
        let snap = asleep.sample_telemetry(TelemetryDemand::MAIN_WINDOW, 100);
        assert_eq!(snap.gpu.supply, GpuSensorSupply::ConfirmedAsleep);
        assert_eq!(snap.gpu.temp_celsius.value, None);

        let mut no_drv = MockHardwareBackend::for_scenario(SimulatorScenario::MissingDriver);
        assert!(matches!(
            no_drv.set_fan_boost(50, 50),
            Err(HardwareBackendError::TemporarilyUnavailable(_))
        ));
        assert_eq!(
            no_drv
                .sample_telemetry(TelemetryDemand::MAIN_WINDOW, 100)
                .cpu
                .package_power_watts
                .value,
            None
        );

        let mut batt = MockHardwareBackend::for_scenario(SimulatorScenario::BatteryPower);
        assert!(matches!(
            batt.write_power_mode(PowerMode::Turbo),
            Err(HardwareBackendError::TemporarilyUnavailable(_))
        ));
        assert!(
            batt.battery_calibration_capability()
                .capability
                .is_temporarily_inaccessible()
        );

        let mut part = MockHardwareBackend::for_scenario(SimulatorScenario::PartiallyUnavailable);
        assert_eq!(
            part.sample_telemetry(TelemetryDemand::MAIN_WINDOW, 100)
                .gpu
                .temp_celsius
                .value,
            None
        );
        assert!(part.set_cool_boost(true).is_err());
        assert!(
            part.battery_calibration_capability()
                .capability
                .is_temporarily_inaccessible()
        );

        let mut fail_ec = MockHardwareBackend::for_scenario(SimulatorScenario::FailedEcWrites);
        assert!(fail_ec.set_fan_boost(60, 60).is_err());
        assert!(fail_ec.restore_factory_fans().is_err());

        let mut sleep = MockHardwareBackend::for_scenario(SimulatorScenario::SleepResume);
        sleep.simulate_suspend();
        assert!(sleep.suspended);
        sleep.simulate_resume();
        assert!(!sleep.suspended);
        assert!(sleep.resume_requires_fan_proof);

        let mut mux = MockHardwareBackend::for_scenario(SimulatorScenario::GpuModeSwitching);
        mux.begin_gpu_switch(GpuMuxMode::Discrete).unwrap();
        assert_eq!(
            mux.sample_telemetry(TelemetryDemand::MAIN_WINDOW, 200)
                .gpu
                .supply,
            GpuSensorSupply::IdleSuppressed
        );
        assert!(mux.write_gpu_mux(GpuMuxMode::Optimus).is_err());
        assert_eq!(mux.complete_gpu_switch().unwrap(), GpuMuxMode::Discrete);
    }
}
