//! Software-only CPU/GPU thermal demand smoothing (universal 18 -> 35 W rising-tau
//! breakpoints, immediate raw override zone, freeze-falling grace windows),
//! `SoftwareGpuThermalPolicyResolver`, and `FanCurveFollower` (0 RPM allowed
//! everywhere, coupled stages, non-zero-anchored linear Software curves).

use preysense_contracts::GpuSensorSupply;

use crate::fans::types::{
    DISABLED_TRIP_CELSIUS, FactoryFanTable, FanBoostReference, FanCurveProfile, FanStage,
    SoftwareCoolingPoint, round_away_from_zero,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SoftwareFanResponseMode {
    Fast = 0,
    #[default]
    Balanced = 1,
    Smooth = 2,
}

/// Optional live package thermal hints for Software demand smoothing only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SoftwareCpuThermalHints {
    pub active_thermal_status: bool,
    pub effective_thermal_limit_c: Option<i32>,
}

/// Resolves immediate upward raw tracking ceiling (`min(default, limit - 5)`).
pub const fn resolve_immediate_raw_temp_c(
    effective_thermal_limit_c: Option<i32>,
    default_ceiling_c: i32,
) -> i32 {
    if let Some(limit) = effective_thermal_limit_c
        && limit >= 50
        && limit <= 125
    {
        let lowered = limit - 5;
        if lowered < default_ceiling_c {
            return lowered;
        }
    }
    default_ceiling_c
}

/// Two-zone asymmetric EMA CPU thermal-demand filter (`SoftwareCpuTempFilter.cs`).
/// Normal demand interpolates rising tau across universal 18 W -> 35 W RAPL breakpoints;
/// immediate zone tracks upward raw temperatures instantaneously while decaying with 4.5 s tau.
#[derive(Debug, Clone)]
pub struct SoftwareCpuTempFilter {
    default_immediate_raw_temp_c: i32,
    response_mode: SoftwareFanResponseMode,
    smoothed_temp_c: Option<f64>,
    last_timestamp_ms: i64,
}

impl Default for SoftwareCpuTempFilter {
    fn default() -> Self {
        Self::new(
            Self::DEFAULT_IMMEDIATE_RAW_TEMP_C,
            SoftwareFanResponseMode::Balanced,
        )
    }
}

impl SoftwareCpuTempFilter {
    pub const DEFAULT_TIME_CONSTANT_SECONDS: f64 = 3.5;
    pub const DEFAULT_IMMEDIATE_RAW_TEMP_C: i32 = 95;
    pub const RISING_QUIET_TAU_SECONDS: f64 = 5.5;
    pub const RISING_LOADED_TAU_SECONDS: f64 = 2.0;
    pub const FALLING_TAU_SECONDS: f64 = 4.5;
    /// Universal Software rising-tau quiet RAPL breakpoint (W).
    pub const QUIET_PACKAGE_POWER_WATTS: f32 = 18.0;
    /// Universal Software rising-tau loaded RAPL breakpoint (W).
    pub const LOADED_PACKAGE_POWER_WATTS: f32 = 35.0;
    /// Recommended CPU telemetry drop grace window (ms) before falling decay resumes.
    pub const CPU_GRACE_WINDOW_MS: u64 = 3000;
    /// Recommended GPU / sensor grace window (ms).
    pub const SENSOR_GRACE_WINDOW_MS: u64 = 5000;

    pub fn new(safety_override_temp_c: i32, response_mode: SoftwareFanResponseMode) -> Self {
        Self {
            default_immediate_raw_temp_c: if safety_override_temp_c > 0 {
                safety_override_temp_c
            } else {
                Self::DEFAULT_IMMEDIATE_RAW_TEMP_C
            },
            response_mode,
            smoothed_temp_c: None,
            last_timestamp_ms: 0,
        }
    }

    pub const fn response_taus(mode: SoftwareFanResponseMode) -> (f64, f64, f64, f64) {
        match mode {
            SoftwareFanResponseMode::Fast => (3.0, 1.75, 2.0, Self::FALLING_TAU_SECONDS),
            SoftwareFanResponseMode::Smooth => (8.0, 5.0, 5.0, Self::FALLING_TAU_SECONDS),
            SoftwareFanResponseMode::Balanced => (
                Self::RISING_QUIET_TAU_SECONDS,
                Self::RISING_LOADED_TAU_SECONDS,
                Self::DEFAULT_TIME_CONSTANT_SECONDS,
                Self::FALLING_TAU_SECONDS,
            ),
        }
    }

    pub const fn smoothed_temp_c(&self) -> Option<f64> {
        self.smoothed_temp_c
    }

    pub fn reset(&mut self) {
        self.smoothed_temp_c = None;
        self.last_timestamp_ms = 0;
    }

    pub fn set_response_mode(&mut self, mode: SoftwareFanResponseMode) {
        self.response_mode = mode;
    }

    pub fn update(
        &mut self,
        raw_cpu_temp_c: Option<i32>,
        package_power_watts: Option<f32>,
        now_ms: i64,
        hints: SoftwareCpuThermalHints,
        freeze_falling: bool,
    ) -> i32 {
        let Some(raw) = raw_cpu_temp_c.filter(|&t| t > 0 && t <= 125) else {
            return self.smoothed_temp_c.map_or(0, |v| v.round() as i32);
        };

        let immediate_temp = resolve_immediate_raw_temp_c(
            hints.effective_thermal_limit_c,
            self.default_immediate_raw_temp_c,
        );
        let immediate_zone = hints.active_thermal_status || raw >= immediate_temp;

        let Some(prev) = self.smoothed_temp_c.filter(|_| self.last_timestamp_ms > 0) else {
            self.smoothed_temp_c = Some(raw as f64);
            self.last_timestamp_ms = now_ms;
            return raw;
        };

        if now_ms <= self.last_timestamp_ms {
            if immediate_zone && (raw as f64) > prev {
                self.smoothed_temp_c = Some(raw as f64);
            }
            return self.smoothed_temp_c.unwrap_or(prev).round() as i32;
        }

        let rising = (raw as f64) > prev;
        if immediate_zone && rising {
            self.smoothed_temp_c = Some(raw as f64);
            self.last_timestamp_ms = now_ms;
            return raw;
        }

        if freeze_falling && !rising {
            self.last_timestamp_ms = now_ms;
            return prev.round() as i32;
        }

        let dt_sec = ((now_ms - self.last_timestamp_ms) as f64 / 1000.0).clamp(0.0, 30.0);
        let (quiet_tau, loaded_tau, fallback_tau, fall_tau) =
            Self::response_taus(self.response_mode);
        let tau = if rising {
            resolve_rising_tau(package_power_watts, quiet_tau, loaded_tau, fallback_tau)
        } else {
            fall_tau
        };
        let alpha = 1.0 - (-dt_sec / tau).exp();
        let next = prev + alpha * (raw as f64 - prev);
        self.smoothed_temp_c = Some(next);
        self.last_timestamp_ms = now_ms;
        next.round() as i32
    }
}

fn resolve_rising_tau(
    package_power_watts: Option<f32>,
    quiet_tau: f64,
    loaded_tau: f64,
    fallback_tau: f64,
) -> f64 {
    if let Some(power) = package_power_watts
        && power.is_finite()
        && power > 0.0
    {
        let t = ((power - SoftwareCpuTempFilter::QUIET_PACKAGE_POWER_WATTS)
            / (SoftwareCpuTempFilter::LOADED_PACKAGE_POWER_WATTS
                - SoftwareCpuTempFilter::QUIET_PACKAGE_POWER_WATTS))
            .clamp(0.0, 1.0) as f64;
        quiet_tau + (loaded_tau - quiet_tau) * t
    } else {
        fallback_tau
    }
}

/// Software-only GPU temperature filter (`SoftwareGpuTempFilter.cs`).
#[derive(Debug, Clone)]
pub struct SoftwareGpuTempFilter {
    time_constant_seconds: f64,
    immediate_raw_temp_c: i32,
    smoothed_temp_c: Option<f64>,
    last_timestamp_ms: i64,
}

impl Default for SoftwareGpuTempFilter {
    fn default() -> Self {
        Self::new(
            Self::TIME_CONSTANT_SECONDS,
            Self::DEFAULT_IMMEDIATE_RAW_TEMP_C,
        )
    }
}

impl SoftwareGpuTempFilter {
    pub const TIME_CONSTANT_SECONDS: f64 = 2.0;
    pub const DEFAULT_IMMEDIATE_RAW_TEMP_C: i32 = 85;

    pub fn new(time_constant_seconds: f64, immediate_raw_temp_c: i32) -> Self {
        Self {
            time_constant_seconds: if time_constant_seconds > 0.0 {
                time_constant_seconds
            } else {
                Self::TIME_CONSTANT_SECONDS
            },
            immediate_raw_temp_c: if immediate_raw_temp_c > 0 {
                immediate_raw_temp_c
            } else {
                Self::DEFAULT_IMMEDIATE_RAW_TEMP_C
            },
            smoothed_temp_c: None,
            last_timestamp_ms: 0,
        }
    }

    pub fn reset(&mut self) {
        self.smoothed_temp_c = None;
        self.last_timestamp_ms = 0;
    }

    pub fn update(
        &mut self,
        raw_gpu_temp_c: Option<i32>,
        now_ms: i64,
        freeze_falling: bool,
    ) -> i32 {
        let Some(raw) = raw_gpu_temp_c.filter(|&t| t > 0 && t <= 125) else {
            return self.smoothed_temp_c.map_or(0, |v| v.round() as i32);
        };
        let immediate_zone = raw >= self.immediate_raw_temp_c;
        let Some(prev) = self.smoothed_temp_c.filter(|_| self.last_timestamp_ms > 0) else {
            self.smoothed_temp_c = Some(raw as f64);
            self.last_timestamp_ms = now_ms;
            return raw;
        };
        if now_ms <= self.last_timestamp_ms {
            if immediate_zone && (raw as f64) > prev {
                self.smoothed_temp_c = Some(raw as f64);
            }
            return self.smoothed_temp_c.unwrap_or(prev).round() as i32;
        }
        let rising = (raw as f64) > prev;
        if immediate_zone && rising {
            self.smoothed_temp_c = Some(raw as f64);
            self.last_timestamp_ms = now_ms;
            return raw;
        }
        if freeze_falling && !rising {
            self.last_timestamp_ms = now_ms;
            return prev.round() as i32;
        }
        let dt_sec = ((now_ms - self.last_timestamp_ms) as f64 / 1000.0).clamp(0.0, 30.0);
        let alpha = 1.0 - (-dt_sec / self.time_constant_seconds).exp();
        let next = prev + alpha * (raw as f64 - prev);
        self.smoothed_temp_c = Some(next);
        self.last_timestamp_ms = now_ms;
        next.round() as i32
    }
}

/// How Software fan control handles the GPU temperature channel (`SoftwareGpuThermalPolicy.cs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoftwareGpuThermalPolicy {
    UseMeasuredTemperature,
    ExcludeAsleep,
    FallbackToCpuTemperature,
    ActiveSensorFailed,
}

#[derive(Debug, Default)]
pub struct SoftwareGpuThermalPolicyResolver;

impl SoftwareGpuThermalPolicyResolver {
    pub fn resolve(
        gpu_temp_c: Option<i32>,
        nvidia_display_in_d0: Option<bool>,
        sensor_supply: GpuSensorSupply,
    ) -> SoftwareGpuThermalPolicy {
        if sensor_supply == GpuSensorSupply::ConfirmedAsleep || nvidia_display_in_d0 == Some(false)
        {
            return SoftwareGpuThermalPolicy::ExcludeAsleep;
        }
        if sensor_supply == GpuSensorSupply::IdleSuppressed {
            return SoftwareGpuThermalPolicy::ExcludeAsleep;
        }
        if gpu_temp_c.is_some_and(|t| t > 0 && t <= 125) {
            return SoftwareGpuThermalPolicy::UseMeasuredTemperature;
        }
        if sensor_supply == GpuSensorSupply::Unavailable {
            return SoftwareGpuThermalPolicy::ActiveSensorFailed;
        }
        SoftwareGpuThermalPolicy::FallbackToCpuTemperature
    }
}

/// Coupled fan curve evaluator supporting stepped legacy stages, absolute RPM
/// linear Software curves, factory-headroom RPM-first linear interpolation,
/// cooling hysteresis, and decrease delay (`FanCurveFollower.cs`).
#[derive(Debug, Default)]
pub struct FanCurveFollower {
    cpu_stage: usize,
    gpu_stage: usize,
    cpu_effective_temp: Option<i32>,
    gpu_effective_temp: Option<i32>,
    cpu_last_applied: Option<i32>,
    gpu_last_applied: Option<i32>,
    cpu_decrease_pending_ms: Option<i64>,
    gpu_decrease_pending_ms: Option<i64>,
}

impl FanCurveFollower {
    pub const COOLING_HYSTERESIS_CELSIUS: i32 = 3;

    pub fn new() -> Self {
        Self::default()
    }

    pub const fn cpu_stage(&self) -> usize {
        self.cpu_stage
    }

    pub const fn gpu_stage(&self) -> usize {
        self.gpu_stage
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Evaluates discrete stepped stages (legacy migrated curves).
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_stepped(
        &mut self,
        cpu_temp: i32,
        gpu_temp: i32,
        stages: &[FanStage],
        delay_seconds: i32,
        now_ms: i64,
        hysteresis_celsius: i32,
        gpu_policy: SoftwareGpuThermalPolicy,
    ) -> (i32, i32, usize) {
        if stages.is_empty() {
            return (0, 0, 0);
        }
        let hyst = hysteresis_celsius.clamp(0, FanCurveProfile::MAX_HYSTERESIS_CELSIUS);
        let actual_cpu = cpu_temp.clamp(0, 125);
        let (exclude_gpu, actual_gpu) = resolve_gpu_channel(actual_cpu, gpu_temp, gpu_policy);
        self.cpu_stage = follow_stage(actual_cpu, stages, false, self.cpu_stage, hyst);
        if exclude_gpu {
            self.gpu_stage = self.cpu_stage;
            self.gpu_effective_temp = None;
            let cpu = apply_decrease_delay(
                stages[self.cpu_stage].cpu_boost_percent,
                0,
                100,
                delay_seconds,
                now_ms,
                &mut self.cpu_last_applied,
                &mut self.cpu_decrease_pending_ms,
            );
            let gpu = apply_decrease_delay(
                stages[self.cpu_stage].gpu_boost_percent,
                0,
                100,
                delay_seconds,
                now_ms,
                &mut self.gpu_last_applied,
                &mut self.gpu_decrease_pending_ms,
            );
            return (cpu, gpu, self.cpu_stage);
        }
        self.gpu_stage = follow_stage(actual_gpu, stages, true, self.gpu_stage, hyst);
        let cpu = apply_decrease_delay(
            stages[self.cpu_stage].cpu_boost_percent,
            0,
            100,
            delay_seconds,
            now_ms,
            &mut self.cpu_last_applied,
            &mut self.cpu_decrease_pending_ms,
        );
        let gpu = apply_decrease_delay(
            stages[self.gpu_stage].gpu_boost_percent,
            0,
            100,
            delay_seconds,
            now_ms,
            &mut self.gpu_last_applied,
            &mut self.gpu_decrease_pending_ms,
        );
        (cpu, gpu, self.cpu_stage.max(self.gpu_stage))
    }

    /// Evaluates a Software Custom curve directly in absolute RPM (no 0..100 quantization).
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_absolute_rpm_profile(
        &mut self,
        cpu_temp: i32,
        gpu_temp: i32,
        profile: &FanCurveProfile,
        min_cpu_rpm: i32,
        max_cpu_rpm: i32,
        min_gpu_rpm: i32,
        max_gpu_rpm: i32,
        now_ms: i64,
        gpu_policy: SoftwareGpuThermalPolicy,
    ) -> (i32, i32, usize) {
        let safe_min_cpu = min_cpu_rpm.max(0);
        let safe_max_cpu = max_cpu_rpm.max(safe_min_cpu);
        let safe_min_gpu = min_gpu_rpm.max(0);
        let safe_max_gpu = max_gpu_rpm.max(safe_min_gpu);
        let shared = &profile.software_cooling_points;
        if shared.is_empty() {
            return (safe_min_cpu, safe_min_gpu, 0);
        }

        let hyst = profile
            .hysteresis_celsius
            .clamp(0, FanCurveProfile::MAX_HYSTERESIS_CELSIUS);
        let delay = profile
            .decrease_delay_seconds
            .clamp(0, FanCurveProfile::MAX_DECREASE_DELAY_SECONDS);
        let actual_cpu = cpu_temp.clamp(0, 125);
        let (exclude_gpu, actual_gpu) = resolve_gpu_channel(actual_cpu, gpu_temp, gpu_policy);
        let eff_cpu = update_effective_temp(actual_cpu, &mut self.cpu_effective_temp, hyst);

        let has_abs = shared[0].cpu_target_rpm.is_some();
        let (raw_cpu, raw_gpu, stage) = if !has_abs && has_separate_demand(shared) {
            let (pos, st) = if exclude_gpu {
                self.gpu_effective_temp = None;
                evaluate_cooling_position(shared, eff_cpu, false)
            } else {
                let eff_gpu = update_effective_temp(actual_gpu, &mut self.gpu_effective_temp, hyst);
                shared_cooling_position(shared, eff_cpu, eff_gpu)
            };
            let left = pos as usize;
            let right = (left + 1).min(shared.len() - 1);
            let frac = pos - left as f64;
            let cpu_demand = round_away_from_zero(
                shared[left].demand(false) as f64
                    + (shared[right].demand(false) - shared[left].demand(false)) as f64 * frac,
            );
            let gpu_demand = round_away_from_zero(
                shared[left].demand(true) as f64
                    + (shared[right].demand(true) - shared[left].demand(true)) as f64 * frac,
            );
            (
                round_away_from_zero(safe_max_cpu as f64 * cpu_demand as f64 / 100.0)
                    .clamp(safe_min_cpu, safe_max_cpu),
                round_away_from_zero(safe_max_gpu as f64 * gpu_demand as f64 / 100.0)
                    .clamp(safe_min_gpu, safe_max_gpu),
                st,
            )
        } else if exclude_gpu {
            self.gpu_effective_temp = None;
            if has_abs {
                let (pos, st) = evaluate_cooling_position(shared, eff_cpu, false);
                (
                    evaluate_shared_target_rpm(shared, pos, false, safe_max_cpu, safe_min_cpu),
                    evaluate_shared_target_rpm(shared, pos, true, safe_max_gpu, safe_min_gpu),
                    st,
                )
            } else {
                let (demand, st) = evaluate_cooling_demand(shared, eff_cpu, false);
                (
                    round_away_from_zero(safe_max_cpu as f64 * demand as f64 / 100.0)
                        .clamp(safe_min_cpu, safe_max_cpu),
                    round_away_from_zero(safe_max_gpu as f64 * demand as f64 / 100.0)
                        .clamp(safe_min_gpu, safe_max_gpu),
                    st,
                )
            }
        } else {
            let eff_gpu = update_effective_temp(actual_gpu, &mut self.gpu_effective_temp, hyst);
            if has_abs {
                let (pos, st) = shared_cooling_position(shared, eff_cpu, eff_gpu);
                (
                    evaluate_shared_target_rpm(shared, pos, false, safe_max_cpu, safe_min_cpu),
                    evaluate_shared_target_rpm(shared, pos, true, safe_max_gpu, safe_min_gpu),
                    st,
                )
            } else {
                let (cd, cp) = evaluate_cooling_demand(shared, eff_cpu, false);
                let (gd, gp) = evaluate_cooling_demand(shared, eff_gpu, true);
                let demand = cd.max(gd);
                let st = if cd == gd {
                    cp.max(gp)
                } else if cd > gd {
                    cp
                } else {
                    gp
                };
                (
                    round_away_from_zero(safe_max_cpu as f64 * demand as f64 / 100.0)
                        .clamp(safe_min_cpu, safe_max_cpu),
                    round_away_from_zero(safe_max_gpu as f64 * demand as f64 / 100.0)
                        .clamp(safe_min_gpu, safe_max_gpu),
                    st,
                )
            }
        };

        let cpu_rpm = apply_decrease_delay(
            raw_cpu,
            safe_min_cpu,
            safe_max_cpu,
            delay,
            now_ms,
            &mut self.cpu_last_applied,
            &mut self.cpu_decrease_pending_ms,
        );
        let gpu_rpm = apply_decrease_delay(
            raw_gpu,
            safe_min_gpu,
            safe_max_gpu,
            delay,
            now_ms,
            &mut self.gpu_last_applied,
            &mut self.gpu_decrease_pending_ms,
        );
        self.cpu_stage = stage;
        self.gpu_stage = stage;
        (cpu_rpm, gpu_rpm, stage)
    }

    /// Evaluates coordinated Software cooling percentage requests (`FanCurveFollower.EvaluateProfile`).
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_profile(
        &mut self,
        cpu_temp: i32,
        gpu_temp: i32,
        profile: &FanCurveProfile,
        factory_table: Option<&FactoryFanTable>,
        now_ms: i64,
        absolute_of_max_rpm: bool,
        gpu_policy: SoftwareGpuThermalPolicy,
    ) -> (i32, i32, usize) {
        let shared = &profile.software_cooling_points;
        if shared.is_empty() {
            return (0, 0, 0);
        }
        let hyst = profile
            .hysteresis_celsius
            .clamp(0, FanCurveProfile::MAX_HYSTERESIS_CELSIUS);
        let delay = profile
            .decrease_delay_seconds
            .clamp(0, FanCurveProfile::MAX_DECREASE_DELAY_SECONDS);
        let actual_cpu = cpu_temp.clamp(0, 125);
        let (exclude_gpu, actual_gpu) = resolve_gpu_channel(actual_cpu, gpu_temp, gpu_policy);
        let eff_cpu = update_effective_temp(actual_cpu, &mut self.cpu_effective_temp, hyst);

        let factory_boost =
            !absolute_of_max_rpm && factory_table.is_some_and(|t| t.layout.uses_factory_boost());
        if factory_boost || (shared[0].cpu_target_rpm.is_none() && has_separate_demand(shared)) {
            if exclude_gpu {
                self.gpu_effective_temp = None;
            }
            let (pos, stage) = if exclude_gpu {
                evaluate_cooling_position(shared, eff_cpu, false)
            } else {
                let eff_gpu = update_effective_temp(actual_gpu, &mut self.gpu_effective_temp, hyst);
                shared_cooling_position(shared, eff_cpu, eff_gpu)
            };
            let left = pos as usize;
            let right = (left + 1).min(shared.len() - 1);
            let frac = pos - left as f64;
            let eval_side = |gpu: bool| -> i32 {
                if factory_boost && let Some(table) = factory_table {
                    let temp = if gpu {
                        self.gpu_effective_temp.unwrap_or(eff_cpu)
                    } else {
                        eff_cpu
                    };
                    let target = factory_curve_target_at_pos(shared, table, pos, temp, gpu);
                    table.estimate_boost_percent_at_temp(temp, target, gpu)
                } else {
                    let d0 = shared[left].demand(gpu);
                    let d1 = shared[right].demand(gpu);
                    round_away_from_zero(d0 as f64 + (d1 - d0) as f64 * frac)
                }
            };
            self.cpu_stage = stage;
            self.gpu_stage = stage;
            return (
                apply_decrease_delay(
                    eval_side(false),
                    0,
                    100,
                    delay,
                    now_ms,
                    &mut self.cpu_last_applied,
                    &mut self.cpu_decrease_pending_ms,
                ),
                apply_decrease_delay(
                    eval_side(true),
                    0,
                    100,
                    delay,
                    now_ms,
                    &mut self.gpu_last_applied,
                    &mut self.gpu_decrease_pending_ms,
                ),
                stage,
            );
        }

        if absolute_of_max_rpm
            && let Some(table) = factory_table
            && shared[0].cpu_target_rpm.is_some()
        {
            let (pos, stage) = if exclude_gpu {
                self.gpu_effective_temp = None;
                evaluate_cooling_position(shared, eff_cpu, false)
            } else {
                let eff_gpu = update_effective_temp(actual_gpu, &mut self.gpu_effective_temp, hyst);
                shared_cooling_position(shared, eff_cpu, eff_gpu)
            };
            self.cpu_stage = stage;
            self.gpu_stage = stage;
            let cpu_req = table.estimate_absolute_boost_percent(
                evaluate_shared_target_rpm(shared, pos, false, table.max_rpm(false), 0),
                false,
            );
            let gpu_req = table.estimate_absolute_boost_percent(
                evaluate_shared_target_rpm(shared, pos, true, table.max_rpm(true), 0),
                true,
            );
            return (
                apply_decrease_delay(
                    cpu_req,
                    0,
                    100,
                    delay,
                    now_ms,
                    &mut self.cpu_last_applied,
                    &mut self.cpu_decrease_pending_ms,
                ),
                apply_decrease_delay(
                    gpu_req,
                    0,
                    100,
                    delay,
                    now_ms,
                    &mut self.gpu_last_applied,
                    &mut self.gpu_decrease_pending_ms,
                ),
                stage,
            );
        }

        let (cd, cp) = evaluate_cooling_demand(shared, eff_cpu, false);
        let (demand, stage) = if exclude_gpu {
            self.gpu_effective_temp = None;
            (cd, cp)
        } else {
            let eff_gpu = update_effective_temp(actual_gpu, &mut self.gpu_effective_temp, hyst);
            let (gd, gp) = evaluate_cooling_demand(shared, eff_gpu, true);
            (
                cd.max(gd),
                if cd == gd {
                    cp.max(gp)
                } else if cd > gd {
                    cp
                } else {
                    gp
                },
            )
        };
        let boost = apply_decrease_delay(
            demand,
            0,
            100,
            delay,
            now_ms,
            &mut self.cpu_last_applied,
            &mut self.cpu_decrease_pending_ms,
        );
        self.gpu_last_applied = Some(boost);
        self.gpu_decrease_pending_ms = None;
        self.cpu_stage = stage;
        self.gpu_stage = stage;
        (boost, boost, stage)
    }
}

/// Interpolates RPM endpoints first so factory-headroom curves stay visually linear.
pub fn factory_curve_target(
    points: &[SoftwareCoolingPoint],
    table: &dyn FanBoostReference,
    temperature: i32,
    gpu: bool,
) -> i32 {
    let (pos, _) = evaluate_cooling_position(points, temperature, gpu);
    factory_curve_target_at_pos(points, table, pos, temperature, gpu)
}

fn factory_curve_target_at_pos(
    points: &[SoftwareCoolingPoint],
    table: &dyn FanBoostReference,
    position: f64,
    temperature: i32,
    gpu: bool,
) -> i32 {
    let left = position as usize;
    let right = (left + 1).min(points.len() - 1);
    let floor = table.estimate_target_rpm_at_temp(temperature, 0, gpu);
    if points[left].demand(gpu) == 0 && (position == left as f64 || points[right].demand(gpu) == 0)
    {
        return floor;
    }
    let start = table.estimate_target_rpm_at_temp(
        points[left].temperature(gpu),
        points[left].demand(gpu),
        gpu,
    );
    let end = table.estimate_target_rpm_at_temp(
        points[right].temperature(gpu),
        points[right].demand(gpu),
        gpu,
    );
    let rpm = round_away_from_zero(start as f64 + (end - start) as f64 * (position - left as f64));
    rpm.max(floor)
}

fn has_separate_demand(points: &[SoftwareCoolingPoint]) -> bool {
    points.iter().any(|p| p.gpu_cooling_percent.is_some())
}

fn resolve_gpu_channel(
    actual_cpu_temp_c: i32,
    gpu_temp_c: i32,
    policy: SoftwareGpuThermalPolicy,
) -> (bool, i32) {
    if policy == SoftwareGpuThermalPolicy::ExcludeAsleep {
        return (true, actual_cpu_temp_c);
    }
    if policy == SoftwareGpuThermalPolicy::UseMeasuredTemperature
        && gpu_temp_c > 0
        && gpu_temp_c <= 125
    {
        return (false, gpu_temp_c);
    }
    let fallback = if gpu_temp_c > 0 && gpu_temp_c <= 125 {
        gpu_temp_c
    } else {
        actual_cpu_temp_c
    };
    (false, fallback.clamp(0, 125))
}

fn update_effective_temp(current: i32, eff: &mut Option<i32>, hyst: i32) -> i32 {
    match *eff {
        Some(prev) if current <= prev && current > prev - hyst => prev,
        _ => {
            *eff = Some(current);
            current
        }
    }
}

fn apply_decrease_delay(
    target: i32,
    min_val: i32,
    max_val: i32,
    delay_seconds: i32,
    now_ms: i64,
    last_applied: &mut Option<i32>,
    pending_since_ms: &mut Option<i64>,
) -> i32 {
    let clamped = target.clamp(min_val, max_val);
    let Some(last) = *last_applied else {
        *last_applied = Some(clamped);
        *pending_since_ms = None;
        return clamped;
    };
    if clamped >= last || delay_seconds <= 0 {
        *last_applied = Some(clamped);
        *pending_since_ms = None;
        return clamped;
    }
    let Some(start) = *pending_since_ms else {
        *pending_since_ms = Some(now_ms);
        return last;
    };
    if now_ms.saturating_sub(start) >= (delay_seconds as i64) * 1000 {
        *last_applied = Some(clamped);
        *pending_since_ms = None;
        clamped
    } else {
        last
    }
}

fn shared_cooling_position(
    points: &[SoftwareCoolingPoint],
    cpu_temp: i32,
    gpu_temp: i32,
) -> (f64, usize) {
    let (cp, cs) = evaluate_cooling_position(points, cpu_temp, false);
    let (gp, gs) = evaluate_cooling_position(points, gpu_temp, true);
    let stage = if (cp - gp).abs() < f64::EPSILON {
        cs.max(gs)
    } else if cp > gp {
        cs
    } else {
        gs
    };
    (cp.max(gp), stage)
}

fn evaluate_cooling_position(
    points: &[SoftwareCoolingPoint],
    temp: i32,
    gpu: bool,
) -> (f64, usize) {
    if temp < points[0].temperature(gpu) {
        return (0.0, 0);
    }
    let mut stage = 1usize;
    while stage < points.len() && temp >= points[stage].temperature(gpu) {
        stage += 1;
    }
    let left = stage - 1;
    if stage == points.len() {
        return (left as f64, stage);
    }
    let low = points[left].temperature(gpu);
    let width = points[stage].temperature(gpu) - low;
    let frac = if width > 0 {
        (temp - low) as f64 / width as f64
    } else {
        0.0
    };
    (left as f64 + frac, stage)
}

fn evaluate_shared_target_rpm(
    points: &[SoftwareCoolingPoint],
    position: f64,
    gpu: bool,
    max: i32,
    min: i32,
) -> i32 {
    let left = position as usize;
    let right = (left + 1).min(points.len() - 1);
    let start = points[left].target_rpm(gpu).unwrap_or(0).clamp(min, max);
    let end = points[right].target_rpm(gpu).unwrap_or(0).clamp(min, max);
    round_away_from_zero(start as f64 + (end - start) as f64 * (position - left as f64))
}

pub fn evaluate_cooling_demand(
    points: &[SoftwareCoolingPoint],
    temp: i32,
    gpu: bool,
) -> (i32, usize) {
    if points.is_empty() {
        return (0, 0);
    }
    if temp < points[0].temperature(gpu) {
        return (points[0].demand(gpu), 0);
    }
    let mut stage = 1usize;
    for i in 1..points.len() {
        let right = &points[i];
        if temp >= right.temperature(gpu) {
            stage = i + 1;
            continue;
        }
        let left = &points[i - 1];
        let offset = temp - left.temperature(gpu);
        let width = right.temperature(gpu) - left.temperature(gpu);
        let d = left.demand(gpu) as f64
            + (right.demand(gpu) - left.demand(gpu)) as f64 * offset as f64 / width as f64;
        return (round_away_from_zero(d), stage);
    }
    (points[points.len() - 1].demand(gpu), stage)
}

fn follow_stage(temp: i32, stages: &[FanStage], gpu: bool, current: usize, hyst: i32) -> usize {
    let mut stage = current.min(stages.len() - 1);
    while stage + 1 < stages.len() {
        let rise = stages[stage].rise_c(gpu);
        if rise < DISABLED_TRIP_CELSIUS && temp >= rise {
            stage += 1;
        } else {
            break;
        }
    }
    while stage > 0 {
        let rise = stages[stage - 1].rise_c(gpu);
        let cooled = rise >= DISABLED_TRIP_CELSIUS
            || if hyst <= 0 {
                temp < rise
            } else {
                temp <= rise - hyst
            };
        if cooled {
            stage -= 1;
        } else {
            break;
        }
    }
    stage
}
