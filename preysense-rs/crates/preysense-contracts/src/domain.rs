use serde::{Deserialize, Serialize};

/// Canonical Acer WMI performance mode identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum PowerMode {
    Quiet = 0x00,
    Balanced = 0x01,
    Performance = 0x04,
    Turbo = 0x05,
    Eco = 0x06,
}

impl PowerMode {
    /// Canonical UI/cycling order: Eco -> Quiet -> Balanced -> Performance -> Turbo.
    pub const ALL: [PowerMode; 5] = [
        PowerMode::Eco,
        PowerMode::Quiet,
        PowerMode::Balanced,
        PowerMode::Performance,
        PowerMode::Turbo,
    ];

    pub const fn from_wmi_byte(b: u8) -> Option<Self> {
        match b {
            preysense_defs::wmi::MODE_QUIET => Some(Self::Quiet),
            preysense_defs::wmi::MODE_BALANCED => Some(Self::Balanced),
            preysense_defs::wmi::MODE_PERFORMANCE => Some(Self::Performance),
            preysense_defs::wmi::MODE_TURBO => Some(Self::Turbo),
            preysense_defs::wmi::MODE_ECO => Some(Self::Eco),
            _ => None,
        }
    }

    pub const fn to_wmi_byte(self) -> u8 {
        self as u8
    }

    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Quiet => "Quiet",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
            Self::Turbo => "Turbo",
            Self::Eco => "Eco",
        }
    }

    pub const fn requires_ac(self) -> bool {
        matches!(self, Self::Performance | Self::Turbo)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[repr(u8)]
pub enum PowerSourceKind {
    #[default]
    Unknown = 0,
    Battery = 1,
    Ac = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[repr(u8)]
pub enum GpuMuxMode {
    #[default]
    Optimus = 0,
    Automatic = 1,
    Discrete = 2,
}

/// Five Dashboard GPU Mode tiles in canonical UI order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GpuModeTile {
    Auto,
    Optimus,
    Dgpu,
    IgpuOnly,
    DgpuOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[repr(u8)]
pub enum GpuSensorSupply {
    #[default]
    Unknown = 0,
    Available = 1,
    ConfirmedAsleep = 2,
    Unavailable = 3,
    IdleSuppressed = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[repr(u8)]
pub enum FanControlMode {
    #[default]
    Auto = 0,
    Max = 1,
    Custom = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[repr(u8)]
pub enum FanControlMethod {
    #[default]
    Software = 0,
    NativeEc = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum TemperatureUnit {
    #[default]
    Celsius,
    Fahrenheit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[repr(u8)]
pub enum ModeKeyBehavior {
    #[default]
    Cycle = 0,
    ToggleTurbo = 1,
    TogglePerformance = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum ApplicationTheme {
    Dark,
    Light,
    Glass,
    Charcoal,
    #[default]
    Graphite,
    Midnight,
    Predator,
    Nord,
    Mocha,
    OledBlack,
    Obsidian,
    Ember,
    Forest,
    Paper,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum OverlayTheme {
    #[default]
    MatchApplication,
    Dark,
    Light,
    Grey,
    Predator,
    Cyberpunk,
    Terminal,
    Nord,
    Mocha,
    Amber,
    Ice,
    Minimal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum UpdateCheckFrequency {
    OnStartup,
    #[default]
    Daily,
    Weekly,
    Never,
}
