//! Unified authoritative profile & hardware policy resolver.
//!
//! Computes `ResolvedHardwarePolicy` in strict precedence order:
//! `FactoryBaseline -> PerformanceMode -> PowerSource -> GameProfile -> SessionOverride`.
//! Views never compute effective hardware policy or restoration logic independently.

use std::collections::BTreeMap;

use preysense_contracts::{
    FanControlMethod, FanControlMode, PolicyLayer, PolicyOverride, PowerMode, PowerSourceKind,
    ResolvedCpuPolicy, ResolvedFanPolicy, ResolvedGpuPolicy, ResolvedHardwarePolicy,
    RuntimeCapabilityDescriptor, StateGeneration,
};
use preysense_defs::{USER_POWER_LIMIT_MAX_WATTS, USER_POWER_LIMIT_MIN_WATTS};

/// Windows 11 Power Mode overlay selection matching `WindowsPowerPolicy.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WindowsPowerMode {
    Efficiency,
    #[default]
    Balanced,
    Performance,
    Unchanged,
}

impl WindowsPowerMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Efficiency => "Efficiency",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
            Self::Unchanged => "Unchanged",
        }
    }

    /// Default Windows power mode matching `WindowsPowerPolicy.DefaultFor`.
    pub const fn default_for(mode: PowerMode) -> Self {
        match mode {
            PowerMode::Quiet | PowerMode::Eco => Self::Efficiency,
            PowerMode::Balanced => Self::Balanced,
            PowerMode::Performance | PowerMode::Turbo => Self::Performance,
        }
    }
}

/// Clamps user-configured PL1/PL2 watts to the canonical `5..=250 W` bounds.
/// Never apply this to measured or factory-baseline readings.
pub const fn clamp_user_power_limit_watts(watts: u32) -> u32 {
    if watts < USER_POWER_LIMIT_MIN_WATTS {
        USER_POWER_LIMIT_MIN_WATTS
    } else if watts > USER_POWER_LIMIT_MAX_WATTS {
        USER_POWER_LIMIT_MAX_WATTS
    } else {
        watts
    }
}

/// Normalizes a loaded user PL1/PL2 setting: caps values above 250 W to 250 W
/// and raises values below 5 W to 5 W (leaving factory/measured values untouched).
pub const fn normalize_loaded_user_power_limit_watts(watts: Option<u32>) -> Option<u32> {
    match watts {
        Some(w) => Some(clamp_user_power_limit_watts(w)),
        None => None,
    }
}

/// Layer 0: verified factory baselines (never clamped to user bounds).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FactoryBaselinePolicy {
    pub cpu_pl1_watts: Option<u32>,
    pub cpu_pl2_watts: Option<u32>,
    pub cpu_tau_seconds: Option<u32>,
    pub gpu_nominal_baseline_watts: Option<u32>,
    pub gpu_power_cap_watts: Option<u32>,
    pub thermal_limit_celsius: Option<u8>,
    pub adapter_power_limit_watts: Option<u32>,
}

/// Layer 1: per-performance-mode configuration settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModePolicyInput {
    pub apply_cpu_limits: bool,
    pub cpu_pl1_watts: PolicyOverride<u32>,
    pub cpu_pl2_watts: PolicyOverride<u32>,
    pub cpu_tau_seconds: PolicyOverride<u32>,
    pub apply_windows_power_mode: bool,
    pub windows_power_mode: PolicyOverride<WindowsPowerMode>,
    pub cpu_boost_mode: PolicyOverride<u8>,
    pub thermal_limit_celsius: PolicyOverride<u8>,
    pub apply_gpu_limits: bool,
    pub gpu_power_cap_watts: PolicyOverride<u32>,
    pub fan_mode: FanControlMode,
    pub fan_method: FanControlMethod,
    pub cool_boost: PolicyOverride<bool>,
    pub adapter_power_limit_watts: PolicyOverride<u32>,
}

impl Default for ModePolicyInput {
    fn default() -> Self {
        Self {
            apply_cpu_limits: false,
            cpu_pl1_watts: PolicyOverride::Inherit,
            cpu_pl2_watts: PolicyOverride::Inherit,
            cpu_tau_seconds: PolicyOverride::Inherit,
            apply_windows_power_mode: true,
            windows_power_mode: PolicyOverride::Inherit,
            cpu_boost_mode: PolicyOverride::Inherit,
            thermal_limit_celsius: PolicyOverride::Inherit,
            apply_gpu_limits: false,
            gpu_power_cap_watts: PolicyOverride::Inherit,
            fan_mode: FanControlMode::Auto,
            fan_method: FanControlMethod::Software,
            cool_boost: PolicyOverride::Inherit,
            adapter_power_limit_watts: PolicyOverride::Inherit,
        }
    }
}

/// Layer 2: active power source and firmware mode availability rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerSourcePolicyInput {
    pub power_source: PowerSourceKind,
    pub supported_modes: Vec<PowerMode>,
    pub ac_preferred_mode: Option<PowerMode>,
    pub battery_preferred_mode: Option<PowerMode>,
    pub block_gpu_power_cap_on_battery: bool,
    pub block_gpu_power_cap_in_eco: bool,
}

impl Default for PowerSourcePolicyInput {
    fn default() -> Self {
        Self {
            power_source: PowerSourceKind::Ac,
            supported_modes: PowerMode::ALL.to_vec(),
            ac_preferred_mode: None,
            battery_preferred_mode: Some(PowerMode::Eco),
            block_gpu_power_cap_on_battery: true,
            block_gpu_power_cap_in_eco: true,
        }
    }
}

/// Layer 3: active game profile overrides. Disabled flags inherit the resolved mode default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamePolicyInput {
    pub game_id: String,
    pub enabled: bool,
    pub power_mode: PowerMode,
    pub apply_fan_override: bool,
    pub fan_mode: FanControlMode,
    pub fan_method: PolicyOverride<FanControlMethod>,
    pub apply_cpu_limits: bool,
    pub cpu_pl1_watts: PolicyOverride<u32>,
    pub cpu_pl2_watts: PolicyOverride<u32>,
    pub cpu_tau_seconds: PolicyOverride<u32>,
    pub apply_cpu_boost: bool,
    pub cpu_boost_mode: PolicyOverride<u8>,
    pub apply_gpu_limits: bool,
    pub gpu_power_cap_watts: PolicyOverride<u32>,
    pub thermal_limit_celsius: PolicyOverride<u8>,
}

impl GamePolicyInput {
    pub fn new(game_id: impl Into<String>, power_mode: PowerMode) -> Self {
        Self {
            game_id: game_id.into(),
            enabled: true,
            power_mode,
            apply_fan_override: false,
            fan_mode: FanControlMode::Auto,
            fan_method: PolicyOverride::Inherit,
            apply_cpu_limits: false,
            cpu_pl1_watts: PolicyOverride::Inherit,
            cpu_pl2_watts: PolicyOverride::Inherit,
            cpu_tau_seconds: PolicyOverride::Inherit,
            apply_cpu_boost: false,
            cpu_boost_mode: PolicyOverride::Inherit,
            apply_gpu_limits: false,
            gpu_power_cap_watts: PolicyOverride::Inherit,
            thermal_limit_celsius: PolicyOverride::Inherit,
        }
    }
}

/// Layer 4: transient in-memory session overrides (e.g. Quick Tuning / manual live override).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionOverrideInput {
    pub power_mode: PolicyOverride<PowerMode>,
    pub apply_cpu_limits: PolicyOverride<bool>,
    pub cpu_pl1_watts: PolicyOverride<u32>,
    pub cpu_pl2_watts: PolicyOverride<u32>,
    pub cpu_tau_seconds: PolicyOverride<u32>,
    pub cpu_boost_mode: PolicyOverride<u8>,
    pub windows_power_mode: PolicyOverride<WindowsPowerMode>,
    pub thermal_limit_celsius: PolicyOverride<u8>,
    pub apply_gpu_limits: PolicyOverride<bool>,
    pub gpu_power_cap_watts: PolicyOverride<u32>,
    pub fan_mode: PolicyOverride<FanControlMode>,
    pub fan_method: PolicyOverride<FanControlMethod>,
    pub cool_boost: PolicyOverride<bool>,
    pub adapter_power_limit_watts: PolicyOverride<u32>,
}

/// Runtime capability descriptors kept strictly separate from desired/resolved policy.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PolicyCapabilities {
    pub cpu_limits: RuntimeCapabilityDescriptor,
    pub gpu_power_cap: RuntimeCapabilityDescriptor,
    pub fan_control: RuntimeCapabilityDescriptor,
    pub cool_boost: RuntimeCapabilityDescriptor,
    pub adapter_power_limit: RuntimeCapabilityDescriptor,
}

/// Complete input bundle consumed by `ProfileResolver`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyResolutionInput {
    pub generation: StateGeneration,
    pub requested_mode: PowerMode,
    pub factory: FactoryBaselinePolicy,
    pub mode_policies: BTreeMap<u8, ModePolicyInput>,
    pub power_source: PowerSourcePolicyInput,
    pub game: Option<GamePolicyInput>,
    pub session: Option<SessionOverrideInput>,
    pub capabilities: PolicyCapabilities,
}

impl Default for PolicyResolutionInput {
    fn default() -> Self {
        Self {
            generation: StateGeneration::default(),
            requested_mode: PowerMode::Balanced,
            factory: FactoryBaselinePolicy::default(),
            mode_policies: BTreeMap::new(),
            power_source: PowerSourcePolicyInput::default(),
            game: None,
            session: None,
            capabilities: PolicyCapabilities::default(),
        }
    }
}

/// Full separation of desired, resolved, pending, confirmed, and capability states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyStateView {
    pub desired_mode: PowerMode,
    pub resolved: ResolvedHardwarePolicy,
    pub pending_mode: Option<PowerMode>,
    pub confirmed_mode: Option<PowerMode>,
    pub capabilities: PolicyCapabilities,
}

/// Outcome bundle carrying both the authoritative resolved policy and human-readable audit notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyResolutionOutput {
    pub policy: ResolvedHardwarePolicy,
    pub warnings: Vec<String>,
}

/// Single authoritative profile & hardware policy resolver.
#[derive(Debug, Default)]
pub struct ProfileResolver;

impl ProfileResolver {
    /// Resolves effective policy following strict precedence:
    /// `FactoryBaseline -> PerformanceMode -> PowerSource -> GameProfile -> SessionOverride`.
    pub fn resolve(input: &PolicyResolutionInput) -> ResolvedHardwarePolicy {
        Self::resolve_inner(input, None)
    }

    /// Resolves effective policy together with fallback/clamping diagnostic notes.
    pub fn resolve_with_diagnostics(input: &PolicyResolutionInput) -> PolicyResolutionOutput {
        let mut warnings = Vec::new();
        let policy = Self::resolve_inner(input, Some(&mut warnings));
        PolicyResolutionOutput { policy, warnings }
    }

    fn resolve_inner(
        input: &PolicyResolutionInput,
        mut warnings: Option<&mut Vec<String>>,
    ) -> ResolvedHardwarePolicy {
        // 1. Determine target PowerMode across PerformanceMode -> GameProfile -> SessionOverride,
        //    then validate/fallback through PowerSource availability.
        let mut raw_mode = input.requested_mode;
        let mut active_game_id: Option<String> = None;
        let active_game = input.game.as_ref().filter(|g| g.enabled);
        if let Some(game) = active_game {
            raw_mode = game.power_mode;
            active_game_id = Some(game.game_id.clone());
        }
        if let Some(session) = &input.session
            && let PolicyOverride::Value(m) = session.power_mode
        {
            raw_mode = m;
        }

        let effective_mode = crate::cpu::resolve_fallback_mode(
            raw_mode,
            &input.power_source.supported_modes,
            input.power_source.power_source,
        );
        if effective_mode != raw_mode
            && let Some(w) = warnings.as_deref_mut()
        {
            w.push(format!(
                "Mode {:?} unavailable on {:?}; fell back to {:?}.",
                raw_mode, input.power_source.power_source, effective_mode
            ));
        }

        // 2. Layer 0: FactoryBaseline (NEVER clamped to 5..=250 W).
        let mut cpu = ResolvedCpuPolicy {
            apply_limits: false,
            pl1_watts: input.factory.cpu_pl1_watts,
            pl2_watts: input.factory.cpu_pl2_watts,
            tau_seconds: input.factory.cpu_tau_seconds,
            boost_mode: None,
            windows_power_mode: Some(
                WindowsPowerMode::default_for(effective_mode)
                    .as_str()
                    .into(),
            ),
            thermal_limit_celsius: input.factory.thermal_limit_celsius,
            source_layer: Some(PolicyLayer::FactoryBaseline),
        };
        let mut gpu = ResolvedGpuPolicy {
            apply_limits: false,
            power_cap_watts: input.factory.gpu_power_cap_watts,
            nominal_baseline_watts: input.factory.gpu_nominal_baseline_watts,
            source_layer: Some(PolicyLayer::FactoryBaseline),
        };
        let mut fan = ResolvedFanPolicy {
            mode: FanControlMode::Auto,
            method: FanControlMethod::Software,
            cool_boost: None,
            source_layer: Some(PolicyLayer::FactoryBaseline),
        };
        let mut adapter_limit = input.factory.adapter_power_limit_watts;

        // 3. Layer 1: PerformanceMode (defaults keyed by effective_mode).
        if let Some(mode_cfg) = input.mode_policies.get(&effective_mode.to_wmi_byte()) {
            if mode_cfg.apply_cpu_limits {
                cpu.apply_limits = true;
                apply_user_watts(
                    &mut cpu.pl1_watts,
                    mode_cfg.cpu_pl1_watts,
                    "PL1",
                    warnings.as_deref_mut(),
                );
                apply_user_watts(
                    &mut cpu.pl2_watts,
                    mode_cfg.cpu_pl2_watts,
                    "PL2",
                    warnings.as_deref_mut(),
                );
                apply_override_u32(&mut cpu.tau_seconds, mode_cfg.cpu_tau_seconds);
                cpu.source_layer = Some(PolicyLayer::PerformanceMode);
            }
            if !mode_cfg.apply_windows_power_mode {
                cpu.windows_power_mode = Some(WindowsPowerMode::Unchanged.as_str().into());
            } else {
                let win_mode = match mode_cfg.windows_power_mode {
                    PolicyOverride::Value(w) => w,
                    PolicyOverride::Disabled => WindowsPowerMode::Unchanged,
                    PolicyOverride::Inherit => WindowsPowerMode::default_for(effective_mode),
                };
                cpu.windows_power_mode = Some(win_mode.as_str().into());
            }
            apply_override_u8(&mut cpu.boost_mode, mode_cfg.cpu_boost_mode, 6);
            apply_override_u8(
                &mut cpu.thermal_limit_celsius,
                mode_cfg.thermal_limit_celsius,
                125,
            );

            if mode_cfg.apply_gpu_limits {
                gpu.apply_limits = true;
                apply_override_u32(&mut gpu.power_cap_watts, mode_cfg.gpu_power_cap_watts);
                gpu.source_layer = Some(PolicyLayer::PerformanceMode);
            }

            fan.mode = mode_cfg.fan_mode;
            fan.method = mode_cfg.fan_method;
            apply_override_bool(&mut fan.cool_boost, mode_cfg.cool_boost);
            fan.source_layer = Some(PolicyLayer::PerformanceMode);

            apply_override_u32(&mut adapter_limit, mode_cfg.adapter_power_limit_watts);
        }

        // 4. Layer 2: PowerSource restrictions (battery / Eco GPU power-cap gating).
        let gpu_blocked_by_battery = input.power_source.block_gpu_power_cap_on_battery
            && input.power_source.power_source == PowerSourceKind::Battery;
        let gpu_blocked_by_eco =
            input.power_source.block_gpu_power_cap_in_eco && effective_mode == PowerMode::Eco;
        if (gpu_blocked_by_battery || gpu_blocked_by_eco) && gpu.apply_limits {
            gpu.apply_limits = false;
            gpu.source_layer = Some(PolicyLayer::PowerSource);
            if let Some(w) = warnings.as_deref_mut() {
                w.push(if gpu_blocked_by_battery {
                    "GPU power cap disabled while running on battery.".into()
                } else {
                    "GPU power cap disabled in Eco mode.".into()
                });
            }
        }

        // 5. Layer 3: GameProfile (only enabled override flags override mode defaults!).
        if let Some(game) = active_game {
            if game.apply_cpu_limits {
                cpu.apply_limits = true;
                apply_user_watts(
                    &mut cpu.pl1_watts,
                    game.cpu_pl1_watts,
                    "game PL1",
                    warnings.as_deref_mut(),
                );
                apply_user_watts(
                    &mut cpu.pl2_watts,
                    game.cpu_pl2_watts,
                    "game PL2",
                    warnings.as_deref_mut(),
                );
                apply_override_u32(&mut cpu.tau_seconds, game.cpu_tau_seconds);
                cpu.source_layer = Some(PolicyLayer::GameProfile);
            }
            if game.apply_cpu_boost {
                apply_override_u8(&mut cpu.boost_mode, game.cpu_boost_mode, 6);
                cpu.source_layer = Some(PolicyLayer::GameProfile);
            }
            if let PolicyOverride::Value(t) = game.thermal_limit_celsius {
                cpu.thermal_limit_celsius = Some(t.min(125));
                cpu.source_layer = Some(PolicyLayer::GameProfile);
            } else if game.thermal_limit_celsius.is_disabled() {
                cpu.thermal_limit_celsius = None;
                cpu.source_layer = Some(PolicyLayer::GameProfile);
            }

            if game.apply_gpu_limits {
                if gpu_blocked_by_battery || gpu_blocked_by_eco {
                    if let Some(w) = warnings.as_deref_mut() {
                        w.push(
                            "Game GPU power cap override suppressed by power-source rule.".into(),
                        );
                    }
                } else {
                    gpu.apply_limits = true;
                    apply_override_u32(&mut gpu.power_cap_watts, game.gpu_power_cap_watts);
                    gpu.source_layer = Some(PolicyLayer::GameProfile);
                }
            }

            if game.apply_fan_override {
                fan.mode = game.fan_mode;
                if let PolicyOverride::Value(method) = game.fan_method {
                    fan.method = method;
                }
                fan.source_layer = Some(PolicyLayer::GameProfile);
            }
        }

        // 6. Layer 4: SessionOverride (highest precedence — Quick Tuning / live manual overrides).
        if let Some(session) = &input.session {
            let mut cpu_touched = false;
            match session.apply_cpu_limits {
                PolicyOverride::Value(v) => {
                    cpu.apply_limits = v;
                    cpu_touched = true;
                }
                PolicyOverride::Disabled => {
                    cpu.apply_limits = false;
                    cpu_touched = true;
                }
                PolicyOverride::Inherit => {}
            }
            if !matches!(session.cpu_pl1_watts, PolicyOverride::Inherit) {
                apply_user_watts(
                    &mut cpu.pl1_watts,
                    session.cpu_pl1_watts,
                    "session PL1",
                    warnings.as_deref_mut(),
                );
                cpu_touched = true;
            }
            if !matches!(session.cpu_pl2_watts, PolicyOverride::Inherit) {
                apply_user_watts(
                    &mut cpu.pl2_watts,
                    session.cpu_pl2_watts,
                    "session PL2",
                    warnings.as_deref_mut(),
                );
                cpu_touched = true;
            }
            if !matches!(session.cpu_tau_seconds, PolicyOverride::Inherit) {
                apply_override_u32(&mut cpu.tau_seconds, session.cpu_tau_seconds);
                cpu_touched = true;
            }
            if !matches!(session.cpu_boost_mode, PolicyOverride::Inherit) {
                apply_override_u8(&mut cpu.boost_mode, session.cpu_boost_mode, 6);
                cpu_touched = true;
            }
            if let PolicyOverride::Value(w) = session.windows_power_mode {
                cpu.windows_power_mode = Some(w.as_str().into());
                cpu_touched = true;
            } else if session.windows_power_mode.is_disabled() {
                cpu.windows_power_mode = Some(WindowsPowerMode::Unchanged.as_str().into());
                cpu_touched = true;
            }
            if !matches!(session.thermal_limit_celsius, PolicyOverride::Inherit) {
                apply_override_u8(
                    &mut cpu.thermal_limit_celsius,
                    session.thermal_limit_celsius,
                    125,
                );
                cpu_touched = true;
            }
            if cpu_touched {
                cpu.source_layer = Some(PolicyLayer::SessionOverride);
            }

            let mut gpu_touched = false;
            match session.apply_gpu_limits {
                PolicyOverride::Value(true) => {
                    if !gpu_blocked_by_battery && !gpu_blocked_by_eco {
                        gpu.apply_limits = true;
                        gpu_touched = true;
                    } else if let Some(w) = warnings {
                        w.push("Session GPU power cap suppressed by power-source rule.".into());
                    }
                }
                PolicyOverride::Value(false) | PolicyOverride::Disabled => {
                    gpu.apply_limits = false;
                    gpu_touched = true;
                }
                PolicyOverride::Inherit => {}
            }
            if !matches!(session.gpu_power_cap_watts, PolicyOverride::Inherit) {
                apply_override_u32(&mut gpu.power_cap_watts, session.gpu_power_cap_watts);
                gpu_touched = true;
            }
            if gpu_touched {
                gpu.source_layer = Some(PolicyLayer::SessionOverride);
            }

            let mut fan_touched = false;
            if let PolicyOverride::Value(m) = session.fan_mode {
                fan.mode = m;
                fan_touched = true;
            } else if session.fan_mode.is_disabled() {
                fan.mode = FanControlMode::Auto;
                fan_touched = true;
            }
            if let PolicyOverride::Value(method) = session.fan_method {
                fan.method = method;
                fan_touched = true;
            }
            if !matches!(session.cool_boost, PolicyOverride::Inherit) {
                apply_override_bool(&mut fan.cool_boost, session.cool_boost);
                fan_touched = true;
            }
            if fan_touched {
                fan.source_layer = Some(PolicyLayer::SessionOverride);
            }

            apply_override_u32(&mut adapter_limit, session.adapter_power_limit_watts);
        }

        ResolvedHardwarePolicy {
            generation: input.generation,
            power_source: input.power_source.power_source,
            power_mode: effective_mode,
            active_game_id,
            cpu,
            gpu,
            fan,
            adapter_power_limit_watts: adapter_limit,
        }
    }
}

fn apply_user_watts(
    target: &mut Option<u32>,
    ov: PolicyOverride<u32>,
    label: &str,
    warnings: Option<&mut Vec<String>>,
) {
    match ov {
        PolicyOverride::Inherit => {}
        PolicyOverride::Disabled => *target = None,
        PolicyOverride::Value(raw) => {
            let clamped = clamp_user_power_limit_watts(raw);
            if clamped != raw
                && let Some(w) = warnings
            {
                w.push(format!(
                    "{label} value {raw} W clamped to {clamped} W (user bounds {USER_POWER_LIMIT_MIN_WATTS}–{USER_POWER_LIMIT_MAX_WATTS} W)."
                ));
            }
            *target = Some(clamped);
        }
    }
}

fn apply_override_u32(target: &mut Option<u32>, ov: PolicyOverride<u32>) {
    match ov {
        PolicyOverride::Inherit => {}
        PolicyOverride::Disabled => *target = None,
        PolicyOverride::Value(v) => *target = Some(v),
    }
}

fn apply_override_u8(target: &mut Option<u8>, ov: PolicyOverride<u8>, max: u8) {
    match ov {
        PolicyOverride::Inherit => {}
        PolicyOverride::Disabled => *target = None,
        PolicyOverride::Value(v) => *target = Some(v.min(max)),
    }
}

fn apply_override_bool(target: &mut Option<bool>, ov: PolicyOverride<bool>) {
    match ov {
        PolicyOverride::Inherit => {}
        PolicyOverride::Disabled => *target = None,
        PolicyOverride::Value(v) => *target = Some(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_input() -> PolicyResolutionInput {
        let mut modes = BTreeMap::new();
        modes.insert(
            PowerMode::Balanced.to_wmi_byte(),
            ModePolicyInput {
                apply_cpu_limits: true,
                cpu_pl1_watts: PolicyOverride::Value(45),
                cpu_pl2_watts: PolicyOverride::Value(80),
                cpu_tau_seconds: PolicyOverride::Value(56),
                apply_gpu_limits: true,
                gpu_power_cap_watts: PolicyOverride::Value(115),
                fan_mode: FanControlMode::Auto,
                fan_method: FanControlMethod::Software,
                ..Default::default()
            },
        );
        modes.insert(
            PowerMode::Turbo.to_wmi_byte(),
            ModePolicyInput {
                apply_cpu_limits: true,
                cpu_pl1_watts: PolicyOverride::Value(75),
                cpu_pl2_watts: PolicyOverride::Value(140),
                fan_mode: FanControlMode::Custom,
                fan_method: FanControlMethod::NativeEc,
                ..Default::default()
            },
        );
        PolicyResolutionInput {
            generation: StateGeneration(7),
            requested_mode: PowerMode::Balanced,
            factory: FactoryBaselinePolicy {
                cpu_pl1_watts: Some(280), // Factory > 250 W must NOT be clamped!
                cpu_pl2_watts: Some(300),
                gpu_nominal_baseline_watts: Some(140),
                thermal_limit_celsius: Some(100),
                adapter_power_limit_watts: Some(230),
                ..Default::default()
            },
            mode_policies: modes,
            power_source: PowerSourcePolicyInput::default(),
            game: None,
            session: None,
            capabilities: PolicyCapabilities::default(),
        }
    }

    #[test]
    fn factory_baseline_never_clamped_but_user_limits_clamped_5_to_250() {
        let mut input = base_input();
        input.requested_mode = PowerMode::Quiet; // No mode override -> factory baseline.
        let out = ProfileResolver::resolve_with_diagnostics(&input);
        assert_eq!(out.policy.cpu.pl1_watts, Some(280));
        assert_eq!(out.policy.cpu.pl2_watts, Some(300));
        assert_eq!(
            out.policy.cpu.source_layer,
            Some(PolicyLayer::FactoryBaseline)
        );

        input.mode_policies.insert(
            PowerMode::Quiet.to_wmi_byte(),
            ModePolicyInput {
                apply_cpu_limits: true,
                cpu_pl1_watts: PolicyOverride::Value(2),
                cpu_pl2_watts: PolicyOverride::Value(400),
                ..Default::default()
            },
        );
        let out2 = ProfileResolver::resolve_with_diagnostics(&input);
        assert_eq!(out2.policy.cpu.pl1_watts, Some(5));
        assert_eq!(out2.policy.cpu.pl2_watts, Some(250));
        assert_eq!(out2.warnings.len(), 2);
    }

    #[test]
    fn game_profile_disabled_override_inherits_mode_default() {
        let mut input = base_input();
        input.game = Some(GamePolicyInput {
            game_id: "cyberpunk".into(),
            enabled: true,
            power_mode: PowerMode::Turbo,
            apply_fan_override: false, // Must inherit Turbo's Custom + NativeEc!
            fan_mode: FanControlMode::Auto,
            fan_method: PolicyOverride::Inherit,
            apply_cpu_limits: false,
            cpu_pl1_watts: PolicyOverride::Value(30),
            cpu_pl2_watts: PolicyOverride::Inherit,
            cpu_tau_seconds: PolicyOverride::Inherit,
            apply_cpu_boost: false,
            cpu_boost_mode: PolicyOverride::Value(0),
            apply_gpu_limits: false,
            gpu_power_cap_watts: PolicyOverride::Value(60),
            thermal_limit_celsius: PolicyOverride::Inherit,
        });

        let resolved = ProfileResolver::resolve(&input);
        assert_eq!(resolved.power_mode, PowerMode::Turbo);
        assert_eq!(resolved.active_game_id.as_deref(), Some("cyberpunk"));
        assert_eq!(resolved.fan.mode, FanControlMode::Custom);
        assert_eq!(resolved.fan.method, FanControlMethod::NativeEc);
        assert_eq!(
            resolved.fan.source_layer,
            Some(PolicyLayer::PerformanceMode)
        );
        assert_eq!(resolved.cpu.pl1_watts, Some(75));
        assert_eq!(resolved.cpu.boost_mode, None);
    }

    #[test]
    fn strict_precedence_and_explicit_disabled_vs_inherit() {
        let mut input = base_input();
        let mut game = GamePolicyInput::new("elden", PowerMode::Turbo);
        game.apply_fan_override = true;
        game.fan_mode = FanControlMode::Max;
        game.apply_cpu_limits = true;
        game.cpu_pl1_watts = PolicyOverride::Value(95);
        input.game = Some(game);

        input.session = Some(SessionOverrideInput {
            cpu_pl1_watts: PolicyOverride::Value(60),
            cpu_pl2_watts: PolicyOverride::Disabled,
            fan_mode: PolicyOverride::Value(FanControlMode::Auto),
            cool_boost: PolicyOverride::Value(true),
            adapter_power_limit_watts: PolicyOverride::Value(330),
            ..Default::default()
        });

        let resolved = ProfileResolver::resolve(&input);
        assert_eq!(resolved.cpu.pl1_watts, Some(60));
        assert_eq!(resolved.cpu.pl2_watts, None); // Disabled clears lower layer!
        assert_eq!(
            resolved.cpu.source_layer,
            Some(PolicyLayer::SessionOverride)
        );
        assert_eq!(resolved.fan.mode, FanControlMode::Auto);
        assert_eq!(resolved.fan.cool_boost, Some(true));
        assert_eq!(
            resolved.fan.source_layer,
            Some(PolicyLayer::SessionOverride)
        );
        assert_eq!(resolved.adapter_power_limit_watts, Some(330));
    }

    #[test]
    fn battery_falls_back_turbo_and_blocks_gpu_power_cap() {
        let mut input = base_input();
        input.power_source.power_source = PowerSourceKind::Battery;
        input.requested_mode = PowerMode::Turbo;
        input.mode_policies.insert(
            PowerMode::Eco.to_wmi_byte(),
            ModePolicyInput {
                apply_gpu_limits: true,
                gpu_power_cap_watts: PolicyOverride::Value(90),
                ..Default::default()
            },
        );
        let out = ProfileResolver::resolve_with_diagnostics(&input);
        assert_eq!(out.policy.power_mode, PowerMode::Eco);
        assert!(!out.policy.gpu.apply_limits);
        assert_eq!(out.policy.gpu.source_layer, Some(PolicyLayer::PowerSource));
        assert!(out.warnings.len() >= 2);
    }

    #[test]
    fn windows_power_mode_defaults_and_disabled_flag() {
        assert_eq!(
            WindowsPowerMode::default_for(PowerMode::Eco),
            WindowsPowerMode::Efficiency
        );
        assert_eq!(
            WindowsPowerMode::default_for(PowerMode::Quiet),
            WindowsPowerMode::Efficiency
        );
        assert_eq!(
            WindowsPowerMode::default_for(PowerMode::Balanced),
            WindowsPowerMode::Balanced
        );
        assert_eq!(
            WindowsPowerMode::default_for(PowerMode::Performance),
            WindowsPowerMode::Performance
        );
        assert_eq!(
            WindowsPowerMode::default_for(PowerMode::Turbo),
            WindowsPowerMode::Performance
        );

        let mut input = base_input();
        input
            .mode_policies
            .get_mut(&PowerMode::Balanced.to_wmi_byte())
            .unwrap()
            .apply_windows_power_mode = false;
        let resolved = ProfileResolver::resolve(&input);
        assert_eq!(
            resolved.cpu.windows_power_mode.as_deref(),
            Some("Unchanged")
        );
        assert_eq!(
            resolved,
            ProfileResolver::resolve_with_diagnostics(&input).policy
        );
    }

    #[test]
    fn resolve_without_diagnostics_matches_diagnostics_policy_on_clamping_and_fallback() {
        let mut input = base_input();
        input.power_source.power_source = PowerSourceKind::Battery;
        input.requested_mode = PowerMode::Turbo;
        input.mode_policies.insert(
            PowerMode::Eco.to_wmi_byte(),
            ModePolicyInput {
                apply_cpu_limits: true,
                cpu_pl1_watts: PolicyOverride::Value(1),
                cpu_pl2_watts: PolicyOverride::Value(500),
                apply_gpu_limits: true,
                gpu_power_cap_watts: PolicyOverride::Value(90),
                ..Default::default()
            },
        );
        let with_diag = ProfileResolver::resolve_with_diagnostics(&input);
        assert!(with_diag.warnings.len() >= 4);
        assert_eq!(ProfileResolver::resolve(&input), with_diag.policy);
    }
}
