//! Comprehensive unit & contract tests for `preysense-overlay`.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use preysense_config::schema::{
    ConfigurationStore, OverlayOrientation, OverlayPreferences, OverlaySlot,
};
use preysense_config::themes::{self as config_themes};
use preysense_contracts::{
    ApplicationTheme, GpuSensorSupply, OverlayTheme, TelemetrySample, TelemetrySnapshot,
    TemperatureUnit,
};
use preysense_overlay::config::{AppConfig, OverlayDemandState, OverlayMetricCoupling};
use preysense_overlay::etw_fps::{
    DXGI_PROVIDER_ID, DXGKRNL_OPCODE_START, DXGKRNL_PROVIDER_ID, DXGKRNL_TASK_FLIP,
    EVENT_DXGI_PRESENT_START, EtwFpsMonitor, FrameTimestampBuffer, classify_event_record,
};
use preysense_overlay::graphs::{
    GRAPH_SAMPLE_COUNT, GraphKey, GraphPlotStyle, GraphRingBuffer, GraphStore, TraceDashStyle,
    build_graph_plot, effective_corner_radius,
};
use preysense_overlay::hud::{
    ForegroundStateTracker, HardwareOverlay, HardwareOverlayManager, is_desktop_app,
    is_screenshot_app,
};
use preysense_overlay::layout::{
    EstimatedTextMeasurer, FpsVisibilityState, GridCell, LayoutInputs, LayoutWidthCache, PointI,
    RectI, SizeI, clamp_to_display, compute_anchor_from_position, compute_overlay_layout,
    descriptive_label, effective_scale, place_anchored_position, place_configured_position,
    reposition_for_resize, scale_for_percent, snap_scale_percent,
};
use preysense_overlay::native::OVERLAY_WINDOW_EX_STYLE;
use preysense_overlay::renderer::OverlayRenderer;
use preysense_overlay::telemetry::{
    CpuThrottleReasonText, GpuThrottleReasonText, OverlayHardwareState, OverlayTelemetrySnapshot,
    TelemetryText, UNAVAILABLE_TEXT, decode_package_throttle_reasons, read_graph_value,
};
use preysense_overlay::themes::{
    ALL_OVERLAY_THEMES, ResolvedOverlayAppearance, RgbaColor, apply_overlay_theme,
    effective_background_alpha_percent, overlay_graph_colors, resolve_overlay_theme,
    resolve_overlay_theme_numeric,
};
use preysense_platform::windows::Win32::System::Diagnostics::Etw::{
    EVENT_HEADER_FLAG_32_BIT_HEADER, EVENT_RECORD,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

fn temp_config_path(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!("preysense-overlay-{tag}-{nanos}.json"))
}

// ---------------------------------------------------------------------------
// Throttle bitmasks
// ---------------------------------------------------------------------------

#[test]
fn cpu_throttle_reason_text_matches_ia32_package_therm_status_bits() {
    assert_eq!(CpuThrottleReasonText::format(None), "-");
    assert_eq!(CpuThrottleReasonText::format(Some(0)), "None");
    assert_eq!(CpuThrottleReasonText::format(Some(0x400)), "Pwr");
    assert_eq!(CpuThrottleReasonText::format(Some(0x001)), "Thrm");
    assert_eq!(CpuThrottleReasonText::format(Some(0x004)), "PROCHOT");
    assert_eq!(CpuThrottleReasonText::format(Some(0x010)), "Crit");
    assert_eq!(CpuThrottleReasonText::format(Some(0x040)), "Thrm1");
    assert_eq!(CpuThrottleReasonText::format(Some(0x100)), "Thrm2");
    assert_eq!(
        CpuThrottleReasonText::format(Some(0x405)),
        "Pwr/Thrm/PROCHOT"
    );
    assert_eq!(CpuThrottleReasonText::format(Some(0x800)), "Other");
    assert_eq!(CpuThrottleReasonText::format(Some(0xC00)), "Pwr/Other");

    // Sticky log bits (0x002, 0x008, 0x800) must be masked out.
    assert_eq!(decode_package_throttle_reasons(0xC0F), 0x405);
}

#[test]
fn gpu_throttle_reason_text_matches_nvml_clocks_event_bitmask() {
    assert_eq!(GpuThrottleReasonText::format(None), "-");
    assert_eq!(GpuThrottleReasonText::format(Some(0)), "None");
    assert_eq!(GpuThrottleReasonText::format(Some(0x004)), "Pwr");
    assert_eq!(GpuThrottleReasonText::format(Some(0x020)), "Thrm");
    assert_eq!(GpuThrottleReasonText::format(Some(0x040)), "HWThrm");
    assert_eq!(GpuThrottleReasonText::format(Some(0x080)), "Brake");
    assert_eq!(GpuThrottleReasonText::format(Some(0x200)), "Board");
    assert_eq!(GpuThrottleReasonText::format(Some(0x400)), "VRel");
    assert_eq!(GpuThrottleReasonText::format(Some(0x008)), "HWSlw");
    assert_eq!(GpuThrottleReasonText::format(Some(0x002)), "Clock");
    assert_eq!(GpuThrottleReasonText::format(Some(0x010)), "Sync");
    assert_eq!(GpuThrottleReasonText::format(Some(0x100)), "Disp");
    assert_eq!(GpuThrottleReasonText::format(Some(0x001)), "Idle");
    assert_eq!(GpuThrottleReasonText::format(Some(0x024)), "Pwr/Thrm");
    assert_eq!(
        GpuThrottleReasonText::format(Some(0x8000 | 0x400)),
        "VRel/Other"
    );
}

// ---------------------------------------------------------------------------
// Telemetry formatting & hardware state
// ---------------------------------------------------------------------------

#[test]
fn telemetry_text_formats_power_and_unavailable_em_dash() {
    assert_eq!(TelemetryText::format_power(Some(0.0)), "0.0W");
    assert_eq!(TelemetryText::format_power(Some(45.26)), "45.3W");
    assert_eq!(TelemetryText::format_power_spaced(Some(0.0)), "0.0 W");
    assert_eq!(TelemetryText::format_power_spaced(Some(65.5)), "65.5 W");
    assert_eq!(TelemetryText::format_power(None), UNAVAILABLE_TEXT);
    assert_eq!(
        TelemetryText::format_power(Some(f64::NAN)),
        UNAVAILABLE_TEXT
    );
    assert_eq!(
        TelemetryText::format_power(Some(f64::INFINITY)),
        UNAVAILABLE_TEXT
    );
    assert_eq!(TelemetryText::format_power(Some(-1.0)), UNAVAILABLE_TEXT);

    assert_eq!(
        TelemetryText::format_temperature_parts(Some(0.0), TemperatureUnit::Celsius),
        (UNAVAILABLE_TEXT.to_owned(), "")
    );
    assert_eq!(
        TelemetryText::format_temperature_parts(Some(72.4), TemperatureUnit::Celsius),
        ("72".to_owned(), "°C")
    );
    assert_eq!(
        TelemetryText::format_temperature_parts(Some(100.0), TemperatureUnit::Fahrenheit),
        ("212".to_owned(), "°F")
    );
    assert_eq!(
        TelemetryText::format_fan_parts(Some(0)),
        ("0".to_owned(), "RPM")
    );
    assert_eq!(
        TelemetryText::format_fan_parts(Some(-1)),
        (UNAVAILABLE_TEXT.to_owned(), "")
    );
    assert_eq!(
        TelemetryText::format_fan_parts(None),
        (UNAVAILABLE_TEXT.to_owned(), "")
    );
}

#[test]
fn hardware_state_clears_stale_gpu_metrics_when_asleep() {
    let mut state = OverlayHardwareState::default();
    let active = OverlayTelemetrySnapshot {
        is_valid: true,
        gpu_in_use: true,
        cpu_temp: Some(68.0),
        gpu_temp: Some(71.0),
        gpu_power_watts: Some(85.4),
        gpu_usage: Some(92),
        gpu_active_clock_mhz: Some(2100),
        vram_used_mb: Some(4096),
        gpu_throttle_reasons: Some(0x004),
        ..Default::default()
    };
    state.apply_snapshot(&active);
    assert_eq!(state.gpu_temp, Some(71.0));
    assert_eq!(state.gpu_power, Some(85.4));

    let asleep = OverlayTelemetrySnapshot {
        is_valid: true,
        gpu_in_use: false,
        cpu_temp: Some(50.0),
        gpu_temp: Some(71.0),
        gpu_power_watts: Some(85.4),
        ..Default::default()
    };
    state.apply_snapshot(&asleep);
    assert_eq!(state.cpu_temp, Some(50.0));
    assert_eq!(state.gpu_temp, None);
    assert_eq!(state.gpu_power, None);
    assert_eq!(state.gpu_usage, None);
    assert_eq!(state.gpu_active_mhz, None);
    assert_eq!(state.vram_used_mb, None);
    assert_eq!(state.gpu_throttle_reasons, None);

    // Contract conversion respects ConfirmedAsleep.
    let mut contract_snap = TelemetrySnapshot::default();
    contract_snap.gpu.supply = GpuSensorSupply::ConfirmedAsleep;
    contract_snap.gpu.temp_celsius = TelemetrySample::fresh(70, 1);
    contract_snap.cpu.temp_celsius = TelemetrySample::fresh(55, 1);
    let converted = OverlayTelemetrySnapshot::from(&contract_snap);
    assert!(!converted.gpu_in_use);
    assert_eq!(converted.gpu_temp, None);
    assert_eq!(converted.cpu_temp, Some(55.0));
}

#[test]
fn telemetry_graph_value_rejects_invalid_and_negative() {
    let snap = OverlayTelemetrySnapshot {
        cpu_usage: Some(42),
        gpu_power_watts: Some(-5.0),
        cpu_temp: Some(f32::NAN),
        gpu_rpm: Some(0),
        ..Default::default()
    };
    assert_eq!(read_graph_value(&snap, "Usage", false), 42.0);
    assert!(read_graph_value(&snap, "Power", true).is_nan());
    assert!(read_graph_value(&snap, "Temperature", false).is_nan());
    assert_eq!(read_graph_value(&snap, "Fan Speed", true), 0.0);
    assert!(read_graph_value(&snap, "Clock", false).is_nan());
    assert!(read_graph_value(&snap, "Effective Clock", true).is_nan());
}

// ---------------------------------------------------------------------------
// All 12 overlay themes & Minimal opacity preservation
// ---------------------------------------------------------------------------

#[test]
fn all_twelve_themes_resolve_and_have_distinct_cpu_gpu_trace_colors() {
    assert_eq!(ALL_OVERLAY_THEMES.len(), 12);
    assert_eq!(
        OverlayPreferences::default().theme,
        OverlayTheme::MatchApplication
    );

    for raw in [
        "unknown",
        "99",
        "Dark, Light",
        "",
        "LegacyAMOLED",
        "2147483648",
    ] {
        assert_eq!(resolve_overlay_theme(raw), OverlayTheme::MatchApplication);
    }
    assert_eq!(resolve_overlay_theme("dark"), OverlayTheme::Dark);
    assert_eq!(resolve_overlay_theme("11"), OverlayTheme::Minimal);
    assert_eq!(
        resolve_overlay_theme_numeric(99),
        OverlayTheme::MatchApplication
    );

    for (idx, theme) in ALL_OVERLAY_THEMES.iter().copied().enumerate() {
        assert_eq!(resolve_overlay_theme_numeric(idx as i64), theme);
        let (cpu, gpu) = overlay_graph_colors(theme, ApplicationTheme::Graphite, None);
        assert_ne!(
            cpu, gpu,
            "CPU and GPU graph colors must differ for {theme:?}"
        );
    }

    // Dark is true black.
    let dark_prefs = OverlayPreferences {
        theme: OverlayTheme::Dark,
        ..Default::default()
    };
    let dark_app =
        ResolvedOverlayAppearance::resolve(&dark_prefs, ApplicationTheme::Graphite, None);
    assert_eq!(dark_app.background.r, 0);
    assert_eq!(dark_app.background.g, 0);
    assert_eq!(dark_app.background.b, 0);

    // MatchApplication follows active application theme without modifying either preference.
    let match_prefs = OverlayPreferences::default();
    let nord_app = ResolvedOverlayAppearance::resolve(&match_prefs, ApplicationTheme::Nord, None);
    let expected_nord = config_themes::application_palette(ApplicationTheme::Nord, None);
    assert_eq!(
        nord_app.background.with_alpha(255),
        RgbaColor::from_hex(&expected_nord.background).unwrap()
    );
}

#[test]
fn minimal_theme_makes_panel_transparent_while_preserving_saved_opacity() {
    let mut prefs = OverlayPreferences {
        theme: OverlayTheme::Dark,
        background_opacity_percent: 63,
        text_opacity_percent: 78,
        show_background_shading: true,
        enabled: true,
        show_fps: false,
        scale_percent: 125,
        position_horizontal: "Right".to_owned(),
        ..Default::default()
    };
    let original_slots = prefs.slots.clone();

    apply_overlay_theme(&mut prefs, OverlayTheme::Minimal);
    assert_eq!(prefs.background_opacity_percent, 63);
    assert_eq!(prefs.text_opacity_percent, 78);
    assert_eq!(
        effective_background_alpha_percent(prefs.theme, prefs.background_opacity_percent),
        0
    );
    let minimal_resolved =
        ResolvedOverlayAppearance::resolve(&prefs, ApplicationTheme::Graphite, None);
    assert_eq!(minimal_resolved.bg_alpha, 0);
    assert_eq!(minimal_resolved.text_alpha, (78.0_f64 * 2.55).round() as u8);
    assert_eq!(minimal_resolved.background.a, 0);
    assert_eq!(prefs.slots, original_slots);
    assert!(prefs.enabled);
    assert!(!prefs.show_fps);
    assert_eq!(prefs.scale_percent, 125);
    assert_eq!(prefs.position_horizontal, "Right");

    // Switching back to Dark restores saved opacity 63%.
    apply_overlay_theme(&mut prefs, OverlayTheme::Dark);
    assert_eq!(
        effective_background_alpha_percent(prefs.theme, prefs.background_opacity_percent),
        63
    );
    let dark_resolved =
        ResolvedOverlayAppearance::resolve(&prefs, ApplicationTheme::Graphite, None);
    assert_eq!(dark_resolved.bg_alpha, (63.0_f64 * 2.55).round() as u8);
}

#[test]
fn native_window_ex_style_includes_all_click_through_flags() {
    let bits = OVERLAY_WINDOW_EX_STYLE.0;
    assert_ne!(bits & WS_EX_LAYERED.0, 0);
    assert_ne!(bits & WS_EX_TRANSPARENT.0, 0);
    assert_ne!(bits & WS_EX_TOPMOST.0, 0);
    assert_ne!(bits & WS_EX_NOACTIVATE.0, 0);
    assert_ne!(bits & WS_EX_TOOLWINDOW.0, 0);
}

// ---------------------------------------------------------------------------
// Metric coupling & graph ring buffers / dashed GPU trace specs
// ---------------------------------------------------------------------------

#[test]
fn metric_coupling_removes_obsolete_and_expands_both_orientations() {
    let slots = vec![
        OverlaySlot {
            row: Some(0),
            column: Some(0),
            cpu_metric: "Battery Temp".to_owned(),
            gpu_metric: "None".to_owned(),
            show_graph: true,
        },
        OverlaySlot {
            row: Some(0),
            column: Some(1),
            cpu_metric: "Usage".to_owned(),
            gpu_metric: "Usage".to_owned(),
            show_graph: true,
        },
        OverlaySlot {
            row: Some(0),
            column: Some(2),
            cpu_metric: "None".to_owned(),
            gpu_metric: "Clock".to_owned(),
            show_graph: false,
        },
        OverlaySlot {
            row: Some(0),
            column: Some(3),
            cpu_metric: "Throttle Reason".to_owned(),
            gpu_metric: "PerfCap Reason".to_owned(),
            show_graph: true,
        },
    ];

    let normalized = OverlayMetricCoupling::normalize_to_coupled(&slots);
    assert_eq!(normalized.len(), 3);
    assert_eq!(normalized[0].cpu_metric, "Usage");
    assert_eq!(normalized[0].gpu_metric, "Usage");
    assert_eq!(normalized[1].cpu_metric, "Effective Clock");
    assert_eq!(normalized[1].gpu_metric, "Clock");

    let horiz = OverlayMetricCoupling::expand_for_layout(
        &normalized,
        OverlayOrientation::Horizontal,
        true,
        true,
    );
    assert_eq!(horiz.len(), 6);
    assert_eq!(horiz[0].row, Some(0));
    assert_eq!(horiz[1].row, Some(1));
    assert!(horiz[0].show_graph);
    assert!(horiz[1].show_graph);
    // PerfCap does not support graphs.
    assert!(!horiz[4].show_graph);
    assert!(!horiz[5].show_graph);

    let vert = OverlayMetricCoupling::expand_for_layout(
        &normalized,
        OverlayOrientation::Vertical,
        true,
        true,
    );
    assert_eq!(vert[0].column, Some(0));
    assert_eq!(vert[1].column, Some(1));
    assert_eq!(vert[2].row, Some(1));

    let empty = OverlayMetricCoupling::expand_for_layout(
        &normalized,
        OverlayOrientation::Horizontal,
        false,
        false,
    );
    assert!(empty.is_empty());
}

#[test]
fn graph_ring_buffer_wraps_oldest_to_newest_and_gpu_trace_is_dashed_when_shared() {
    let mut ring = GraphRingBuffer::new();
    for i in 0..75 {
        ring.push(i as f32);
    }
    assert_eq!(ring.len(), GRAPH_SAMPLE_COUNT);
    let values = ring.to_vec();
    assert_eq!(values.first(), Some(&15.0));
    assert_eq!(values.last(), Some(&74.0));

    let coupled = vec![OverlaySlot {
        row: Some(0),
        column: Some(0),
        cpu_metric: "Usage".to_owned(),
        gpu_metric: "Usage".to_owned(),
        show_graph: true,
    }];
    let cpu_color = RgbaColor::new(0x00, 0xAE, 0xC7, 255);
    let gpu_color = RgbaColor::new(0xA7, 0x8B, 0xFA, 255);

    for orientation in [OverlayOrientation::Horizontal, OverlayOrientation::Vertical] {
        let expanded = OverlayMetricCoupling::expand_for_layout(&coupled, orientation, true, true);
        let mut store = GraphStore::new();
        store.configure(&expanded);
        for i in 0..30 {
            let snap = OverlayTelemetrySnapshot {
                gpu_in_use: true,
                cpu_usage: if i == 15 { None } else { Some(60) },
                gpu_usage: Some(35),
                ..Default::default()
            };
            store.record(&snap);
        }
        let cells = vec![
            GridCell {
                slot: 0,
                row: 0,
                col: 0,
            },
            GridCell {
                slot: 1,
                row: 0,
                col: 1,
            },
        ];
        let style = GraphPlotStyle {
            panel_fill: RgbaColor::new(0, 0, 0, 200),
            cpu_color,
            gpu_color,
            scale: 2.0,
        };
        let plot = build_graph_plot(&store, RectI::new(0, 0, 128, 36), &cells, Some(0), style)
            .expect("plot built");

        assert_eq!(plot.peak, 100.0);
        assert_eq!(plot.traces.len(), 2);
        // CPU solid cyan, split into 2 segments by the NaN gap at i == 15.
        assert_eq!(plot.traces[0].dash_style, TraceDashStyle::Solid);
        assert_eq!(plot.traces[0].stroke_color, cpu_color);
        assert_eq!(plot.traces[0].fill_color.a, 51);
        assert_eq!(plot.traces[0].segments.len(), 2);
        // A half-full history should already use the complete plot width.
        assert_eq!(plot.traces[0].segments[0].points[0].x, 0.0);
        assert_eq!(plot.traces[0].segments[1].points.last().unwrap().x, 128.0);
        // GPU dashed violet whenever sharing a plot in BOTH orientations.
        assert_eq!(plot.traces[1].dash_style, TraceDashStyle::Dashed);
        assert_eq!(plot.traces[1].stroke_color, gpu_color);
        assert_eq!(plot.traces[1].fill_color.a, 51);

        // Single-series GPU plot stays solid.
        let single = build_graph_plot(&store, RectI::new(0, 0, 128, 36), &[cells[1]], None, style)
            .expect("single plot built");
        assert_eq!(single.traces.len(), 1);
        assert_eq!(single.traces[0].dash_style, TraceDashStyle::Solid);
    }

    // Store retains history across reconfiguration for unchanged keys.
    let mut store = GraphStore::new();
    let expanded = OverlayMetricCoupling::expand_for_layout(
        &coupled,
        OverlayOrientation::Horizontal,
        true,
        false,
    );
    store.configure(&expanded);
    store.record(&OverlayTelemetrySnapshot {
        cpu_usage: Some(88),
        ..Default::default()
    });
    store.configure(&expanded);
    assert_eq!(
        store
            .history(&GraphKey::new("Usage", false))
            .unwrap()
            .to_vec(),
        vec![88.0]
    );
    assert_eq!(effective_corner_radius(10, 4, 6), 2.0);
}

// ---------------------------------------------------------------------------
// Layout math (horizontal/vertical, DPI scaling, anchors, clamping, jitter)
// ---------------------------------------------------------------------------

#[test]
fn layout_horizontal_vertical_graph_spacing_and_dpi_scaling() {
    assert_eq!(scale_for_percent(100), 2.0);
    assert_eq!(effective_scale(100, 1.0), 2.0);
    assert_eq!(effective_scale(100, 1.5), 3.0);
    assert_eq!(effective_scale(150, 1.25), 3.75);
    assert_eq!(snap_scale_percent(123), 125);
    assert_eq!(snap_scale_percent(10), 50);
    assert_eq!(snap_scale_percent(999), 200);

    let mut measurer = EstimatedTextMeasurer;
    let mut cache = LayoutWidthCache::new();
    let hw = OverlayHardwareState {
        cpu_usage: Some(50),
        gpu_usage: Some(40),
        ..Default::default()
    };

    for orientation in [OverlayOrientation::Horizontal, OverlayOrientation::Vertical] {
        let col_cpu = vec!["Usage".to_owned()];
        let col_gpu = vec!["None".to_owned()];
        let rows = vec![Some(0)];
        let cols = vec![Some(0)];

        let empty_graphs = GraphStore::new();
        let base = compute_overlay_layout(
            &LayoutInputs {
                scale: 2.0,
                orientation,
                columns: 1,
                column_cpu: &col_cpu,
                column_gpu: &col_gpu,
                slot_rows: &rows,
                slot_cols: &cols,
                show_fps: false,
                fps_value: -1,
                show_headers: true,
                show_labels: true,
                entry_gap_pixels: 6,
                temp_unit: TemperatureUnit::Celsius,
                hardware: &hw,
                graphs: &empty_graphs,
            },
            &mut measurer,
            &mut cache,
        );

        let mut with_graph_store = GraphStore::new();
        with_graph_store.configure(&[OverlaySlot {
            row: Some(0),
            column: Some(0),
            cpu_metric: "Usage".to_owned(),
            gpu_metric: "None".to_owned(),
            show_graph: true,
        }]);
        let with_graph = compute_overlay_layout(
            &LayoutInputs {
                scale: 2.0,
                orientation,
                columns: 1,
                column_cpu: &col_cpu,
                column_gpu: &col_gpu,
                slot_rows: &rows,
                slot_cols: &cols,
                show_fps: false,
                fps_value: -1,
                show_headers: true,
                show_labels: true,
                entry_gap_pixels: 6,
                temp_unit: TemperatureUnit::Celsius,
                hardware: &hw,
                graphs: &with_graph_store,
            },
            &mut measurer,
            &mut cache,
        );

        if orientation == OverlayOrientation::Horizontal {
            assert_eq!(with_graph.width, base.width + 2 * (preysense_overlay::GRAPH_WIDTH + 6));
            assert_eq!(with_graph.height, base.height);
        } else {
            assert_eq!(with_graph.width, base.width);
            assert_eq!(with_graph.height, base.height + 48);
        }
    }

    assert_eq!(descriptive_label("Temperature", false), "Tmp");
    assert_eq!(descriptive_label("Effective Clock", false), "Clk");
    assert_eq!(descriptive_label("Clock", true), "Clk");
    assert_eq!(descriptive_label("Memory", false), "RAM");
    assert_eq!(descriptive_label("Memory", true), "VRAM");
    assert_eq!(descriptive_label("PerfCap Reason", true), "Cap");
}

#[test]
fn layout_vertical_headers_and_labels_produce_separate_chips() {
    let mut measurer = EstimatedTextMeasurer;
    let mut cache = LayoutWidthCache::new();
    let hw = OverlayHardwareState::default();
    let graphs = GraphStore::new();
    let col_cpu = vec![
        "Temperature".to_owned(),
        "None".to_owned(),
        "Usage".to_owned(),
        "None".to_owned(),
    ];
    let col_gpu = vec![
        "None".to_owned(),
        "Temperature".to_owned(),
        "None".to_owned(),
        "Usage".to_owned(),
    ];
    let rows = vec![Some(0), Some(0), Some(1), Some(1)];
    let cols = vec![Some(0), Some(1), Some(0), Some(1)];

    let with_headers = compute_overlay_layout(
        &LayoutInputs {
            scale: 2.0,
            orientation: OverlayOrientation::Vertical,
            columns: 2,
            column_cpu: &col_cpu,
            column_gpu: &col_gpu,
            slot_rows: &rows,
            slot_cols: &cols,
            show_fps: false,
            fps_value: -1,
            show_headers: true,
            show_labels: true,
            entry_gap_pixels: 6,
            temp_unit: TemperatureUnit::Celsius,
            hardware: &hw,
            graphs: &graphs,
        },
        &mut measurer,
        &mut cache,
    );
    // 2 header chips + 2 label chips + 4 value chips = 8 chips.
    assert_eq!(with_headers.text_panel_rects.len(), 8);
    assert!(with_headers.text_panel_rects[0].left() > with_headers.text_panel_rect.left());
    assert!(with_headers.text_panel_rects[4].left() > with_headers.text_panel_rects[3].right());

    let no_headers = compute_overlay_layout(
        &LayoutInputs {
            scale: 2.0,
            orientation: OverlayOrientation::Vertical,
            columns: 2,
            column_cpu: &col_cpu,
            column_gpu: &col_gpu,
            slot_rows: &rows,
            slot_cols: &cols,
            show_fps: false,
            fps_value: -1,
            show_headers: false,
            show_labels: true,
            entry_gap_pixels: 6,
            temp_unit: TemperatureUnit::Celsius,
            hardware: &hw,
            graphs: &graphs,
        },
        &mut measurer,
        &mut cache,
    );
    assert_eq!(no_headers.text_panel_rects.len(), 6);
    assert_eq!(no_headers.device_header_height, 0);

    let no_labels = compute_overlay_layout(
        &LayoutInputs {
            scale: 2.0,
            orientation: OverlayOrientation::Vertical,
            columns: 2,
            column_cpu: &col_cpu,
            column_gpu: &col_gpu,
            slot_rows: &rows,
            slot_cols: &cols,
            show_fps: false,
            fps_value: -1,
            show_headers: false,
            show_labels: false,
            entry_gap_pixels: 6,
            temp_unit: TemperatureUnit::Celsius,
            hardware: &hw,
            graphs: &graphs,
        },
        &mut measurer,
        &mut cache,
    );
    assert_eq!(no_labels.text_panel_rects.len(), 4);
}

#[test]
fn display_clamping_corner_anchors_and_resize_edge_pinning() {
    assert_eq!(clamp_to_display(-500, -1920, 0, 2500), -1915);
    assert_eq!(clamp_to_display(500, 0, 1280, 2000), 5);
    assert_eq!(clamp_to_display(2000, 0, 1280, 300), 975);
    assert_eq!(clamp_to_display(-3000, -1920, 0, 300), -1915);

    let primary = RectI::new(0, 0, 1920, 1080);
    let size = SizeI::new(200, 60);

    let top_left = place_configured_position(primary, size, "Left", "Top");
    assert_eq!(top_left, PointI::new(12, 12));

    let bottom_right = place_configured_position(primary, size, "Right", "Bottom");
    assert_eq!(bottom_right, PointI::new(1708, 1008));

    let (anchor, ox, oy) = compute_anchor_from_position(
        primary,
        RectI::new(bottom_right.x, bottom_right.y, size.width, size.height),
    );
    assert_eq!(anchor, 3);
    assert_eq!((ox, oy), (12, 12));

    let restored = place_anchored_position(primary, size, anchor, ox, oy);
    assert_eq!(restored, bottom_right);

    // Growing a bottom-right anchored overlay keeps its bottom-right corner pinned.
    let grown = reposition_for_resize(primary, bottom_right, size, SizeI::new(260, 80));
    assert_eq!(grown.x + 260, bottom_right.x + 200);
    assert_eq!(grown.y + 80, bottom_right.y + 60);
}

#[test]
fn fps_visibility_hysteresis_enforces_show_delay_and_linger() {
    let mut vis = FpsVisibilityState::new();
    vis.update(120.0, 1_000);
    assert!(!vis.is_visible(3_999));
    vis.update(120.0, 4_000);
    assert!(vis.is_visible(4_000));

    // Drop to 0: lingers for 3 seconds then hides.
    vis.update(0.0, 5_000);
    assert!(vis.is_visible(7_999));
    assert!(!vis.is_visible(8_000));
}

// ---------------------------------------------------------------------------
// ETW FPS ring buffer & synthetic present timestamps
// ---------------------------------------------------------------------------

#[test]
fn etw_buffer_computes_fps_frametime_one_percent_low_and_expiration() {
    let freq = 10_000_000_i64; // 10 MHz synthetic QPC
    let mut buf = FrameTimestampBuffer::new();

    // 61 steady presents at 60 Hz across 1 second.
    for i in 0..=60 {
        let t = 1_000_000 + (i * freq) / 60;
        buf.record_present(100, true, t);
    }
    let last_t = 1_000_000 + freq;
    let sample = buf
        .sample_metrics(last_t + freq / 2, freq)
        .expect("valid 60fps sample");
    assert!((sample.fps - 60.0).abs() < 0.1, "fps={}", sample.fps);
    assert!((sample.frame_time_ms - 1000.0 / 60.0).abs() < 0.1);
    assert!((sample.one_percent_low_fps.unwrap() - 60.0).abs() < 0.5);

    // Last async batch at 1.1 s old is still valid; >2 s old expires to None.
    assert!(buf.sample_fps(last_t + (freq * 11) / 10, freq).is_some());
    assert!(buf.sample_fps(last_t + freq * 2 + 1, freq).is_none());

    // 1% low drops when a 50 ms stutter frame occurs in a 10 ms (100 FPS) stream.
    let mut stutter = FrameTimestampBuffer::new();
    let mut cursor = 0_i64;
    stutter.record_present(200, false, cursor);
    for i in 0..99 {
        cursor += if i == 50 { freq / 20 } else { freq / 100 };
        stutter.record_present(200, false, cursor);
    }
    let s = stutter
        .sample_metrics(cursor, freq)
        .expect("stutter sample");
    assert!((s.one_percent_low_fps.unwrap() - 20.0).abs() < 0.5);
    assert!(s.one_percent_low_fps.unwrap() < s.fps);

    // DXGI wins over DxgKrnl for same PID to prevent double counting.
    let mut dedup = FrameTimestampBuffer::new();
    dedup.record_present(300, false, 1000);
    dedup.record_present(300, true, 2000);
    dedup.record_present(300, false, 2100);
    assert_eq!(dedup.filled(), 2);
    assert!(dedup.is_dxgi_active());

    // PID switch resets the buffer cleanly.
    dedup.record_present(301, false, 3000);
    assert_eq!(dedup.filled(), 1);
    assert!(!dedup.is_dxgi_active());
}

#[test]
fn classify_event_record_filters_test_presents_and_providers() {
    let mut rec = EVENT_RECORD::default();
    rec.EventHeader.ProviderId = DXGI_PROVIDER_ID;
    rec.EventHeader.EventDescriptor.Id = EVENT_DXGI_PRESENT_START;
    rec.EventHeader.ProcessId = 42;
    rec.EventHeader.TimeStamp = 999;

    // 64-bit payload with DXGI_PRESENT_TEST flag set must be dropped.
    let mut payload_64 = [0u8; 12];
    payload_64[8..12].copy_from_slice(&1u32.to_le_bytes());
    rec.UserData = payload_64.as_mut_ptr() as *mut c_void;
    rec.UserDataLength = payload_64.len() as u16;
    // SAFETY: `payload_64` is live and matches `UserDataLength`.
    assert_eq!(unsafe { classify_event_record(&rec, 42) }, None);

    // Clear test flag -> accepted as DXGI present.
    payload_64[8..12].copy_from_slice(&0u32.to_le_bytes());
    let accepted =
        // SAFETY: `payload_64` is live and matches `UserDataLength`.
        unsafe { classify_event_record(&rec, 42) };
    assert_eq!(accepted, Some((true, 999)));

    // 32-bit header checks offset 4 instead of 8.
    let mut payload_32 = [0u8; 8];
    payload_32[4..8].copy_from_slice(&1u32.to_le_bytes());
    rec.EventHeader.Flags = EVENT_HEADER_FLAG_32_BIT_HEADER as u16;
    rec.UserData = payload_32.as_mut_ptr() as *mut c_void;
    rec.UserDataLength = payload_32.len() as u16;
    // SAFETY: `payload_32` is live and matches `UserDataLength`.
    assert_eq!(unsafe { classify_event_record(&rec, 42) }, None);

    // DxgKrnl Flip Start accepted as non-DXGI.
    let mut dxg = EVENT_RECORD::default();
    dxg.EventHeader.ProviderId = DXGKRNL_PROVIDER_ID;
    dxg.EventHeader.EventDescriptor.Task = DXGKRNL_TASK_FLIP;
    dxg.EventHeader.EventDescriptor.Opcode = DXGKRNL_OPCODE_START;
    dxg.EventHeader.ProcessId = 77;
    dxg.EventHeader.TimeStamp = 12345;
    let dxg_match =
        // SAFETY: No `UserData` read for DxgKrnl events.
        unsafe { classify_event_record(&dxg, 77) };
    assert_eq!(dxg_match, Some((false, 12345)));
    // SAFETY: Wrong PID must be ignored.
    assert_eq!(unsafe { classify_event_record(&dxg, 78) }, None);
}

#[test]
fn etw_monitor_new_is_idle_and_stop_is_idempotent() {
    let monitor = EtwFpsMonitor::new();
    assert!(!monitor.is_running());
    assert!(!monitor.is_stopped());
    assert_eq!(monitor.target_pid(), 0);
    monitor.stop();
    monitor.stop();
    assert!(monitor.is_stopped());
    assert!(!monitor.is_running());
}

// ---------------------------------------------------------------------------
// Foreground tracker & lazy manager
// ---------------------------------------------------------------------------

#[test]
fn foreground_tracker_handles_own_desktop_and_screenshot_apps() {
    assert!(is_desktop_app("CHROME"));
    assert!(is_screenshot_app("snippingtool"));
    assert!(is_screenshot_app("Facet"));

    let mut tracker = ForegroundStateTracker::new(1000);
    let game = tracker.evaluate(2000, Some(0), |_| Some("Cyberpunk2077".to_owned()));
    assert_eq!(game.target_pid_update, Some(2000));
    assert!(game.reset_fps_display);
    assert_eq!(tracker.shown_pid(), 2000);

    // Focusing our own app keeps tracking the previously shown game PID.
    let own = tracker.evaluate(1000, Some(2000), |_| Some("PreySense".to_owned()));
    assert_eq!(own.target_pid_update, Some(2000));
    assert!(!own.reset_fps_display);

    // Switching from own app to desktop preserves overlay after UI hide.
    let desk = tracker.evaluate(3000, Some(2000), |_| Some("chrome".to_owned()));
    assert!(tracker.keep_overlay_after_ui_hide());
    assert_eq!(desk.target_pid_update, Some(2000));

    // Screenshot tool hides overlay.
    let shot = tracker.evaluate(4000, Some(2000), |_| Some("ShareX".to_owned()));
    assert!(shot.screenshot_hidden);
    assert!(tracker.screenshot_hidden());
}

#[test]
fn manager_reposition_while_stopped_does_not_allocate_overlay() {
    let path = temp_config_path("reposition");
    let (store, _) = ConfigurationStore::open(&path).unwrap();
    let store = Arc::new(store);
    let mgr = HardwareOverlayManager::with_store(Arc::clone(&store));
    assert!(!mgr.is_allocated());
    assert!(!mgr.is_active());

    mgr.reposition("Right", "Bottom", true);
    assert!(!mgr.is_allocated());
    assert_eq!(store.snapshot().overlay.position_horizontal, "Right");
    assert_eq!(store.snapshot().overlay.position_vertical, "Bottom");

    let mut prefs = store.snapshot().overlay;
    assert!(AppConfig::set_int(&mut prefs, "overlay_scale_percent", 125));
    assert_eq!(prefs.scale_percent, 125);
    assert!(!AppConfig::set_int(&mut prefs, "nonexistent", 1));
    assert!(!OverlayDemandState::INACTIVE.is_active());

    let _ = std::fs::remove_file(&path);
}

#[test]
fn outline_text_skips_semi_opaque_panels_and_dpi_helper_is_bounded() {
    let op75 = OverlayPreferences {
        theme: OverlayTheme::Dark,
        background_opacity_percent: 75,
        ..Default::default()
    };
    let resolved_75 =
        ResolvedOverlayAppearance::resolve(&op75, ApplicationTheme::Graphite, None);
    assert!(!resolved_75.outline_text);

    let op40 = OverlayPreferences {
        theme: OverlayTheme::Dark,
        background_opacity_percent: 40,
        ..Default::default()
    };
    let resolved_40 =
        ResolvedOverlayAppearance::resolve(&op40, ApplicationTheme::Graphite, None);
    assert!(resolved_40.outline_text);

    let dpi_scale = preysense_overlay::native::monitor_dpi_scale_at(PointI::new(0, 0));
    assert!(dpi_scale.is_finite());
    assert!((0.5..=4.0).contains(&dpi_scale));
}

#[test]
fn independent_d2d_renderer_keeps_rounded_corners_transparent_when_available() {
    let Some(mut renderer) = OverlayRenderer::new() else {
        // Headless environment without Direct2D factory; skip safely.
        return;
    };
    let mut overlay = HardwareOverlay::new();
    let prefs = OverlayPreferences {
        enabled: true,
        show_fps: false,
        corner_radius_pixels: 8,
        background_opacity_percent: 85,
        text_opacity_percent: 100,
        slots: vec![OverlaySlot {
            row: Some(0),
            column: Some(0),
            cpu_metric: "Usage".to_owned(),
            gpu_metric: "None".to_owned(),
            show_graph: false,
        }],
        ..Default::default()
    };
    overlay.start_headless(
        &prefs,
        ApplicationTheme::Dark,
        None,
        RectI::new(0, 0, 1920, 1080),
    );
    let layout = overlay.compute_layout(2.0, 0);
    let surface = renderer
        .render_frame(
            &layout,
            overlay.appearance(),
            -1,
            &["Usage".to_owned()],
            &["None".to_owned()],
            overlay.graph_store(),
        )
        .expect("D2D surface rendered");

    assert_eq!(surface.pixel_bgra(0, 0).unwrap().3, 0);
    assert_eq!(surface.pixel_bgra(layout.width - 1, 0).unwrap().3, 0);
    assert_eq!(surface.pixel_bgra(0, layout.height - 1).unwrap().3, 0);
    assert_eq!(
        surface
            .pixel_bgra(layout.width - 1, layout.height - 1)
            .unwrap()
            .3,
        0
    );
    let panel = layout.text_panel_rects[0];
    assert!(
        surface
            .pixel_bgra(panel.x + panel.width / 2, panel.y + panel.height / 2)
            .unwrap()
            .3
            > 0
    );
}

#[test]
fn d2d_renderer_ignores_legacy_shading_and_keeps_graph_layer_masks() {
    let Some(mut renderer) = OverlayRenderer::new() else {
        return;
    };
    let mut overlay = HardwareOverlay::new();
    let prefs = OverlayPreferences {
        enabled: true,
        show_fps: false,
        show_background_shading: true,
        corner_radius_pixels: 6,
        background_opacity_percent: 85,
        text_opacity_percent: 100,
        slots: vec![OverlaySlot {
            row: Some(0),
            column: Some(0),
            cpu_metric: "Usage".to_owned(),
            gpu_metric: "Usage".to_owned(),
            show_graph: true,
        }],
        ..Default::default()
    };
    overlay.start_headless(
        &prefs,
        ApplicationTheme::Dark,
        None,
        RectI::new(0, 0, 1920, 1080),
    );
    overlay.on_telemetry_snapshot_at(
        &OverlayTelemetrySnapshot {
            is_valid: true,
            gpu_in_use: true,
            cpu_usage: Some(45),
            gpu_usage: Some(72),
            ..Default::default()
        },
        1000,
    );
    overlay.on_telemetry_snapshot_at(
        &OverlayTelemetrySnapshot {
            is_valid: true,
            gpu_in_use: true,
            cpu_usage: Some(65),
            gpu_usage: Some(50),
            ..Default::default()
        },
        2000,
    );
    let layout = overlay.compute_layout(2.0, 2000);
    for _ in 0..5 {
        let surface = renderer
            .render_frame(
                &layout,
                overlay.appearance(),
                -1,
                &["Usage".to_owned(), "None".to_owned()],
                &["None".to_owned(), "Usage".to_owned()],
                overlay.graph_store(),
            )
            .expect("D2D graph frame rendered");
        assert_eq!(surface.pixel_bgra(0, 0).unwrap().3, 0);
    }
}

#[test]
fn studio_from_overlay_snapshot_clears_gpu_fields_when_asleep() {
    let asleep = OverlayTelemetrySnapshot {
        is_valid: true,
        gpu_in_use: false,
        cpu_usage: Some(35),
        gpu_usage: Some(90),
        gpu_temp: Some(72.0),
        gpu_power_watts: Some(85.0),
        gpu_active_clock_mhz: Some(2100),
        vram_used_mb: Some(4096),
        ..Default::default()
    };
    let proj = preysense_overlay::studio::StudioTelemetry::from_overlay_snapshot(&asleep);
    assert_eq!(proj.cpu_load, Some(35.0));
    assert_eq!(proj.gpu_load, None);
    assert_eq!(proj.gpu_temp_c, None);
    assert_eq!(proj.gpu_power_w, None);
    assert_eq!(proj.gpu_clock_mhz, None);
    assert_eq!(proj.vram_used_mb, None);
}

#[test]
fn contract_snapshot_rejects_overflowing_unsigned_metrics() {
    let mut snap = TelemetrySnapshot::default();
    snap.gpu.supply = GpuSensorSupply::Available;
    snap.fans.cpu_rpm = TelemetrySample::fresh(u32::MAX, 10);
    snap.fans.gpu_rpm = TelemetrySample::fresh(u32::MAX, 10);
    snap.gpu.core_clock_mhz = TelemetrySample::fresh(u32::MAX, 10);
    snap.gpu.mem_clock_mhz = TelemetrySample::fresh(u32::MAX, 10);
    let converted = OverlayTelemetrySnapshot::from(&snap);
    assert_eq!(converted.cpu_rpm, None);
    assert_eq!(converted.gpu_rpm, None);
    assert_eq!(converted.gpu_active_clock_mhz, None);
    assert_eq!(converted.vram_speed_mhz, None);
}

#[test]
fn fps_visibility_invalid_sample_clears_linger_state() {
    let mut vis = FpsVisibilityState::new();
    vis.update(120.0, 1_000);
    vis.update(120.0, 4_000);
    assert!(vis.is_visible(4_000));

    // Expired/NaN sample must hide immediately and clear linger history.
    vis.update(f64::NAN, 5_000);
    assert!(!vis.is_visible(5_000));

    // Subsequent 0 sample must NOT falsely linger.
    vis.update(0.0, 5_500);
    assert!(!vis.is_visible(5_500));
}
