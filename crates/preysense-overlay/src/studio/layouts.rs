//! Native versions of the supplied Pill and compact HUD layouts.
//! Geometry is constructed once, then shared by the gallery, preview and HUD.

use super::{
    STUDIO_PRESET_VERSION, StudioAnchor, StudioColorRole as Color, StudioElement as Element,
    StudioMetricId as Metric, StudioPreset, StudioSizeDip, StudioTextAlign as Align,
    StudioTextWeight as Weight, StudioThemeId, StudioUnavailablePolicy,
};

fn panel(x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color) -> Element {
    Element::Panel {
        x,
        y,
        w,
        h,
        radius,
        color,
    }
}

pub(super) fn pill() -> StudioPreset {
    let mut elements = vec![
        // A full-height capsule independent of the classic grid's 16 px radius limit.
        panel(0., 0., 506., 58., 29., Color::Bg),
    ];
    for (x, text, color) in [
        (36., "CPU", Color::Cpu),
        (202., "GPU", Color::Gpu),
        (377., "FPS", Color::Accent),
    ] {
        elements.push(Element::Text {
            x,
            y: 14.,
            color,
            text: text.into(),
            size: 21.,
            weight: Weight::Regular,
            align: Align::Left,
        });
    }
    // Leave a little extra room for three-digit GPU wattages.
    for (x, metric) in [
        (116., Metric::CpuTemp),
        (170., Metric::CpuPower),
        (282., Metric::GpuTemp),
        (340., Metric::GpuPower),
    ] {
        elements.push(Element::Metric {
            x,
            y: 14.,
            color: Color::Text,
            metric,
            size: 21.,
            weight: Weight::Regular,
            align: Align::Right,
            show_unit: true,
            unit_size: Some(13.),
        });
    }
    elements.push(Element::Metric {
        x: 422.,
        y: 14.,
        color: Color::Text,
        metric: Metric::Fps,
        size: 21.,
        weight: Weight::Regular,
        align: Align::Left,
        show_unit: false,
        unit_size: None,
    });
    StudioPreset {
        preset_version: STUDIO_PRESET_VERSION,
        id: "pill".into(),
        name: "Pill".into(),
        category: "Minimal".into(),
        description: "CPU and GPU temperature and power with frame rate.".into(),
        size_dip: StudioSizeDip {
            width: 506.,
            height: 58.,
        },
        anchor: StudioAnchor::TopCenter,
        margin_dip: 16.,
        theme_id: StudioThemeId::Pill,
        font_family: "Open Sans".into(),
        font_fallback: "Segoe UI".into(),
        background: false,
        corner_radius_dip: 29.,
        unavailable_policy: StudioUnavailablePolicy::Dash,
        elements,
    }
}

fn apple_text(
    x: f32,
    y: f32,
    text: &str,
    size: f32,
    weight: Weight,
    align: Align,
    color: Color,
) -> Element {
    Element::Text {
        x,
        y,
        color,
        text: text.into(),
        size,
        weight,
        align,
    }
}

#[allow(clippy::too_many_arguments)]
fn apple_metric(
    x: f32,
    y: f32,
    metric: Metric,
    size: f32,
    weight: Weight,
    align: Align,
    show_unit: bool,
    color: Color,
) -> Element {
    Element::Metric {
        x,
        y,
        color,
        metric,
        size,
        weight,
        align,
        show_unit,
        unit_size: None,
    }
}

fn ring(x: f32, y: f32, radius: f32, thickness: f32, metric: Metric, color: Color) -> Element {
    Element::Ring {
        x,
        y,
        color,
        radius,
        thickness,
        metric,
        max: 100.,
    }
}

pub(super) fn apple_pill() -> StudioPreset {
    let elements = vec![
        ring(34., 33., 21., 4., Metric::CpuLoad, Color::Cpu),
        apple_metric(34., 33., Metric::CpuLoad, 12.5, Weight::Bold, Align::Center, false, Color::Text),
        apple_text(66., 9., "CPU", 9.5, Weight::Bold, Align::Left, Color::Cpu),
        apple_metric(66., 21., Metric::CpuTemp, 17., Weight::Bold, Align::Left, true, Color::Text),
        apple_metric(66., 46., Metric::CpuPower, 10., Weight::Bold, Align::Left, true, Color::Muted),
        Element::Line { x: 138., y: 14., x2: 138., y2: 52., color: Color::Line },
        apple_text(152., 14., "FPS", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(152., 26., Metric::Fps, 23., Weight::Bold, Align::Left, false, Color::Text),
        apple_text(224., 14., "1% LOW", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(224., 31., Metric::Fps1Low, 16., Weight::Bold, Align::Left, false, Color::Text),
        Element::Line { x: 298., y: 14., x2: 298., y2: 52., color: Color::Line },
        apple_text(370., 9., "GPU", 9.5, Weight::Bold, Align::Right, Color::Gpu),
        apple_metric(370., 21., Metric::GpuTemp, 17., Weight::Bold, Align::Right, true, Color::Text),
        apple_metric(370., 46., Metric::GpuPower, 10., Weight::Bold, Align::Right, true, Color::Muted),
        ring(402., 33., 21., 4., Metric::GpuLoad, Color::Gpu),
        apple_metric(402., 33., Metric::GpuLoad, 12.5, Weight::Bold, Align::Center, false, Color::Text),
    ];
    StudioPreset {
        preset_version: STUDIO_PRESET_VERSION,
        id: "capsule".into(),
        name: "Capsule".into(),
        category: "Minimal".into(),
        description: "Compact capsule with CPU and GPU rings, FPS, and 1% low.".into(),
        size_dip: StudioSizeDip {
            width: 436.,
            height: 66.,
        },
        anchor: StudioAnchor::TopCenter,
        margin_dip: 16.,
        theme_id: StudioThemeId::Obsidian,
        font_family: "Segoe UI".into(),
        font_fallback: "Segoe UI".into(),
        background: true,
        corner_radius_dip: 33.,
        unavailable_policy: StudioUnavailablePolicy::Dash,
        elements,
    }
}

pub(super) fn apple_strip() -> StudioPreset {
    let elements = vec![
        ring(38., 39., 23., 4.2, Metric::CpuLoad, Color::Cpu),
        apple_metric(38., 39., Metric::CpuLoad, 13.5, Weight::Bold, Align::Center, false, Color::Text),
        apple_text(72., 16., "CPU", 10., Weight::Bold, Align::Left, Color::Cpu),
        apple_metric(72., 31., Metric::CpuTemp, 21., Weight::Bold, Align::Left, true, Color::Text),
        apple_text(134., 14., "Power", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(244., 13., Metric::CpuPower, 11., Weight::Bold, Align::Right, true, Color::Text),
        apple_text(134., 33., "Clock", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(244., 32., Metric::CpuClock, 11., Weight::Bold, Align::Right, true, Color::Text),
        apple_text(134., 52., "RAM", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(244., 51., Metric::RamUsed, 11., Weight::Bold, Align::Right, true, Color::Text),
        Element::Line { x: 258., y: 14., x2: 258., y2: 64., color: Color::Line },
        ring(294., 39., 23., 4.2, Metric::GpuLoad, Color::Gpu),
        apple_metric(294., 39., Metric::GpuLoad, 13.5, Weight::Bold, Align::Center, false, Color::Text),
        apple_text(328., 16., "GPU", 10., Weight::Bold, Align::Left, Color::Gpu),
        apple_metric(328., 31., Metric::GpuTemp, 21., Weight::Bold, Align::Left, true, Color::Text),
        apple_text(390., 14., "Power", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(500., 13., Metric::GpuPower, 11., Weight::Bold, Align::Right, true, Color::Text),
        apple_text(390., 33., "Clock", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(500., 32., Metric::GpuClock, 11., Weight::Bold, Align::Right, true, Color::Text),
        apple_text(390., 52., "VRAM", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(500., 51., Metric::VramUsed, 11., Weight::Bold, Align::Right, true, Color::Text),
        Element::Line { x: 514., y: 14., x2: 514., y2: 64., color: Color::Line },
        apple_text(526., 10., "FPS", 9.5, Weight::Bold, Align::Left, Color::Accent),
        apple_metric(526., 22., Metric::Fps, 23., Weight::Bold, Align::Left, false, Color::Text),
        apple_text(604., 10., "1%", 9., Weight::Bold, Align::Right, Color::Muted),
        apple_metric(654., 10., Metric::Fps1Low, 10.5, Weight::Bold, Align::Right, false, Color::Text),
        apple_text(604., 25., "0.1%", 9., Weight::Bold, Align::Right, Color::Muted),
        apple_metric(654., 25., Metric::Fps01Low, 10.5, Weight::Bold, Align::Right, false, Color::Text),
        apple_text(604., 40., "FT", 9., Weight::Bold, Align::Right, Color::Muted),
        apple_metric(654., 40., Metric::FrameMs, 10., Weight::Bold, Align::Right, true, Color::Text),
        Element::Graph {
            x: 526.,
            y: 56.,
            w: 128.,
            h: 12.,
            color: Color::Accent,
            metric: Metric::FrameMs,
            min: 0.,
            max: 50.,
            target: 0.,
            history_seconds: 40.,
        },
    ];
    StudioPreset {
        preset_version: STUDIO_PRESET_VERSION,
        id: "horizon".into(),
        name: "Horizon".into(),
        category: "Compact".into(),
        description: "Wide telemetry bar with load rings, clocks, memory, FPS, and frametime.".into(),
        size_dip: StudioSizeDip {
            width: 668.,
            height: 78.,
        },
        anchor: StudioAnchor::TopCenter,
        margin_dip: 16.,
        theme_id: StudioThemeId::Obsidian,
        font_family: "Segoe UI".into(),
        font_fallback: "Segoe UI".into(),
        background: true,
        corner_radius_dip: 18.,
        unavailable_policy: StudioUnavailablePolicy::Dash,
        elements,
    }
}

pub(super) fn apple_bars() -> StudioPreset {
    let elements = vec![
        ring(38., 44., 23., 4.2, Metric::CpuLoad, Color::Cpu),
        apple_metric(38., 44., Metric::CpuLoad, 13.5, Weight::Bold, Align::Center, false, Color::Text),
        apple_text(72., 20., "CPU", 10., Weight::Bold, Align::Left, Color::Cpu),
        apple_metric(72., 35., Metric::CpuTemp, 21., Weight::Bold, Align::Left, true, Color::Text),
        apple_text(134., 11., "Power", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(244., 11., Metric::CpuPower, 10., Weight::Bold, Align::Right, true, Color::Text),
        Element::Bar { x: 134., y: 26., w: 110., h: 3., color: Color::Cpu, metric: Metric::CpuPower, max: 160. },
        apple_text(134., 34., "Clock", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(244., 34., Metric::CpuClock, 10., Weight::Bold, Align::Right, true, Color::Text),
        Element::Bar { x: 134., y: 49., w: 110., h: 3., color: Color::Cpu, metric: Metric::CpuClock, max: 6000. },
        apple_text(134., 57., "RAM", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(244., 57., Metric::RamUsed, 10., Weight::Bold, Align::Right, true, Color::Text),
        Element::Bar { x: 134., y: 72., w: 110., h: 3., color: Color::Cpu, metric: Metric::RamUsed, max: 32. },
        Element::Line { x: 258., y: 14., x2: 258., y2: 74., color: Color::Line },
        ring(294., 44., 23., 4.2, Metric::GpuLoad, Color::Gpu),
        apple_metric(294., 44., Metric::GpuLoad, 13.5, Weight::Bold, Align::Center, false, Color::Text),
        apple_text(328., 20., "GPU", 10., Weight::Bold, Align::Left, Color::Gpu),
        apple_metric(328., 35., Metric::GpuTemp, 21., Weight::Bold, Align::Left, true, Color::Text),
        apple_text(390., 11., "Power", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(500., 11., Metric::GpuPower, 10., Weight::Bold, Align::Right, true, Color::Text),
        Element::Bar { x: 390., y: 26., w: 110., h: 3., color: Color::Gpu, metric: Metric::GpuPower, max: 175. },
        apple_text(390., 34., "Clock", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(500., 34., Metric::GpuClock, 10., Weight::Bold, Align::Right, true, Color::Text),
        Element::Bar { x: 390., y: 49., w: 110., h: 3., color: Color::Gpu, metric: Metric::GpuClock, max: 3000. },
        apple_text(390., 57., "VRAM", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(500., 57., Metric::VramUsed, 10., Weight::Bold, Align::Right, true, Color::Text),
        Element::Bar { x: 390., y: 72., w: 110., h: 3., color: Color::Gpu, metric: Metric::VramUsed, max: 16. },
        Element::Line { x: 514., y: 14., x2: 514., y2: 74., color: Color::Line },
        apple_text(526., 12., "FPS", 10., Weight::Bold, Align::Left, Color::Accent),
        apple_metric(526., 26., Metric::Fps, 23., Weight::Bold, Align::Left, false, Color::Text),
        apple_text(604., 14., "1%", 9., Weight::Bold, Align::Right, Color::Muted),
        apple_metric(654., 14., Metric::Fps1Low, 10.5, Weight::Bold, Align::Right, false, Color::Text),
        apple_text(604., 34., "FT", 9., Weight::Bold, Align::Right, Color::Muted),
        apple_metric(654., 34., Metric::FrameMs, 10., Weight::Bold, Align::Right, true, Color::Text),
        Element::Graph {
            x: 526.,
            y: 62.,
            w: 128.,
            h: 13.,
            color: Color::Accent,
            metric: Metric::FrameMs,
            min: 0.,
            max: 50.,
            target: 0.,
            history_seconds: 40.,
        },
    ];
    StudioPreset {
        preset_version: STUDIO_PRESET_VERSION,
        id: "meters".into(),
        name: "Meters".into(),
        category: "Compact".into(),
        description: "Telemetry bar with load rings and slim inline power, clock, and memory bars.".into(),
        size_dip: StudioSizeDip {
            width: 668.,
            height: 88.,
        },
        anchor: StudioAnchor::TopCenter,
        margin_dip: 16.,
        theme_id: StudioThemeId::Obsidian,
        font_family: "Segoe UI".into(),
        font_fallback: "Segoe UI".into(),
        background: true,
        corner_radius_dip: 18.,
        unavailable_policy: StudioUnavailablePolicy::Dash,
        elements,
    }
}

pub(super) fn apple_panel() -> StudioPreset {
    let elements = vec![
        // CPU section
        apple_text(14., 12., "CPU", 10., Weight::Bold, Align::Left, Color::Cpu),
        apple_text(220., 12., "Load", 9.5, Weight::Bold, Align::Right, Color::Muted),
        apple_metric(14., 24., Metric::CpuTemp, 20., Weight::Bold, Align::Left, true, Color::Text),
        apple_metric(220., 27., Metric::CpuLoad, 16., Weight::Bold, Align::Right, true, Color::Text),
        Element::Graph { x: 14., y: 54., w: 72., h: 34., color: Color::Cpu, metric: Metric::CpuLoad, min: 0., max: 100., target: 0., history_seconds: 40. },
        apple_text(96., 52., "Power", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(220., 51., Metric::CpuPower, 10.5, Weight::Bold, Align::Right, true, Color::Text),
        apple_text(96., 66., "Clock", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(220., 65., Metric::CpuClock, 10.5, Weight::Bold, Align::Right, true, Color::Text),
        apple_text(96., 80., "RAM", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(220., 79., Metric::RamUsed, 10.5, Weight::Bold, Align::Right, true, Color::Text),
        Element::Line { x: 14., y: 99., x2: 220., y2: 99., color: Color::Line },
        // GPU section
        apple_text(14., 108., "GPU", 10., Weight::Bold, Align::Left, Color::Gpu),
        apple_text(220., 108., "Load", 9.5, Weight::Bold, Align::Right, Color::Muted),
        apple_metric(14., 120., Metric::GpuTemp, 20., Weight::Bold, Align::Left, true, Color::Text),
        apple_metric(220., 123., Metric::GpuLoad, 16., Weight::Bold, Align::Right, true, Color::Text),
        Element::Graph { x: 14., y: 150., w: 72., h: 34., color: Color::Gpu, metric: Metric::GpuLoad, min: 0., max: 100., target: 0., history_seconds: 40. },
        apple_text(96., 148., "Power", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(220., 147., Metric::GpuPower, 10.5, Weight::Bold, Align::Right, true, Color::Text),
        apple_text(96., 162., "Clock", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(220., 161., Metric::GpuClock, 10.5, Weight::Bold, Align::Right, true, Color::Text),
        apple_text(96., 176., "VRAM", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(220., 175., Metric::VramUsed, 10.5, Weight::Bold, Align::Right, true, Color::Text),
        Element::Line { x: 14., y: 195., x2: 220., y2: 195., color: Color::Line },
        // FPS section
        apple_text(14., 204., "FPS", 10., Weight::Bold, Align::Left, Color::Accent),
        apple_metric(14., 218., Metric::Fps, 25., Weight::Bold, Align::Left, false, Color::Text),
        apple_text(126., 205., "1%", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(220., 205., Metric::Fps1Low, 10.5, Weight::Bold, Align::Right, false, Color::Text),
        apple_text(126., 220., "0.1%", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(220., 220., Metric::Fps01Low, 10.5, Weight::Bold, Align::Right, false, Color::Text),
        apple_text(126., 235., "FT", 9.5, Weight::Bold, Align::Left, Color::Muted),
        apple_metric(220., 235., Metric::FrameMs, 10.5, Weight::Bold, Align::Right, true, Color::Text),
        Element::Graph { x: 14., y: 258., w: 206., h: 18., color: Color::Accent, metric: Metric::FrameMs, min: 0., max: 50., target: 0., history_seconds: 40. },
    ];
    StudioPreset {
        preset_version: STUDIO_PRESET_VERSION,
        id: "side-stack".into(),
        name: "Side Stack".into(),
        category: "Benchmark".into(),
        description: "Vertical side panel with load graphs, FPS lows, and frametime.".into(),
        size_dip: StudioSizeDip {
            width: 234.,
            height: 292.,
        },
        anchor: StudioAnchor::TopRight,
        margin_dip: 16.,
        theme_id: StudioThemeId::Obsidian,
        font_family: "Segoe UI".into(),
        font_fallback: "Segoe UI".into(),
        background: true,
        corner_radius_dip: 18.,
        unavailable_policy: StudioUnavailablePolicy::Dash,
        elements,
    }
}
