//! Headless, deterministic overlay layout math, DPI/user scale calculation,
//! multi-monitor display clamping, corner anchoring, and FPS visibility timing.
//!
//! Mirrors `PreySense.Overlay/HardwareOverlay.Layout.cs` and the placement/FPS
//! visibility logic in `HardwareOverlay.PositionAndStyle.cs`.

use std::collections::HashMap;

use preysense_config::schema::OverlayOrientation;
use preysense_contracts::TemperatureUnit;

use crate::config::MAX_METRIC_SLOTS;
use crate::graphs::{GRAPH_HEIGHT, GRAPH_WIDTH, GraphStore};
use crate::telemetry::{OverlayHardwareState, temperature_unit_suffix};

pub const MIN_SCALE_PERCENT: i32 = 50;
pub const MAX_SCALE_PERCENT: i32 = 200;
pub const SCALE_STEP_PERCENT: i32 = 5;

/// Fixed base scale matching C# `HardwareOverlay.BaseScale` (2.0 reproduces the
/// default HUD size at 96 DPI / 100% scale).
pub const BASE_SCALE: f32 = 2.0;

pub const BASE_FONT_SIZE: f32 = 9.0;
pub const BASE_RPM_FONT_SIZE: f32 = 6.0;
pub const BASE_LINE_HEIGHT: i32 = 15;
pub const BASE_LINE_SPACING: i32 = 1;
pub const BASE_PAD_X: i32 = 3;
pub const BASE_PAD_Y: i32 = 2;
pub const BASE_INNER_PAD_X: i32 = 3;
pub const BASE_INNER_PAD_Y: i32 = 2;
pub const CROSS_GAP: i32 = 6;
pub const MARGIN_FROM_EDGE: i32 = 10;
pub const PRESET_EDGE_MARGIN: i32 = 12;
pub const DISPLAY_CLAMP_MARGIN: i32 = 5;

pub const FPS_SHOW_DELAY_MS: u64 = 3000;
pub const FPS_POSITIVE_SHOW_DELAY_MS: u64 = 3000;

/// Integer 2D point in virtual-screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PointI {
    pub x: i32,
    pub y: i32,
}

impl PointI {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// Integer 2D size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SizeI {
    pub width: i32,
    pub height: i32,
}

impl SizeI {
    pub const fn new(width: i32, height: i32) -> Self {
        Self { width, height }
    }
}

/// Integer rectangle in overlay-local or virtual-screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl RectI {
    pub const EMPTY: Self = Self {
        x: 0,
        y: 0,
        width: 0,
        height: 0,
    };

    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn left(self) -> i32 {
        self.x
    }

    pub const fn top(self) -> i32 {
        self.y
    }

    pub const fn right(self) -> i32 {
        self.x + self.width
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.height
    }

    pub const fn size(self) -> SizeI {
        SizeI {
            width: self.width,
            height: self.height,
        }
    }

    pub const fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub const fn contains(self, p: PointI) -> bool {
        p.x >= self.x && p.x < self.x + self.width && p.y >= self.y && p.y < self.y + self.height
    }
}

/// Grid cell linking one expanded slot index to its `(row, col)` position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridCell {
    pub slot: usize,
    pub row: i32,
    pub col: i32,
}

/// Measured value + unit strings for one cell.
#[derive(Debug, Clone, PartialEq)]
pub struct CellTextMetrics {
    pub value: String,
    pub unit: &'static str,
    pub total_width: f32,
    pub unit_offset: f32,
}

/// Font role used during layout measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverlayFontKind {
    Value,
    Unit,
    RpmUnit,
    Fps,
}

/// Text measurement abstraction decoupling pure layout math from DirectWrite.
pub trait TextMeasurer {
    fn measure_text(&mut self, text: &str, kind: OverlayFontKind, scale: f32) -> f32;
    fn measure_fps_bounds(&mut self, fps_value: i32, scale: f32) -> (f32, f32);
}

/// Deterministic tabular-numeral text measurer used for headless layout tests
/// and as a fallback before a DirectWrite renderer exists.
#[derive(Debug, Clone, Copy, Default)]
pub struct EstimatedTextMeasurer;

impl EstimatedTextMeasurer {
    fn font_px(kind: OverlayFontKind, scale: f32) -> f32 {
        match kind {
            OverlayFontKind::Value => BASE_FONT_SIZE * scale,
            OverlayFontKind::Unit => (BASE_FONT_SIZE - 1.0) * scale,
            OverlayFontKind::RpmUnit => BASE_RPM_FONT_SIZE * scale,
            OverlayFontKind::Fps => {
                (BASE_LINE_HEIGHT * 2 + BASE_LINE_SPACING) as f32 * scale / 1.15
            }
        }
    }
}

pub(crate) fn format_nonneg_i32(value: i32, buf: &mut [u8; 16]) -> &str {
    let mut n = value.max(0) as u32;
    let mut i = buf.len();
    if n == 0 {
        i -= 1;
        buf[i] = b'0';
    } else {
        while n > 0 {
            i -= 1;
            buf[i] = b'0' + (n % 10) as u8;
            n /= 10;
        }
    }
    // SAFETY: Buffer contains only ASCII digits `b'0'..=b'9'`.
    std::str::from_utf8(&buf[i..]).expect("ASCII digits")
}

impl TextMeasurer for EstimatedTextMeasurer {
    fn measure_text(&mut self, text: &str, kind: OverlayFontKind, scale: f32) -> f32 {
        let px = Self::font_px(kind, scale);
        text.chars()
            .map(|ch| match ch {
                '0'..='9' => px * 0.56,
                '.' | ':' => px * 0.25,
                '%' => px * 0.72,
                '°' => px * 0.34,
                '—' => px * 0.65,
                '-' => px * 0.35,
                ' ' => px * 0.28,
                'W' | 'M' | 'm' => px * 0.78,
                'i' | 'l' | 't' => px * 0.38,
                _ => px * 0.54,
            })
            .sum()
    }

    fn measure_fps_bounds(&mut self, fps_value: i32, scale: f32) -> (f32, f32) {
        let mut buf = [0u8; 16];
        let text = format_nonneg_i32(fps_value, &mut buf);
        let w = self.measure_text(text, OverlayFontKind::Fps, scale);
        let h = Self::font_px(OverlayFontKind::Fps, scale) * 0.74;
        (w, h)
    }
}

/// Scales a base overlay pixel value by `scale` using C# `(int)(v * sc)` truncation.
pub fn scale_px(scale: f32, value: i32) -> i32 {
    (value as f32 * scale) as i32
}

/// Computes the scale factor for a user scale percentage (`50..=200`), matching C# `BaseScale = 2.0`.
pub fn scale_for_percent(scale_percent: i32) -> f32 {
    BASE_SCALE * (scale_percent.clamp(MIN_SCALE_PERCENT, MAX_SCALE_PERCENT) as f32 / 100.0)
}

/// Computes the effective scale factor combining user scale percent and monitor DPI scale.
/// A `dpi_scale` of `1.0` (96 DPI) matches `scale_for_percent` identically.
pub fn effective_scale(scale_percent: i32, dpi_scale: f32) -> f32 {
    let clamped_dpi = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale.clamp(0.5, 4.0)
    } else {
        1.0
    };
    scale_for_percent(scale_percent) * clamped_dpi
}

/// Clamps and snaps scale percentage to the nearest `5%` step in `50..=200`.
pub fn snap_scale_percent(next: i32) -> i32 {
    let clamped = next.clamp(MIN_SCALE_PERCENT, MAX_SCALE_PERCENT);
    let snapped = ((f64::from(clamped) / f64::from(SCALE_STEP_PERCENT)).round()
        * f64::from(SCALE_STEP_PERCENT)) as i32;
    snapped.clamp(MIN_SCALE_PERCENT, MAX_SCALE_PERCENT)
}

/// Short metric label shown in vertical orientation (`Usg`, `Tmp`, `Clk`, etc.).
pub fn descriptive_label(metric: &str, gpu: bool) -> &'static str {
    match (gpu, metric) {
        (_, "None") => "",
        (_, "Usage") => "Usg",
        (_, "Temperature") => "Tmp",
        (_, "Clock") | (false, "Effective Clock") => "Clk",
        (_, "Voltage") => "Vlt",
        (_, "Power") => "Pwr",
        (_, "Power Limit") => "Lmt",
        (_, "Throttle Reason") | (_, "PerfCap Reason") => "Cap",
        (false, "Memory") => "RAM",
        (true, "Memory") => "VRAM",
        (_, "Memory Speed") => "MClk",
        (_, "Fan Speed") => "Fan",
        _ => "—",
    }
}

/// Widest-digit width reservation templates preventing layout jitter as live values change.
pub fn metric_width_template(
    metric: &str,
    temp_unit: TemperatureUnit,
) -> Option<(&'static str, &'static str)> {
    match metric {
        "Usage" => Some(("000", "%")),
        "Temperature" => Some(("000", temperature_unit_suffix(temp_unit))),
        "Clock" | "Effective Clock" => Some(("0000", "MHz")),
        "Memory Speed" => Some(("00000", "MHz")),
        "Voltage" => Some(("0.000", "v")),
        "Power" | "Power Limit" => Some(("000.0", "W")),
        "Memory" => Some(("00.0", "GB")),
        "Fan Speed" => Some(("0000", "RPM")),
        _ => None,
    }
}

/// Clamps an overlay coordinate inside `[start + 5, end - overlay_length - 5]`.
/// Oversized overlays remain anchored at `start + 5` instead of panicking.
pub fn clamp_to_display(position: i32, start: i32, end: i32, overlay_length: i32) -> i32 {
    let minimum = start + DISPLAY_CLAMP_MARGIN;
    let maximum = (end - overlay_length - DISPLAY_CLAMP_MARGIN).max(minimum);
    position.clamp(minimum, maximum)
}

/// Places an overlay using named horizontal (`Left`/`Center`/`Right`) and
/// vertical (`Top`/`Center`/`Bottom`) alignment presets on `screen_bounds`.
pub fn place_configured_position(
    screen_bounds: RectI,
    size: SizeI,
    horizontal: &str,
    vertical: &str,
) -> PointI {
    let x = match horizontal.trim().to_ascii_lowercase().as_str() {
        "center" => screen_bounds.left() + (screen_bounds.width - size.width) / 2,
        "right" => screen_bounds.right() - size.width - PRESET_EDGE_MARGIN,
        _ => screen_bounds.left() + PRESET_EDGE_MARGIN,
    };
    let y = match vertical.trim().to_ascii_lowercase().as_str() {
        "center" => screen_bounds.top() + (screen_bounds.height - size.height) / 2,
        "bottom" => screen_bounds.bottom() - size.height - PRESET_EDGE_MARGIN,
        _ => screen_bounds.top() + PRESET_EDGE_MARGIN,
    };
    PointI::new(
        clamp_to_display(x, screen_bounds.left(), screen_bounds.right(), size.width),
        clamp_to_display(y, screen_bounds.top(), screen_bounds.bottom(), size.height),
    )
}

/// Places an overlay using a corner anchor bitmask (`bit 0 = right`, `bit 1 = bottom`,
/// `< 0 = top-left default margin`).
pub fn place_anchored_position(
    screen_bounds: RectI,
    size: SizeI,
    anchor: i32,
    offset_x: i32,
    offset_y: i32,
) -> PointI {
    if anchor < 0 {
        return PointI::new(
            clamp_to_display(
                screen_bounds.left() + MARGIN_FROM_EDGE,
                screen_bounds.left(),
                screen_bounds.right(),
                size.width,
            ),
            clamp_to_display(
                screen_bounds.top() + MARGIN_FROM_EDGE,
                screen_bounds.top(),
                screen_bounds.bottom(),
                size.height,
            ),
        );
    }

    let is_right = (anchor & 1) != 0;
    let is_bottom = (anchor & 2) != 0;
    let x = if is_right {
        screen_bounds.right() - size.width - offset_x
    } else {
        screen_bounds.left() + offset_x
    };
    let y = if is_bottom {
        screen_bounds.bottom() - size.height - offset_y
    } else {
        screen_bounds.top() + offset_y
    };

    PointI::new(
        clamp_to_display(x, screen_bounds.left(), screen_bounds.right(), size.width),
        clamp_to_display(y, screen_bounds.top(), screen_bounds.bottom(), size.height),
    )
}

/// Resolves initial overlay location using named presets when both are present,
/// otherwise falling back to corner anchor + offsets or top-left default margin.
pub fn resolve_restore_position(
    screen_bounds: RectI,
    size: SizeI,
    horizontal: &str,
    vertical: &str,
    anchor: i32,
    offset_x: i32,
    offset_y: i32,
) -> PointI {
    if !horizontal.trim().is_empty() && !vertical.trim().is_empty() {
        place_configured_position(screen_bounds, size, horizontal, vertical)
    } else {
        place_anchored_position(screen_bounds, size, anchor, offset_x, offset_y)
    }
}

/// Computes `(anchor, offset_x, offset_y)` relative to `screen_bounds` from the
/// overlay's current rectangle.
pub fn compute_anchor_from_position(screen_bounds: RectI, overlay_rect: RectI) -> (i32, i32, i32) {
    let center_x = overlay_rect.x + overlay_rect.width / 2;
    let center_y = overlay_rect.y + overlay_rect.height / 2;
    let is_right = center_x > screen_bounds.left() + screen_bounds.width / 2;
    let is_bottom = center_y > screen_bounds.top() + screen_bounds.height / 2;
    let anchor = (if is_bottom { 2 } else { 0 }) | (if is_right { 1 } else { 0 });
    let offset_x = if is_right {
        screen_bounds.right() - overlay_rect.x - overlay_rect.width
    } else {
        overlay_rect.x - screen_bounds.left()
    };
    let offset_y = if is_bottom {
        screen_bounds.bottom() - overlay_rect.y - overlay_rect.height
    } else {
        overlay_rect.y - screen_bounds.top()
    };
    (anchor, offset_x, offset_y)
}

/// Keeps the nearest screen quadrant edge anchored when the overlay resizes dynamically.
pub fn reposition_for_resize(
    screen_bounds: RectI,
    current_location: PointI,
    current_size: SizeI,
    new_size: SizeI,
) -> PointI {
    let center_x = current_location.x + current_size.width / 2;
    let center_y = current_location.y + current_size.height / 2;
    let is_right = center_x > screen_bounds.left() + screen_bounds.width / 2;
    let is_bottom = center_y > screen_bounds.top() + screen_bounds.height / 2;
    let new_x = if is_right {
        current_location.x + current_size.width - new_size.width
    } else {
        current_location.x
    };
    let new_y = if is_bottom {
        current_location.y + current_size.height - new_size.height
    } else {
        current_location.y
    };
    PointI::new(
        clamp_to_display(
            new_x,
            screen_bounds.left(),
            screen_bounds.right(),
            new_size.width,
        ),
        clamp_to_display(
            new_y,
            screen_bounds.top(),
            screen_bounds.bottom(),
            new_size.height,
        ),
    )
}

/// Cached widest-digit metrics per `(scale_bits, temp_unit)` preventing jitter.
#[derive(Debug, Default)]
pub struct LayoutWidthCache {
    scale_bits: u32,
    temp_unit: Option<TemperatureUnit>,
    widest_digit: char,
    fps_width_floor: i32,
    metric_floors: HashMap<String, i32>,
}

impl LayoutWidthCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.scale_bits = 0;
        self.temp_unit = None;
        self.metric_floors.clear();
        self.fps_width_floor = 0;
    }

    fn ensure_scale(
        &mut self,
        measurer: &mut dyn TextMeasurer,
        scale: f32,
        temp_unit: TemperatureUnit,
    ) {
        let bits = scale.to_bits();
        if self.scale_bits == bits && self.temp_unit == Some(temp_unit) {
            return;
        }
        self.scale_bits = bits;
        self.temp_unit = Some(temp_unit);
        self.metric_floors.clear();
        self.widest_digit = find_widest_digit(measurer, OverlayFontKind::Value, scale);
        let widest_fps_digit = find_widest_digit(measurer, OverlayFontKind::Fps, scale);
        let fps_template = [widest_fps_digit; 3];
        let fps_str: String = fps_template.into_iter().collect();
        self.fps_width_floor = measurer
            .measure_text(&fps_str, OverlayFontKind::Fps, scale)
            .ceil() as i32;
    }

    fn metric_floor(
        &mut self,
        measurer: &mut dyn TextMeasurer,
        metric: &str,
        scale: f32,
        temp_unit: TemperatureUnit,
    ) -> i32 {
        if let Some(&cached) = self.metric_floors.get(metric) {
            return cached;
        }
        let Some((val_tmpl, unit)) = metric_width_template(metric, temp_unit) else {
            return 0;
        };
        let mut digit_buf = [0u8; 4];
        let digit = self.widest_digit.encode_utf8(&mut digit_buf);
        let replaced = val_tmpl.replace('0', digit);
        let (total, _) = measure_metric_width(measurer, &replaced, unit, scale);
        let width = total.ceil() as i32;
        self.metric_floors.insert(metric.to_owned(), width);
        width
    }
}

fn find_widest_digit(measurer: &mut dyn TextMeasurer, kind: OverlayFontKind, scale: f32) -> char {
    let mut widest = '0';
    let mut max_w = 0.0_f32;
    let mut buf = [0u8; 1];
    for digit in b'0'..=b'9' {
        buf[0] = digit;
        let s = std::str::from_utf8(&buf).unwrap_or("0");
        let w = measurer.measure_text(s, kind, scale);
        if w > max_w {
            max_w = w;
            widest = digit as char;
        }
    }
    widest
}

pub fn measure_metric_width(
    measurer: &mut dyn TextMeasurer,
    value: &str,
    unit: &str,
    scale: f32,
) -> (f32, f32) {
    let value_w = measurer.measure_text(value, OverlayFontKind::Value, scale);
    if unit.is_empty() {
        return (value_w, 0.0);
    }
    let is_rpm = unit == "RPM";
    let unit_kind = if is_rpm {
        OverlayFontKind::RpmUnit
    } else {
        OverlayFontKind::Unit
    };
    let unit_offset = value_w
        + if is_rpm {
            2.0 * scale
        } else {
            0.5 * (BASE_FONT_SIZE * scale) / 11.0
        };
    let unit_w = measurer.measure_text(unit, unit_kind, scale);
    (unit_offset + unit_w, unit_offset)
}

/// Complete layout geometry produced for one frame of overlay rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayLayoutMetrics {
    pub scale: f32,
    pub pad_x: i32,
    pub pad_y: i32,
    pub inner_pad_x: i32,
    pub inner_pad_y: i32,
    pub entry_gap: i32,
    pub row_offsets: Vec<i32>,
    pub value_widths: Vec<i32>,
    pub col_widths: Vec<i32>,
    pub show_fps: bool,
    pub show_headers: bool,
    pub show_labels: bool,
    pub vertical_layout: bool,
    pub separate_fps_column: bool,
    pub cells: Vec<GridCell>,
    pub cell_texts: Vec<CellTextMetrics>,
    pub slots_per_row: usize,
    pub row_count: usize,
    pub left_x: i32,
    pub columns_start_x: i32,
    pub device_header_height: i32,
    pub metrics_origin_y: i32,
    pub fps_panel_rect: RectI,
    pub text_panel_rect: RectI,
    pub text_panel_rects: Vec<RectI>,
    pub width: i32,
    pub height: i32,
}

impl OverlayLayoutMetrics {
    pub const fn separate_fps_panel(&self) -> bool {
        self.separate_fps_column && self.fps_panel_rect.width > 0 && self.fps_panel_rect.height > 0
    }

    pub const fn size(&self) -> SizeI {
        SizeI::new(self.width, self.height)
    }
}

/// Input parameters for `compute_overlay_layout`.
#[derive(Debug, Clone, Copy)]
pub struct LayoutInputs<'a> {
    pub scale: f32,
    pub orientation: OverlayOrientation,
    pub columns: usize,
    pub column_cpu: &'a [String],
    pub column_gpu: &'a [String],
    pub slot_rows: &'a [Option<i32>],
    pub slot_cols: &'a [Option<i32>],
    pub show_fps: bool,
    pub fps_value: i32,
    pub show_headers: bool,
    pub show_labels: bool,
    pub entry_gap_pixels: i32,
    pub temp_unit: TemperatureUnit,
    pub hardware: &'a OverlayHardwareState,
    pub graphs: &'a GraphStore,
}

/// Resolves the active `(metric, is_gpu)` pair for one expanded slot.
pub fn resolve_slot_metric<'a>(
    column_cpu: &'a [String],
    column_gpu: &'a [String],
    slot: usize,
) -> (&'a str, bool) {
    let cpu = column_cpu.get(slot).map(String::as_str).unwrap_or("");
    if !cpu.is_empty() && cpu != "None" {
        return (cpu, false);
    }
    let gpu = column_gpu.get(slot).map(String::as_str).unwrap_or("");
    if !gpu.is_empty() && gpu != "None" {
        (gpu, true)
    } else {
        ("None", false)
    }
}

/// Computes overlay geometry matching `HardwareOverlay.Layout.ComputeOverlayLayout`.
pub fn compute_overlay_layout(
    inputs: &LayoutInputs<'_>,
    measurer: &mut dyn TextMeasurer,
    width_cache: &mut LayoutWidthCache,
) -> OverlayLayoutMetrics {
    let sc = inputs.scale.max(0.1);
    let pad_x = scale_px(sc, BASE_PAD_X);
    let pad_y = scale_px(sc, BASE_PAD_Y);
    let line_h = scale_px(sc, BASE_LINE_HEIGHT);
    let inner_pad_x = scale_px(sc, BASE_INNER_PAD_X);
    let inner_pad_y = scale_px(sc, BASE_INNER_PAD_Y);
    let pads_x = pad_x + inner_pad_x;

    let show_fps = inputs.show_fps;
    let vertical_layout = inputs.orientation == OverlayOrientation::Vertical;
    let entry_gap = scale_px(sc, inputs.entry_gap_pixels.clamp(0, 24));
    let band_gap = if vertical_layout {
        entry_gap
    } else {
        scale_px(sc, 2)
    };
    let cross_gap = scale_px(sc, CROSS_GAP);

    let slot_count = inputs.column_cpu.len().min(inputs.column_gpu.len());
    let mut active = Vec::with_capacity(slot_count);
    for i in 0..slot_count {
        if resolve_slot_metric(inputs.column_cpu, inputs.column_gpu, i).0 != "None" {
            active.push(i);
        }
    }

    let use_explicit_grid = !active.is_empty()
        && inputs.slot_rows.len() == slot_count
        && inputs.slot_cols.len() == slot_count
        && active
            .iter()
            .all(|&s| inputs.slot_rows[s].is_some() && inputs.slot_cols[s].is_some());

    let mut slots_per_row = if active.is_empty() {
        1
    } else if !vertical_layout && inputs.columns <= 1 {
        active.len()
    } else {
        inputs.columns.clamp(1, MAX_METRIC_SLOTS)
    };

    let mut cells = Vec::with_capacity(active.len());
    let mut max_row = 0_i32;
    let mut max_col = 0_i32;
    for (pos, &slot) in active.iter().enumerate() {
        let r = if use_explicit_grid {
            inputs.slot_rows[slot].unwrap_or(0).max(0)
        } else {
            (pos / slots_per_row) as i32
        };
        let c = if use_explicit_grid {
            inputs.slot_cols[slot].unwrap_or(0).max(0)
        } else {
            (pos % slots_per_row) as i32
        };
        cells.push(GridCell {
            slot,
            row: r,
            col: c,
        });
        max_row = max_row.max(r);
        max_col = max_col.max(c);
    }

    let row_count = if active.is_empty() {
        0
    } else {
        (max_row + 1) as usize
    };
    let grid_cols = if active.is_empty() {
        0
    } else {
        (max_col + 1) as usize
    };
    if use_explicit_grid {
        slots_per_row = grid_cols.max(1);
    }

    width_cache.ensure_scale(measurer, sc, inputs.temp_unit);

    let mut fps_col_w = 0_i32;
    let mut fps_content_h = 0_i32;
    if show_fps {
        let (gw, gh) = measurer.measure_fps_bounds(inputs.fps_value, sc);
        fps_col_w = (gw.ceil() as i32).max(width_cache.fps_width_floor) + scale_px(sc, 8);
        fps_content_h = gh.ceil() as i32 + 2 * (pad_y + inner_pad_y);
    }

    let row_panel_h = pad_y * 2 + line_h;
    let show_metric_labels = vertical_layout && inputs.show_labels;
    let device_header_h = if vertical_layout && inputs.show_headers && !cells.is_empty() {
        row_panel_h + band_gap
    } else {
        0
    };
    let graph_row_height = scale_px(sc, GRAPH_HEIGHT) + entry_gap;

    let mut row_has_graph = vec![false; row_count];
    if vertical_layout {
        for cell in &cells {
            if inputs.graphs.has_graph(cell.slot) {
                row_has_graph[cell.row as usize] = true;
            }
        }
    }

    let mut row_offsets = vec![0_i32; row_count];
    let mut text_panel_h = device_header_h;
    for r in 0..row_count {
        row_offsets[r] = text_panel_h;
        text_panel_h += row_panel_h
            + if row_has_graph[r] {
                graph_row_height
            } else {
                0
            };
        if r + 1 < row_count {
            text_panel_h += band_gap;
        }
    }

    let mut col_widths = vec![0_i32; grid_cols];
    let mut value_widths = vec![0_i32; grid_cols];
    let cell_gap = if vertical_layout {
        cross_gap
    } else {
        entry_gap
    };

    let mut label_col_w = 0_i32;
    let device_width = if inputs.show_headers {
        let cpu_w = measurer
            .measure_text("CPU", OverlayFontKind::Value, sc)
            .ceil() as i32;
        let gpu_w = measurer
            .measure_text("GPU", OverlayFontKind::Value, sc)
            .ceil() as i32;
        cpu_w.max(gpu_w)
    } else {
        0
    };
    if inputs.show_headers && !vertical_layout && !cells.is_empty() {
        label_col_w = device_width;
    }

    let mut cell_texts = Vec::with_capacity(cells.len());
    for cell in &cells {
        let (metric, is_gpu) = resolve_slot_metric(inputs.column_cpu, inputs.column_gpu, cell.slot);
        if show_metric_labels {
            let label = descriptive_label(metric, is_gpu);
            let label_w = measurer
                .measure_text(label, OverlayFontKind::Value, sc)
                .ceil() as i32;
            label_col_w = label_col_w.max(label_w);
        }

        let (val, unit) = inputs
            .hardware
            .metric_text_parts(metric, is_gpu, inputs.temp_unit);
        let (total_width, unit_offset) = measure_metric_width(measurer, &val, unit, sc);
        let floor_w = width_cache.metric_floor(measurer, metric, sc, inputs.temp_unit);
        let val_w = floor_w.max(total_width.ceil() as i32);
        let content_w = val_w.max(if vertical_layout && inputs.show_headers {
            device_width
        } else {
            0
        });
        value_widths[cell.col as usize] = value_widths[cell.col as usize].max(content_w);

        cell_texts.push(CellTextMetrics {
            value: val,
            unit,
            total_width,
            unit_offset,
        });
    }

    let mut inline_graph_columns = vec![false; grid_cols];
    if !vertical_layout {
        for cell in &cells {
            if inputs.graphs.has_graph(cell.slot) {
                inline_graph_columns[cell.col as usize] = true;
            }
        }
    }

    let panel_gap = band_gap.max(scale_px(sc, 4));
    let fps_as_rows = vertical_layout && show_fps;
    let separate_fps_column = show_fps && !fps_as_rows;
    let fps_panel_width = fps_col_w + 2 * pads_x;
    let metrics_origin_x = if separate_fps_column && row_count > 0 {
        fps_panel_width + panel_gap
    } else {
        0
    };

    let left_x;
    let columns_start_x;
    let mut metrics_content_w;
    if vertical_layout {
        let label_panel_w = if label_col_w > 0 {
            label_col_w + 2 * pads_x
        } else {
            0
        };
        let mut x = metrics_origin_x;
        left_x = x + pads_x;
        if label_panel_w > 0 {
            x += label_panel_w + cross_gap;
        }
        columns_start_x = x + pads_x;
        metrics_content_w = if label_panel_w > 0 {
            label_panel_w + cross_gap
        } else {
            0
        };
        for c in 0..grid_cols {
            let tail_gap = if c + 1 < grid_cols { cross_gap } else { 0 };
            col_widths[c] = value_widths[c] + 2 * pads_x + tail_gap;
            metrics_content_w += col_widths[c];
        }
    } else {
        if label_col_w > 0 {
            label_col_w += entry_gap;
        }
        let mut total_cols_w = 0_i32;
        for c in 0..grid_cols {
            let tail_gap = if c + 1 < grid_cols && value_widths[c] > 0 {
                cell_gap
            } else {
                0
            };
            let graph_w = if inline_graph_columns[c] {
                scale_px(sc, GRAPH_WIDTH) + entry_gap
            } else {
                0
            };
            col_widths[c] = value_widths[c] + tail_gap + graph_w;
            total_cols_w += col_widths[c];
        }
        left_x = metrics_origin_x + pads_x;
        columns_start_x = left_x + label_col_w;
        metrics_content_w = (columns_start_x - metrics_origin_x) + total_cols_w + pads_x;
    }

    let fps_row_h = row_panel_h.max(fps_content_h);
    let fps_column_h = if show_fps && !fps_as_rows {
        text_panel_h.max(fps_content_h)
    } else {
        text_panel_h
    };
    let metrics_offset_y = (fps_column_h - text_panel_h) / 2;
    let fps_block_h = if fps_as_rows && row_count > 0 {
        fps_row_h + band_gap
    } else {
        0
    };

    if row_count == 0 {
        metrics_content_w = 0;
    }
    if fps_as_rows {
        metrics_content_w = metrics_content_w.max(fps_panel_width);
    }

    let text_panel_w = metrics_origin_x + metrics_content_w;
    let metrics_top = fps_block_h + metrics_offset_y;
    let text_panel_rect = RectI::new(
        metrics_origin_x,
        metrics_top,
        metrics_content_w,
        text_panel_h,
    );

    let fps_panel_rect = if fps_as_rows {
        RectI::new(0, 0, text_panel_w, fps_row_h)
    } else if show_fps {
        RectI::new(0, 0, fps_panel_width, fps_column_h)
    } else {
        RectI::EMPTY
    };

    let mut text_panel_rects = Vec::new();
    if vertical_layout {
        let label_panel_w = if label_col_w > 0 {
            label_col_w + 2 * pads_x
        } else {
            0
        };
        if device_header_h > 0 {
            let mut hx = metrics_origin_x
                + if label_panel_w > 0 {
                    label_panel_w + cross_gap
                } else {
                    0
                };
            for &vw in &value_widths {
                let panel_w = vw + 2 * pads_x;
                text_panel_rects.push(RectI::new(hx, metrics_top, panel_w, row_panel_h));
                hx += panel_w + cross_gap;
            }
        }
        for (r, &offset) in row_offsets.iter().enumerate() {
            let row_y = metrics_top + offset;
            if label_panel_w > 0 {
                text_panel_rects.push(RectI::new(
                    metrics_origin_x,
                    row_y,
                    label_panel_w,
                    row_panel_h,
                ));
            }
            let mut mx = metrics_origin_x
                + if label_panel_w > 0 {
                    label_panel_w + cross_gap
                } else {
                    0
                };
            for (c, &vw) in value_widths.iter().enumerate() {
                let panel_w = vw + 2 * pads_x;
                if cells
                    .iter()
                    .any(|cell| cell.row == r as i32 && cell.col == c as i32)
                {
                    text_panel_rects.push(RectI::new(mx, row_y, panel_w, row_panel_h));
                }
                mx += panel_w + cross_gap;
            }
        }
    } else {
        if device_header_h > 0 {
            text_panel_rects.push(RectI::new(
                metrics_origin_x,
                metrics_top,
                metrics_content_w,
                row_panel_h,
            ));
        }
        for (r, &offset) in row_offsets.iter().enumerate() {
            let h = row_panel_h
                + if row_has_graph[r] {
                    graph_row_height
                } else {
                    0
                };
            text_panel_rects.push(RectI::new(
                metrics_origin_x,
                metrics_top + offset,
                metrics_content_w,
                h,
            ));
        }
    }

    let width = text_panel_w.max(fps_panel_rect.right()).max(1);
    let height = (metrics_top + text_panel_h)
        .max(fps_panel_rect.bottom())
        .max(1);

    OverlayLayoutMetrics {
        scale: sc,
        pad_x,
        pad_y,
        inner_pad_x,
        inner_pad_y,
        entry_gap,
        row_offsets,
        value_widths,
        col_widths,
        show_fps,
        show_headers: inputs.show_headers,
        show_labels: show_metric_labels,
        vertical_layout,
        separate_fps_column: show_fps,
        cells,
        cell_texts,
        slots_per_row,
        row_count,
        left_x,
        columns_start_x,
        device_header_height: device_header_h,
        metrics_origin_y: metrics_top,
        fps_panel_rect,
        text_panel_rect,
        text_panel_rects,
        width,
        height,
    }
}

/// Hysteresis state machine for showing/lingering the FPS counter only when real
/// frames are active (3 s positive delay to appear, 3 s linger after dropping to 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FpsVisibilityState {
    current_fps: i32,
    zero_since_ms: Option<u64>,
    positive_since_ms: Option<u64>,
    was_visible: bool,
}

impl Default for FpsVisibilityState {
    fn default() -> Self {
        Self::new()
    }
}

impl FpsVisibilityState {
    pub const fn new() -> Self {
        Self {
            current_fps: -1,
            zero_since_ms: None,
            positive_since_ms: None,
            was_visible: false,
        }
    }

    pub const fn current_fps(&self) -> i32 {
        self.current_fps
    }

    pub fn reset(&mut self) {
        self.current_fps = -1;
        self.zero_since_ms = None;
        self.positive_since_ms = None;
        self.was_visible = false;
    }

    pub fn update(&mut self, sample: f64, now_ms: u64) {
        let fps = if sample.is_finite() && sample >= 0.0 {
            sample.round() as i32
        } else {
            -1
        };
        self.current_fps = fps;

        if fps > 0 {
            self.zero_since_ms = None;
            let since = *self.positive_since_ms.get_or_insert(now_ms);
            if now_ms.saturating_sub(since) >= FPS_POSITIVE_SHOW_DELAY_MS {
                self.was_visible = true;
            }
        } else {
            self.positive_since_ms = None;
            self.zero_since_ms.get_or_insert(now_ms);
        }
    }

    pub fn is_visible_at(&self, now_ms: u64) -> bool {
        if self.current_fps > 0 {
            return self
                .positive_since_ms
                .is_some_and(|since| now_ms.saturating_sub(since) >= FPS_POSITIVE_SHOW_DELAY_MS);
        }
        if self.current_fps < 0 {
            return false;
        }
        self.zero_since_ms
            .is_some_and(|since| now_ms.saturating_sub(since) < FPS_SHOW_DELAY_MS)
            && self.was_visible
    }

    pub fn is_visible(&mut self, now_ms: u64) -> bool {
        let visible = self.is_visible_at(now_ms);
        if self.current_fps == 0 && !visible {
            self.was_visible = false;
        }
        visible
    }

    #[cfg(test)]
    pub(crate) fn set_visible_for_test(&mut self, fps: i32, positive_since_ms: u64) {
        self.current_fps = fps;
        self.positive_since_ms = Some(positive_since_ms);
        self.zero_since_ms = None;
        self.was_visible = fps > 0;
    }
}
