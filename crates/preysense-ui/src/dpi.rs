//! Per-Monitor V2 DPI helpers, DIP <-> physical pixel conversions, monitor
//! work-area clamping, and layout rounding matching `WindowSystemShadow`.

use preysense_platform::windows::Win32::Foundation::{HWND, POINT, RECT};
use preysense_platform::windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, MonitorFromRect, MonitorFromWindow,
};
use preysense_platform::windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
    MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};

/// Windows baseline logical DPI (100% scaling).
pub const STANDARD_DPI: u32 = 96;

/// Work-area inset applied when clamping `SizeToContent` windows, matching `WindowSystemShadow`.
pub const WORK_AREA_MARGIN_DIP: f32 = 16.0;

/// Per-axis DPI scale factors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DpiScale {
    pub dpi_x: u32,
    pub dpi_y: u32,
}

impl Default for DpiScale {
    fn default() -> Self {
        Self::STANDARD
    }
}

impl DpiScale {
    pub const STANDARD: Self = Self {
        dpi_x: STANDARD_DPI,
        dpi_y: STANDARD_DPI,
    };

    /// Creates a `DpiScale`, clamping zero/invalid inputs to `STANDARD_DPI`.
    pub const fn new(dpi_x: u32, dpi_y: u32) -> Self {
        Self {
            dpi_x: if dpi_x == 0 { STANDARD_DPI } else { dpi_x },
            dpi_y: if dpi_y == 0 { STANDARD_DPI } else { dpi_y },
        }
    }

    pub const fn uniform(dpi: u32) -> Self {
        Self::new(dpi, dpi)
    }

    pub fn scale_x(self) -> f32 {
        self.dpi_x as f32 / STANDARD_DPI as f32
    }

    pub fn scale_y(self) -> f32 {
        self.dpi_y as f32 / STANDARD_DPI as f32
    }

    pub fn dip_to_px_x(self, dip: f32) -> i32 {
        (dip * self.scale_x()).round() as i32
    }

    pub fn dip_to_px_y(self, dip: f32) -> i32 {
        (dip * self.scale_y()).round() as i32
    }

    pub fn dip_to_px_size(self, size: DipSize) -> PxSize {
        PxSize {
            width: self.dip_to_px_x(size.width).max(0),
            height: self.dip_to_px_y(size.height).max(0),
        }
    }

    pub fn dip_to_px_rect(self, rect: DipRect) -> PxRect {
        let left = self.dip_to_px_x(rect.x);
        let top = self.dip_to_px_y(rect.y);
        let right = self.dip_to_px_x(rect.x + rect.width);
        let bottom = self.dip_to_px_y(rect.y + rect.height);
        PxRect {
            left,
            top,
            right: right.max(left),
            bottom: bottom.max(top),
        }
    }

    pub fn px_to_dip_x(self, px: i32) -> f32 {
        px as f32 / self.scale_x()
    }

    pub fn px_to_dip_y(self, px: i32) -> f32 {
        px as f32 / self.scale_y()
    }

    pub fn px_to_dip_size(self, size: PxSize) -> DipSize {
        DipSize {
            width: self.px_to_dip_x(size.width).max(0.0),
            height: self.px_to_dip_y(size.height).max(0.0),
        }
    }

    pub fn px_to_dip_rect(self, rect: PxRect) -> DipRect {
        let x = self.px_to_dip_x(rect.left);
        let y = self.px_to_dip_y(rect.top);
        DipRect {
            x,
            y,
            width: self.px_to_dip_x(rect.width()).max(0.0),
            height: self.px_to_dip_y(rect.height()).max(0.0),
        }
    }

    /// Snaps a DIP coordinate to the nearest physical pixel boundary in DIPs.
    pub fn snap_dip_x(self, dip: f32) -> f32 {
        let s = self.scale_x();
        (dip * s).round() / s
    }

    /// Snaps a DIP coordinate to the nearest physical pixel boundary in DIPs.
    pub fn snap_dip_y(self, dip: f32) -> f32 {
        let s = self.scale_y();
        (dip * s).round() / s
    }

    /// Snaps a DIP rect so all four edges land cleanly on physical pixels.
    pub fn snap_dip_rect(self, rect: DipRect) -> DipRect {
        let x0 = self.snap_dip_x(rect.x);
        let y0 = self.snap_dip_y(rect.y);
        let x1 = self.snap_dip_x(rect.x + rect.width);
        let y1 = self.snap_dip_y(rect.y + rect.height);
        DipRect {
            x: x0,
            y: y0,
            width: (x1 - x0).max(0.0),
            height: (y1 - y0).max(0.0),
        }
    }
}

/// Rounds a DIP coordinate to the nearest whole layout unit (matching `GameArtworkFrame`).
#[inline]
pub fn round_layout(value: f32) -> f32 {
    if value.is_finite() {
        value.round()
    } else {
        0.0
    }
}

/// Device-independent point.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DipPoint {
    pub x: f32,
    pub y: f32,
}

impl DipPoint {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// Device-independent size.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DipSize {
    pub width: f32,
    pub height: f32,
}

impl DipSize {
    pub const ZERO: Self = Self {
        width: 0.0,
        height: 0.0,
    };

    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }

    pub fn rounded(self) -> Self {
        Self {
            width: round_layout(self.width).max(0.0),
            height: round_layout(self.height).max(0.0),
        }
    }
}

/// Device-independent rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DipRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl DipRect {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    };

    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub fn center_x(self) -> f32 {
        self.x + self.width * 0.5
    }

    pub fn center_y(self) -> f32 {
        self.y + self.height * 0.5
    }

    pub fn is_empty(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    pub fn contains(self, pt: DipPoint) -> bool {
        pt.x >= self.x && pt.x < self.right() && pt.y >= self.y && pt.y < self.bottom()
    }

    pub fn inset(self, t: Thickness) -> Self {
        let width = (self.width - t.horizontal()).max(0.0);
        let height = (self.height - t.vertical()).max(0.0);
        Self {
            x: self.x + t.left,
            y: self.y + t.top,
            width,
            height,
        }
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let r = self.right().max(other.right());
        let b = self.bottom().max(other.bottom());
        Self {
            x,
            y,
            width: r - x,
            height: b - y,
        }
    }

    pub fn intersect(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let r = self.right().min(other.right());
        let b = self.bottom().min(other.bottom());
        if r > x && b > y {
            Some(Self {
                x,
                y,
                width: r - x,
                height: b - y,
            })
        } else {
            None
        }
    }
}

/// Four-sided DIP margin or padding.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Thickness {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Thickness {
    pub const ZERO: Self = Self::uniform(0.0);

    pub const fn uniform(all: f32) -> Self {
        Self {
            left: all,
            top: all,
            right: all,
            bottom: all,
        }
    }

    pub const fn xy(horizontal: f32, vertical: f32) -> Self {
        Self {
            left: horizontal,
            top: vertical,
            right: horizontal,
            bottom: vertical,
        }
    }

    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn horizontal(self) -> f32 {
        self.left + self.right
    }

    pub fn vertical(self) -> f32 {
        self.top + self.bottom
    }
}

/// Physical pixel point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PxPoint {
    pub x: i32,
    pub y: i32,
}

/// Physical pixel size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PxSize {
    pub width: i32,
    pub height: i32,
}

/// Physical pixel rectangle (matches Win32 `RECT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PxRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PxRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn from_win32(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }

    pub fn to_win32(self) -> RECT {
        RECT {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }

    pub fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }
}

/// Maximum usable DIP size within a monitor work area after reserving `margin_dip`.
pub fn work_area_max_dip(work: PxRect, dpi: DpiScale, margin_dip: f32) -> DipSize {
    let w = (dpi.px_to_dip_x(work.width()) - margin_dip).max(1.0);
    let h = (dpi.px_to_dip_y(work.height()) - margin_dip).max(1.0);
    DipSize {
        width: w,
        height: h,
    }
}

/// Clamps a window rectangle into a monitor work area (preserving size when it fits).
/// Mirrors `WindowSystemShadow.ClampWindowPosition`.
pub fn clamp_rect_to_work_area(proposed: PxRect, work: PxRect) -> PxRect {
    let width = proposed.width().min(work.width().max(1));
    let height = proposed.height().min(work.height().max(1));
    let max_left = work.left.max(work.right - width);
    let max_top = work.top.max(work.bottom - height);
    let left = proposed.left.clamp(work.left, max_left);
    let top = proposed.top.clamp(work.top, max_top);
    PxRect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

/// Centers a window of `size` inside `work`, clamped to the work-area bounds.
pub fn center_in_work_area(size: PxSize, work: PxRect) -> PxPoint {
    let w = size.width.min(work.width().max(1)).max(1);
    let h = size.height.min(work.height().max(1)).max(1);
    let x = work.left + (work.width() - w) / 2;
    let y = work.top + (work.height() - h) / 2;
    PxPoint {
        x: x.max(work.left),
        y: y.max(work.top),
    }
}

/// Enables Per-Monitor V2 DPI awareness for the current process (idempotent).
/// Returns `false` if already set (e.g., via manifest) or unsupported.
pub fn enable_per_monitor_v2_dpi_awareness() -> bool {
    // SAFETY: `SetProcessDpiAwarenessContext` takes a static predefined context handle
    // and has no preconditions beyond process execution.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok() }
}

/// Queries effective DPI for a Win32 window handle, falling back to `96`.
pub fn dpi_for_window(hwnd: HWND) -> DpiScale {
    if hwnd.is_invalid() {
        return DpiScale::STANDARD;
    }
    // SAFETY: `hwnd` is checked non-null/valid before calling Win32 `GetDpiForWindow`.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    DpiScale::uniform(dpi)
}

/// Capped software animation cadence (60 Hz) avoiding excessive WARP CPU rasterization.
pub const MOTION_FRAME_HZ: u32 = 60;

/// Queries effective DPI for a monitor handle, falling back to `96`.
pub fn dpi_for_monitor(monitor: HMONITOR) -> DpiScale {
    if monitor.is_invalid() {
        return DpiScale::STANDARD;
    }
    let mut dpi_x = STANDARD_DPI;
    let mut dpi_y = STANDARD_DPI;
    // SAFETY: Output pointers point to valid stack `u32` variables; `monitor` is non-null.
    let hr = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    if hr.is_ok() {
        DpiScale::new(dpi_x, dpi_y)
    } else {
        DpiScale::STANDARD
    }
}

fn work_area_for_monitor(monitor: HMONITOR) -> Option<PxRect> {
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: core::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info.cbSize` is initialized to the exact struct size and `monitor` is non-null.
    let ok = unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() };
    if ok {
        Some(PxRect::from_win32(info.rcWork))
    } else {
        None
    }
}

/// Returns the monitor work area containing (or nearest to) `hwnd`.
pub fn monitor_work_area_for_window(hwnd: HWND) -> Option<PxRect> {
    // SAFETY: `MonitorFromWindow` accepts any HWND including null with `MONITOR_DEFAULTTONEAREST`.
    let mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    work_area_for_monitor(mon)
}

/// Returns the monitor work area nearest to `rect`.
pub fn monitor_work_area_for_rect(rect: PxRect) -> Option<PxRect> {
    let native = rect.to_win32();
    // SAFETY: `native` is a valid stack `RECT` pointer for the duration of the call.
    let mon = unsafe { MonitorFromRect(&native, MONITOR_DEFAULTTONEAREST) };
    work_area_for_monitor(mon)
}

/// Returns the monitor work area nearest to `pt`.
pub fn monitor_work_area_for_point(pt: PxPoint) -> Option<PxRect> {
    let native = POINT { x: pt.x, y: pt.y };
    // SAFETY: `MonitorFromPoint` takes `POINT` by value and handles any coordinate.
    let mon = unsafe { MonitorFromPoint(native, MONITOR_DEFAULTTONEAREST) };
    work_area_for_monitor(mon)
}

/// Returns the primary monitor work area.
pub fn primary_work_area() -> Option<PxRect> {
    // SAFETY: Origin point with `MONITOR_DEFAULTTOPRIMARY` returns the primary monitor.
    let mon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    work_area_for_monitor(mon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dip_pixel_round_trip_multiple_scales() {
        for dpi_val in [96u32, 120, 144, 168, 192, 240] {
            let dpi = DpiScale::uniform(dpi_val);
            let dip = DipSize::new(920.0, 560.0);
            let px = dpi.dip_to_px_size(dip);
            let back = dpi.px_to_dip_size(px);
            assert!((back.width - dip.width).abs() <= 1.0);
            assert!((back.height - dip.height).abs() <= 1.0);
        }
    }

    #[test]
    fn invalid_zero_dpi_defaults_to_96() {
        let d = DpiScale::new(0, 0);
        assert_eq!(d.dpi_x, 96);
        assert_eq!(d.dpi_y, 96);
        assert_eq!(d.scale_x(), 1.0);
    }

    #[test]
    fn clamp_rect_keeps_window_inside_work_area() {
        let work = PxRect::new(0, 0, 1920, 1032);
        let off_right = PxRect::new(1700, -50, 2260, 450);
        let clamped = clamp_rect_to_work_area(off_right, work);
        assert_eq!(clamped.left, 1360);
        assert_eq!(clamped.top, 0);
        assert_eq!(clamped.width(), 560);
        assert_eq!(clamped.height(), 500);
    }

    #[test]
    fn clamp_rect_shrinks_oversized_window_to_work_area() {
        let work = PxRect::new(100, 50, 900, 650);
        let oversized = PxRect::new(0, 0, 1200, 900);
        let clamped = clamp_rect_to_work_area(oversized, work);
        assert_eq!(clamped, work);
    }

    #[test]
    fn work_area_max_dip_accounts_for_scale_and_margin() {
        let work = PxRect::new(0, 0, 1920, 1080);
        let dpi = DpiScale::uniform(120); // 125%
        let max_dip = work_area_max_dip(work, dpi, WORK_AREA_MARGIN_DIP);
        assert!((max_dip.width - (1920.0 / 1.25 - 16.0)).abs() < 0.01);
        assert!((max_dip.height - (1080.0 / 1.25 - 16.0)).abs() < 0.01);
    }

    #[test]
    fn center_in_work_area_handles_negative_secondary_monitor() {
        let work = PxRect::new(-1920, 0, 0, 1080);
        let pos = center_in_work_area(
            PxSize {
                width: 560,
                height: 400,
            },
            work,
        );
        assert_eq!(pos, PxPoint { x: -1240, y: 340 });
    }

    #[test]
    fn snap_dip_rect_aligns_to_physical_pixels() {
        let dpi = DpiScale::uniform(144); // 1.5x
        let snapped = dpi.snap_dip_rect(DipRect::new(10.2, 5.1, 100.3, 40.2));
        let px_left = snapped.x * dpi.scale_x();
        let px_top = snapped.y * dpi.scale_y();
        let px_right = snapped.right() * dpi.scale_x();
        let px_bottom = snapped.bottom() * dpi.scale_y();
        assert!((px_left - px_left.round()).abs() < 1e-4);
        assert!((px_top - px_top.round()).abs() < 1e-4);
        assert!((px_right - px_right.round()).abs() < 1e-4);
        assert!((px_bottom - px_bottom.round()).abs() < 1e-4);
    }

    #[test]
    fn primary_monitor_work_area_is_sane() {
        if let Some(work) = primary_work_area() {
            assert!(work.width() > 0);
            assert!(work.height() > 0);
        }
    }
}
