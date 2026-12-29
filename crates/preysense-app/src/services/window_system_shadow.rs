//! DWM drop-shadow, rounded-corner, Glass/solid backdrop, erase-background, and
//! monitor work-area clamping helper matching `PreySense.Frontend/Services/WindowSystemShadow.cs`.
//!
//! Reuses `preysense_ui::dpi` and `preysense_ui::window::apply_dwm_attributes`
//! without raw-pointer struct marshaling or speculative window state mutations.

use preysense_platform::windows::Win32::Foundation::{COLORREF, HWND, RECT};
use preysense_platform::windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, FillRect, HBRUSH, HDC,
};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowRect, IsWindowVisible, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    WINDOWPOS, WM_DPICHANGED, WM_DWMCOMPOSITIONCHANGED, WM_ERASEBKGND, WM_SHOWWINDOW,
    WM_THEMECHANGED, WM_WINDOWPOSCHANGED,
};
use preysense_ui::dpi::{
    DpiScale, PxRect, WORK_AREA_MARGIN_DIP, clamp_rect_to_work_area, dpi_for_window,
    monitor_work_area_for_rect, monitor_work_area_for_window, primary_work_area, work_area_max_dip,
};
use preysense_ui::theme::Rgba;
use preysense_ui::window::{BackdropApplyReport, BackdropMode, apply_dwm_attributes};

/// Snapshot of the last surface configuration applied to a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppliedSurfaceState {
    pub hwnd: isize,
    pub backdrop: BackdropMode,
    pub light_theme: bool,
    pub solid_bg: Rgba,
    pub dpi: DpiScale,
}

/// Original author-declared window size limits (DIPs) captured before work-area clamping.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowSizeLimits {
    pub min_width_dip: f64,
    pub max_width_dip: f64,
    pub max_height_dip: f64,
}

/// Clamped effective window size limits (DIPs) constrained to the monitor work area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ComputedSizeLimits {
    pub min_width_dip: f64,
    pub max_width_dip: f64,
    pub max_height_dip: f64,
}

/// Computed coordinate adjustment for `WM_WINDOWPOSCHANGING`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowPosAdjustment {
    pub x: i32,
    pub y: i32,
    pub clear_swp_nomove: bool,
}

/// Action recommended after classifying a Win32 frame/theme/visibility message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeShadowAction {
    Ignored,
    EraseBackgroundHandled,
    RefreshSurface {
        invalidate_cache: bool,
        reapply_work_area_bounds: bool,
        queue_glass_refresh: bool,
    },
}

/// Converts an `Rgba` color into a Win32 `COLORREF` (`0x00BBGGRR`).
pub const fn colorref_from_rgba(color: Rgba) -> u32 {
    color.to_colorref()
}

/// Computes effective `MinWidth`/`MaxWidth`/`MaxHeight` (DIPs) bounded by `work`
/// minus `WORK_AREA_MARGIN_DIP` (16 DIP), matching `WindowSystemShadow.ApplyWorkAreaBounds`.
pub fn compute_work_area_size_limits(
    original: WindowSizeLimits,
    work: PxRect,
    dpi: DpiScale,
) -> ComputedSizeLimits {
    let max_dip = work_area_max_dip(work, dpi, WORK_AREA_MARGIN_DIP);
    let max_work_w = max_dip.width as f64;
    let max_work_h = max_dip.height as f64;
    ComputedSizeLimits {
        min_width_dip: sanitize_limit(original.min_width_dip, 0.0).min(max_work_w),
        max_width_dip: sanitize_limit(original.max_width_dip, max_work_w).min(max_work_w),
        max_height_dip: sanitize_limit(original.max_height_dip, max_work_h).min(max_work_h),
    }
}

fn sanitize_limit(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else if value.is_sign_positive() {
        f64::INFINITY
    } else {
        fallback
    }
}

/// Pure position-clamping calculation matching `WindowSystemShadow.ClampWindowPosition`.
/// Reuses `preysense_ui::dpi::clamp_rect_to_work_area`.
#[allow(clippy::too_many_arguments)]
pub fn compute_clamped_window_position(
    proposed_x: i32,
    proposed_y: i32,
    proposed_w: i32,
    proposed_h: i32,
    swp_flags: u32,
    current: PxRect,
    is_visible: bool,
    work: PxRect,
) -> Option<WindowPosAdjustment> {
    let showing = (swp_flags & SWP_SHOWWINDOW.0) != 0;
    let sizing = (swp_flags & SWP_NOSIZE.0) == 0;
    if !showing && (!sizing || !is_visible) {
        return None;
    }

    let moving = (swp_flags & SWP_NOMOVE.0) == 0;
    let left = if moving { proposed_x } else { current.left };
    let top = if moving { proposed_y } else { current.top };
    let width = if sizing { proposed_w } else { current.width() };
    let height = if sizing { proposed_h } else { current.height() };
    if width <= 0 || height <= 0 {
        return None;
    }

    let clamped = match (left.checked_add(width), top.checked_add(height)) {
        (Some(right), Some(bottom)) => {
            clamp_rect_to_work_area(PxRect::new(left, top, right, bottom), work)
        }
        _ => {
            let eff_w = width.min(work.width().max(1));
            let eff_h = height.min(work.height().max(1));
            let max_left = work.left.max(work.right.saturating_sub(eff_w));
            let max_top = work.top.max(work.bottom.saturating_sub(eff_h));
            let cx = left.clamp(work.left, max_left);
            let cy = top.clamp(work.top, max_top);
            PxRect::new(cx, cy, cx.saturating_add(eff_w), cy.saturating_add(eff_h))
        }
    };
    if clamped.left == left && clamped.top == top {
        return None;
    }
    Some(WindowPosAdjustment {
        x: clamped.left,
        y: clamped.top,
        clear_swp_nomove: true,
    })
}

/// Applies work-area clamping directly to a safe `&mut WINDOWPOS` reference.
pub fn apply_clamp_to_window_pos(
    pos: &mut WINDOWPOS,
    current: PxRect,
    is_visible: bool,
    work: PxRect,
) -> Option<WindowPosAdjustment> {
    let adj = compute_clamped_window_position(
        pos.x,
        pos.y,
        pos.cx,
        pos.cy,
        pos.flags.0,
        current,
        is_visible,
        work,
    )?;
    pos.x = adj.x;
    pos.y = adj.y;
    if adj.clear_swp_nomove {
        pos.flags &= !SWP_NOMOVE;
    }
    Some(adj)
}

/// Clamps a live `WINDOWPOS` against the nearest monitor work area without raw-pointer UB.
pub fn clamp_live_window_position(hwnd: HWND, pos: &mut WINDOWPOS) -> Option<WindowPosAdjustment> {
    if hwnd.is_invalid() {
        return None;
    }
    let showing = (pos.flags & SWP_SHOWWINDOW) != Default::default();
    let sizing = (pos.flags & SWP_NOSIZE) == Default::default();
    if !showing && !sizing {
        return None;
    }
    let mut rect = RECT::default();
    // SAFETY: `hwnd` is checked non-invalid and `rect` is initialized stack storage.
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return None;
    }
    // SAFETY: `hwnd` is checked non-invalid.
    let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    if !showing && !is_visible {
        return None;
    }
    let current = PxRect::from_win32(rect);
    let moving = (pos.flags & SWP_NOMOVE) == Default::default();
    let sizing = (pos.flags & SWP_NOSIZE) == Default::default();
    let left = if moving { pos.x } else { current.left };
    let top = if moving { pos.y } else { current.top };
    let width = if sizing { pos.cx } else { current.width() };
    let height = if sizing { pos.cy } else { current.height() };
    if width <= 0 || height <= 0 {
        return None;
    }
    let proposed = PxRect::new(
        left,
        top,
        left.saturating_add(width),
        top.saturating_add(height),
    );
    let work = monitor_work_area_for_rect(proposed)?;
    apply_clamp_to_window_pos(pos, current, is_visible, work)
}

/// Classifies a Win32 window message matching `WindowSystemShadow.AttachNativeHook`.
pub fn classify_native_message(
    msg: u32,
    wparam: usize,
    swp_flags: Option<u32>,
    is_glass: bool,
) -> NativeShadowAction {
    if msg == WM_ERASEBKGND {
        return if wparam != 0 && !is_glass {
            NativeShadowAction::EraseBackgroundHandled
        } else {
            NativeShadowAction::Ignored
        };
    }

    if msg == WM_DWMCOMPOSITIONCHANGED || msg == WM_THEMECHANGED {
        return NativeShadowAction::RefreshSurface {
            invalidate_cache: true,
            reapply_work_area_bounds: false,
            queue_glass_refresh: is_glass,
        };
    }

    if msg == WM_DPICHANGED {
        return NativeShadowAction::RefreshSurface {
            invalidate_cache: true,
            reapply_work_area_bounds: true,
            queue_glass_refresh: is_glass,
        };
    }

    let native_show = (msg == WM_SHOWWINDOW && wparam != 0)
        || (msg == WM_WINDOWPOSCHANGED
            && swp_flags.is_some_and(|flags| (flags & SWP_SHOWWINDOW.0) != 0));
    if native_show {
        NativeShadowAction::RefreshSurface {
            invalidate_cache: false,
            reapply_work_area_bounds: false,
            queue_glass_refresh: is_glass,
        }
    } else {
        NativeShadowAction::Ignored
    }
}

struct OwnedBrush(HBRUSH);

impl Drop for OwnedBrush {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `OwnedBrush` exclusively owns this GDI brush created by `CreateSolidBrush`.
            unsafe {
                let _ = DeleteObject(self.0.into());
            }
        }
    }
}

/// Paints the opaque themed clear color during `WM_ERASEBKGND` so entrance fades never flash white.
pub fn paint_erase_background(hwnd: HWND, hdc: HDC, color: Rgba) -> bool {
    if hwnd.is_invalid() || hdc.is_invalid() {
        return false;
    }
    let mut client = RECT::default();
    // SAFETY: `hwnd` is checked non-invalid and `client` is valid stack storage.
    if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
        return false;
    }
    // SAFETY: Valid `COLORREF`; returned handle is freed by `OwnedBrush::drop`.
    let brush = OwnedBrush(unsafe { CreateSolidBrush(COLORREF(colorref_from_rgba(color))) });
    if brush.0.is_invalid() {
        return false;
    }
    // SAFETY: `hdc`, `client`, and `brush.0` are valid for the duration of `FillRect`.
    unsafe { FillRect(hdc, &client, brush.0) != 0 }
}

/// Resolves the monitor work area for `hwnd`, falling back to `owner_hwnd` if uncreated.
pub fn monitor_work_area_for_window_or_owner(
    hwnd: HWND,
    owner_hwnd: Option<HWND>,
) -> Option<PxRect> {
    if !hwnd.is_invalid() {
        return monitor_work_area_for_window(hwnd);
    }
    if let Some(owner) = owner_hwnd.filter(|h| !h.is_invalid()) {
        return monitor_work_area_for_window(owner);
    }
    None
}

/// Resolves the usable monitor work-area dimensions in DIPs, falling back to the primary monitor.
pub fn monitor_work_area_size_dip(
    hwnd: HWND,
    owner_hwnd: Option<HWND>,
    dpi: DpiScale,
) -> Option<(f64, f64)> {
    let work =
        monitor_work_area_for_window_or_owner(hwnd, owner_hwnd).or_else(primary_work_area)?;
    Some((
        dpi.px_to_dip_x(work.width()) as f64,
        dpi.px_to_dip_y(work.height()) as f64,
    ))
}

/// Per-window shadow/backdrop state tracker with coalesced Glass refresh and redundant-write skipping.
#[derive(Debug, Default)]
pub struct WindowSystemShadowController {
    enabled: bool,
    allows_transparency: bool,
    applied_surface: Option<AppliedSurfaceState>,
    original_size_limits: Option<WindowSizeLimits>,
    pending_glass_refresh: bool,
}

impl WindowSystemShadowController {
    pub const fn new(enabled: bool, allows_transparency: bool) -> Self {
        Self {
            enabled,
            allows_transparency,
            applied_surface: None,
            original_size_limits: None,
            pending_glass_refresh: false,
        }
    }

    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub const fn allows_transparency(&self) -> bool {
        self.allows_transparency
    }

    pub const fn applied_surface(&self) -> Option<AppliedSurfaceState> {
        self.applied_surface
    }

    pub const fn has_pending_glass_refresh(&self) -> bool {
        self.pending_glass_refresh
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.pending_glass_refresh = false;
            self.applied_surface = None;
        }
    }

    pub fn invalidate_surface(&mut self) {
        self.applied_surface = None;
    }

    pub fn cancel_pending_refresh(&mut self) {
        self.pending_glass_refresh = false;
    }

    /// Consumes a queued one-shot Glass refresh request (no polling timer).
    pub fn take_pending_glass_refresh(&mut self) -> bool {
        let pending = self.pending_glass_refresh;
        self.pending_glass_refresh = false;
        pending
    }

    /// Returns `true` when applying a solid surface would be completely redundant.
    pub fn should_skip_reapply(
        &self,
        next: AppliedSurfaceState,
        current_clear_color: Option<Rgba>,
    ) -> bool {
        next.backdrop == BackdropMode::Solid
            && self.applied_surface == Some(next)
            && current_clear_color == Some(next.solid_bg)
    }

    /// Applies surface state through an injectable backend closure (testable without an HWND).
    pub fn apply_with<F>(
        &mut self,
        next: AppliedSurfaceState,
        is_visible: bool,
        current_clear_color: Option<Rgba>,
        apply_backend: F,
    ) -> Option<BackdropApplyReport>
    where
        F: FnOnce(BackdropMode, bool) -> BackdropApplyReport,
    {
        if !self.enabled || self.allows_transparency || next.hwnd == 0 {
            return None;
        }
        if self.should_skip_reapply(next, current_clear_color) {
            return None;
        }
        let report = apply_backend(next.backdrop, next.light_theme);
        self.applied_surface = Some(next);
        if next.backdrop != BackdropMode::Solid && is_visible {
            self.pending_glass_refresh = true;
        } else if next.backdrop == BackdropMode::Solid {
            self.pending_glass_refresh = false;
        }
        Some(report)
    }

    /// Applies DWM rounded corners, dark mode, shadow, and Glass/solid backdrop to a live HWND
    /// by reusing `preysense_ui::window::apply_dwm_attributes`.
    pub fn apply_to_hwnd(
        &mut self,
        hwnd: HWND,
        backdrop: BackdropMode,
        light_theme: bool,
        solid_bg: Rgba,
        is_visible: bool,
        current_clear_color: Option<Rgba>,
    ) -> Option<BackdropApplyReport> {
        if hwnd.is_invalid() {
            return None;
        }
        let next = AppliedSurfaceState {
            hwnd: hwnd.0 as isize,
            backdrop,
            light_theme,
            solid_bg,
            dpi: dpi_for_window(hwnd),
        };
        self.apply_with(next, is_visible, current_clear_color, |mode, light| {
            apply_dwm_attributes(hwnd, mode, light)
        })
    }

    /// Caches the window's original DIP size limits once and clamps them to `work`.
    pub fn resolve_work_area_limits(
        &mut self,
        original: WindowSizeLimits,
        work: PxRect,
        dpi: DpiScale,
    ) -> ComputedSizeLimits {
        let base = *self.original_size_limits.get_or_insert(original);
        compute_work_area_size_limits(base, work, dpi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_platform::windows::Win32::UI::WindowsAndMessaging::SET_WINDOW_POS_FLAGS;

    #[test]
    fn clamps_work_area_limits_and_caches_original_limits() {
        let mut ctrl = WindowSystemShadowController::new(true, false);
        let original = WindowSizeLimits {
            min_width_dip: 1100.0,
            max_width_dip: 1600.0,
            max_height_dip: 1200.0,
        };
        let small_work = PxRect::new(0, 0, 1280, 720);
        let dpi_125 = DpiScale::uniform(120);
        let first = ctrl.resolve_work_area_limits(original, small_work, dpi_125);
        assert!((first.max_width_dip - (1280.0 / 1.25 - 16.0)).abs() < 0.01);
        assert!((first.max_height_dip - (720.0 / 1.25 - 16.0)).abs() < 0.01);
        assert!((first.min_width_dip - first.max_width_dip).abs() < 0.01);

        // Passing smaller already-clamped values does not overwrite cached originals.
        let large_work = PxRect::new(0, 0, 2560, 1440);
        let restored = ctrl.resolve_work_area_limits(
            WindowSizeLimits {
                min_width_dip: 100.0,
                max_width_dip: 100.0,
                max_height_dip: 100.0,
            },
            large_work,
            DpiScale::STANDARD,
        );
        assert_eq!(restored.min_width_dip, 1100.0);
        assert_eq!(restored.max_width_dip, 1600.0);
        assert_eq!(restored.max_height_dip, 1200.0);
    }

    #[test]
    fn clamps_window_pos_on_negative_secondary_monitor_and_skips_hidden_moves() {
        let work = PxRect::new(-1920, 0, 0, 1032);
        let current = PxRect::new(-100, 100, 400, 500);

        // Hidden non-show move without SWP_SHOWWINDOW is ignored.
        let mut hidden_pos = WINDOWPOS {
            x: 500,
            y: 900,
            cx: 500,
            cy: 400,
            flags: SWP_NOMOVE,
            ..Default::default()
        };
        assert_eq!(
            apply_clamp_to_window_pos(&mut hidden_pos, current, false, work),
            None
        );

        // Showing window off the right/bottom edge clamps cleanly and clears SWP_NOMOVE.
        let mut show_pos = WINDOWPOS {
            x: 500,
            y: 900,
            cx: 500,
            cy: 400,
            flags: SWP_SHOWWINDOW | SWP_NOMOVE,
            ..Default::default()
        };
        let adj =
            apply_clamp_to_window_pos(&mut show_pos, current, false, work).expect("should clamp");
        assert_eq!(adj.x, -500);
        assert_eq!(adj.y, 100);
        assert_eq!(show_pos.x, -500);
        assert_eq!(show_pos.y, 100);
        assert_eq!(show_pos.flags & SWP_NOMOVE, SET_WINDOW_POS_FLAGS(0));

        // Zero-sized window is untouched.
        assert_eq!(
            compute_clamped_window_position(
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW.0,
                PxRect::new(0, 0, 0, 0),
                true,
                work
            ),
            None
        );

        // Extreme coordinates near i32::MAX must not truncate width via saturating_add.
        let extreme = compute_clamped_window_position(
            i32::MAX - 10,
            i32::MAX - 10,
            500,
            400,
            SWP_SHOWWINDOW.0,
            PxRect::new(0, 0, 500, 400),
            true,
            PxRect::new(0, 0, 1920, 1080),
        )
        .expect("extreme coords clamp");
        assert_eq!(extreme.x, 1420);
        assert_eq!(extreme.y, 680);
    }

    #[test]
    fn classifies_messages_and_coalesces_surface_refreshes() {
        assert_eq!(
            classify_native_message(WM_ERASEBKGND, 1, None, false),
            NativeShadowAction::EraseBackgroundHandled
        );
        assert_eq!(
            classify_native_message(WM_ERASEBKGND, 1, None, true),
            NativeShadowAction::Ignored
        );
        assert_eq!(
            classify_native_message(WM_DPICHANGED, 0, None, true),
            NativeShadowAction::RefreshSurface {
                invalidate_cache: true,
                reapply_work_area_bounds: true,
                queue_glass_refresh: true,
            }
        );
        assert_eq!(
            classify_native_message(WM_THEMECHANGED, 0, None, false),
            NativeShadowAction::RefreshSurface {
                invalidate_cache: true,
                reapply_work_area_bounds: false,
                queue_glass_refresh: false,
            }
        );
        assert_eq!(
            classify_native_message(WM_WINDOWPOSCHANGED, 0, Some(SWP_SHOWWINDOW.0), true),
            NativeShadowAction::RefreshSurface {
                invalidate_cache: false,
                reapply_work_area_bounds: false,
                queue_glass_refresh: true,
            }
        );
        assert_eq!(
            classify_native_message(WM_SHOWWINDOW, 0, None, false),
            NativeShadowAction::Ignored
        );

        let bg = Rgba::from_rgb(0x18, 0x1A, 0x1E);
        assert_eq!(colorref_from_rgba(bg), 0x001E_1A18);

        let mut transparent = WindowSystemShadowController::new(true, true);
        let solid = AppliedSurfaceState {
            hwnd: 1,
            backdrop: BackdropMode::Solid,
            light_theme: false,
            solid_bg: bg,
            dpi: DpiScale::STANDARD,
        };
        assert!(
            transparent
                .apply_with(solid, true, Some(bg), |_, _| unreachable!())
                .is_none()
        );

        let mut ctrl = WindowSystemShadowController::new(true, false);
        let mut calls = 0usize;
        let report = BackdropApplyReport {
            rounded_corners: true,
            dark_mode: true,
            material_applied: false,
            fell_back_to_solid: false,
        };
        assert!(
            ctrl.apply_with(solid, true, Some(bg), |_, _| {
                calls += 1;
                report
            })
            .is_some()
        );
        // Redundant solid apply with matching clear color is skipped.
        assert!(
            ctrl.apply_with(solid, true, Some(bg), |_, _| {
                calls += 1;
                report
            })
            .is_none()
        );
        assert_eq!(calls, 1);

        // Glass theme queues a single coalesced refresh when visible.
        let glass = AppliedSurfaceState {
            backdrop: BackdropMode::GlassAcrylic,
            ..solid
        };
        assert!(
            ctrl.apply_with(glass, true, Some(Rgba::TRANSPARENT), |_, _| {
                calls += 1;
                BackdropApplyReport {
                    material_applied: true,
                    ..report
                }
            })
            .is_some()
        );
        assert!(ctrl.has_pending_glass_refresh());
        assert!(ctrl.take_pending_glass_refresh());
        assert!(!ctrl.take_pending_glass_refresh());
        // Re-applying Glass queues refresh; switching back to Solid cancels it.
        assert!(
            ctrl.apply_with(glass, true, Some(Rgba::TRANSPARENT), |_, _| {
                calls += 1;
                BackdropApplyReport {
                    material_applied: true,
                    ..report
                }
            })
            .is_some()
        );
        assert!(ctrl.has_pending_glass_refresh());
        assert!(
            ctrl.apply_with(solid, true, Some(bg), |_, _| {
                calls += 1;
                report
            })
            .is_some()
        );
        assert!(!ctrl.has_pending_glass_refresh());
        assert!(!ctrl.take_pending_glass_refresh());
        assert_eq!(calls, 4);
    }
}
