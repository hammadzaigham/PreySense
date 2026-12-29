use serde::{Deserialize, Serialize};

/// 24-bit RGB color shared across lighting engine, config, and transports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct LightingRgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl LightingRgb {
    pub const BLACK: Self = Self { r: 0, g: 0, b: 0 };
    pub const PREDATOR_TEAL: Self = Self {
        r: 0x00,
        g: 0xAE,
        b: 0xC7,
    };

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LightingSinkKind {
    PerKeyKeyboard,
    ZoneKeyboard,
    LightBar,
    CoverLogo,
    ModeKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum LightingSinkSyncMode {
    #[default]
    SyncWithKeyboard,
    IndependentStatic,
    IndependentHardwareEffect,
    IndependentSoftwareEffect,
    Off,
    External,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightingSinkConfig {
    pub sync_mode: LightingSinkSyncMode,
    pub brightness_percent: Option<u8>,
    pub static_color: LightingRgb,
    pub static_led_colors: Option<Vec<LightingRgb>>,
    pub hardware_mode_id: i32,
    pub hardware_color: LightingRgb,
    pub hardware_speed_percent: u8,
    pub hardware_direction: i32,
    pub hardware_random_colors: bool,
}

impl Default for LightingSinkConfig {
    fn default() -> Self {
        Self {
            sync_mode: LightingSinkSyncMode::SyncWithKeyboard,
            brightness_percent: None,
            static_color: LightingRgb::PREDATOR_TEAL,
            static_led_colors: None,
            hardware_mode_id: 0,
            hardware_color: LightingRgb::PREDATOR_TEAL,
            hardware_speed_percent: 50,
            hardware_direction: 0,
            hardware_random_colors: false,
        }
    }
}
