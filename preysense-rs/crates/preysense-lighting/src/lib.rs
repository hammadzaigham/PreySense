//! Transport-agnostic lighting engine (128-cell frames), effects & collections,
//! animations, physical layouts, demand-driven WASAPI loopback audio spectrum,
//! DXGI Desktop Duplication Screen Mirror, and device transports.

pub mod audio;
pub mod effects;
pub mod engine;
pub mod layouts;
pub mod profiles;
pub mod screen_mirror;
pub mod transports;

pub use effects::{
    BuiltInEffect, Effect, EffectCategory, EffectContext, EffectRegistry, EffectSettings, Frame,
};
pub use engine::{
    EC_WMI_MAX_FPS, ENE_MAX_FPS, EngineSinkConfig, EngineTickOutcome, FrameProjection,
    HID_BAR_LOGO_MAX_FPS, KeyPressSource, USB_PER_KEY_MAX_FPS, UnifiedLightingEngine,
};
pub use layouts::{
    BrightnessSteps, FRAME_CELL_COUNT, FourZoneLayout, Key, KeyGeometry, KeyGrid, KeyMap, KeyRect,
    LaptopLayout, LaptopLayouts, OemKeyBridge, PhysicalLayout, ScanCodes, SpecialKey,
    SpecialKeyReports, ThreeZoneLayout, ZoneLayout,
};
