//! Unified Software & Firmware fan curve graph matching `DESIGN.md`,
//! `WpfFanCurveControl.cs`, and `NativeFanStageGraph.cs`.
//!
//! Contracts enforced:
//! - Fixed **0–100°C** horizontal axis (no 30°C floor, no dynamic left-axis expansion).
//! - **Software**: no mandatory zero-RPM anchor; first point freely editable in temp &
//!   RPM/% and removable if another valid point remains; visual flat lead-in from 0°C to
//!   the first point at that point's duty with NO "Initial" label or marker.
//! - **Firmware**: Stage 0 lead-in is a vertical-only, non-deletable diamond RPM handle
//!   drawn at 0°C (never alters temperature threshold); Stages 1–10 editable; **Stage 11
//!   excluded from main graph** (Advanced Stage Editor only).

use core::fmt::Write as _;

use crate::controls::StackText;
use crate::dpi::{DipPoint, DipRect};
use crate::renderer::{Canvas, RenderError, TextAlign, TextFormatSpec, TextWeight, VerticalAlign};
use crate::theme::{ThemeTokens, TypographyTokens};

pub const MIN_CELSIUS: i32 = 0;
pub const MAX_CELSIUS: i32 = 100;
pub const TEMP_GRID_STEP_CELSIUS: i32 = 10;
pub const FIRMWARE_MAIN_GRAPH_MAX_STAGE: i32 = 10;
const HANDLE_HIT_RADIUS_SQ: f32 = 14.0 * 14.0;

/// Graph backend mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FanCurveMode {
    Software { use_rpm: bool, linear: bool },
    Firmware,
}

/// Single point on either the Software curve or Firmware EC stage table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanGraphPoint {
    /// Firmware stage index (`0` = lead-in handle, `1..=10` = main graph stages,
    /// `11` = Advanced Stage Editor only and excluded from main graph).
    /// Software curves use sequential indices `0..len`.
    pub stage: i32,
    pub temperature_c: i32,
    pub value: i32, // RPM or % depending on mode
    pub is_lead_in: bool,
}

impl FanGraphPoint {
    pub const fn software(index: i32, temperature_c: i32, value: i32) -> Self {
        Self {
            stage: index,
            temperature_c,
            value,
            is_lead_in: false,
        }
    }

    pub const fn firmware_lead_in(rpm: i32) -> Self {
        Self {
            stage: 0,
            temperature_c: -1,
            value: rpm,
            is_lead_in: true,
        }
    }

    pub const fn firmware_stage(stage: i32, temperature_c: i32, rpm: i32) -> Self {
        Self {
            stage,
            temperature_c,
            value: rpm,
            is_lead_in: false,
        }
    }
}

/// Retained state and math for `FanCurveCanvas`.
#[derive(Debug, Clone)]
pub struct FanCurveCanvas {
    pub mode: FanCurveMode,
    pub points: Vec<FanGraphPoint>,
    pub factory_points: Vec<FanGraphPoint>,
    pub max_rpm: i32,
    pub max_editable_y: Option<i32>,
    pub restrict_below_factory: bool,
    pub selected_stage: Option<i32>,
    pub active_stage: Option<i32>,
    pub hover_stage: Option<i32>,
    pub can_add: bool,
    pub can_remove: bool,
    dragging: Option<(i32, DipPoint, i32, i32)>, // (stage, origin, start_temp, start_val)
}

impl FanCurveCanvas {
    pub fn new(mode: FanCurveMode, max_rpm: i32) -> Self {
        Self {
            mode,
            points: Vec::new(),
            factory_points: Vec::new(),
            max_rpm: max_rpm.max(1000),
            max_editable_y: None,
            restrict_below_factory: matches!(mode, FanCurveMode::Software { .. }),
            selected_stage: None,
            active_stage: None,
            hover_stage: None,
            can_add: true,
            can_remove: true,
            dragging: None,
        }
    }

    /// Always returns `0` (fixed 0–100°C horizontal axis, never 30°C floor).
    pub const fn plot_min_celsius(&self) -> i32 {
        MIN_CELSIUS
    }

    pub const fn plot_max_celsius(&self) -> i32 {
        MAX_CELSIUS
    }

    pub fn max_y(&self) -> i32 {
        match self.mode {
            FanCurveMode::Software { use_rpm: false, .. } => 100,
            _ => {
                let mut m = self.max_rpm.max(1);
                for p in self.points.iter().chain(self.factory_points.iter()) {
                    if self.is_plottable(p) {
                        m = m.max(p.value);
                    }
                }
                m
            }
        }
    }

    pub fn plot_rect(&self, bounds: DipRect) -> DipRect {
        let left_gutter = match self.mode {
            FanCurveMode::Software { use_rpm: false, .. } => 34.0,
            _ => 46.0,
        };
        DipRect::new(
            bounds.x + left_gutter,
            bounds.y + 12.0,
            (bounds.width - left_gutter - 16.0).max(1.0),
            (bounds.height - 38.0).max(1.0),
        )
    }

    /// Excludes Firmware Stage 11 (and anything > 10 or > 100°C) from main graph rendering/hits.
    pub fn is_plottable(&self, point: &FanGraphPoint) -> bool {
        match self.mode {
            FanCurveMode::Firmware => {
                if point.is_lead_in && point.stage == 0 {
                    return true;
                }
                (0..=FIRMWARE_MAIN_GRAPH_MAX_STAGE).contains(&point.stage)
                    && (MIN_CELSIUS..=MAX_CELSIUS).contains(&point.temperature_c)
            }
            FanCurveMode::Software { .. } => {
                (MIN_CELSIUS..=MAX_CELSIUS).contains(&point.temperature_c)
            }
        }
    }

    pub fn temp_to_x(&self, plot: DipRect, temp_c: i32) -> f32 {
        let clamped = temp_c.clamp(MIN_CELSIUS, MAX_CELSIUS) as f32;
        plot.x + plot.width * (clamped - MIN_CELSIUS as f32) / (MAX_CELSIUS - MIN_CELSIUS) as f32
    }

    pub fn value_to_y(&self, plot: DipRect, val: i32) -> f32 {
        self.value_to_y_with_max(plot, val, self.max_y())
    }

    #[inline]
    fn value_to_y_with_max(&self, plot: DipRect, val: i32, max_y: i32) -> f32 {
        let max_y_f = max_y.max(1) as f32;
        plot.bottom() - plot.height * (val.clamp(0, max_y) as f32) / max_y_f
    }

    pub fn point_position(&self, plot: DipRect, pt: &FanGraphPoint) -> DipPoint {
        self.point_position_with_max(plot, pt, self.max_y())
    }

    #[inline]
    fn point_position_with_max(&self, plot: DipRect, pt: &FanGraphPoint, max_y: i32) -> DipPoint {
        let x = if pt.is_lead_in {
            plot.x
        } else {
            self.temp_to_x(plot, pt.temperature_c)
        };
        DipPoint::new(x, self.value_to_y_with_max(plot, pt.value, max_y))
    }

    /// Separates overlapping Firmware Stage 0 lead-in and Stage 1@0°C handles by ±5 DIP
    /// while leaving curve coordinates exact (matching `NativeFanStageGraph.HandlePosition`).
    pub fn handle_position(&self, plot: DipRect, pt: &FanGraphPoint) -> DipPoint {
        self.handle_position_with_max(plot, pt, self.max_y())
    }

    fn handle_position_with_max(&self, plot: DipRect, pt: &FanGraphPoint, max_y: i32) -> DipPoint {
        let mut pos = self.point_position_with_max(plot, pt, max_y);
        if self.mode == FanCurveMode::Firmware
            && (pt.is_lead_in || (pt.stage == 1 && pt.temperature_c == MIN_CELSIUS))
        {
            let collides = self.points.iter().any(|other| {
                if pt.is_lead_in {
                    other.stage == 1 && other.temperature_c == MIN_CELSIUS
                } else {
                    other.is_lead_in
                }
            });
            if collides {
                pos.x += if pt.is_lead_in { -5.0 } else { 5.0 };
            }
        }
        pos
    }

    pub fn x_to_temp(&self, plot: DipRect, x: f32) -> i32 {
        let frac = ((x - plot.x) / plot.width.max(1.0)).clamp(0.0, 1.0);
        (MIN_CELSIUS as f32 + frac * (MAX_CELSIUS - MIN_CELSIUS) as f32).round() as i32
    }

    pub fn hit_test_handle(&self, bounds: DipRect, pt: DipPoint) -> Option<i32> {
        let plot = self.plot_rect(bounds);
        let mut best: Option<(i32, f32)> = None;
        for p in &self.points {
            if !self.is_plottable(p) {
                continue;
            }
            let hp = self.handle_position(plot, p);
            let dx = hp.x - pt.x;
            let dy = hp.y - pt.y;
            let d2 = dx * dx + dy * dy;
            if d2 <= HANDLE_HIT_RADIUS_SQ && best.is_none_or(|(_, bd)| d2 < bd) {
                best = Some((p.stage, d2));
            }
        }
        best.map(|(s, _)| s)
    }

    pub fn begin_drag(&mut self, bounds: DipRect, pt: DipPoint) -> bool {
        let Some(stage) = self.hit_test_handle(bounds, pt) else {
            self.selected_stage = None;
            return false;
        };
        let Some(p) = self.points.iter().find(|x| x.stage == stage).copied() else {
            return false;
        };
        self.selected_stage = Some(stage);
        self.dragging = Some((stage, pt, p.temperature_c, p.value));
        true
    }

    /// Updates dragged handle respecting mode rules:
    /// - Firmware Stage 0 is **vertical-only** (`temperature_c` stays untouched).
    /// - Software first point is **freely editable** in both temperature and RPM/%.
    pub fn drag_to(
        &mut self,
        bounds: DipRect,
        pt: DipPoint,
        snap_to_grid: bool,
    ) -> Option<FanGraphPoint> {
        let (stage, origin, start_temp, start_val) = self.dragging?;
        let plot = self.plot_rect(bounds);
        let idx = self.points.iter().position(|x| x.stage == stage)?;
        let max_y = self.max_y();
        let edit_cap = self.max_editable_y.map_or(max_y, |c| c.min(max_y));
        let dy = origin.y - pt.y;
        let mut next_val = (start_val
            + ((dy / plot.height.max(1.0)) * max_y as f32).round() as i32)
            .clamp(0, edit_cap);
        if snap_to_grid {
            let step = match self.mode {
                FanCurveMode::Software { use_rpm: false, .. } => 5,
                _ => ((max_y as f32 * 0.05).round() as i32).max(50),
            };
            next_val = ((next_val as f32 / step as f32).round() as i32 * step).clamp(0, edit_cap);
        }

        if self.points[idx].is_lead_in && self.mode == FanCurveMode::Firmware {
            // Stage 0 lead-in is vertical-only: NEVER rewrite its temperature threshold!
            self.points[idx].value = next_val;
            return Some(self.points[idx]);
        }

        let dx = pt.x - origin.x;
        let mut next_temp = (start_temp
            + ((dx / plot.width.max(1.0)) * (MAX_CELSIUS - MIN_CELSIUS) as f32).round() as i32)
            .clamp(MIN_CELSIUS, MAX_CELSIUS);
        if snap_to_grid {
            next_temp = ((next_temp as f32 / TEMP_GRID_STEP_CELSIUS as f32).round() as i32
                * TEMP_GRID_STEP_CELSIUS)
                .clamp(MIN_CELSIUS, MAX_CELSIUS);
        }

        if matches!(self.mode, FanCurveMode::Software { .. }) {
            let min_t = if idx == 0 {
                MIN_CELSIUS
            } else {
                self.points[idx - 1].temperature_c + 1
            };
            let max_t = if idx + 1 == self.points.len() {
                MAX_CELSIUS
            } else {
                self.points[idx + 1].temperature_c - 1
            };
            if min_t <= max_t {
                next_temp = next_temp.clamp(min_t, max_t);
            } else {
                next_temp = start_temp;
            }
        }

        self.points[idx].temperature_c = next_temp;
        self.points[idx].value = next_val;
        Some(self.points[idx])
    }

    pub fn end_drag(&mut self) {
        self.dragging = None;
    }

    /// Removes a point if allowed:
    /// - Firmware Stage 0 lead-in is **non-deletable**.
    /// - Software first point IS removable as long as at least 1 other point remains.
    pub fn remove_point(&mut self, stage: i32) -> bool {
        if !self.can_remove {
            return false;
        }
        let Some(idx) = self.points.iter().position(|p| p.stage == stage) else {
            return false;
        };
        if self.mode == FanCurveMode::Firmware && self.points[idx].is_lead_in {
            return false;
        }
        if matches!(self.mode, FanCurveMode::Software { .. }) && self.points.len() <= 1 {
            return false;
        }
        self.points.remove(idx);
        if self.selected_stage == Some(stage) {
            self.selected_stage = None;
        }
        true
    }

    /// Adds a Software point at `(temp_c, value)` keeping points sorted by temperature.
    pub fn add_software_point(&mut self, temp_c: i32, value: i32) -> bool {
        if !self.can_add || self.mode == FanCurveMode::Firmware {
            return false;
        }
        let t = temp_c.clamp(MIN_CELSIUS, MAX_CELSIUS);
        if self.points.iter().any(|p| p.temperature_c == t) {
            return false;
        }
        let cap = self.max_editable_y.unwrap_or_else(|| self.max_y());
        let v = value.clamp(0, cap);
        self.points.push(FanGraphPoint::software(0, t, v));
        self.points.sort_by_key(|p| p.temperature_c);
        for (i, p) in self.points.iter_mut().enumerate() {
            p.stage = i as i32;
        }
        true
    }

    /// Formats selected point readout (`N°C · … RPM` / `N°C · …%`), never adding an "Initial" label.
    pub fn format_point_readout(&self, pt: &FanGraphPoint) -> String {
        let display_temp = if pt.is_lead_in {
            MIN_CELSIUS
        } else {
            pt.temperature_c
        };
        match self.mode {
            FanCurveMode::Software { use_rpm: false, .. } => {
                format!("{display_temp}°C · {}%", pt.value)
            }
            _ => format!("{display_temp}°C · {} RPM", pt.value),
        }
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        const TEMP_LABELS: [&str; 11] = [
            "0°C", "10°C", "20°C", "30°C", "40°C", "50°C", "60°C", "70°C", "80°C", "90°C", "100°C",
        ];
        const PCT_LABELS: [&str; 6] = ["0%", "20%", "40%", "60%", "80%", "100%"];

        let plot = self.plot_rect(bounds);
        let label_fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CHART_LABEL,
            TextWeight::Normal,
            locale,
        )
        .with_tabular(true)
        .with_align(TextAlign::Trailing, VerticalAlign::Center);
        let x_fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CHART_LABEL,
            TextWeight::Normal,
            locale,
        )
        .with_tabular(true)
        .with_align(TextAlign::Center, VerticalAlign::Top);

        let max_y = self.max_y();
        let y_steps = match self.mode {
            FanCurveMode::Software { use_rpm: false, .. } => 5,
            _ => 10,
        };
        for i in 0..=y_steps {
            let y = plot.bottom() - plot.height * (i as f32 / y_steps as f32);
            canvas.draw_line(
                DipPoint::new(plot.x, y),
                DipPoint::new(plot.right(), y),
                theme.separator,
                1.0,
                false,
            )?;
            let label_rect =
                DipRect::new(bounds.x, y - 7.0, (plot.x - bounds.x - 6.0).max(0.0), 14.0);
            match self.mode {
                FanCurveMode::Software { use_rpm: false, .. } => {
                    if let Some(&pct_label) = PCT_LABELS.get(i) {
                        canvas.draw_text_spec(
                            pct_label,
                            label_rect,
                            label_fmt,
                            theme.text_secondary,
                            None,
                        )?;
                    }
                }
                _ => {
                    let rpm = if i == 0 {
                        0
                    } else if i == y_steps {
                        max_y
                    } else {
                        ((max_y as f32 * i as f32 / y_steps as f32 / 50.0).round() as i32) * 50
                    };
                    let mut rpm_buf = StackText::<24>::new();
                    let _ = write!(rpm_buf, "{rpm}");
                    canvas.draw_text_spec(
                        rpm_buf.as_str(),
                        label_rect,
                        label_fmt,
                        theme.text_secondary,
                        None,
                    )?;
                }
            }
        }

        for (step_idx, &temp_label) in TEMP_LABELS.iter().enumerate() {
            let temp = MIN_CELSIUS + (step_idx as i32) * TEMP_GRID_STEP_CELSIUS;
            let x = self.temp_to_x(plot, temp);
            canvas.draw_line(
                DipPoint::new(x, plot.y),
                DipPoint::new(x, plot.bottom()),
                theme.separator,
                1.0,
                false,
            )?;
            canvas.draw_text_spec(
                temp_label,
                DipRect::new(x - 18.0, plot.bottom() + 6.0, 36.0, 14.0),
                x_fmt,
                theme.text_secondary,
                None,
            )?;
        }

        let clip = DipRect::new(
            plot.x - 10.0,
            plot.y - 10.0,
            plot.width + 20.0,
            plot.height + 20.0,
        );
        canvas.push_clip(clip);

        // Dashed factory reference curve (stack buffer avoids per-frame Vec allocation).
        let mut poly_stack = [DipPoint::default(); 64];
        let mut poly_heap = Vec::new();
        {
            let factory_line = self.fill_polyline_slice(
                plot,
                &self.factory_points,
                max_y,
                &mut poly_stack,
                &mut poly_heap,
            );
            if factory_line.len() >= 2 {
                canvas.draw_polyline(
                    factory_line,
                    theme.text_secondary.with_alpha(0x8C),
                    1.5,
                    true,
                )?;
            }
        }

        // Active user curve (with visual lead-in from 0°C for Software curves; no "Initial" marker).
        {
            let active_line = self.fill_polyline_slice(
                plot,
                &self.points,
                max_y,
                &mut poly_stack,
                &mut poly_heap,
            );
            if active_line.len() >= 2 {
                canvas.draw_polyline(active_line, theme.accent, 2.25, false)?;
            }
        }

        // Handles.
        for p in &self.points {
            if !self.is_plottable(p) {
                continue;
            }
            let pos = self.handle_position_with_max(plot, p, max_y);
            let selected = self.selected_stage == Some(p.stage);
            let hovered = self.hover_stage == Some(p.stage);
            let active = self.active_stage == Some(p.stage);
            if p.is_lead_in {
                // Diamond handle drawn at 0°C for Firmware Stage 0 lead-in.
                let r = if selected { 5.5 } else { 4.5 };
                let diamond = [
                    DipPoint::new(pos.x, pos.y - r),
                    DipPoint::new(pos.x + r, pos.y),
                    DipPoint::new(pos.x, pos.y + r),
                    DipPoint::new(pos.x - r, pos.y),
                    DipPoint::new(pos.x, pos.y - r),
                ];
                if active {
                    canvas.stroke_ellipse(pos, r + 4.5, r + 4.5, theme.text_primary, 1.0)?;
                }
                if selected || hovered {
                    canvas.stroke_ellipse(
                        pos,
                        r + 2.5,
                        r + 2.5,
                        theme.accent,
                        if selected { 1.5 } else { 1.0 },
                    )?;
                }
                canvas.draw_polyline(&diamond, theme.accent, 2.0, false)?;
            } else {
                let r = if selected {
                    5.0
                } else if hovered {
                    4.0
                } else {
                    3.5
                };
                if active {
                    canvas.stroke_ellipse(pos, 9.0, 9.0, theme.text_primary, 1.0)?;
                }
                if selected || hovered {
                    canvas.stroke_ellipse(
                        pos,
                        if selected { 8.0 } else { 6.5 },
                        if selected { 8.0 } else { 6.5 },
                        theme.accent,
                        if selected { 1.5 } else { 1.0 },
                    )?;
                }
                canvas.fill_ellipse(pos, r, r, theme.accent)?;
            }
        }
        canvas.pop_clip();

        // Selected point readout badge (`N°C · … RPM`/`%`).
        if let Some(sel_stage) = self.selected_stage.or(self.hover_stage)
            && let Some(sel_pt) = self
                .points
                .iter()
                .find(|p| p.stage == sel_stage && self.is_plottable(p))
        {
            let mut text_buf = StackText::<48>::new();
            let display_temp = if sel_pt.is_lead_in {
                MIN_CELSIUS
            } else {
                sel_pt.temperature_c
            };
            match self.mode {
                FanCurveMode::Software { use_rpm: false, .. } => {
                    let _ = write!(text_buf, "{display_temp}°C · {}%", sel_pt.value);
                }
                _ => {
                    let _ = write!(text_buf, "{display_temp}°C · {} RPM", sel_pt.value);
                }
            }
            let text = text_buf.as_str();
            let badge_fmt = TextFormatSpec::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CHART_LABEL,
                TextWeight::Medium,
                locale,
            )
            .with_tabular(true)
            .with_align(TextAlign::Center, VerticalAlign::Center);
            let m = canvas
                .text_cache_mut()
                .measure_text_spec(text, badge_fmt, 200.0, 20.0, None)?;
            let bw = m.width + 12.0;
            let bh = m.height + 4.0;
            let anchor = self.handle_position_with_max(plot, sel_pt, max_y);
            let bx = (anchor.x - bw * 0.5)
                .clamp(plot.x + 2.0, (plot.right() - bw - 2.0).max(plot.x + 2.0));
            let by = if anchor.y - bh - 12.0 >= plot.y {
                anchor.y - bh - 12.0
            } else {
                (anchor.y + 12.0).min(plot.bottom() - bh - 2.0)
            };
            let br = DipRect::new(bx, by, bw, bh);
            canvas.fill_rounded_rect(br, 4.0, theme.elevated_card_bg)?;
            canvas.stroke_rounded_rect(br, 4.0, theme.separator, 1.0)?;
            canvas.draw_text_spec(text, br, badge_fmt, theme.text_primary, None)?;
        }
        Ok(())
    }

    fn fill_polyline_slice<'a>(
        &self,
        plot: DipRect,
        pts: &[FanGraphPoint],
        max_y: i32,
        stack: &'a mut [DipPoint; 64],
        heap: &'a mut Vec<DipPoint>,
    ) -> &'a [DipPoint] {
        let mut visible = pts.iter().filter(|p| self.is_plottable(p));
        let Some(first_pt) = visible.next() else {
            return &[];
        };
        if pts.len() * 2 + 2 <= stack.len() {
            let mut len = 0usize;
            let first = self.point_position_with_max(plot, first_pt, max_y);
            match self.mode {
                FanCurveMode::Firmware => {
                    stack[len] = first;
                    len += 1;
                    let mut prev = first;
                    for p in visible {
                        let cur = self.point_position_with_max(plot, p, max_y);
                        stack[len] = DipPoint::new(cur.x, prev.y);
                        len += 1;
                        stack[len] = cur;
                        len += 1;
                        prev = cur;
                    }
                    stack[len] = DipPoint::new(plot.right(), prev.y);
                    len += 1;
                }
                FanCurveMode::Software { linear, .. } => {
                    stack[len] = DipPoint::new(plot.x, first.y);
                    len += 1;
                    stack[len] = first;
                    len += 1;
                    let mut prev = first;
                    for p in visible {
                        let cur = self.point_position_with_max(plot, p, max_y);
                        if !linear {
                            stack[len] = DipPoint::new(cur.x, prev.y);
                            len += 1;
                        }
                        stack[len] = cur;
                        len += 1;
                        prev = cur;
                    }
                    if prev.x < plot.right() {
                        stack[len] = DipPoint::new(plot.right(), prev.y);
                        len += 1;
                    }
                }
            }
            &stack[..len]
        } else {
            heap.clear();
            self.build_polyline_into(plot, pts, max_y, heap);
            heap.as_slice()
        }
    }

    fn build_polyline_into(
        &self,
        plot: DipRect,
        pts: &[FanGraphPoint],
        max_y: i32,
        out: &mut Vec<DipPoint>,
    ) {
        let mut visible = pts.iter().filter(|p| self.is_plottable(p));
        let Some(first_pt) = visible.next() else {
            return;
        };
        out.reserve(pts.len() * 2 + 2);
        let first = self.point_position_with_max(plot, first_pt, max_y);
        match self.mode {
            FanCurveMode::Firmware => {
                out.push(first);
                let mut prev = first;
                for p in visible {
                    let cur = self.point_position_with_max(plot, p, max_y);
                    out.push(DipPoint::new(cur.x, prev.y));
                    out.push(cur);
                    prev = cur;
                }
                out.push(DipPoint::new(plot.right(), prev.y));
            }
            FanCurveMode::Software { linear, .. } => {
                // Visual flat lead-in from 0°C to the first point at first point's value.
                out.push(DipPoint::new(plot.x, first.y));
                out.push(first);
                let mut prev = first;
                for p in visible {
                    let cur = self.point_position_with_max(plot, p, max_y);
                    if !linear {
                        out.push(DipPoint::new(cur.x, prev.y));
                    }
                    out.push(cur);
                    prev = cur;
                }
                if prev.x < plot.right() {
                    out.push(DipPoint::new(plot.right(), prev.y));
                }
            }
        }
    }

    #[cfg(test)]
    fn build_polyline(&self, plot: DipRect, pts: &[FanGraphPoint]) -> Vec<DipPoint> {
        let mut out = Vec::new();
        self.build_polyline_into(plot, pts, self.max_y(), &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_is_fixed_0_to_100c_and_stage_11_is_excluded() {
        let mut graph = FanCurveCanvas::new(FanCurveMode::Firmware, 6800);
        graph.points = vec![
            FanGraphPoint::firmware_lead_in(0),
            FanGraphPoint::firmware_stage(1, 50, 2000),
            FanGraphPoint::firmware_stage(10, 95, 6200),
            FanGraphPoint::firmware_stage(11, 100, 6800), // Advanced Stage Editor only!
        ];
        assert_eq!(graph.plot_min_celsius(), 0);
        assert_eq!(graph.plot_max_celsius(), 100);
        assert!(graph.is_plottable(&graph.points[0]));
        assert!(graph.is_plottable(&graph.points[1]));
        assert!(graph.is_plottable(&graph.points[2]));
        assert!(!graph.is_plottable(&graph.points[3]));
    }

    #[test]
    fn firmware_stage_0_is_vertical_only_and_non_deletable() {
        let mut graph = FanCurveCanvas::new(FanCurveMode::Firmware, 6000);
        graph.points = vec![
            FanGraphPoint::firmware_lead_in(1000),
            FanGraphPoint::firmware_stage(1, 55, 2500),
        ];
        let bounds = DipRect::new(0.0, 0.0, 500.0, 240.0);
        let plot = graph.plot_rect(bounds);
        let start_handle = graph.handle_position(plot, &graph.points[0]);
        assert!(graph.begin_drag(bounds, start_handle));
        let updated = graph
            .drag_to(
                bounds,
                DipPoint::new(start_handle.x + 120.0, start_handle.y - 40.0),
                false,
            )
            .unwrap();
        assert_eq!(updated.stage, 0);
        assert!(updated.is_lead_in);
        assert_eq!(
            updated.temperature_c, -1,
            "Stage 0 temperature threshold must never change"
        );
        assert!(updated.value > 1000);
        assert!(!graph.remove_point(0), "Stage 0 lead-in cannot be removed");
    }

    #[test]
    fn software_first_point_is_freely_editable_and_removable_with_remaining_point() {
        let mut graph = FanCurveCanvas::new(
            FanCurveMode::Software {
                use_rpm: true,
                linear: true,
            },
            6400,
        );
        graph.points = vec![
            FanGraphPoint::software(0, 45, 2000),
            FanGraphPoint::software(1, 80, 5000),
        ];
        let bounds = DipRect::new(0.0, 0.0, 500.0, 240.0);
        let plot = graph.plot_rect(bounds);
        // Lead-in starts visually at plot.x (0°C) with first point's Y.
        let poly = graph.build_polyline(plot, &graph.points);
        assert_eq!(poly[0].x, plot.x);
        assert_eq!(poly[0].y, poly[1].y);

        // First point can be dragged horizontally & vertically.
        assert!(graph.begin_drag(bounds, graph.point_position(plot, &graph.points[0])));
        let moved = graph
            .drag_to(
                bounds,
                DipPoint::new(plot.x + plot.width * 0.30, plot.y + plot.height * 0.5),
                false,
            )
            .unwrap();
        assert_ne!(moved.temperature_c, 45);
        assert_ne!(moved.value, 2000);

        // First point can be deleted while another valid point remains.
        assert!(graph.remove_point(0));
        assert_eq!(graph.points.len(), 1);
        // Last remaining point cannot be deleted.
        assert!(!graph.remove_point(1));
    }
}
