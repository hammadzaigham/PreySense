//! Graph history ring buffers, rounded-rect geometry helpers, and plot trace
//! builders (solid CPU cyan trace, violet GPU trace dashed when sharing a plot
//! in both horizontal and vertical orientations).
//!
//! Mirrors `PreySense.Overlay/GraphicsExtensions.cs` and
//! `PreySense.Overlay/HardwareOverlay.Graphs.cs`.

use std::collections::HashMap;
use std::ops::Range;

use preysense_config::schema::OverlaySlot;

use crate::layout::{GridCell, RectI, scale_px};
use crate::telemetry::{OverlayTelemetrySnapshot, read_graph_value};
use crate::themes::RgbaColor;

/// Base graph width in horizontal inline mode (before scaling).
pub const GRAPH_WIDTH: i32 = 40;
/// Base graph height in vertical row-graph mode (before scaling).
pub const GRAPH_HEIGHT: i32 = 18;
/// Base graph height in horizontal inline mode (before scaling).
pub const INLINE_GRAPH_HEIGHT: i32 = 9;
/// Rolling sample capacity per metric trace (60 samples = 1 minute at 1 Hz).
pub const GRAPH_SAMPLE_COUNT: usize = 60;

/// Clamps a rounded-rectangle corner radius to fit cleanly within `width x height`.
/// Mirrors `GraphicsExtensions.CreateRoundedRectanglePath`.
pub fn effective_corner_radius(width: i32, height: i32, corner_radius: i32) -> f32 {
    if width <= 0 || height <= 0 || corner_radius <= 0 {
        return 0.0;
    }
    let mut diameter = corner_radius.saturating_mul(2);
    if diameter > width {
        diameter = width;
    }
    if diameter > height {
        diameter = height;
    }
    if diameter <= 0 {
        0.0
    } else {
        diameter as f32 / 2.0
    }
}

/// Stroke dash style for a graph trace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TraceDashStyle {
    Solid,
    Dashed,
}

/// One metric series identifier inside a graph store.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GraphKey {
    pub metric: String,
    pub is_gpu: bool,
}

impl GraphKey {
    pub fn new(metric: impl Into<String>, is_gpu: bool) -> Self {
        Self {
            metric: metric.into(),
            is_gpu,
        }
    }
}

/// Fixed-capacity ring buffer for telemetry graph history with zero allocation per push.
#[derive(Debug, Clone)]
pub struct GraphRingBuffer {
    samples: [f32; GRAPH_SAMPLE_COUNT],
    head: usize,
    len: usize,
}

impl Default for GraphRingBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl GraphRingBuffer {
    pub const fn new() -> Self {
        Self {
            samples: [f32::NAN; GRAPH_SAMPLE_COUNT],
            head: 0,
            len: 0,
        }
    }

    pub fn push(&mut self, value: f32) {
        self.samples[self.head] = value;
        self.head = (self.head + 1) % GRAPH_SAMPLE_COUNT;
        if self.len < GRAPH_SAMPLE_COUNT {
            self.len += 1;
        }
    }

    pub fn clear(&mut self) {
        self.samples = [f32::NAN; GRAPH_SAMPLE_COUNT];
        self.head = 0;
        self.len = 0;
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn capacity(&self) -> usize {
        GRAPH_SAMPLE_COUNT
    }

    /// Iterates samples from oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = f32> + '_ {
        let start = (self.head + GRAPH_SAMPLE_COUNT - self.len) % GRAPH_SAMPLE_COUNT;
        (0..self.len).map(move |offset| self.samples[(start + offset) % GRAPH_SAMPLE_COUNT])
    }

    pub fn to_vec(&self) -> Vec<f32> {
        self.iter().collect()
    }
}

/// Per-slot graph configuration and retained ring-buffer histories.
#[derive(Debug, Clone, Default)]
pub struct GraphStore {
    slot_keys: Vec<Option<GraphKey>>,
    histories: HashMap<GraphKey, GraphRingBuffer>,
}

impl GraphStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Configures graph histories for expanded overlay slots, preserving existing
    /// ring buffers for unchanged keys (matching `ConfigureGraphHistories`).
    pub fn configure(&mut self, expanded_slots: &[OverlaySlot]) {
        let mut keys = Vec::with_capacity(expanded_slots.len());
        let mut next_histories = HashMap::new();

        for slot in expanded_slots {
            if !slot.show_graph {
                keys.push(None);
                continue;
            }
            let (metric, is_gpu) = resolve_slot_metric_pair(slot);
            if metric == "None" {
                keys.push(None);
                continue;
            }
            let key = GraphKey::new(metric, is_gpu);
            next_histories
                .entry(key.clone())
                .or_insert_with(|| self.histories.remove(&key).unwrap_or_default());
            keys.push(Some(key));
        }

        self.slot_keys = keys;
        self.histories = next_histories;
    }

    /// Appends one sample per active graph history from `snapshot`.
    pub fn record(&mut self, snapshot: &OverlayTelemetrySnapshot) {
        for (key, history) in &mut self.histories {
            history.push(read_graph_value(snapshot, &key.metric, key.is_gpu));
        }
    }

    pub fn clear_all(&mut self) {
        for history in self.histories.values_mut() {
            history.clear();
        }
    }

    pub fn has_graph(&self, slot: usize) -> bool {
        matches!(self.slot_keys.get(slot), Some(Some(_)))
    }

    pub fn has_graph_in_row(&self, cells: &[GridCell], row: i32) -> bool {
        cells
            .iter()
            .any(|cell| cell.row == row && self.has_graph(cell.slot))
    }

    pub fn slot_key(&self, slot: usize) -> Option<&GraphKey> {
        self.slot_keys.get(slot).and_then(Option::as_ref)
    }

    pub fn history(&self, key: &GraphKey) -> Option<&GraphRingBuffer> {
        self.histories.get(key)
    }

    pub fn history_mut(&mut self, key: &GraphKey) -> Option<&mut GraphRingBuffer> {
        self.histories.get_mut(key)
    }

    pub fn active_series_count(&self) -> usize {
        self.histories.len()
    }
}

fn resolve_slot_metric_pair(slot: &OverlaySlot) -> (&str, bool) {
    let cpu = slot.cpu_metric.as_str();
    if !cpu.is_empty() && cpu != "None" {
        return (cpu, false);
    }
    let gpu = slot.gpu_metric.as_str();
    if !gpu.is_empty() && gpu != "None" {
        (gpu, true)
    } else {
        ("None", false)
    }
}

/// 2D floating-point coordinate in overlay surface pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TracePoint {
    pub x: f32,
    pub y: f32,
}

/// One contiguous finite run of points in a trace (breaks cleanly at `NaN` gaps).
#[derive(Debug, Clone, PartialEq)]
pub struct TraceSegment {
    pub points: Vec<TracePoint>,
    pub first_x: f32,
}

/// Render-ready specification for one CPU or GPU trace series inside a plot.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphTraceSpec {
    pub key: GraphKey,
    pub stroke_color: RgbaColor,
    pub fill_color: RgbaColor,
    pub stroke_width: f32,
    pub dash_style: TraceDashStyle,
    pub segments: Vec<TraceSegment>,
}

/// Render-ready specification for a single inline or full-width row graph plot.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphPlotSpec {
    pub bounds: RectI,
    pub corner_radius: f32,
    pub panel_fill: RgbaColor,
    pub peak: f32,
    pub traces: Vec<GraphTraceSpec>,
}

/// Colors and scale applied when generating a `GraphPlotSpec`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraphPlotStyle {
    pub panel_fill: RgbaColor,
    pub cpu_color: RgbaColor,
    pub gpu_color: RgbaColor,
    pub scale: f32,
}

/// Reusable scratch arena for zero-allocation per-frame graph plotting in `OverlayRenderer`.
#[derive(Debug, Default)]
pub(crate) struct PlotScratch {
    pub bounds: RectI,
    pub corner_radius: f32,
    pub panel_fill: RgbaColor,
    matched_slots: Vec<usize>,
    pub traces: Vec<ScratchTrace>,
    pub segments: Vec<(Range<usize>, f32)>,
    pub points: Vec<TracePoint>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ScratchTrace {
    pub stroke_color: RgbaColor,
    pub fill_color: RgbaColor,
    pub stroke_width: f32,
    pub dash_style: TraceDashStyle,
    pub segment_start: usize,
    pub segment_end: usize,
}

impl PlotScratch {
    pub(crate) fn clear(&mut self) {
        self.matched_slots.clear();
        self.traces.clear();
        self.segments.clear();
        self.points.clear();
    }

    /// Populates reusable buffers for a graph plot without allocating per frame
    /// once capacities have warmed up.
    pub(crate) fn build(
        &mut self,
        store: &GraphStore,
        bounds: RectI,
        cells: &[GridCell],
        row_filter: Option<i32>,
        style: GraphPlotStyle,
    ) -> bool {
        self.clear();
        if bounds.width < 2 || bounds.height < 2 {
            return false;
        }

        let mut peak = 0.0_f32;
        let mut span = 2;
        for cell in cells {
            if let Some(target_row) = row_filter
                && cell.row != target_row
            {
                continue;
            }
            let Some(key) = store.slot_key(cell.slot) else {
                continue;
            };
            let Some(history) = store.history(key) else {
                continue;
            };
            peak = accumulate_peak(peak, key, history);
            span = span.max(history.len());
            self.matched_slots.push(cell.slot);
        }

        let series_count = self.matched_slots.len();
        if series_count == 0 {
            return false;
        }

        let stroke_width = (style.scale * 0.75).max(1.0);
        let corner_radius =
            effective_corner_radius(bounds.width, bounds.height, scale_px(style.scale, 3));
        let baseline = bounds.bottom() as f32;
        let height_span = (bounds.height - 1) as f32;
        let width_f = bounds.width as f32;
        let left_f = bounds.x as f32;
        let denom = (span - 1) as f32;

        self.bounds = bounds;
        self.corner_radius = corner_radius;
        self.panel_fill = style.panel_fill;

        for &slot in &self.matched_slots {
            let Some(key) = store.slot_key(slot) else {
                continue;
            };
            let Some(history) = store.history(key) else {
                continue;
            };
            let (stroke_color, fill_color, dash_style) =
                trace_style_for(key.is_gpu, series_count, style);
            let segment_start = self.segments.len();
            let mut active_seg: Option<(usize, f32)> = None;

            for (index, value) in (span - history.len()..).zip(history.iter()) {
                let x = left_f + (index as f32) * width_f / denom;
                if !value.is_finite() {
                    if let Some((pt_start, first_x)) = active_seg.take() {
                        self.segments.push((pt_start..self.points.len(), first_x));
                    }
                    continue;
                }
                let y = trace_y(baseline, height_span, peak, value);
                let point = TracePoint { x, y };
                if active_seg.is_some() {
                    self.points.push(point);
                } else {
                    let pt_start = self.points.len();
                    let first_x = (x - 0.5).max(left_f);
                    self.points.push(TracePoint { x: first_x, y });
                    self.points.push(point);
                    active_seg = Some((pt_start, first_x));
                }
            }
            if let Some((pt_start, first_x)) = active_seg.take() {
                self.segments.push((pt_start..self.points.len(), first_x));
            }
            let segment_end = self.segments.len();

            self.traces.push(ScratchTrace {
                stroke_color,
                fill_color,
                stroke_width,
                dash_style,
                segment_start,
                segment_end,
            });
        }

        true
    }
}

fn accumulate_peak(mut peak: f32, key: &GraphKey, history: &GraphRingBuffer) -> f32 {
    if key.metric == "Usage" {
        peak = peak.max(100.0);
    }
    for value in history.iter() {
        if value.is_finite() {
            peak = peak.max(value);
        }
    }
    peak
}

fn trace_style_for(
    is_gpu: bool,
    series_count: usize,
    style: GraphPlotStyle,
) -> (RgbaColor, RgbaColor, TraceDashStyle) {
    let stroke_color = if is_gpu {
        style.gpu_color
    } else {
        style.cpu_color
    };
    let fill_color = stroke_color.with_alpha(stroke_color.a / 5);
    let dash_style = if is_gpu && series_count > 1 {
        TraceDashStyle::Dashed
    } else {
        TraceDashStyle::Solid
    };
    (stroke_color, fill_color, dash_style)
}

fn trace_y(baseline: f32, height_span: f32, peak: f32, value: f32) -> f32 {
    let ratio = if peak > 0.0 {
        (value / peak).clamp(0.0, 1.0)
    } else {
        0.0
    };
    baseline - ratio * height_span
}

/// Builds a render-ready graph plot spec matching `HardwareOverlay.Graphs.DrawGraphTraces`.
///
/// - Shared plots (`traces.len() > 1`) render GPU traces with `TraceDashStyle::Dashed`
///   in both horizontal and vertical orientations so overlapping CPU/GPU lines stay legible.
/// - `Usage` plots enforce a minimum ceiling of `100.0`.
/// - Trace fill alpha is `stroke_color.a / 5` (matching C# `Color.FromArgb(color.A / 5, color)`).
pub fn build_graph_plot(
    store: &GraphStore,
    bounds: RectI,
    cells: &[GridCell],
    row_filter: Option<i32>,
    style: GraphPlotStyle,
) -> Option<GraphPlotSpec> {
    if bounds.width < 2 || bounds.height < 2 {
        return None;
    }

    let mut matched_keys = Vec::with_capacity(cells.len());
    let mut peak = 0.0_f32;
    let mut span = 2;

    for cell in cells {
        if let Some(target_row) = row_filter
            && cell.row != target_row
        {
            continue;
        }
        let Some(key) = store.slot_key(cell.slot) else {
            continue;
        };
        let Some(history) = store.history(key) else {
            continue;
        };
        peak = accumulate_peak(peak, key, history);
        span = span.max(history.len());
        matched_keys.push(key);
    }

    let series_count = matched_keys.len();
    if series_count == 0 {
        return None;
    }

    let stroke_width = (style.scale * 0.75).max(1.0);
    let corner_radius =
        effective_corner_radius(bounds.width, bounds.height, scale_px(style.scale, 3));
    let baseline = bounds.bottom() as f32;
    let height_span = (bounds.height - 1) as f32;
    let width_f = bounds.width as f32;
    let left_f = bounds.x as f32;
    let denom = (span - 1) as f32;

    let mut traces = Vec::with_capacity(series_count);
    for key in matched_keys {
        let Some(history) = store.history(key) else {
            continue;
        };
        let (stroke_color, fill_color, dash_style) =
            trace_style_for(key.is_gpu, series_count, style);

        let mut segments = Vec::with_capacity(1);
        let mut current: Option<TraceSegment> = None;

        for (index, value) in (span - history.len()..).zip(history.iter()) {
            let x = left_f + (index as f32) * width_f / denom;

            if !value.is_finite() {
                if let Some(seg) = current.take() {
                    segments.push(seg);
                }
                continue;
            }

            let y = trace_y(baseline, height_span, peak, value);
            let point = TracePoint { x, y };

            if let Some(ref mut seg) = current {
                seg.points.push(point);
            } else {
                let first_x = (x - 0.5).max(left_f);
                let mut points = Vec::with_capacity(history.len() + 1);
                points.push(TracePoint { x: first_x, y });
                points.push(point);
                current = Some(TraceSegment { points, first_x });
            }
        }
        if let Some(seg) = current.take() {
            segments.push(seg);
        }

        traces.push(GraphTraceSpec {
            key: key.clone(),
            stroke_color,
            fill_color,
            stroke_width,
            dash_style,
            segments,
        });
    }

    Some(GraphPlotSpec {
        bounds,
        corner_radius,
        panel_fill: style.panel_fill,
        peak,
        traces,
    })
}
