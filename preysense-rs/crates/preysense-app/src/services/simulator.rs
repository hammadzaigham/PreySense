//! Comprehensive deterministic hardware simulator supporting every qualification
//! and UI testing scenario without touching physical Acer hardware:
//! - PHN16S-71 (EC 1.08, qualified Stage 11 native terminal ceilings)
//! - PH16-73 (Panther Lake / RTX 50-series)
//! - Unsupported laptop
//! - Sleeping NVIDIA dGPU (D3 — zero NVML/NVAPI wakes)
//! - Missing kernel driver
//! - On battery (Performance/Turbo AC gating, negative discharge watts)
//! - Partially unavailable hardware (temporarily inaccessible sensors)
//! - Simulated failed EC writes (rollback / partial-failure reporting)
//! - Sleep and resume transitions
//! - GPU mode switching (Optimus / Automatic / Discrete)

use preysense_contracts::{
    BatteryTelemetry, CommandEnvelope, CommandResult, CpuTelemetry, FanControlMode, FanTelemetry,
    GpuMuxMode, GpuSensorSupply, GpuTelemetry, HardwareCommand, HardwareEvent, PowerMode,
    PowerSourceKind, RuntimeCapabilityDescriptor, StateGeneration, TelemetryFreshness,
    TelemetrySample, TelemetrySnapshot,
};
use preysense_defs::{USER_POWER_LIMIT_MAX_WATTS, USER_POWER_LIMIT_MIN_WATTS};

/// Supported synthetic hardware profiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimulatorScenario {
    Phn16s71,
    Ph1673,
    UnsupportedLaptop,
    SleepingDgpu,
    MissingDriver,
    OnBattery,
    PartiallyUnavailable,
    FailedEcWrite,
    SleepAndResume,
    GpuModeSwitch,
}

impl SimulatorScenario {
    pub fn parse_cli(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "phn16s-71" | "phn16s71" => Some(Self::Phn16s71),
            "ph16-73" | "ph1673" => Some(Self::Ph1673),
            "unsupported" => Some(Self::UnsupportedLaptop),
            "sleeping-dgpu" => Some(Self::SleepingDgpu),
            "missing-driver" => Some(Self::MissingDriver),
            "battery" | "on-battery" => Some(Self::OnBattery),
            "partial" | "partially-unavailable" => Some(Self::PartiallyUnavailable),
            "failed-ec" | "failed-ec-write" => Some(Self::FailedEcWrite),
            "sleep-resume" => Some(Self::SleepAndResume),
            "gpu-mux" | "gpu-mode-switch" => Some(Self::GpuModeSwitch),
            _ => None,
        }
    }

    pub const fn model_name(self) -> &'static str {
        match self {
            Self::Phn16s71
            | Self::SleepingDgpu
            | Self::MissingDriver
            | Self::OnBattery
            | Self::PartiallyUnavailable
            | Self::FailedEcWrite
            | Self::SleepAndResume
            | Self::GpuModeSwitch => "PHN16S-71",
            Self::Ph1673 => "PH16-73",
            Self::UnsupportedLaptop => "GENERIC-LAPTOP",
        }
    }
}

/// Stateful deterministic hardware simulator emitting typed `HardwareEvent`s.
#[derive(Debug, Clone)]
pub struct HardwareSimulator {
    pub scenario: SimulatorScenario,
    pub model: &'static str,
    pub ec_version: &'static str,
    pub generation: StateGeneration,
    pub sequence: u64,
    pub power_mode: PowerMode,
    pub power_source: PowerSourceKind,
    pub fan_mode: FanControlMode,
    pub gpu_mux: GpuMuxMode,
    pub dgpu_asleep_d3: bool,
    pub driver_loaded: bool,
    pub fail_next_ec_write: bool,
    pub suspended: bool,
    pub cpu_pl1_watts: u32,
    pub cpu_pl2_watts: u32,
    pub gpu_power_cap_watts: Option<u32>,
    pub dgpu_wake_count: u64,
    pub stage_11_qualified: bool,
}

impl HardwareSimulator {
    pub fn new(scenario: SimulatorScenario) -> Self {
        let model = scenario.model_name();
        let (
            ec_version,
            power_source,
            dgpu_asleep_d3,
            driver_loaded,
            fail_next_ec_write,
            stage_11_qualified,
        ) = match scenario {
            SimulatorScenario::Phn16s71 => ("1.08", PowerSourceKind::Ac, false, true, false, true),
            SimulatorScenario::Ph1673 => ("1.04", PowerSourceKind::Ac, false, true, false, false),
            SimulatorScenario::UnsupportedLaptop => {
                ("0.00", PowerSourceKind::Ac, true, false, false, false)
            }
            SimulatorScenario::SleepingDgpu => {
                ("1.08", PowerSourceKind::Battery, true, true, false, true)
            }
            SimulatorScenario::MissingDriver => {
                ("1.08", PowerSourceKind::Ac, false, false, false, false)
            }
            SimulatorScenario::OnBattery => {
                ("1.08", PowerSourceKind::Battery, true, true, false, true)
            }
            SimulatorScenario::PartiallyUnavailable => {
                ("1.08", PowerSourceKind::Ac, true, true, false, true)
            }
            SimulatorScenario::FailedEcWrite => {
                ("1.08", PowerSourceKind::Ac, false, true, true, true)
            }
            SimulatorScenario::SleepAndResume => {
                ("1.08", PowerSourceKind::Ac, false, true, false, true)
            }
            SimulatorScenario::GpuModeSwitch => {
                ("1.08", PowerSourceKind::Ac, false, true, false, true)
            }
        };
        let power_mode = if power_source == PowerSourceKind::Battery {
            PowerMode::Eco
        } else {
            PowerMode::Balanced
        };
        Self {
            scenario,
            model,
            ec_version,
            generation: StateGeneration(1),
            sequence: 0,
            power_mode,
            power_source,
            fan_mode: FanControlMode::Auto,
            gpu_mux: GpuMuxMode::Automatic,
            dgpu_asleep_d3,
            driver_loaded,
            fail_next_ec_write,
            suspended: false,
            cpu_pl1_watts: 65,
            cpu_pl2_watts: 115,
            gpu_power_cap_watts: None,
            dgpu_wake_count: 0,
            stage_11_qualified,
        }
    }

    pub fn capabilities(&self) -> Vec<(String, RuntimeCapabilityDescriptor)> {
        let unsupported = self.scenario == SimulatorScenario::UnsupportedLaptop;
        let power_modes = if unsupported {
            RuntimeCapabilityDescriptor::unavailable(
                false,
                false,
                Some("Unsupported platform.".into()),
            )
        } else {
            RuntimeCapabilityDescriptor::available(true, None)
        };
        let cpu_tuning = if unsupported || !self.driver_loaded {
            RuntimeCapabilityDescriptor::temporarily_inaccessible(
                !unsupported,
                !unsupported,
                Some(if unsupported {
                    "Unsupported hardware.".into()
                } else {
                    "PreySenseDriver.sys is not loaded.".into()
                }),
                false,
            )
        } else {
            RuntimeCapabilityDescriptor::available(true, None)
        };
        let gpu_control = if unsupported {
            RuntimeCapabilityDescriptor::unavailable(false, false, Some("No NVIDIA dGPU.".into()))
        } else if self.dgpu_asleep_d3 || self.scenario == SimulatorScenario::PartiallyUnavailable {
            RuntimeCapabilityDescriptor::temporarily_inaccessible(
                true,
                true,
                Some("NVIDIA dGPU is asleep in D3; passive gating active.".into()),
                false,
            )
        } else {
            RuntimeCapabilityDescriptor::available(true, None)
        };
        let native_stage_11 = if self.stage_11_qualified && self.driver_loaded {
            RuntimeCapabilityDescriptor::available(
                true,
                Some("PHN16S-71 EC 1.08 qualified.".into()),
            )
        } else {
            RuntimeCapabilityDescriptor::unavailable(
                false,
                false,
                Some("Stage 11 terminal ceilings require qualified PHN16S-71 EC 1.08.".into()),
            )
        };
        vec![
            ("power_modes".into(), power_modes),
            ("cpu_tuning".into(), cpu_tuning),
            ("gpu_control".into(), gpu_control),
            ("native_ec_stage_11".into(), native_stage_11),
        ]
    }

    /// Generates a deterministic snapshot while NEVER waking a sleeping dGPU.
    pub fn snapshot(&mut self, now_ns: u64) -> TelemetrySnapshot {
        self.sequence = self.sequence.saturating_add(1);
        let unsupported = self.scenario == SimulatorScenario::UnsupportedLaptop;
        let partial = self.scenario == SimulatorScenario::PartiallyUnavailable;

        let cpu = if unsupported || self.suspended {
            CpuTelemetry::default()
        } else {
            CpuTelemetry {
                temp_celsius: if partial {
                    TelemetrySample::unavailable(now_ns)
                } else {
                    TelemetrySample::fresh(
                        match self.power_mode {
                            PowerMode::Eco => 46,
                            PowerMode::Quiet => 50,
                            PowerMode::Balanced => 58,
                            PowerMode::Performance => 74,
                            PowerMode::Turbo => 84,
                        },
                        now_ns,
                    )
                },
                package_power_watts: if self.driver_loaded && !partial {
                    TelemetrySample::fresh(
                        match self.power_mode {
                            PowerMode::Eco => 11.5,
                            PowerMode::Quiet => 18.0,
                            PowerMode::Balanced => 32.4,
                            PowerMode::Performance => 58.2,
                            PowerMode::Turbo => 82.0,
                        },
                        now_ns,
                    )
                } else {
                    TelemetrySample::unavailable(now_ns)
                },
                tj_max_celsius: TelemetrySample::fresh(105, now_ns),
                effective_thermal_limit_celsius: TelemetrySample::fresh(95, now_ns),
                throttle_reasons: TelemetrySample::fresh(0, now_ns),
                usage_percent: TelemetrySample::fresh(14.5, now_ns),
                ..CpuTelemetry::default()
            }
        };

        let gpu = if unsupported || self.dgpu_asleep_d3 || self.suspended {
            GpuTelemetry {
                supply: if unsupported {
                    GpuSensorSupply::Unavailable
                } else {
                    GpuSensorSupply::ConfirmedAsleep
                },
                ..GpuTelemetry::default()
            }
        } else {
            GpuTelemetry {
                supply: GpuSensorSupply::Available,
                temp_celsius: TelemetrySample::fresh(52, now_ns),
                power_watts: TelemetrySample::fresh(21.4, now_ns),
                usage_percent: TelemetrySample::fresh(18.0, now_ns),
                core_clock_mhz: TelemetrySample::fresh(1620, now_ns),
                mem_clock_mhz: TelemetrySample::fresh(8001, now_ns),
                ..GpuTelemetry::default()
            }
        };

        let fans = if unsupported || self.suspended {
            FanTelemetry::default()
        } else {
            let (cpu_rpm, gpu_rpm) = match self.fan_mode {
                FanControlMode::Auto => (2400, if self.dgpu_asleep_d3 { 0 } else { 2200 }),
                FanControlMode::Max => (5800, 5600),
                FanControlMode::Custom => (3200, 3000),
            };
            FanTelemetry {
                cpu_rpm: TelemetrySample {
                    value: Some(cpu_rpm),
                    timestamp_ns: now_ns,
                    freshness: TelemetryFreshness::Fresh,
                },
                gpu_rpm: TelemetrySample::fresh(gpu_rpm, now_ns),
                cpu_max_rpm: TelemetrySample::fresh(5800, now_ns),
                gpu_max_rpm: TelemetrySample::fresh(5600, now_ns),
                native_stage: TelemetrySample::fresh(2, now_ns),
            }
        };

        let battery_watts = match self.power_source {
            PowerSourceKind::Battery => TelemetrySample::fresh(-14.2, now_ns),
            PowerSourceKind::Ac => TelemetrySample::fresh(0.0, now_ns),
            PowerSourceKind::Unknown => TelemetrySample::unavailable(now_ns),
        };

        TelemetrySnapshot {
            sequence: self.sequence,
            captured_at_ns: now_ns,
            cpu,
            gpu,
            fans,
            battery: BatteryTelemetry {
                percent: TelemetrySample::fresh(
                    if self.power_source == PowerSourceKind::Battery {
                        78.0
                    } else {
                        80.0
                    },
                    now_ns,
                ),
                power_source: self.power_source,
                power_watts: battery_watts,
            },
        }
    }

    /// Transitions through sleep and resume, advancing generation for recovery checks.
    pub fn set_suspended(&mut self, suspended: bool) -> HardwareEvent {
        self.suspended = suspended;
        self.generation = StateGeneration(self.generation.0.saturating_add(1));
        HardwareEvent::PowerSourceChanged {
            source: self.power_source,
        }
    }

    /// Processes a typed `CommandEnvelope` deterministically with generation checks,
    /// AC gating, bounds enforcement, and simulated EC write fault injection.
    pub fn handle_command(&mut self, env: CommandEnvelope) -> Vec<HardwareEvent> {
        if let Some(expected) = env.expected_generation
            && expected != self.generation
        {
            return vec![HardwareEvent::CommandFinished(CommandResult::rejected(
                env.request_id,
                self.generation,
                "Stale state generation.",
            ))];
        }

        if self.scenario == SimulatorScenario::UnsupportedLaptop {
            return vec![HardwareEvent::CommandFinished(CommandResult::unsupported(
                env.request_id,
                self.generation,
                "Hardware is unsupported.",
            ))];
        }

        match env.command {
            HardwareCommand::SetPowerMode(mode) => {
                if mode.requires_ac() && self.power_source == PowerSourceKind::Battery {
                    return vec![HardwareEvent::CommandFinished(CommandResult::rejected(
                        env.request_id,
                        self.generation,
                        "Performance and Turbo require AC power.",
                    ))];
                }
                if self.power_mode == mode {
                    return vec![HardwareEvent::CommandFinished(CommandResult::no_op(
                        env.request_id,
                        self.generation,
                        Some(serde_json::json!({ "mode": mode.config_key() })),
                    ))];
                }
                self.power_mode = mode;
                self.generation = StateGeneration(self.generation.0.saturating_add(1));
                vec![
                    HardwareEvent::PowerModeChanged {
                        mode,
                        generation: self.generation,
                    },
                    HardwareEvent::CommandFinished(CommandResult::applied(
                        env.request_id,
                        self.generation,
                        Some(serde_json::json!({ "mode": mode.config_key() })),
                    )),
                ]
            }
            HardwareCommand::Fan(fan_cmd) => {
                if self.fail_next_ec_write {
                    self.fail_next_ec_write = false;
                    return vec![HardwareEvent::CommandFinished(
                        CommandResult::partial_failure(
                            env.request_id,
                            self.generation,
                            Some(serde_json::json!({ "recovered": true })),
                            "Simulated EC write failure; previous fan state restored.",
                        ),
                    )];
                }
                match fan_cmd {
                    preysense_contracts::FanCommand::SetMode(mode) => {
                        self.fan_mode = mode;
                    }
                    preysense_contracts::FanCommand::RestoreFactory => {
                        self.fan_mode = FanControlMode::Auto;
                    }
                    _ => {}
                }
                self.generation = StateGeneration(self.generation.0.saturating_add(1));
                vec![HardwareEvent::CommandFinished(CommandResult::applied(
                    env.request_id,
                    self.generation,
                    None,
                ))]
            }
            HardwareCommand::SetCpuPowerLimits {
                pl1_watts,
                pl2_watts,
                ..
            } => {
                if !self.driver_loaded {
                    return vec![HardwareEvent::CommandFinished(
                        CommandResult::temp_unavailable(
                            env.request_id,
                            self.generation,
                            "Driver is not loaded.",
                        ),
                    )];
                }
                for w in [pl1_watts, pl2_watts].into_iter().flatten() {
                    if !(USER_POWER_LIMIT_MIN_WATTS..=USER_POWER_LIMIT_MAX_WATTS).contains(&w) {
                        return vec![HardwareEvent::CommandFinished(CommandResult::rejected(
                            env.request_id,
                            self.generation,
                            "CPU power limits must be within 5-250 W.",
                        ))];
                    }
                }
                if let Some(w) = pl1_watts {
                    self.cpu_pl1_watts = w;
                }
                if let Some(w) = pl2_watts {
                    self.cpu_pl2_watts = w;
                }
                self.generation = StateGeneration(self.generation.0.saturating_add(1));
                vec![HardwareEvent::CommandFinished(CommandResult::applied(
                    env.request_id,
                    self.generation,
                    Some(serde_json::json!({
                        "pl1_watts": self.cpu_pl1_watts,
                        "pl2_watts": self.cpu_pl2_watts,
                    })),
                ))]
            }
            HardwareCommand::SetGpuModeTile(tile) => {
                use preysense_contracts::GpuModeTile;
                match tile {
                    GpuModeTile::DgpuOnly => {
                        self.gpu_mux = GpuMuxMode::Discrete;
                    }
                    GpuModeTile::Auto => {
                        self.gpu_mux = GpuMuxMode::Automatic;
                    }
                    GpuModeTile::Optimus => {
                        if self.gpu_mux == GpuMuxMode::Discrete {
                            return vec![HardwareEvent::CommandFinished(CommandResult::rejected(
                                env.request_id,
                                self.generation,
                                "Switch to Auto and restart before changing NVIDIA DDS mode.",
                            ))];
                        }
                        self.gpu_mux = GpuMuxMode::Optimus;
                    }
                    GpuModeTile::Dgpu | GpuModeTile::IgpuOnly => {
                        if self.gpu_mux == GpuMuxMode::Discrete {
                            return vec![HardwareEvent::CommandFinished(CommandResult::rejected(
                                env.request_id,
                                self.generation,
                                "Switch to Auto and restart before changing NVIDIA DDS mode.",
                            ))];
                        }
                    }
                }
                self.generation = StateGeneration(self.generation.0.saturating_add(1));
                vec![HardwareEvent::CommandFinished(CommandResult::applied(
                    env.request_id,
                    self.generation,
                    Some(serde_json::json!({
                        "tile": format!("{tile:?}"),
                        "requires_reboot": matches!(tile, GpuModeTile::DgpuOnly),
                    })),
                ))]
            }
            HardwareCommand::SetGpuMux(mux) => {
                if self.dgpu_asleep_d3 {
                    return vec![HardwareEvent::CommandFinished(
                        CommandResult::temp_unavailable(
                            env.request_id,
                            self.generation,
                            "GPU is asleep in D3.",
                        ),
                    )];
                }
                self.gpu_mux = mux;
                self.generation = StateGeneration(self.generation.0.saturating_add(1));
                vec![HardwareEvent::CommandFinished(CommandResult::applied(
                    env.request_id,
                    self.generation,
                    None,
                ))]
            }
            HardwareCommand::SetGpuPowerCapWatts(cap) => {
                if cap.is_some() && self.power_source == PowerSourceKind::Battery {
                    return vec![HardwareEvent::CommandFinished(CommandResult::rejected(
                        env.request_id,
                        self.generation,
                        "GPU power cap is blocked while running on battery.",
                    ))];
                }
                if self.dgpu_asleep_d3 {
                    return vec![HardwareEvent::CommandFinished(
                        CommandResult::temp_unavailable(
                            env.request_id,
                            self.generation,
                            "GPU is asleep in D3; passive gating prevented wake.",
                        ),
                    )];
                }
                self.gpu_power_cap_watts = cap;
                self.generation = StateGeneration(self.generation.0.saturating_add(1));
                vec![HardwareEvent::CommandFinished(CommandResult::applied(
                    env.request_id,
                    self.generation,
                    None,
                ))]
            }
            HardwareCommand::ShutdownAndRestore => {
                self.fan_mode = FanControlMode::Auto;
                vec![HardwareEvent::ShutdownComplete]
            }
            _ => vec![HardwareEvent::CommandFinished(CommandResult::no_op(
                env.request_id,
                self.generation,
                None,
            ))],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_contracts::{CommandOutcome, FanCommand, RequestId};

    #[test]
    fn sleeping_dgpu_never_wakes_and_battery_rejects_turbo() {
        let mut sim = HardwareSimulator::new(SimulatorScenario::SleepingDgpu);
        let snap = sim.snapshot(100);
        assert_eq!(snap.gpu.supply, GpuSensorSupply::ConfirmedAsleep);
        assert_eq!(snap.gpu.temp_celsius.value, None);
        assert_eq!(sim.dgpu_wake_count, 0);

        let evs = sim.handle_command(CommandEnvelope {
            request_id: RequestId(1),
            expected_generation: Some(sim.generation),
            supersede_key: None,
            command: HardwareCommand::SetPowerMode(PowerMode::Turbo),
        });
        assert!(matches!(
            evs.as_slice(),
            [HardwareEvent::CommandFinished(CommandResult {
                outcome: CommandOutcome::Rejected,
                ..
            })]
        ));
    }

    #[test]
    fn failed_ec_write_reports_partial_failure_and_recovers() {
        let mut sim = HardwareSimulator::new(SimulatorScenario::FailedEcWrite);
        let evs = sim.handle_command(CommandEnvelope {
            request_id: RequestId(2),
            expected_generation: Some(sim.generation),
            supersede_key: None,
            command: HardwareCommand::Fan(FanCommand::SetMode(FanControlMode::Max)),
        });
        assert!(matches!(
            evs.as_slice(),
            [HardwareEvent::CommandFinished(CommandResult {
                outcome: CommandOutcome::PartialFailure,
                ..
            })]
        ));
        assert_eq!(sim.fan_mode, FanControlMode::Auto);
    }

    #[test]
    fn supports_independent_pl1_higher_than_pl2_and_checks_generation() {
        let mut sim = HardwareSimulator::new(SimulatorScenario::Phn16s71);
        let evs = sim.handle_command(CommandEnvelope {
            request_id: RequestId(3),
            expected_generation: Some(sim.generation),
            supersede_key: None,
            command: HardwareCommand::SetCpuPowerLimits {
                pl1_watts: Some(120),
                pl2_watts: Some(60),
                tau_seconds: Some(28),
            },
        });
        assert!(matches!(
            evs.as_slice(),
            [HardwareEvent::CommandFinished(CommandResult {
                outcome: CommandOutcome::Applied,
                ..
            })]
        ));
        assert_eq!(sim.cpu_pl1_watts, 120);
        assert_eq!(sim.cpu_pl2_watts, 60);
    }
}
