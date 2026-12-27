//! Lazy native Win32 + Direct2D window host for all 13 `HwViewSurface` views.
//!
//! Mirrors `views::common::NativeViewWindow` without adding `Send` requirements
//! (views such as `MetricsView`, `GamesLibraryView`, and `QuickGamingView` hold
//! single-threaded COM/WIC/Direct2D state):
//! - ZERO HWND, Direct2D, DirectWrite, or GPU allocations until `show()`.
//! - Deterministic release of all GPU/D2D/DWrite/HWND resources on `hide()`,
//!   `close()`, `CloseRequested`, title-bar `X` click, and `Drop`, invoking
//!   `view.on_hidden()` every time.
//! - Centralized `WindowTitleBar` top-right `X` close hit-testing and
//!   `WindowSurfaceSpec` dimension / taskbar / min-max enforcement.

use std::cell::RefCell;
use std::rc::Rc;

use preysense_platform::windows::Win32::Foundation::{HWND, RECT};
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, GetWindowRect, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOZORDER, SetWindowPos, ShowWindow,
};
use preysense_ui::controls::ThemedIcon;
use preysense_ui::dpi::{
    DipPoint, DipRect, DipSize, PxRect, center_in_work_area, dpi_for_window,
    monitor_work_area_for_window, primary_work_area, work_area_max_dip,
};
use preysense_ui::renderer::{Canvas, RenderError, RendererBackendMode, invalidate_all};
use preysense_ui::theme::{Rgba, SpacingTokens, ThemeTokens};
use preysense_ui::window::{
    BackdropMode, MouseButton, WindowEvent, WindowEventHandler, WindowHost, apply_dwm_attributes,
    create_window,
};

use crate::window_specs::{WindowSurfaceSpec, spec_for};

use super::common::{HwViewAction, HwViewContext, HwViewSurface, window_config_for};

/// Returns the canonical `WindowTitleBar` top-right close button rect (`36 × 32` DIP).
pub fn title_bar_close_rect(bounds: DipRect) -> DipRect {
    DipRect::new(
        bounds.right() - SpacingTokens::CLOSE_BUTTON_WIDTH,
        bounds.y,
        SpacingTokens::CLOSE_BUTTON_WIDTH,
        SpacingTokens::TITLE_BAR_HEIGHT,
    )
}

/// Returns `true` when `pt` lies inside the top-right `WindowTitleBar` close hit area.
pub fn hit_test_title_bar_close(bounds: DipRect, pt: DipPoint) -> bool {
    title_bar_close_rect(bounds).contains(pt)
}

/// Computes the clamped window DIP size honoring `WindowSurfaceSpec` bounds and work area.
pub fn clamp_hw_window_size(
    spec: &WindowSurfaceSpec,
    measured_height_dip: f32,
    max_work_height_dip: f32,
) -> DipSize {
    let min_w = spec.min_width_dip.unwrap_or(spec.width_dip) as f32;
    let max_w = spec
        .max_width_dip
        .unwrap_or(spec.width_dip)
        .max(spec.width_dip) as f32;
    let width = (spec.width_dip as f32).clamp(min_w, max_w);
    let min_h = SpacingTokens::TITLE_BAR_HEIGHT + 40.0;
    let cap_h = spec
        .max_height_dip
        .map(|h| (h as f32).min(max_work_height_dip))
        .unwrap_or(max_work_height_dip)
        .max(min_h);
    let height = match spec.height_dip {
        Some(fixed_h) => (fixed_h as f32).min(cap_h),
        None => measured_height_dip.min(cap_h).max(min_h),
    };
    DipSize::new(width, height)
}

struct SharedHwViewState<V: HwViewSurface> {
    view: V,
    ctx: HwViewContext,
    actions: Vec<HwViewAction>,
    last_bounds: Option<DipRect>,
    surface_active: bool,
    visible: bool,
    close_hovered: bool,
    close_pressed: bool,
}

impl<V: HwViewSurface> SharedHwViewState<V> {
    fn current_bounds(&self) -> DipRect {
        if let Some(b) = self.last_bounds {
            return b;
        }
        let spec = spec_for(self.view.surface_id());
        let size = clamp_hw_window_size(
            spec,
            self.view.measure_height_dip(&self.ctx),
            self.ctx.max_work_height_dip(),
        );
        DipRect::new(0.0, 0.0, size.width, size.height)
    }

    fn drain_view_actions(&mut self) -> Vec<HwViewAction> {
        let emitted = self.view.drain_actions();
        if !emitted.is_empty() {
            self.actions.extend(emitted.iter().cloned());
        }
        emitted
    }

    fn mark_hidden(&mut self) {
        self.surface_active = false;
        self.visible = false;
        self.close_hovered = false;
        self.close_pressed = false;
        self.view.on_hidden();
    }
}

struct HwViewHandler<V: HwViewSurface> {
    shared: Rc<RefCell<SharedHwViewState<V>>>,
}

impl<V: HwViewSurface> WindowEventHandler for HwViewHandler<V> {
    fn on_event(&mut self, host: &mut WindowHost, event: WindowEvent) {
        let Ok(mut state) = self.shared.try_borrow_mut() else {
            return;
        };
        match event {
            WindowEvent::Created { dpi } => {
                state.ctx.dpi = dpi;
                let max_h = refresh_work_area_and_max_height(host.hwnd(), &mut state.ctx);
                let spec = spec_for(state.view.surface_id());
                let size =
                    clamp_hw_window_size(spec, state.view.measure_height_dip(&state.ctx), max_h);
                state.last_bounds = Some(DipRect::new(0.0, 0.0, size.width, size.height));
                host.set_size_dip(size);
                sync_uia_from_hwnd(host, &state);
            }
            WindowEvent::DpiChanged { dpi } => {
                state.ctx.dpi = dpi;
                let max_h = refresh_work_area_and_max_height(host.hwnd(), &mut state.ctx);
                let spec = spec_for(state.view.surface_id());
                let size =
                    clamp_hw_window_size(spec, state.view.measure_height_dip(&state.ctx), max_h);
                state.last_bounds = Some(DipRect::new(0.0, 0.0, size.width, size.height));
                host.set_size_dip(size);
                sync_uia_from_hwnd(host, &state);
                invalidate_all(host.hwnd());
            }
            WindowEvent::Resized { size_px, dpi } => {
                state.ctx.dpi = dpi;
                state.last_bounds = Some(DipRect::new(
                    0.0,
                    0.0,
                    dpi.px_to_dip_x(size_px.width).max(0.0),
                    dpi.px_to_dip_y(size_px.height).max(0.0),
                ));
                sync_uia_from_hwnd(host, &state);
                invalidate_all(host.hwnd());
            }
            WindowEvent::CloseRequested => {
                let id = state.view.surface_id();
                state.actions.push(HwViewAction::CloseWindow(id));
                state.mark_hidden();
                host.hide_and_release_surfaces();
            }
            WindowEvent::PointerMove { pt } => {
                let bounds = state.current_bounds();
                let over_close = hit_test_title_bar_close(bounds, pt);
                let mut repaint = false;
                if over_close != state.close_hovered {
                    state.close_hovered = over_close;
                    repaint = true;
                }
                if !over_close {
                    let ctx = state.ctx.clone();
                    repaint |= state.view.handle_pointer_move(pt, bounds, &ctx);
                    let emitted = state.drain_view_actions();
                    if !emitted.is_empty() {
                        repaint = true;
                    }
                    if handle_self_close(host, &mut state, &emitted) {
                        return;
                    }
                }
                if repaint {
                    sync_height_to_content_host(host, &mut state);
                    sync_uia_from_hwnd(host, &state);
                    invalidate_all(host.hwnd());
                }
            }
            WindowEvent::PointerDown { pt, button, .. } => {
                let bounds = state.current_bounds();
                if button == MouseButton::Left && hit_test_title_bar_close(bounds, pt) {
                    state.close_pressed = true;
                    state.close_hovered = true;
                    invalidate_all(host.hwnd());
                    return;
                }
                let ctx = state.ctx.clone();
                let mut repaint = state.view.handle_pointer_down(pt, button, bounds, &ctx);
                let emitted = state.drain_view_actions();
                if !emitted.is_empty() {
                    repaint = true;
                }
                if handle_self_close(host, &mut state, &emitted) {
                    return;
                }
                if repaint {
                    sync_height_to_content_host(host, &mut state);
                    sync_uia_from_hwnd(host, &state);
                    invalidate_all(host.hwnd());
                }
            }
            WindowEvent::PointerUp { pt, button } => {
                let bounds = state.current_bounds();
                if button == MouseButton::Left && state.close_pressed {
                    state.close_pressed = false;
                    if hit_test_title_bar_close(bounds, pt) {
                        let id = state.view.surface_id();
                        state.actions.push(HwViewAction::CloseWindow(id));
                        state.mark_hidden();
                        host.hide_and_release_surfaces();
                        return;
                    }
                    invalidate_all(host.hwnd());
                    return;
                }
                let ctx = state.ctx.clone();
                let mut repaint = state.view.handle_pointer_up(pt, button, bounds, &ctx);
                let emitted = state.drain_view_actions();
                if !emitted.is_empty() {
                    repaint = true;
                }
                if handle_self_close(host, &mut state, &emitted) {
                    return;
                }
                if repaint {
                    sync_height_to_content_host(host, &mut state);
                    sync_uia_from_hwnd(host, &state);
                    invalidate_all(host.hwnd());
                }
            }
            WindowEvent::MouseWheel { pt, delta_notches } => {
                let bounds = state.current_bounds();
                let ctx = state.ctx.clone();
                let mut repaint = state
                    .view
                    .handle_mouse_wheel(pt, delta_notches, bounds, &ctx);
                let emitted = state.drain_view_actions();
                if !emitted.is_empty() {
                    repaint = true;
                }
                if handle_self_close(host, &mut state, &emitted) {
                    return;
                }
                if repaint {
                    sync_uia_from_hwnd(host, &state);
                    invalidate_all(host.hwnd());
                }
            }
            WindowEvent::KeyDown { vk, .. } => {
                let ctx = state.ctx.clone();
                let mut repaint = state.view.handle_key_down(vk, &ctx);
                let emitted = state.drain_view_actions();
                if !emitted.is_empty() {
                    repaint = true;
                }
                if handle_self_close(host, &mut state, &emitted) {
                    return;
                }
                if repaint {
                    sync_uia_from_hwnd(host, &state);
                    invalidate_all(host.hwnd());
                }
            }
            WindowEvent::Paint { size_px, dpi } => {
                state.ctx.dpi = dpi;
                let _ = refresh_work_area_and_max_height(host.hwnd(), &mut state.ctx);
                let bounds = DipRect::new(
                    0.0,
                    0.0,
                    dpi.px_to_dip_x(size_px.width).max(0.0),
                    dpi.px_to_dip_y(size_px.height).max(0.0),
                );
                let backdrop = state.ctx.backdrop;
                let transparent = backdrop != BackdropMode::Solid;
                let clear = if transparent {
                    state.ctx.theme.window_shell_bg
                } else {
                    state.ctx.theme.window_shell_bg.with_alpha(255)
                };
                let close_hovered = state.close_hovered;
                let close_pressed = state.close_pressed;
                let hwnd = host.hwnd();
                let draw_res = host.renderer_mut().render_frame(
                    hwnd,
                    size_px,
                    dpi,
                    transparent,
                    clear,
                    |canvas| {
                        state.view.draw(canvas, bounds, &state.ctx)?;
                        if close_hovered || close_pressed {
                            draw_close_button_feedback(
                                canvas,
                                bounds,
                                close_pressed,
                                &state.ctx.theme,
                            )?;
                        }
                        Ok(())
                    },
                );
                state.surface_active = host.renderer_mut().has_surface();
                if draw_res.is_ok() {
                    state.last_bounds = Some(bounds);
                    sync_uia_from_hwnd(host, &state);
                }
            }
            WindowEvent::MotionTick => {
                host.disarm_motion_timer();
            }
            WindowEvent::ThemeChanged => {
                invalidate_all(host.hwnd());
            }
            WindowEvent::Activated { .. }
            | WindowEvent::KeyUp { .. }
            | WindowEvent::TextChar { .. }
            | WindowEvent::ImeComposition { .. }
            | WindowEvent::ImeEnd => {}
        }
    }
}

fn handle_self_close<V: HwViewSurface>(
    host: &mut WindowHost,
    state: &mut SharedHwViewState<V>,
    emitted: &[HwViewAction],
) -> bool {
    let self_id = state.view.surface_id();
    let closes_self = emitted
        .iter()
        .any(|a| matches!(a, HwViewAction::CloseWindow(id) if *id == self_id));
    if closes_self {
        state.mark_hidden();
        host.hide_and_release_surfaces();
        return true;
    }
    false
}

fn draw_close_button_feedback(
    canvas: &mut Canvas<'_>,
    bounds: DipRect,
    pressed: bool,
    theme: &ThemeTokens,
) -> Result<(), RenderError> {
    let close_rect = title_bar_close_rect(bounds);
    let bg = if pressed {
        theme.danger_pressed
    } else {
        theme.danger
    };
    canvas.fill_rect(close_rect, bg)?;
    let icon_rect = DipRect::new(
        close_rect.center_x() - 9.0,
        close_rect.center_y() - 9.0,
        18.0,
        18.0,
    );
    ThemedIcon::stroke("Lucide.X").draw(canvas, icon_rect, Rgba::WHITE)
}

fn refresh_work_area_and_max_height(hwnd: HWND, ctx: &mut HwViewContext) -> f32 {
    if let Some(work) = monitor_work_area_for_window(hwnd).or_else(primary_work_area) {
        ctx.work_area = work;
        work_area_max_dip(work, ctx.dpi, preysense_ui::dpi::WORK_AREA_MARGIN_DIP).height
    } else {
        ctx.max_work_height_dip()
    }
}

fn sync_height_to_content_host<V: HwViewSurface>(
    host: &mut WindowHost,
    state: &mut SharedHwViewState<V>,
) {
    let spec = spec_for(state.view.surface_id());
    if spec.height_dip.is_some() {
        return;
    }
    let max_h = refresh_work_area_and_max_height(host.hwnd(), &mut state.ctx);
    let target = clamp_hw_window_size(spec, state.view.measure_height_dip(&state.ctx), max_h);
    let current = state.current_bounds();
    if (target.height - current.height).abs() > 0.5 || (target.width - current.width).abs() > 0.5 {
        state.last_bounds = Some(DipRect::new(0.0, 0.0, target.width, target.height));
        host.set_size_dip(target);
    }
}

fn sync_uia_from_hwnd<V: HwViewSurface>(host: &WindowHost, state: &SharedHwViewState<V>) {
    let mut rect = RECT::default();
    let origin_px = if !host.hwnd().is_invalid()
        // SAFETY: Queries screen bounds of the owned live HWND.
        && unsafe { GetWindowRect(host.hwnd(), &mut rect).is_ok() }
    {
        PxRect::from_win32(rect)
    } else {
        let bounds = state.current_bounds();
        state.ctx.dpi.dip_to_px_rect(bounds)
    };
    if let Ok(mut store) = host.uia_store().lock() {
        state.view.register_uia(&mut store, &state.ctx, origin_px);
    }
}

/// Lazy native Win32 window wrapper for any `HwViewSurface`.
///
/// Allocates ZERO HWNDs, Direct2D surfaces, or DirectWrite factories until
/// `show()` is called, and releases all GPU/D2D/DWrite/HWND resources
/// deterministically on `hide()`, `close()`, or `Drop`.
pub struct HwViewWindow<V: HwViewSurface + 'static> {
    shared: Rc<RefCell<SharedHwViewState<V>>>,
    hwnd: Option<HWND>,
}

impl<V: HwViewSurface + 'static> core::fmt::Debug for HwViewWindow<V> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("HwViewWindow")
            .field("visible", &self.is_visible())
            .field("has_hwnd", &self.has_hwnd())
            .field("has_graphics_surface", &self.has_graphics_surface())
            .finish()
    }
}

impl<V: HwViewSurface + 'static> HwViewWindow<V> {
    /// Constructs a dormant window wrapper with ZERO Win32 HWND or GPU allocations.
    pub fn new(view: V, ctx: HwViewContext) -> Self {
        Self {
            shared: Rc::new(RefCell::new(SharedHwViewState {
                view,
                ctx,
                actions: Vec::new(),
                last_bounds: None,
                surface_active: false,
                visible: false,
                close_hovered: false,
                close_pressed: false,
            })),
            hwnd: None,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.shared.borrow().visible
    }

    pub fn has_hwnd(&self) -> bool {
        self.hwnd.is_some_and(|h| !h.is_invalid())
    }

    pub fn hwnd(&self) -> Option<HWND> {
        self.hwnd.filter(|h| !h.is_invalid())
    }

    pub fn has_graphics_surface(&self) -> bool {
        self.shared.borrow().surface_active
    }

    pub fn with_view<R>(&self, f: impl FnOnce(&V) -> R) -> R {
        let state = self.shared.borrow();
        f(&state.view)
    }

    pub fn with_view_mut<R>(&self, f: impl FnOnce(&mut V) -> R) -> R {
        let mut state = self.shared.borrow_mut();
        f(&mut state.view)
    }

    pub fn set_context(&self, ctx: HwViewContext) {
        let (backdrop, is_light) = {
            let mut state = self.shared.borrow_mut();
            let b = ctx.backdrop;
            let light = ctx.theme.is_light;
            state.ctx = ctx;
            (b, light)
        };
        if let Some(hwnd) = self.hwnd
            && !hwnd.is_invalid()
        {
            let _ = apply_dwm_attributes(hwnd, backdrop, is_light);
            invalidate_all(hwnd);
        }
    }

    pub fn invalidate(&self) {
        if let Some(hwnd) = self.hwnd
            && !hwnd.is_invalid()
        {
            invalidate_all(hwnd);
        }
    }

    /// Resizes a content-sized window in place when `measure_height_dip()` changes.
    pub fn sync_height_to_content(&self) {
        let Some(hwnd) = self.hwnd.filter(|h| !h.is_invalid()) else {
            return;
        };
        let target_px = {
            let mut state = self.shared.borrow_mut();
            let spec = spec_for(state.view.surface_id());
            if spec.height_dip.is_some() {
                return;
            }
            let max_h = refresh_work_area_and_max_height(hwnd, &mut state.ctx);
            let target =
                clamp_hw_window_size(spec, state.view.measure_height_dip(&state.ctx), max_h);
            let current = state.current_bounds();
            if (target.height - current.height).abs() <= 0.5
                && (target.width - current.width).abs() <= 0.5
            {
                return;
            }
            state.last_bounds = Some(DipRect::new(0.0, 0.0, target.width, target.height));
            state.ctx.dpi.dip_to_px_size(target)
        };
        // SAFETY: Resizes owned window in place without activating or altering Z-order.
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                target_px.width.max(1),
                target_px.height.max(1),
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        invalidate_all(hwnd);
    }

    pub fn drain_actions(&self) -> Vec<HwViewAction> {
        let mut state = self.shared.borrow_mut();
        let view_actions = state.view.drain_actions();
        if !view_actions.is_empty() {
            state.actions.extend(view_actions);
        }
        std::mem::take(&mut state.actions)
    }

    /// Lazily constructs the native Win32 window (software Direct2D baseline) and shows it.
    pub fn show(&mut self) -> bool {
        if self.hwnd.is_none() {
            let (cfg, activates) = {
                let mut state = self.shared.borrow_mut();
                if let Some(work) = primary_work_area() {
                    state.ctx.work_area = work;
                }
                let spec = spec_for(state.view.surface_id());
                let size = clamp_hw_window_size(
                    spec,
                    state.view.measure_height_dip(&state.ctx),
                    state.ctx.max_work_height_dip(),
                );
                let mut cfg = window_config_for(spec.id, &state.ctx, state.view.title(&state.ctx));
                cfg.width_dip = size.width;
                cfg.height_dip = size.height;
                cfg.min_width_dip = spec.min_width_dip.unwrap_or(spec.width_dip) as f32;
                cfg.max_width_dip = spec
                    .max_width_dip
                    .unwrap_or(spec.width_dip)
                    .max(spec.width_dip) as f32;
                cfg.max_height_dip = spec
                    .max_height_dip
                    .map(|h| (h as f32).min(state.ctx.max_work_height_dip()))
                    .unwrap_or_else(|| state.ctx.max_work_height_dip());
                cfg.solid_background = state.ctx.theme.window_shell_bg.with_alpha(255);
                cfg.show_in_taskbar = spec.show_in_taskbar;
                cfg.topmost = false;
                (cfg, spec.activates_on_show)
            };

            let handler = Box::new(HwViewHandler {
                shared: Rc::clone(&self.shared),
            });
            let Some(hwnd) = create_window(cfg, RendererBackendMode::Software, handler) else {
                return false;
            };

            let target_px = {
                let mut state = self.shared.borrow_mut();
                let dpi = dpi_for_window(hwnd);
                state.ctx.dpi = dpi;
                let max_h = refresh_work_area_and_max_height(hwnd, &mut state.ctx);
                let spec = spec_for(state.view.surface_id());
                let size =
                    clamp_hw_window_size(spec, state.view.measure_height_dip(&state.ctx), max_h);
                state.last_bounds = Some(DipRect::new(0.0, 0.0, size.width, size.height));
                state.visible = true;
                (dpi.dip_to_px_size(size), state.ctx.work_area)
            };

            let pos = center_in_work_area(target_px.0, target_px.1);
            // SAFETY: Positions owned window centered inside its clamped monitor work area.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    pos.x,
                    pos.y,
                    target_px.0.width.max(1),
                    target_px.0.height.max(1),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            // SAFETY: Shows owned window honoring `WindowSurfaceSpec::activates_on_show`.
            unsafe {
                let cmd = if activates {
                    SW_SHOW
                } else {
                    SW_SHOWNOACTIVATE
                };
                let _ = ShowWindow(hwnd, cmd);
            }
            self.hwnd = Some(hwnd);
            invalidate_all(hwnd);
            return true;
        }

        if let Some(hwnd) = self.hwnd
            && !hwnd.is_invalid()
        {
            let activates = {
                let mut state = self.shared.borrow_mut();
                state.visible = true;
                spec_for(state.view.surface_id()).activates_on_show
            };
            // SAFETY: Re-shows existing owned window while preserving its prior position.
            unsafe {
                let cmd = if activates {
                    SW_SHOW
                } else {
                    SW_SHOWNOACTIVATE
                };
                let _ = ShowWindow(hwnd, cmd);
            }
            invalidate_all(hwnd);
            true
        } else {
            false
        }
    }

    /// Hides the window, releases Direct2D/GPU surfaces, and invokes `view.on_hidden()`.
    pub fn hide(&mut self) {
        if let Some(hwnd) = self.hwnd
            && !hwnd.is_invalid()
        {
            // SAFETY: `SW_HIDE` triggers `WM_SHOWWINDOW(false)` releasing D2D surfaces.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
        self.shared.borrow_mut().mark_hidden();
    }

    /// Destroys the native window handle, releases all D2D/DWrite/GPU resources,
    /// and invokes `view.on_hidden()`.
    pub fn close(&mut self) {
        if let Some(hwnd) = self.hwnd.take()
            && !hwnd.is_invalid()
        {
            // SAFETY: Destroys owned window handle; `WM_NCDESTROY` frees all D2D/DWrite state.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        let mut state = self.shared.borrow_mut();
        state.last_bounds = None;
        state.mark_hidden();
    }
}

impl<V: HwViewSurface + 'static> Drop for HwViewWindow<V> {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views_hw::MetricsView;
    use crate::window_specs::WindowSurfaceId;
    use preysense_i18n::Locale;
    use preysense_ui::dpi::DpiScale;
    use preysense_ui::renderer::DashboardRenderer;

    #[test]
    fn hw_view_window_is_lazy_zero_graphics_and_cleans_up_on_hide_and_close() {
        let mut view = MetricsView::new();
        view.live_demand_active = true;
        let ctx = HwViewContext::default();
        let mut win = HwViewWindow::new(view, ctx);

        // Zero HWND or graphics surface before show().
        assert!(!win.is_visible());
        assert!(!win.has_hwnd());
        assert!(!win.has_graphics_surface());
        assert!(win.with_view(|v| !v.has_dedicated_surface()));

        // Context update before show() must not allocate an HWND or surface.
        win.set_context(HwViewContext {
            locale: Locale::ZhTw,
            dpi: DpiScale::new(144, 144),
            ..Default::default()
        });
        assert!(!win.has_hwnd());
        assert!(!win.has_graphics_surface());

        // Direct action queued via with_view_mut is drained by HwViewWindow::drain_actions.
        win.with_view_mut(|v| v.set_overlay_enabled(true));
        assert_eq!(
            win.drain_actions(),
            vec![HwViewAction::SetOverlayEnabled(true)]
        );

        // hide() invokes view.on_hidden() and keeps zero graphics surfaces.
        win.hide();
        assert!(!win.is_visible());
        assert!(!win.has_graphics_surface());
        assert!(win.with_view(|v| !v.live_demand_active && !v.has_dedicated_surface()));

        // close() and Drop cleanly release everything without panicking.
        win.with_view_mut(|v| v.live_demand_active = true);
        win.close();
        assert!(!win.has_hwnd());
        assert!(!win.has_graphics_surface());
        assert!(win.with_view(|v| !v.live_demand_active));
        drop(win);
    }

    #[test]
    fn hw_view_window_cleans_up_games_and_quick_gaming_on_hide_and_close() {
        let mut games_win = HwViewWindow::new(
            crate::views_hw::GamesLibraryView::new(),
            HwViewContext::default(),
        );
        games_win.with_view_mut(|v| v.set_visible(true));
        games_win.hide();
        assert!(games_win.with_view(|v| !v.artwork_cache.is_active()));
        assert!(!games_win.has_hwnd());

        let mut quick_win = HwViewWindow::new(
            crate::views_hw::QuickGamingView::new(),
            HwViewContext::default(),
        );
        quick_win.with_view_mut(|v| v.set_active(true, std::time::Instant::now()));
        quick_win.close();
        assert!(quick_win.with_view(|v| !v.controller.is_active() && !v.artwork_cache.is_active()));
        assert!(!quick_win.has_hwnd());
    }

    #[test]
    fn title_bar_close_hit_test_and_spec_bounds_match_contract() {
        let bounds = DipRect::new(0.0, 0.0, 560.0, 620.0);
        let close = title_bar_close_rect(bounds);
        assert_eq!(close.width, SpacingTokens::CLOSE_BUTTON_WIDTH);
        assert_eq!(close.height, SpacingTokens::TITLE_BAR_HEIGHT);
        assert_eq!(close.right(), 560.0);
        assert_eq!(close.y, 0.0);
        assert!(hit_test_title_bar_close(bounds, DipPoint::new(540.0, 16.0)));
        assert!(!hit_test_title_bar_close(
            bounds,
            DipPoint::new(520.0, 16.0)
        ));
        assert!(!hit_test_title_bar_close(
            bounds,
            DipPoint::new(540.0, 40.0)
        ));

        let disc = spec_for(WindowSurfaceId::GameDiscovery);
        let sz = clamp_hw_window_size(disc, 900.0, 1000.0);
        assert_eq!(sz.width, 620.0);
        assert_eq!(sz.height, 560.0);

        let metrics = spec_for(WindowSurfaceId::Metrics);
        let sz_m = clamp_hw_window_size(metrics, 700.0, 500.0);
        assert_eq!(sz_m.width, 520.0);
        assert_eq!(sz_m.height, 500.0);
    }

    #[test]
    fn dormant_software_renderer_starts_and_stays_clean_after_hidden_frame() {
        let mut renderer = DashboardRenderer::new(RendererBackendMode::Software);
        assert!(!renderer.has_surface());
        renderer.release_all();
        assert!(!renderer.has_surface());
    }
}
