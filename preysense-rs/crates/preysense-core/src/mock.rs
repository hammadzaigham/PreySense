//! Deterministic fake hardware backend with operation recording and fault injection
//! for test-first migration and coordinator verification.

use preysense_contracts::{
    BatteryCalibrationCapability, BatteryCalibrationState, BatteryTelemetry, CpuTelemetry,
    FanControlMode, FanTelemetry, GpuMuxMode, GpuSensorSupply, GpuTelemetry, HardwareBackend,
    HardwareBackendError, PowerMode, PowerSourceKind, RuntimeCapabilityDescriptor, TelemetryDemand,
    TelemetrySample, TelemetrySnapshot,
};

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
        }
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
        self.fan_mode = mode;
        Ok(self.fan_mode)
    }

    fn set_fan_boost(&mut self, cpu: u8, gpu: u8) -> Result<(u8, u8), HardwareBackendError> {
        self.recorded.push(RecordedOp::SetFanBoost(cpu, gpu));
        if let Some(fault) = self.next_fan_fault.take() {
            return Err(fault_to_err(fault));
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
        self.fan_mode = FanControlMode::Auto;
        self.fan_boost = (0, 0);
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
        self.gpu_mux = Some(mux);
        Ok(mux)
    }

    fn sample_telemetry(&mut self, demand: TelemetryDemand, now_ns: u64) -> TelemetrySnapshot {
        self.recorded.push(RecordedOp::SampleTelemetry(demand));
        self.telemetry_seq += 1;
        let gpu = if !demand.needs_gpu() {
            GpuTelemetry::default()
        } else if self.gpu_asleep {
            GpuTelemetry {
                supply: GpuSensorSupply::ConfirmedAsleep,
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
            }
        };
        let battery = if demand.needs_battery() {
            BatteryTelemetry {
                percent: TelemetrySample::fresh(80.0, now_ns),
                power_source: self.power_source,
                power_watts: TelemetrySample::fresh(0.0, now_ns),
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
                package_power_watts: TelemetrySample::fresh(14.2, now_ns),
                tj_max_celsius: TelemetrySample::fresh(100, now_ns),
                effective_thermal_limit_celsius: TelemetrySample::fresh(100, now_ns),
                throttle_reasons: TelemetrySample::fresh(0, now_ns),
                usage_percent: TelemetrySample::fresh(5.5, now_ns),
            },
            gpu,
            fans: FanTelemetry {
                cpu_rpm: TelemetrySample::fresh(2200, now_ns),
                gpu_rpm: TelemetrySample::fresh(2100, now_ns),
                cpu_max_rpm: TelemetrySample::fresh(6800, now_ns),
                gpu_max_rpm: TelemetrySample::fresh(6400, now_ns),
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
        self.fan_mode = FanControlMode::Auto;
        self.fan_boost = (0, 0);
        self.restored_on_shutdown = true;
        Ok(())
    }
}
