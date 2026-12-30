//! Contextual control-visibility rules and verified secondary device mode lists
//! for the unified Lighting window matching `DESIGN.md` and C# references
//! (`ModeKeyLighting.cs`, `OemLightingController.cs`, `DarfonCoverLogoDevice.cs`,
//! `AcerHidLightingProtocol.cs`, `MainViewModel.SecondaryLighting.cs`, and
//! `LocalLightingEditorHost.cs`).

use preysense_config::schema::{DeviceLightingConfig, KeyboardLightingConfig};
use preysense_lighting::effects::{EffectRegistry, Rgb, rgb_parse_hex};
use preysense_lighting::transports::{LightingDeviceInfo, LightingModeInfo, ModeKeyLighting};

/// Follow-operating-mode option value matching C# `ModeKeyLighting.FollowOperatingMode`.
pub const SECONDARY_MODE_FOLLOW_VALUE: i32 = -2;
/// Sync-with-keyboard option value matching C# `SyncWithKeyboardOptionValue`.
pub const SECONDARY_MODE_SYNC_WITH_KEYBOARD_VALUE: i32 = -3;
/// Direct per-LED static mode value matching C# direct mode (`-1`).
pub const SECONDARY_MODE_DIRECT_VALUE: i32 = -1;
/// Sentinel value for Dynamic Bar software effects matching C# `SecondaryLightingModeKind.SoftwareEffect`.
pub const SECONDARY_MODE_SOFTWARE_VALUE: i32 = -100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardEffectKind {
    StaticColor,
    RippleAcross,
    ZoneFlash,
    TypingReactive,
    MusicReactive,
    StandardAnimated { manual_color_count: u8 },
    HardwareNative { supports_color: bool },
}

/// Per-effect color slot and auto-color capabilities matching C#
/// `LocalLightingEditorHost.cs` (`TwoColorIds`, `FourColorIds`, `PrimaryColorIds`,
/// `SecondaryColorIds`, `AutoOnlyIds`, `NoAutoColorIds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectColorCapabilities {
    pub color_slot_count: u8,
    pub supports_auto_color: bool,
    pub auto_only: bool,
}

pub fn effect_color_capabilities(raw_id: &str) -> EffectColorCapabilities {
    let id = raw_id.trim();
    if id.is_empty()
        || id.eq_ignore_ascii_case("mode")
        || id.eq_ignore_ascii_case("hw:mode")
        || id.eq_ignore_ascii_case("animation")
        || id.eq_ignore_ascii_case("__none__")
        || id.eq_ignore_ascii_case("none")
    {
        return EffectColorCapabilities {
            color_slot_count: 0,
            supports_auto_color: false,
            auto_only: false,
        };
    }

    const TWO_COLOR_IDS: &[&str] = &[
        "collision",
        "nitro-collision",
        "hourglass",
        "gradient",
        "wave",
        "radar",
        "spotlight",
        "aurora",
        "stars",
        "lightning",
        "spectrum",
        "pulse",
        "reactive",
        "amb-tide",
        "amb-clouds",
        "amb-breath-wave",
        "amb-moonlight",
        "amb-lava",
        "amb-fireflies",
        "amb-zen",
        "pat-plasma",
        "pat-kaleido",
        "pat-spiral",
        "pat-tunnel",
        "pat-checker",
        "pat-stripes",
        "pat-moire",
        "pat-cells",
        "pat-chevrons",
        "pat-diamonds",
        "pat-interference",
        "pat-dissolve",
        "pat-turning-gradient",
        "pat-ribbons",
        "snow",
        "nat-bubbles",
        "spc-galaxy",
        "spc-nebula",
        "ret-life",
        "ret-blocks",
        "ret-bounce",
        "ret-rally",
        "ret-snake-hunt",
        "ret-sort",
        "ret-loading",
        "sci-circuit",
        "sci-scan-beam",
        "sci-data-stream",
        "sci-hud",
        "sci-glitch",
        "sci-dna",
        "sci-charging",
        "cel-candy-cane",
        "cel-hearts",
        "hnd-clock",
        "hnd-gaming",
        "hnd-shortcuts",
        "mus-mirror",
        "mus-beat-rings",
        "mus-bass-wave",
        "mus-treble-sparkle",
        "mus-disco",
        "mus-aurora",
        "mus-row-eq",
        "mus-circle",
        "typ-paint",
        "typ-shadow",
        "nitro-sweep",
        "nitro-fill",
        "nitro-lava",
        "nitro-siren",
        "nitro-party",
        "nitro-music-zones",
        "nitro-beat",
        "nitro-type-speed",
        "nitro-chase",
        "nitro-comet",
        "nitro-music-flow",
    ];
    const FOUR_COLOR_IDS: &[&str] = &[
        "gradient",
        "wave",
        "aurora",
        "spectrum",
        "pulse",
        "amb-breath-wave",
        "pat-plasma",
        "pat-kaleido",
        "pat-checker",
        "pat-stripes",
        "pat-moire",
        "pat-cells",
        "pat-chevrons",
        "pat-dissolve",
        "pat-turning-gradient",
        "pat-ribbons",
        "ret-blocks",
        "ret-sort",
        "ret-loading",
        "sci-glitch",
        "sci-charging",
        "mus-mirror",
        "mus-bass-wave",
        "mus-aurora",
        "mus-row-eq",
        "mus-circle",
        "typ-paint",
        "nitro-sweep",
        "nitro-fill",
        "nitro-lava",
        "nitro-party",
        "nitro-music-zones",
        "nitro-beat",
        "nitro-type-speed",
        "nitro-chase",
        "nitro-music-flow",
    ];
    const PRIMARY_COLOR_IDS: &[&str] = &[
        "static",
        "custom",
        "breathing",
        "marquee",
        "snake",
        "heartbeat",
        "ripples",
        "raindrop",
        "matrix",
        "ripple",
        "zone_flash",
        "spc-warp",
        "spc-shooting-stars",
        "spc-pulsar",
        "spc-constellations",
        "sci-hologram",
        "sci-reactor",
        "sci-terminal",
        "hnd-focus",
        "hnd-night-light",
        "nitro-scanner",
        "nitro-type-flash",
        "nitro-type-ripple",
        "nitro-breathe-wave",
    ];
    const SECONDARY_COLOR_IDS: &[&str] = &[
        "typing-lightning",
        "typing-comet",
        "typing-burst",
        "typing-splash",
        "typing-cross",
        "typing-sparkle",
        "typ-trail",
        "typ-column",
        "typ-row-sweep",
        "typ-fireworks",
        "typ-bloom",
        "typ-arc",
        "typ-gravity",
        "typ-chain",
    ];
    const AUTO_ONLY_IDS: &[&str] = &[
        "fire",
        "fireball",
        "cel-colour-festival",
        "mus-vu",
        "mus-spectrogram",
        "mus-fire",
        "typing-fireball",
        "typing-heatmap",
        "typ-frost",
        "nitro-type-heat",
    ];
    const NO_AUTO_COLOR_IDS: &[&str] = &["static", "custom", "spectrum", "pulse"];

    let contains = |list: &[&str]| list.iter().any(|&item| item.eq_ignore_ascii_case(id));
    if contains(AUTO_ONLY_IDS) {
        return EffectColorCapabilities {
            color_slot_count: 0,
            supports_auto_color: true,
            auto_only: true,
        };
    }
    let four = contains(FOUR_COLOR_IDS);
    let two = contains(TWO_COLOR_IDS);
    let one = contains(PRIMARY_COLOR_IDS) || contains(SECONDARY_COLOR_IDS);
    let color_slot_count = if four {
        4
    } else if two {
        2
    } else if one {
        1
    } else {
        0
    };
    let supports_auto_color = color_slot_count > 0 && !contains(NO_AUTO_COLOR_IDS);
    EffectColorCapabilities {
        color_slot_count,
        supports_auto_color,
        auto_only: false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightingControlsVisibility {
    pub show_colors_section: bool,
    pub show_color_wheel: bool,
    pub manual_color_inputs: u8,
    pub show_fill_and_clear: bool,
    pub show_auto_color_rainbow: bool,
    pub show_speed_slider: bool,
    pub show_per_zone_brightness: bool,
}

pub fn keyboard_controls_visibility(
    effect: KeyboardEffectKind,
    sync_all_zones: bool,
    auto_color_enabled: bool,
) -> LightingControlsVisibility {
    match effect {
        KeyboardEffectKind::StaticColor => LightingControlsVisibility {
            show_colors_section: true,
            show_color_wheel: true,
            manual_color_inputs: 1,
            show_fill_and_clear: true,
            show_auto_color_rainbow: false,
            show_speed_slider: false,
            show_per_zone_brightness: !sync_all_zones,
        },
        KeyboardEffectKind::RippleAcross | KeyboardEffectKind::ZoneFlash => {
            LightingControlsVisibility {
                show_colors_section: true,
                show_color_wheel: true,
                manual_color_inputs: if auto_color_enabled { 0 } else { 1 },
                show_fill_and_clear: false,
                show_auto_color_rainbow: true,
                show_speed_slider: true,
                show_per_zone_brightness: !sync_all_zones,
            }
        }
        KeyboardEffectKind::TypingReactive | KeyboardEffectKind::MusicReactive => {
            LightingControlsVisibility {
                show_colors_section: false,
                show_color_wheel: false,
                manual_color_inputs: 0,
                show_fill_and_clear: false,
                show_auto_color_rainbow: false,
                show_speed_slider: false,
                show_per_zone_brightness: !sync_all_zones,
            }
        }
        KeyboardEffectKind::StandardAnimated { manual_color_count } => {
            let count = manual_color_count.min(4);
            LightingControlsVisibility {
                show_colors_section: count > 0,
                show_color_wheel: count > 0,
                manual_color_inputs: if auto_color_enabled { 0 } else { count },
                show_fill_and_clear: false,
                show_auto_color_rainbow: count > 0,
                show_speed_slider: true,
                show_per_zone_brightness: !sync_all_zones,
            }
        }
        KeyboardEffectKind::HardwareNative { supports_color } => LightingControlsVisibility {
            show_colors_section: supports_color,
            show_color_wheel: supports_color,
            manual_color_inputs: u8::from(supports_color),
            show_fill_and_clear: false,
            show_auto_color_rainbow: false,
            show_speed_slider: false,
            show_per_zone_brightness: !sync_all_zones,
        },
    }
}

/// Secondary lighting target device matching C# `SecondaryDevicePreviewKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecondaryDeviceKind {
    TurboKey,
    CoverLogo,
    BaseLogo,
    LightBar,
}

/// Hardware protocol family for Cover Logo mode enumeration.
///
/// Note that Acer EC (`EcLogo` / `LegacyEc`) and Darfon USB `0D62:BA51` (`DarfonUsb`)
/// reuse wire ID `3` for different effects (`Breathing` vs `Wave`) and use `4` vs `5`
/// for `Neon`. Pass the concrete protocol whenever writing to hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CoverLogoProtocol {
    #[default]
    AllVerified,
    EcLogo,
    DarfonUsb,
    LegacyEc,
}

/// Mode option kind matching C# `SecondaryLightingModeKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecondaryLightingModeKind {
    FollowMode,
    SyncWithKeyboard,
    DeviceMode,
    SoftwareEffect,
}

/// Verified mode entry exposed in secondary lighting device mode pickers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecondaryLightingModeOption {
    pub kind: SecondaryLightingModeKind,
    pub value: i32,
    pub label: String,
    pub supports_speed: bool,
    pub supports_color_fields: bool,
    pub supports_direction: bool,
    pub direction_flags: u32,
    pub supports_random_colors: bool,
    pub speed_min: i32,
    pub speed_max: i32,
    pub software_effect_id: Option<String>,
    pub supports_auto_color: bool,
    pub color_slot_count: u8,
}

impl SecondaryLightingModeOption {
    fn follow_mode() -> Self {
        Self {
            kind: SecondaryLightingModeKind::FollowMode,
            value: SECONDARY_MODE_FOLLOW_VALUE,
            label: "Mode".to_owned(),
            supports_speed: false,
            supports_color_fields: false,
            supports_direction: false,
            direction_flags: 0,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 5,
            software_effect_id: None,
            supports_auto_color: false,
            color_slot_count: 0,
        }
    }

    fn sync_with_keyboard() -> Self {
        Self {
            kind: SecondaryLightingModeKind::SyncWithKeyboard,
            value: SECONDARY_MODE_SYNC_WITH_KEYBOARD_VALUE,
            label: "Sync with Keyboard".to_owned(),
            supports_speed: false,
            supports_color_fields: false,
            supports_direction: false,
            direction_flags: 0,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 5,
            software_effect_id: None,
            supports_auto_color: false,
            color_slot_count: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn device_mode(
        value: i32,
        label: &str,
        supports_speed: bool,
        supports_color_fields: bool,
        direction_flags: u32,
        speed_min: i32,
        speed_max: i32,
    ) -> Self {
        Self {
            kind: SecondaryLightingModeKind::DeviceMode,
            value,
            label: label.to_owned(),
            supports_speed,
            supports_color_fields,
            supports_direction: direction_flags != 0,
            direction_flags,
            supports_random_colors: false,
            speed_min,
            speed_max,
            software_effect_id: None,
            supports_auto_color: false,
            color_slot_count: u8::from(supports_color_fields),
        }
    }

    pub fn is_animated(&self) -> bool {
        match self.kind {
            SecondaryLightingModeKind::SoftwareEffect => true,
            SecondaryLightingModeKind::DeviceMode => {
                self.supports_speed || !self.label.eq_ignore_ascii_case("Static")
            }
            SecondaryLightingModeKind::FollowMode | SecondaryLightingModeKind::SyncWithKeyboard => {
                false
            }
        }
    }

    pub fn is_mode_or_sync(&self) -> bool {
        matches!(
            self.kind,
            SecondaryLightingModeKind::FollowMode | SecondaryLightingModeKind::SyncWithKeyboard
        )
    }

    pub fn supports_per_led(&self) -> bool {
        self.kind == SecondaryLightingModeKind::DeviceMode
            && self.value == SECONDARY_MODE_DIRECT_VALUE
    }
}

/// Control visibility flags for secondary lighting editors matching C#
/// `MainViewModel.SecondaryLighting.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecondaryControlsVisibility {
    pub show_brightness: bool,
    pub show_speed: bool,
    pub show_direction: bool,
    pub show_random_colors: bool,
    pub show_sync_all_leds: bool,
    pub show_individual_led_grid: bool,
    pub show_light_bar_gradient: bool,
    pub show_auto_color_toggle: bool,
    pub show_primary_color: bool,
    pub show_secondary_color: bool,
    pub show_color_editor: bool,
    pub color_slot_count: u8,
}

/// Computes which controls are visible for a secondary device and active mode.
pub fn secondary_controls_visibility(
    device: SecondaryDeviceKind,
    mode: &SecondaryLightingModeOption,
    led_count: usize,
) -> SecondaryControlsVisibility {
    let show_brightness = matches!(
        mode.kind,
        SecondaryLightingModeKind::FollowMode
            | SecondaryLightingModeKind::DeviceMode
            | SecondaryLightingModeKind::SoftwareEffect
    );
    let show_speed = matches!(
        mode.kind,
        SecondaryLightingModeKind::DeviceMode | SecondaryLightingModeKind::SoftwareEffect
    ) && mode.supports_speed;
    let show_direction = matches!(
        mode.kind,
        SecondaryLightingModeKind::DeviceMode | SecondaryLightingModeKind::SoftwareEffect
    ) && mode.supports_direction;
    let show_random_colors =
        mode.kind == SecondaryLightingModeKind::DeviceMode && mode.supports_random_colors;
    let is_direct_multi_led = mode.supports_per_led() && led_count > 1;
    let show_sync_all_leds = device == SecondaryDeviceKind::LightBar && is_direct_multi_led;
    let show_individual_led_grid = is_direct_multi_led;
    let show_light_bar_gradient = device == SecondaryDeviceKind::LightBar && is_direct_multi_led;
    let show_auto_color_toggle =
        mode.kind == SecondaryLightingModeKind::SoftwareEffect && mode.supports_auto_color;
    let label_l = mode.label.trim().to_ascii_lowercase();
    let is_neon_or_rainbow =
        label_l.contains("neon") || label_l.contains("rainbow") || label_l.contains("color cycle");
    let is_static_like = if label_l.is_empty() {
        !mode.supports_speed
    } else {
        !label_l.contains("off")
            && !label_l.contains("breathing")
            && !is_neon_or_rainbow
            && (mode.value == SECONDARY_MODE_DIRECT_VALUE
                || label_l == "mode"
                || label_l.contains("static")
                || label_l.contains("custom"))
    };
    let _ = is_static_like;
    let show_primary_color = if mode.kind == SecondaryLightingModeKind::SoftwareEffect {
        mode.color_slot_count >= 1
    } else {
        mode.kind == SecondaryLightingModeKind::DeviceMode
            && mode.supports_color_fields
            && !is_neon_or_rainbow
    };
    let show_secondary_color =
        mode.kind == SecondaryLightingModeKind::SoftwareEffect && mode.color_slot_count >= 2;
    let color_slot_count = if mode.kind == SecondaryLightingModeKind::SoftwareEffect {
        mode.color_slot_count
    } else {
        u8::from(show_primary_color)
    };
    let show_color_editor = show_primary_color || show_secondary_color || show_auto_color_toggle;

    SecondaryControlsVisibility {
        show_brightness,
        show_speed,
        show_direction,
        show_random_colors,
        show_sync_all_leds,
        show_individual_led_grid,
        show_light_bar_gradient,
        show_auto_color_toggle,
        show_primary_color,
        show_secondary_color,
        show_color_editor,
        color_slot_count,
    }
}

/// Returns whether the given secondary device type supports `Sync with Keyboard`,
/// matching C# `MainViewModel.CanDeviceSyncWithKeyboard`.
pub const fn can_device_sync_with_keyboard(_device: SecondaryDeviceKind) -> bool {
    true
}

/// Returns all verified Turbo / Mode Key modes from `AcerHidLightingProtocol.AllModes`
/// plus `Mode` and capability-gated `Sync with Keyboard`.
///
/// When `effect_mask` is `Some(mask)`, native modes are filtered by bit `(mode_value - 1)`
/// matching C# `AcerHidLightingProtocol.GetModes`.
pub fn turbo_key_modes(
    can_sync_with_keyboard: bool,
    effect_mask: Option<u32>,
) -> Vec<SecondaryLightingModeOption> {
    const ALL_MODES: &[(i32, &str, bool, bool, u32)] = &[
        (2, "Static", false, true, 0),
        (4, "Breathing", true, true, 0),
        (5, "Neon", true, false, 0),
        (7, "Wave", true, true, 0x06),
        (8, "Shifting", true, true, 0x02),
        (9, "Zoom", true, true, 0),
        (10, "Meteor", true, true, 0),
        (11, "Twinkling", true, true, 0),
    ];

    let mut out = Vec::with_capacity(ALL_MODES.len() + 3);
    out.push(SecondaryLightingModeOption::follow_mode());
    if can_sync_with_keyboard {
        out.push(SecondaryLightingModeOption::sync_with_keyboard());
    }
    for &(value, label, supports_speed, supports_color, direction_flags) in ALL_MODES {
        if let Some(mask) = effect_mask
            && (mask & (1u32 << (value - 1))) == 0
        {
            continue;
        }
        out.push(SecondaryLightingModeOption::device_mode(
            value,
            label,
            supports_speed,
            supports_color,
            direction_flags,
            1,
            9,
        ));
    }
    out
}

/// Returns verified Cover Logo modes for the selected protocol family
/// (`EcLogo`, `DarfonUsb`, `LegacyEc`, or `AllVerified`).
pub fn cover_logo_modes(
    can_sync_with_keyboard: bool,
    protocol: CoverLogoProtocol,
) -> Vec<SecondaryLightingModeOption> {
    let mut out = Vec::with_capacity(7);
    out.push(SecondaryLightingModeOption::follow_mode());
    if can_sync_with_keyboard {
        out.push(SecondaryLightingModeOption::sync_with_keyboard());
    }
    match protocol {
        CoverLogoProtocol::EcLogo => {
            out.push(SecondaryLightingModeOption::device_mode(
                1, "Static", false, true, 0, 1, 9,
            ));
            out.push(SecondaryLightingModeOption::device_mode(
                3,
                "Breathing",
                true,
                true,
                0,
                1,
                9,
            ));
            out.push(SecondaryLightingModeOption::device_mode(
                4, "Neon", true, false, 0, 1, 9,
            ));
        }
        CoverLogoProtocol::LegacyEc => {
            out.push(SecondaryLightingModeOption::device_mode(
                1, "Static", false, true, 0, 1, 5,
            ));
            out.push(SecondaryLightingModeOption::device_mode(
                2,
                "Breathing",
                true,
                false,
                0,
                1,
                5,
            ));
            out.push(SecondaryLightingModeOption::device_mode(
                3, "Neon", true, false, 0, 1, 5,
            ));
        }
        CoverLogoProtocol::DarfonUsb => {
            out.push(SecondaryLightingModeOption::device_mode(
                1, "Static", false, true, 0, 1, 5,
            ));
            out.push(SecondaryLightingModeOption::device_mode(
                3, "Wave", false, false, 0x02, 1, 5,
            ));
            out.push(SecondaryLightingModeOption::device_mode(
                5, "Neon", false, false, 0, 1, 5,
            ));
        }
        CoverLogoProtocol::AllVerified => {
            out.push(SecondaryLightingModeOption::device_mode(
                1, "Static", false, true, 0, 1, 9,
            ));
            out.push(SecondaryLightingModeOption::device_mode(
                3,
                "Breathing",
                true,
                true,
                0,
                1,
                9,
            ));
            out.push(SecondaryLightingModeOption::device_mode(
                3, "Wave", false, false, 0x02, 1, 5,
            ));
            out.push(SecondaryLightingModeOption::device_mode(
                4, "Neon", true, false, 0, 1, 9,
            ));
        }
    }
    out
}

/// Returns verified Base Logo modes matching C# `OemLightingController.BuildEcLogoModes`.
pub fn base_logo_modes(can_sync_with_keyboard: bool) -> Vec<SecondaryLightingModeOption> {
    let mut out = Vec::with_capacity(6);
    out.push(SecondaryLightingModeOption::follow_mode());
    if can_sync_with_keyboard {
        out.push(SecondaryLightingModeOption::sync_with_keyboard());
    }
    out.push(SecondaryLightingModeOption::device_mode(
        1, "Static", false, true, 0, 1, 9,
    ));
    out.push(SecondaryLightingModeOption::device_mode(
        3,
        "Breathing",
        true,
        true,
        0,
        1,
        9,
    ));
    out.push(SecondaryLightingModeOption::device_mode(
        4, "Neon", true, false, 0, 1, 9,
    ));
    out
}

/// Returns verified Dynamic Bar / Light Bar modes matching C#
/// `OemLightingController.BuildEcModes(false, ledCount)` plus `GetEditorModes`
/// and optional `LocalLightingEditorHost.GetDynamicBarEffects`.
pub fn light_bar_modes(
    can_sync_with_keyboard: bool,
    include_software_effects: bool,
) -> Vec<SecondaryLightingModeOption> {
    const NATIVE_MODES: &[(i32, &str, bool)] = &[
        (1, "Breathing", true),
        (2, "Neon", false),
        (3, "Rainbow", false),
        (4, "Wave", true),
        (5, "Ripple", true),
        (6, "Scanner", true),
        (7, "Strobe", true),
    ];

    let mut out = Vec::with_capacity(NATIVE_MODES.len() + 4);
    out.push(SecondaryLightingModeOption::follow_mode());
    if can_sync_with_keyboard {
        out.push(SecondaryLightingModeOption::sync_with_keyboard());
    }
    out.push(SecondaryLightingModeOption::device_mode(
        SECONDARY_MODE_DIRECT_VALUE,
        "Static",
        false,
        true,
        0,
        0,
        10,
    ));
    for &(value, label, supports_color) in NATIVE_MODES {
        out.push(SecondaryLightingModeOption::device_mode(
            value,
            label,
            true,
            supports_color,
            if matches!(value, 4..=6) { 0x02 } else { 0 },
            0,
            10,
        ));
    }
    if include_software_effects {
        out.extend(dynamic_bar_software_effects());
    }
    out
}

/// Returns verified Dynamic Bar software effects backed by `EffectRegistry`,
/// matching C# `LocalLightingEditorHost.GetDynamicBarEffects`.
pub fn dynamic_bar_software_effects() -> Vec<SecondaryLightingModeOption> {
    let mut out = Vec::new();
    if let Some(grad) = EffectRegistry::create("gradient") {
        out.push(software_effect_option(grad.as_ref()));
    }
    for &id in EffectRegistry::nitro_ids() {
        if matches!(id, "static" | "custom" | "animation") {
            continue;
        }
        let Some(fx) = EffectRegistry::create(id) else {
            continue;
        };
        out.push(software_effect_option(fx.as_ref()));
    }
    out
}

fn software_effect_option(
    fx: &dyn preysense_lighting::effects::Effect,
) -> SecondaryLightingModeOption {
    let id = fx.id();
    let supports_audio = fx.uses_audio();
    let color_slot_count = match id {
        "gradient" | "nitro-sweep" | "nitro-fill" | "nitro-lava" | "nitro-party"
        | "nitro-music-zones" | "nitro-beat" | "nitro-chase" | "nitro-music-flow" => 4,
        "nitro-siren" | "nitro-comet" => 2,
        "nitro-scanner" | "nitro-breathe-wave" => 1,
        _ => 0,
    };
    let supports_auto_color = color_slot_count > 0;
    let supports_speed = !supports_audio && id != "gradient";
    let direction_flags = EffectRegistry::direction_flags(id);
    SecondaryLightingModeOption {
        kind: SecondaryLightingModeKind::SoftwareEffect,
        value: SECONDARY_MODE_SOFTWARE_VALUE,
        label: title_case_us_english(fx.name()),
        supports_speed,
        supports_color_fields: color_slot_count > 0,
        supports_direction: direction_flags != 0,
        direction_flags,
        supports_random_colors: false,
        speed_min: 0,
        speed_max: 100,
        software_effect_id: Some(id.to_owned()),
        supports_auto_color,
        color_slot_count,
    }
}

/// Converts an effect display name to clean US English Title Case.
fn title_case_us_english(name: &str) -> String {
    let normalized = name.replace("Colour", "Color").replace("colour", "color");
    let mut out = String::with_capacity(normalized.len());
    let mut capitalize_next = true;
    for ch in normalized.chars() {
        if ch.is_alphabetic() {
            if capitalize_next {
                for up in ch.to_uppercase() {
                    out.push(up);
                }
            } else {
                out.push(ch);
            }
            capitalize_next = false;
        } else {
            out.push(ch);
            if ch.is_whitespace() || matches!(ch, '-' | '/' | '(') {
                capitalize_next = true;
            } else if ch != '\'' {
                capitalize_next = false;
            }
        }
    }
    out
}

/// Native IDs are protocol specific. Only expose entries advertised by this device.
pub fn discovered_secondary_modes(
    modes: &[preysense_lighting::transports::LightingModeInfo],
) -> Vec<SecondaryLightingModeOption> {
    let mut options = vec![
        SecondaryLightingModeOption::follow_mode(),
        SecondaryLightingModeOption::sync_with_keyboard(),
    ];
    for mode in modes {
        let name = mode.name.trim();
        if name.is_empty()
            || name.eq_ignore_ascii_case("off")
            || mode.value < SECONDARY_MODE_DIRECT_VALUE
        {
            continue;
        }
        let label = if mode.value == SECONDARY_MODE_DIRECT_VALUE
            || name.eq_ignore_ascii_case("custom colors")
            || name.eq_ignore_ascii_case("direct")
            || name.eq_ignore_ascii_case("static color")
        {
            "Static"
        } else {
            name
        };
        if options
            .iter()
            .any(|o| o.value == mode.value || o.label.eq_ignore_ascii_case(label))
        {
            continue;
        }
        let mut option = SecondaryLightingModeOption::device_mode(
            mode.value,
            label,
            mode.supports_speed,
            mode.supports_color,
            mode.direction_flags,
            mode.speed_min,
            mode.speed_max,
        );
        option.supports_random_colors = mode.supports_random_colors;
        options.push(option);
    }
    options
}

/// Discovered modes for a secondary device, plus software effects only for
/// multi-LED light bars (the only secondary devices that run independent
/// software effects).
pub fn discovered_secondary_modes_for(
    modes: &[LightingModeInfo],
    allow_software_effects: bool,
) -> Vec<SecondaryLightingModeOption> {
    let mut options = discovered_secondary_modes(modes);
    if allow_software_effects {
        options.extend(dynamic_bar_software_effects());
    }
    options
}

/// Returns the full verified mode list for any secondary lighting device.
pub fn secondary_device_modes(
    device: SecondaryDeviceKind,
    can_sync_with_keyboard: bool,
) -> Vec<SecondaryLightingModeOption> {
    match device {
        SecondaryDeviceKind::TurboKey => turbo_key_modes(can_sync_with_keyboard, None),
        SecondaryDeviceKind::CoverLogo => {
            cover_logo_modes(can_sync_with_keyboard, CoverLogoProtocol::AllVerified)
        }
        SecondaryDeviceKind::BaseLogo => base_logo_modes(can_sync_with_keyboard),
        SecondaryDeviceKind::LightBar => light_bar_modes(can_sync_with_keyboard, true),
    }
}

/// Maps legacy/zone keyboard hardware mode indices (`0..=7`) to their candidate
/// advertised mode names across both legacy Acer EC (`Ripple`, `Snake`, `Disco`)
/// and ENEK5130 / Acer KYD100 HID (`Shifting`, `Meteor`, `Twinkling`), matching
/// C# `EnekRgbClient.SetDynamicEffect`.
pub const fn zone_hardware_mode_names(logical_index: i32) -> Option<&'static [&'static str]> {
    match logical_index {
        0 => Some(&["Static"]),
        1 => Some(&["Breathing"]),
        2 => Some(&["Neon"]),
        3 => Some(&["Wave"]),
        4 => Some(&["Ripple", "Shifting"]),
        5 => Some(&["Zoom"]),
        6 => Some(&["Snake", "Meteor"]),
        7 => Some(&["Disco", "Twinkling"]),
        _ => None,
    }
}

/// Maps a keyboard effect tag (`MODE`, `HW:0..=7`, `hw:<n>`, `RS:*`) to the closest verified
/// mode value on `device`, matching C# `MainViewModel.ResolveSyncedTargetMode` and
/// `SyncedModeKeyModeFromKeyboardEffect`.
pub fn resolve_synced_secondary_mode_value(
    device: SecondaryDeviceKind,
    keyboard_effect_tag: &str,
    cover_protocol: CoverLogoProtocol,
) -> i32 {
    let tag = keyboard_effect_tag.trim();
    if tag.eq_ignore_ascii_case("MODE") || tag.eq_ignore_ascii_case("HW:Mode") {
        return SECONDARY_MODE_FOLLOW_VALUE;
    }
    let effect_key = if let Some(rest) = tag.strip_prefix("RS:") {
        if rest.eq_ignore_ascii_case("static") || rest.eq_ignore_ascii_case("custom") {
            "static"
        } else {
            "neon"
        }
    } else if let Some(hw_val) = hardware_keyboard_tag_value(tag) {
        match hw_val {
            0 => "static",
            1 => "breathing",
            2 => "neon",
            3 => "wave",
            4 => "ripple",
            5 => "zoom",
            6 => "snake",
            7 => "disco",
            _ => "neon",
        }
    } else {
        "static"
    };

    let modes = match device {
        SecondaryDeviceKind::TurboKey => turbo_key_modes(false, None),
        SecondaryDeviceKind::CoverLogo => cover_logo_modes(false, cover_protocol),
        SecondaryDeviceKind::BaseLogo => base_logo_modes(false),
        SecondaryDeviceKind::LightBar => light_bar_modes(false, false),
    };
    let find_by_label = |label: &str| {
        modes
            .iter()
            .find(|m| {
                m.kind == SecondaryLightingModeKind::DeviceMode
                    && m.label.eq_ignore_ascii_case(label)
            })
            .map(|m| m.value)
    };
    if effect_key == "static" {
        return modes
            .iter()
            .find(|m| m.value == SECONDARY_MODE_DIRECT_VALUE)
            .map(|m| m.value)
            .or_else(|| find_by_label("Static"))
            .unwrap_or(SECONDARY_MODE_FOLLOW_VALUE);
    }
    find_by_label(effect_key)
        .or_else(|| find_by_label("Neon"))
        .or_else(|| find_by_label("Rainbow"))
        .or_else(|| find_by_label("Breathing"))
        .or_else(|| find_by_label("Static"))
        .unwrap_or(SECONDARY_MODE_FOLLOW_VALUE)
}

fn is_follow_keyboard_tag(tag: &str) -> bool {
    tag.eq_ignore_ascii_case("MODE") || tag.eq_ignore_ascii_case("HW:Mode")
}

fn hardware_keyboard_tag_value(tag: &str) -> Option<i32> {
    let rest = tag
        .get(..3)
        .filter(|prefix| prefix.eq_ignore_ascii_case("hw:"))
        .map(|_| &tag[3..])?;
    rest.trim().parse().ok()
}

fn is_static_keyboard_tag(tag: &str) -> bool {
    tag.eq_ignore_ascii_case("static")
        || tag.eq_ignore_ascii_case("custom")
        || matches!(
            hardware_keyboard_tag_value(tag),
            Some(0 | SECONDARY_MODE_DIRECT_VALUE)
        )
}

/// Keyboard effect tags rendered by the software engine: bare effect IDs
/// (`wave`, `custom_animation`) and legacy C# `RS:` / `DYN:` tags. `MODE`,
/// `static`, `custom` and `hw:<n>` are firmware effects.
pub fn is_software_keyboard_effect_tag(tag: &str) -> bool {
    let tag = tag.trim();
    !(tag.is_empty()
        || is_follow_keyboard_tag(tag)
        || tag.eq_ignore_ascii_case("static")
        || tag.eq_ignore_ascii_case("custom")
        || tag
            .get(..3)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("hw:")))
}

fn is_static_software_keyboard_tag(tag: &str) -> bool {
    let id = tag
        .get(..3)
        .filter(|prefix| prefix.eq_ignore_ascii_case("RS:"))
        .map_or(tag, |_| &tag[3..]);
    id.eq_ignore_ascii_case("static") || id.eq_ignore_ascii_case("custom")
}

/// Normalizes a hardware mode name to a shared effect key, matching C#
/// `MainViewModel.NormalizeHardwareEffectKey`.
pub fn normalize_hardware_effect_key(name: &str) -> String {
    let mut clean = name.trim();
    if clean.len() >= "(Hardware)".len() {
        let split = clean.len() - "(Hardware)".len();
        if clean.is_char_boundary(split) && clean[split..].eq_ignore_ascii_case("(Hardware)") {
            clean = clean[..split].trim();
        }
    }
    let lower = clean.to_ascii_lowercase();
    let key = match lower.as_str() {
        "mode" => "mode",
        "static" | "static / individual keys" | "custom colors" | "custom" => "static",
        "breathing" | "breath" => "breathing",
        "neon" | "neon wave" | "color cycle" | "color_cycle" => "neon",
        "wave" | "color wave" | "rowwave" | "row wave" => "wave",
        "ripple" => "ripple",
        "zoom" => "zoom",
        "snake" => "snake",
        "disco" => "disco",
        "rainbow" | "rainbow wave" => "rainbow",
        "raindrop" => "raindrop",
        "scanner" => "scanner",
        "strobe" => "strobe",
        "shifting" | "sweep" => "shifting",
        "meteor" => "meteor",
        "twinkling" | "sparkle" => "twinkling",
        _ => return lower,
    };
    key.to_owned()
}

/// Resolved keyboard effect for secondary sync, matching C#
/// `MainViewModel.ResolveKeyboardHardwareEffectKey`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardSyncEffect {
    pub key: String,
    pub is_follow_mode: bool,
    pub is_static: bool,
}

/// `keyboard_modes` are the keyboard's discovered modes: Rust stores the discovered
/// mode value in `hw:<n>`, so it resolves by that mode's name. Values the keyboard
/// does not advertise use the fixed Acer zone mapping.
pub fn resolve_keyboard_sync_effect(
    effect_tag: &str,
    keyboard_modes: Option<&[LightingModeInfo]>,
) -> KeyboardSyncEffect {
    let effect = |key: &str, is_follow_mode: bool, is_static: bool| KeyboardSyncEffect {
        key: key.to_owned(),
        is_follow_mode,
        is_static,
    };
    let tag = effect_tag.trim();
    if is_follow_keyboard_tag(tag) {
        return effect("mode", true, false);
    }
    if is_static_keyboard_tag(tag) {
        return effect("static", false, true);
    }
    if is_software_keyboard_effect_tag(tag) {
        return if is_static_software_keyboard_tag(tag) {
            effect("static", false, true)
        } else {
            effect("neon", false, false)
        };
    }
    if let Some(value) = hardware_keyboard_tag_value(tag) {
        if ModeKeyLighting::is_follow_mode(value) {
            return effect("mode", true, false);
        }
        if let Some(mode) = keyboard_modes
            .unwrap_or_default()
            .iter()
            .find(|m| m.value == value)
        {
            let key = normalize_hardware_effect_key(&mode.name);
            return if key.is_empty() || key == "static" {
                effect("static", false, true)
            } else if key == "mode" {
                effect("mode", true, false)
            } else {
                effect(&key, false, false)
            };
        }
        let key = match value {
            1 => "breathing",
            3 => "wave",
            4 => "ripple",
            5 => "zoom",
            6 => "snake",
            7 => "disco",
            _ => "neon",
        };
        return effect(key, false, false);
    }
    effect("static", false, true)
}

/// Picks the target device's discovered mode that best mirrors the keyboard,
/// matching C# `MainViewModel.ResolveSyncedTargetMode`.
pub fn resolve_synced_target_mode<'a>(
    target_modes: &'a [LightingModeInfo],
    effect_tag: &str,
    keyboard_modes: Option<&[LightingModeInfo]>,
) -> Option<&'a LightingModeInfo> {
    let first = target_modes.first()?;
    let by_key = |key: &str| {
        target_modes
            .iter()
            .find(|m| normalize_hardware_effect_key(&m.name) == key)
    };
    let resolved = resolve_keyboard_sync_effect(effect_tag, keyboard_modes);
    let found = if resolved.is_follow_mode {
        target_modes
            .iter()
            .find(|m| ModeKeyLighting::is_follow_mode(m.value))
            .or_else(|| by_key("static"))
    } else if resolved.is_static {
        target_modes
            .iter()
            .find(|m| m.value == SECONDARY_MODE_DIRECT_VALUE)
            .or_else(|| by_key("static"))
    } else {
        by_key(&resolved.key)
            .or_else(|| by_key("neon"))
            .or_else(|| {
                target_modes.iter().find(|m| {
                    matches!(
                        normalize_hardware_effect_key(&m.name).as_str(),
                        "rainbow" | "breathing"
                    )
                })
            })
            .or_else(|| by_key("static"))
    };
    Some(found.unwrap_or(first))
}

/// Acer HID Mode Key fallback (Static `2`, Breathing `4`, Neon `5`), matching C#
/// `MainViewModel.SyncedModeKeyModeFromKeyboardEffect`.
pub fn synced_mode_key_mode_from_keyboard_effect(effect_tag: &str) -> i32 {
    let tag = effect_tag.trim();
    if is_follow_keyboard_tag(tag) {
        return ModeKeyLighting::FOLLOW_OPERATING_MODE;
    }
    match hardware_keyboard_tag_value(tag) {
        Some(1) => 4,
        Some(n) if n >= 2 => 5,
        Some(_) => 2,
        None if is_software_keyboard_effect_tag(tag) && !is_static_software_keyboard_tag(tag) => 5,
        None => 2,
    }
}

/// EC Light Bar fallback, matching C# `MainViewModel.BuildSyncedLightBarSettings`.
pub fn synced_light_bar_mode_from_keyboard_effect(effect_tag: &str) -> i32 {
    let tag = effect_tag.trim();
    if is_follow_keyboard_tag(tag) {
        return ModeKeyLighting::FOLLOW_OPERATING_MODE;
    }
    match hardware_keyboard_tag_value(tag) {
        Some(1) => 1,
        Some(2) => 2,
        Some(3) => 4,
        Some(4) => 5,
        Some(5..=7) => 3,
        _ => SECONDARY_MODE_DIRECT_VALUE,
    }
}

/// Averages valid zone colors with truncating division, matching C#
/// `MainViewModel.AverageZoneHexColor`.
pub fn average_zone_hex_color(zone_hex: &[&str]) -> String {
    let (mut r, mut g, mut b, mut count) = (0u32, 0u32, 0u32, 0u32);
    for c in zone_hex.iter().filter_map(|hex| rgb_parse_hex(hex)) {
        r += u32::from(c.r);
        g += u32::from(c.g);
        b += u32::from(c.b);
        count += 1;
    }
    if count == 0 {
        return "#00AEC7".to_owned();
    }
    format!("#{:02X}{:02X}{:02X}", r / count, g / count, b / count)
}

/// Static and software keyboards average their zones. Other firmware effects
/// use the selected color, matching C# `ModeKeyColorFromKeyboardConfig`.
pub fn synced_secondary_color_hex(keyboard: &KeyboardLightingConfig) -> String {
    let tag = keyboard.effect_tag.trim();
    if is_static_keyboard_tag(tag) || is_software_keyboard_effect_tag(tag) {
        return average_zone_hex_color(&[
            &keyboard.zone1_color_hex,
            &keyboard.zone2_color_hex,
            &keyboard.zone3_color_hex,
            &keyboard.zone4_color_hex,
        ]);
    }
    if keyboard.selected_color_hex.trim().is_empty() {
        "#00E5FF".to_owned()
    } else {
        keyboard.selected_color_hex.clone()
    }
}

/// Hardware settings for a secondary device synced with the keyboard, matching C#
/// `MainViewModel.BuildSyncedDeviceSettings`. Modes come from the target's
/// discovered list, so the result never carries the `Sync with Keyboard` sentinel.
pub fn build_synced_device_settings(
    target: &LightingDeviceInfo,
    keyboard: &KeyboardLightingConfig,
    keyboard_modes: Option<&[LightingModeInfo]>,
) -> DeviceLightingConfig {
    let resolved = resolve_synced_target_mode(&target.modes, &keyboard.effect_tag, keyboard_modes);
    let is_light_bar = target.is_light_bar();
    let mode = resolved.map_or_else(
        || {
            if is_light_bar {
                synced_light_bar_mode_from_keyboard_effect(&keyboard.effect_tag)
            } else {
                synced_mode_key_mode_from_keyboard_effect(&keyboard.effect_tag)
            }
        },
        |m| m.value,
    );
    let supports_speed = resolved.map_or(mode > 0, |m| m.supports_speed);
    DeviceLightingConfig {
        enabled: keyboard.enabled,
        mode,
        brightness: if keyboard.enabled {
            keyboard.brightness.min(100)
        } else {
            0
        },
        speed: if supports_speed {
            keyboard.speed.min(100)
        } else {
            0
        },
        direction: resolved
            .filter(|m| m.direction_flags != 0)
            .and(keyboard.direction),
        color_hex: synced_secondary_color_hex(keyboard),
        individual_colors: false,
        sync_leds: is_light_bar,
        sync_with_keyboard: true,
        ..DeviceLightingConfig::default()
    }
}

/// Applies the Light Bar `Sync All LEDs` switch, matching C#
/// `MainViewModel.SyncAllBarLeds`: enabling copies the bar color to every saved LED.
pub fn apply_sync_all_bar_leds(entry: &mut DeviceLightingConfig, sync: bool) {
    entry.sync_leds = sync;
    if sync {
        for hex in entry.led_colors.values_mut() {
            hex.clone_from(&entry.color_hex);
        }
    }
}

fn lerp_rgb(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let channel = |u: u8, v: u8| {
        (f64::from(u) + (f64::from(v) - f64::from(u)) * t)
            .round_ties_even()
            .clamp(0.0, 255.0) as u8
    };
    Rgb::new(channel(a.r, b.r), channel(a.g, b.g), channel(a.b, b.b))
}

/// Spreads a gradient between the first and last Light Bar LEDs and turns off
/// `Sync All LEDs`, matching C# `MainViewModel.ApplyLightBarGradient`.
/// Returns `false` when the bar has fewer than two LEDs.
pub fn apply_light_bar_gradient(entry: &mut DeviceLightingConfig, led_count: usize) -> bool {
    const PREDATOR_TEAL: Rgb = Rgb::new(0x00, 0xAE, 0xC7);
    const SECONDARY_PINK: Rgb = Rgb::new(0xFF, 0x00, 0x80);
    if led_count < 2 {
        return false;
    }
    let last = led_count - 1;
    let led_color = |index: usize| {
        let saved = entry
            .individual_colors
            .then(|| entry.led_colors.get(&(index as i32)))
            .flatten();
        rgb_parse_hex(saved.unwrap_or(&entry.color_hex))
    };
    let start = led_color(0).unwrap_or(PREDATOR_TEAL);
    let mut end = led_color(last).unwrap_or(SECONDARY_PINK);
    if start == end {
        end = rgb_parse_hex(&entry.secondary_color_hex)
            .filter(|alt| *alt != start)
            .unwrap_or(SECONDARY_PINK);
    }
    entry.sync_leds = false;
    entry.individual_colors = true;
    for index in 0..=last {
        let c = lerp_rgb(start, end, index as f64 / last as f64);
        entry
            .led_colors
            .insert(index as i32, format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gates_color_wheel_paint_and_speed_by_effect_family() {
        let stat = keyboard_controls_visibility(KeyboardEffectKind::StaticColor, false, false);
        assert!(stat.show_fill_and_clear);
        assert!(stat.show_per_zone_brightness);
        assert!(!stat.show_auto_color_rainbow);

        let ripple = keyboard_controls_visibility(KeyboardEffectKind::RippleAcross, true, false);
        assert!(!ripple.show_fill_and_clear);
        assert!(ripple.show_auto_color_rainbow);
        assert!(ripple.show_color_wheel);
        assert!(!ripple.show_per_zone_brightness);

        let music = keyboard_controls_visibility(KeyboardEffectKind::MusicReactive, true, false);
        assert!(!music.show_colors_section);
        assert!(!music.show_speed_slider);
    }

    #[test]
    fn secondary_device_modes_include_all_verified_modes_and_gate_sync() {
        for device in [
            SecondaryDeviceKind::TurboKey,
            SecondaryDeviceKind::CoverLogo,
            SecondaryDeviceKind::BaseLogo,
            SecondaryDeviceKind::LightBar,
        ] {
            assert!(can_device_sync_with_keyboard(device));
            let with_sync = secondary_device_modes(device, true);
            assert!(
                with_sync
                    .iter()
                    .any(|m| m.kind == SecondaryLightingModeKind::FollowMode && m.label == "Mode")
            );
            assert!(with_sync.iter().any(|m| {
                m.kind == SecondaryLightingModeKind::SyncWithKeyboard
                    && m.label == "Sync with Keyboard"
            }));
            assert!(with_sync.iter().all(|m| m.label != "Off"));
            assert!(with_sync.iter().any(|m| m.label == "Static"));

            let without_sync = secondary_device_modes(device, false);
            assert!(
                !without_sync
                    .iter()
                    .any(|m| m.kind == SecondaryLightingModeKind::SyncWithKeyboard)
            );
        }

        let turbo = turbo_key_modes(true, None);
        for name in [
            "Static",
            "Breathing",
            "Neon",
            "Wave",
            "Shifting",
            "Zoom",
            "Meteor",
            "Twinkling",
        ] {
            assert!(
                turbo.iter().any(|m| m.label == name),
                "missing Turbo Key mode {name}"
            );
        }
        assert!(
            turbo
                .iter()
                .find(|m| m.value == 7)
                .is_some_and(|m| m.direction_flags == 0x06 && m.supports_direction),
            "Turbo/Mode key Wave should advertise keyboard-matching direction flags"
        );
        assert!(
            turbo
                .iter()
                .find(|m| m.value == 8)
                .is_some_and(|m| m.direction_flags == 0x02 && m.supports_direction),
            "Turbo/Mode key Shifting should advertise keyboard-matching direction flags"
        );
        // Mask with only Static (2 -> bit 1) and Breathing (4 -> bit 3).
        let masked = turbo_key_modes(false, Some((1 << 1) | (1 << 3)));
        assert_eq!(
            masked.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
            vec!["Mode", "Static", "Breathing"]
        );

        let darfon = cover_logo_modes(true, CoverLogoProtocol::DarfonUsb);
        assert_eq!(
            darfon.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
            vec!["Mode", "Sync with Keyboard", "Static", "Wave", "Neon"]
        );
        let ec_logo = cover_logo_modes(false, CoverLogoProtocol::EcLogo);
        assert_eq!(
            ec_logo.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
            vec!["Mode", "Static", "Breathing", "Neon"]
        );
        let base_logo = base_logo_modes(true);
        assert_eq!(
            base_logo
                .iter()
                .map(|m| m.label.as_str())
                .collect::<Vec<_>>(),
            vec!["Mode", "Sync with Keyboard", "Static", "Breathing", "Neon"]
        );

        let bar = light_bar_modes(true, true);
        for name in [
            "Static",
            "Breathing",
            "Neon",
            "Rainbow",
            "Wave",
            "Ripple",
            "Scanner",
            "Strobe",
            "Gradient",
            "Color Drift",
        ] {
            assert!(
                bar.iter().any(|m| m.label == name),
                "missing Light Bar mode {name}"
            );
        }
        for excluded in ["static", "custom", "animation"] {
            assert!(
                !bar.iter()
                    .any(|m| m.software_effect_id.as_deref() == Some(excluded)),
                "unexpected excluded Dynamic Bar effect {excluded}"
            );
        }
        assert!(!bar.iter().any(|m| m.label.contains("Colour")));
    }

    #[test]
    fn secondary_visibility_and_synced_mode_resolution_match_csharp() {
        let bar_modes = light_bar_modes(true, true);
        let static_bar = bar_modes.iter().find(|m| m.label == "Static").unwrap();
        let vis = secondary_controls_visibility(SecondaryDeviceKind::LightBar, static_bar, 8);
        assert!(vis.show_brightness);
        assert!(!vis.show_speed);
        assert!(vis.show_sync_all_leds);
        assert!(vis.show_individual_led_grid);
        assert!(vis.show_light_bar_gradient);
        assert!(vis.show_primary_color);

        let grad_bar = bar_modes
            .iter()
            .find(|m| m.software_effect_id.as_deref() == Some("gradient"))
            .unwrap();
        let grad_vis = secondary_controls_visibility(SecondaryDeviceKind::LightBar, grad_bar, 8);
        assert!(!grad_vis.show_speed);
        assert!(grad_vis.show_auto_color_toggle);
        assert!(grad_vis.show_primary_color);
        assert!(grad_vis.show_secondary_color);
        assert_eq!(grad_vis.color_slot_count, 4);

        let sync_bar = bar_modes
            .iter()
            .find(|m| m.kind == SecondaryLightingModeKind::SyncWithKeyboard)
            .unwrap();
        let sync_vis = secondary_controls_visibility(SecondaryDeviceKind::LightBar, sync_bar, 8);
        assert!(!sync_vis.show_brightness);
        assert!(!sync_vis.show_color_editor);

        // CoverLogo and BaseLogo both expose primary color when the mode supports it.
        let cover_ec = cover_logo_modes(false, CoverLogoProtocol::EcLogo);
        let cover_static = cover_ec.iter().find(|m| m.label == "Static").unwrap();
        let cover_breathing = cover_ec.iter().find(|m| m.label == "Breathing").unwrap();
        let cover_neon = cover_ec.iter().find(|m| m.label == "Neon").unwrap();
        assert!(
            secondary_controls_visibility(SecondaryDeviceKind::CoverLogo, cover_static, 1)
                .show_primary_color
        );
        assert!(
            secondary_controls_visibility(SecondaryDeviceKind::CoverLogo, cover_breathing, 1)
                .show_primary_color
        );
        assert!(
            !secondary_controls_visibility(SecondaryDeviceKind::CoverLogo, cover_neon, 1)
                .show_primary_color
        );
        let base_ec = base_logo_modes(false);
        let base_static = base_ec.iter().find(|m| m.label == "Static").unwrap();
        let base_breathing = base_ec.iter().find(|m| m.label == "Breathing").unwrap();
        let base_neon = base_ec.iter().find(|m| m.label == "Neon").unwrap();
        assert!(
            secondary_controls_visibility(SecondaryDeviceKind::BaseLogo, base_static, 1)
                .show_primary_color
        );
        assert!(
            secondary_controls_visibility(SecondaryDeviceKind::BaseLogo, base_breathing, 1)
                .show_primary_color
        );
        assert!(
            !secondary_controls_visibility(SecondaryDeviceKind::BaseLogo, base_neon, 1)
                .show_primary_color
        );

        assert_eq!(
            resolve_synced_secondary_mode_value(
                SecondaryDeviceKind::TurboKey,
                "MODE",
                CoverLogoProtocol::AllVerified
            ),
            SECONDARY_MODE_FOLLOW_VALUE
        );
        assert_eq!(
            resolve_synced_secondary_mode_value(
                SecondaryDeviceKind::TurboKey,
                "HW:1",
                CoverLogoProtocol::AllVerified
            ),
            4
        );
        assert_eq!(
            resolve_synced_secondary_mode_value(
                SecondaryDeviceKind::TurboKey,
                "HW:2",
                CoverLogoProtocol::AllVerified
            ),
            5
        );
        assert_eq!(
            resolve_synced_secondary_mode_value(
                SecondaryDeviceKind::TurboKey,
                "HW:3",
                CoverLogoProtocol::AllVerified
            ),
            7
        );
        assert_eq!(
            resolve_synced_secondary_mode_value(
                SecondaryDeviceKind::LightBar,
                "HW:0",
                CoverLogoProtocol::AllVerified
            ),
            SECONDARY_MODE_DIRECT_VALUE
        );
        assert_eq!(
            resolve_synced_secondary_mode_value(
                SecondaryDeviceKind::CoverLogo,
                "RS:rainbow",
                CoverLogoProtocol::DarfonUsb
            ),
            5
        );
    }

    fn mode(
        value: i32,
        name: &str,
        supports_speed: bool,
        direction_flags: u32,
    ) -> LightingModeInfo {
        LightingModeInfo {
            value,
            name: name.into(),
            supports_speed,
            supports_color: true,
            supports_random_colors: false,
            speed_min: 0,
            speed_max: 100,
            direction_flags,
            default_direction: 0,
        }
    }

    fn device(kind: &str, name: &str, modes: Vec<LightingModeInfo>) -> LightingDeviceInfo {
        LightingDeviceInfo {
            id: format!("{kind}-{name}"),
            name: name.into(),
            kind: kind.into(),
            leds: Vec::new(),
            modes,
            details: String::new(),
        }
    }

    fn keyboard(effect_tag: &str) -> KeyboardLightingConfig {
        KeyboardLightingConfig {
            enabled: true,
            brightness: 60,
            speed: 70,
            direction: Some(2),
            effect_tag: effect_tag.into(),
            selected_color_hex: "#112233".into(),
            zone1_color_hex: "#FF0000".into(),
            zone2_color_hex: "#00FF00".into(),
            zone3_color_hex: "#0000FF".into(),
            zone4_color_hex: "#000000".into(),
            ..KeyboardLightingConfig::default()
        }
    }

    #[test]
    fn synced_device_settings_resolve_target_modes_like_csharp() {
        let turbo = device(
            "Hotkey",
            "Mode Key",
            vec![
                mode(ModeKeyLighting::FOLLOW_OPERATING_MODE, "Mode", false, 0),
                mode(2, "Static", false, 0),
                mode(4, "Breathing", true, 0),
                mode(5, "Neon", true, 1),
            ],
        );
        let breathing = build_synced_device_settings(&turbo, &keyboard("hw:1"), None);
        assert_eq!(breathing.mode, 4);
        assert!(breathing.enabled && breathing.sync_with_keyboard);
        assert_eq!((breathing.brightness, breathing.speed), (60, 70));
        assert_eq!(breathing.direction, None);
        assert_eq!(breathing.color_hex, "#112233");
        assert!(!breathing.sync_leds && !breathing.individual_colors);

        // Software effects map to Neon and average the zone colors with truncation.
        let software = build_synced_device_settings(&turbo, &keyboard("wave"), None);
        assert_eq!(software.mode, 5);
        assert_eq!(software.direction, Some(2));
        assert_eq!(software.color_hex, "#3F3F3F");

        let static_kb = build_synced_device_settings(&turbo, &keyboard("static"), None);
        assert_eq!(static_kb.mode, 2);
        assert_eq!(static_kb.speed, 0);
        assert_eq!(static_kb.color_hex, "#3F3F3F");

        let follow = build_synced_device_settings(&turbo, &keyboard("MODE"), None);
        assert_eq!(follow.mode, ModeKeyLighting::FOLLOW_OPERATING_MODE);
        assert_eq!(follow.color_hex, "#112233");

        let mut disabled = keyboard("hw:1");
        disabled.enabled = false;
        let off = build_synced_device_settings(&turbo, &disabled, None);
        assert!(!off.enabled);
        assert_eq!(off.brightness, 0);
    }

    #[test]
    fn synced_device_settings_use_keyboard_mode_names_and_fallbacks() {
        let bar = device(
            "LightBar",
            "Dynamic Light Bar",
            vec![
                mode(SECONDARY_MODE_DIRECT_VALUE, "Static", false, 0),
                mode(3, "Wave", true, 3),
                mode(6, "Neon", true, 0),
            ],
        );
        let keyboard_modes = [mode(9, "Color Wave (Hardware)", true, 0)];
        let named = build_synced_device_settings(&bar, &keyboard("hw:9"), Some(&keyboard_modes));
        assert_eq!(named.mode, 3);
        assert_eq!(named.direction, Some(2));
        assert!(
            named.sync_leds,
            "Light Bar sync keeps every LED on one color"
        );
        // Values the keyboard does not advertise use the Acer zone mapping.
        let unadvertised = build_synced_device_settings(&bar, &keyboard("hw:3"), None);
        assert_eq!(unadvertised.mode, 3);
        let neon = build_synced_device_settings(&bar, &keyboard("hw:9"), None);
        assert_eq!(neon.mode, 6);
        let static_bar = build_synced_device_settings(&bar, &keyboard("hw:0"), None);
        assert_eq!(static_bar.mode, SECONDARY_MODE_DIRECT_VALUE);

        // Without discovered modes the EC bar and Mode Key fall back to fixed values.
        let ec_bar = device("LightBar", "Dynamic Light Bar", Vec::new());
        assert_eq!(
            build_synced_device_settings(&ec_bar, &keyboard("hw:3"), None).mode,
            4
        );
        let bare_static = build_synced_device_settings(&ec_bar, &keyboard("static"), None);
        assert_eq!(bare_static.mode, SECONDARY_MODE_DIRECT_VALUE);
        assert_eq!(bare_static.speed, 0);
        let hid_key = device("Hotkey", "Mode Key", Vec::new());
        assert_eq!(
            build_synced_device_settings(&hid_key, &keyboard("RS:wave"), None).mode,
            5
        );
        for settings in [named, unadvertised, neon, static_bar, bare_static] {
            assert_ne!(settings.mode, SECONDARY_MODE_SYNC_WITH_KEYBOARD_VALUE);
        }
    }

    #[test]
    fn keyboard_effect_tags_cover_rust_and_legacy_csharp_forms() {
        assert!(is_software_keyboard_effect_tag("wave"));
        assert!(is_software_keyboard_effect_tag("RS:wave"));
        assert!(is_software_keyboard_effect_tag("nitro-fire"));
        assert!(!is_software_keyboard_effect_tag("HW:3"));
        assert!(!is_software_keyboard_effect_tag("hw:3"));
        assert!(!is_software_keyboard_effect_tag("MODE"));
        assert!(!is_software_keyboard_effect_tag("static"));
        assert_eq!(synced_mode_key_mode_from_keyboard_effect("HW:1"), 4);
        assert_eq!(synced_mode_key_mode_from_keyboard_effect("HW:0"), 2);
        assert_eq!(synced_mode_key_mode_from_keyboard_effect("RS:static"), 2);
        assert_eq!(synced_mode_key_mode_from_keyboard_effect("RS:wave"), 5);
        assert_eq!(
            synced_mode_key_mode_from_keyboard_effect("MODE"),
            ModeKeyLighting::FOLLOW_OPERATING_MODE
        );
        assert_eq!(synced_light_bar_mode_from_keyboard_effect("HW:3"), 4);
        assert_eq!(synced_light_bar_mode_from_keyboard_effect("HW:6"), 3);
        assert_eq!(
            synced_light_bar_mode_from_keyboard_effect("RS:wave"),
            SECONDARY_MODE_DIRECT_VALUE
        );
        assert_eq!(
            normalize_hardware_effect_key("Color Wave (Hardware)"),
            "wave"
        );
        assert_eq!(
            normalize_hardware_effect_key("Static / Individual Keys"),
            "static"
        );
        assert_eq!(normalize_hardware_effect_key("Aurora"), "aurora");
        assert_eq!(average_zone_hex_color(&["not-a-color"]), "#00AEC7");
    }

    #[test]
    fn secondary_software_effects_are_only_offered_for_multi_led_light_bars() {
        let modes = [mode(SECONDARY_MODE_DIRECT_VALUE, "Static", false, 0)];
        let has_gradient = |options: &[SecondaryLightingModeOption]| {
            options
                .iter()
                .any(|o| o.software_effect_id.as_deref() == Some("gradient"))
        };
        let bar = discovered_secondary_modes_for(&modes, true);
        assert!(has_gradient(&bar));
        assert!(bar.iter().any(|o| o.value == SECONDARY_MODE_DIRECT_VALUE));
        let single_led = discovered_secondary_modes_for(&modes, false);
        assert!(!has_gradient(&single_led));
        assert!(single_led.iter().any(|o| o.value == SECONDARY_MODE_DIRECT_VALUE));
    }

    #[test]
    fn sync_all_bar_leds_copies_the_bar_color() {
        let mut entry = DeviceLightingConfig {
            color_hex: "#123456".into(),
            led_colors: [(0, "#000000".to_owned()), (1, "#FFFFFF".to_owned())].into(),
            ..Default::default()
        };
        apply_sync_all_bar_leds(&mut entry, false);
        assert!(!entry.sync_leds);
        assert_eq!(entry.led_colors[&1], "#FFFFFF");
        apply_sync_all_bar_leds(&mut entry, true);
        assert!(entry.sync_leds);
        assert!(entry.led_colors.values().all(|c| c == "#123456"));
    }

    #[test]
    fn light_bar_gradient_lerps_with_bankers_rounding() {
        let mut entry = DeviceLightingConfig {
            sync_leds: true,
            individual_colors: true,
            led_colors: [(0, "#000000".to_owned()), (2, "#810000".to_owned())].into(),
            ..Default::default()
        };
        assert!(apply_light_bar_gradient(&mut entry, 3));
        assert!(!entry.sync_leds && entry.individual_colors);
        // 0x81 / 2 = 64.5 rounds to even (C# Math.Round), not away from zero.
        assert_eq!(entry.led_colors[&1], "#400000");
        assert_eq!(entry.led_colors[&2], "#810000");

        // Equal endpoints fall back to the secondary color, then Secondary Pink.
        let mut uniform = DeviceLightingConfig {
            color_hex: "#00FF00".into(),
            secondary_color_hex: "#0000FF".into(),
            individual_colors: false,
            ..Default::default()
        };
        assert!(apply_light_bar_gradient(&mut uniform, 2));
        assert_eq!(uniform.led_colors[&0], "#00FF00");
        assert_eq!(uniform.led_colors[&1], "#0000FF");
        let mut same_secondary = DeviceLightingConfig {
            color_hex: "#00FF00".into(),
            secondary_color_hex: "#00FF00".into(),
            ..Default::default()
        };
        assert!(apply_light_bar_gradient(&mut same_secondary, 2));
        assert_eq!(same_secondary.led_colors[&1], "#FF0080");

        let mut single = DeviceLightingConfig::default();
        assert!(!apply_light_bar_gradient(&mut single, 1));
        assert_eq!(single, DeviceLightingConfig::default());
    }

    #[test]
    fn secondary_visibility_reports_direction_and_random_colors_flags() {
        let discovered = [
            mode(7, "Wave", true, 0x06),
            LightingModeInfo {
                value: 10,
                name: "Meteor".into(),
                supports_speed: true,
                supports_color: true,
                supports_random_colors: true,
                speed_min: 1,
                speed_max: 9,
                direction_flags: 0x02,
                default_direction: 1,
            },
        ];
        let options = discovered_secondary_modes(&discovered);
        let wave = options.iter().find(|o| o.value == 7).unwrap();
        let wave_vis = secondary_controls_visibility(SecondaryDeviceKind::TurboKey, wave, 1);
        assert!(wave_vis.show_speed);
        assert!(wave_vis.show_direction);
        assert!(!wave_vis.show_random_colors);

        let meteor = options.iter().find(|o| o.value == 10).unwrap();
        let meteor_vis = secondary_controls_visibility(SecondaryDeviceKind::TurboKey, meteor, 1);
        assert!(meteor_vis.show_speed);
        assert!(meteor_vis.show_direction);
        assert!(meteor_vis.show_random_colors);
    }

    #[test]
    fn color_cycle_is_treated_like_neon_for_primary_color() {
        let modes = [mode(3, "Color Cycle", true, 0)];
        let options = discovered_secondary_modes(&modes);
        let cycle = options.iter().find(|o| o.value == 3).unwrap();
        assert!(
            !secondary_controls_visibility(SecondaryDeviceKind::BaseLogo, cycle, 1)
                .show_primary_color
        );
        assert!(
            !secondary_controls_visibility(SecondaryDeviceKind::TurboKey, cycle, 1)
                .show_primary_color
        );
    }
}
