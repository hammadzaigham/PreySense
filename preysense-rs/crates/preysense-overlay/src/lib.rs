//! Independent click-through native HUD overlay: ETW DXGI/DxgKrnl FPS monitor,
//! all 12 overlay themes, CPU/GPU trace graphs, layout engine, and dedicated
//! Direct2D/DirectWrite rendering.

pub mod config;
pub mod etw_fps;
pub mod graphs;
pub mod hud;
pub mod layout;
pub mod native;
pub mod presets;
pub mod renderer;
pub mod studio;
pub mod studio_renderer;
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
    HardwareOverlayManager, OverlayPositionUpdate, SCREENSHOT_APPS, is_desktop_app,
    is_screenshot_app, wait_for_pending_etw_ops,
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
pub use presets::{
    ALL_OVERLAY_DESIGN_PRESETS, OverlayDesignPreset, OverlayDesignSpec, PresetSlotSpec,
};
pub use renderer::OverlayRenderer;
pub use studio::{
    CLASSIC_PRESET_ID, FRAME_BUDGET_60FPS_MS, MAX_STUDIO_CANVAS_DIP, MAX_STUDIO_ELEMENTS,
    ResolvedStudioConfig, STUDIO_HISTORY_CAPACITY, STUDIO_OPACITY_EXTRA_KEY, STUDIO_PRESET_JSON_EXTRA_KEY,
    STUDIO_PRESET_PREFIX, STUDIO_PRESET_VERSION, STUDIO_THEME_ACTION_PREFIX, STUDIO_THEME_EXTRA_KEY,
    StudioAnchor, StudioColorRole, StudioDemand, StudioElement, StudioMetricId, StudioPalette,
    StudioPreset, StudioPresetError, StudioSizeDip, StudioTelemetry, StudioTelemetryHistory,
    StudioTextAlign, StudioTextWeight, StudioThemeId, StudioUnavailablePolicy, builtin_studio_preset,
    builtin_studio_presets, compute_auto_graph_bounds, parse_studio_hex_rgba,
    resolve_studio_config, strip_studio_prefix, studio_palette, studio_palettes,
};
pub use studio_renderer::{
    StudioOverlayRenderer, StudioRenderOptions, studio_dip_scale, studio_pixel_size,
};
pub use telemetry::{
    CPU_ACTIVE_THROTTLE_STATUS_MASK, CpuThrottleReasonText, FrameTelemetry, GpuThrottleReasonText,
    OverlayHardwareState, OverlayTelemetrySnapshot, TelemetryText, UNAVAILABLE_TEXT,
    decode_package_throttle_reasons, read_graph_value,
};
pub use themes::{
    ALL_OVERLAY_THEMES,
    ResolvedOverlayAppearance, RgbaColor, apply_overlay_theme, effective_background_alpha_percent,
    overlay_graph_colors, resolve_overlay_theme, resolve_overlay_theme_numeric,
};
