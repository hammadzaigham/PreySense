//! Multi-monitor DPI-aware window placement and work-area clamping matching
//! `MainWindow.Visibility.cs`, `MainWindow.QuickGaming.cs`, and `WindowSystemShadow.cs`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PxRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PxRect {
    pub const fn width(self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    pub const fn height(self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PxPlacement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Clamps desired DIP window size against monitor work area (with 16 DIP vertical margin
/// matching `MeasureDashboardDip`) and converts to physical pixels.
pub fn clamp_dip_size_to_work_area(
    desired_width_dip: f64,
    desired_height_dip: f64,
    max_width_dip: Option<f64>,
    max_height_dip: Option<f64>,
    work_px: PxRect,
    dpi_scale_x: f64,
    dpi_scale_y: f64,
) -> (i32, i32) {
    let sx = if dpi_scale_x.is_finite() {
        dpi_scale_x.max(0.5)
    } else {
        1.0
    };
    let sy = if dpi_scale_y.is_finite() {
        dpi_scale_y.max(0.5)
    } else {
        1.0
    };
    let work_w_dip = ((work_px.width().max(1) as f64) / sx).max(1.0);
    let work_h_dip = ((work_px.height().max(1) as f64) / sy - 16.0).max(1.0);

    let cap_w = max_width_dip
        .filter(|v| v.is_finite())
        .unwrap_or(work_w_dip)
        .min(work_w_dip)
        .max(1.0);
    let cap_h = max_height_dip
        .filter(|v| v.is_finite())
        .unwrap_or(work_h_dip)
        .min(work_h_dip)
        .max(1.0);
    let dw = if desired_width_dip.is_finite() {
        desired_width_dip
    } else {
        1.0
    };
    let dh = if desired_height_dip.is_finite() {
        desired_height_dip
    } else {
        1.0
    };
    let final_w_px = (dw.clamp(1.0, cap_w) * sx).round() as i32;
    let final_h_px = (dh.clamp(1.0, cap_h) * sy).round() as i32;
    (final_w_px.max(1), final_h_px.max(1))
}

/// Centers a window within `work_px` and clamps it inside work-area boundaries.
pub fn center_in_work_area(width_px: i32, height_px: i32, work_px: PxRect) -> PxPlacement {
    let w = width_px.clamp(1, work_px.width().max(1));
    let h = height_px.clamp(1, work_px.height().max(1));
    let max_left = work_px.right.saturating_sub(w).max(work_px.left);
    let max_top = work_px.bottom.saturating_sub(h).max(work_px.top);
    let x = work_px
        .left
        .saturating_add((work_px.width().saturating_sub(w)) / 2)
        .clamp(work_px.left, max_left);
    let y = work_px
        .top
        .saturating_add((work_px.height().saturating_sub(h)) / 2)
        .clamp(work_px.top, max_top);
    PxPlacement {
        x,
        y,
        width: w,
        height: h,
    }
}

/// Clamps an existing window position into `work_px` without resizing.
pub fn clamp_position_to_work_area(
    left: i32,
    top: i32,
    width_px: i32,
    height_px: i32,
    work_px: PxRect,
) -> (i32, i32) {
    let w = width_px.max(0);
    let h = height_px.max(0);
    let max_left = work_px.right.saturating_sub(w).max(work_px.left);
    let max_top = work_px.bottom.saturating_sub(h).max(work_px.top);
    (
        left.clamp(work_px.left, max_left),
        top.clamp(work_px.top, max_top),
    )
}

/// Returns `true` when `current_rect` is still at the last programmatic auto-placed origin
/// (within 2 px tolerance), meaning the user has not manually dragged the window away.
pub fn should_auto_recenter(last_auto_pos: Option<(i32, i32)>, current_rect: PxRect) -> bool {
    last_auto_pos.is_some_and(|(ax, ay)| {
        (current_rect.left - ax).abs() <= 2 && (current_rect.top - ay).abs() <= 2
    })
}

/// Computes placement when a content-sized window changes dimensions.
///
/// When `recenter` is `true`, the window stays centered inside `work_px`. Otherwise its
/// top-left origin is preserved and clamped into `work_px` so growing content never pushes
/// the window off-screen or behind the taskbar.
pub fn reposition_for_content_resize(
    current_rect: PxRect,
    target_width_px: i32,
    target_height_px: i32,
    work_px: PxRect,
    recenter: bool,
) -> PxPlacement {
    if recenter {
        return center_in_work_area(target_width_px, target_height_px, work_px);
    }
    let w = target_width_px.clamp(1, work_px.width().max(1));
    let h = target_height_px.clamp(1, work_px.height().max(1));
    let (x, y) = clamp_position_to_work_area(current_rect.left, current_rect.top, w, h, work_px);
    PxPlacement {
        x,
        y,
        width: w,
        height: h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_hidpi_dashboard_and_centers_inside_negative_monitor_coords() {
        // Secondary monitor to the left of primary at 150% DPI.
        let work = PxRect {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1032,
        };
        let (w, h) = clamp_dip_size_to_work_area(500.0, 900.0, None, None, work, 1.5, 1.5);
        assert_eq!(w, 750);
        assert!(h <= work.height());
        let p = center_in_work_area(w, h, work);
        assert!(p.x >= work.left && p.x + p.width <= work.right);
        assert!(p.y >= work.top && p.y + p.height <= work.bottom);
    }

    #[test]
    fn clamps_out_of_bounds_position_into_work_area() {
        let work = PxRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(
            clamp_position_to_work_area(1800, 900, 500, 400, work),
            (1420, 640)
        );
        assert_eq!(
            clamp_position_to_work_area(-50, -20, 500, 400, work),
            (0, 0)
        );
        assert_eq!(
            clamp_position_to_work_area(2000, 1200, -100, -50, work),
            (1920, 1040)
        );
        let tiny = PxRect {
            left: 0,
            top: 0,
            right: 1,
            bottom: 1,
        };
        assert_eq!(
            clamp_dip_size_to_work_area(
                500.0,
                500.0,
                Some(0.0),
                Some(-5.0),
                tiny,
                1.5,
                f64::INFINITY
            ),
            (2, 1)
        );
    }

    #[test]
    fn reposition_for_content_resize_recenters_untouched_and_clamps_dragged_windows() {
        let work = PxRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        let initial = center_in_work_area(480, 200, work);
        assert!(should_auto_recenter(
            Some((initial.x, initial.y)),
            PxRect {
                left: initial.x,
                top: initial.y,
                right: initial.x + 480,
                bottom: initial.y + 200,
            },
        ));
        let grown = reposition_for_content_resize(
            PxRect {
                left: initial.x,
                top: initial.y,
                right: initial.x + 480,
                bottom: initial.y + 200,
            },
            480,
            720,
            work,
            true,
        );
        assert_eq!(grown.x, (1920 - 480) / 2);
        assert_eq!(grown.y, (1032 - 720) / 2);

        let dragged = PxRect {
            left: 1400,
            top: 800,
            right: 1880,
            bottom: 1000,
        };
        assert!(!should_auto_recenter(Some((initial.x, initial.y)), dragged));
        let clamped = reposition_for_content_resize(dragged, 480, 600, work, false);
        assert_eq!(clamped.x, 1400);
        assert_eq!(clamped.y, 1032 - 600);

        let huge = reposition_for_content_resize(dragged, 2400, 1400, work, false);
        assert_eq!(
            huge,
            PxPlacement {
                x: 0,
                y: 0,
                width: 1920,
                height: 1032,
            }
        );
    }
}
