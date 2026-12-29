//! Transport-agnostic lighting engine (128-cell frames), effects & collections,
//! animations, physical layouts, demand-driven WASAPI loopback audio spectrum,
//! DXGI Desktop Duplication Screen Mirror, and device transports.

pub mod audio;
pub mod devices;
pub mod doc_bridge;
pub mod effects;
pub mod engine;
pub mod key_hook;
pub mod layouts;
pub mod profiles;
pub mod screen_mirror;
pub mod transports;
pub mod win32_adapters;

pub use devices::{
    ACER_LIGHTING_SERVICE_NAME, AcerEcHidBacklight, AcerEcLightingDevice, AcerEcTransportSink,
    AcerHidLightingDevice, AcerHidTransportSink, AcerLightingPipeClient, AcerPipeDeviceInfo,
    AcerPipeLightingSink, AcerPipeModeInfo, DEFAULT_PIPE_TIMEOUT, DarfonCoverLogoDevice,
    DarfonCoverLogoSink, DeviceTiming, EcBacklightStatus, EcDiscoverySnapshot, EcDiscoverySource,
    EcWmiCimType, EcWmiMethodSignature, EcWmiPayload, EcWmiSchema, EcWmiTransport,
    EnekCoverLogoSink, EnekRgbClient, EnekZoneKeyboardSink, HidCollectionMetadata,
    HidReportTransport, HidTransportOpener, LightingControllerBackends, LightingDeviceError,
    LightingDiscoveryState, OemLightingController, OemUsbLightingDevice, OemUsbPerKeySink,
    PhysicalMemoryByteAccess, PipeSession, PipeTransport, PseeVerificationResult, StdTiming,
    WmiSessionEcTransport, build_darfon_cover_logo_modes, build_ec_logo_modes, ec_transport_gate,
    resolve_follow_mode_for_apply, validate_device_lighting_config, validate_power_mode_colors,
};
pub use key_hook::{
    ALTGR_FAKE_CTRL_SCAN_CODE, KEY_EVENT_RING_CAPACITY, KeyEventRing, KeyHookError, KeyHookEvent,
    KeyPressDecoder, PreySenseKeyPressSource, SharedKeyPressFeed, WindowsKeyHook,
};

pub use doc_bridge::{
    LightingLibrary, animation_frame_from_doc, animation_frame_to_doc, animation_from_doc,
    animation_to_doc, favorites_from_doc, favorites_to_doc, import_animation_json_to_store,
    light_bar_mode_from_doc, light_bar_mode_to_doc, light_bar_request_from_doc,
    light_bar_request_to_doc, profile_from_doc, profile_to_doc, save_animation_to_store,
    swatches_from_doc, swatches_to_doc,
};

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
