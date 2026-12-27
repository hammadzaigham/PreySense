//! Independent click-through native HUD overlay: ETW DXGI/DxgKrnl FPS monitor,
//! all 12 overlay themes, CPU/GPU trace graphs, layout engine, and dedicated
//! Direct2D/DirectWrite rendering.

pub mod config;
pub mod etw_fps;
pub mod graphs;
pub mod hud;
pub mod layout;
pub mod native;
pub mod renderer;
pub mod telemetry;
pub mod themes;

pub use config::{
    ALL_METRIC_COUPLES, AppConfig, MAX_METRIC_SLOTS, OverlayDemandState, OverlayMetricCouple,
    OverlayMetricCoupling, OverlayTelemetrySelection,
};
pub use etw_fps::{
    DXGI_PROVIDER_ID, DXGKRNL_PROVIDER_ID, EtwFpsMonitor, FrameRateSample, FrameTimestampBuffer,
    SESSION_NAME,
};
pub use graphs::{
    GRAPH_HEIGHT, GRAPH_SAMPLE_COUNT, GRAPH_WIDTH, GraphKey, GraphPlotSpec, GraphPlotStyle,
    GraphRingBuffer, GraphStore, GraphTraceSpec, INLINE_GRAPH_HEIGHT, TraceDashStyle, TracePoint,
    TraceSegment, build_graph_plot, effective_corner_radius,
};
pub use hud::{
    DESKTOP_APPS, ForegroundStateTracker, ForegroundTransition, HardwareOverlay,
    HardwareOverlayManager, OverlayDragState, OverlayPositionUpdate, SCREENSHOT_APPS,
    is_desktop_app, is_screenshot_app,
};
pub use layout::{
    BASE_SCALE, EstimatedTextMeasurer, FpsVisibilityState, GridCell, LayoutInputs,
    LayoutWidthCache, MAX_SCALE_PERCENT, MIN_SCALE_PERCENT, OverlayFontKind, OverlayLayoutMetrics,
    PointI, RectI, SizeI, TextMeasurer, clamp_to_display, compute_anchor_from_position,
    compute_overlay_layout, descriptive_label, effective_scale, metric_width_template,
    place_anchored_position, place_configured_position, reposition_for_resize,
    resolve_restore_position, scale_for_percent, snap_scale_percent,
};
pub use native::{
    DibSurface, ForegroundWindowEvents, OVERLAY_WINDOW_EX_STYLE, OVERLAY_WINDOW_STYLE, OsdWindow,
    OverlayWindowMessage,
};
pub use renderer::OverlayRenderer;
pub use telemetry::{
    CPU_ACTIVE_THROTTLE_STATUS_MASK, CpuThrottleReasonText, FrameTelemetry, GpuThrottleReasonText,
    OverlayHardwareState, OverlayTelemetrySnapshot, TelemetryText, UNAVAILABLE_TEXT,
    decode_package_throttle_reasons, read_graph_value,
};
pub use themes::{
    ALL_OVERLAY_THEMES, DRAG_MIN_ALPHA, OVERLAY_BOTTOM_GLOW_COLOR, OVERLAY_TOP_GLOW_COLOR,
    ResolvedOverlayAppearance, RgbaColor, apply_overlay_theme, effective_background_alpha_percent,
    overlay_graph_colors, resolve_overlay_theme, resolve_overlay_theme_numeric,
};
