//! Live closed-loop Software fan controller (`MainViewModel.Fans.cs` parity).
//!
//! Coordinates the power-aware two-zone asymmetric CPU EMA filter
//! ([`SoftwareCpuTempFilter`]), GPU EMA filter ([`SoftwareGpuTempFilter`]),
//! passive GPU thermal policy ([`SoftwareGpuThermalPolicyResolver`]), bounded
//! CPU/GPU telemetry grace windows with cooling-demand floors, 3-sample
//! recovery reclaim after relinquishing to OEM Auto, and the coupled curve
//! evaluator ([`FanCurveFollower`]).

use preysense_contracts::{TelemetryFreshness, TelemetrySnapshot};

use crate::fans::curve::{
    FanCurveFollower, SoftwareCpuTempFilter, SoftwareCpuThermalHints, SoftwareFanResponseMode,
    SoftwareGpuTempFilter, SoftwareGpuThermalPolicy, SoftwareGpuThermalPolicyResolver,
};
use crate::fans::types::{FactoryFanTable, FanCurveProfile};

/// Live internal package thermal (bit 0) and critical (bit 4) bits in
/// `IA32_PACKAGE_THERM_STATUS` (`0x1B1`) that bypass Software rising EMA smoothing.
/// Matches `CpuTelemetryReader.SoftwareSmoothingThermalStatusMask` in C#.
pub const SOFTWARE_SMOOTHING_THERMAL_STATUS_MASK: u64 = (1 << 0) | (1 << 4);

/// Consecutive clean telemetry samples required before Software fan control
/// reclaims ownership after relinquishing to OEM Auto on grace expiry.
pub const SOFTWARE_RECOVERY_REQUIRED_SAMPLES: u32 = 3;

/// Minimum backoff between repeated OEM Auto restore attempts after failure.
pub const SOFTWARE_AUTO_RESTORE_RETRY_BACKOFF_MS: i64 = 1500;

/// Returns `true` when live internal package thermal or critical throttle status
/// should bypass rising EMA smoothing and track raw CPU temperature immediately.
#[must_use]
pub const fn has_active_thermal_status(throttle_reasons: Option<u64>) -> bool {
    match throttle_reasons {
        Some(bits) => (bits & SOFTWARE_SMOOTHING_THERMAL_STATUS_MASK) != 0,
        None => false,
    }
}

/// Actuator target mode for a Software Custom fan curve evaluation tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoftwareFanActuatorMode {
    /// Writes `(cpu%, gpu%)` where percentages represent direct EC / factory-boost
    /// or absolute-of-max-RPM (`hybrid_absolute = true`) targets.
    Percent { absolute_of_max_rpm: bool },
    /// Evaluates absolute RPM directly (`ZGRJ`, `ZPC`, `Discovery`) with no 0..100 quantization.
    AbsoluteRpm {
        min_cpu_rpm: i32,
        max_cpu_rpm: i32,
        min_gpu_rpm: i32,
        max_gpu_rpm: i32,
    },
}

/// Current lifecycle phase of [`SoftwareFanLoop`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SoftwareFanLoopPhase {
    #[default]
    Idle,
    Running,
    GraceHold,
    RelinquishedAwaitingRecovery { valid_samples: u32 },
}

/// Pure decision produced by [`SoftwareFanLoop::evaluate_tick`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoftwareFanTickDecision {
    /// Loop is idle or awaiting recovery reclaim; do not write fans.
    NoAction,
    /// Telemetry grace expired; caller must relinquish ownership to OEM Auto.
    RelinquishToAuto { reason: &'static str },
    /// Evaluated coupled percentage targets (`0..=100`, 0 RPM / 0% permitted).
    ApplyPercent {
        cpu_percent: u8,
        gpu_percent: u8,
        stage: usize,
        absolute_of_max_rpm: bool,
        in_grace: bool,
        filtered_cpu_c: i32,
        filtered_gpu_c: i32,
    },
    /// Evaluated coupled absolute RPM targets (`>= 0`, 0 RPM permitted).
    ApplyAbsoluteRpm {
        cpu_rpm: i32,
        gpu_rpm: i32,
        stage: usize,
        in_grace: bool,
        filtered_cpu_c: i32,
        filtered_gpu_c: i32,
    },
}

/// Stateful closed-loop Software fan curve controller.
#[derive(Debug)]
pub struct SoftwareFanLoop {
    profile: Option<FanCurveProfile>,
    response_mode: SoftwareFanResponseMode,
    cpu_filter: SoftwareCpuTempFilter,
    gpu_filter: SoftwareGpuTempFilter,
    follower: FanCurveFollower,
    phase: SoftwareFanLoopPhase,
    last_valid_cpu_temp_c: Option<i32>,
    last_valid_cpu_temp_ms: i64,
    gpu_active_sensor_failure_since_ms: Option<i64>,
    grace_floor_filtered_cpu_c: Option<i32>,
    grace_floor_cpu_demand: Option<i32>,
    grace_floor_gpu_demand: Option<i32>,
    relinquished_auto_confirmed: bool,
    last_auto_restore_attempt_ms: i64,
}

impl Default for SoftwareFanLoop {
    fn default() -> Self {
        Self::new()
    }
}

impl SoftwareFanLoop {
    #[must_use]
    pub fn new() -> Self {
        Self {
            profile: None,
            response_mode: SoftwareFanResponseMode::Balanced,
            cpu_filter: SoftwareCpuTempFilter::new(
                SoftwareCpuTempFilter::DEFAULT_IMMEDIATE_RAW_TEMP_C,
                SoftwareFanResponseMode::Balanced,
            ),
            gpu_filter: SoftwareGpuTempFilter::new(
                SoftwareGpuTempFilter::TIME_CONSTANT_SECONDS,
                SoftwareGpuTempFilter::DEFAULT_IMMEDIATE_RAW_TEMP_C,
            ),
            follower: FanCurveFollower::new(),
            phase: SoftwareFanLoopPhase::Idle,
            last_valid_cpu_temp_c: None,
            last_valid_cpu_temp_ms: 0,
            gpu_active_sensor_failure_since_ms: None,
            grace_floor_filtered_cpu_c: None,
            grace_floor_cpu_demand: None,
            grace_floor_gpu_demand: None,
            relinquished_auto_confirmed: false,
            last_auto_restore_attempt_ms: 0,
        }
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.profile
            .as_ref()
            .is_some_and(|p| !p.software_cooling_points.is_empty())
    }

    #[must_use]
    pub const fn phase(&self) -> SoftwareFanLoopPhase {
        self.phase
    }

    #[must_use]
    pub fn profile(&self) -> Option<&FanCurveProfile> {
        self.profile.as_ref()
    }

    #[must_use]
    pub const fn response_mode(&self) -> SoftwareFanResponseMode {
        self.response_mode
    }

    /// Arms or disarms the closed-loop software fan controller.
    ///
    /// Changing only `response_mode` or `hysteresis_celsius` on an already-running
    /// curve preserves smooth filter state; switching curve points, disarming, or
    /// re-arming from idle resets the follower and filters cleanly.
    pub fn configure(
        &mut self,
        profile: Option<FanCurveProfile>,
        response_mode: SoftwareFanResponseMode,
    ) {
        self.response_mode = response_mode;
        self.cpu_filter.set_response_mode(response_mode);
        let Some(next) = profile.filter(|p| !p.software_cooling_points.is_empty()) else {
            self.disarm();
            return;
        };
        let points_unchanged = self
            .profile
            .as_ref()
            .is_some_and(|cur| cur.software_cooling_points == next.software_cooling_points);
        self.profile = Some(next);
        if !points_unchanged || self.phase == SoftwareFanLoopPhase::Idle {
            self.reset_runtime_state();
            self.phase = SoftwareFanLoopPhase::Running;
        }
    }

    /// Stops closed-loop evaluation and clears all filter/grace/recovery state.
    pub fn disarm(&mut self) {
        self.profile = None;
        self.reset_runtime_state();
        self.phase = SoftwareFanLoopPhase::Idle;
    }

    /// Resets transient EMA, hysteresis, grace, and recovery state (e.g. on power-mode
    /// transition or sleep/resume) while preserving the configured profile if armed.
    pub fn reset_runtime_state(&mut self) {
        self.cpu_filter.reset();
        self.gpu_filter.reset();
        self.follower.reset();
        self.last_valid_cpu_temp_c = None;
        self.last_valid_cpu_temp_ms = 0;
        self.gpu_active_sensor_failure_since_ms = None;
        self.clear_grace_floors();
        self.relinquished_auto_confirmed = false;
        self.last_auto_restore_attempt_ms = 0;
        if self.is_active() {
            self.phase = SoftwareFanLoopPhase::Running;
        } else {
            self.phase = SoftwareFanLoopPhase::Idle;
        }
    }

    /// Records the outcome of a `RelinquishToAuto` handoff so failed restores retry
    /// with bounded backoff instead of spamming EC/WMI writes every tick.
    pub fn record_auto_restore_outcome(&mut self, restored: bool, now_ms: i64) {
        self.relinquished_auto_confirmed = restored;
        self.last_auto_restore_attempt_ms = now_ms;
    }

    /// Evaluates one telemetry sample through the full C#-parity EMA + grace + recovery
    /// + coupled curve follower pipeline.
    pub fn evaluate_tick(
        &mut self,
        snapshot: &TelemetrySnapshot,
        now_ms: i64,
        nvidia_display_in_d0: Option<bool>,
        factory_table: Option<&FactoryFanTable>,
        actuator: SoftwareFanActuatorMode,
    ) -> SoftwareFanTickDecision {
        if self
            .profile
            .as_ref()
            .is_none_or(|p| p.software_cooling_points.is_empty())
        {
            self.phase = SoftwareFanLoopPhase::Idle;
            return SoftwareFanTickDecision::NoAction;
        }

        // 1. CPU temperature resolution with bounded 3 s grace window.
        let raw_cpu_temp = (snapshot.cpu.temp_celsius.freshness == TelemetryFreshness::Fresh)
            .then_some(snapshot.cpu.temp_celsius.value)
            .flatten()
            .filter(|&t| t > 0 && t <= 125);
        let (software_cpu_temp, used_cpu_grace) = match raw_cpu_temp {
            Some(temp) => {
                self.last_valid_cpu_temp_c = Some(temp);
                self.last_valid_cpu_temp_ms = now_ms;
                (temp, false)
            }
            None => {
                if let Some(last_temp) = self.last_valid_cpu_temp_c
                    && self.last_valid_cpu_temp_ms > 0
                    && now_ms.saturating_sub(self.last_valid_cpu_temp_ms)
                        <= SoftwareCpuTempFilter::CPU_GRACE_WINDOW_MS as i64
                {
                    (last_temp, true)
                } else {
                    return self.relinquish("CPU temperature telemetry unavailable past grace window.", now_ms);
                }
            }
        };

        // 2. GPU thermal policy resolution + bounded 5 s active-sensor-failure grace.
        let raw_gpu_temp = (snapshot.gpu.temp_celsius.freshness == TelemetryFreshness::Fresh)
            .then_some(snapshot.gpu.temp_celsius.value)
            .flatten()
            .filter(|&t| t > 0 && t <= 125);
        let gpu_policy_before_grace = SoftwareGpuThermalPolicyResolver::resolve(
            raw_gpu_temp,
            nvidia_display_in_d0,
            snapshot.gpu.supply,
        );
        let gpu_policy = match gpu_policy_before_grace {
            SoftwareGpuThermalPolicy::ActiveSensorFailed => {
                let since = *self
                    .gpu_active_sensor_failure_since_ms
                    .get_or_insert(now_ms);
                if now_ms.saturating_sub(since)
                    <= SoftwareCpuTempFilter::SENSOR_GRACE_WINDOW_MS as i64
                {
                    SoftwareGpuThermalPolicy::FallbackToCpuTemperature
                } else {
                    return self.relinquish(
                        "Active dGPU temperature sensor failed past grace window.",
                        now_ms,
                    );
                }
            }
            other => {
                self.gpu_active_sensor_failure_since_ms = None;
                other
            }
        };

        // 3. Recovery reclaim gate: require 3 consecutive clean samples before reclaiming
        //    control after a grace-expiry relinquishment.
        if let SoftwareFanLoopPhase::RelinquishedAwaitingRecovery { valid_samples } = self.phase {
            if used_cpu_grace
                || gpu_policy_before_grace == SoftwareGpuThermalPolicy::ActiveSensorFailed
            {
                self.phase = SoftwareFanLoopPhase::RelinquishedAwaitingRecovery { valid_samples: 0 };
                return self.maybe_retry_auto_restore(
                    "Telemetry still degraded while awaiting recovery.",
                    now_ms,
                );
            }
            let next_valid = valid_samples.saturating_add(1);
            if next_valid < SOFTWARE_RECOVERY_REQUIRED_SAMPLES {
                self.phase = SoftwareFanLoopPhase::RelinquishedAwaitingRecovery {
                    valid_samples: next_valid,
                };
                return SoftwareFanTickDecision::NoAction;
            }
            // Reclaimed! Clear grace floors and reset follower/filters cleanly before applying.
            self.clear_grace_floors();
            self.cpu_filter.reset();
            self.gpu_filter.reset();
            self.follower.reset();
            self.relinquished_auto_confirmed = false;
            self.phase = SoftwareFanLoopPhase::Running;
        }

        // 4. Filter GPU temperature (2.0 s EMA, 85°C immediate upward override).
        let filtered_gpu_temp = if gpu_policy == SoftwareGpuThermalPolicy::UseMeasuredTemperature {
            self.gpu_filter.update(raw_gpu_temp, now_ms, false)
        } else {
            if self.gpu_active_sensor_failure_since_ms.is_none() {
                self.gpu_filter.reset();
            }
            0
        };

        // 5. Filter CPU temperature (two-zone power-aware asymmetric EMA, immediate raw
        //    tracking at min(95°C, effective_limit - 5) or active thermal status, freeze-falling
        //    and filtered floor hold during CPU grace).
        self.cpu_filter.set_response_mode(self.response_mode);
        let hints = SoftwareCpuThermalHints {
            active_thermal_status: has_active_thermal_status(snapshot.cpu.throttle_reasons.value),
            effective_thermal_limit_c: snapshot
                .cpu
                .effective_thermal_limit_celsius
                .value
                .filter(|&v| v > 0),
        };
        let smoothed_cpu = self.cpu_filter.update(
            Some(software_cpu_temp),
            snapshot.cpu.package_power_watts.value,
            now_ms,
            hints,
            used_cpu_grace,
        );
        let filtered_cpu_temp = self.hold_filtered_cpu_during_grace(smoothed_cpu, used_cpu_grace);

        let preserve_cooling_demand =
            used_cpu_grace || self.gpu_active_sensor_failure_since_ms.is_some();
        self.phase = if preserve_cooling_demand {
            SoftwareFanLoopPhase::GraceHold
        } else {
            SoftwareFanLoopPhase::Running
        };

        // 6. Evaluate coupled curve follower and apply grace cooling-demand floor.
        match actuator {
            SoftwareFanActuatorMode::AbsoluteRpm {
                min_cpu_rpm,
                max_cpu_rpm,
                min_gpu_rpm,
                max_gpu_rpm,
            } => {
                let profile = self
                    .profile
                    .as_ref()
                    .expect("profile checked non-empty at entry");
                let (raw_cpu, raw_gpu, stage) = self.follower.evaluate_absolute_rpm_profile(
                    filtered_cpu_temp,
                    filtered_gpu_temp,
                    profile,
                    min_cpu_rpm,
                    max_cpu_rpm,
                    min_gpu_rpm,
                    max_gpu_rpm,
                    gpu_policy,
                );
                let (cpu_rpm, gpu_rpm) =
                    self.apply_grace_demand_floor(raw_cpu, raw_gpu, preserve_cooling_demand);
                SoftwareFanTickDecision::ApplyAbsoluteRpm {
                    cpu_rpm: cpu_rpm.max(0),
                    gpu_rpm: gpu_rpm.max(0),
                    stage,
                    in_grace: preserve_cooling_demand,
                    filtered_cpu_c: filtered_cpu_temp,
                    filtered_gpu_c: filtered_gpu_temp,
                }
            }
            SoftwareFanActuatorMode::Percent {
                absolute_of_max_rpm,
            } => {
                let profile = self
                    .profile
                    .as_ref()
                    .expect("profile checked non-empty at entry");
                let has_rom_curve = profile.rom_curve.is_some();
                let (raw_cpu, raw_gpu, stage) = self.follower.evaluate_profile(
                    filtered_cpu_temp,
                    filtered_gpu_temp,
                    profile,
                    factory_table,
                    absolute_of_max_rpm,
                    gpu_policy,
                );
                let (cpu_pct, gpu_pct) =
                    self.apply_grace_demand_floor(raw_cpu, raw_gpu, preserve_cooling_demand);
                let (cpu_percent, gpu_percent) = if has_rom_curve {
                    (
                        ((cpu_pct.clamp(0, 100) / 10) * 10) as u8,
                        ((gpu_pct.clamp(0, 100) / 10) * 10) as u8,
                    )
                } else {
                    (cpu_pct.clamp(0, 100) as u8, gpu_pct.clamp(0, 100) as u8)
                };
                SoftwareFanTickDecision::ApplyPercent {
                    cpu_percent,
                    gpu_percent,
                    stage,
                    absolute_of_max_rpm,
                    in_grace: preserve_cooling_demand,
                    filtered_cpu_c: filtered_cpu_temp,
                    filtered_gpu_c: filtered_gpu_temp,
                }
            }
        }
    }

    fn relinquish(&mut self, reason: &'static str, now_ms: i64) -> SoftwareFanTickDecision {
        let already_relinquished = matches!(
            self.phase,
            SoftwareFanLoopPhase::RelinquishedAwaitingRecovery { .. }
        );
        self.cpu_filter.reset();
        self.gpu_filter.reset();
        self.follower.reset();
        self.clear_grace_floors();
        self.phase = SoftwareFanLoopPhase::RelinquishedAwaitingRecovery { valid_samples: 0 };
        if !already_relinquished {
            self.relinquished_auto_confirmed = false;
            return SoftwareFanTickDecision::RelinquishToAuto { reason };
        }
        self.maybe_retry_auto_restore(reason, now_ms)
    }

    fn maybe_retry_auto_restore(
        &self,
        reason: &'static str,
        now_ms: i64,
    ) -> SoftwareFanTickDecision {
        if self.relinquished_auto_confirmed {
            return SoftwareFanTickDecision::NoAction;
        }
        if self.last_auto_restore_attempt_ms == 0
            || now_ms.saturating_sub(self.last_auto_restore_attempt_ms)
                >= SOFTWARE_AUTO_RESTORE_RETRY_BACKOFF_MS
        {
            SoftwareFanTickDecision::RelinquishToAuto { reason }
        } else {
            SoftwareFanTickDecision::NoAction
        }
    }

    fn hold_filtered_cpu_during_grace(&mut self, filtered_cpu_c: i32, used_cpu_grace: bool) -> i32 {
        if !used_cpu_grace {
            self.grace_floor_filtered_cpu_c = Some(filtered_cpu_c);
            return filtered_cpu_c;
        }
        let floor = self.grace_floor_filtered_cpu_c.unwrap_or(filtered_cpu_c);
        filtered_cpu_c.max(floor)
    }

    fn apply_grace_demand_floor(
        &mut self,
        cpu: i32,
        gpu: i32,
        preserve_cooling_demand: bool,
    ) -> (i32, i32) {
        if !preserve_cooling_demand {
            self.grace_floor_cpu_demand = Some(cpu);
            self.grace_floor_gpu_demand = Some(gpu);
            return (cpu, gpu);
        }
        let floor_cpu = self.grace_floor_cpu_demand.unwrap_or(cpu);
        let floor_gpu = self.grace_floor_gpu_demand.unwrap_or(gpu);
        (cpu.max(floor_cpu), gpu.max(floor_gpu))
    }

    fn clear_grace_floors(&mut self) {
        self.grace_floor_filtered_cpu_c = None;
        self.grace_floor_cpu_demand = None;
        self.grace_floor_gpu_demand = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fans::types::SoftwareCoolingPoint;
    use preysense_contracts::{GpuSensorSupply, TelemetrySample};

    fn sample_profile() -> FanCurveProfile {
        FanCurveProfile {
            hysteresis_celsius: 3,
            software_cooling_points: vec![
                SoftwareCoolingPoint {
                    cpu_temp_c: 40,
                    gpu_temp_c: 40,
                    cooling_percent: 0,
                    gpu_cooling_percent: None,
                    cpu_target_rpm: Some(0),
                    gpu_target_rpm: Some(0),
                },
                SoftwareCoolingPoint {
                    cpu_temp_c: 60,
                    gpu_temp_c: 60,
                    cooling_percent: 50,
                    gpu_cooling_percent: None,
                    cpu_target_rpm: Some(2500),
                    gpu_target_rpm: Some(2500),
                },
                SoftwareCoolingPoint {
                    cpu_temp_c: 80,
                    gpu_temp_c: 80,
                    cooling_percent: 100,
                    gpu_cooling_percent: None,
                    cpu_target_rpm: Some(5000),
                    gpu_target_rpm: Some(5000),
                },
            ],
            ..FanCurveProfile::generic_default()
        }
    }

    fn snap(
        cpu_temp: Option<i32>,
        cpu_watts: Option<f32>,
        throttle: Option<u64>,
        gpu_temp: Option<i32>,
        gpu_supply: GpuSensorSupply,
    ) -> TelemetrySnapshot {
        let mut s = TelemetrySnapshot::default();
        s.cpu.temp_celsius = cpu_temp
            .map(|v| TelemetrySample::fresh(v, 1))
            .unwrap_or_else(|| TelemetrySample::unavailable(1));
        s.cpu.package_power_watts = cpu_watts
            .map(|v| TelemetrySample::fresh(v, 1))
            .unwrap_or_else(|| TelemetrySample::unavailable(1));
        s.cpu.throttle_reasons = throttle
            .map(|v| TelemetrySample::fresh(v, 1))
            .unwrap_or_else(|| TelemetrySample::unavailable(1));
        s.gpu.temp_celsius = gpu_temp
            .map(|v| TelemetrySample::fresh(v, 1))
            .unwrap_or_else(|| TelemetrySample::unavailable(1));
        s.gpu.supply = gpu_supply;
        s
    }

    #[test]
    fn active_thermal_status_ignores_external_prochot_and_matches_internal_and_critical() {
        assert!(!has_active_thermal_status(None));
        assert!(!has_active_thermal_status(Some(0)));
        assert!(!has_active_thermal_status(Some(1 << 2))); // external PROCHOT excluded
        assert!(has_active_thermal_status(Some(1 << 0))); // internal thermal bit
        assert!(has_active_thermal_status(Some(1 << 4))); // critical bit
    }

    #[test]
    fn cpu_power_aware_ema_smooths_idle_spikes_but_reacts_immediately_under_thermal_status() {
        let mut loop_ctl = SoftwareFanLoop::new();
        loop_ctl.configure(Some(sample_profile()), SoftwareFanResponseMode::Balanced);
        let actuator = SoftwareFanActuatorMode::AbsoluteRpm {
            min_cpu_rpm: 0,
            max_cpu_rpm: 5000,
            min_gpu_rpm: 0,
            max_gpu_rpm: 5000,
        };

        // Initial baseline at 45°C, quiet 10 W.
        let d0 = loop_ctl.evaluate_tick(
            &snap(Some(45), Some(10.0), Some(0), None, GpuSensorSupply::ConfirmedAsleep),
            1000,
            Some(false),
            None,
            actuator,
        );
        let SoftwareFanTickDecision::ApplyAbsoluteRpm { filtered_cpu_c: c0, .. } = d0 else {
            panic!("expected ApplyAbsoluteRpm, got {d0:?}");
        };
        assert_eq!(c0, 45);

        // 1 s later, brief 75°C spike at low 12 W -> quiet tau (5.5s) smooths strongly!
        let d1 = loop_ctl.evaluate_tick(
            &snap(Some(75), Some(12.0), Some(0), None, GpuSensorSupply::ConfirmedAsleep),
            2000,
            Some(false),
            None,
            actuator,
        );
        let SoftwareFanTickDecision::ApplyAbsoluteRpm { filtered_cpu_c: c1, .. } = d1 else {
            panic!("expected ApplyAbsoluteRpm");
        };
        assert!(c1 < 55, "quiet 12 W spike should be smoothed, got {c1}°C");

        // 1 s later, active internal thermal throttle bit set -> immediate raw tracking!
        let d2 = loop_ctl.evaluate_tick(
            &snap(Some(88), Some(12.0), Some(1 << 0), None, GpuSensorSupply::ConfirmedAsleep),
            3000,
            Some(false),
            None,
            actuator,
        );
        let SoftwareFanTickDecision::ApplyAbsoluteRpm { filtered_cpu_c: c2, .. } = d2 else {
            panic!("expected ApplyAbsoluteRpm");
        };
        assert_eq!(c2, 88);
    }

    #[test]
    fn stale_cpu_temperature_counts_as_missing_and_relinquishes_after_grace() {
        let mut loop_ctl = SoftwareFanLoop::new();
        loop_ctl.configure(Some(sample_profile()), SoftwareFanResponseMode::Balanced);
        let actuator = SoftwareFanActuatorMode::AbsoluteRpm {
            min_cpu_rpm: 0,
            max_cpu_rpm: 5000,
            min_gpu_rpm: 0,
            max_gpu_rpm: 5000,
        };
        let fresh = snap(Some(60), Some(30.0), None, None, GpuSensorSupply::ConfirmedAsleep);
        assert!(matches!(
            loop_ctl.evaluate_tick(&fresh, 1000, Some(false), None, actuator),
            SoftwareFanTickDecision::ApplyAbsoluteRpm { in_grace: false, .. }
        ));

        let mut stale = fresh.clone();
        stale.cpu.temp_celsius = TelemetrySample::stale(60, 1);
        assert!(matches!(
            loop_ctl.evaluate_tick(&stale, 3000, Some(false), None, actuator),
            SoftwareFanTickDecision::ApplyAbsoluteRpm { in_grace: true, .. }
        ));
        assert!(matches!(
            loop_ctl.evaluate_tick(&stale, 5000, Some(false), None, actuator),
            SoftwareFanTickDecision::RelinquishToAuto { .. }
        ));
    }

    #[test]
    fn cpu_grace_preserves_floor_then_relinquishes_and_requires_three_clean_samples() {
        let mut loop_ctl = SoftwareFanLoop::new();
        loop_ctl.configure(Some(sample_profile()), SoftwareFanResponseMode::Balanced);
        let actuator = SoftwareFanActuatorMode::AbsoluteRpm {
            min_cpu_rpm: 0,
            max_cpu_rpm: 5000,
            min_gpu_rpm: 0,
            max_gpu_rpm: 5000,
        };

        // Valid sample at 60°C -> 2500 RPM.
        let d0 = loop_ctl.evaluate_tick(
            &snap(Some(60), Some(30.0), None, None, GpuSensorSupply::ConfirmedAsleep),
            1000,
            Some(false),
            None,
            actuator,
        );
        assert!(matches!(
            d0,
            SoftwareFanTickDecision::ApplyAbsoluteRpm { cpu_rpm: 2500, in_grace: false, .. }
        ));

        // 2 s later: CPU temp missing -> inside 3 s grace window, holds floor (2500 RPM).
        let d1 = loop_ctl.evaluate_tick(
            &snap(None, None, None, None, GpuSensorSupply::ConfirmedAsleep),
            3000,
            Some(false),
            None,
            actuator,
        );
        assert!(matches!(
            d1,
            SoftwareFanTickDecision::ApplyAbsoluteRpm { cpu_rpm: 2500, in_grace: true, .. }
        ));
        assert_eq!(loop_ctl.phase(), SoftwareFanLoopPhase::GraceHold);

        // 4 s after last valid sample -> grace expired -> relinquish to Auto.
        let d2 = loop_ctl.evaluate_tick(
            &snap(None, None, None, None, GpuSensorSupply::ConfirmedAsleep),
            5000,
            Some(false),
            None,
            actuator,
        );
        assert!(matches!(d2, SoftwareFanTickDecision::RelinquishToAuto { .. }));
        loop_ctl.record_auto_restore_outcome(true, 5000);

        // Recovery requires 3 consecutive clean samples before reclaiming control.
        let r1 = loop_ctl.evaluate_tick(
            &snap(Some(60), Some(30.0), None, None, GpuSensorSupply::ConfirmedAsleep),
            6000,
            Some(false),
            None,
            actuator,
        );
        assert_eq!(r1, SoftwareFanTickDecision::NoAction);
        let r2 = loop_ctl.evaluate_tick(
            &snap(Some(60), Some(30.0), None, None, GpuSensorSupply::ConfirmedAsleep),
            7000,
            Some(false),
            None,
            actuator,
        );
        assert_eq!(r2, SoftwareFanTickDecision::NoAction);
        let r3 = loop_ctl.evaluate_tick(
            &snap(Some(60), Some(30.0), None, None, GpuSensorSupply::ConfirmedAsleep),
            8000,
            Some(false),
            None,
            actuator,
        );
        assert!(matches!(
            r3,
            SoftwareFanTickDecision::ApplyAbsoluteRpm { cpu_rpm: 2500, in_grace: false, .. }
        ));
        assert_eq!(loop_ctl.phase(), SoftwareFanLoopPhase::Running);
    }

    #[test]
    fn gpu_active_sensor_failure_uses_5s_grace_then_relinquishes() {
        let mut loop_ctl = SoftwareFanLoop::new();
        loop_ctl.configure(Some(sample_profile()), SoftwareFanResponseMode::Balanced);
        let actuator = SoftwareFanActuatorMode::AbsoluteRpm {
            min_cpu_rpm: 0,
            max_cpu_rpm: 5000,
            min_gpu_rpm: 0,
            max_gpu_rpm: 5000,
        };

        // Awake dGPU with missing sensor reading -> ActiveSensorFailed -> 5 s grace fallback to CPU.
        let d0 = loop_ctl.evaluate_tick(
            &snap(Some(60), Some(30.0), None, None, GpuSensorSupply::Unavailable),
            1000,
            Some(true),
            None,
            actuator,
        );
        assert!(matches!(
            d0,
            SoftwareFanTickDecision::ApplyAbsoluteRpm { cpu_rpm: 2500, in_grace: true, .. }
        ));

        // 5.5 s later -> past 5 s sensor grace -> relinquish to Auto.
        let d1 = loop_ctl.evaluate_tick(
            &snap(Some(60), Some(30.0), None, None, GpuSensorSupply::Unavailable),
            6500,
            Some(true),
            None,
            actuator,
        );
        assert!(matches!(d1, SoftwareFanTickDecision::RelinquishToAuto { .. }));
    }
}
