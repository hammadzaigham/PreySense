//! Software & Firmware fan-graph state math matching `DESIGN.md` and `FanStage.cs`:
//! - Fixed 0–100°C horizontal axis on both graphs (never a 30°C floor).
//! - Software curves allow 0 RPM/%, no mandatory 0-RPM anchor, visual flat lead-in from 0°C.
//! - Firmware Stage 0 is a vertical-only, non-deletable handle at 0°C (never alters rise/fall).
//! - Stages 1–10 editable on main graph; Stage 11 terminal ceilings editable only in
//!   Advanced Stage Editor on qualified PHN16S-71 EC 1.08 firmware (0..factory max).

pub const FAN_AXIS_MIN_C: i32 = 0;
pub const FAN_AXIS_MAX_C: i32 = 100;
pub const DISABLED_TRIP_CELSIUS: i32 = 127;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurvePoint {
    pub temp_c: i32,
    pub value: i32, // RPM or %
}

/// Evaluates a Software fan curve with flat lead-in from 0°C to the first point
/// and linear interpolation between adjacent points (0 RPM allowed).
pub fn evaluate_software_curve(points: &[CurvePoint], temp_c: f64) -> i32 {
    if points.is_empty() {
        return 0;
    }
    if !temp_c.is_finite() {
        return points.last().map(|p| p.value.max(0)).unwrap_or(0);
    }
    let t = temp_c.clamp(FAN_AXIS_MIN_C as f64, FAN_AXIS_MAX_C as f64);
    if t <= points[0].temp_c as f64 {
        return points[0].value.max(0);
    }
    for pair in points.windows(2) {
        let a = pair[0];
        let b = pair[1];
        if t <= b.temp_c as f64 {
            let span = (b.temp_c as f64) - (a.temp_c as f64);
            if span <= 0.0 {
                return b.value.max(0);
            }
            let frac = (t - a.temp_c as f64) / span;
            return ((a.value as f64) + frac * ((b.value as f64) - (a.value as f64)))
                .round()
                .max(0.0) as i32;
        }
    }
    points.last().map(|p| p.value.max(0)).unwrap_or(0)
}

pub fn can_remove_software_point(points_len: usize) -> bool {
    points_len > 1
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EcFanStage {
    pub cpu_rise_c: i32,
    pub cpu_fall_c: i32,
    pub gpu_rise_c: i32,
    pub gpu_fall_c: i32,
    pub cpu_boost_pct: i32,
    pub gpu_boost_pct: i32,
}

impl EcFanStage {
    pub fn normalize(&mut self) {
        self.cpu_rise_c = clamp_trip(self.cpu_rise_c);
        self.gpu_rise_c = clamp_trip(self.gpu_rise_c);
        self.cpu_fall_c = derive_fall(self.cpu_rise_c, self.cpu_fall_c);
        self.gpu_fall_c = derive_fall(self.gpu_rise_c, self.gpu_fall_c);
        self.cpu_boost_pct = self.cpu_boost_pct.clamp(0, 100);
        self.gpu_boost_pct = self.gpu_boost_pct.clamp(0, 100);
    }
}

fn clamp_trip(value: i32) -> i32 {
    if value >= DISABLED_TRIP_CELSIUS {
        DISABLED_TRIP_CELSIUS
    } else {
        value.clamp(1, DISABLED_TRIP_CELSIUS - 1)
    }
}

fn derive_fall(rise: i32, fall: i32) -> i32 {
    if rise >= DISABLED_TRIP_CELSIUS {
        return DISABLED_TRIP_CELSIUS;
    }
    if fall <= 0 {
        return 0;
    }
    fall.clamp(0, rise - 1)
}

pub fn enforce_strictly_increasing_temps(temps: &mut [i32]) {
    for i in 1..temps.len() {
        if temps[i] <= temps[i - 1] {
            temps[i] = (temps[i - 1] + 1).min(DISABLED_TRIP_CELSIUS - 1);
        }
    }
    for i in (0..temps.len().saturating_sub(1)).rev() {
        if temps[i] >= temps[i + 1] {
            temps[i] = (temps[i + 1] - 1).max(1);
        }
    }
}

/// Applies unique entry °C values onto the previous stage's rise for one sensor,
/// terminates the chain with 127 after the last visible stage, and mirrors fall = prev_rise - 1.
pub fn apply_entry_temperatures(
    stages: &mut [EcFanStage],
    stage_indices: &[usize],
    entry_celsius: &[i32],
    gpu: bool,
) {
    if stage_indices.is_empty() || stage_indices.len() != entry_celsius.len() {
        return;
    }
    let mut temps: Vec<i32> = entry_celsius.iter().map(|&t| clamp_trip(t)).collect();
    enforce_strictly_increasing_temps(&mut temps);

    for (&stage_idx, &temp) in stage_indices.iter().zip(temps.iter()) {
        if stage_idx == 0 || stage_idx >= stages.len() {
            continue;
        }
        if gpu {
            stages[stage_idx - 1].gpu_rise_c = temp;
        } else {
            stages[stage_idx - 1].cpu_rise_c = temp;
        }
    }

    let last_visible = *stage_indices.last().unwrap_or(&0);
    for stage in stages.iter_mut().skip(last_visible) {
        if gpu {
            stage.gpu_rise_c = DISABLED_TRIP_CELSIUS;
        } else {
            stage.cpu_rise_c = DISABLED_TRIP_CELSIUS;
        }
    }

    for i in 0..stages.len() {
        let rise = if gpu {
            stages[i].gpu_rise_c
        } else {
            stages[i].cpu_rise_c
        };
        let fall = if rise >= DISABLED_TRIP_CELSIUS {
            DISABLED_TRIP_CELSIUS
        } else if i == 0 {
            0
        } else {
            let prev_rise = if gpu {
                stages[i - 1].gpu_rise_c
            } else {
                stages[i - 1].cpu_rise_c
            };
            if prev_rise >= DISABLED_TRIP_CELSIUS {
                0
            } else {
                (prev_rise - 1).clamp(0, DISABLED_TRIP_CELSIUS - 2)
            }
        };
        if gpu {
            stages[i].gpu_fall_c = fall;
        } else {
            stages[i].cpu_fall_c = fall;
        }
        stages[i].normalize();
    }
}

/// Stage 0 is vertical-only (RPM/percent) and non-deletable; Stage 11 is Advanced Editor only.
pub fn is_main_graph_deletable_stage(stage_index: usize) -> bool {
    (1..=10).contains(&stage_index)
}

pub fn clamp_stage_11_ceiling(requested_rpm: i32, factory_max_rpm: i32) -> i32 {
    requested_rpm.clamp(0, factory_max_rpm.max(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_software_curve_with_flat_lead_in_and_allows_zero_rpm() {
        let pts = [
            CurvePoint {
                temp_c: 40,
                value: 0,
            },
            CurvePoint {
                temp_c: 60,
                value: 2000,
            },
            CurvePoint {
                temp_c: 80,
                value: 4000,
            },
        ];
        assert_eq!(evaluate_software_curve(&pts, 0.0), 0);
        assert_eq!(evaluate_software_curve(&pts, 30.0), 0);
        assert_eq!(evaluate_software_curve(&pts, 50.0), 1000);
        assert_eq!(evaluate_software_curve(&pts, 95.0), 4000);
        assert_eq!(evaluate_software_curve(&pts, f64::NAN), 4000);
        assert!(can_remove_software_point(2));
        assert!(!can_remove_software_point(1));
    }

    #[test]
    fn enforces_ec_stage_rise_ladder_and_terminal_127() {
        let mut stages = vec![
            EcFanStage {
                cpu_rise_c: 50,
                cpu_fall_c: 0,
                gpu_rise_c: 50,
                gpu_fall_c: 0,
                cpu_boost_pct: 20,
                gpu_boost_pct: 20,
            };
            4
        ];
        apply_entry_temperatures(&mut stages, &[1, 2], &[55, 55], false);
        assert_eq!(stages[0].cpu_rise_c, 55);
        assert_eq!(stages[1].cpu_rise_c, 56);
        assert_eq!(stages[1].cpu_fall_c, 54);
        assert_eq!(stages[2].cpu_rise_c, DISABLED_TRIP_CELSIUS);
        assert_eq!(stages[3].cpu_rise_c, DISABLED_TRIP_CELSIUS);
        assert!(!is_main_graph_deletable_stage(0));
        assert!(is_main_graph_deletable_stage(1));
        assert!(!is_main_graph_deletable_stage(11));
        assert_eq!(clamp_stage_11_ceiling(0, 6200), 0);
        assert_eq!(clamp_stage_11_ceiling(9999, 6200), 6200);
    }
}
