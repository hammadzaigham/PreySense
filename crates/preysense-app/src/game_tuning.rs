//! Game-only settings. A missing override always follows the selected mode.
use preysense_config::schema::{GameProfile, ModeProfile};
use preysense_contracts::{FanControlMode, PowerMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Overrides {
    pub windows: Option<preysense_config::schema::WindowsPowerMode>,
    pub limits: bool,
    pub pl1: Option<u32>,
    pub pl2: Option<u32>,
    pub tau: Option<u32>,
    pub thermal_limit: bool,
    pub thermal_limit_celsius: Option<u32>,
    pub boost: bool,
    pub boost_mode: Option<u8>,
    pub frequency: bool,
    pub p_core: Option<u32>,
    pub e_core: Option<u32>,
    pub gpu: bool,
    pub gpu_watts: Option<u32>,
    pub fans: Option<FanControlMode>,
}

impl Overrides {
    pub fn from_mode(mode: &ModeProfile) -> Self {
        let t = &mode.tuning;
        Self {
            windows: if !t.apply_windows_power_mode || matches!(t.windows_power_mode,preysense_config::schema::SparseOverride::Disabled) {
                Some(preysense_config::schema::WindowsPowerMode::Unchanged)
            } else { t.windows_power_mode.as_option().copied() },
            limits: t.apply_cpu_limits,
            pl1: t.cpu_pl1_watts.as_option().copied(),
            pl2: t.cpu_pl2_watts.as_option().copied(),
            tau: t.tau_seconds.as_option().copied(),
            thermal_limit: t.apply_cpu_thermal_limit,
            thermal_limit_celsius: t.cpu_thermal_limit_celsius.as_option().copied(),
            boost: t.apply_cpu_boost,
            boost_mode: t.cpu_boost_mode.as_option().copied(),
            frequency: t.apply_cpu_processor_policy,
            p_core: t.cpu_p_core_max_frequency_mhz.as_option().copied(),
            e_core: t.cpu_e_core_max_frequency_mhz.as_option().copied(),
            gpu: t.apply_gpu_limits,
            gpu_watts: t.gpu_power_cap_watts.as_option().copied(),
            fans: Some(mode.fan.control_mode),
        }
    }

    pub fn resolve(self, mode: Self) -> Self {
        let mut v = mode;
        v.windows = self.windows.or(mode.windows);
        if self.limits {
            v.limits = true;
            v.pl1 = self.pl1.or(mode.pl1.filter(|_| mode.limits));
            v.pl2 = self.pl2.or(mode.pl2.filter(|_| mode.limits));
            v.tau = self.tau.or(mode.tau.filter(|_| mode.limits));
        }
        if self.thermal_limit {
            v.thermal_limit = true;
            v.thermal_limit_celsius = self
                .thermal_limit_celsius
                .or(mode.thermal_limit_celsius.filter(|_| mode.thermal_limit));
        }
        if self.boost {
            v.boost = true;
            v.boost_mode = self.boost_mode.or(mode.boost_mode.filter(|_| mode.boost));
        }
        if self.frequency {
            v.frequency = true;
            v.p_core = self.p_core.or(mode.p_core.filter(|_| mode.frequency));
            v.e_core = self.e_core.or(mode.e_core.filter(|_| mode.frequency));
        }
        if self.gpu {
            v.gpu = true;
            v.gpu_watts = self.gpu_watts.or(mode.gpu_watts.filter(|_| mode.gpu));
        }
        v.fans = self.fans.or(mode.fans);
        v
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameTuning {
    pub enabled: bool,
    pub mode: PowerMode,
    pub overrides: Overrides,
}

impl GameTuning {
    pub fn read(g: &GameProfile) -> Self {
        Self {
            enabled: g.enabled,
            mode: PowerMode::from_wmi_byte(g.power_mode).unwrap_or(PowerMode::Balanced),
            overrides: Overrides {
                windows: g.apply_windows_power_mode.then_some(g.windows_power_mode).flatten(),
                limits: g.apply_cpu_limits,
                pl1: g.cpu_pl1_watts,
                pl2: g.cpu_pl2_watts,
                tau: g.tau_seconds,
                thermal_limit: g.apply_cpu_thermal_limit,
                thermal_limit_celsius: g.cpu_thermal_limit_celsius,
                boost: g.apply_cpu_boost,
                boost_mode: g.cpu_boost_mode,
                frequency: g.apply_cpu_processor_policy,
                p_core: g.cpu_p_core_max_frequency_mhz,
                e_core: g.cpu_e_core_max_frequency_mhz,
                gpu: g.apply_gpu_limits,
                gpu_watts: g.gpu_power_cap_watts,
                fans: g.apply_fan_override.then_some(g.fan_mode),
            },
        }
    }

    // Never overwrite launch metadata, artwork, or dormant override values.
    pub fn save(self, g: &mut GameProfile) {
        let o = self.overrides;
        g.enabled = self.enabled;
        g.power_mode = self.mode.to_wmi_byte();
        g.apply_windows_power_mode = o.windows.is_some();
        if let Some(windows) = o.windows {
            g.windows_power_mode = Some(windows);
        }
        g.apply_cpu_limits = o.limits;
        if o.limits {
            g.cpu_pl1_watts = o.pl1;
            g.cpu_pl2_watts = o.pl2;
            g.tau_seconds = o.tau;
        }
        g.apply_cpu_thermal_limit = o.thermal_limit;
        if o.thermal_limit {
            g.cpu_thermal_limit_celsius = o.thermal_limit_celsius;
        }
        g.apply_cpu_boost = o.boost;
        if o.boost {
            g.cpu_boost_mode = o.boost_mode;
        }
        g.apply_cpu_processor_policy = o.frequency;
        if o.frequency {
            g.cpu_p_core_max_frequency_mhz = o.p_core;
            g.cpu_e_core_max_frequency_mhz = o.e_core;
        }
        g.apply_gpu_limits = o.gpu;
        if o.gpu {
            g.gpu_power_cap_watts = o.gpu_watts;
        }
        g.apply_fan_override = o.fans.is_some();
        if let Some(fan) = o.fans {
            g.fan_mode = fan;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameEdit {
    pub game_id: String,
    pub generation: u64,
    pub tuning: GameTuning,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thermal_limit_precedence_is_game_over_mode_over_factory() {
        let mode_factory = Overrides::default();
        let mode_override = Overrides {
            thermal_limit: true,
            thermal_limit_celsius: Some(92),
            ..Default::default()
        };
        let game_override = Overrides {
            thermal_limit: true,
            thermal_limit_celsius: Some(85),
            ..Default::default()
        };
        let game_disabled_with_dormant = Overrides {
            thermal_limit: false,
            thermal_limit_celsius: Some(85),
            ..Default::default()
        };

        // Game enabled beats mode override.
        let res = game_override.resolve(mode_override);
        assert!(res.thermal_limit);
        assert_eq!(res.thermal_limit_celsius, Some(85));

        // Game disabled inherits mode override (dormant game value ignored).
        let res = game_disabled_with_dormant.resolve(mode_override);
        assert!(res.thermal_limit);
        assert_eq!(res.thermal_limit_celsius, Some(92));

        // Both disabled yields factory policy (`None`).
        let res = game_disabled_with_dormant.resolve(mode_factory);
        assert!(!res.thermal_limit);
        assert_eq!(res.thermal_limit_celsius, None);

        // Existing game profiles deserialize without auto-enabling thermal override.
        let mut prof: GameProfile = serde_json::from_str(r#"{"Id":"g1","DisplayName":"Demo"}"#).unwrap();
        assert!(!prof.apply_cpu_thermal_limit);
        assert_eq!(prof.cpu_thermal_limit_celsius, None);
        GameTuning {
            enabled: true,
            mode: PowerMode::Performance,
            overrides: game_override,
        }
        .save(&mut prof);
        assert!(prof.apply_cpu_thermal_limit);
        assert_eq!(prof.cpu_thermal_limit_celsius, Some(85));
        GameTuning {
            enabled: true,
            mode: PowerMode::Performance,
            overrides: game_disabled_with_dormant,
        }
        .save(&mut prof);
        assert!(!prof.apply_cpu_thermal_limit);
        assert_eq!(prof.cpu_thermal_limit_celsius, Some(85));
    }
}
