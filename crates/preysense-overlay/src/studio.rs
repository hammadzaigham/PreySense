//! Declarative Overlay Studio v1 layouts and interchangeable RGBA palettes.
//!
//! Safety and efficiency contracts:
//! - Hostile-input validation enforces `preset_version == 1`, `deny_unknown_fields`,
//!   bounded dimensions (`1..=2048` DIP), element count (`1..=256`), finite bounds,
//!   font sizes (`6..=72`), valid graph ranges (`min < max`), and canonical metric IDs.
//! - Zero executable scripts, hardware writes, DLL paths, or shell commands in presets.
//! - `StudioPreset::demand()` derives exact telemetry/ETW/dGPU/battery demand solely
//!   from active `metric`, `bar`, and `graph` nodes (e.g., `01-fps-lite` and
//!   `08-portable-power` have `gpu_sensors == false` so they never wake an idle dGPU).
//! - Unavailable readings always render as `—` (em dash U+2014), never synthetic values.
//! - `battery_discharge` reports magnitude (`W`) only when actually discharging.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use preysense_config::schema::OverlayPreferences;
use preysense_contracts::{OverlayTheme, TemperatureUnit};
use serde::de::{self, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::config::OverlayTelemetrySelection;
use crate::telemetry::{OverlayTelemetrySnapshot, UNAVAILABLE_TEXT};
use crate::themes::RgbaColor;

/// Supported declarative preset schema version.
pub const STUDIO_PRESET_VERSION: u32 = 1;
/// Maximum canvas width/height allowed in DIPs.
pub const MAX_STUDIO_CANVAS_DIP: f32 = 2048.0;
/// Maximum element count permitted in a single preset.
pub const MAX_STUDIO_ELEMENTS: usize = 256;
/// Maximum size of an imported UTF-8 preset, including whitespace.
pub const MAX_STUDIO_JSON_BYTES: usize = 64 * 1024;
/// Standard 60 FPS frame-budget reference line (ms).
pub const FRAME_BUDGET_60FPS_MS: f32 = 16.67;
/// Fixed-capacity per-metric rolling history size (covers up to 120 s at 1 Hz with zero heap churn).
pub const STUDIO_HISTORY_CAPACITY: usize = 128;

/// Computes 0-anchored auto-scaling graph bounds `(0.0, top)` with 15% spike headroom.
///
/// Ignores non-finite and negative samples. When no valid sample exists, returns
/// `(0.0, fallback_max.max(4.0))`, or `(0.0, 16.0)` when `fallback_max` is non-positive
/// or non-finite.
pub fn compute_auto_graph_bounds(samples: &[f32], fallback_max: f32) -> (f32, f32) {
    let mut max_v = 0.0f32;
    let mut has_valid = false;
    for &s in samples {
        if s.is_finite() && s >= 0.0 {
            if !has_valid || s > max_v {
                max_v = s;
            }
            has_valid = true;
        }
    }
    if !has_valid {
        let fb = if fallback_max.is_finite() && fallback_max > 0.0 {
            fallback_max.max(4.0)
        } else {
            16.0
        };
        return (0.0, fb);
    }
    let raw_top = (f64::from(max_v) * 1.15).max(1.0);
    if !raw_top.is_finite() {
        return (0.0, 200.0);
    }
    let raw_top = raw_top as f32;
    const NICE_CEILINGS: [f32; 18] = [
        2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 16.0, 20.0, 25.0, 33.0, 40.0, 50.0, 66.0, 80.0, 100.0,
        125.0, 150.0, 200.0,
    ];
    let top = NICE_CEILINGS
        .iter()
        .copied()
        .find(|&c| c >= raw_top)
        .unwrap_or_else(|| {
            let ceil = (f64::from(raw_top) / 50.0).ceil() * 50.0;
            if ceil.is_finite() && ceil <= f64::from(f32::MAX) {
                ceil as f32
            } else {
                200.0
            }
        });
    (0.0, top)
}

/// Extra-map key storing an explicit `StudioThemeId` override inside `OverlayPreferences::extra`.
pub const STUDIO_THEME_EXTRA_KEY: &str = "StudioThemeId";
/// Extra-map key storing an optional Studio opacity override (`0..=100`) inside `OverlayPreferences::extra`.
pub const STUDIO_OPACITY_EXTRA_KEY: &str = "StudioOpacityPercent";
/// Extra-map key storing an imported declarative Studio JSON preset inside `OverlayPreferences::extra`.
pub const STUDIO_PRESET_JSON_EXTRA_KEY: &str = "StudioPresetJson";
/// Action/ID prefix identifying a Studio layout preset (`"studio:<id>"`).
pub const STUDIO_PRESET_PREFIX: &str = "studio:";
/// Action prefix identifying a Studio palette selection (`"studio-theme:<id>"`).
pub const STUDIO_THEME_ACTION_PREFIX: &str = "studio-theme:";
/// Canonical `active_preset` value selecting Classic Custom Grid coupled-slot mode.
pub const CLASSIC_PRESET_ID: &str = "classic";

mod layouts;

/// Interchangeable Studio color palette identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioThemeId {
    #[default]
    Carbon,
    Minimal,
    Studio,
    Amber,
    Terminal,
    Aurora,
    Contrast,
    Paper,
    Pill,
    Obsidian,
    Frost,
    Clear,
}

impl StudioThemeId {
    pub const ALL: [Self; 12] = [
        Self::Pill,
        Self::Carbon,
        Self::Minimal,
        Self::Studio,
        Self::Amber,
        Self::Terminal,
        Self::Aurora,
        Self::Contrast,
        Self::Paper,
        Self::Obsidian,
        Self::Frost,
        Self::Clear,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Carbon => "carbon",
            Self::Minimal => "minimal",
            Self::Studio => "studio",
            Self::Amber => "amber",
            Self::Terminal => "terminal",
            Self::Aurora => "aurora",
            Self::Contrast => "contrast",
            Self::Paper => "paper",
            Self::Pill => "pill",
            Self::Obsidian => "obsidian",
            Self::Frost => "frost",
            Self::Clear => "clear",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Carbon => "Carbon",
            Self::Minimal => "Minimal",
            Self::Studio => "Studio",
            Self::Amber => "Amber",
            Self::Terminal => "Terminal",
            Self::Aurora => "Aurora",
            Self::Contrast => "Contrast",
            Self::Paper => "Paper",
            Self::Pill => "Pill",
            Self::Obsidian => "Obsidian",
            Self::Frost => "Frost",
            Self::Clear => "Clear",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        Self::ALL
            .into_iter()
            .find(|t| t.as_str().eq_ignore_ascii_case(trimmed))
    }
}

/// Semantic color token referenced by declarative preset elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioColorRole {
    Bg,
    Panel,
    Line,
    Text,
    Muted,
    Accent,
    Cpu,
    Gpu,
}

/// Resolved RGBA palette loaded from `themes.json` (colors use `#RRGGBB` or `#RRGGBBAA`, alpha last).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StudioPalette {
    pub bg: RgbaColor,
    pub panel: RgbaColor,
    pub line: RgbaColor,
    pub text: RgbaColor,
    pub muted: RgbaColor,
    pub accent: RgbaColor,
    pub cpu: RgbaColor,
    pub gpu: RgbaColor,
}

impl StudioPalette {
    pub const fn color(self, role: StudioColorRole) -> RgbaColor {
        match role {
            StudioColorRole::Bg => self.bg,
            StudioColorRole::Panel => self.panel,
            StudioColorRole::Line => self.line,
            StudioColorRole::Text => self.text,
            StudioColorRole::Muted => self.muted,
            StudioColorRole::Accent => self.accent,
            StudioColorRole::Cpu => self.cpu,
            StudioColorRole::Gpu => self.gpu,
        }
    }
}

/// Parses `#RRGGBB` or `#RRGGBBAA` (alpha last) strictly.
pub fn parse_studio_hex_rgba(raw: &str) -> Option<RgbaColor> {
    let hex = raw.trim().strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(RgbaColor::new(r, g, b, 255))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some(RgbaColor::new(r, g, b, a))
        }
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStudioPalette {
    bg: String,
    panel: String,
    line: String,
    text: String,
    muted: String,
    accent: String,
    cpu: String,
    gpu: String,
}

impl RawStudioPalette {
    fn parse(self, id: &str) -> Result<StudioPalette, StudioPresetError> {
        let p = |field: &'static str, v: &str| {
            parse_studio_hex_rgba(v).ok_or_else(|| {
                StudioPresetError::Invalid(format!("theme '{id}' has invalid {field} color '{v}'"))
            })
        };
        Ok(StudioPalette {
            bg: p("bg", &self.bg)?,
            panel: p("panel", &self.panel)?,
            line: p("line", &self.line)?,
            text: p("text", &self.text)?,
            muted: p("muted", &self.muted)?,
            accent: p("accent", &self.accent)?,
            cpu: p("cpu", &self.cpu)?,
            gpu: p("gpu", &self.gpu)?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioAnchor {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl StudioAnchor {
    /// Only centered designs opt into repositioning on selection.
    pub const fn is_centered(self) -> bool {
        matches!(self, Self::TopCenter | Self::BottomCenter)
    }

    pub fn apply_on_selection(self, prefs: &mut OverlayPreferences) {
        if self.is_centered() {
            prefs.position_horizontal = self.horizontal_str().into();
            prefs.position_vertical = self.vertical_str().into();
            prefs.anchor = -1;
        } else if prefs.position_horizontal.eq_ignore_ascii_case("Center") {
            // Non-centered side layouts must not stay stuck centered after a centered preset.
            prefs.position_horizontal = self.horizontal_str().into();
            prefs.anchor = -1;
        }
    }

    pub const fn horizontal_str(self) -> &'static str {
        match self {
            Self::TopLeft | Self::BottomLeft => "Left",
            Self::TopCenter | Self::BottomCenter => "Center",
            Self::TopRight | Self::BottomRight => "Right",
        }
    }

    pub const fn vertical_str(self) -> &'static str {
        match self {
            Self::TopLeft | Self::TopCenter | Self::TopRight => "Top",
            Self::BottomLeft | Self::BottomCenter | Self::BottomRight => "Bottom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioTextWeight {
    Regular,
    Semibold,
    Bold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioTextAlign {
    /// Both coordinates specify the center of the text box.
    Center,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioUnavailablePolicy {
    Dash,
}

/// Canonical metric IDs supported by Overlay Studio v1 presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StudioMetricId {
    #[serde(rename = "fps")]
    Fps,
    #[serde(rename = "frame_ms")]
    FrameMs,
    #[serde(rename = "frame_ms_avg")]
    FrameMsAvg,
    #[serde(rename = "fps_avg")]
    FpsAvg,
    #[serde(rename = "fps_1low")]
    Fps1Low,
    #[serde(rename = "fps_01low")]
    Fps01Low,
    #[serde(rename = "gpu_load")]
    GpuLoad,
    #[serde(rename = "gpu_temp")]
    GpuTemp,
    #[serde(rename = "gpu_power")]
    GpuPower,
    #[serde(rename = "gpu_clock")]
    GpuClock,
    #[serde(rename = "cpu_load")]
    CpuLoad,
    #[serde(rename = "cpu_temp")]
    CpuTemp,
    #[serde(rename = "cpu_power")]
    CpuPower,
    #[serde(rename = "cpu_clock")]
    CpuClock,
    #[serde(rename = "vram_used")]
    VramUsed,
    #[serde(rename = "ram_used")]
    RamUsed,
    #[serde(rename = "cpu_fan")]
    CpuFan,
    #[serde(rename = "gpu_fan")]
    GpuFan,
    #[serde(rename = "battery_percent")]
    BatteryPercent,
    #[serde(rename = "battery_discharge")]
    BatteryDischarge,
    #[serde(rename = "ram_used_mb")]
    RamUsedMb,
}

impl StudioMetricId {
    pub const COUNT: usize = 21;

    pub const ALL: [Self; Self::COUNT] = [
        Self::Fps,
        Self::FrameMs,
        Self::FrameMsAvg,
        Self::FpsAvg,
        Self::Fps1Low,
        Self::Fps01Low,
        Self::GpuLoad,
        Self::GpuTemp,
        Self::GpuPower,
        Self::GpuClock,
        Self::CpuLoad,
        Self::CpuTemp,
        Self::CpuPower,
        Self::CpuClock,
        Self::VramUsed,
        Self::RamUsed,
        Self::CpuFan,
        Self::GpuFan,
        Self::BatteryPercent,
        Self::BatteryDischarge,
        Self::RamUsedMb,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Fps => 0,
            Self::FrameMs => 1,
            Self::FpsAvg => 2,
            Self::Fps1Low => 3,
            Self::Fps01Low => 4,
            Self::GpuLoad => 5,
            Self::GpuTemp => 6,
            Self::GpuPower => 7,
            Self::GpuClock => 8,
            Self::CpuLoad => 9,
            Self::CpuTemp => 10,
            Self::CpuPower => 11,
            Self::CpuClock => 12,
            Self::VramUsed => 13,
            Self::RamUsed => 14,
            Self::CpuFan => 15,
            Self::GpuFan => 16,
            Self::BatteryPercent => 17,
            Self::BatteryDischarge => 18,
            Self::RamUsedMb => 19,
            Self::FrameMsAvg => 20,
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Fps => "FPS",
            Self::FrameMs => "Frame Time",
            Self::FrameMsAvg => "Avg Frame Time",
            Self::FpsAvg => "Average FPS",
            Self::Fps1Low => "1% Low FPS",
            Self::Fps01Low => "0.1% Low FPS",
            Self::GpuLoad => "GPU Load",
            Self::GpuTemp => "GPU Temp",
            Self::GpuPower => "GPU Power",
            Self::GpuClock => "GPU Clock",
            Self::CpuLoad => "CPU Load",
            Self::CpuTemp => "CPU Temp",
            Self::CpuPower => "CPU Power",
            Self::CpuClock => "CPU Clock",
            Self::VramUsed => "VRAM Used",
            Self::RamUsed | Self::RamUsedMb => "RAM Used",
            Self::CpuFan => "CPU Fan",
            Self::GpuFan => "GPU Fan",
            Self::BatteryPercent => "Battery %",
            Self::BatteryDischarge => "Battery Discharge",
        }
    }

    pub const fn requires_etw_fps(self) -> bool {
        matches!(
            self,
            Self::Fps | Self::FrameMs | Self::FrameMsAvg | Self::FpsAvg | Self::Fps1Low | Self::Fps01Low
        )
    }

    pub const fn requires_gpu_sensor(self) -> bool {
        matches!(
            self,
            Self::GpuLoad | Self::GpuTemp | Self::GpuPower | Self::GpuClock | Self::VramUsed
        )
    }

    pub const fn requires_battery(self) -> bool {
        matches!(self, Self::BatteryPercent | Self::BatteryDischarge)
    }

    pub const fn selection_flag(self) -> OverlayTelemetrySelection {
        match self {
            Self::Fps | Self::FrameMs | Self::FrameMsAvg | Self::FpsAvg | Self::Fps1Low | Self::Fps01Low => {
                OverlayTelemetrySelection::FRAME_RATE
            }
            Self::GpuLoad => OverlayTelemetrySelection::GPU_USAGE,
            Self::GpuTemp => OverlayTelemetrySelection::GPU_TEMPERATURE,
            Self::GpuPower => OverlayTelemetrySelection::GPU_POWER,
            Self::GpuClock => OverlayTelemetrySelection::GPU_ACTIVE_CLOCK,
            Self::CpuLoad => OverlayTelemetrySelection::CPU_USAGE,
            Self::CpuTemp => OverlayTelemetrySelection::CPU_TEMPERATURE,
            Self::CpuPower => OverlayTelemetrySelection::CPU_POWER,
            Self::CpuClock => OverlayTelemetrySelection::CPU_EFFECTIVE_CLOCK,
            Self::VramUsed => OverlayTelemetrySelection::GPU_MEMORY,
            Self::RamUsed | Self::RamUsedMb => OverlayTelemetrySelection::RAM_USAGE,
            Self::CpuFan => OverlayTelemetrySelection::CPU_FAN_RPM,
            Self::GpuFan => OverlayTelemetrySelection::GPU_FAN_RPM,
            Self::BatteryPercent | Self::BatteryDischarge => OverlayTelemetrySelection::NONE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudioSizeDip {
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum StudioElement {
    Text {
        x: f32,
        y: f32,
        color: StudioColorRole,
        text: String,
        size: f32,
        weight: StudioTextWeight,
        align: StudioTextAlign,
    },
    Metric {
        x: f32,
        y: f32,
        color: StudioColorRole,
        metric: StudioMetricId,
        size: f32,
        weight: StudioTextWeight,
        align: StudioTextAlign,
        show_unit: bool,
        /// Smaller raised suffix, anchored to the right edge of the numeric value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit_size: Option<f32>,
    },
    Panel {
        x: f32,
        y: f32,
        color: StudioColorRole,
        w: f32,
        h: f32,
        radius: f32,
    },
    Line {
        x: f32,
        y: f32,
        color: StudioColorRole,
        x2: f32,
        y2: f32,
    },
    Graph {
        x: f32,
        y: f32,
        color: StudioColorRole,
        w: f32,
        h: f32,
        metric: StudioMetricId,
        min: f32,
        max: f32,
        target: f32,
        history_seconds: f32,
    },
    Bar {
        x: f32,
        y: f32,
        color: StudioColorRole,
        w: f32,
        h: f32,
        metric: StudioMetricId,
        max: f32,
    },
    /// Circular progress ring centered at `(x, y)` starting at 12 o'clock clockwise.
    Ring {
        x: f32,
        y: f32,
        color: StudioColorRole,
        radius: f32,
        thickness: f32,
        metric: StudioMetricId,
        max: f32,
    },
}

/// Complete validated declarative Overlay Studio v1 preset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudioPreset {
    pub preset_version: u32,
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    pub size_dip: StudioSizeDip,
    pub anchor: StudioAnchor,
    pub margin_dip: f32,
    pub theme_id: StudioThemeId,
    pub font_family: String,
    pub font_fallback: String,
    pub background: bool,
    pub corner_radius_dip: f32,
    pub unavailable_policy: StudioUnavailablePolicy,
    #[serde(deserialize_with = "deserialize_elements")]
    pub elements: Vec<StudioElement>,
}

fn deserialize_elements<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<StudioElement>, D::Error> {
    struct Elements;

    impl<'de> Visitor<'de> for Elements {
        type Value = Vec<StudioElement>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "at most {MAX_STUDIO_ELEMENTS} studio elements")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut elements = Vec::new();
            while elements.len() < MAX_STUDIO_ELEMENTS {
                let Some(element) = seq.next_element()? else {
                    return Ok(elements);
                };
                elements.push(element);
            }
            if seq.next_element::<IgnoredAny>()?.is_some() {
                return Err(de::Error::invalid_length(MAX_STUDIO_ELEMENTS + 1, &self));
            }
            Ok(elements)
        }
    }

    deserializer.deserialize_seq(Elements)
}

/// Exact passive telemetry/ETW/dGPU/battery demand derived from a preset's elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StudioDemand {
    pub etw_fps: bool,
    pub gpu_sensors: bool,
    pub battery: bool,
    pub telemetry_selection: OverlayTelemetrySelection,
}

/// Authoritative telemetry inputs consumed by a Studio layout.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StudioTelemetry {
    pub fps: Option<f64>,
    pub frame_ms: Option<f64>,
    pub frame_ms_avg: Option<f64>,
    pub fps_avg: Option<f64>,
    pub fps_1low: Option<f64>,
    pub fps_01low: Option<f64>,
    pub gpu_load: Option<f64>,
    pub gpu_temp_c: Option<f64>,
    pub gpu_power_w: Option<f64>,
    pub gpu_clock_mhz: Option<f64>,
    pub cpu_load: Option<f64>,
    pub cpu_temp_c: Option<f64>,
    pub cpu_power_w: Option<f64>,
    pub cpu_clock_mhz: Option<f64>,
    pub vram_used_mb: Option<f64>,
    pub ram_used_mb: Option<f64>,
    pub cpu_fan_rpm: Option<i32>,
    pub gpu_fan_rpm: Option<i32>,
    pub battery_percent: Option<f64>,
    pub battery_power_watts: Option<f64>,
    pub battery_is_discharging: Option<bool>,
}

impl StudioTelemetry {
    /// Projects an `OverlayTelemetrySnapshot` into Studio readings without fabricating values.
    pub fn from_overlay_snapshot(snap: &OverlayTelemetrySnapshot) -> Self {
        let frame_ms_avg = snap
            .avg_frame_time_ms
            .filter(|v| v.is_finite() && *v > 0.0);
        let fps_avg = frame_ms_avg.map(|ms| 1000.0 / ms);
        Self {
            fps: snap.frames_per_second,
            frame_ms: snap.frame_time_ms,
            frame_ms_avg,
            fps_avg,
            fps_1low: snap.one_percent_low_fps,
            fps_01low: snap.point_one_percent_low_fps,
            gpu_load: if snap.gpu_in_use {
                snap.gpu_usage.map(f64::from)
            } else {
                None
            },
            gpu_temp_c: if snap.gpu_in_use {
                snap.gpu_temp.map(f64::from)
            } else {
                None
            },
            gpu_power_w: if snap.gpu_in_use {
                snap.gpu_power_watts.map(f64::from)
            } else {
                None
            },
            gpu_clock_mhz: if snap.gpu_in_use {
                snap.gpu_active_clock_mhz.map(f64::from)
            } else {
                None
            },
            cpu_load: snap.cpu_usage.map(f64::from),
            cpu_temp_c: snap.cpu_temp.map(f64::from),
            cpu_power_w: snap.cpu_pkg_power_watts.map(f64::from),
            cpu_clock_mhz: snap.cpu_effective_freq_mhz.map(f64::from),
            vram_used_mb: if snap.gpu_in_use {
                snap.vram_used_mb.map(f64::from)
            } else {
                None
            },
            ram_used_mb: snap.ram_used_mb.map(f64::from),
            cpu_fan_rpm: snap.cpu_rpm,
            gpu_fan_rpm: snap.gpu_rpm,
            battery_percent: snap.battery_percent,
            battery_power_watts: snap.battery_power_watts,
            battery_is_discharging: snap.battery_is_discharging,
        }
    }

    /// Projects only the fields demanded by `demand`, leaving undemanded or asleep-GPU
    /// sensor fields strictly as `None` (so FPS-only and battery-only presets never copy
    /// other consumers' hardware telemetry).
    pub fn from_overlay_snapshot_with_demand(
        snap: &OverlayTelemetrySnapshot,
        demand: StudioDemand,
    ) -> Self {
        let sel = demand.telemetry_selection;
        let gpu_live = demand.gpu_sensors && snap.gpu_in_use;
        let frame_ms_avg = if demand.etw_fps {
            snap.avg_frame_time_ms
                .filter(|v| v.is_finite() && *v > 0.0)
        } else {
            None
        };
        let fps_avg = frame_ms_avg.map(|ms| 1000.0 / ms);
        Self {
            fps: if demand.etw_fps {
                snap.frames_per_second
            } else {
                None
            },
            frame_ms: if demand.etw_fps {
                snap.frame_time_ms
            } else {
                None
            },
            frame_ms_avg,
            fps_avg,
            fps_1low: if demand.etw_fps {
                snap.one_percent_low_fps
            } else {
                None
            },
            fps_01low: if demand.etw_fps {
                snap.point_one_percent_low_fps
            } else {
                None
            },
            gpu_load: if gpu_live && sel.contains(OverlayTelemetrySelection::GPU_USAGE) {
                snap.gpu_usage.map(f64::from)
            } else {
                None
            },
            gpu_temp_c: if gpu_live && sel.contains(OverlayTelemetrySelection::GPU_TEMPERATURE) {
                snap.gpu_temp.map(f64::from)
            } else {
                None
            },
            gpu_power_w: if gpu_live && sel.contains(OverlayTelemetrySelection::GPU_POWER) {
                snap.gpu_power_watts.map(f64::from)
            } else {
                None
            },
            gpu_clock_mhz: if gpu_live && sel.contains(OverlayTelemetrySelection::GPU_ACTIVE_CLOCK)
            {
                snap.gpu_active_clock_mhz.map(f64::from)
            } else {
                None
            },
            cpu_load: if sel.contains(OverlayTelemetrySelection::CPU_USAGE) {
                snap.cpu_usage.map(f64::from)
            } else {
                None
            },
            cpu_temp_c: if sel.contains(OverlayTelemetrySelection::CPU_TEMPERATURE) {
                snap.cpu_temp.map(f64::from)
            } else {
                None
            },
            cpu_power_w: if sel.contains(OverlayTelemetrySelection::CPU_POWER) {
                snap.cpu_pkg_power_watts.map(f64::from)
            } else {
                None
            },
            cpu_clock_mhz: if sel.contains(OverlayTelemetrySelection::CPU_EFFECTIVE_CLOCK) {
                snap.cpu_effective_freq_mhz.map(f64::from)
            } else {
                None
            },
            vram_used_mb: if gpu_live && sel.contains(OverlayTelemetrySelection::GPU_MEMORY) {
                snap.vram_used_mb.map(f64::from)
            } else {
                None
            },
            ram_used_mb: if sel.contains(OverlayTelemetrySelection::RAM_USAGE) {
                snap.ram_used_mb.map(f64::from)
            } else {
                None
            },
            cpu_fan_rpm: if sel.contains(OverlayTelemetrySelection::CPU_FAN_RPM) {
                snap.cpu_rpm
            } else {
                None
            },
            gpu_fan_rpm: if sel.contains(OverlayTelemetrySelection::GPU_FAN_RPM) {
                snap.gpu_rpm
            } else {
                None
            },
            battery_percent: if demand.battery {
                snap.battery_percent
            } else {
                None
            },
            battery_power_watts: if demand.battery {
                snap.battery_power_watts
            } else {
                None
            },
            battery_is_discharging: if demand.battery {
                snap.battery_is_discharging
            } else {
                None
            },
        }
    }

    /// Realistic sample telemetry strictly for the Settings UI live preview well.
    /// Live HUD rendering NEVER uses this; unavailable live sensors always show `—`.
    pub fn preview_sample() -> Self {
        Self {
            fps: Some(144.0),
            frame_ms: Some(6.9),
            frame_ms_avg: Some(7.5),
            fps_avg: Some(138.0),
            fps_1low: Some(109.0),
            fps_01low: Some(92.0),
            gpu_load: Some(94.0),
            gpu_temp_c: Some(64.0),
            gpu_power_w: Some(92.0),
            gpu_clock_mhz: Some(2250.0),
            cpu_load: Some(38.0),
            cpu_temp_c: Some(68.0),
            cpu_power_w: Some(34.0),
            cpu_clock_mhz: Some(4210.0),
            vram_used_mb: Some(5939.2),
            ram_used_mb: Some(13107.2),
            cpu_fan_rpm: Some(3420),
            gpu_fan_rpm: Some(3810),
            battery_percent: Some(78.0),
            battery_power_watts: Some(-22.0),
            battery_is_discharging: Some(true),
        }
    }

    /// Reads the raw numeric value for a metric (`None` if unavailable or invalid).
    pub fn value_for(&self, metric: StudioMetricId) -> Option<f64> {
        let raw = match metric {
            StudioMetricId::Fps => self.fps,
            StudioMetricId::FrameMs => self.frame_ms,
            StudioMetricId::FrameMsAvg => self.frame_ms_avg,
            StudioMetricId::FpsAvg => self.fps_avg,
            StudioMetricId::Fps1Low => self.fps_1low,
            StudioMetricId::Fps01Low => self.fps_01low,
            StudioMetricId::GpuLoad => self.gpu_load,
            StudioMetricId::GpuTemp => self.gpu_temp_c,
            StudioMetricId::GpuPower => self.gpu_power_w,
            StudioMetricId::GpuClock => self.gpu_clock_mhz,
            StudioMetricId::CpuLoad => self.cpu_load,
            StudioMetricId::CpuTemp => self.cpu_temp_c,
            StudioMetricId::CpuPower => self.cpu_power_w,
            StudioMetricId::CpuClock => self.cpu_clock_mhz,
            StudioMetricId::VramUsed => self.vram_used_mb.map(|mb| mb / 1024.0),
            StudioMetricId::RamUsed => self.ram_used_mb.map(|mb| mb / 1024.0),
            StudioMetricId::RamUsedMb => self.ram_used_mb,
            StudioMetricId::CpuFan => self.cpu_fan_rpm.filter(|&r| r >= 0).map(f64::from),
            StudioMetricId::GpuFan => self.gpu_fan_rpm.filter(|&r| r >= 0).map(f64::from),
            StudioMetricId::BatteryPercent => self.battery_percent,
            // Battery discharge is reported strictly as positive magnitude only when discharging.
            StudioMetricId::BatteryDischarge => {
                if self.battery_is_discharging == Some(true) {
                    self.battery_power_watts.map(f64::abs)
                } else {
                    None
                }
            }
        };
        raw.filter(|v| v.is_finite() && *v >= 0.0)
    }

    /// Formats a metric value into an existing reusable buffer (zero allocation once warmed).
    /// Unavailable values always render as `—`.
    pub fn format_metric_into(
        &self,
        metric: StudioMetricId,
        show_unit: bool,
        temp_unit: TemperatureUnit,
        out: &mut String,
    ) {
        use std::fmt::Write as _;
        out.clear();
        let Some(val) = self.value_for(metric) else {
            out.push_str(UNAVAILABLE_TEXT);
            return;
        };
        match metric {
            StudioMetricId::Fps
            | StudioMetricId::FpsAvg
            | StudioMetricId::Fps1Low
            | StudioMetricId::Fps01Low => {
                if show_unit {
                    let _ = write!(out, "{val:.0} FPS");
                } else {
                    let _ = write!(out, "{val:.0}");
                }
            }
            StudioMetricId::FrameMs | StudioMetricId::FrameMsAvg => {
                if show_unit {
                    let _ = write!(out, "{val:.1}ms");
                } else {
                    let _ = write!(out, "{val:.1}");
                }
            }
            StudioMetricId::GpuLoad | StudioMetricId::CpuLoad | StudioMetricId::BatteryPercent => {
                if show_unit {
                    let _ = write!(out, "{val:.0}%");
                } else {
                    let _ = write!(out, "{val:.0}");
                }
            }
            StudioMetricId::GpuTemp | StudioMetricId::CpuTemp => {
                if val <= 0.0 {
                    out.push_str(UNAVAILABLE_TEXT);
                    return;
                }
                let (converted, unit) = match temp_unit {
                    TemperatureUnit::Celsius => (val, "°C"),
                    TemperatureUnit::Fahrenheit => (val * 9.0 / 5.0 + 32.0, "°F"),
                };
                if show_unit {
                    let _ = write!(out, "{converted:.0}{unit}");
                } else {
                    let _ = write!(out, "{converted:.0}");
                }
            }
            StudioMetricId::GpuPower
            | StudioMetricId::CpuPower
            | StudioMetricId::BatteryDischarge => {
                if show_unit {
                    let _ = write!(out, "{val:.0}W");
                } else {
                    let _ = write!(out, "{val:.0}");
                }
            }
            StudioMetricId::GpuClock | StudioMetricId::CpuClock => {
                if show_unit {
                    let _ = write!(out, "{val:.0}MHz");
                } else {
                    let _ = write!(out, "{val:.0}");
                }
            }
            StudioMetricId::RamUsedMb => {
                let _ = write!(out, "{val:.0}");
                if show_unit {
                    out.push_str("MB");
                }
            }
            StudioMetricId::VramUsed | StudioMetricId::RamUsed => {
                if show_unit {
                    let _ = write!(out, "{val:.1}GB");
                } else {
                    let _ = write!(out, "{val:.1}");
                }
            }
            StudioMetricId::CpuFan | StudioMetricId::GpuFan => {
                if show_unit {
                    let _ = write!(out, "{val:.0}RPM");
                } else {
                    let _ = write!(out, "{val:.0}");
                }
            }
        }
    }

    /// Formats a metric value for display; unavailable values always render as `—`.
    pub fn format_metric(
        &self,
        metric: StudioMetricId,
        show_unit: bool,
        temp_unit: TemperatureUnit,
    ) -> String {
        let mut out = String::with_capacity(16);
        self.format_metric_into(metric, show_unit, temp_unit, &mut out);
        out
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StudioPresetError {
    #[error("Failed to parse studio preset JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Invalid studio preset: {0}")]
    Invalid(String),
}

impl StudioPreset {
    /// Parses and strictly validates a declarative preset JSON document.
    pub fn parse_json(json: &str) -> Result<Self, StudioPresetError> {
        if json.len() > MAX_STUDIO_JSON_BYTES {
            return Err(StudioPresetError::Invalid(format!("preset exceeds {MAX_STUDIO_JSON_BYTES} bytes")));
        }
        let preset: Self = serde_json::from_str(json)?;
        preset.validate()?;
        Ok(preset)
    }

    /// Strict hostile-input validation before any layout allocation or rendering.
    pub fn validate(&self) -> Result<(), StudioPresetError> {
        let err = |msg: String| Err(StudioPresetError::Invalid(msg));
        if self.preset_version != STUDIO_PRESET_VERSION {
            return err(format!(
                "unsupported preset_version {} (expected {STUDIO_PRESET_VERSION})",
                self.preset_version
            ));
        }
        if self.id.trim().is_empty() || self.id.chars().count() > 64 {
            return err("preset id must be 1..=64 characters".into());
        }
        if self.name.trim().is_empty() || self.name.chars().count() > 64 {
            return err("preset name must be 1..=64 characters".into());
        }
        if self.category.chars().count() > 32 || self.description.chars().count() > 256 {
            return err("category and description must be at most 32 and 256 characters respectively".into());
        }
        if self.font_family.trim().is_empty() || self.font_family.len() > 64 {
            return err("font_family must be 1..=64 bytes".into());
        }
        if self.font_fallback.trim().is_empty() || self.font_fallback.len() > 64 {
            return err("font_fallback must be 1..=64 bytes".into());
        }
        let w = self.size_dip.width;
        let h = self.size_dip.height;
        if !w.is_finite()
            || !h.is_finite()
            || !(1.0..=MAX_STUDIO_CANVAS_DIP).contains(&w)
            || !(1.0..=MAX_STUDIO_CANVAS_DIP).contains(&h)
        {
            return err(format!("size_dip {w}x{h} out of range 1..={MAX_STUDIO_CANVAS_DIP}"));
        }
        if !self.margin_dip.is_finite() || !(0.0..=256.0).contains(&self.margin_dip) {
            return err(format!("margin_dip {} out of range", self.margin_dip));
        }
        if !self.corner_radius_dip.is_finite()
            || !(0.0..=64.0).contains(&self.corner_radius_dip)
        {
            return err(format!(
                "corner_radius_dip {} out of range",
                self.corner_radius_dip
            ));
        }
        if self.elements.is_empty() || self.elements.len() > MAX_STUDIO_ELEMENTS {
            return err(format!(
                "elements count {} out of range 1..={MAX_STUDIO_ELEMENTS}",
                self.elements.len()
            ));
        }
        let max_x = w + 4.0;
        let max_y = h + 4.0;
        for (idx, el) in self.elements.iter().enumerate() {
            let check_xy = |x: f32, y: f32| {
                if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 || x > max_x || y > max_y
                {
                    err(format!("element[{idx}] coordinates ({x}, {y}) out of canvas bounds"))
                } else {
                    Ok(())
                }
            };
            match el {
                StudioElement::Text { x, y, text, size, .. } => {
                    check_xy(*x, *y)?;
                    if text.len() > 128 {
                        return err(format!("element[{idx}] text exceeds 128 bytes"));
                    }
                    if !size.is_finite() || !(6.0..=72.0).contains(size) {
                        return err(format!("element[{idx}] font size {size} out of 6..=72"));
                    }
                }
                StudioElement::Metric { x, y, size, unit_size, align, show_unit, .. } => {
                    if let Some(unit) = unit_size
                        && (!*show_unit || *align != StudioTextAlign::Right || !(6.0..=*size).contains(unit))
                    {
                        return err(format!("element[{idx}] invalid metric unit size or alignment"));
                    }
                    check_xy(*x, *y)?;
                    if !size.is_finite() || !(6.0..=72.0).contains(size) {
                        return err(format!("element[{idx}] font size {size} out of 6..=72"));
                    }
                }
                StudioElement::Panel {
                    x,
                    y,
                    w: pw,
                    h: ph,
                    radius,
                    ..
                } => {
                    check_xy(*x, *y)?;
                    if !pw.is_finite() || !ph.is_finite() || *pw < 0.0 || *ph < 0.0 {
                        return err(format!("element[{idx}] invalid panel dimensions"));
                    }
                    if *x + *pw > max_x || *y + *ph > max_y {
                        return err(format!("element[{idx}] panel exceeds canvas bounds"));
                    }
                    if !radius.is_finite() || !(0.0..=64.0).contains(radius) {
                        return err(format!("element[{idx}] invalid panel radius"));
                    }
                }
                StudioElement::Line { x, y, x2, y2, .. } => {
                    check_xy(*x, *y)?;
                    check_xy(*x2, *y2)?;
                }
                StudioElement::Graph {
                    x,
                    y,
                    w: gw,
                    h: gh,
                    min,
                    max,
                    target,
                    history_seconds,
                    ..
                } => {
                    check_xy(*x, *y)?;
                    if !gw.is_finite() || !gh.is_finite() || *gw <= 0.0 || *gh <= 0.0 {
                        return err(format!("element[{idx}] invalid graph dimensions"));
                    }
                    if *x + *gw > max_x || *y + *gh > max_y {
                        return err(format!("element[{idx}] graph exceeds canvas bounds"));
                    }
                    if !min.is_finite() || !max.is_finite() || *min < 0.0 || *max <= *min {
                        return err(format!("element[{idx}] invalid graph range [{min}, {max}]"));
                    }
                    if !target.is_finite() || *target < 0.0 {
                        return err(format!("element[{idx}] invalid graph target {target}"));
                    }
                    if !history_seconds.is_finite() || !(0.0..=120.0).contains(history_seconds) {
                        return err(format!(
                            "element[{idx}] invalid history_seconds {history_seconds}"
                        ));
                    }
                }
                StudioElement::Bar {
                    x,
                    y,
                    w: bw,
                    h: bh,
                    max,
                    ..
                } => {
                    check_xy(*x, *y)?;
                    if !bw.is_finite() || !bh.is_finite() || *bw <= 0.0 || *bh <= 0.0 {
                        return err(format!("element[{idx}] invalid bar dimensions"));
                    }
                    if *x + *bw > max_x || *y + *bh > max_y {
                        return err(format!("element[{idx}] bar exceeds canvas bounds"));
                    }
                    if !max.is_finite() || *max <= 0.0 {
                        return err(format!("element[{idx}] invalid bar max {max}"));
                    }
                }
                StudioElement::Ring {
                    x,
                    y,
                    radius,
                    thickness,
                    max,
                    ..
                } => {
                    check_xy(*x, *y)?;
                    if !radius.is_finite() || !thickness.is_finite() || *radius <= 2.0 || *thickness <= 0.5 || *thickness >= *radius {
                        return err(format!("element[{idx}] invalid ring dimensions"));
                    }
                    if !max.is_finite() || *max <= 0.0 {
                        return err(format!("element[{idx}] invalid ring max {max}"));
                    }
                }
            }
        }
        Ok(())
    }

    /// Computes exact demand flags solely from active `metric`, `bar`, and `graph` nodes.
    pub fn demand(&self) -> StudioDemand {
        let mut d = StudioDemand::default();
        for el in &self.elements {
            let metric = match el {
                StudioElement::Metric { metric, .. }
                | StudioElement::Graph { metric, .. }
                | StudioElement::Bar { metric, .. }
                | StudioElement::Ring { metric, .. } => Some(*metric),
                _ => None,
            };
            if let Some(m) = metric {
                d.etw_fps |= m.requires_etw_fps();
                d.gpu_sensors |= m.requires_gpu_sensor();
                d.battery |= m.requires_battery();
                d.telemetry_selection = d.telemetry_selection.union(m.selection_flag());
            }
        }
        d
    }

    /// Returns `true` if this preset contains at least one `Graph` element.
    pub fn has_graphs(&self) -> bool {
        self.elements
            .iter()
            .any(|el| matches!(el, StudioElement::Graph { .. }))
    }

    /// Returns deduplicated `StudioMetricId`s referenced by this preset in appearance order.
    pub fn referenced_metrics(&self) -> Vec<StudioMetricId> {
        let mut seen = [false; StudioMetricId::COUNT];
        let mut out = Vec::new();
        for el in &self.elements {
            let metric = match el {
                StudioElement::Metric { metric, .. }
                | StudioElement::Graph { metric, .. }
                | StudioElement::Bar { metric, .. }
                | StudioElement::Ring { metric, .. } => Some(*metric),
                _ => None,
            };
            if let Some(m) = metric {
                let idx = m.index();
                if !seen[idx] {
                    seen[idx] = true;
                    out.push(m);
                }
            }
        }
        out
    }
}

/// Fixed-capacity ring buffer for one `StudioMetricId` (zero per-tick heap allocations).
#[derive(Debug, Clone)]
struct StudioMetricRing {
    samples: [f32; STUDIO_HISTORY_CAPACITY],
    head: usize,
    count: usize,
}

impl Default for StudioMetricRing {
    fn default() -> Self {
        Self::new()
    }
}

impl StudioMetricRing {
    const fn new() -> Self {
        Self {
            samples: [f32::NAN; STUDIO_HISTORY_CAPACITY],
            head: 0,
            count: 0,
        }
    }

    fn clear(&mut self) {
        self.head = 0;
        self.count = 0;
    }

    fn push(&mut self, value: f32) {
        let sanitized = if value.is_finite() && value >= 0.0 {
            value
        } else {
            f32::NAN
        };
        self.samples[self.head] = sanitized;
        self.head = (self.head + 1) % STUDIO_HISTORY_CAPACITY;
        if self.count < STUDIO_HISTORY_CAPACITY {
            self.count += 1;
        }
    }

    fn copy_recent(&self, max_samples: usize, out: &mut [f32]) -> usize {
        let take = self.count.min(max_samples).min(out.len());
        if take == 0 {
            return 0;
        }
        let start = (self.head + STUDIO_HISTORY_CAPACITY - take) % STUDIO_HISTORY_CAPACITY;
        for (i, dst) in out.iter_mut().take(take).enumerate() {
            *dst = self.samples[(start + i) % STUDIO_HISTORY_CAPACITY];
        }
        take
    }
}

/// Rolling fixed-capacity telemetry history for all `StudioMetricId` graph series.
/// Performs zero heap allocations per telemetry tick.
#[derive(Debug, Clone)]
pub struct StudioTelemetryHistory {
    rings: Box<[StudioMetricRing; StudioMetricId::COUNT]>,
}

impl Default for StudioTelemetryHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl StudioTelemetryHistory {
    pub fn new() -> Self {
        Self {
            rings: Box::new(std::array::from_fn(|_| StudioMetricRing::new())),
        }
    }

    pub fn clear(&mut self) {
        for ring in self.rings.iter_mut() {
            ring.clear();
        }
    }

    pub fn push(&mut self, metric: StudioMetricId, value: Option<f64>) {
        let sample = value
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map_or(f32::NAN, |v| v as f32);
        self.rings[metric.index()].push(sample);
    }

    /// Records every metric present in `telemetry` into its fixed ring buffer.
    pub fn record_telemetry(&mut self, telemetry: &StudioTelemetry) {
        for metric in StudioMetricId::ALL {
            self.push(metric, telemetry.value_for(metric));
        }
    }

    /// Records only the metrics referenced by `Graph` elements in `preset`
    /// (zero allocations, zero untouched series).
    pub fn record_for_preset(&mut self, preset: &StudioPreset, telemetry: &StudioTelemetry) {
        let mut recorded_mask = 0u32;
        for el in &preset.elements {
            if let StudioElement::Graph { metric, .. } = el {
                let bit = 1u32 << metric.index();
                if (recorded_mask & bit) == 0 {
                    recorded_mask |= bit;
                    self.push(*metric, telemetry.value_for(*metric));
                }
            }
        }
    }

    /// Copies up to `max_samples` most-recent samples (oldest to newest) into `out`.
    pub fn copy_recent(&self, metric: StudioMetricId, max_samples: usize, out: &mut [f32]) -> usize {
        self.rings[metric.index()].copy_recent(max_samples, out)
    }

    pub fn len(&self, metric: StudioMetricId) -> usize {
        self.rings[metric.index()].count
    }

    pub fn is_empty(&self, metric: StudioMetricId) -> bool {
        self.len(metric) == 0
    }

    /// Computes the arithmetic mean of finite, non-negative samples (`None` when empty).
    pub fn finite_mean(samples: &[f32]) -> Option<f32> {
        let mut sum = 0.0f64;
        let mut n = 0u64;
        for &v in samples {
            if v.is_finite() && v >= 0.0 {
                sum += f64::from(v);
                n += 1;
            }
        }
        (n > 0).then(|| (sum / n as f64) as f32)
    }

    /// Deterministic sample curve strictly for the Settings UI live preview well.
    pub fn preview_sample() -> Self {
        let mut history = Self::new();
        const FRAME_MS_CURVE: [f64; 24] = [
            7.2, 6.8, 7.1, 6.9, 7.4, 8.2, 6.9, 6.7, 7.0, 12.8, 7.5, 6.8, 7.1, 6.9, 6.6, 7.3, 9.6,
            7.1, 6.8, 6.9, 7.2, 6.7, 7.0, 6.9,
        ];
        for (i, &ms) in FRAME_MS_CURVE.iter().enumerate() {
            history.push(StudioMetricId::FrameMs, Some(ms));
            history.push(StudioMetricId::Fps, Some(1000.0 / ms));
            history.push(
                StudioMetricId::GpuLoad,
                Some((86.0 + ((i * 7) % 13) as f64).min(99.0)),
            );
            history.push(
                StudioMetricId::CpuLoad,
                Some((32.0 + ((i * 5) % 18) as f64).min(95.0)),
            );
        }
        history
    }
}

/// Resolved Studio overlay configuration extracted from `OverlayPreferences`
/// without requiring schema changes to `preysense-config`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedStudioConfig {
    pub preset: StudioPreset,
    pub theme_id: StudioThemeId,
    pub background_opacity_percent: u32,
    pub text_opacity_percent: u32,
    pub corner_radius_override_dip: Option<f32>,
    pub transparent_background: bool,
}

/// Strips an optional case-insensitive `"studio:"` prefix from a preset identifier.
pub fn strip_studio_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    match trimmed.get(..STUDIO_PRESET_PREFIX.len()) {
        Some(head) if head.eq_ignore_ascii_case(STUDIO_PRESET_PREFIX) => {
            trimmed[STUDIO_PRESET_PREFIX.len()..].trim()
        }
        _ => trimmed,
    }
}

/// Resolves active Studio mode from `OverlayPreferences`.
///
/// Returns `Some(ResolvedStudioConfig)` when:
/// - `prefs.active_preset` names a built-in Studio preset ID (a bare ID
///   or `"studio:<id>"`),
/// - `prefs.active_preset` references a `custom_presets` entry whose `base_preset` names a Studio preset, or
/// - `prefs.extra["StudioPresetJson"]` contains a valid declarative `StudioPreset` JSON document
///   (unless `prefs.active_preset` explicitly selects `"classic"` or a classic `OverlayDesignPreset`).
///
/// Returns `None` for Classic Custom Grid mode (`"classic"`, legacy `OverlayDesignPreset` IDs, or default `None`).
pub fn resolve_studio_config(prefs: &OverlayPreferences) -> Option<ResolvedStudioConfig> {
    let active = prefs.active_preset.as_deref().map(str::trim);

    if active.is_some_and(|id| id.eq_ignore_ascii_case(CLASSIC_PRESET_ID)) {
        return None;
    }

    let mut resolved_preset: Option<StudioPreset> = None;

    if let Some(active_id) = active {
        let stripped = strip_studio_prefix(active_id);
        if let Some(builtin) = builtin_studio_preset(stripped) {
            resolved_preset = Some(builtin.clone());
        } else if let Some(custom) = prefs.custom_presets.iter().find(|c| c.id == active_id) {
            let base_stripped = strip_studio_prefix(&custom.base_preset);
            if let Some(builtin) = builtin_studio_preset(base_stripped) {
                resolved_preset = Some(builtin.clone());
            }
        }
    }

    if resolved_preset.is_none()
        && let Some(raw_json) = prefs
            .extra
            .get(STUDIO_PRESET_JSON_EXTRA_KEY)
            .and_then(|v| v.as_str())
        && let Ok(imported) = StudioPreset::parse_json(raw_json)
    {
        let active_matches_classic = active.is_some_and(|id| {
            crate::presets::OverlayDesignPreset::from_id(id).is_some()
                || prefs
                    .custom_presets
                    .iter()
                    .any(|c| c.id == id && crate::presets::OverlayDesignPreset::from_id(&c.base_preset).is_some())
        });
        if !active_matches_classic {
            resolved_preset = Some(imported);
        }
    }

    let preset = resolved_preset?;
    let theme_id = prefs
        .extra
        .get(STUDIO_THEME_EXTRA_KEY)
        .and_then(|v| v.as_str())
        .and_then(StudioThemeId::from_id)
        .unwrap_or(preset.theme_id);

    let background_opacity_percent = prefs
        .extra
        .get(STUDIO_OPACITY_EXTRA_KEY)
        .and_then(|v| v.as_u64())
        .map_or(prefs.background_opacity_percent, |v| v as u32)
        .min(100);

    let corner_radius_override_dip = prefs
        .extra
        .get("StudioCornerRadiusDip")
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite() && (0.0..=64.0).contains(v))
        .map(|v| v as f32);

    Some(ResolvedStudioConfig {
        preset,
        theme_id,
        background_opacity_percent,
        text_opacity_percent: prefs.text_opacity_percent.min(100),
        corner_radius_override_dip,
        transparent_background: prefs.theme == OverlayTheme::Minimal,
    })
}

/// Embedded Studio palette table (`assets/studio/themes.json`).
const THEMES_JSON: &str = include_str!("../assets/studio/themes.json");

/// All 12 embedded Studio preset JSON documents.
const PRESET_JSONS: [&str; 12] = [
    include_str!("../assets/studio/01-fps-lite.json"),
    include_str!("../assets/studio/02-competitive-rail.json"),
    include_str!("../assets/studio/03-benchmark-stack.json"),
    include_str!("../assets/studio/04-frametime-lab.json"),
    include_str!("../assets/studio/05-review-bench.json"),
    include_str!("../assets/studio/06-dual-grid.json"),
    include_str!("../assets/studio/07-thermal-watch.json"),
    include_str!("../assets/studio/08-portable-power.json"),
    include_str!("../assets/studio/09-mono-terminal.json"),
    include_str!("../assets/studio/10-aurora.json"),
    include_str!("../assets/studio/11-edge-rail.json"),
    include_str!("../assets/studio/12-high-contrast.json"),
];

pub fn studio_palettes() -> &'static BTreeMap<String, StudioPalette> {
    static CACHE: OnceLock<BTreeMap<String, StudioPalette>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let raw: BTreeMap<String, RawStudioPalette> =
            serde_json::from_str(THEMES_JSON).expect("embedded studio themes.json is valid");
        raw.into_iter()
            .map(|(k, v)| {
                let parsed = v.parse(&k).expect("embedded studio palette colors are valid");
                (k, parsed)
            })
            .collect()
    })
}

pub fn studio_palette(theme: StudioThemeId) -> StudioPalette {
    *studio_palettes()
        .get(theme.as_str())
        .expect("every StudioThemeId exists in themes.json")
}

/// Lazily constructs the native layouts and loads the embedded Studio presets.
pub fn builtin_studio_presets() -> &'static [StudioPreset] {
    static CACHE: OnceLock<Vec<StudioPreset>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let mut presets = Vec::with_capacity(PRESET_JSONS.len() + 5);
        presets.push(layouts::pill());
        presets.extend(PRESET_JSONS.iter().map(|raw| {
            StudioPreset::parse_json(raw).expect("embedded studio preset is valid")
        }));
        presets.push(layouts::apple_pill());
        presets.push(layouts::apple_strip());
        presets.push(layouts::apple_bars());
        presets.push(layouts::apple_panel());
        presets
    })
}

pub fn builtin_studio_preset(id: &str) -> Option<&'static StudioPreset> {
    let trimmed = id.trim();
    builtin_studio_presets()
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(trimmed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_studio_prefix_handles_multibyte_ids_without_panicking() {
        assert_eq!(strip_studio_prefix("  Studio:aurora "), "aurora");
        assert_eq!(strip_studio_prefix("studio\u{00e9}x"), "studio\u{00e9}x");
        assert_eq!(strip_studio_prefix("\u{1f600}\u{1f600}"), "\u{1f600}\u{1f600}");
        assert_eq!(strip_studio_prefix("abc"), "abc");
    }

    #[test]
    fn validates_all_builtin_layouts_and_palettes() {
        let presets = builtin_studio_presets();
        assert_eq!(presets.len(), 17);
        let palettes = studio_palettes();
        assert_eq!(palettes.len(), StudioThemeId::ALL.len());

        let mut combos = 0usize;
        for preset in presets {
            preset.validate().expect("built-in valid");
            for theme_id in StudioThemeId::ALL {
                let pal = studio_palette(theme_id);
                assert!(pal.bg.a > 0);
                combos += 1;
            }
        }
        assert_eq!(combos, 17 * StudioThemeId::ALL.len());
        assert!(builtin_studio_preset("electric-meter").is_none());

        let side = builtin_studio_preset("side-stack").expect("side-stack preset");
        assert_eq!(side.anchor, StudioAnchor::TopRight);
        assert!(side.elements.iter().any(|el| matches!(
            el,
            StudioElement::Text { text, .. } if text == "Load"
        )));
        assert!(!side.elements.iter().any(|el| matches!(
            el,
            StudioElement::Text { text, .. } if text == "load"
        )));
        let mut prefs = OverlayPreferences {
            position_horizontal: "Center".to_owned(),
            position_vertical: "Top".to_owned(),
            ..Default::default()
        };
        side.anchor.apply_on_selection(&mut prefs);
        assert_eq!(prefs.position_horizontal, "Right");
        prefs.position_horizontal = "Left".to_owned();
        side.anchor.apply_on_selection(&mut prefs);
        assert_eq!(prefs.position_horizontal, "Left");

        // Alpha-last verification: carbon.bg = "#101518F3"
        let carbon = studio_palette(StudioThemeId::Carbon);
        assert_eq!(carbon.bg, RgbaColor::new(0x10, 0x15, 0x18, 0xF3));
    }

    #[test]
    fn derives_demand_without_waking_dgpu_for_minimal_and_battery_presets() {
        let fps_lite = builtin_studio_preset("01-fps-lite").unwrap();
        let d1 = fps_lite.demand();
        assert!(d1.etw_fps);
        assert!(!d1.gpu_sensors);
        assert!(!d1.battery);

        let portable = builtin_studio_preset("08-portable-power").unwrap();
        let d2 = portable.demand();
        assert!(d2.etw_fps);
        assert!(d2.battery);
        assert!(!d2.gpu_sensors);

        let frametime = builtin_studio_preset("04-frametime-lab").unwrap();
        assert_eq!(frametime.size_dip, StudioSizeDip { width: 352.0, height: 176.0 });
        assert!(frametime.elements.iter().any(|el| matches!(
            el,
            StudioElement::Graph {
                metric: StudioMetricId::FrameMs,
                target,
                ..
            } if *target == 0.0
        )));
        assert!(!frametime.elements.iter().any(|el| matches!(
            el,
            StudioElement::Text { text, .. }
                if text == "16.67 ms reference" || text == "0 ms" || text == "20 ms scale"
        )));
    }

    #[test]
    fn compute_auto_graph_bounds_scales_cleanly_and_ignores_invalid_samples() {
        assert_eq!(compute_auto_graph_bounds(&[], 20.0), (0.0, 20.0));
        assert_eq!(compute_auto_graph_bounds(&[], 2.0), (0.0, 4.0));
        assert_eq!(compute_auto_graph_bounds(&[], 0.0), (0.0, 16.0));
        assert_eq!(compute_auto_graph_bounds(&[], -5.0), (0.0, 16.0));
        assert_eq!(compute_auto_graph_bounds(&[], f32::NAN), (0.0, 16.0));

        // 240 FPS steady (~4.17 ms * 1.15 = 4.7955 -> 6.0 ms)
        assert_eq!(compute_auto_graph_bounds(&[4.17; 12], 16.0), (0.0, 6.0));
        // 60 FPS steady (~16.6 ms * 1.15 = 19.09 -> 20.0 ms)
        assert_eq!(compute_auto_graph_bounds(&[16.6; 12], 16.0), (0.0, 20.0));
        // 45 ms spike (45.0 * 1.15 = 51.75 -> 66.0 ms)
        assert_eq!(compute_auto_graph_bounds(&[7.0, 45.0, 7.2], 16.0), (0.0, 66.0));
        // >200 ms rounds up to next multiple of 50.0 (210.0 * 1.15 = 241.5 -> 250.0 ms)
        assert_eq!(compute_auto_graph_bounds(&[210.0, 8.0], 16.0), (0.0, 250.0));
        // NaN, Inf, and negative values are ignored
        assert_eq!(
            compute_auto_graph_bounds(&[f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -3.0], 16.0),
            (0.0, 16.0)
        );
        assert_eq!(
            compute_auto_graph_bounds(&[f32::NAN, 8.0, f32::INFINITY, -10.0, 10.0], 16.0),
            (0.0, 12.0)
        );
    }

    #[test]
    fn formats_unavailable_as_dash_and_battery_discharge_only_when_discharging() {
        let t = StudioTelemetry {
            battery_percent: Some(78.0),
            battery_power_watts: Some(-24.2),
            battery_is_discharging: Some(false),
            ..Default::default()
        };
        assert_eq!(
            t.format_metric(StudioMetricId::Fps, false, TemperatureUnit::Celsius),
            UNAVAILABLE_TEXT
        );
        assert_eq!(
            t.format_metric(
                StudioMetricId::BatteryDischarge,
                true,
                TemperatureUnit::Celsius
            ),
            UNAVAILABLE_TEXT
        );

        let discharging = StudioTelemetry {
            battery_is_discharging: Some(true),
            ..t
        };
        assert_eq!(
            discharging.format_metric(
                StudioMetricId::BatteryDischarge,
                true,
                TemperatureUnit::Celsius
            ),
            "24W"
        );
        assert_eq!(
            discharging.format_metric(
                StudioMetricId::BatteryPercent,
                true,
                TemperatureUnit::Celsius
            ),
            "78%"
        );
    }

    #[test]
    fn studio_import_bounds_bytes_metadata_and_sequence_decoding() {
        let raw = PRESET_JSONS[0];
        let padded = format!("{raw}{}", " ".repeat(MAX_STUDIO_JSON_BYTES - raw.len()));
        assert!(StudioPreset::parse_json(&padded).is_ok());
        assert!(matches!(StudioPreset::parse_json(&(padded + "!")), Err(StudioPresetError::Invalid(_))));

        let mut preset = StudioPreset::parse_json(raw).unwrap();
        preset.name = "计".repeat(64);
        preset.category = "a".repeat(32);
        preset.description = "a".repeat(256);
        preset.elements = vec![preset.elements[0].clone(); MAX_STUDIO_ELEMENTS];
        assert!(StudioPreset::parse_json(&serde_json::to_string(&preset).unwrap()).is_ok());
        preset.elements.push(preset.elements[0].clone());
        let over = serde_json::to_string(&preset).unwrap();
        assert!(over.len() < MAX_STUDIO_JSON_BYTES);
        assert!(serde_json::from_str::<StudioPreset>(&over).is_err());
        preset.elements.pop();
        for (key, limit) in [("id", 64), ("name", 64), ("category", 32), ("description", 256)] {
            let mut value = serde_json::to_value(&preset).unwrap();
            value[key] = "x".repeat(limit + 1).into();
            assert!(StudioPreset::parse_json(&value.to_string()).is_err(), "{key}");
        }
    }

    #[test]
    fn rejects_hostile_or_malformed_presets_before_allocation() {
        assert!(parse_studio_hex_rgba("#12345").is_none());
        assert!(parse_studio_hex_rgba("101518").is_none());
        assert!(parse_studio_hex_rgba("#ZZZZZZ").is_none());

        let base = builtin_studio_preset("01-fps-lite").unwrap();
        let mut bad_ver = base.clone();
        bad_ver.preset_version = 2;
        assert!(bad_ver.validate().is_err());

        let mut empty_els = base.clone();
        empty_els.elements.clear();
        assert!(empty_els.validate().is_err());

        let mut huge = base.clone();
        huge.size_dip.width = 4096.0;
        assert!(huge.validate().is_err());

        let mut bad_font = base.clone();
        if let StudioElement::Text { size, .. } = &mut bad_font.elements[0] {
            *size = 200.0;
        }
        assert!(bad_font.validate().is_err());

        let mut bad_graph = base.clone();
        bad_graph.elements.push(StudioElement::Graph {
            x: 0.0,
            y: 0.0,
            color: StudioColorRole::Accent,
            w: 100.0,
            h: 40.0,
            metric: StudioMetricId::FrameMs,
            min: 20.0,
            max: 10.0,
            target: 16.67,
            history_seconds: 15.0,
        });
        assert!(bad_graph.validate().is_err());

        let with_extra = PRESET_JSONS[0].replace(
            "\"preset_version\": 1,",
            "\"preset_version\": 1, \"exec\": \"cmd.exe\",",
        );
        assert!(StudioPreset::parse_json(&with_extra).is_err());
    }

    #[test]
    fn telemetry_history_ring_buffer_wraps_oldest_to_newest_and_preserves_gaps() {
        let mut hist = StudioTelemetryHistory::new();
        assert!(hist.is_empty(StudioMetricId::FrameMs));

        for i in 0..(STUDIO_HISTORY_CAPACITY + 5) {
            let val = if i == STUDIO_HISTORY_CAPACITY + 2 {
                None
            } else {
                Some(i as f64)
            };
            hist.push(StudioMetricId::FrameMs, val);
        }
        assert_eq!(hist.len(StudioMetricId::FrameMs), STUDIO_HISTORY_CAPACITY);

        let mut out = [0.0f32; 6];
        let n = hist.copy_recent(StudioMetricId::FrameMs, 6, &mut out);
        assert_eq!(n, 6);
        assert_eq!(out[0], (STUDIO_HISTORY_CAPACITY - 1) as f32);
        assert_eq!(out[1], STUDIO_HISTORY_CAPACITY as f32);
        assert_eq!(out[2], (STUDIO_HISTORY_CAPACITY + 1) as f32);
        assert!(out[3].is_nan());
        assert_eq!(out[4], (STUDIO_HISTORY_CAPACITY + 3) as f32);
        assert_eq!(out[5], (STUDIO_HISTORY_CAPACITY + 4) as f32);
    }

    #[test]
    fn resolve_studio_config_handles_builtin_prefix_extra_theme_json_and_classic_fallback() {
        // Default prefs -> Classic Custom Grid (None).
        let default_prefs = OverlayPreferences::default();
        assert!(resolve_studio_config(&default_prefs).is_none());

        // Built-in with "studio:" prefix + StudioThemeId + StudioOpacityPercent overrides.
        let mut prefs = OverlayPreferences {
            active_preset: Some("studio:04-frametime-lab".to_owned()),
            ..Default::default()
        };
        prefs
            .extra
            .insert(STUDIO_THEME_EXTRA_KEY.to_owned(), serde_json::json!("paper"));
        prefs
            .extra
            .insert(STUDIO_OPACITY_EXTRA_KEY.to_owned(), serde_json::json!(75));
        let cfg = resolve_studio_config(&prefs).expect("studio config");
        assert_eq!(cfg.preset.id, "04-frametime-lab");
        assert_eq!(cfg.theme_id, StudioThemeId::Paper);
        assert_eq!(cfg.background_opacity_percent, 75);

        // Explicit "classic" overrides even if StudioPresetJson is present in extra.
        let mut classic = OverlayPreferences {
            active_preset: Some(CLASSIC_PRESET_ID.to_owned()),
            ..Default::default()
        };
        classic.extra.insert(
            STUDIO_PRESET_JSON_EXTRA_KEY.to_owned(),
            serde_json::json!(PRESET_JSONS[0]),
        );
        assert!(resolve_studio_config(&classic).is_none());

        // Valid StudioPresetJson without conflicting classic active_preset activates Studio mode.
        classic.active_preset = None;
        let imported = resolve_studio_config(&classic).expect("imported json studio config");
        assert_eq!(imported.preset.id, "01-fps-lite");
    }
}
