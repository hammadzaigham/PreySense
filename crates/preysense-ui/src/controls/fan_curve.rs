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
use std::time::{Duration, Instant};

use crate::controls::StackText;
use crate::dpi::{DipPoint, DipRect};
use crate::motion::{
    AnimatedProperty, Easing, MotionEngine, TrackKey, control_child_node_id,
};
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

/// Precomputed RPM values across temperatures `0..=100°C` and discrete 10% headroom
/// steps (`0%, 10%, ..., 100%`, 11 steps) for 10%-increment ROM-boost controllers
/// (Compal `PHN16-72` and `PT314-51s`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscreteHeadroomTable {
    /// `rpm_at_step[temp_c][step]` where `temp_c in 0..=100` and `step in 0..=10` (`boost = step * 10%`).
    pub rpm_at_step: Box<[[i32; 11]; 101]>,
}

impl DiscreteHeadroomTable {
    pub fn new(rpm_at_step: [[i32; 11]; 101]) -> Self {
        Self {
            rpm_at_step: Box::new(rpm_at_step),
        }
    }

    pub fn target_rpm(&self, temp_c: i32, step: usize) -> i32 {
        let t = temp_c.clamp(MIN_CELSIUS, MAX_CELSIUS) as usize;
        let s = step.min(10);
        self.rpm_at_step[t][s]
    }

    pub fn floor_rpm(&self, temp_c: i32) -> i32 {
        self.target_rpm(temp_c, 0)
    }

    /// Snaps `requested_rpm` at `temp_c` to the nearest achievable 10% headroom step
    /// (`0..=10`), never falling below the immutable factory ROM floor (`step 0`).
    /// Matches `CompalFanCurve::estimate_boost_percent_at_temp`.
    pub fn quantize_step(&self, temp_c: i32, requested_rpm: i32) -> (usize, i32) {
        let t = temp_c.clamp(MIN_CELSIUS, MAX_CELSIUS) as usize;
        let row = &self.rpm_at_step[t];
        let mut previous = row[0];
        if requested_rpm <= previous {
            return (0, previous);
        }
        for (step, &next) in row.iter().enumerate().skip(1) {
            if requested_rpm <= next {
                return if next - requested_rpm < requested_rpm - previous {
                    (step, next)
                } else {
                    (step - 1, previous)
                };
            }
            previous = next;
        }
        (10, row[10])
    }

    /// Steps from `current_rpm` at `temp_c` by `delta` 10%-headroom increments (`+1` / `-1`).
    pub fn step_from_rpm(&self, temp_c: i32, current_rpm: i32, delta: i32) -> (usize, i32) {
        let (cur_step, _) = self.quantize_step(temp_c, current_rpm);
        let next_step = (cur_step as i32 + delta).clamp(0, 10) as usize;
        (next_step, self.target_rpm(temp_c, next_step))
    }

    /// Evaluates the firmware-like stepped 10%-headroom hardware RPM at `temp_c` for `points`
    /// (no linear ramp interpolation between control points; matches `FanCurveFollower` ROM evaluation).
    pub fn evaluate_curve_rpm(&self, points: &[FanGraphPoint], temp_c: i32) -> i32 {
        let floor = self.floor_rpm(temp_c);
        if points.is_empty() || temp_c < points[0].temperature_c {
            return floor;
        }
        let mut idx = 0usize;
        while idx + 1 < points.len() && points[idx + 1].temperature_c <= temp_c {
            idx += 1;
        }
        let pt = points[idx];
        let (pt_step, stage_rpm) = self.quantize_step(pt.temperature_c, pt.value);
        if pt_step == 0 {
            return floor;
        }
        self.quantize_step(temp_c, stage_rpm.max(floor)).1
    }
}

/// Retained state and math for `FanCurveCanvas`.
#[derive(Debug, Clone)]
pub struct FanCurveCanvas {
    pub mode: FanCurveMode,
    pub points: Vec<FanGraphPoint>,
    pub factory_points: Vec<FanGraphPoint>,
    /// Optional lead-in factory RPM used from `0°C` up to the first factory point
    /// (e.g., `Some(0)` for Compal ROM curves whose first threshold starts at 42–65°C).
    pub lead_in_factory_rpm: Option<i32>,
    /// Optional 10%-headroom quantization table for Compal ROM-boost systems (`PHN16-72` / `PT314-51s`).
    pub discrete_headroom: Option<DiscreteHeadroomTable>,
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
            lead_in_factory_rpm: None,
            discrete_headroom: None,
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
            _ => 31.0,
        };
        let right_gutter = 16.0;
        let top_gutter = 10.0;
        let bottom_gutter = 24.0;
        DipRect::new(
            bounds.x + left_gutter,
            bounds.y + top_gutter,
            (bounds.width - left_gutter - right_gutter).max(1.0),
            (bounds.height - top_gutter - bottom_gutter).max(1.0),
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

    pub fn is_dragging(&self) -> bool {
        self.dragging.is_some()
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

    pub fn snap_target(&self, value: i32) -> i32 {
        let step = match self.mode {
            FanCurveMode::Software { use_rpm: false, .. } => 5,
            _ => ((self.max_y() as f32 * 0.05).round() as i32).max(1),
        };
        ((value as f32 / step as f32).round() as i32) * step
    }

    pub fn insertion_point(&self, temperature: i32, snap: bool) -> (i32, i32) {
        let t = if snap {
            // Match nearest visible tick, breaking ties toward the lower tick.
            (temperature + (TEMP_GRID_STEP_CELSIUS - 1) / 2) / TEMP_GRID_STEP_CELSIUS
                * TEMP_GRID_STEP_CELSIUS
        } else {
            temperature
        }
        .clamp(MIN_CELSIUS, MAX_CELSIUS);
        let value = if let Some(table) = &self.discrete_headroom {
            table.evaluate_curve_rpm(&self.points, t)
        } else {
            let i = self.points.partition_point(|p| p.temperature_c < t);
            match (i.checked_sub(1).map(|j| self.points[j]), self.points.get(i)) {
                (Some(a), Some(b))
                    if matches!(self.mode, FanCurveMode::Software { linear: true, .. }) =>
                {
                    let f = f64::from(t - a.temperature_c)
                        / f64::from(b.temperature_c - a.temperature_c);
                    (f64::from(a.value) + f * f64::from(b.value - a.value)).round() as i32
                }
                (_, Some(b)) if t == b.temperature_c => b.value,
                (Some(a), _) => a.value,
                (_, Some(b)) => b.value,
                _ => 0,
            }
        };
        let value = if snap && self.discrete_headroom.is_none() {
            self.snap_target(value)
        } else {
            value
        };
        (t, self.bounded_value(t, value))
    }

    /// Returns the immutable factory/ROM floor RPM at `temp` (respecting `lead_in_factory_rpm`
    /// and `discrete_headroom`).
    pub fn factory_rpm_at(&self, temp: i32) -> i32 {
        if let Some(table) = &self.discrete_headroom {
            return table.floor_rpm(temp);
        }
        self.factory_points
            .iter()
            .rev()
            .find(|p| p.is_lead_in || p.temperature_c <= temp)
            .map_or_else(|| self.lead_in_factory_rpm.unwrap_or(0), |p| p.value)
    }

    fn bounded_value(&self, temp: i32, value: i32) -> i32 {
        let cap = self.max_editable_y.unwrap_or_else(|| self.max_y()).max(0);
        let floor = if self.restrict_below_factory {
            self.factory_rpm_at(temp).clamp(0, cap)
        } else {
            0
        };
        let clamped = value.clamp(floor, cap);
        if let Some(table) = &self.discrete_headroom {
            table.quantize_step(temp, clamped).1.clamp(floor, cap)
        } else {
            clamped
        }
    }

    fn set_point_value(&mut self, i: usize, value: i32) {
        let mut target = self.bounded_value(self.points[i].temperature_c, value);
        if self.mode == FanCurveMode::Firmware {
            let low = i.checked_sub(1).map_or(0, |j| self.points[j].value);
            let high = self.points.get(i + 1).map_or(self.max_rpm, |p| p.value);
            if low <= high {
                target = target.clamp(low, high);
            }
        }
        self.points[i].value = target;
    }

    pub fn navigate_point(&mut self, forward: bool) -> bool {
        let current = self
            .selected_stage
            .and_then(|stage| self.points.iter().position(|p| p.stage == stage));
        let mut visible = self
            .points
            .iter()
            .enumerate()
            .filter(|(_, p)| self.is_plottable(p));
        let next = match current {
            None => visible.next(),
            Some(i) if forward => visible.find(|(j, _)| *j > i),
            Some(i) => visible.rfind(|(j, _)| *j < i),
        };
        if let Some((_, point)) = next {
            self.selected_stage = Some(point.stage);
            true
        } else {
            current.is_some()
        }
    }

    pub fn select_edge_point(&mut self, last: bool) -> bool {
        let mut visible = self
            .points
            .iter()
            .filter(|p| self.is_plottable(p));
        let target = if last { visible.next_back() } else { visible.next() };
        if let Some(point) = target {
            self.selected_stage = Some(point.stage);
            true
        } else {
            false
        }
    }

    pub fn nudge_selected_temp(&mut self, right: bool) -> bool {
        let Some(idx) = self
            .points
            .iter()
            .position(|p| Some(p.stage) == self.selected_stage && self.is_plottable(p))
        else {
            return false;
        };
        if self.mode == FanCurveMode::Firmware && self.points[idx].is_lead_in {
            return false;
        }
        let min_t = if idx == 0 {
            MIN_CELSIUS
        } else {
            (self.points[idx - 1].temperature_c + 1)
                .max(i32::from(self.mode == FanCurveMode::Firmware))
        };
        let max_t = if idx + 1 == self.points.len() {
            MAX_CELSIUS
        } else {
            self.points[idx + 1].temperature_c - 1
        };
        if min_t > max_t {
            return false;
        }
        let next_temp = (self.points[idx].temperature_c + if right { 1 } else { -1 })
            .clamp(min_t, max_t);
        if next_temp == self.points[idx].temperature_c {
            return false;
        }
        self.points[idx].temperature_c = next_temp;
        let current_val = self.points[idx].value;
        self.set_point_value(idx, current_val);
        true
    }

    pub fn nudge_selected(&mut self, up: bool) -> bool {
        let Some(i) = self
            .points
            .iter()
            .position(|p| Some(p.stage) == self.selected_stage && self.is_plottable(p))
        else {
            return false;
        };
        if let Some(table) = self.discrete_headroom.clone() {
            let temp = self.points[i].temperature_c;
            let cur = self.points[i].value;
            let (_, next_rpm) = table.step_from_rpm(temp, cur, if up { 1 } else { -1 });
            self.set_point_value(i, next_rpm);
            return true;
        }
        let step = match self.mode {
            FanCurveMode::Software { use_rpm: false, .. } => 1,
            _ => 50,
        };
        self.set_point_value(i, self.points[i].value + if up { step } else { -step });
        true
    }

    /// Updates dragged handle respecting mode rules:
    /// - Firmware Stage 0 is **vertical-only** (`temperature_c` stays untouched).
    /// - Software first point is **freely editable** in both temperature and RPM/%.
    /// - On 10%-headroom ROM systems (`discrete_headroom`), vertical position snaps strictly
    ///   to achievable 10% headroom steps and never drops below the ROM factory curve.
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
        if snap_to_grid && self.discrete_headroom.is_none() {
            next_val = self.snap_target(next_val).clamp(0, edit_cap);
        }

        if self.points[idx].is_lead_in && self.mode == FanCurveMode::Firmware {
            // Stage 0 lead-in is vertical-only: NEVER rewrite its temperature threshold!
            self.set_point_value(idx, next_val);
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

        {
            let min_t = if idx == 0 {
                MIN_CELSIUS
            } else {
                (self.points[idx - 1].temperature_c + 1)
                    .max(i32::from(self.mode == FanCurveMode::Firmware))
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
        self.set_point_value(idx, next_val);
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
        let v = self.bounded_value(t, value);
        self.points.push(FanGraphPoint::software(0, t, v));
        self.points.sort_by_key(|p| p.temperature_c);
        for (i, p) in self.points.iter_mut().enumerate() {
            p.stage = i as i32;
        }
        true
    }

    /// Inserts a Firmware stage point at `(temp_c, value)` after Stage 0 lead-in while
    /// keeping temperature strictly increasing and RPM monotonic (matching `NativeFanStageGraph`).
    pub fn add_firmware_point(&mut self, temp_c: i32, value: i32) -> bool {
        if !self.can_add || self.mode != FanCurveMode::Firmware {
            return false;
        }
        let desired_t = temp_c.clamp(1, MAX_CELSIUS);
        if self
            .points
            .iter()
            .any(|p| !p.is_lead_in && p.temperature_c == desired_t)
        {
            return false;
        }
        let insert_idx = self
            .points
            .iter()
            .position(|p| !p.is_lead_in && p.temperature_c > desired_t)
            .unwrap_or(self.points.len())
            .max(usize::from(
                self.points.first().is_some_and(|p| p.is_lead_in),
            ));
        let min_t = insert_idx
            .checked_sub(1)
            .map_or(1, |prev| {
                if self.points[prev].is_lead_in {
                    1
                } else {
                    (self.points[prev].temperature_c + 1).max(1)
                }
            });
        let max_t = self
            .points
            .get(insert_idx)
            .map_or(MAX_CELSIUS, |next| next.temperature_c - 1);
        if min_t > max_t {
            return false;
        }
        let t = desired_t.clamp(min_t, max_t);
        let low = insert_idx
            .checked_sub(1)
            .map_or(0, |prev| self.points[prev].value);
        let high = self
            .points
            .get(insert_idx)
            .map_or(self.max_rpm, |next| next.value);
        let mut v = self.bounded_value(t, value);
        if low <= high {
            v = v.clamp(low, high);
        }
        self.points.insert(
            insert_idx,
            FanGraphPoint::firmware_stage(insert_idx as i32, t, v),
        );
        for (i, p) in self.points.iter_mut().enumerate() {
            p.stage = i as i32;
        }
        self.selected_stage = Some(insert_idx as i32);
        true
    }

    /// Builds the stepped polyline for a 10%-headroom ROM-boost curve (`0..=100°C`) so the
    /// rendered line reflects the exact discrete EC steps rather than unattainable ramps.
    pub fn build_discrete_curve_polyline(&self, plot: DipRect, max_y: i32) -> Vec<DipPoint> {
        let Some(table) = &self.discrete_headroom else {
            return Vec::new();
        };
        let visible: Vec<FanGraphPoint> = self
            .points
            .iter()
            .copied()
            .filter(|p| self.is_plottable(p))
            .collect();
        if visible.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(64);
        let first_rpm = table.evaluate_curve_rpm(&visible, MIN_CELSIUS);
        let mut prev_rpm = first_rpm;
        let mut prev_y = self.value_to_y_with_max(plot, first_rpm, max_y);
        out.push(DipPoint::new(plot.x, prev_y));
        for temp in (MIN_CELSIUS + 1)..=MAX_CELSIUS {
            let rpm = table.evaluate_curve_rpm(&visible, temp);
            if rpm != prev_rpm {
                let x = self.temp_to_x(plot, temp);
                let y = self.value_to_y_with_max(plot, rpm, max_y);
                out.push(DipPoint::new(x, prev_y));
                out.push(DipPoint::new(x, y));
                prev_rpm = rpm;
                prev_y = y;
            }
        }
        out.push(DipPoint::new(plot.right(), prev_y));
        out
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
                format!("{display_temp} °C · {}%", pt.value)
            }
            _ => format!("{display_temp} °C · {} RPM", pt.value),
        }
    }

    /// Animates hover/selection emphasis for every plottable fan-curve handle (`110 ms` `StrongEaseOut`).
    /// Dragged handle `(x, y)` coordinates remain strictly immediate.
    pub fn sync_handle_motion(
        &self,
        motion: &mut MotionEngine,
        base_node_id: u64,
        prev_selected: Option<i32>,
        prev_hover: Option<i32>,
        now: Instant,
    ) {
        if !motion.animations_allowed() {
            for p in &self.points {
                motion.cancel_node(control_child_node_id(base_node_id, p.stage.max(0) as usize));
            }
            return;
        }
        let target_for = |stage: i32| -> f32 {
            if self.selected_stage == Some(stage) {
                1.0
            } else if self.hover_stage == Some(stage) {
                0.65
            } else {
                0.0
            }
        };
        let prev_for = |stage: i32| -> f32 {
            if prev_selected == Some(stage) {
                1.0
            } else if prev_hover == Some(stage) {
                0.65
            } else {
                0.0
            }
        };
        for p in &self.points {
            if !self.is_plottable(p) {
                continue;
            }
            let from = prev_for(p.stage);
            let to = target_for(p.stage);
            if (from - to).abs() > 0.001 {
                let child = control_child_node_id(base_node_id, p.stage.max(0) as usize);
                motion.start_float(
                    TrackKey::new(child, AnimatedProperty::Radius),
                    from,
                    to,
                    Duration::from_millis(110),
                    Easing::StrongEaseOut,
                    now,
                );
            }
        }
    }

    /// Returns `(emphasis 0..=1)` for a handle stage (used by both `FanCurveCanvas` and `views_hw`).
    pub fn handle_emphasis(
        &self,
        stage: i32,
        motion: Option<(&MotionEngine, u64)>,
    ) -> f32 {
        let rest = if self.selected_stage == Some(stage) {
            1.0
        } else if self.hover_stage == Some(stage) {
            0.65
        } else {
            0.0
        };
        let Some((engine, base_node_id)) = motion else {
            return rest;
        };
        if !engine.animations_allowed() {
            return rest;
        }
        let child = control_child_node_id(base_node_id, stage.max(0) as usize);
        engine
            .current_float(TrackKey::new(child, AnimatedProperty::Radius))
            .unwrap_or(rest)
            .clamp(0.0, 1.0)
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        self.draw_inner(canvas, bounds, theme, locale, None)
    }

    /// Draws the graph with smooth animated handle radius pop and selection halo opacity.
    pub fn draw_with_motion(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion: &MotionEngine,
        base_node_id: u64,
    ) -> Result<(), RenderError> {
        self.draw_inner(canvas, bounds, theme, locale, Some((motion, base_node_id)))
    }

    fn draw_inner(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        motion_ctx: Option<(&MotionEngine, u64)>,
    ) -> Result<(), RenderError> {
        const TEMP_LABELS: [&str; 11] = [
            "0 °C", "10 °C", "20 °C", "30 °C", "40 °C", "50 °C", "60 °C", "70 °C", "80 °C", "90 °C", "100 °C",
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
                DipRect::new(x - 18.0, plot.bottom() + 8.0, 36.0, 14.0),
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

        // Dashed stepped factory/ROM reference curve (+ shaded floor when restricted).
        let mut poly_stack = [DipPoint::default(); 64];
        let mut poly_heap = Vec::new();
        {
            let factory_visible: Vec<FanGraphPoint> = self
                .factory_points
                .iter()
                .copied()
                .filter(|p| self.is_plottable(p))
                .collect();
            if !factory_visible.is_empty() {
                let lead_rpm = self
                    .lead_in_factory_rpm
                    .unwrap_or(factory_visible[0].value);
                let mut segments: Vec<(f32, f32, f32)> =
                    Vec::with_capacity(factory_visible.len() + 1);
                let mut cur_x = plot.x;
                let mut cur_y = self.value_to_y_with_max(plot, lead_rpm, max_y);
                for pt in &factory_visible {
                    let next_x = if pt.is_lead_in {
                        plot.x
                    } else {
                        self.temp_to_x(plot, pt.temperature_c)
                    };
                    if next_x > cur_x {
                        segments.push((cur_x, next_x, cur_y));
                    }
                    cur_x = next_x;
                    cur_y = self.value_to_y_with_max(plot, pt.value, max_y);
                }
                if cur_x < plot.right() {
                    segments.push((cur_x, plot.right(), cur_y));
                }
                if self.restrict_below_factory {
                    let shade = theme.text_secondary.with_alpha(0x18);
                    for &(x0, x1, y) in &segments {
                        let h = (plot.bottom() - y).max(0.0);
                        if h > 0.5 && x1 > x0 {
                            canvas.fill_rect(DipRect::new(x0, y, x1 - x0, h), shade)?;
                        }
                    }
                }
                let mut dashed = Vec::with_capacity(segments.len() * 2);
                for &(x0, x1, y) in &segments {
                    dashed.push(DipPoint::new(x0, y));
                    dashed.push(DipPoint::new(x1, y));
                }
                if dashed.len() >= 2 {
                    canvas.draw_polyline(
                        &dashed,
                        theme.text_secondary.with_alpha(0x8C),
                        1.5,
                        true,
                    )?;
                }
            }
        }

        // Active user curve (discrete 10% headroom staircase when `discrete_headroom` is set;
        // otherwise standard Software/Firmware polyline).
        if self.discrete_headroom.is_some() {
            let active_line = self.build_discrete_curve_polyline(plot, max_y);
            if active_line.len() >= 2 {
                canvas.draw_polyline(&active_line, theme.accent, 2.25, false)?;
            }
        } else {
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
            let emphasis = self.handle_emphasis(p.stage, motion_ctx);
            let active = self.active_stage == Some(p.stage);
            if p.is_lead_in {
                // Diamond handle drawn at 0°C for Firmware Stage 0 lead-in.
                let r = 4.5 + 1.0 * emphasis;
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
                if emphasis > 0.01 {
                    let halo_a = (emphasis * 255.0).round().clamp(0.0, 255.0) as u8;
                    canvas.stroke_ellipse(
                        pos,
                        r + 2.0 + 1.0 * emphasis,
                        r + 2.0 + 1.0 * emphasis,
                        theme.accent.with_alpha(halo_a),
                        if selected { 1.5 } else { 1.0 },
                    )?;
                }
                canvas.draw_polyline(&diamond, theme.accent, 2.0, false)?;
            } else {
                let r = 3.5 + 1.5 * emphasis;
                if active {
                    canvas.stroke_ellipse(pos, 9.0, 9.0, theme.text_primary, 1.0)?;
                }
                if emphasis > 0.01 {
                    let halo_r = 6.0 + 2.0 * emphasis;
                    let halo_a = (emphasis * 255.0).round().clamp(0.0, 255.0) as u8;
                    canvas.stroke_ellipse(
                        pos,
                        halo_r,
                        halo_r,
                        theme.accent.with_alpha(halo_a),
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
                    let _ = write!(text_buf, "{display_temp} °C · {}%", sel_pt.value);
                }
                _ => {
                    let _ = write!(text_buf, "{display_temp} °C · {} RPM", sel_pt.value);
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

    #[test]
    fn discrete_headroom_enforces_rom_floor_10_percent_steps_and_firmware_like_curve() {
        let mut table = [[0i32; 11]; 101];
        for (t, row) in table.iter_mut().enumerate() {
            let floor = if t < 42 {
                0
            } else if t < 57 {
                1900
            } else if t < 69 {
                2000
            } else {
                2400
            };
            for (step, slot) in row.iter_mut().enumerate() {
                *slot = floor + ((6000 - floor) * step as i32) / 10;
            }
        }
        let headroom = DiscreteHeadroomTable::new(table);

        let mut graph = FanCurveCanvas::new(
            FanCurveMode::Software {
                use_rpm: true,
                linear: false,
            },
            6000,
        );
        graph.lead_in_factory_rpm = Some(0);
        graph.restrict_below_factory = true;
        graph.discrete_headroom = Some(headroom.clone());
        graph.factory_points = vec![
            FanGraphPoint::software(0, 42, 1900),
            FanGraphPoint::software(1, 57, 2000),
            FanGraphPoint::software(2, 69, 2400),
        ];
        graph.points = vec![
            FanGraphPoint::software(0, 42, 1900),
            FanGraphPoint::software(1, 60, 2000),
            FanGraphPoint::software(2, 69, 2400),
        ];

        let bounds = DipRect::new(0.0, 0.0, 500.0, 240.0);
        let plot = graph.plot_rect(bounds);

        // Dragging 60°C handle below ROM floor (e.g. down to 500 RPM) clamps at 2000 RPM (step 0).
        let handle_60 = graph.point_position(plot, &graph.points[1]);
        assert!(graph.begin_drag(bounds, handle_60));
        let below_rom = graph
            .drag_to(bounds, DipPoint::new(handle_60.x, plot.bottom()), false)
            .unwrap();
        assert_eq!(below_rom.value, headroom.target_rpm(60, 0));

        // Dragging 60°C handle to an intermediate value (2300 RPM) snaps strictly to step 1 (2400) or step 0 (2000),
        // never allowing an unachievable intermediate RPM.
        let mid_y = graph.value_to_y(plot, 2300);
        let snapped = graph
            .drag_to(bounds, DipPoint::new(handle_60.x, mid_y), false)
            .unwrap();
        assert_eq!(snapped.value, headroom.target_rpm(60, 1));
        graph.end_drag();

        // Keyboard Up/Down steps by exact 10% headroom increments (not stuck at +50 RPM).
        graph.selected_stage = Some(1);
        assert!(graph.nudge_selected(true));
        assert_eq!(graph.points[1].value, headroom.target_rpm(60, 2));
        assert!(graph.nudge_selected(false));
        assert_eq!(graph.points[1].value, headroom.target_rpm(60, 1));

        // Firmware-like stepped curve evaluation:
        // - Below first point (30°C) follows ROM floor = 0 RPM.
        // - At 59°C (before 60°C stage) holds 42°C stage's 0% ROM floor = 2000 RPM (no linear ramp!).
        // - At 60°C steps cleanly to step 1.
        assert_eq!(headroom.evaluate_curve_rpm(&graph.points, 30), 0);
        assert_eq!(headroom.evaluate_curve_rpm(&graph.points, 50), 1900);
        assert_eq!(headroom.evaluate_curve_rpm(&graph.points, 59), 2000);
        assert_eq!(
            headroom.evaluate_curve_rpm(&graph.points, 60),
            headroom.target_rpm(60, 1)
        );

        // Inserted point at 50°C lands on the stepped ROM curve (1900) and cannot be inserted below ROM.
        let (ins_t, ins_v) = graph.insertion_point(50, false);
        assert_eq!((ins_t, ins_v), (50, 1900));
        assert!(graph.add_software_point(55, 100));
        let added = graph.points.iter().find(|p| p.temperature_c == 55).unwrap();
        assert_eq!(added.value, 1900);
    }

    #[test]
    fn handle_motion_animates_emphasis_and_keeps_drag_coordinates_immediate() {
        let mut graph = FanCurveCanvas::new(
            FanCurveMode::Software {
                use_rpm: true,
                linear: true,
            },
            6000,
        );
        graph.points = vec![FanGraphPoint::software(0, 50, 3000)];
        let mut motion = MotionEngine::new(true);
        let t0 = Instant::now();

        graph.hover_stage = Some(0);
        graph.sync_handle_motion(&mut motion, 0x900, None, None, t0);
        assert!(motion.has_active());
        let _ = motion.tick(t0 + Duration::from_millis(55));
        let mid = graph.handle_emphasis(0, Some((&motion, 0x900)));
        assert!(mid > 0.2 && mid < 0.65);
        let _ = motion.tick(t0 + Duration::from_millis(110));
        assert!((graph.handle_emphasis(0, Some((&motion, 0x900))) - 0.65).abs() < 0.001);
        assert!(motion.is_idle());

        // Dragging updates temperature/value immediately regardless of emphasis track.
        let bounds = DipRect::new(0.0, 0.0, 500.0, 240.0);
        let plot = graph.plot_rect(bounds);
        let pos = graph.point_position(plot, &graph.points[0]);
        assert!(graph.begin_drag(bounds, pos));
        let moved = graph
            .drag_to(bounds, DipPoint::new(pos.x + 60.0, pos.y - 30.0), false)
            .unwrap();
        assert!(moved.temperature_c > 50);
        assert!(moved.value > 3000);
    }

    #[test]
    fn rpm_plot_reserves_gutter_for_four_digit_max_labels() {
        let bounds = DipRect::new(10.0, 20.0, 400.0, 300.0);
        let rpm_canvas = FanCurveCanvas::new(
            FanCurveMode::Software {
                use_rpm: true,
                linear: true,
            },
            6800,
        );
        let pct_canvas = FanCurveCanvas::new(
            FanCurveMode::Software {
                use_rpm: false,
                linear: true,
            },
            100,
        );
        assert_eq!(rpm_canvas.plot_rect(bounds).x - bounds.x, 31.0);
        assert_eq!(pct_canvas.plot_rect(bounds).x - bounds.x, 34.0);
        let plot = rpm_canvas.plot_rect(bounds);
        assert_eq!(bounds.right() - plot.right(), 16.0);
        assert_eq!(plot.y - bounds.y, 10.0);
        assert_eq!(bounds.bottom() - plot.bottom(), 24.0);

        // Boundary control points at 0°C/0 RPM and 100°C/max RPM remain hit-testable.
        let mut boundary = FanCurveCanvas::new(
            FanCurveMode::Software {
                use_rpm: true,
                linear: true,
            },
            6800,
        );
        boundary.points = vec![
            FanGraphPoint::software(0, 0, 0),
            FanGraphPoint::software(1, 100, 6800),
        ];
        let bplot = boundary.plot_rect(bounds);
        assert_eq!(
            boundary.hit_test_handle(bounds, DipPoint::new(bplot.x, bplot.bottom())),
            Some(0)
        );
        assert_eq!(
            boundary.hit_test_handle(bounds, DipPoint::new(bplot.right(), bplot.y)),
            Some(1)
        );
    }
}
