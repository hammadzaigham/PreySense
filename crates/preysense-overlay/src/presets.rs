//! Authentic overlay design presets derived from real-world RTSS (`.ovl`),
//! MangoHud (`MangoHud.conf` / `presets.conf`), CapFrameX, and Intel PresentMon
//! layouts (reference files archived locally in `.artifacts/dev/overlay-refs/`).
//!
//! Designs materialize into the existing HUD fields for v4 rollback. Version 5
//! can additionally remember only the values changed for each design.

use preysense_config::schema::{OverlayDesignOverride, OverlayOrientation, OverlayPreferences, OverlaySlot};
use preysense_contracts::OverlayTheme;

/// Canonical selectable overlay layout & style preset (12 designs, 3×4 gallery).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OverlayDesignPreset {
    #[default]
    PreySenseDefault,
    RtssClassic,
    MangoHudBar,
    MangoHudPanel,
    CapFrameXOledMinimal,
    PresentMonCard,
    DynamicIsland,
    LaptopMinibar,
    LaptopNotch,
    SlickSingleLine,
    SlickCompact,
    OverwatchStrip,
}

/// Ordered list of all 12 built-in overlay design presets.
pub const ALL_OVERLAY_DESIGN_PRESETS: [OverlayDesignPreset; 12] = [
    OverlayDesignPreset::PreySenseDefault,
    OverlayDesignPreset::RtssClassic,
    OverlayDesignPreset::MangoHudBar,
    OverlayDesignPreset::MangoHudPanel,
    OverlayDesignPreset::CapFrameXOledMinimal,
    OverlayDesignPreset::PresentMonCard,
    OverlayDesignPreset::DynamicIsland,
    OverlayDesignPreset::LaptopMinibar,
    OverlayDesignPreset::LaptopNotch,
    OverlayDesignPreset::SlickSingleLine,
    OverlayDesignPreset::SlickCompact,
    OverlayDesignPreset::OverwatchStrip,
];

/// Coupled metric entry specification inside a preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresetSlotSpec {
    pub cpu_metric: &'static str,
    pub gpu_metric: &'static str,
    pub show_graph: bool,
}

/// Immutable design specification describing one overlay preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayDesignSpec {
    pub preset: OverlayDesignPreset,
    pub id: &'static str,
    pub display_name: &'static str,
    pub source_inspiration: &'static str,
    pub scale_percent: u32,
    pub supports_background_opacity: bool,
    pub supports_corner_radius: bool,
    pub supports_orientation: bool,
    pub supports_headers: bool,
    pub supports_labels: bool,
    pub supports_graphs: bool,
    pub theme: OverlayTheme,
    pub orientation: OverlayOrientation,
    pub background_opacity_percent: u32,
    pub text_opacity_percent: u32,
    pub corner_radius_pixels: u32,
    pub show_fps: bool,
    pub show_cpu_metrics: bool,
    pub show_gpu_metrics: bool,
    pub show_headers: bool,
    pub show_labels: bool,
    pub entry_gap_pixels: u32,
    pub position_horizontal: &'static str,
    pub position_vertical: &'static str,
    pub slots: &'static [PresetSlotSpec],
}

const DEFAULT_SLOTS: &[PresetSlotSpec] = &[
    PresetSlotSpec {
        cpu_metric: "Usage",
        gpu_metric: "Usage",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Temperature",
        gpu_metric: "Temperature",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Effective Clock",
        gpu_metric: "Clock",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Voltage",
        gpu_metric: "Voltage",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Power",
        gpu_metric: "Power",
        show_graph: true,
    },
    PresetSlotSpec {
        cpu_metric: "Memory",
        gpu_metric: "Memory",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Memory Speed",
        gpu_metric: "Memory Speed",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Fan Speed",
        gpu_metric: "Fan Speed",
        show_graph: false,
    },
];

/// Classic RivaTuner / AdvancedModern (`BgndColor=80000000` -> ~50% black, sharp 0 px edges).
const RTSS_CLASSIC_SLOTS: &[PresetSlotSpec] = &[
    PresetSlotSpec {
        cpu_metric: "Usage",
        gpu_metric: "Usage",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Temperature",
        gpu_metric: "Temperature",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Effective Clock",
        gpu_metric: "Clock",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Power",
        gpu_metric: "Power",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Memory",
        gpu_metric: "Memory",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Fan Speed",
        gpu_metric: "Fan Speed",
        show_graph: false,
    },
];

/// MangoHud horizontal bar (`MangoHud.conf`: `background_alpha=0.55`, `round_corners=0`).
const MANGOHUD_BAR_SLOTS: &[PresetSlotSpec] = &[
    PresetSlotSpec {
        cpu_metric: "Usage",
        gpu_metric: "Usage",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Temperature",
        gpu_metric: "Temperature",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Effective Clock",
        gpu_metric: "Clock",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Power",
        gpu_metric: "Power",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Memory",
        gpu_metric: "Memory",
        show_graph: false,
    },
];

/// MangoHud vertical side panel with inline utilization & power sparklines.
const MANGOHUD_PANEL_SLOTS: &[PresetSlotSpec] = &[
    PresetSlotSpec {
        cpu_metric: "Usage",
        gpu_metric: "Usage",
        show_graph: true,
    },
    PresetSlotSpec {
        cpu_metric: "Temperature",
        gpu_metric: "Temperature",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Effective Clock",
        gpu_metric: "Clock",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Power",
        gpu_metric: "Power",
        show_graph: true,
    },
    PresetSlotSpec {
        cpu_metric: "Memory",
        gpu_metric: "Memory",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Fan Speed",
        gpu_metric: "Fan Speed",
        show_graph: false,
    },
];

/// CapFrameX OLED Minimal: transparent background preserving saved opacity, crisp outlines.
const OLED_MINIMAL_SLOTS: &[PresetSlotSpec] = &[
    PresetSlotSpec {
        cpu_metric: "Usage",
        gpu_metric: "Usage",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Temperature",
        gpu_metric: "Temperature",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Power",
        gpu_metric: "Power",
        show_graph: false,
    },
];

/// Intel PresentMon inspired analytical card with CPU/GPU traces and throttle reason readout.
const PRESENTMON_CARD_SLOTS: &[PresetSlotSpec] = &[
    PresetSlotSpec {
        cpu_metric: "Usage",
        gpu_metric: "Usage",
        show_graph: true,
    },
    PresetSlotSpec {
        cpu_metric: "Temperature",
        gpu_metric: "Temperature",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Effective Clock",
        gpu_metric: "Clock",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Voltage",
        gpu_metric: "Voltage",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Power",
        gpu_metric: "Power",
        show_graph: true,
    },
    PresetSlotSpec {
        cpu_metric: "Throttle Reason",
        gpu_metric: "PerfCap Reason",
        show_graph: false,
    },
];

/// Huffdee RTSS Laptop (`laptop_island.ovl`, `laptop_minibar.ovl`, `laptop_notch.ovl`):
/// focused CPU/GPU Temperature, Usage, Power + Framerate.
const HUFFDEE_LAPTOP_SLOTS: &[PresetSlotSpec] = &[
    PresetSlotSpec {
        cpu_metric: "Temperature",
        gpu_metric: "Temperature",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Usage",
        gpu_metric: "Usage",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Power",
        gpu_metric: "Power",
        show_graph: false,
    },
];

/// Slick Overlay (`SlickOverlay_Single_Line.ovl`): GPU/CPU Usage, Temp, Clock, Power, Memory.
const SLICK_LINE_SLOTS: &[PresetSlotSpec] = &[
    PresetSlotSpec {
        cpu_metric: "Usage",
        gpu_metric: "Usage",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Temperature",
        gpu_metric: "Temperature",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Effective Clock",
        gpu_metric: "Clock",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Power",
        gpu_metric: "Power",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Memory",
        gpu_metric: "Memory",
        show_graph: false,
    },
];

/// Slick Overlay (`SlickOverlay_Compact_2x2.ovl` / vertical): tight 4-row corner readout.
const SLICK_COMPACT_SLOTS: &[PresetSlotSpec] = &[
    PresetSlotSpec {
        cpu_metric: "Usage",
        gpu_metric: "Usage",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Temperature",
        gpu_metric: "Temperature",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Effective Clock",
        gpu_metric: "Clock",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Power",
        gpu_metric: "Power",
        show_graph: false,
    },
];

/// AdvancedGaming (`Overwatch.ovl`): compact top-left Ice-blue strip (FPS, Temp, Usage, Power).
const OVERWATCH_SLOTS: &[PresetSlotSpec] = &[
    PresetSlotSpec {
        cpu_metric: "Temperature",
        gpu_metric: "Temperature",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Usage",
        gpu_metric: "Usage",
        show_graph: false,
    },
    PresetSlotSpec {
        cpu_metric: "Power",
        gpu_metric: "Power",
        show_graph: false,
    },
];

const DEFAULT_DESIGN: OverlayDesignSpec = OverlayDesignSpec {
    preset: OverlayDesignPreset::PreySenseDefault,
    scale_percent: 100,
    supports_background_opacity: true,
    supports_corner_radius: true,
    supports_orientation: true,
    supports_headers: true,
    supports_labels: true,
    supports_graphs: true,
    id: "preysense_default",
    display_name: "PreySense Default",
    source_inspiration: "PreySense",
    theme: OverlayTheme::MatchApplication,
    orientation: OverlayOrientation::Horizontal,
    background_opacity_percent: 100,
    text_opacity_percent: 100,
    corner_radius_pixels: 6,
    show_fps: true,
    show_cpu_metrics: true,
    show_gpu_metrics: true,
    show_headers: true,
    show_labels: true,
    entry_gap_pixels: 6,
    position_horizontal: "Left",
    position_vertical: "Top",
    slots: DEFAULT_SLOTS,
};

/// Only the PreySense grid has automatic device bands. Explicit legacy and
/// imported designs keep their own visibility and sizing preferences.
pub fn is_preysense_grid(prefs: &OverlayPreferences) -> bool {
    prefs.active_preset.as_deref().is_none_or(|id| {
        id.eq_ignore_ascii_case(crate::studio::CLASSIC_PRESET_ID)
            || id.eq_ignore_ascii_case(DEFAULT_DESIGN.id)
    })
}

impl OverlayDesignPreset {
    pub const fn spec(self) -> OverlayDesignSpec {
        match self {
            Self::PreySenseDefault => DEFAULT_DESIGN,
            Self::RtssClassic => OverlayDesignSpec {
                preset: self,
                id: "rtss_classic",
                display_name: "RTSS Classic",
                source_inspiration: "RivaTuner / AdvancedModern.ovl",
                theme: OverlayTheme::Amber,
                orientation: OverlayOrientation::Vertical,
                background_opacity_percent: 50,
                text_opacity_percent: 100,
                corner_radius_pixels: 0,
                show_fps: true,
                show_cpu_metrics: true,
                show_gpu_metrics: true,
                show_headers: true,
                show_labels: true,
                entry_gap_pixels: 2,
                position_horizontal: "Left",
                position_vertical: "Top",
                slots: RTSS_CLASSIC_SLOTS,
                ..DEFAULT_DESIGN
            },
            Self::MangoHudBar => OverlayDesignSpec {
                preset: self,
                id: "mangohud_bar",
                display_name: "MangoHud Bar",
                source_inspiration: "MangoHud.conf",
                theme: OverlayTheme::Dark,
                orientation: OverlayOrientation::Horizontal,
                background_opacity_percent: 55,
                text_opacity_percent: 100,
                corner_radius_pixels: 0,
                show_fps: true,
                show_cpu_metrics: true,
                show_gpu_metrics: true,
                show_headers: true,
                show_labels: true,
                entry_gap_pixels: 8,
                position_horizontal: "Left",
                position_vertical: "Top",
                slots: MANGOHUD_BAR_SLOTS,
                supports_orientation: false,
                ..DEFAULT_DESIGN
            },
            Self::MangoHudPanel => OverlayDesignSpec {
                preset: self,
                id: "mangohud_panel",
                display_name: "MangoHud Panel",
                source_inspiration: "MangoHud.conf",
                theme: OverlayTheme::Grey,
                orientation: OverlayOrientation::Vertical,
                background_opacity_percent: 65,
                text_opacity_percent: 100,
                corner_radius_pixels: 4,
                show_fps: true,
                show_cpu_metrics: true,
                show_gpu_metrics: true,
                show_headers: true,
                show_labels: true,
                entry_gap_pixels: 3,
                position_horizontal: "Left",
                position_vertical: "Top",
                slots: MANGOHUD_PANEL_SLOTS,
                ..DEFAULT_DESIGN
            },
            Self::CapFrameXOledMinimal => OverlayDesignSpec {
                preset: self,
                id: "capframex_oled_minimal",
                display_name: "OLED Minimal",
                source_inspiration: "CapFrameX",
                theme: OverlayTheme::Minimal,
                orientation: OverlayOrientation::Horizontal,
                background_opacity_percent: 100,
                text_opacity_percent: 95,
                corner_radius_pixels: 0,
                show_fps: true,
                show_cpu_metrics: true,
                show_gpu_metrics: true,
                show_headers: false,
                show_labels: false,
                entry_gap_pixels: 10,
                position_horizontal: "Left",
                position_vertical: "Top",
                slots: OLED_MINIMAL_SLOTS,
                supports_background_opacity: false,
                supports_corner_radius: false,
                supports_headers: false,
                supports_labels: false,
                supports_graphs: false,
                ..DEFAULT_DESIGN
            },
            Self::PresentMonCard => OverlayDesignSpec {
                preset: self,
                id: "presentmon_card",
                display_name: "PresentMon Card",
                source_inspiration: "Intel PresentMon",
                theme: OverlayTheme::Ice,
                orientation: OverlayOrientation::Vertical,
                background_opacity_percent: 82,
                text_opacity_percent: 100,
                corner_radius_pixels: 8,
                show_fps: true,
                show_cpu_metrics: true,
                show_gpu_metrics: true,
                show_headers: true,
                show_labels: true,
                entry_gap_pixels: 4,
                position_horizontal: "Left",
                position_vertical: "Top",
                slots: PRESENTMON_CARD_SLOTS,
                ..DEFAULT_DESIGN
            },
            Self::DynamicIsland => OverlayDesignSpec {
                preset: self,
                id: "dynamic_island",
                display_name: "Dynamic Island",
                source_inspiration: "Huffdee laptop_island.ovl",
                theme: OverlayTheme::Dark,
                orientation: OverlayOrientation::Horizontal,
                background_opacity_percent: 82,
                text_opacity_percent: 100,
                corner_radius_pixels: 16,
                show_fps: true,
                show_cpu_metrics: true,
                show_gpu_metrics: true,
                show_headers: true,
                show_labels: false,
                entry_gap_pixels: 8,
                position_horizontal: "Center",
                position_vertical: "Top",
                slots: HUFFDEE_LAPTOP_SLOTS,
                supports_orientation: false,
                supports_labels: false,
                supports_graphs: false,
                ..DEFAULT_DESIGN
            },
            Self::LaptopMinibar => OverlayDesignSpec {
                preset: self,
                id: "laptop_minibar",
                display_name: "Minibar",
                source_inspiration: "Huffdee laptop_minibar.ovl",
                theme: OverlayTheme::Dark,
                orientation: OverlayOrientation::Horizontal,
                background_opacity_percent: 68,
                text_opacity_percent: 100,
                corner_radius_pixels: 10,
                show_fps: true,
                show_cpu_metrics: true,
                show_gpu_metrics: true,
                show_headers: false,
                show_labels: false,
                entry_gap_pixels: 6,
                position_horizontal: "Left",
                position_vertical: "Top",
                slots: HUFFDEE_LAPTOP_SLOTS,
                supports_orientation: false,
                supports_headers: false,
                supports_labels: false,
                supports_graphs: false,
                ..DEFAULT_DESIGN
            },
            Self::LaptopNotch => OverlayDesignSpec {
                preset: self,
                id: "laptop_notch",
                display_name: "Notch",
                source_inspiration: "Huffdee laptop_notch.ovl",
                theme: OverlayTheme::Dark,
                orientation: OverlayOrientation::Horizontal,
                background_opacity_percent: 90,
                text_opacity_percent: 100,
                corner_radius_pixels: 12,
                show_fps: true,
                show_cpu_metrics: true,
                show_gpu_metrics: true,
                show_headers: true,
                show_labels: false,
                entry_gap_pixels: 7,
                position_horizontal: "Center",
                position_vertical: "Top",
                slots: HUFFDEE_LAPTOP_SLOTS,
                supports_orientation: false,
                supports_labels: false,
                supports_graphs: false,
                ..DEFAULT_DESIGN
            },
            Self::SlickSingleLine => OverlayDesignSpec {
                preset: self,
                id: "slick_single_line",
                display_name: "Slick Line",
                source_inspiration: "SlickOverlay_Single_Line.ovl",
                theme: OverlayTheme::Nord,
                orientation: OverlayOrientation::Horizontal,
                background_opacity_percent: 58,
                text_opacity_percent: 100,
                corner_radius_pixels: 8,
                show_fps: true,
                show_cpu_metrics: true,
                show_gpu_metrics: true,
                show_headers: true,
                show_labels: false,
                entry_gap_pixels: 8,
                position_horizontal: "Center",
                position_vertical: "Top",
                slots: SLICK_LINE_SLOTS,
                supports_orientation: false,
                supports_labels: false,
                supports_graphs: false,
                ..DEFAULT_DESIGN
            },
            Self::SlickCompact => OverlayDesignSpec {
                preset: self,
                id: "slick_compact",
                display_name: "Slick Compact",
                source_inspiration: "SlickOverlay_Compact_2x2.ovl",
                theme: OverlayTheme::Nord,
                orientation: OverlayOrientation::Vertical,
                background_opacity_percent: 72,
                text_opacity_percent: 100,
                corner_radius_pixels: 6,
                show_fps: true,
                show_cpu_metrics: true,
                show_gpu_metrics: true,
                show_headers: true,
                show_labels: true,
                entry_gap_pixels: 3,
                position_horizontal: "Right",
                position_vertical: "Top",
                slots: SLICK_COMPACT_SLOTS,
                ..DEFAULT_DESIGN
            },
            Self::OverwatchStrip => OverlayDesignSpec {
                preset: self,
                id: "overwatch_strip",
                display_name: "Overwatch Strip",
                source_inspiration: "AdvancedGaming Overwatch.ovl",
                theme: OverlayTheme::Ice,
                orientation: OverlayOrientation::Horizontal,
                background_opacity_percent: 75,
                text_opacity_percent: 100,
                corner_radius_pixels: 2,
                show_fps: true,
                show_cpu_metrics: true,
                show_gpu_metrics: true,
                show_headers: true,
                show_labels: false,
                entry_gap_pixels: 6,
                position_horizontal: "Left",
                position_vertical: "Top",
                slots: OVERWATCH_SLOTS,
                supports_orientation: false,
                supports_labels: false,
                supports_graphs: false,
                ..DEFAULT_DESIGN
            },
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let trimmed = id.trim();
        ALL_OVERLAY_DESIGN_PRESETS
            .iter()
            .copied()
            .find(|p| p.spec().id.eq_ignore_ascii_case(trimmed))
    }

    /// Returns the matching preset if `prefs` matches all visual fields and slot metrics.
    pub fn detect_from(prefs: &OverlayPreferences) -> Option<Self> {
        ALL_OVERLAY_DESIGN_PRESETS.iter().copied().find(|preset| {
            let s = preset.spec();
            let opacity_matches = s.theme == OverlayTheme::Minimal
                || prefs.background_opacity_percent == s.background_opacity_percent;
            prefs.theme == s.theme
                && prefs.orientation == s.orientation
                && opacity_matches
                && prefs.text_opacity_percent == s.text_opacity_percent
                && prefs.corner_radius_pixels == s.corner_radius_pixels
                && prefs.show_fps == s.show_fps
                && prefs.show_cpu_metrics == s.show_cpu_metrics
                && prefs.show_gpu_metrics == s.show_gpu_metrics
                && prefs.show_headers == s.show_headers
                && prefs.show_labels == s.show_labels
                && prefs.entry_gap_pixels == s.entry_gap_pixels
                && s.matches_slots(&prefs.slots)
        })
    }

    /// Legacy gallery application keeps the user's global scale.
    pub fn apply_to(self, prefs: &mut OverlayPreferences) {
        let ov = OverlayDesignOverride {
            scale_percent: Some(prefs.scale_percent),
            ..Default::default()
        };
        let saved_opacity = prefs.background_opacity_percent;
        self.apply_with_override(prefs, Some(&ov), saved_opacity);
    }

    /// Materialize a design without changing enablement, saved designs, or the
    /// selected id (which may identify a custom preset based on this design).
    pub fn apply_with_override(
        self,
        target: &mut OverlayPreferences,
        ov: Option<&OverlayDesignOverride>,
        saved_opacity: u32,
    ) {
        let s = self.spec();
        let defaults = OverlayDesignOverride::default();
        let ov = ov.unwrap_or(&defaults);
        target.theme = ov.theme.unwrap_or(s.theme);
        target.scale_percent = ov.scale_percent.unwrap_or(s.scale_percent);
        target.background_opacity_percent = if !s.supports_background_opacity || target.theme == OverlayTheme::Minimal {
            saved_opacity
        } else {
            ov.background_opacity_percent.unwrap_or(s.background_opacity_percent)
        };
        target.text_opacity_percent = ov.text_opacity_percent.unwrap_or(s.text_opacity_percent);
        target.corner_radius_pixels = ov.corner_radius_pixels.filter(|_| s.supports_corner_radius).unwrap_or(s.corner_radius_pixels);
        target.show_fps = ov.show_fps.unwrap_or(s.show_fps);
        target.show_cpu_metrics = ov.show_cpu_metrics.unwrap_or(s.show_cpu_metrics);
        target.show_gpu_metrics = ov.show_gpu_metrics.unwrap_or(s.show_gpu_metrics);
        target.show_headers = ov.show_headers.filter(|_| s.supports_headers).unwrap_or(s.show_headers);
        target.show_labels = ov.show_labels.filter(|_| s.supports_labels).unwrap_or(s.show_labels);
        target.entry_gap_pixels = ov.entry_gap_pixels.unwrap_or(s.entry_gap_pixels);
        target.orientation = ov.orientation.filter(|_| s.supports_orientation).unwrap_or(s.orientation);
        // Position belongs to the HUD, including a saved corner anchor. Only
        // layouts designed for the center should move it when selected.
        if s.position_horizontal == "Center" {
            target.position_horizontal = s.position_horizontal.into();
            target.position_vertical = s.position_vertical.into();
            target.anchor = -1;
        }
        if let Some(slots) = &ov.slots {
            target.slots.clone_from(slots);
            target.normalize_slots();
            if !s.supports_graphs {
                for slot in &mut target.slots {
                    slot.show_graph = false;
                }
            }
        } else {
            target.slots = s.slots.iter().enumerate().map(|(i, slot)| OverlaySlot {
                row: Some(0),
                column: Some(i as i32),
                cpu_metric: slot.cpu_metric.to_owned(),
                gpu_metric: slot.gpu_metric.to_owned(),
                show_graph: slot.show_graph,
            }).collect();
            target.columns = target.slots.len() as u32;
            target.rows = 2;
        }
        target.ensure_device_metrics_visible();
    }

    /// Capture only editable differences, keeping the shared opacity out of Minimal.
    pub fn compute_sparse_override(self, current: &OverlayPreferences) -> OverlayDesignOverride {
        let s = self.spec();
        OverlayDesignOverride {
            show_background_shading: None,
            theme: (current.theme != s.theme).then_some(current.theme),
            scale_percent: (current.scale_percent != s.scale_percent).then_some(current.scale_percent),
            background_opacity_percent: (s.supports_background_opacity && current.theme != OverlayTheme::Minimal
                && current.background_opacity_percent != s.background_opacity_percent).then_some(current.background_opacity_percent),
            text_opacity_percent: (current.text_opacity_percent != s.text_opacity_percent).then_some(current.text_opacity_percent),
            corner_radius_pixels: (s.supports_corner_radius && current.corner_radius_pixels != s.corner_radius_pixels).then_some(current.corner_radius_pixels),
            show_fps: (current.show_fps != s.show_fps).then_some(current.show_fps),
            show_cpu_metrics: (current.show_cpu_metrics != s.show_cpu_metrics).then_some(current.show_cpu_metrics),
            show_gpu_metrics: (current.show_gpu_metrics != s.show_gpu_metrics).then_some(current.show_gpu_metrics),
            show_headers: (s.supports_headers && current.show_headers != s.show_headers).then_some(current.show_headers),
            show_labels: (s.supports_labels && current.show_labels != s.show_labels).then_some(current.show_labels),
            entry_gap_pixels: (current.entry_gap_pixels != s.entry_gap_pixels).then_some(current.entry_gap_pixels),
            position_horizontal: None,
            position_vertical: None,
            orientation: (s.supports_orientation && current.orientation != s.orientation).then_some(current.orientation),
            slots: (!s.matches_slots(&current.slots)).then(|| {
                let mut slots = current.slots.clone();
                if !s.supports_graphs {
                    for slot in &mut slots {
                        slot.show_graph = false;
                    }
                }
                slots
            }),
        }
    }
}

impl OverlayDesignSpec {
    fn matches_slots(&self, slots: &[OverlaySlot]) -> bool {
        slots.len() == self.slots.len() && slots.iter().zip(self.slots).all(|(a, b)| {
            a.cpu_metric == b.cpu_metric && a.gpu_metric == b.gpu_metric
                && (!self.supports_graphs || a.show_graph == b.show_graph)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_presets_have_unique_ids_valid_ranges_and_round_trip_detect() {
        let mut seen = std::collections::HashSet::new();
        for preset in ALL_OVERLAY_DESIGN_PRESETS {
            let spec = preset.spec();
            assert!(seen.insert(spec.id), "duplicate preset id {}", spec.id);
            assert!(spec.background_opacity_percent <= 100);
            assert!(spec.text_opacity_percent <= 100);
            assert!(spec.corner_radius_pixels <= 16);
            assert!(spec.entry_gap_pixels <= 24);
            assert!(!spec.slots.is_empty() && spec.slots.len() <= 8);
            assert_eq!(OverlayDesignPreset::from_id(spec.id), Some(preset));

            let mut prefs = OverlayPreferences {
                enabled: true,
                scale_percent: 135,
                background_opacity_percent: 77,
                ..Default::default()
            };
            preset.apply_to(&mut prefs);
            assert!(prefs.enabled);
            assert_eq!(prefs.scale_percent, 135);
            assert_eq!(prefs.theme, spec.theme);
            assert_eq!(prefs.orientation, spec.orientation);
            assert_eq!(prefs.slots.len(), spec.slots.len());
            if spec.theme == OverlayTheme::Minimal {
                assert_eq!(prefs.background_opacity_percent, 77);
            }
            assert_eq!(OverlayDesignPreset::detect_from(&prefs), Some(preset));
        }
    }

    #[test]
    fn design_switches_round_trip_sparse_changes_and_preserve_minimal_opacity() {
        let mut prefs = OverlayPreferences::default();
        for preset in ALL_OVERLAY_DESIGN_PRESETS {
            preset.apply_with_override(&mut prefs, None, 42);
            assert!(preset.compute_sparse_override(&prefs).is_empty());
        }
        let panel = OverlayDesignPreset::MangoHudPanel;
        panel.apply_with_override(&mut prefs, None, 42);
        prefs.scale_percent = 140;
        prefs.show_gpu_metrics = false;
        prefs.slots[0].show_graph = false;
        let ov = panel.compute_sparse_override(&prefs);
        assert_eq!(ov, OverlayDesignOverride {
            scale_percent: Some(140),
            show_gpu_metrics: Some(false),
            slots: Some(prefs.slots.clone()),
            ..Default::default()
        });
        let expected = prefs.clone();
        let minimal = OverlayDesignPreset::CapFrameXOledMinimal;
        minimal.apply_with_override(&mut prefs, None, 42);
        assert_eq!(prefs.scale_percent, 100);
        assert_eq!(prefs.background_opacity_percent, 42);
        assert!(minimal.compute_sparse_override(&prefs).is_empty());
        panel.apply_with_override(&mut prefs, Some(&ov), 42);
        assert_eq!(prefs, expected);
    }

    #[test]
    fn fixed_designs_ignore_inapplicable_changes() {
        use OverlayDesignPreset::*;
        let mut prefs = OverlayPreferences::default();
        let ov = OverlayDesignOverride {
            orientation: Some(OverlayOrientation::Vertical),
            corner_radius_pixels: Some(9),
            background_opacity_percent: Some(80),
            ..Default::default()
        };
        for preset in [DynamicIsland, LaptopMinibar, LaptopNotch, SlickSingleLine, OverwatchStrip, MangoHudBar] {
            assert!(!preset.spec().supports_orientation);
            preset.apply_with_override(&mut prefs, Some(&ov), 42);
            assert_eq!(prefs.orientation, OverlayOrientation::Horizontal);
        }
        CapFrameXOledMinimal.apply_with_override(&mut prefs, Some(&ov), 42);
        assert_eq!(prefs.background_opacity_percent, 42);
        assert_eq!(prefs.corner_radius_pixels, 0);
    }

    #[test]
    fn default_preset_matches_schema_defaults() {
        let schema_default = OverlayPreferences::default();
        assert_eq!(
            OverlayDesignPreset::detect_from(&schema_default),
            Some(OverlayDesignPreset::PreySenseDefault)
        );
    }
}
